//! Turning a logical row of cells into positioned glyphs.
//!
//! This is where Arabic actually gets handled. A row arrives in logical order;
//! we resolve it with the Unicode Bidirectional Algorithm, split it into runs
//! of uniform direction and font, shape each run whole with rustybuzz (so
//! letters join across cell boundaries), and place the glyphs into the columns
//! the run owns.
//!
//! Two invariants keep full-screen programs working:
//!
//! 1. **Bidi is a permutation of cells onto columns**, never a change in how
//!    many there are. Column `v` covers pixels `[v*cell_w, (v+1)*cell_w)`, so
//!    everything a program lines up stays lined up.
//! 2. **Arabic is spaced as text between fixed points.** Words are never
//!    exactly as wide as the columns they own, so the words between two fixed
//!    points (a Latin letter, a bracket, a border) are spaced evenly within
//!    the columns they own together; see [`Layouter::place_words`]. Inside
//!    such a stretch columns follow the letters drawn in them, so nothing may
//!    multiply a column by the cell width. [`RowLayout::span`] and
//!    [`RowLayout::column_at`] divide the whole row among its columns, for
//!    backgrounds and clicks; [`RowLayout::drawn`] says where a column's own
//!    character is, for the cursor and highlights.

use crate::font::{Fonts, Slot, Style};
use crate::grid::{Attrs, Row};
use crate::term::BidiMode;
use unicode_bidi::{BidiClass, Level, ParagraphBidiInfo};

#[derive(Clone, Copy, Debug)]
pub struct PositionedGlyph {
    pub font: usize,
    pub glyph: u16,
    /// Pen x in pixels, relative to the left edge of the row.
    pub x: f32,
    /// Baseline-relative y offset (positive moves the glyph up).
    pub y: f32,
    pub px: f32,
    /// Horizontal scale of the outline; below 1 for a word condensed to fit.
    pub stretch: f32,
    /// Logical cell this glyph came from. Colour and attributes are read from
    /// that cell at blit time rather than stored here, so a colour change costs
    /// no reshaping and a cached layout stays valid across one.
    pub cell: usize,
}

/// Text surrounding a row, used only to give the shaper joining context.
///
/// When a line soft-wraps mid-word the letters at the break still have to take
/// their joined forms — the word did not end, the display line did. Passing the
/// neighbouring text as shaping context gets the contextual forms right without
/// laying the paragraph out as one unit.
#[derive(Clone, Copy, Default)]
pub struct RowContext<'a> {
    /// Text logically preceding this row (tail of the row that wrapped into it).
    pub pre: &'a str,
    /// Text logically following this row (head of the row it wraps into).
    pub post: &'a str,
    /// Base direction of the field this row continues, when it does. A
    /// sentence keeps its direction where the margin breaks it, whatever
    /// language the next row happens to start with.
    pub base: Option<bool>,
    /// The cell the cursor is on. After the end of a text it takes the place
    /// of the next letter, which for Arabic is to the left; see [`caret_at`].
    pub caret: Option<usize>,
    /// Right-align a single unsplit RTL segment by shifting unused trailing
    /// blank cells to the left edge as a bijective column permutation.
    pub rtl_align: bool,
    /// True when the preceding row started a left-aligned prompt/input block
    /// (so an indented RTL continuation line stays left-aligned with it).
    pub prev_left_aligned: bool,
    /// Closed RTL table descriptor when this row belongs to a detected table.
    pub table: Option<crate::table::TableRow<'a>>,
}

/// Stands for the cursor among the characters of a row. It has no glyph, and
/// is not a blank, so it holds a cell of its own.
const CARET: char = '\u{200F}';

/// `cell`, when it is where someone typing Arabic would go on: a blank right
/// after the end of a text that has Arabic in it, or one space further.
///
/// Anywhere else the cursor is on a character, or on a blank that no text
/// reaches, and the row is drawn the same with it as without.
pub fn caret_at(row: &Row, cols: usize, cell: usize) -> Option<usize> {
    let cells = &row.cells[..row.cells.len().min(cols)];
    let blank = |i: usize| {
        cells.get(i).is_none_or(|c| c.ch == ' ' && c.marks().is_empty() && !c.attrs.contains(Attrs::WIDE_SPACER))
    };
    let barrier = |i: usize| {
        cells.get(i).is_some_and(|c| {
            crate::boxdraw::is_procedural(c.ch) || c.ch == '\t' || c.attrs.contains(Attrs::PROMPT)
        })
    };
    if cell >= cells.len() || !blank(cell) || !(blank(cell + 1) || barrier(cell + 1)) {
        return None;
    }
    let mut end = cell;
    if end > 0 && blank(end - 1) {
        end -= 1;
    }
    if end == 0 || blank(end - 1) {
        return None;
    }
    // Back to the start of the field.
    (0..end).rev()
        .take_while(|&i| !barrier(i) && !(blank(i) && (i == 0 || blank(i - 1))))
        .any(|i| matches!(unicode_bidi::bidi_class(cells[i].ch), BidiClass::R | BidiClass::AL))
        .then_some(cell)
}

#[derive(Default)]
pub struct RowLayout {
    pub glyphs: Vec<PositionedGlyph>,
    /// Logical cell index occupying each visual column.
    pub visual_cells: Vec<usize>,
    /// Leading visual column for each logical cell.
    pub cell_to_column: Vec<usize>,
    /// True when any run in the row resolved to RTL.
    pub rtl: bool,
    /// Direction of each logical cell; a Latin cell in a mixed row is LTR.
    rtl_cells: Vec<bool>,
    /// Left edge of each column in pixels, and the right edge of the last.
    /// Empty when every column is one cell wide, as in a row without Arabic.
    edges: Vec<f32>,
    /// Left edge and width of what is drawn in each column. Unlike `edges` it
    /// leaves out the room a stretch did not use. Empty when `edges` is.
    drawn: Vec<(f32, f32)>,
    /// Base direction (true for RTL) of the field that runs off the end of the
    /// row, for the row it wraps into. `None` when the row ends on a barrier.
    pub continues: Option<bool>,
    /// True when procedural box-drawing glyphs should be horizontally mirrored
    /// at render time (UAX #9 HL6).
    pub mirror_boxdraw: bool,
}

impl RowLayout {
    /// Visual column a logical cell is drawn at.
    pub fn column_of(&self, cell: usize) -> usize {
        self.cell_to_column.get(cell).copied().unwrap_or(cell)
    }
    /// Logical cell drawn at a visual column.
    pub fn cell_at(&self, col: usize) -> usize {
        self.visual_cells.get(col).copied().unwrap_or(col)
    }

    /// The part of the row that belongs to a visual column: its left edge and
    /// width in pixels. Columns leave no holes, so the one at the end of a
    /// stretch of Arabic also has the room the words did not use.
    pub fn span(&self, col: usize, cell_w: f32) -> (f32, f32) {
        match self.edges.get(col..col + 2) {
            Some(e) => (e[0], (e[1] - e[0]).max(0.0)),
            None => (col as f32 * cell_w, cell_w),
        }
    }

    /// Where the character of a visual column is drawn: its left edge and width
    /// in pixels, without the room beside it.
    ///
    /// The first two blanks after a stretch follow the text, as the cursor
    /// does while someone types. Two blanks end a field, so whatever comes
    /// after them is on the grid.
    pub fn drawn(&self, col: usize, cell_w: f32) -> (f32, f32) {
        self.drawn.get(col).copied().unwrap_or((col as f32 * cell_w, cell_w))
    }

    /// The visual column drawn at `x` pixels from the left of the row.
    pub fn column_at(&self, x: f32, cell_w: f32) -> usize {
        if self.edges.is_empty() {
            return (x / cell_w).max(0.0) as usize;
        }
        self.edges.partition_point(|&e| e <= x).saturating_sub(1)
    }

    pub fn is_rtl(&self, cell: usize) -> bool {
        self.rtl_cells.get(cell).copied().unwrap_or(false)
    }
}

/// Returns true for a whitespace-delimited token that is technical syntax
/// (shortcut `Cmd+Shift+P`, CLI flag `--locked`, path `src/render.rs`, URL,
/// env assignment, dotted filename/module) rather than ordinary Latin prose.
fn is_syntax_token(raw: &str) -> bool {
    let trim = |c: char| {
        matches!(
            c,
            '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | ',' | ';' | ':' | '.' | '!' | '?' | '،' | '؛'
        )
    };
    let tok = raw.trim_matches(trim);
    if tok.is_empty() {
        return false;
    }
    if tok.starts_with('-') && tok.len() > 1 {
        return true;
    }
    if tok.contains(['+', '/', '\\', '=', '_', '@', '$']) {
        return true;
    }
    let bytes = tok.as_bytes();
    for i in 1..bytes.len().saturating_sub(1) {
        if matches!(bytes[i], b'.' | b':')
            && bytes[i - 1].is_ascii_alphanumeric()
            && bytes[i + 1].is_ascii_alphanumeric()
        {
            return true;
        }
    }
    false
}

/// A terminal field can be prose or shell syntax. Keep recognizable prompt
/// sigils and paths anchored, while applying P2/P3 to ordinary sentences.
/// This is deliberately small: ambiguous output can use the forced modes.
fn auto_base(text: &str) -> Option<Level> {
    if text.is_ascii() {
        return Some(Level::ltr());
    }
    let first = text.split_whitespace().next().unwrap_or("");
    let prompt = first.starts_with(['$', '%', '#', '>', '❯', '➜']);
    // A slash also joins Arabic alternatives (و/أو), and a dot also separates
    // decimals (3.5), so neither makes a path without a Latin letter.
    let latin = |s: &str| s.contains(|c: char| c.is_ascii_alphabetic());
    let path = first.starts_with(['/', '~', '.']) || (first.contains('/') && latin(first))
        || first.rsplit_once('.').is_some_and(|(_, ext)| {
            latin(ext) && ext.chars().all(|c| c.is_ascii_alphanumeric())
        });
    if prompt || path {
        return Some(Level::ltr());
    }
    // An English sentence that merely opens with an Arabic word — a glossary
    // entry, "- حفيف (Hafeef): the rustle of leaves" — is still an English
    // sentence. First-strong would flip the whole line, so the script that
    // carries most of the prose letters wins; a tie falls back to P2/P3.
    // Technical syntax tokens (shortcuts, flags, paths, URLs, env vars) are
    // excluded from the Latin count so they do not flip Arabic prose to LTR.
    let (mut ltr, mut rtl) = (0usize, 0usize);
    for tok in text.split_whitespace() {
        let count_ltr = !is_syntax_token(tok);
        for c in tok.chars() {
            match unicode_bidi::bidi_class(c) {
                BidiClass::L if count_ltr => ltr += 1,
                BidiClass::R | BidiClass::AL => rtl += 1,
                _ => {}
            }
        }
    }
    (ltr > rtl).then(Level::ltr)
}

