//! Closed-frame RTL box-drawing table detector (opt-in, default `Off`).
//!
//! Scans a bounded window around the visible viewport (including scrollback)
//! using [`crate::boxdraw::arms`] directly so no Unicode tables are duplicated.
//! Zero grid mutation: `Cell`, `Row`, and `Terminal` are untouched.

use crate::boxdraw;
use crate::grid::{Attrs, Row};
use crate::term::Terminal;
use unicode_bidi::BidiClass;

/// Maximum rows scanned above/below the viewport and maximum height of one table.
pub const MAX_TABLE_ROWS: usize = 128;

/// Opt-in policy for standalone closed RTL box-drawing tables.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum RtlTables {
    /// Default: Tier 1 per-cell HL4 isolation only (100% baseline behavior).
    #[default]
    Off,
    /// Mode A: Right-align closed RTL table blocks intact (uniform column shift,
    /// no column reversal, no HL6 glyph mirroring).
    Align,
    /// Mode B: Block right-align + reverse table columns right-to-left + UAX #9 HL6
    /// render-time box-drawing mirroring + right-hugging padding for RTL cells.
    Mirror,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum TableRowMode {
    Align,
    Mirror { is_body: bool },
}

#[derive(Clone, Copy, Debug)]
pub struct TableRow<'a> {
    pub mode: TableRowMode,
    /// Left and right outer border columns of the closed table (inclusive).
    pub left: usize,
    pub right: usize,
    /// Sorted column border indices `[left, ..., right]` (used when mirroring).
    pub borders: &'a [usize],
}

#[derive(Clone, Debug)]
struct TableSpan {
    top_abs: isize,
    bot_abs: isize,
    left: usize,
    right: usize,
    borders: Vec<usize>,
    mirror: bool,
    is_body: Vec<bool>,
}

/// Detected closed RTL tables intersecting a viewport frame.
#[derive(Clone, Debug, Default)]
pub struct DetectedTables {
    spans: Vec<TableSpan>,
}

impl DetectedTables {
    pub fn row_for(&self, abs: isize) -> Option<TableRow<'_>> {
        for span in &self.spans {
            if abs >= span.top_abs && abs <= span.bot_abs {
                let idx = (abs - span.top_abs) as usize;
                let mode = if span.mirror {
                    TableRowMode::Mirror {
                        is_body: span.is_body.get(idx).copied().unwrap_or(false),
                    }
                } else {
                    TableRowMode::Align
                };
                return Some(TableRow {
                    mode,
                    left: span.left,
                    right: span.right,
                    borders: &span.borders,
                });
            }
        }
        None
    }
}

enum RowKind {
    TopCap { left: usize, right: usize, borders: Vec<usize> },
    BotCap { left: usize, right: usize, borders: Vec<usize> },
    Divider { left: usize, right: usize, borders: Vec<usize>, has_mismatch: bool },
    Body { left: usize, right: usize, borders: Vec<usize>, has_inner_box: bool },
}

fn is_blank_cell(row: &Row, col: usize) -> bool {
    match row.cells.get(col) {
        None => true,
        Some(c) => c.ch == ' ' && c.marks().is_empty() && !c.attrs.contains(Attrs::WIDE_SPACER),
    }
}

fn arm_at(row: &Row, col: usize) -> Option<boxdraw::Arms> {
    let cell = row.cells.get(col)?;
    if !cell.marks().is_empty() || cell.attrs.contains(Attrs::WIDE_SPACER) {
        return None;
    }
    boxdraw::arms(cell.ch)
}