#[inline]
fn is_rtl_char(c: char) -> bool {
    matches!(unicode_bidi::bidi_class(c), BidiClass::R | BidiClass::AL)
}

fn leading_prefix_len(
    ch: &dyn Fn(usize) -> Option<char>,
    len: usize,
    rtl_at: &dyn Fn(usize) -> bool,
) -> usize {
    let mut off = 0usize;
    let mut after_ts = false;
    while off < len {
        let Some((n, is_ts)) = next_leading_prefix(&|i| ch(off + i), len - off, after_ts) else {
            break;
        };
        if !(off + n..len).any(rtl_at) {
            break;
        }
        off += n;
        after_ts = is_ts;
    }
    off
}

/// Base direction of the field that reaches the end of `text`, a row above the
/// first one on screen; `base` is that of the field it continues itself. Rows
/// below take theirs from [`RowLayout::continues`]; this is only for where
/// drawing starts.
#[inline]
fn is_inline_quoted_box(ch: char, prev: Option<char>, next: Option<char>) -> bool {
    crate::boxdraw::is_procedural(ch)
        && matches!(
            (prev, next),
            (Some('('), Some(')'))
                | (Some('['), Some(']'))
                | (Some('{'), Some('}'))
                | (Some('«'), Some('»'))
                | (Some('`'), Some('`'))
                | (Some('\''), Some('\''))
                | (Some('"'), Some('"'))
        )
}

pub fn direction_at_end(text: &str, base: Option<bool>) -> Option<bool> {
    let mut start = 0;
    let mut blank = false;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (idx, &(i, c)) in chars.iter().enumerate() {
        let prev = idx.checked_sub(1).map(|p| chars[p].1);
        let next = chars.get(idx + 1).map(|&(_, nc)| nc);
        let barrier = (crate::boxdraw::is_procedural(c) && !is_inline_quoted_box(c, prev, next))
            || c == '\t';
        if barrier || (c == ' ' && blank) {
            start = i + c.len_utf8();
        }
        blank = c == ' ';
    }
    let field = text[start..].trim_start_matches(' ');
    if field.trim().is_empty() {
        return None;
    }
    if start == 0 {
        if let Some(b) = base {
            return Some(b);
        }
    }
    let body = if field.chars().any(is_rtl_char) {
        let chars: Vec<char> = field.chars().collect();
        let ch = |i: usize| chars.get(i).copied();
        let rtl_at = |i: usize| chars.get(i).is_some_and(|&c| is_rtl_char(c));
        let off = leading_prefix_len(&ch, chars.len(), &rtl_at);
        let byte_off = field.char_indices().nth(off).map_or(field.len(), |(b, _)| b);
        &field[byte_off..]
    } else {
        field
    };
    Some(ParagraphBidiInfo::new(body, auto_base(body)).paragraph_level.is_rtl())
}

/// Whether two cells differ in colour the way a line number does from its line.
/// The one thing about colour that a layout depends on.
pub(crate) fn told_apart(row: &Row, a: usize, b: usize) -> bool {
    let look = |cell: usize| (row.cells[cell].fg, row.cells[cell].attrs.contains(Attrs::DIM));
    look(a) != look(b)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SegMode {
    /// Strictly logical order (box-drawing, >=2 blanks, edge padding, record delimiters).
    Barrier,
    /// Isolated UAX #9 HL4 segment with forced LTR base (HL1 = 0), immune to ForceRtl.
    /// Used for semantic prompt cells (`Attrs::PROMPT`) so Arabic directory names
    /// inside prompts (`~/مشاريع % `) still join & reorder properly while prompt
    /// chrome stays pinned LTR on the left.
    PromptLtr,
    /// Normal segment: base level determined by `BidiMode` (`Auto` / `ForceLtr` / `ForceRtl`).
    Normal,
}

/// Match a leading ISO timestamp (`YYYY-MM-DD[T ]HH:MM:SS([.,]frac 1..=9)?(Z|[+-]HH:?MM)?`
/// or `HH:MM:SS([.,]frac 1..=9)?`) followed by a single space.
/// `ch(i)` must return `None` for out-of-bounds indices or characters with combining marks.
fn iso_timestamp_len(ch: &dyn Fn(usize) -> Option<char>, len: usize) -> Option<usize> {
    let two_digits = |i: usize| -> Option<u8> {
        let a = ch(i)?.to_digit(10)?;
        let b = ch(i + 1)?.to_digit(10)?;
        Some((a * 10 + b) as u8)
    };
    let mut p = 0;
    let has_date = (0..4).all(|i| ch(i).is_some_and(|c| c.is_ascii_digit()))
        && ch(4) == Some('-')
        && two_digits(5).is_some_and(|m| (1..=12).contains(&m))
        && ch(7) == Some('-')
        && two_digits(8).is_some_and(|d| (1..=31).contains(&d))
        && matches!(ch(10), Some('T' | ' '));
    if has_date {
        p = 11;
    }
    if !(two_digits(p).is_some_and(|h| h <= 23)
        && ch(p + 2) == Some(':')
        && two_digits(p + 3).is_some_and(|m| m <= 59)
        && ch(p + 5) == Some(':')
        && two_digits(p + 6).is_some_and(|s| s <= 60))
    {
        return None;
    }
    p += 8;
    if matches!(ch(p), Some('.' | ',')) {
        p += 1;
        let start = p;
        while p < len && ch(p).is_some_and(|c| c.is_ascii_digit()) {
            p += 1;
        }
        if !(1..=9).contains(&(p - start)) {
            return None;
        }
    }
    if has_date {
        if ch(p) == Some('Z') {
            p += 1;
        } else if matches!(ch(p), Some('+' | '-')) {
            p += 1;
            if !two_digits(p).is_some_and(|h| h <= 23) {
                return None;
            }
            p += 2;
            if ch(p) == Some(':') {
                p += 1;
            }
            if !two_digits(p).is_some_and(|m| m <= 59) {
                return None;
            }
            p += 2;
        }
    }
    (p < len && ch(p) == Some(' ')).then_some(p + 1)
}

fn is_mixed_hex_sha(ch: &dyn Fn(usize) -> Option<char>, start: usize, end: usize) -> bool {
    let (mut has_digit, mut has_alpha) = (false, false);
    for i in start..end {
        match ch(i) {
            Some(c) if c.is_ascii_digit() => has_digit = true,
            Some(c) if c.is_ascii_hexdigit() => has_alpha = true,
            _ => return false,
        }
    }
    has_digit && has_alpha
}

const LOG_LEVEL_TAGS: &[&str] = &[
    "TRACE", "DEBUG", "INFO", "WARN", "WARNING", "ERROR", "ERR", "FATAL", "CRITICAL",
];

/// Match a leading bracketed ASCII machine tag followed by optional `:` and `' '`.
///
/// Immediately after an ISO timestamp, any 1..=32 char printable ASCII tag with
/// at least one ASCII alphanumeric is accepted. Standalone brackets match only:
/// - standard log severity levels (`[WARN]`, `[INFO]`, `[ERROR]`, ...), or
/// - git commit ref+SHA tags (`[main a3f9c21]`, `[feature/rtl 9f8e7d6]`).
///
/// Checklists (`[ ]`, `[x]`), citations (`[1]`, `[a]`, `[ب]`), and arbitrary
/// bracketed prose (`[Hello world!]`, `[Ref A]`, `[sic]`) are never peeled.
fn bracket_tag_len(ch: &dyn Fn(usize) -> Option<char>, len: usize, after_ts: bool) -> Option<usize> {
    if ch(0) != Some('[') {
        return None;
    }
    let mut inner = String::new();
    let mut i = 1;
    while i < len {
        let c = ch(i)?;
        if c == ']' {
            if !(1..=32).contains(&inner.len()) {
                return None;
            }
            let matched = if after_ts {
                inner.bytes().any(|b| b.is_ascii_alphanumeric())
            } else if LOG_LEVEL_TAGS.iter().any(|lvl| inner.eq_ignore_ascii_case(lvl)) {
                true
            } else if let Some((branch, sha)) = inner.split_once(' ') {
                !branch.is_empty()
                    && !branch.contains(' ')
                    && (7..=40).contains(&sha.len())
                    && sha.bytes().all(|b| b.is_ascii_hexdigit())
                    && sha.bytes().any(|b| b.is_ascii_digit())
                    && sha.bytes().any(|b| b.is_ascii_alphabetic())
            } else {
                false
            };
            if !matched {
                return None;
            }
            let mut end = i + 1;
            if ch(end) == Some(':') {
                end += 1;
            }
            return (end < len && ch(end) == Some(' ')).then_some(end + 1);
        }
        if !c.is_ascii() || c.is_ascii_control() || c == '[' || i > 32 {
            return None;
        }
        inner.push(c);
        i += 1;
    }
    None
}

/// Match a leading full SHA-1 (40) or SHA-256 (64) ASCII hex digest containing
/// at least one digit and one hex letter, followed by a single space.
/// Short bare hex tokens (e.g. 7–8 chars) are intentionally excluded because
/// they collide with real words/years such as `cafe2026`.
fn full_hex_sha_len(ch: &dyn Fn(usize) -> Option<char>, len: usize) -> Option<usize> {
    let mut i = 0;
    while i < len && ch(i).is_some_and(|c| c.is_ascii_hexdigit()) {
        i += 1;
    }
    (matches!(i, 40 | 64)
        && is_mixed_hex_sha(ch, 0, i)
        && i < len
        && ch(i) == Some(' '))
    .then_some(i + 1)
}

fn next_leading_prefix(
    ch: &dyn Fn(usize) -> Option<char>,
    len: usize,
    after_ts: bool,
) -> Option<(usize, bool)> {
    if let Some(n) = iso_timestamp_len(ch, len) {
        return Some((n, true));
    }
    if let Some(n) = bracket_tag_len(ch, len, after_ts) {
        return Some((n, false));
    }
    if let Some(n) = full_hex_sha_len(ch, len) {
        return Some((n, false));
    }
    None
}

/// Split the field `items[ts..te]` into `(start, end, mode)` segments,
/// keeping the parts that are structure rather than text where they were sent.
///
/// The recognised shapes apply only in a field that holds right-to-left text:
///
/// - An editor's line number: digits opening the row or a pane beside a file
///   tree, one blank, then text in a different colour. Left in the paragraph,
///   an Arabic line would carry its own line number to the far end of the text.
/// - A delimited record, `903,عنوان,مؤلف,2014`: digits and a delimiter with no
///   blank after it. The delimiters then separate fields the way a table's
///   borders do, so the columns keep their order and each reorders inside
///   itself. A delimiter followed by a blank is punctuation and stays text.
///
/// Leading technical prefixes (ISO timestamps, machine bracket tags, full
/// 40/64-char hex digests) are **not** split into barrier segments: instead
/// they stay in the single segment and are isolated with draw-time `LRI…PDI`
/// (UAX #9 HL1+HL3) when the remainder resolves RTL, so the prefix sits intact
/// LTR at the start (right side) of the Arabic line and never collides with its
/// end.
///
/// An Arabic sentence that merely opens with a number — "3 كتب", "1. أولا" —
/// or citation `[1] العنصر الأول` matches none of these and remains one
/// right-to-left paragraph.
// Keep out of layout_row_ctx's hot non-RTL loop to avoid LLVM register pressure.
#[inline(never)]
fn structured_fields(
    items: &[Item],
    row: &Row,
    mut ts: usize,
    te: usize,
    leads: bool,
    isolate_prefix: bool,
    out: &mut Vec<(usize, usize, SegMode)>,
) {
    let blank = |it: &Item| it.ch == ' ' && it.marks.is_empty();
    let rtl = |it: &Item| is_rtl_char(it.ch);
    if !items[ts..te].iter().any(rtl) {
        out.push((ts, te, SegMode::Normal));
        return;
    }

    let digits = |from: usize| items[from..te].iter().take_while(|it| it.ch.is_ascii_digit()).count();

    let d = digits(ts);
    if leads && d > 0 && ts + d + 1 < te && blank(&items[ts + d])
        && told_apart(row, items[ts].cell, items[ts + d + 1].cell)
    {
        out.push((ts, ts + d + 1, SegMode::Barrier));
        ts += d + 1;
    }

    // Recognized leading prefixes (timestamps, bracket tags, full hex digests):
    // when rtl_align is enabled, keep them in the single segment so UAX #9
    // HL1+HL3 can isolate them at the right start via draw-time LRI…PDI; by
    // default (!rtl_align), peel them into a left-pinned barrier segment so
    // timestamp columns stay straight with surrounding English log lines.
    if leads {
        let slice = &items[ts..te];
        let ch = |i: usize| slice.get(i).filter(|it| it.marks.is_empty()).map(|it| it.ch);
        let rtl_at = |i: usize| slice.get(i).is_some_and(rtl);
        let off = leading_prefix_len(&ch, slice.len(), &rtl_at);
        if off > 0 {
            if isolate_prefix {
                out.push((ts, te, SegMode::Normal));
                return;
            }
            out.push((ts, ts + off, SegMode::Barrier));
            ts += off;
        }
    }

    let d = digits(ts);
    if d > 0 && ts + d + 1 < te {
        let delim = items[ts + d].ch;
        let next = &items[ts + d + 1];
        if [',', ';', '|', ':'].contains(&delim) && !next.ch.is_ascii_digit() && !blank(next) {
            out.push((ts, ts + d + 1, SegMode::Barrier));
            ts += d + 1;
            // A colon introduces the rest of the line (`grep -n`); the others
            // separate every field of the record.
            if delim != ':' {
                for i in ts..te - 1 {
                    if items[i].ch == delim && !blank(&items[i + 1]) {
                        if ts < i {
                            out.push((ts, i, SegMode::Normal));
                        }
                        out.push((i, i + 1, SegMode::Barrier));
                        ts = i + 1;
                    }
                }
            }
        }
    }
    if ts < te {
        out.push((ts, te, SegMode::Normal));
    }
}

/// One character extracted from the row, with its provenance.
struct Item {
    ch: char,
    marks: Vec<char>,
    cell: usize,
    columns: usize,
    /// Byte offset of this item within the bidi analysis text.
    bstart: usize,
}

/// How much surrounding text to hand the shaper as joining context. A cursive
/// form depends only on its immediate neighbours, so a couple of characters is
/// plenty.
const CONTEXT_CHARS: usize = 2;

/// The narrowest gap between two words, in cells. Text denser than this allows
/// is set slightly smaller instead.
const MIN_GAP: f32 = 0.6;
/// The widest gap between two words, in cells. What is left over beyond this
/// goes to the ends of the stretch.
const MAX_GAP: f32 = 1.25;
/// How far dense text may reach into a blank beside it, in cells.
const OVERHANG: f32 = 0.2;

/// Characters of one run that share a face, shaped together.
struct Group {
    slot: Slot,
    /// The face; one slot may hold several when fallback fonts are loaded.
    font: usize,
    style: Style,
    items: Vec<usize>,
    /// The columns it owns, in pixels: left edge and width.
    x: f32,
    w: f32,
    /// Shaped glyphs of a cursive group, from its own left edge.
    glyphs: Vec<PositionedGlyph>,
    /// The width of each item as drawn, in the order of `items`.
    widths: Vec<f32>,
    /// Reach of its ink above and below the baseline at full size.
    up: f32,
    down: f32,
    rtl: bool,
}

impl Group {
    fn width(&self) -> f32 {
        self.widths.iter().sum()
    }
}

/// Explicit bidi controls and joiners. These take part in bidi resolution but
/// must never reach the shaper, which would emit `.notdef` boxes for them.
#[inline]
fn is_bidi_control(c: char) -> bool {
    matches!(c as u32,
        0x200E | 0x200F | 0x061C | 0x202A..=0x202E | 0x2066..=0x2069)
}

pub struct Layouter {
    /// Scratch reused across rows to keep per-frame allocation down.
    text: String,
    items: Vec<Item>,
    /// Which of the items is the cursor.
    caret: Option<usize>,
    buf: Option<rustybuzz::UnicodeBuffer>,
    pre_context: String,
    post_context: String,
}

impl Layouter {
    pub fn new() -> Self {
        Layouter {
            text: String::new(),
            items: Vec::new(),
            caret: None,
            buf: Some(rustybuzz::UnicodeBuffer::new()),
            pre_context: String::new(),
            post_context: String::new(),
        }
    }

    pub fn layout_row(
        &mut self,
        row: &Row,
        cols: usize,
        fonts: &mut Fonts,
        mode: BidiMode,
        bidi_enabled: bool,
    ) -> RowLayout {
        self.layout_row_ctx(row, cols, fonts, mode, bidi_enabled, RowContext::default())
    }

    pub fn layout_row_ctx(
        &mut self,
        row: &Row,
        cols: usize,
        fonts: &mut Fonts,
        mode: BidiMode,
        bidi_enabled: bool,
        ctx: RowContext<'_>,
    ) -> RowLayout {
        if let Some(tbl) = ctx.table {
            return self.layout_table_row(row, cols, fonts, mode, bidi_enabled, tbl);
        }
        self.pre_context.clear();
        self.pre_context.push_str(ctx.pre);
        self.post_context.clear();
        self.post_context.push_str(ctx.post);
        self.items.clear();

        // --- 1. Collect logical characters. The trailing half of a wide
        // character contributes nothing: it is a column, not a character, and
        // its blank would sever the joining chain running through it.
        for (i, cell) in row.cells.iter().take(cols).enumerate() {
            if cell.attrs.contains(Attrs::WIDE_SPACER) {
                continue;
            }
            // One that has lost its second half has only the one column.
            let whole = i + 1 < cols && row.cells.get(i + 1).is_some_and(|c| c.attrs.contains(Attrs::WIDE_SPACER));
            let columns = if cell.attrs.contains(Attrs::WIDE_LEADING) && whole { 2 } else { 1 };
            self.items.push(Item {
                ch: cell.ch,
                marks: cell.marks().to_vec(),
                cell: i,
                columns,
                bstart: 0,
            });
        }

        // Trailing blanks carry no ink, and feeding them to the UBA lets rule
        // L1 pull them into the reordering. They are painted as background at
        // their own columns instead.
        self.caret = ctx.caret.filter(|_| bidi_enabled)
            .and_then(|cell| caret_at(row, cols, cell))
            .and_then(|cell| self.items.iter().position(|it| it.cell == cell));
        if let Some(i) = self.caret {
            self.items[i].ch = CARET;
        }
        while matches!(self.items.last(), Some(it) if it.ch == ' ' && it.marks.is_empty()) {
            self.items.pop();
        }

        let mut out = RowLayout::default();
        out.cell_to_column = vec![0; row.cells.len()];
        out.rtl_cells = vec![false; row.cells.len()];
        for c in 0..cols {
            out.visual_cells.push(c);
        }
        for (c, slot) in out.cell_to_column.iter_mut().enumerate() {
            *slot = c;
        }
        if self.items.is_empty() {
            return out;
        }

        // --- 2. Field segmentation. Reordering is confined inside a segment;
        // segments themselves stay in logical order at fixed columns.
        //
        // A run of two or more blanks, and any box-drawing character, is a
        // hard barrier. This is what stops a single Arabic word from dragging
        // a table's column separator — or a whole `ls` column — across the
        // screen, while still letting the text inside each field reorder.
        let mut segments: Vec<(usize, usize, SegMode)> = Vec::new();
        {
            let n = self.items.len();
            let is_barrier_at = |idx: usize| -> bool {
                let it = &self.items[idx];
                if it.ch == '\t' {
                    return true;
                }
                if !crate::boxdraw::is_procedural(it.ch) {
                    return false;
                }
                let prev = idx
                    .checked_sub(1)
                    .filter(|&p| self.items[p].marks.is_empty())
                    .map(|p| self.items[p].ch);
                let next = self
                    .items
                    .get(idx + 1)
                    .filter(|nx| nx.marks.is_empty())
                    .map(|nx| nx.ch);
                !is_inline_quoted_box(it.ch, prev, next)
            };
            let is_prompt = |it: &Item| row.cells[it.cell].attrs.contains(Attrs::PROMPT);
            let mut i = 0;
            while i < n {
                let it = &self.items[i];
                let blank_run = if it.ch == ' ' && it.marks.is_empty() {
                    let mut j = i;
                    while j < n && self.items[j].ch == ' ' && self.items[j].marks.is_empty() {
                        j += 1;
                    }
                    j - i
                } else {
                    0
                };
                if is_barrier_at(i) || blank_run >= 2 {
                    let end = if blank_run >= 2 { i + blank_run } else { i + 1 };
                    segments.push((i, end, SegMode::Barrier));
                    i = end;
                } else if is_prompt(it) {
                    let start = i;
                    while i < n && is_prompt(&self.items[i]) && !is_barrier_at(i) {
                        if self.items[i].ch == ' ' && self.items[i].marks.is_empty() {
                            let mut j = i;
                            while j < n
                                && is_prompt(&self.items[j])
                                && self.items[j].ch == ' '
                                && self.items[j].marks.is_empty()
                            {
                                j += 1;
                            }
                            if j - i >= 2 {
                                break;
                            }
                            i = j;
                        } else {
                            i += 1;
                        }
                    }
                    segments.push((start, i, SegMode::PromptLtr));
                } else {
                    let start = i;
                    while i < n {
                        let it = &self.items[i];
                        if is_barrier_at(i) || is_prompt(it) {
                            break;
                        }
                        if it.ch == ' ' && it.marks.is_empty() {
                            let mut j = i;
                            while j < n && self.items[j].ch == ' ' && self.items[j].marks.is_empty()
                            {
                                j += 1;
                            }
                            if j - i >= 2 {
                                break;
                            }
                            i = j;
                        } else {
                            i += 1;
                            // The text ends at the cursor.
                            if self.caret == Some(i - 1) {
                                break;
                            }
                        }
                    }
                    // A lone blank at either edge of a field is its padding
                    // against the barrier, not part of the text. Left inside,
                    // an RTL field would carry it to the far side and sit
                    // flush against the table border.
                    let blank = |it: &Item| it.ch == ' ' && it.marks.is_empty();
                    let (mut ts, mut te) = (start, i);
                    while ts < te && blank(&self.items[ts]) {
                        ts += 1;
                    }
                    while te > ts && blank(&self.items[te - 1]) {
                        te -= 1;
                    }
                    if start < ts {
                        segments.push((start, ts, SegMode::Barrier));
                    }
                    if ts < te {
                        if bidi_enabled && mode == BidiMode::Auto {
                            // The field opens a row or a pane: nothing but
                            // blanks back to the margin or a border.
                            // A row that continues a sentence has no line number.
                            let leads = ctx.base.is_none() && (0..ts).rev()
                                .find(|&k| !blank(&self.items[k]))
                                .map_or(true, |k| is_barrier_at(k));
                            structured_fields(&self.items, row, ts, te, leads, ctx.rtl_align, &mut segments);
                        } else {
                            segments.push((ts, te, SegMode::Normal));
                        }
                    }
                    if te < i {
                        segments.push((te, i, SegMode::Barrier));
                    }
                }
            }
        }

        // --- 3. Walk segments left to right, assigning columns as we go.
        //
        // Shaping waits until every column is known: where a word sits depends
        // on what is drawn beside it.
        let mut column = 0usize;
        let mut runs: Vec<(Vec<usize>, bool, usize)> = Vec::new(); // (items, rtl, first column)
        let last_end = self.items.len();
        // One blank at the end is an ordinary space; more is a barrier.
        let open_end = row.cells.len().min(cols) <= self.items.last().map_or(0, |it| it.cell + it.columns) + 1;
        let mut prev_seg_was_gutter = false;
        let used_cols: usize = self.items.iter().map(|it| it.columns).sum();
        let pad = cols.saturating_sub(used_cols);
        let eligible_shape = ctx.rtl_align && bidi_enabled && pad > 0;
        let normal_seg = if eligible_shape {
            rtl_align_target(&self.items, &segments, ctx.prev_left_aligned)
        } else {
            None
        };
        let aligned = normal_seg.is_some_and(|(ns, ne)| {
            let base = self.prepare_bidi_text(ns, ne, SegMode::Normal, false, ctx, mode, bidi_enabled);
            ParagraphBidiInfo::new(&self.text, base).paragraph_level.is_rtl()
        });
        if aligned {
            for k in 0..pad {
                let logical = cols - 1 - k;
                out.visual_cells[k] = logical;
                if logical < out.cell_to_column.len() {
                    out.cell_to_column[logical] = k;
                }
            }
            column = pad;
            segments.reverse();
        }

        for (s, e, seg_mode) in segments {
            if seg_mode == SegMode::Barrier || !bidi_enabled {
                prev_seg_was_gutter = !aligned
                    && seg_mode == SegMode::Barrier
                    && e - s >= 2
                    && self.items[s..e - 1].iter().all(|it| it.ch.is_ascii_digit())
                    && self.items[e - 1].ch == ' '
                    && self.items[e - 1].marks.is_empty()
                    && e < self.items.len()
                    && told_apart(row, self.items[s].cell, self.items[e].cell);
                // Barrier: strictly logical order (reversed as a whole when
                // right-aligning an indented or horizontal-rule RTL row).
                let emit = |it: &Item, col: &mut usize, out: &mut RowLayout| {
                    for k in 0..it.columns {
                        if *col + k < cols {
                            out.visual_cells[*col + k] = it.cell + k;
                        }
                        if it.cell + k < out.cell_to_column.len() {
                            out.cell_to_column[it.cell + k] = *col + k;
                        }
                    }
                    *col += it.columns;
                };
                let start_col = column;
                let idxs: Vec<usize> = if aligned {
                    (s..e).rev().collect()
                } else {
                    (s..e).collect()
                };
                for &i in &idxs {
                    emit(&self.items[i], &mut column, &mut out);
                }
                runs.push((idxs, false, start_col));
                continue;
            }
            let was_after_gutter = prev_seg_was_gutter;
            prev_seg_was_gutter = false;

            // --- Bidi within the segment. The base level is a *policy*, not a
            // guess: see BidiMode.
            let base = self.prepare_bidi_text(s, e, seg_mode, was_after_gutter, ctx, mode, bidi_enabled);
            let info = ParagraphBidiInfo::new(&self.text, base);
            if e == last_end && open_end {
                out.continues = Some(info.paragraph_level.is_rtl());
            }
            let (levels, visual_runs) = info.visual_runs(0..self.text.len());

            for run in &visual_runs {
                let rtl = levels.get(run.start).is_some_and(|l| l.is_rtl());
                out.rtl |= rtl;

                let idxs: Vec<usize> = (s..e)
                    .filter(|&i| self.items[i].bstart >= run.start && self.items[i].bstart < run.end)
                    .collect();
                if idxs.is_empty() {
                    continue;
                }
                let run_columns: usize = idxs.iter().map(|&i| self.items[i].columns).sum();

                // Within a uniform-level RTL run, logical order runs
                // right-to-left across the columns it owns.
                let mut visual = idxs.clone();
                if rtl {
                    visual.reverse();
                }
                let mut c = column;
                for &i in &visual {
                    let it = &self.items[i];
                    for k in 0..it.columns {
                        if c + k < cols {
                            out.visual_cells[c + k] = it.cell + k;
                        }
                        if it.cell + k < out.cell_to_column.len() {
                            out.cell_to_column[it.cell + k] = c + k;
                            out.rtl_cells[it.cell + k] = rtl;
                        }
                    }
                    c += it.columns;
                }

                runs.push((idxs, rtl, column));
                column += run_columns;
            }
        }

        // --- 4. Shape and place.
        for (idxs, rtl, start) in &runs {
            self.shape_run(idxs, *rtl, *start, aligned, row, fonts, &mut out);
        }
        out
    }

    /// Populate `self.text` and item byte offsets for segment `s..e`,
    /// returning the resolved base direction policy.
    #[allow(clippy::too_many_arguments)]
    fn prepare_bidi_text(
        &mut self,
        s: usize,
        e: usize,
        seg_mode: SegMode,
        was_after_gutter: bool,
        ctx: RowContext<'_>,
        mode: BidiMode,
        bidi_enabled: bool,
    ) -> Option<Level> {
        self.text.clear();
        let caret = self.caret.filter(|&i| i + 1 == e);
        let text_end = caret.unwrap_or(e);
        // The blank between two words may be what the row above left over.
        // With another at the end of that row, the two separate columns.
        let opens_row = s == 0 || (s == 1 && self.items[0].ch == ' ' && self.items[0].marks.is_empty()
            && !ctx.pre.ends_with(' '));
        let blank = |it: &Item| it.ch == ' ' && it.marks.is_empty();
        let is_barrier_at = |idx: usize| -> bool {
            let it = &self.items[idx];
            if it.ch == '\t' {
                return true;
            }
            if !crate::boxdraw::is_procedural(it.ch) {
                return false;
            }
            let prev = idx
                .checked_sub(1)
                .filter(|&p| self.items[p].marks.is_empty())
                .map(|p| self.items[p].ch);
            let next = self
                .items
                .get(idx + 1)
                .filter(|nx| nx.marks.is_empty())
                .map(|nx| nx.ch);
            !is_inline_quoted_box(it.ch, prev, next)
        };
        let leads = ctx.base.is_none()
            && (was_after_gutter
                || (0..s).rev().find(|&k| !blank(&self.items[k])).is_none_or(is_barrier_at));
        // UAX #9 HL1+HL3: for a leading technical prefix followed by an
        // RTL-resolving remainder, resolve base direction on the remainder
        // and isolate the prefix with draw-time LRI…PDI (leaving its
        // trailing space outside so it participates in RTL flow). Never
        // mutates grid cells or clipboard text.
        let mut prefix_len = 0usize;
        if ctx.rtl_align
            && seg_mode == SegMode::Normal
            && bidi_enabled
            && mode == BidiMode::Auto
            && leads
            && s < text_end
            && self.items[s..text_end].iter().any(|it| is_rtl_char(it.ch))
        {
            let slice = &self.items[s..text_end];
            let ch = |i: usize| slice.get(i).filter(|it| it.marks.is_empty()).map(|it| it.ch);
            let rtl_at = |i: usize| slice.get(i).is_some_and(|it| is_rtl_char(it.ch));
            prefix_len = leading_prefix_len(&ch, slice.len(), &rtl_at);
        }
        let base = if seg_mode == SegMode::PromptLtr {
            for i in s..text_end {
                self.items[i].bstart = self.text.len();
                let it = &self.items[i];
                self.text.push(it.ch);
                for m in &it.marks {
                    self.text.push(*m);
                }
            }
            Some(Level::ltr())
        } else if prefix_len > 0 {
            // Build remainder first to resolve paragraph direction (HL1).
            for i in s + prefix_len..text_end {
                let it = &self.items[i];
                self.text.push(it.ch);
                for m in &it.marks {
                    self.text.push(*m);
                }
            }
            let rem_base = auto_base(&self.text);
            let rem_rtl = ParagraphBidiInfo::new(&self.text, rem_base).paragraph_level.is_rtl();
            self.text.clear();
            if rem_rtl {
                // Wrap prefix (excluding trailing space) in LRI…PDI (HL3).
                let mut iso_end = s + prefix_len;
                while iso_end > s && blank(&self.items[iso_end - 1]) {
                    iso_end -= 1;
                }
                self.text.push('\u{2066}');
                for i in s..iso_end {
                    self.items[i].bstart = self.text.len();
                    let it = &self.items[i];
                    self.text.push(it.ch);
                    for m in &it.marks {
                        self.text.push(*m);
                    }
                }
                self.text.push('\u{2069}');
                for i in iso_end..text_end {
                    self.items[i].bstart = self.text.len();
                    let it = &self.items[i];
                    self.text.push(it.ch);
                    for m in &it.marks {
                        self.text.push(*m);
                    }
                }
                Some(Level::rtl())
            } else {
                for i in s..text_end {
                    self.items[i].bstart = self.text.len();
                    let it = &self.items[i];
                    self.text.push(it.ch);
                    for m in &it.marks {
                        self.text.push(*m);
                    }
                }
                Some(Level::ltr())
            }
        } else {
            for i in s..text_end {
                self.items[i].bstart = self.text.len();
                let it = &self.items[i];
                self.text.push(it.ch);
                for m in &it.marks {
                    self.text.push(*m);
                }
            }
            match mode {
                BidiMode::Auto => match ctx.base {
                    Some(rtl) if opens_row => Some(if rtl { Level::rtl() } else { Level::ltr() }),
                    _ => auto_base(&self.text),
                },
                BidiMode::ForceLtr => Some(Level::ltr()),
                BidiMode::ForceRtl => Some(Level::rtl()),
            }
        };
        if let Some(i) = caret {
            // More of what was typed last. After punctuation that is more
            // of the Arabic when the sentence goes on, as after a comma,
            // and otherwise more of the line: a closing quote ends it.
            let spaced = self.items[i - 1].ch == ' ';
            let mut typed = self.items[s..i].iter().rev().map(|it| it.ch).filter(|&ch| ch != ' ');
            let mut last = typed.next();
            if last == Some('،') || (spaced && matches!(last, Some('.' | ',' | ':' | '!' | '…'))) {
                last = typed.next().filter(|&ch| matches!(unicode_bidi::bidi_class(ch), BidiClass::R | BidiClass::AL)).or(last);
            }
            let next = match last.map(unicode_bidi::bidi_class) {
                Some(BidiClass::R | BidiClass::AL) => '\u{200F}',
                Some(BidiClass::EN) => '0',
                Some(BidiClass::AN) => '٠',
                Some(BidiClass::L) => '\u{200E}',
                _ if base.unwrap_or_else(|| ParagraphBidiInfo::new(&self.text, None).paragraph_level).is_rtl() => '\u{200F}',
                _ => '\u{200E}',
            };
            self.items[i].bstart = self.text.len();
            self.text.push(next);
        }
        base
    }

    fn layout_table_row(
        &mut self,
        row: &Row,
        cols: usize,
        fonts: &mut Fonts,
        mode: BidiMode,
        bidi_enabled: bool,
        tbl: crate::table::TableRow<'_>,
    ) -> RowLayout {
        self.pre_context.clear();
        self.post_context.clear();
        self.caret = None;

        let mut out = RowLayout {
            cell_to_column: (0..row.cells.len()).collect(),
            rtl_cells: vec![false; row.cells.len()],
            visual_cells: (0..cols).collect(),
            ..Default::default()
        };

        let map_cell = |out: &mut RowLayout, cell: usize, col: usize, rtl: bool| {
            if col < cols {
                out.visual_cells[col] = cell;
            }
            if cell < out.cell_to_column.len() {
                out.cell_to_column[cell] = col;
                out.rtl_cells[cell] = rtl;
            }
        };

        // Reversed trailing blanks fill 0..pad; reversed leading blanks fill
        // (cols - tbl.left)..cols, preserving right-side indentation.
        let pad = cols.saturating_sub(tbl.right + 1);
        for cell in (tbl.right + 1)..cols {
            let col = cols - 1 - cell;
            map_cell(&mut out, cell, col, false);
        }
        for cell in 0..tbl.left {
            let col = cols - 1 - cell;
            map_cell(&mut out, cell, col, false);
        }

        match tbl.mode {
            crate::table::TableRowMode::Align => {
                for cell in tbl.left..=tbl.right {
                    map_cell(&mut out, cell, pad + (cell - tbl.left), false);
                }
                self.items.clear();
                for cell_idx in tbl.left..=tbl.right.min(row.cells.len().saturating_sub(1)) {
                    let cell = &row.cells[cell_idx];
                    if cell.attrs.contains(Attrs::WIDE_SPACER) {
                        continue;
                    }
                    let whole = cell_idx < tbl.right
                        && row.cells.get(cell_idx + 1).is_some_and(|c| c.attrs.contains(Attrs::WIDE_SPACER));
                    let columns = if cell.attrs.contains(Attrs::WIDE_LEADING) && whole { 2 } else { 1 };
                    self.items.push(Item {
                        ch: cell.ch,
                        marks: cell.marks().to_vec(),
                        cell: cell_idx,
                        columns,
                        bstart: 0,
                    });
                }
                let n = self.items.len();
                self.layout_item_slice(0, n, pad, row, cols, fonts, mode, bidi_enabled, true, &mut out);
            }
            crate::table::TableRowMode::Mirror { is_body } => {
                out.mirror_boxdraw = true;
                let mut column = pad;
                for j in (0..tbl.borders.len()).rev() {
                    let b = tbl.borders[j];
                    map_cell(&mut out, b, column, false);
                    column += 1;
                    if j == 0 {
                        continue;
                    }
                    let s_cell = tbl.borders[j - 1] + 1;
                    let e_cell = b;
                    let slice_len = e_cell.saturating_sub(s_cell);
                    if slice_len == 0 {
                        continue;
                    }
                    if !is_body {
                        for cell in s_cell..e_cell {
                            map_cell(&mut out, cell, column, false);
                            column += 1;
                        }
                    } else {
                        self.layout_mirrored_cell(
                            row,
                            cols,
                            fonts,
                            mode,
                            bidi_enabled,
                            s_cell,
                            e_cell,
                            column,
                            &mut out,
                        );
                        column += slice_len;
                    }
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_mirrored_cell(
        &mut self,
        row: &Row,
        cols: usize,
        fonts: &mut Fonts,
        mode: BidiMode,
        bidi_enabled: bool,
        s_cell: usize,
        e_cell: usize,
        slice_col: usize,
        out: &mut RowLayout,
    ) {
        self.items.clear();
        let row_end = e_cell.min(row.cells.len());
        for cell_idx in s_cell..row_end {
            let cell = &row.cells[cell_idx];
            if cell.attrs.contains(Attrs::WIDE_SPACER) {
                continue;
            }
            let whole = cell_idx + 1 < row_end
                && row.cells.get(cell_idx + 1).is_some_and(|c| c.attrs.contains(Attrs::WIDE_SPACER));
            let columns = if cell.attrs.contains(Attrs::WIDE_LEADING) && whole { 2 } else { 1 };
            self.items.push(Item {
                ch: cell.ch,
                marks: cell.marks().to_vec(),
                cell: cell_idx,
                columns,
                bstart: 0,
            });
        }
        let n = self.items.len();
        let blank = |it: &Item| it.ch == ' ' && it.marks.is_empty();
        let lead = self.items.iter().take_while(|it| blank(it)).count();
        if lead == n {
            for (k, cell) in (s_cell..e_cell).enumerate() {
                let col = slice_col + k;
                if col < cols {
                    out.visual_cells[col] = cell;
                }
                if cell < out.cell_to_column.len() {
                    out.cell_to_column[cell] = col;
                    out.rtl_cells[cell] = false;
                }
            }
            return;
        }
        let trail = self.items[lead..].iter().rev().take_while(|it| blank(it)).count();
        let content_end = n - trail;

        self.text.clear();
        for it in &self.items[lead..content_end] {
            self.text.push(it.ch);
            for m in &it.marks {
                self.text.push(*m);
            }
        }
        let para_rtl = if !bidi_enabled {
            false
        } else {
            let base = match mode {
                BidiMode::Auto => auto_base(&self.text),
                BidiMode::ForceLtr => Some(Level::ltr()),
                BidiMode::ForceRtl => Some(Level::rtl()),
            };
            ParagraphBidiInfo::new(&self.text, base).paragraph_level.is_rtl()
        };

        let mut place_item = |idx: usize, col: &mut usize| {
            let it = &self.items[idx];
            for k in 0..it.columns {
                if *col + k < cols {
                    out.visual_cells[*col + k] = it.cell + k;
                }
                if it.cell + k < out.cell_to_column.len() {
                    out.cell_to_column[it.cell + k] = *col + k;
                    out.rtl_cells[it.cell + k] = false;
                }
            }
            *col += it.columns;
        };

        let content_cols: usize = self.items[lead..content_end].iter().map(|it| it.columns).sum();
        let mut col = slice_col;
        let (content_start, right_pad_items): (usize, (usize, usize)) = if para_rtl {
            // Keep at most 1 blank adjacent to the right border; permute
            // excess trailing and leading blanks to the left of the cell.
            let right_keep = lead.min(1);
            for idx in content_end..n {
                place_item(idx, &mut col);
            }
            for idx in right_keep..lead {
                place_item(idx, &mut col);
            }
            (col, (0, right_keep))
        } else {
            for idx in 0..lead {
                place_item(idx, &mut col);
            }
            (col, (content_end, n))
        };
        let mut rcol = content_start + content_cols;
        for idx in right_pad_items.0..right_pad_items.1 {
            place_item(idx, &mut rcol);
        }
        // Any remaining virtual cells past row.cells.len() stay mapped 1:1.
        for cell in row_end..e_cell {
            if rcol < cols {
                out.visual_cells[rcol] = cell;
            }
            rcol += 1;
        }

        self.layout_item_slice(
            lead,
            content_end,
            content_start,
            row,
            cols,
            fonts,
            mode,
            bidi_enabled,
            false,
            out,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_item_slice(
        &mut self,
        start_idx: usize,
        end_idx: usize,
        mut column: usize,
        row: &Row,
        cols: usize,
        fonts: &mut Fonts,
        mode: BidiMode,
        bidi_enabled: bool,
        allow_structured: bool,
        out: &mut RowLayout,
    ) {
        let mut segments: Vec<(usize, usize, SegMode)> = Vec::new();
        let is_barrier_char = |it: &Item| crate::boxdraw::is_procedural(it.ch) || it.ch == '\t';
        let blank = |it: &Item| it.ch == ' ' && it.marks.is_empty();
        let mut i = start_idx;
        while i < end_idx {
            let it = &self.items[i];
            let blank_run = if blank(it) {
                let mut j = i;
                while j < end_idx && blank(&self.items[j]) {
                    j += 1;
                }
                j - i
            } else {
                0
            };
            if is_barrier_char(it) || blank_run >= 2 {
                let end = if blank_run >= 2 { i + blank_run } else { i + 1 };
                segments.push((i, end, SegMode::Barrier));
                i = end;
            } else {
                let seg_start = i;
                while i < end_idx {
                    let it = &self.items[i];
                    if is_barrier_char(it) {
                        break;
                    }
                    if blank(it) {
                        let mut j = i;
                        while j < end_idx && blank(&self.items[j]) {
                            j += 1;
                        }
                        if j - i >= 2 {
                            break;
                        }
                        i = j;
                    } else {
                        i += 1;
                    }
                }
                let (mut ts, mut te) = (seg_start, i);
                while ts < te && blank(&self.items[ts]) {
                    ts += 1;
                }
                while te > ts && blank(&self.items[te - 1]) {
                    te -= 1;
                }
                if seg_start < ts {
                    segments.push((seg_start, ts, SegMode::Barrier));
                }
                if ts < te {
                    if allow_structured && bidi_enabled && mode == BidiMode::Auto {
                        let leads = self.items[start_idx..ts].iter().rev()
                            .find(|it| !blank(it))
                            .is_none_or(is_barrier_char);
                        structured_fields(&self.items, row, ts, te, leads, false, &mut segments);
                    } else {
                        segments.push((ts, te, SegMode::Normal));
                    }
                }
                if te < i {
                    segments.push((te, i, SegMode::Barrier));
                }
            }
        }

        let mut runs: Vec<(Vec<usize>, bool, usize)> = Vec::new();
        for (s, e, seg_mode) in segments {
            if seg_mode != SegMode::Normal || !bidi_enabled {
                let start_col = column;
                for it in &self.items[s..e] {
                    for k in 0..it.columns {
                        if column + k < cols {
                            out.visual_cells[column + k] = it.cell + k;
                        }
                        if it.cell + k < out.cell_to_column.len() {
                            out.cell_to_column[it.cell + k] = column + k;
                        }
                    }
                    column += it.columns;
                }
                runs.push(((s..e).collect(), false, start_col));
                continue;
            }
            self.text.clear();
            for idx in s..e {
                self.items[idx].bstart = self.text.len();
                let it = &self.items[idx];
                self.text.push(it.ch);
                for m in &it.marks {
                    self.text.push(*m);
                }
            }
            let base = match mode {
                BidiMode::Auto => auto_base(&self.text),
                BidiMode::ForceLtr => Some(Level::ltr()),
                BidiMode::ForceRtl => Some(Level::rtl()),
            };
            let info = ParagraphBidiInfo::new(&self.text, base);
            let (levels, visual_runs) = info.visual_runs(0..self.text.len());
            for run in &visual_runs {
                let rtl = levels.get(run.start).is_some_and(|l| l.is_rtl());
                out.rtl |= rtl;
                let idxs: Vec<usize> = (s..e)
                    .filter(|&idx| self.items[idx].bstart >= run.start && self.items[idx].bstart < run.end)
                    .collect();
                if idxs.is_empty() {
                    continue;
                }
                let run_columns: usize = idxs.iter().map(|&idx| self.items[idx].columns).sum();
                let mut visual = idxs.clone();
                if rtl {
                    visual.reverse();
                }
                let mut c = column;
                for &idx in &visual {
                    let it = &self.items[idx];
                    for k in 0..it.columns {
                        if c + k < cols {
                            out.visual_cells[c + k] = it.cell + k;
                        }
                        if it.cell + k < out.cell_to_column.len() {
                            out.cell_to_column[it.cell + k] = c + k;
                            out.rtl_cells[it.cell + k] = rtl;
                        }
                    }
                    c += it.columns;
                }
                runs.push((idxs, rtl, column));
                column += run_columns;
            }
        }
        for (idxs, rtl, start) in &runs {
            self.shape_run(idxs, *rtl, *start, false, row, fonts, out);
        }
    }

    /// Shape one run and place its glyphs, starting at column `start`.
    ///
    /// `idxs` is in **logical** order. rustybuzz expects its buffer in logical
    /// order and emits glyphs already reversed for a right-to-left buffer, so
    /// the characters must not be pre-reversed here. Only the order of the
    /// groups across the screen flips for RTL.
    #[allow(clippy::too_many_arguments)]
    fn shape_run(
        &mut self,
        idxs: &[usize],
        rtl: bool,
        start: usize,
        aligned: bool,
        row: &Row,
        fonts: &mut Fonts,
        out: &mut RowLayout,
    ) {
        // Split into groups of uniform font. We deliberately do NOT split on
        // colour: a colour change mid-word must not break Arabic joining, so
        // each glyph takes its colour from the cell it came from instead.
        //
        // We also break at spaces, because a space ends a cursive joining
        // group and is what `place_words` widens or narrows.
        let new_group = |slot, font, style, items| Group {
            slot, font, style, items, rtl, x: 0.0, w: 0.0,
            glyphs: Vec::new(), widths: Vec::new(), up: 0.0, down: 0.0,
        };
        let mut groups: Vec<Group> = Vec::new();
        for &i in idxs {
            let it = &self.items[i];
            let cell = &row.cells[it.cell];
            let style = Style {
                bold: cell.attrs.contains(Attrs::BOLD),
                italic: cell.attrs.contains(Attrs::ITALIC),
            };
            let caret = self.caret == Some(i);
            let (slot, font) = if caret { (Slot::Mono, fonts.face_id(Slot::Mono, style)) } else { fonts.pick(it.ch, style) };
            let breaks = it.ch == ' ' || caret;
            match groups.last_mut() {
                Some(g) if g.slot == slot && g.font == font && g.style == style && !breaks => g.items.push(i),
                _ => groups.push(new_group(slot, font, style, vec![i])),
            }
            if breaks {
                // force the next character to open a fresh group
                groups.push(new_group(slot, font, style, Vec::new()));
            }
        }
        groups.retain(|g| !g.items.is_empty());
        // Groups were built in logical order; on screen an RTL run lays them
        // out right to left. Reversing the group *list* (never the characters
        // inside a group) puts them in visual order for span assignment.
        if rtl {
            groups.reverse();
        }

        let cell_w = fonts.cell_w;

        // The columns each group owns.
        let mut x = start as f32 * cell_w;
        for g in &mut groups {
            g.x = x;
            g.w = g.items.iter().map(|&i| self.items[i].columns).sum::<usize>() as f32 * cell_w;
            x += g.w;
        }

        for g in &mut groups {
            let font = g.font;
            let px = fonts.px_for(g.slot);
            let upem = fonts.faces[font].upem;
            let scale = px / upem;

            let mut buf = self.buf.take().unwrap_or_default();
            buf.clear();

            let first = *g.items.first().unwrap();
            let last = *g.items.last().unwrap();
            let cursive = g.slot == Slot::Arabic;

            // Joining context. A cursive letter's form depends on its
            // neighbours, so a group has to be shaped knowing what sits either
            // side of it — the next display row after a soft wrap, or the other
            // half of a word split across font runs.
            //
            // rustybuzz has set_pre_context/set_post_context, but they do not
            // reach its Arabic joining pass: shaping "بالع" with "الم" as
            // post-context still yields the final form of ع. So the context is
            // shaped *with* the text and its glyphs are dropped afterwards,
            // which is the sequence the shaper would really see.
            let ctx_base = self.items.len() as u32 + 1;
            let mut pre_ctx = String::new();
            let mut post_ctx = String::new();
            if cursive {
                for i in first.saturating_sub(CONTEXT_CHARS)..first {
                    if let Some(it) = self.items.get(i) {
                        pre_ctx.push(it.ch);
                    }
                }
                if pre_ctx.is_empty() {
                    pre_ctx.push_str(&self.pre_context);
                }
                for i in last + 1..(last + 1 + CONTEXT_CHARS).min(self.items.len()) {
                    post_ctx.push(self.items[i].ch);
                }
                if post_ctx.is_empty() {
                    post_ctx.push_str(&self.post_context);
                }
            }

            for c in pre_ctx.chars() {
                buf.add(c, ctx_base);
            }

            // Cluster ids are item indices, so glyphs map straight back to
            // cells without a byte-offset table. Bidi controls take part in
            // resolution but are never shaped.
            //
            // Mirroring of paired brackets (UAX#9 L4) is left entirely to
            // rustybuzz, which applies it for right-to-left buffers. Doing it
            // here as well would cancel it back out.
            let mut any = false;
            for &i in &g.items {
                let it = &self.items[i];
                if is_bidi_control(it.ch) {
                    continue;
                }
                buf.add(it.ch, i as u32);
                any = true;
                for m in &it.marks {
                    buf.add(*m, i as u32);
                }
            }
            if !any {
                self.buf = Some(buf);
                continue;
            }
            for c in post_ctx.chars() {
                buf.add(c, ctx_base);
            }

            buf.set_direction(if rtl {
                rustybuzz::Direction::RightToLeft
            } else {
                rustybuzz::Direction::LeftToRight
            });
            if cursive {
                buf.set_script(rustybuzz::script::ARABIC);
            }
            let face = &fonts.faces[font].hb;
            let plan = fonts.plans.get(face, font, &mut buf, cursive || fonts.ligatures);
            let shaped = rustybuzz::shape_with_plan(face, plan, buf);

            let infos = shaped.glyph_infos();
            let poss = shaped.glyph_positions();

            // Drop the context glyphs, keeping the pen offsets the real glyphs
            // were shaped at so their relative positions survive.
            let is_ctx = |k: usize| infos[k].cluster >= ctx_base;
            let mut kept: Vec<(usize, f32)> = Vec::with_capacity(infos.len());
            let mut walk = 0.0f32;
            for k in 0..infos.len() {
                if !is_ctx(k) {
                    kept.push((k, walk));
                }
                walk += poss[k].x_advance as f32 * scale;
            }
            if kept.is_empty() {
                self.buf = Some(shaped.clear());
                continue;
            }
            let origin = kept[0].1;

            // Non-cursive scripts are snapped to the grid, one cluster per
            // cell. This is not optional: `cell_w` is rounded to a whole pixel
            // (Menlo advances 9.64px into a 10px cell), so laying a long Latin
            // run out with the font's own advances drifts about a third of a
            // pixel per character — nearly a full cell across an 80-column
            // status bar, which makes characters collide.
            //
            // Arabic is exempt because snapping is exactly what tears cursive
            // joins apart: a word has to be placed as one piece.
            if !cursive {
                // Glyph order is visual; cluster IDs remain logical. The next
                // glyph therefore has a *smaller* cluster ID in RTL runs.
                let mut boundaries: Vec<usize> = kept.iter()
                    .map(|&(k, _)| infos[k].cluster as usize).collect();
                boundaries.sort_unstable();
                boundaries.dedup();
                boundaries.push(*g.items.last().unwrap() + 1);
                let mut i = 0usize;
                while i < kept.len() {
                    let cl = infos[kept[i].0].cluster;
                    let mut j = i;
                    let mut adv = 0.0f32;
                    while j < kept.len() && infos[kept[j].0].cluster == cl {
                        adv += poss[kept[j].0].x_advance as f32 * scale;
                        j += 1;
                    }
                    let item = self.items.get(cl as usize).unwrap_or(&self.items[g.items[0]]);
                    // A cluster can cover several items — a ligature like `->`
                    // fuses two characters into one glyph — so its box is all
                    // the columns those items own, not just the first one's.
                    // Measuring only the first would squeeze the glyph into a
                    // single cell and overlap its neighbour.
                    let next_cl = boundaries[boundaries.binary_search(&(cl as usize)).unwrap() + 1];
                    let start = g.items.partition_point(|&ix| ix < cl as usize);
                    let end = g.items.partition_point(|&ix| ix < next_cl);
                    let mut col = out.column_of(item.cell);
                    let mut span_cols = 0;
                    for &ix in &g.items[start..end] {
                        let it = &self.items[ix];
                        col = col.min(out.column_of(it.cell));
                        span_cols += it.columns;
                    }
                    let cell_span = span_cols.max(item.columns) as f32 * cell_w;
                    // Centre the cluster in its cell so the rounding slack is
                    // split evenly rather than pushed to one side.
                    let mut pen = col as f32 * cell_w + (cell_span - adv) * 0.5;
                    // An icon is sized to the room it has, whichever cut of the
                    // font supplies it: about two cells when a blank follows,
                    // its own cell when text does.
                    if j == i + 1 && !rtl && item.columns == 1 && item.marks.is_empty() && is_icon(item.ch) {
                        let roomy = self.items.get(cl as usize + 1)
                            .map_or(true, |next| next.ch == ' ' && next.marks.is_empty());
                        let glyph = infos[kept[i].0].glyph_id as u16;
                        if let Some(icon) = fit_icon(fonts, font, glyph, px, col as f32 * cell_w, cell_w, roomy) {
                            out.glyphs.push(PositionedGlyph { cell: item.cell, ..icon });
                            i = j;
                            continue;
                        }
                    }
                    // A Powerline separator continues the cells beside it, so
                    // it spans the row's full height like the blocks do.
                    if j == i + 1 && matches!(item.ch, '\u{e0b0}'..='\u{e0d7}') {
                        let k = kept[i].0;
                        if let Some(edge) = fit_separator(fonts, font, infos[k].glyph_id as u16, px, pen) {
                            out.glyphs.push(PositionedGlyph { cell: item.cell, ..edge });
                            i = j;
                            continue;
                        }
                    }
                    for &(k, _) in &kept[i..j] {
                        let inkless = item.ch == ' ' && item.marks.is_empty();
                        if !inkless && !crate::boxdraw::is_procedural(item.ch) {
                            out.glyphs.push(PositionedGlyph {
                                font,
                                glyph: infos[k].glyph_id as u16,
                                x: pen + poss[k].x_offset as f32 * scale,
                                y: poss[k].y_offset as f32 * scale,
                                px,
                                stretch: 1.0,
                                cell: item.cell,
                            });
                        }
                        pen += poss[k].x_advance as f32 * scale;
                    }
                    i = j;
                }
                self.buf = Some(shaped.clear());
                continue;
            }

            // Advances are used verbatim, so GPOS mark anchoring places harakat
            // exactly where the font intends. The word is placed as a whole
            // once its neighbours are shaped too.
            for &(k, at) in &kept {
                let src = infos[k].cluster as usize;
                let item = self.items.get(src).unwrap_or(&self.items[g.items[0]]);
                // How far the word's ink reaches above and below the baseline.
                if let Some(ink) = face.glyph_bounding_box(rustybuzz::ttf_parser::GlyphId(infos[k].glyph_id as u16)) {
                    g.up = g.up.max((ink.y_max as f32 + poss[k].y_offset as f32) * scale);
                    g.down = g.down.max(-(ink.y_min as f32 + poss[k].y_offset as f32) * scale);
                }
                if !crate::boxdraw::is_procedural(item.ch) {
                    g.glyphs.push(PositionedGlyph {
                        font,
                        glyph: infos[k].glyph_id as u16,
                        x: at - origin + poss[k].x_offset as f32 * scale,
                        y: poss[k].y_offset as f32 * scale,
                        px,
                        stretch: 1.0,
                        cell: item.cell,
                    });
                }
            }
            // The letters of a ligature share its width.
            g.widths = vec![0.0; g.items.len()];
            for cluster in kept.chunk_by(|a, b| infos[a.0].cluster == infos[b.0].cluster) {
                let first = infos[cluster[0].0].cluster as usize;
                let next = kept.iter().map(|&(k, _)| infos[k].cluster as usize).filter(|&c| c > first).min();
                let from = g.items.partition_point(|&i| i < first);
                let to = next.map_or(g.items.len(), |n| g.items.partition_point(|&i| i < n));
                let advance: f32 = cluster.iter().map(|&(k, _)| poss[k].x_advance as f32 * scale).sum();
                for w in &mut g.widths[from..to] {
                    *w += advance / (to - from) as f32;
                }
            }
            // Some faces draw the second letter of لا over the first and give it
            // no width of its own. It still needs a place for the cursor.
            for n in 1..g.items.len() {
                if g.widths[n] == 0.0 && !is_bidi_control(self.items[g.items[n]].ch) {
                    g.widths[n - 1] *= 0.5;
                    g.widths[n] = g.widths[n - 1];
                }
            }
            self.buf = Some(shaped.clear());
        }

        // Latin letters, digits and brackets are fixed to their cells. The
        // Arabic words and spaces between two of them are spaced as a unit.
        let room = (fonts.baseline, fonts.cell_h - fonts.baseline);
        let fixed = |g: &Group| g.slot != Slot::Arabic && !self.is_space(g);
        let mut stretches: Vec<(usize, usize)> = Vec::new();
        let mut from = 0;
        while from < groups.len() {
            let to = (from..groups.len()).find(|&i| fixed(&groups[i])).unwrap_or(groups.len());
            if from < to {
                stretches.push((from, to));
            }
            from = to + 1;
        }
        // In reading order, so that room freed by closing punctuation passes
        // to the words after it.
        if rtl {
            stretches.reverse();
        }
        let mut freed = 0.0;
        let mut closed = usize::MAX;
        for (from, to) in stretches {
            let extra = if to == closed { freed } else { 0.0 };
            // Closing punctuation is drawn against the word it follows, unless
            // that would part it from text on its other side, as in the dot of
            // a file name.
            let (word, after) = (&groups[from], from.checked_sub(1).map(|i| &groups[i]));
            let closing = after.filter(|_| rtl && !self.is_space(word)).map_or(0, |g| {
                let n = g.items.iter().take_while(|&&i| self.closes(i)).count();
                let next = self.items.get(g.items[0] + n);
                let parted = n == g.items.len() && next.is_some_and(|it| !out.is_rtl(it.cell) && it.ch != ' ');
                if parted { 0 } else { n }
            });
            let shift = self.place_words(&groups[from..to], extra, closing > 0, aligned, row, cell_w, room, out);
            if closing > 0 && shift > 0.0 {
                let g = after.unwrap();
                let cells: Vec<usize> = g.items[..closing].iter().map(|&i| self.items[i].cell).collect();
                for glyph in out.glyphs.iter_mut().filter(|p| cells.contains(&p.cell)) {
                    glyph.x += shift;
                }
                for &cell in &cells {
                    let col = out.column_of(cell);
                    out.edges[col] = col as f32 * cell_w + shift;
                    if let Some(slot) = out.drawn.get_mut(col) {
                        *slot = (out.edges[col], cell_w);
                    }
                    if aligned
                        && col > 0
                        && self
                            .caret
                            .is_some_and(|ci| self.items[ci].cell == out.cell_at(col - 1))
                    {
                        if let Some(slot) = out.drawn.get_mut(col - 1) {
                            *slot = ((out.edges[col] - cell_w).max(0.0), cell_w);
                        }
                    }
                }
                if closing == g.items.len() {
                    (closed, freed) = (from - 1, shift);
                }
            }
        }
    }

    fn is_space(&self, g: &Group) -> bool {
        matches!(g.items[..], [i] if self.items[i].ch == ' ' && self.items[i].marks.is_empty())
    }

    /// Whether an item is punctuation that closes the word before it.
    fn closes(&self, i: usize) -> bool {
        let it = &self.items[i];
        it.marks.is_empty()
            && matches!(it.ch, ')' | ']' | '}' | ',' | '.' | ';' | ':' | '!' | '?' | '»' | '"' | '\'')
    }

    /// Place a stretch of Arabic words and the spaces between them.
    ///
    /// The grid gives every letter one cell, but ص is far wider than ا, so a
    /// word is almost never exactly as wide as its columns. Left at the edge of
    /// them, it adds whatever is left over to one side, so every gap on the
    /// line comes out different and most are too wide. The stretch as a whole
    /// owns a fixed width, so what is left over is shared equally among the
    /// spaces in it and beside it instead, and all of them look alike.
    ///
    /// Only when the whole stretch has more ink than room is anything made
    /// narrower, and then every word by the same factor, shared between size
    /// and width. One word at half size beside its neighbours is glaring; a
    /// line a few percent smaller and a few percent condensed is not noticed.
    ///
    /// `extra` is room to the right of the stretch that nothing uses. With
    /// `pulls`, what stands to the left will be drawn against the text; the
    /// distance it has to move is returned.
    #[allow(clippy::too_many_arguments)]
    fn place_words(
        &self,
        groups: &[Group],
        extra: f32,
        pulls: bool,
        aligned: bool,
        row: &Row,
        cell_w: f32,
        room: (f32, f32),
        out: &mut RowLayout,
    ) -> f32 {
        let (Some(first), Some(last)) = (groups.first(), groups.last()) else { return 0.0 };
        let natural: f32 = groups.iter().map(Group::width).sum();
        if natural <= 0.0 {
            return 0.0;
        }
        let (left, right) = (first.x, last.x + last.w);
        let (start, end) = ((left / cell_w).round() as usize, (right / cell_w).round() as usize);
        let right = right + extra;
        let cols = out.visual_cells.len();
        let blank = |col: usize| row.cells.get(out.cell_at(col)).is_none_or(|c| c.ch == ' ');

        // Stacked marks reach past a row sized for plain letters. They may
        // spill a little into the rows beside it; past that the stretch is
        // drawn smaller, in steps, until its tallest word fits.
        let spill = (room.0 + room.1) * MARK_SPILL;
        let tall = groups.iter().fold(1.0f32, |fit, g| {
            let within = |ink: f32, room: f32| if ink > room + spill { (room + spill) / ink } else { 1.0 };
            fit.min(within(g.up, room.0)).min(within(g.down, room.1))
        });
        let tall = if tall < 1.0 { ((tall * 16.0).floor() / 16.0).max(0.5) } else { 1.0 };
        let ink = natural * tall;

        // Text starts at the left margin and stays against whatever it
        // touches, as in تقرير.pdf. A blank beside it is one more space.
        let spaces = groups.iter().filter(|g| self.is_space(g)).count() as f32;
        let before = if start > 0 && blank(start - 1) { 1.0 } else { 0.0 };
        let indent_right = aligned && end < cols && (end..cols).all(blank);
        let after = if end < cols && blank(end) && !indent_right { 1.0 } else { 0.0 };
        // Two blanks end a field, and so does the end of the row. Right-side
        // blanks on a right-aligned row are leading indentation, not end-of-field.
        let ends_field = !aligned && end < cols && (end..cols.min(end + 2)).all(blank);

        // The text stays beside the cursor on its left.
        let typing = start > 0 && self.caret.is_some_and(|i| self.items[i].cell == out.cell_at(start - 1));

        let slack = right - left - spaces * cell_w - ink;
        let mut shift = 0.0;
        let (mut x, gap, k);
        if slack >= 0.0 {
            let shares = spaces + before + after;
            let share = (slack / shares.max(1.0)).min((MAX_GAP - 1.0) * cell_w);
            // What is left goes where it shows least: after the end of the
            // field, or else into a blank or the margin, or else to both sides.
            let rest = slack - share * shares;
            let (takes_left, takes_right) = (before > 0.0 || (start == 0 && after == 0.0), after > 0.0);
            let rest_left = match (takes_left, takes_right) {
                _ if ends_field || (typing && !aligned) => 0.0,
                _ if pulls || (aligned && takes_left) => rest,
                (true, false) => rest,
                (false, true) => 0.0,
                _ => rest * 0.5,
            };
            x = left + before * share + rest_left;
            if pulls {
                shift = rest_left;
            }
            gap = cell_w + share;
            k = tall;
        } else {
            // Too dense for full spaces. Narrow them, and past that set the
            // whole stretch smaller.
            let give = (spaces * (1.0 - MIN_GAP) + (before + after) * OVERHANG) * cell_w;
            let used = if give > 0.0 { (-slack / give).min(1.0) } else { 0.0 };
            k = ((right - left - spaces * cell_w + give * used) / natural).min(tall);
            gap = cell_w * (1.0 - used * (1.0 - MIN_GAP));
            // Letters reach into the blanks beside them, but not over the cursor.
            x = if typing && after > 0.0 { left } else { left - before * used * OVERHANG * cell_w };
        }
        // Quantised so a row of condensed words shares cached glyphs. Narrowing
        // is shared between size and width, as far as the row's height allows.
        let stretch = if k < tall { ((k.sqrt().max(k / tall)) * 32.0).round() / 32.0 } else { 1.0 };
        let size = k / stretch;

        if out.edges.is_empty() {
            out.edges = (0..=cols).map(|c| c as f32 * cell_w).collect();
            out.drawn = (0..cols).map(|c| (c as f32 * cell_w, cell_w)).collect();
        }
        let text_left = x;
        if shift > 0.0 {
            out.edges[start] = left + shift;
        }
        if aligned && typing && slack >= 0.0 && start > 0 {
            out.edges[start] = text_left;
            out.drawn[start - 1] = ((text_left - cell_w).max(0.0), cell_w);
        }
        for g in groups {
            let space = self.is_space(g);
            out.glyphs.extend(g.glyphs.iter().map(|p| PositionedGlyph {
                x: x + p.x * k,
                y: p.y * size,
                px: p.px * size,
                stretch,
                ..*p
            }));
            for n in 0..g.items.len() {
                let n = if g.rtl { g.items.len() - 1 - n } else { n };
                let col = out.column_of(self.items[g.items[n]].cell);
                // The outer edges belong to what stands beside the stretch, so
                // columns leave no holes.
                if col > start && col < end {
                    out.edges[col] = x.clamp(left, right);
                }
                let width = if space { gap } else { g.widths.get(n).copied().unwrap_or(0.0) * k };
                if let Some(slot) = out.drawn.get_mut(col) {
                    *slot = (x, width);
                }
                x += width;
            }
        }
        // The blanks someone typing would be on stay with the text.
        if ends_field && x < right {
            out.drawn[end] = (x, cell_w);
            if let Some(next) = out.drawn.get_mut(end + 1) {
                *next = (x + gap, cell_w);
            }
        }
        shift
    }
}

/// Icon fonts keep their symbols in the private use areas. Powerline
/// separators are left out: they join the cells beside them.
fn is_icon(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xE09F | 0xE0D8..=0xF8FF | 0xF0000..=0xFFFFD)
}

/// Width an icon may take when a blank follows it, in cells.
const ICON_ROOM: f32 = 1.5;
/// Icons drawn for one cell are enlarged no further than this.
const ICON_GROWTH: f32 = 2.0;

/// Place an icon by its ink: centred on the text line, scaled to the cell it
/// owns or, with `roomy`, into the blank after it.
fn fit_icon(fonts: &Fonts, font: usize, glyph: u16, px: f32, left: f32, cell_w: f32, roomy: bool) -> Option<PositionedGlyph> {
    let face = &fonts.faces[font];
    let ink = face.hb.glyph_bounding_box(rustybuzz::ttf_parser::GlyphId(glyph))?;
    let em = px / face.upem;
    let (width, height) = ((ink.x_max - ink.x_min) as f32 * em, (ink.y_max - ink.y_min) as f32 * em);
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let text = &fonts.faces[fonts.face_id(Slot::Mono, Style::default())];
    let line = (text.ascent - text.descent) * fonts.size_px;
    let room = if roomy { cell_w * ICON_ROOM } else { cell_w };
    let fit = (room / width).min(line * 0.9 / height);
    let k = fit.min(if roomy { ICON_GROWTH } else { 1.0 });
    let middle = (text.ascent + text.descent) * 0.5 * fonts.size_px;
    Some(PositionedGlyph {
        font,
        glyph,
        x: left + ((cell_w - width * k) * 0.5).max(0.0) - ink.x_min as f32 * em * k,
        y: middle - (ink.y_min + ink.y_max) as f32 * 0.5 * em * k,
        px: px * k,
        stretch: 1.0,
        cell: 0,
    })
}

/// Stretch a separator's ink over the row's height, keeping its width.
fn fit_separator(fonts: &Fonts, font: usize, glyph: u16, px: f32, pen: f32) -> Option<PositionedGlyph> {
    let face = &fonts.faces[font];
    let ink = face.hb.glyph_bounding_box(rustybuzz::ttf_parser::GlyphId(glyph))?;
    let em = px / face.upem;
    let height = (ink.y_max - ink.y_min) as f32 * em;
    if height <= 0.0 {
        return None;
    }
    let k = fonts.cell_h / height;
    Some(PositionedGlyph {
        font,
        glyph,
        x: pen,
        y: fonts.baseline - fonts.cell_h - ink.y_min as f32 * em * k,
        px: px * k,
        stretch: (1.0 / k).clamp(0.25, 1.25),
        cell: 0,
    })
}

/// How far marks may reach into a neighbouring row, as a share of the row.
const MARK_SPILL: f32 = 0.2;

/// Return the `(start, end)` item range of the single reorderable segment when
/// `segments` is eligible for `rtl_align`:
/// - one standalone normal segment,
/// - optionally preceded by blank-only leading indentation,
/// - or flanked by decorative horizontal-line borders (`─`, `━`, `═` and spaces).
///
/// Rejects multi-column spaced tables, vertical pipes, corners/tees, tabs, and
/// stray trailing rule gutters.
fn rtl_align_target(
    items: &[Item],
    segments: &[(usize, usize, SegMode)],
    prev_left_aligned: bool,
) -> Option<(usize, usize)> {
    let is_blank = |it: &Item| it.ch == ' ' && it.marks.is_empty();
    let is_horiz_rule = |it: &Item| matches!(it.ch, '─' | '━' | '═') && it.marks.is_empty();
    let mut normal_idx: Option<usize> = None;
    let mut has_leading_rule = false;
    let mut has_trailing_rule = false;

    for (idx, &(s, e, seg_mode)) in segments.iter().enumerate() {
        match seg_mode {
            SegMode::PromptLtr => return None,
            SegMode::Normal => {
                if normal_idx.replace(idx).is_some() {
                    return None;
                }
                continue;
            }
            SegMode::Barrier => {}
        }
        let seg = &items[s..e];
        if !seg.iter().all(|it| is_blank(it) || is_horiz_rule(it)) {
            return None;
        }
        if seg.iter().any(is_horiz_rule) {
            if normal_idx.is_none() {
                has_leading_rule = true;
            } else {
                has_trailing_rule = true;
            }
        }
    }

    let ni = normal_idx?;
    let has_leading_indent = ni > 0 && segments[..ni].iter().all(|&(s, e, _)| items[s..e].iter().all(is_blank));
    if prev_left_aligned && has_leading_indent && !has_leading_rule && !has_trailing_rule {
        return None;
    }
    let has_trailing = ni + 1 < segments.len();
    if has_trailing && !has_trailing_rule {
        return None;
    }
    // Reject trailing-only rules separated by >= 2 spaces (looks like a gutter).
    if has_trailing_rule && !has_leading_rule
        && segments[ni + 1..].iter().any(|&(s, e, _)| e - s >= 2 && items[s..e].iter().all(is_blank))
    {
        return None;
    }
    let (s, e, _) = segments[ni];
    Some((s, e))
}