fn classify_row(row: &Row, cols: usize) -> Option<RowKind> {
    let end = row.cells.len().min(cols);
    let left = (0..end).find(|&c| !is_blank_cell(row, c))?;
    let right = (left..end).rev().find(|&c| !is_blank_cell(row, c))?;
    if right - left < 2 {
        return None;
    }
    let l_arm = arm_at(row, left)?;
    let r_arm = arm_at(row, right)?;

    // Top Cap: ┌ ... ┐
    if l_arm.down > 0 && l_arm.right > 0 && l_arm.up == 0 && l_arm.left == 0
        && r_arm.down > 0 && r_arm.left > 0 && r_arm.up == 0 && r_arm.right == 0
    {
        let mut borders = vec![left];
        for c in (left + 1)..right {
            let a = arm_at(row, c)?;
            if a.left == 0 || a.right == 0 || a.up > 0 {
                return None;
            }
            if a.down > 0 {
                borders.push(c);
            }
        }
        borders.push(right);
        return Some(RowKind::TopCap { left, right, borders });
    }

    // Bottom Cap: └ ... ┘
    if l_arm.up > 0 && l_arm.right > 0 && l_arm.down == 0 && l_arm.left == 0
        && r_arm.up > 0 && r_arm.left > 0 && r_arm.down == 0 && r_arm.right == 0
    {
        let mut borders = vec![left];
        for c in (left + 1)..right {
            let a = arm_at(row, c)?;
            if a.left == 0 || a.right == 0 || a.down > 0 {
                return None;
            }
            if a.up > 0 {
                borders.push(c);
            }
        }
        borders.push(right);
        return Some(RowKind::BotCap { left, right, borders });
    }

    // Divider: ├ ... ┤
    if l_arm.up > 0 && l_arm.down > 0 && l_arm.right > 0 && l_arm.left == 0
        && r_arm.up > 0 && r_arm.down > 0 && r_arm.left > 0 && r_arm.right == 0
    {
        let mut borders = vec![left];
        let mut has_mismatch = false;
        for c in (left + 1)..right {
            let a = arm_at(row, c)?;
            if a.left == 0 || a.right == 0 {
                return None;
            }
            if a.up > 0 && a.down > 0 {
                borders.push(c);
            } else if a.up > 0 || a.down > 0 {
                // Mixed tee (┬ or ┴) signals a merged/colspan boundary.
                has_mismatch = true;
            }
        }
        borders.push(right);
        return Some(RowKind::Divider { left, right, borders, has_mismatch });
    }

    // Body: │ ... │
    if l_arm.up > 0 && l_arm.down > 0 && l_arm.left == 0 && l_arm.right == 0
        && r_arm.up > 0 && r_arm.down > 0 && r_arm.left == 0 && r_arm.right == 0
    {
        let mut borders = vec![left];
        let mut has_inner_box = false;
        for c in (left + 1)..right {
            if let Some(a) = arm_at(row, c) {
                if a.up > 0 && a.down > 0 && a.left == 0 && a.right == 0 {
                    borders.push(c);
                } else {
                    has_inner_box = true;
                }
            }
        }
        borders.push(right);
        return Some(RowKind::Body { left, right, borders, has_inner_box });
    }

    None
}

fn row_has_prompt(row: &Row) -> bool {
    row.cells.iter().any(|c| c.attrs.contains(Attrs::PROMPT))
}

fn row_overlaps_image(term: &Terminal, abs: isize, left: usize, right: usize, cell_h: f32) -> bool {
    if term.images.is_empty() || abs < 0 {
        return false;
    }
    let row_line = term.grid.scrolled.saturating_sub(term.grid.scrollback.len() as u64) + abs as u64;
    let h = cell_h.max(1.0);
    for placed in &term.images {
        if placed.on_alt {
            continue;
        }
        let img_rows = ((placed.image.height as f32 / h).ceil() as u64).max(1);
        if row_line < placed.line || row_line >= placed.line.saturating_add(img_rows) {
            continue;
        }
        if placed.cell_w <= 0.0 {
            return true;
        }
        let img_cols = ((placed.image.width as f32 / placed.cell_w).ceil() as usize).max(1);
        let img_right = placed.col.saturating_add(img_cols - 1);
        if placed.col <= right && img_right >= left {
            return true;
        }
    }
    false
}

fn count_bidi(row: &Row, left: usize, right: usize) -> (usize, usize) {
    let mut rtl = 0usize;
    let mut ltr = 0usize;
    let end = right.min(row.cells.len());
    for cell in row.cells.iter().take(end).skip(left + 1) {
        if cell.attrs.contains(Attrs::WIDE_SPACER) || boxdraw::is_procedural(cell.ch) {
            continue;
        }
        match unicode_bidi::bidi_class(cell.ch) {
            BidiClass::R | BidiClass::AL => rtl += 1,
            BidiClass::L => ltr += 1,
            _ => {}
        }
    }
    (rtl, ltr)
}

/// Detect closed standalone RTL tables intersecting `[first_abs..=last_abs]`.
pub fn detect(
    term: &Terminal,
    mode: RtlTables,
    first_abs: isize,
    last_abs: isize,
    bidi_on: bool,
    cell_h: f32,
) -> DetectedTables {
    let mut out = DetectedTables::default();
    if mode == RtlTables::Off || !bidi_on || term.grid.in_alt() {
        return out;
    }
    let total = term.grid.total_lines() as isize;
    if total < 3 {
        return out;
    }
    let cols = term.grid.cols;
    let scan_start = first_abs.saturating_sub(MAX_TABLE_ROWS as isize).max(0);
    let scan_end = last_abs.saturating_add(MAX_TABLE_ROWS as isize).min(total - 1);

    let mut abs = scan_start;
    while abs <= scan_end {
        let Some(top_row) = term.grid.line(abs) else {
            abs += 1;
            continue;
        };
        if top_row.wrapped || row_has_prompt(top_row) || (abs > 0 && term.grid.runs_on(abs - 1)) {
            abs += 1;
            continue;
        }
        let Some(RowKind::TopCap { left, right, borders: top_borders }) = classify_row(top_row, cols) else {
            abs += 1;
            continue;
        };
        if row_overlaps_image(term, abs, left, right, cell_h) {
            abs += 1;
            continue;
        }

        let max_bot = (abs + MAX_TABLE_ROWS as isize - 1).min(scan_end);
        let mut is_body = vec![false];
        let mut mirror_ok = mode == RtlTables::Mirror;
        let mut body_count = 0usize;
        let mut table_rtl = 0usize;
        let mut table_ltr = 0usize;
        let mut header_rtl = 0usize;
        let mut closed_at = None;
        let mut restart_at = abs + 1;

        for r in (abs + 1)..=max_bot {
            let Some(row) = term.grid.line(r) else {
                restart_at = r + 1;
                break;
            };
            if row.wrapped || row_has_prompt(row) || row_overlaps_image(term, r, left, right, cell_h) {
                restart_at = r + 1;
                break;
            }
            match classify_row(row, cols) {
                Some(RowKind::Body { left: rl, right: rr, borders, has_inner_box })
                    if rl == left && rr == right =>
                {
                    if has_inner_box || borders != top_borders {
                        mirror_ok = false;
                    }
                    let (rtl, ltr) = count_bidi(row, left, right);
                    if body_count == 0 {
                        header_rtl = rtl;
                    }
                    body_count += 1;
                    table_rtl += rtl;
                    table_ltr += ltr;
                    is_body.push(true);
                }
                Some(RowKind::Divider { left: rl, right: rr, borders, has_mismatch })
                    if rl == left && rr == right =>
                {
                    if has_mismatch || borders != top_borders {
                        mirror_ok = false;
                    }
                    is_body.push(false);
                }
                Some(RowKind::BotCap { left: rl, right: rr, borders })
                    if rl == left && rr == right =>
                {
                    if borders != top_borders {
                        mirror_ok = false;
                    }
                    is_body.push(false);
                    closed_at = Some(r);
                    restart_at = r + 1;
                    break;
                }
                Some(RowKind::TopCap { .. }) => {
                    restart_at = r;
                    break;
                }
                _ => {
                    restart_at = r + 1;
                    break;
                }
            }
        }

        if let Some(bot_abs) = closed_at {
            let passes_gates = bot_abs - abs >= 2
                && body_count >= 1
                && table_rtl > 0
                && table_rtl >= table_ltr
                && header_rtl > 0;
            if passes_gates && bot_abs >= first_abs && abs <= last_abs {
                out.spans.push(TableSpan {
                    top_abs: abs,
                    bot_abs,
                    left,
                    right,
                    borders: top_borders,
                    mirror: mirror_ok,
                    is_body,
                });
            }
        }
        abs = restart_at;
    }

    out
}
