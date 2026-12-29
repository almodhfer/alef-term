//! Terminal state: VT/ANSI interpretation on top of the logical grid.

use crate::color::{Color, Rgb};
use crate::grid::{Attrs, Cell, Grid, Row, Screen};
use crate::kitty_graphics::{Command, Delete, Placement};
use std::sync::Arc;
use unicode_normalization::UnicodeNormalization;
use unicode_width::UnicodeWidthChar;
use vte::{Params, Perform};

/// An image placed on the screen, pinned to the absolute line it was drawn on.
pub struct Placed {
    /// Absolute line (grid.scrolled + screen row) of the image's top edge.
    pub line: u64,
    /// Column of its left edge.
    pub col: usize,
    /// Cell width in pixels at the time it was placed.
    pub cell_w: f32,
    pub image: Arc<crate::sixel::Image>,
    /// Drawn by a full-screen program, and gone when it leaves.
    pub on_alt: bool,
    /// The image and placement ids a program gave it, kitty protocol only.
    pub ids: Option<(u32, u32)>,
    /// Hides whatever is behind it.
    opaque: bool,
}

impl Placed {
    /// Nothing of `other` can be seen while this is drawn over it.
    pub fn covers(&self, other: &Placed) -> bool {
        self.opaque && self.on_alt == other.on_alt && (self.line, self.col) == (other.line, other.col)
            && other.image.width <= self.image.width && other.image.height <= self.image.height
    }

    /// Rows it reaches down, for cells `cell_h` pixels tall.
    pub(crate) fn rows(&self, cell_h: f32) -> u64 {
        ((self.image.height as f32 / cell_h).ceil() as u64).max(1)
    }
}

/// Pixels kept for the pictures of one session. Past this the oldest go, so a
/// long session of plots or video cannot fill memory.
const MAX_IMAGE_BYTES: usize = 128 << 20;
const MAX_IMAGES: usize = 256;
/// Pictures kept behind another that hides them.
const MAX_COVERED: usize = 4;

bitflags::bitflags! {
    /// DEC private and ANSI modes we actually act on.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct Modes: u32 {
        const AUTOWRAP        = 1 << 0;  // DECAWM  (?7)
        const CURSOR_VISIBLE  = 1 << 1;  // DECTCEM (?25)
        const ORIGIN          = 1 << 2;  // DECOM   (?6)
        const APP_CURSOR      = 1 << 3;  // DECCKM  (?1)
        const APP_KEYPAD      = 1 << 4;  // DECNKM  (?66)
        const BRACKETED_PASTE = 1 << 5;  // (?2004)
        const MOUSE_CLICK     = 1 << 6;  // (?1000)
        const MOUSE_DRAG      = 1 << 7;  // (?1002)
        const MOUSE_MOTION    = 1 << 8;  // (?1003)
        const MOUSE_SGR       = 1 << 9;  // (?1006)
        const FOCUS_EVENTS    = 1 << 10; // (?1004)
        const REVERSE_VIDEO   = 1 << 11; // DECSCNM (?5)
        const INSERT          = 1 << 12; // IRM     (4)
        const LNM             = 1 << 13; // (20) newline mode
        /// Terminal bidi: reorder rows for display (our own default-on mode,
        /// toggled by the private mode ?8888 so scripts can opt out).
        const BIDI            = 1 << 14;
        /// Turn the wheel into cursor keys on the alternate screen (?1007).
        const ALT_SCROLL      = 1 << 15;
        /// Synchronized output (?2026): hold frames until the update is done.
        const SYNC_OUTPUT     = 1 << 16;
        /// Report light/dark changes unasked (?2031), so programs such as
        /// herdr can follow a theme switch.
        const COLOR_SCHEME_UPDATES = 1 << 17;
    }
}

impl Default for Modes {
    fn default() -> Self {
        Modes::AUTOWRAP | Modes::CURSOR_VISIBLE | Modes::BIDI | Modes::ALT_SCROLL
    }
}

/// Base paragraph direction policy for rendering.
///
/// Auto detects prose direction within each fixed-column field. Shell prompt
/// prefixes and path-like tokens keep an LTR base (see `layout`), so inserting
/// an English word into Arabic prose does not reverse the sentence around it.
/// Forced modes remain available for applications with their own conventions.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum BidiMode {
    /// Base level pinned to LTR; RTL runs still reorder within the line.
    ForceLtr,
    /// Base level pinned to RTL: the whole screen reads right-to-left.
    ForceRtl,
    /// Detect per field, preserving common shell prefixes and paths.
    #[default]
    Auto,
}

/// Cursor shape, from DECSCUSR (`CSI Ps SP q`) or the configuration.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// What an application asked the cursor to look like.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CursorStyle {
    pub shape: CursorShape,
    /// `None` when the application has not said, so the configuration decides.
    pub blink: Option<bool>,
}

/// A desktop notification a program asked for (OSC 9, 777 or 99). An empty
/// title leaves the choice to the UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
}

/// Bounds on what one program can ask to show: a runaway sequence must not
/// grow memory or bury the desktop.
const NOTIFY_TITLE_MAX: usize = 256;
const NOTIFY_BODY_MAX: usize = 1024;
const NOTIFY_QUEUE_MAX: usize = 8;

pub struct Terminal {
    pub grid: Grid,
    pub modes: Modes,
    /// Colours: owned here so OSC 4/10/11/12 can change and report them.
    pub palette: crate::color::Palette,
    /// The configured colours, restored by OSC 104/110/111/112.
    default_palette: crate::color::Palette,
    pub cursor_style: CursorStyle,
    /// BEL characters received since the UI last looked.
    pub bells: u32,
    /// Absolute lines where a shell said a prompt starts (OSC 133 A), oldest
    /// first, for jumping between commands. Read through `prompt_lines`.
    prompts: Vec<u64>,
    /// Absolute (line, col) where the active OSC 133;A prompt began, and whether
    /// it is a right prompt (`k=r`). Stamped onto grid cells as `Attrs::PROMPT`
    /// only when matching `OSC 133;B` arrives, so partial emitters that send `A`
    /// without `B` never corrupt input.
    prompt_start: Option<(u64, usize, bool)>,
    /// True after a valid primary `OSC 133;A .. 133;B` until `133;C`/`D` or
    /// screen transition. Lets ZLE redraws on `SIGWINCH` / `Ctrl+L` (which emit
    /// `\r` / `CSI J` + prompt + `133;B` without re-running `precmd`'s `133;A`)
    /// re-stamp `Attrs::PROMPT`.
    prompt_active: Option<(u64, usize)>,
    /// Start of a prompt-phase redraw recorded on `CSI J` (so multi-line prompts
    /// and `Ctrl+L` screen clears stamp from the first redrawn line).
    prompt_redraw_start: Option<(u64, usize)>,
    /// The shell's working directory, when it reports it (OSC 7), for
    /// opening new windows in the same place.
    pub cwd: Option<String>,
    pub bidi_mode: BidiMode,
    pub title: String,
    /// Bytes to send back up the PTY (device reports, mouse, focus events).
    pub replies: Vec<u8>,
    /// Set whenever the visible content changed and a redraw is needed.
    pub damaged: bool,
    /// Images placed by sixel, pinned to the absolute line they were drawn on
    /// so they scroll with their text.
    pub images: Vec<Placed>,
    /// Kitty graphics protocol state.
    graphics: crate::kitty_graphics::Decoder,
    /// Buffer for the DCS payload currently being collected.
    dcs: Vec<u8>,
    /// True while the collected DCS is a sixel sequence we intend to decode.
    dcs_is_sixel: bool,
    /// Kitty keyboard protocol flag stack. Applications push a set of flags
    /// while they want richer key reporting and pop it on exit, so nesting
    /// (an editor inside a multiplexer) restores the outer program's mode.
    kitty_keyboard: Vec<u8>,
    /// Text an application asked to place on the clipboard via OSC 52. The UI
    /// drains this; reads are refused, see `osc_dispatch`.
    pub clipboard_write: Option<String>,
    /// Notifications waiting for the UI, oldest first.
    pub notifications: Vec<Notification>,
    /// An OSC 99 notification still receiving chunks, with its id.
    kitty_notification: Option<(String, Notification)>,
    /// Full resets so far. Nothing on screen before one is there after it.
    pub resets: u64,
    /// The last character printed, for REP to repeat.
    last_char: Option<char>,
    /// Current OSC 8 hyperlink, applied to printed cells.
    link: Option<Arc<str>>,
    /// True when charset G0 is the DEC line-drawing set (ESC ( 0).
    dec_graphics: bool,
    tab_stops: Vec<bool>,
    /// Pixel size of a cell, needed to lay images out in rows.
    cell_px: (f32, f32),
}

impl Terminal {
    pub fn new(rows: usize, cols: usize, scrollback: usize) -> Self {
        Terminal {
            grid: Grid::new(rows, cols, scrollback),
            modes: Modes::default(),
            palette: crate::color::Palette::dark(),
            default_palette: crate::color::Palette::dark(),
            cursor_style: CursorStyle::default(),
            bells: 0,
            prompts: Vec::new(),
            prompt_start: None,
            prompt_active: None,
            prompt_redraw_start: None,
            cwd: None,
            bidi_mode: BidiMode::default(),
            title: String::from("alef-term"),
            replies: Vec::new(),
            damaged: true,
            images: Vec::new(),
            graphics: Default::default(),
            dcs: Vec::new(),
            dcs_is_sixel: false,
            kitty_keyboard: Vec::new(),
            clipboard_write: None,
            notifications: Vec::new(),
            kitty_notification: None,
            resets: 0,
            last_char: None,
            link: None,
            dec_graphics: false,
            tab_stops: default_tabs(cols),
            cell_px: (8.0, 16.0),
        }
    }

    /// Currently active kitty keyboard flags, 0 when the protocol is off.
    #[inline]
    pub fn kitty_flags(&self) -> u8 {
        self.kitty_keyboard.last().copied().unwrap_or(0)
    }

    /// Handle an APC payload — currently only the kitty graphics protocol.
    pub fn handle_apc(&mut self, payload: &[u8]) {
        let (command, reply) = self.graphics.feed(payload);
        self.replies.extend_from_slice(reply.as_bytes());
        match command {
            Command::Display(image, placement) => {
                if let Some((id, _)) = placement.ids.filter(|_| placement.sent) {
                    self.images.retain(|p| p.ids.is_none_or(|(i, _)| i != id));
                }
                let image = self.fit_to_cells(image, &placement);
                self.place_image(image, placement.ids, placement.moves_cursor);
            }
            Command::Delete(Delete::All) => self.images.clear(),
            Command::Delete(Delete::Id(id, placement)) => self.images.retain(|p| {
                !p.ids.is_some_and(|(i, n)| i == id && (placement == 0 || n == placement))
            }),
            Command::None => return,
        }
        self.damaged = true;
    }

    /// Resize an image to the columns and rows the program asked for. With only
    /// one of them, the other keeps the picture's proportions.
    fn fit_to_cells(&self, image: Arc<crate::sixel::Image>, p: &Placement) -> Arc<crate::sixel::Image> {
        let (w, h) = (image.width as f32, image.height as f32);
        let across = p.columns.map(|c| c as f32 * self.cell_px.0);
        let down = p.rows.map(|r| r as f32 * self.cell_px.1);
        let (to_w, to_h) = match (across, down) {
            (None, None) => return image,
            (Some(x), Some(y)) => (x, y),
            (Some(x), None) => (x, x * h / w),
            (None, Some(y)) => (y * w / h, y),
        };
        let (to_w, to_h) = (to_w.round().max(1.0), to_h.round().max(1.0));
        if (to_w, to_h) == (w, h) || to_w * to_h > crate::kitty_graphics::MAX_PIXELS as f32 {
            return image;
        }
        Arc::new(image.scaled(to_w as u32, to_h as u32))
    }

    /// Place a decoded image at the cursor and, normally, advance past it.
    fn place_image(&mut self, image: Arc<crate::sixel::Image>, ids: Option<(u32, u32)>, moves_cursor: bool) {
        let (cell_w, cell_h) = self.cell_px;
        let col = self.grid.screen.cursor.col;
        let line = self.grid.scrolled + self.grid.screen.cursor.row as u64;
        let on_alt = self.grid.in_alt();

        let new = Placed { line, col, cell_w, opaque: image.is_opaque(), image, on_alt, ids };
        let rows_tall = new.rows(cell_h);
        // A picture drawn over an earlier one replaces it, as each frame of a
        // video or a refreshed plot does, unless it can be taken away again by
        // an id of its own. A placement shown again moves.
        self.images.retain(|p| {
            let replaced = (ids.is_none() || p.ids == ids) && new.covers(p);
            let moved = ids.is_some_and(|(_, placement)| placement != 0) && p.ids == ids;
            !replaced && !moved
        });
        // Only a few are kept behind it, for a program that takes it away again.
        // One that numbers the frames of a video never does.
        let mut extra = self.images.iter().filter(|p| new.covers(p)).count().saturating_sub(MAX_COVERED);
        self.images.retain(|p| {
            let drop = extra > 0 && new.covers(p);
            extra -= drop as usize;
            !drop
        });
        self.images.push(new);
        let mut bytes: usize = self.images.iter().map(|p| p.image.rgba.len()).sum();
        while self.images.len() > MAX_IMAGES || (bytes > MAX_IMAGE_BYTES && self.images.len() > 1) {
            // One nobody can see goes before one that is on show.
            let covered = |i: usize| self.images[i + 1..].iter().any(|over| over.covers(&self.images[i]));
            let oldest = (0..self.images.len()).find(|&i| covered(i)).unwrap_or(0);
            bytes -= self.images.remove(oldest).image.rgba.len();
        }

        // The cursor moves below the image, scrolling if it runs off the bottom.
        if moves_cursor {
            for _ in 0..rows_tall {
                self.linefeed();
            }
            self.grid.screen.cursor.col = 0;
        }
        self.damaged = true;
    }

    /// Tell the terminal the pixel size of a cell, so images can be measured
    /// in rows. The UI updates this when the font size changes.
    pub fn set_cell_px(&mut self, w: f32, h: f32) {
        self.cell_px = (w.max(1.0), h.max(1.0));
    }

    /// Drop images whose last row has left the scrollback.
    pub fn prune_images(&mut self) {
        if self.images.is_empty() {
            return;
        }
        let oldest = self.grid.scrolled.saturating_sub(self.grid.scrollback.len() as u64);
        let cell_h = self.cell_px.1;
        self.images.retain(|p| p.line + p.rows(cell_h) > oldest);
    }

    /// Prompt lines still within reach of the scrollback, oldest first.
    pub fn prompt_lines(&mut self) -> &[u64] {
        self.prune_prompts();
        &self.prompts
    }

    /// Forget marks on lines that fell off the scrollback.
    fn prune_prompts(&mut self) {
        let oldest = self.grid.scrolled.saturating_sub(self.grid.scrollback.len() as u64);
        let keep = self.prompts.partition_point(|&l| l < oldest);
        if keep > 0 {
            self.prompts.drain(..keep);
        }
    }

    /// Install the configured colours, as both the live palette and the one
    /// OSC resets return to.
    pub fn set_palette(&mut self, p: crate::color::Palette) {
        self.palette = p.clone();
        self.default_palette = p;
        self.damaged = true;
        if self.modes.contains(Modes::COLOR_SCHEME_UPDATES) {
            self.report_color_scheme();
        }
    }

    /// `CSI ?997;1n` for a dark scheme, `;2n` for a light one.
    fn report_color_scheme(&mut self) {
        let n = if self.palette.is_dark() { 1 } else { 2 };
        self.replies.extend_from_slice(format!("\x1b[?997;{n}n").as_bytes());
    }

    /// Answer an OSC colour query in xterm's `rgb:rrrr/gggg/bbbb` form,
    /// terminated the same way the query was.
    fn push_notification(&mut self, n: Notification) {
        if (!n.title.is_empty() || !n.body.is_empty()) && self.notifications.len() < NOTIFY_QUEUE_MAX {
            self.notifications.push(n);
        }
    }

    /// OSC 99, kitty's notification protocol: `99 ; key=value:… ; payload`.
    /// What matters for showing one is handled: the id that ties chunks
    /// together (`i`), whether more follow (`d=0`), which part the payload
    /// fills (`p=title`, the default, or `p=body`), and base64 (`e=1`).
    /// Other parts, such as capability queries, are ignored.
    fn kitty_notification(&mut self, params: &[&[u8]]) {
        let meta = String::from_utf8_lossy(params.get(1).copied().unwrap_or_default()).into_owned();
        let (mut id, mut done, mut part, mut base64) = ("", true, "title", false);
        for pair in meta.split(':') {
            match pair.split_once('=') {
                Some(("i", v)) => id = v,
                Some(("d", v)) => done = v != "0",
                Some(("p", v)) => part = v,
                Some(("e", v)) => base64 = v == "1",
                _ => {}
            }
        }
        if part != "title" && part != "body" {
            return;
        }
        let raw = params.get(2..).unwrap_or_default().join(&b';');
        let Some(bytes) = (if base64 { base64_decode(&raw) } else { Some(raw) }) else { return };
        let mut pending = match self.kitty_notification.take() {
            Some((pending_id, n)) if pending_id == id => n,
            _ => Notification::default(),
        };
        let (field, max) = if part == "title" {
            (&mut pending.title, NOTIFY_TITLE_MAX)
        } else {
            (&mut pending.body, NOTIFY_BODY_MAX)
        };
        field.push_str(&notification_text(&bytes, max));
        *field = field.chars().take(max).collect();
        if done {
            self.push_notification(pending);
        } else {
            self.kitty_notification = Some((id.to_string(), pending));
        }
    }

    fn reply_color(&mut self, cmd: &str, c: Rgb, bell_terminated: bool) {
        let end = if bell_terminated { "\x07" } else { "\x1b\\" };
        let s = format!(
            "\x1b]{cmd};rgb:{:04x}/{:04x}/{:04x}{end}",
            c.0 as u32 * 257,
            c.1 as u32 * 257,
            c.2 as u32 * 257
        );
        self.replies.extend_from_slice(s.as_bytes());
    }

    pub fn resize(&mut self, rows: usize, cols: usize) {
        let top = self.grid.scrolled;
        let map = self.grid.resize(rows, cols);
        // Images and prompts stay with the text they were drawn beside. The
        // alternate screen is not reflowed, so its images keep their rows.
        let to = self.grid.scrolled;
        self.images.retain_mut(|p| {
            let line = if p.on_alt {
                p.line.checked_sub(top).map(|row| to + row)
            } else {
                map.as_ref().map_or(Some(p.line), |map| map.map(p.line))
            };
            p.line = line.unwrap_or(p.line);
            line.is_some()
        });
        if let Some(map) = &map {
            self.prompts = self.prompts.iter().filter_map(|&line| map.map(line)).collect();
            self.prompt_start = None;
            self.prompt_redraw_start = None;
            self.prompt_active = self.prompt_active.and_then(|(line, _)| map.map(line).map(|l| (l, 0)));
        }
        let defaults = default_tabs(cols);
        let known = self.tab_stops.len().min(cols);
        self.tab_stops.truncate(known);
        self.tab_stops.extend_from_slice(&defaults[known..]);
        self.damaged = true;
    }

    #[inline]
    fn screen(&mut self) -> &mut Screen {
        &mut self.grid.screen
    }

    #[inline]
    fn cols(&self) -> usize {
        self.grid.cols
    }

    #[inline]
    fn rows(&self) -> usize {
        self.grid.rows
    }

    /// Cursor row bounds, honouring DECOM (origin mode confines to the region).
    fn row_bounds(&self) -> (usize, usize) {
        if self.modes.contains(Modes::ORIGIN) {
            (self.grid.screen.scroll_top, self.grid.screen.scroll_bot)
        } else {
            (0, self.rows())
        }
    }

    fn goto(&mut self, row: usize, col: usize) {
        let (top, bot) = self.row_bounds();
        let cols = self.cols();
        let row = (top + row).min(bot.saturating_sub(1));
        self.screen().cursor.row = row;
        self.screen().cursor.col = col.min(cols.saturating_sub(1));
        self.screen().cursor.pending_wrap = false;
    }

    fn linefeed(&mut self) {
        let bot = self.grid.screen.scroll_bot;
        let bg = self.grid.screen.cursor.bg;
        // Below the scrolling region, as on a status line, nothing scrolls.
        if self.grid.screen.cursor.row + 1 == bot {
            self.grid.scroll_up(1, bg);
        } else if self.grid.screen.cursor.row + 1 < self.rows() {
            self.grid.screen.cursor.row += 1;
        }
        self.grid.screen.cursor.pending_wrap = false;
    }

    /// Reverse index: move up, scrolling the region down at the top margin.
    fn reverse_index(&mut self) {
        let top = self.grid.screen.scroll_top;
        let bg = self.grid.screen.cursor.bg;
        if self.grid.screen.cursor.row == top {
            self.grid.scroll_down(1, bg);
        } else {
            self.grid.screen.cursor.row = self.grid.screen.cursor.row.saturating_sub(1);
        }
        self.grid.screen.cursor.pending_wrap = false;
    }

    /// Move `n` rows up, or down when negative, stopping at the edge of the
    /// scrolling region when the cursor is inside it, else at the screen's.
    fn move_rows(&mut self, n: isize) {
        let (top, bot, rows) = (self.grid.screen.scroll_top, self.grid.screen.scroll_bot, self.rows());
        let cursor = &mut self.grid.screen.cursor;
        let (first, last) = (if cursor.row >= top { top } else { 0 }, if cursor.row < bot { bot } else { rows } - 1);
        cursor.row = cursor.row.saturating_add_signed(-n).clamp(first, last);
        cursor.pending_wrap = false;
    }

    /// Back to the saved cursor, which may be from before the window shrank.
    fn restore_cursor(&mut self) {
        let (rows, cols) = (self.rows(), self.cols());
        let mut cursor = self.grid.screen.saved_cursor;
        cursor.row = cursor.row.min(rows - 1);
        cursor.col = cursor.col.min(cols - 1);
        self.grid.screen.cursor = cursor;
    }

    fn wrap_line(&mut self) {
        let row = self.grid.screen.cursor.row;
        self.grid.screen.rows[row].wrapped = true;
        self.grid.screen.cursor.col = 0;
        self.linefeed();
    }

    fn enter_alt_screen(&mut self) {
        if self.grid.alt.is_some() {
            return;
        }
        let rows = self.rows();
        let cols = self.cols();
        let fresh = Screen::new(rows, cols);
        let primary = std::mem::replace(&mut self.grid.screen, fresh);
        self.grid.alt = Some(primary);
        self.grid.view_offset = 0;
        self.prompt_start = None;
        self.prompt_active = None;
        self.prompt_redraw_start = None;
    }

    fn leave_alt_screen(&mut self) {
        if let Some(primary) = self.grid.alt.take() {
            self.grid.screen = primary;
            self.images.retain(|p| !p.on_alt);
        }
        self.grid.view_offset = 0;
        self.prompt_start = None;
        self.prompt_active = None;
        self.prompt_redraw_start = None;
    }

    /// Retroactively mark cells in the half-open span
    /// `[(start_line, start_col) .. (end_line, end_col))` as prompt chrome.
    fn stamp_prompt(&mut self, start_line: u64, start_col: usize, end_line: u64, end_col: usize) {
        let cols = self.grid.cols;
        for line in start_line..=end_line {
            let from = if line == start_line { start_col } else { 0 };
            let to = if line == end_line { end_col } else { cols };
            let Some(row) = self.grid.line_mut(line) else { continue };
            let to = to.min(row.cells.len());
            if from < to {
                for cell in &mut row.cells[from..to] {
                    cell.attrs.insert(Attrs::PROMPT);
                }
            }
        }
    }

    /// Erase a span of the current row, inheriting the active background.
    fn erase_in_row(&mut self, row: usize, range: std::ops::Range<usize>) {
        let bg = self.grid.screen.cursor.bg;
        let cols = self.cols();
        if let Some(r) = self.grid.screen.rows.get_mut(row) {
            let (start, end) = (range.start.min(cols), range.end.min(cols));
            r.split_at(start);
            r.split_at(end);
            for c in &mut r.cells[start..end] {
                c.reset(bg);
            }
            // With its end gone, the line no longer runs into the next one.
            if end == cols {
                r.wrapped = false;
            }
        }
    }

    /// The flag a private mode number maps to, for reporting purposes.
    ///
    /// Kept separate from `set_mode`, which applies side effects. Anything not
    /// listed is reported as unrecognised rather than guessed at.
    fn private_mode_flag(n: u16) -> Option<Modes> {
        Some(match n {
            1 => Modes::APP_CURSOR,
            5 => Modes::REVERSE_VIDEO,
            6 => Modes::ORIGIN,
            7 => Modes::AUTOWRAP,
            25 => Modes::CURSOR_VISIBLE,
            66 => Modes::APP_KEYPAD,
            1000 => Modes::MOUSE_CLICK,
            1002 => Modes::MOUSE_DRAG,
            1003 => Modes::MOUSE_MOTION,
            1004 => Modes::FOCUS_EVENTS,
            1006 => Modes::MOUSE_SGR,
            1007 => Modes::ALT_SCROLL,
            2004 => Modes::BRACKETED_PASTE,
            2026 => Modes::SYNC_OUTPUT,
            2031 => Modes::COLOR_SCHEME_UPDATES,
            8888 => Modes::BIDI,
            _ => return None,
        })
    }

    /// DECRQM: report whether a mode is set, reset, or unknown to us.
    ///
    /// Applications ask before using a feature. Without an answer they assume
    /// it is missing — synchronized output in particular is only ever sent by
    /// programs that first confirmed the terminal understands it, so failing
    /// to reply here makes the feature dead code.
    fn report_mode(&mut self, private: bool, n: u16) {
        let state = if private {
            match n {
                1049 | 47 | 1047 => {
                    if self.grid.in_alt() {
                        1
                    } else {
                        2
                    }
                }
                _ => match Self::private_mode_flag(n) {
                    Some(flag) => {
                        if self.modes.contains(flag) {
                            1
                        } else {
                            2
                        }
                    }
                    // 0: the terminal does not recognise the mode.
                    None => 0,
                },
            }
        } else {
            match n {
                4 => {
                    if self.modes.contains(Modes::INSERT) {
                        1
                    } else {
                        2
                    }
                }
                20 => {
                    if self.modes.contains(Modes::LNM) {
                        1
                    } else {
                        2
                    }
                }
                _ => 0,
            }
        };
        let q = if private { "?" } else { "" };
        self.replies.extend_from_slice(format!("\x1b[{q}{n};{state}$y").as_bytes());
    }

    fn set_mode(&mut self, private: bool, n: u16, on: bool) {
        let flag = match (private, n) {
            (true, 1) => Modes::APP_CURSOR,
            (true, 5) => Modes::REVERSE_VIDEO,
            (true, 6) => {
                // DECOM also homes the cursor into the region.
                self.modes.set(Modes::ORIGIN, on);
                let top = if on { self.grid.screen.scroll_top } else { 0 };
                self.grid.screen.cursor.row = top;
                self.grid.screen.cursor.col = 0;
                self.grid.screen.cursor.pending_wrap = false;
                return;
            }
            (true, 7) => Modes::AUTOWRAP,
            (true, 25) => Modes::CURSOR_VISIBLE,
            (true, 66) => Modes::APP_KEYPAD,
            (true, 1000) => Modes::MOUSE_CLICK,
            (true, 1002) => Modes::MOUSE_DRAG,
            (true, 1003) => Modes::MOUSE_MOTION,
            (true, 1004) => Modes::FOCUS_EVENTS,
            (true, 1006) => Modes::MOUSE_SGR,
            (true, 1007) => Modes::ALT_SCROLL,
            (true, 2026) => Modes::SYNC_OUTPUT,
            (true, 2031) => Modes::COLOR_SCHEME_UPDATES,
            (true, 2004) => Modes::BRACKETED_PASTE,
            (true, 8888) => Modes::BIDI,
            (true, 47) | (true, 1047) | (true, 1049) => {
                if on {
                    if n == 1049 {
                        self.grid.screen.saved_cursor = self.grid.screen.cursor;
                    }
                    self.enter_alt_screen();
                } else {
                    self.leave_alt_screen();
                    if n == 1049 {
                        self.restore_cursor();
                    }
                }
                self.damaged = true;
                return;
            }
            (true, 1048) => {
                if on {
                    self.grid.screen.saved_cursor = self.grid.screen.cursor;
                } else {
                    self.restore_cursor();
                }
                return;
            }
            (false, 4) => Modes::INSERT,
            (false, 20) => Modes::LNM,
            _ => return,
        };
        self.modes.set(flag, on);
    }

    fn sgr(&mut self, params: &Params) {
        let mut iter = params.iter();
        // A bare `ESC [ m` is SGR 0.
        if params.is_empty() {
            let c = &mut self.grid.screen.cursor;
            c.attrs = Attrs::empty();
            c.fg = Color::Default;
            c.bg = Color::Default;
            c.underline = Color::Default;
            return;
        }
        while let Some(p) = iter.next() {
            let n = p[0];
            // Colon-form (38:2::r:g:b / 38:5:n) carries subparams in the same
            // slice; semicolon-form spreads them over the following params.
            match n {
                38 | 48 | 58 => {
                    let color = if p.len() > 1 {
                        parse_color_subparams(&p[1..])
                    } else {
                        parse_color_semicolon(&mut iter)
                    };
                    if let Some(col) = color {
                        let c = &mut self.grid.screen.cursor;
                        match n {
                            38 => c.fg = col,
                            48 => c.bg = col,
                            _ => c.underline = col,
                        }
                    }
                    continue;
                }
                // `4:n` picks an underline style; `4:0` turns it off.
                4 if p.len() > 1 => {
                    let c = &mut self.grid.screen.cursor;
                    c.attrs.remove(Attrs::UNDERLINE | Attrs::UNDERLINE_STYLES);
                    let style = match p[1] {
                        0 => None,
                        2 => Some(Attrs::UNDERLINE_DOUBLE),
                        3 => Some(Attrs::UNDERLINE_CURLY),
                        4 => Some(Attrs::UNDERLINE_DOTTED),
                        5 => Some(Attrs::UNDERLINE_DASHED),
                        _ => Some(Attrs::empty()),
                    };
                    if let Some(style) = style {
                        c.attrs.insert(Attrs::UNDERLINE | style);
                    }
                    continue;
                }
                _ => {}
            }
            let c = &mut self.grid.screen.cursor;
            match n {
                0 => {
                    c.attrs = Attrs::empty();
                    c.fg = Color::Default;
                    c.bg = Color::Default;
                    c.underline = Color::Default;
                }
                1 => c.attrs.insert(Attrs::BOLD),
                2 => c.attrs.insert(Attrs::DIM),
                3 => c.attrs.insert(Attrs::ITALIC),
                4 => {
                    c.attrs.remove(Attrs::UNDERLINE_STYLES);
                    c.attrs.insert(Attrs::UNDERLINE);
                }
                5 | 6 => c.attrs.insert(Attrs::BLINK),
                7 => c.attrs.insert(Attrs::INVERSE),
                8 => c.attrs.insert(Attrs::HIDDEN),
                9 => c.attrs.insert(Attrs::STRIKEOUT),
                // Double underline, as in xterm and ECMA-48; some consoles
                // once used 21 to end bold, which 22 does.
                21 => {
                    c.attrs.remove(Attrs::UNDERLINE_STYLES);
                    c.attrs.insert(Attrs::UNDERLINE | Attrs::UNDERLINE_DOUBLE);
                }
                22 => c.attrs.remove(Attrs::BOLD | Attrs::DIM),
                23 => c.attrs.remove(Attrs::ITALIC),
                24 => c.attrs.remove(Attrs::UNDERLINE | Attrs::UNDERLINE_STYLES),
                25 => c.attrs.remove(Attrs::BLINK),
                27 => c.attrs.remove(Attrs::INVERSE),
                28 => c.attrs.remove(Attrs::HIDDEN),
                29 => c.attrs.remove(Attrs::STRIKEOUT),
                30..=37 => c.fg = Color::Indexed((n - 30) as u8),
                39 => c.fg = Color::Default,
                40..=47 => c.bg = Color::Indexed((n - 40) as u8),
                49 => c.bg = Color::Default,
                59 => c.underline = Color::Default,
                90..=97 => c.fg = Color::Indexed((n - 90 + 8) as u8),
                100..=107 => c.bg = Color::Indexed((n - 100 + 8) as u8),
                _ => {}
            }
        }
    }
}

fn default_tabs(cols: usize) -> Vec<bool> {
    (0..cols).map(|i| i % 8 == 0 && i != 0).collect()
}

/// `38:2::r:g:b`, `38:2:r:g:b` or `38:5:n` — subparams within one param slice.
fn parse_color_subparams(sub: &[u16]) -> Option<Color> {
    match sub.first()? {
        2 => {
            // Some emitters include a colour-space id, some do not.
            let rgb = if sub.len() >= 5 { &sub[2..5] } else { sub.get(1..4)? };
            Some(Color::Rgb(Rgb(rgb[0] as u8, rgb[1] as u8, rgb[2] as u8)))
        }
        5 => Some(Color::Indexed(*sub.get(1)? as u8)),
        _ => None,
    }
}

/// `38;2;r;g;b` or `38;5;n` — subparams spread across following params.
fn parse_color_semicolon<'a>(iter: &mut vte::ParamsIter<'a>) -> Option<Color> {
    match iter.next()?[0] {
        2 => {
            let r = iter.next()?[0] as u8;
            let g = iter.next()?[0] as u8;
            let b = iter.next()?[0] as u8;
            Some(Color::Rgb(Rgb(r, g, b)))
        }
        5 => Some(Color::Indexed(iter.next()?[0] as u8)),
        _ => None,
    }
}

/// Undo pre-shaped Arabic.
///
/// Editors that predate shaping terminals — vim and neovim do this by default,
/// via `'arabicshape'` — convert Arabic to Arabic Presentation Forms before
/// writing it out, because they assume the terminal cannot join letters itself.
/// Those codepoints are frozen isolated/initial/medial/final shapes, so feeding
/// them to a real shaper produces disconnected letters: exactly the breakage
/// this terminal exists to avoid.
///
/// Mapping each one back to its base letter lets the shaper do the joining
/// properly, and makes copied text ordinary Arabic rather than presentation
/// forms, which Unicode discourages for interchange.
///
/// Recompose after compatibility decomposition: alef with hamza, for example,
/// decomposes into a base and mark but is still a single letter. Leaving its
/// presentation form intact can produce boxed glyphs in Arabic fonts.
/// Forms that still contain several characters after recomposition (the
/// ligatures) stay in their single reserved cell; expanding those would move
/// the editor's following columns. Lam-alef is handled by [`lam_alef`].
#[inline]
fn unshape_presentation_form(c: char) -> char {
    if !matches!(c as u32, 0xFB50..=0xFDFF | 0xFE70..=0xFEFF) {
        return c;
    }
    let mut normalized = std::iter::once(c).nfkc();
    match (normalized.next(), normalized.next()) {
        (Some(base), None) => base,
        _ => c,
    }
}

/// The alef of a lam-alef ligature form, U+FEF5 to U+FEFC.
///
/// An editor that shapes Arabic itself writes lam and alef as one ligature
/// codepoint in one cell. Kept as that codepoint it joins to nothing, so the
/// letter before it — the ب of بلاد, the س of أرسلان — is left disconnected.
/// The cell holds a lam carrying its alef instead: still one column, but the
/// shaper sees two ordinary letters and joins the word through them.
#[inline]
fn lam_alef(c: char) -> Option<char> {
    match c as u32 {
        0xFEF5 | 0xFEF6 => Some('\u{0622}'),
        0xFEF7 | 0xFEF8 => Some('\u{0623}'),
        0xFEF9 | 0xFEFA => Some('\u{0625}'),
        0xFEFB | 0xFEFC => Some('\u{0627}'),
        _ => None,
    }
}

/// Map ASCII to the DEC special graphics set (box drawing) when ESC ( 0 is active.
fn dec_graphic(c: char) -> char {
    match c {
        '`' => '◆', 'a' => '▒', 'b' => '\u{2409}', 'c' => '\u{240c}',
        'd' => '\u{240d}', 'e' => '\u{240a}', 'f' => '°', 'g' => '±',
        'h' => '\u{2424}', 'i' => '\u{240b}', 'j' => '┘', 'k' => '┐',
        'l' => '┌', 'm' => '└', 'n' => '┼', 'o' => '⎺', 'p' => '⎻',
        'q' => '─', 'r' => '⎼', 's' => '⎽', 't' => '├', 'u' => '┤',
        'v' => '┴', 'w' => '┬', 'x' => '│', 'y' => '≤', 'z' => '≥',
        '{' => 'π', '|' => '≠', '}' => '£', '~' => '·',
        _ => c,
    }
}

impl Terminal {
    /// Add `c` to the cell most recently written.
    fn attach(&mut self, c: char) {
        let (row, col) = (self.grid.screen.cursor.row, self.grid.screen.cursor.col);
        let mut idx = if self.grid.screen.cursor.pending_wrap { col } else { col.saturating_sub(1) };
        let r = &mut self.grid.screen.rows[row];
        // Step back over the spacer half of a wide character.
        if idx > 0 && r.cells[idx].attrs.contains(Attrs::WIDE_SPACER) {
            idx -= 1;
        }
        r.cells[idx].push_mark(c);
    }

    fn print_spacing(&mut self, c: char, width: usize) {
        let cols = self.cols();
        // A one-column window has no room for the second half.
        let width = width.min(cols);
        if self.grid.screen.cursor.pending_wrap && self.modes.contains(Modes::AUTOWRAP) {
            self.wrap_line();
        }
        // A double-width character will not straddle the right margin.
        if width == 2 && self.grid.screen.cursor.col + 1 >= cols {
            if self.modes.contains(Modes::AUTOWRAP) {
                self.wrap_line();
            } else {
                return;
            }
        }

        if self.modes.contains(Modes::INSERT) {
            let (row, col) = (self.grid.screen.cursor.row, self.grid.screen.cursor.col);
            let r = &mut self.grid.screen.rows[row];
            r.split_at(col);
            for _ in 0..width {
                r.cells.insert(col, Cell::default());
            }
            r.resize(cols);
            r.wrapped = false;
        }

        let cur = self.grid.screen.cursor;
        let row = cur.row;
        let col = cur.col;
        let link = self.link.clone();
        {
            let r = &mut self.grid.screen.rows[row];
            // What this lands on may be half of a wider character. This runs
            // for every character, so the cell itself is asked first.
            if width == 2 || r.cells[col].attrs.intersects(Attrs::WIDE_LEADING | Attrs::WIDE_SPACER) {
                r.split_at(col);
                r.split_at(col + width);
            }
            if col + width >= cols {
                r.wrapped = false;
            }
            let cell = &mut r.cells[col];
            cell.ch = c;
            cell.fg = cur.fg;
            cell.bg = cur.bg;
            cell.attrs = cur.attrs;
            cell.extra = None;
            if width == 2 {
                cell.attrs.insert(Attrs::WIDE_LEADING);
            }
            if let Some(l) = link {
                cell.extra.get_or_insert_with(Default::default).link = Some(l);
            }
            let underline = Some(cur.underline).filter(|u| *u != Color::Default);
            if underline.is_some() {
                cell.extra.get_or_insert_with(Default::default).underline = underline;
            }
            if width == 2 && col + 1 < cols {
                let spacer = &mut r.cells[col + 1];
                spacer.reset(cur.bg);
                spacer.attrs = cur.attrs | Attrs::WIDE_SPACER;
                spacer.fg = cur.fg;
                if underline.is_some() {
                    spacer.extra.get_or_insert_with(Default::default).underline = underline;
                }
            }
        }

        let next = col + width;
        if next >= cols {
            self.grid.screen.cursor.col = cols - 1;
            self.grid.screen.cursor.pending_wrap = true;
        } else {
            self.grid.screen.cursor.col = next;
        }
    }
}

impl Perform for Terminal {
    fn print(&mut self, c: char) {
        self.damaged = true;
        let typed = c;
        let c = if self.dec_graphics { dec_graphic(c) } else { c };
        if let Some(alef) = lam_alef(c) {
            self.print('\u{0644}');
            self.attach(alef);
            self.last_char = Some(typed);
            return;
        }
        let c = unshape_presentation_form(c);
        let width = c.width().unwrap_or(0);

        // Zero-width: a combining mark belongs to the cell already written.
        // Arabic harakat land here, which is what keeps them off the grid as
        // separate columns while still reaching the shaper.
        if width == 0 {
            self.attach(c);
            return;
        }
        self.last_char = Some(typed);
        self.print_spacing(c, width);
    }

    fn execute(&mut self, byte: u8) {
        self.damaged = true;
        match byte {
            0x07 => self.bells = self.bells.saturating_add(1),
            0x08 => {
                // Backspace: undo a pending wrap first, then step left.
                if self.grid.screen.cursor.pending_wrap {
                    self.grid.screen.cursor.pending_wrap = false;
                } else {
                    self.grid.screen.cursor.col = self.grid.screen.cursor.col.saturating_sub(1);
                }
            }
            0x09 => {
                let cols = self.cols();
                let mut c = self.grid.screen.cursor.col + 1;
                while c < cols && !self.tab_stops.get(c).copied().unwrap_or(false) {
                    c += 1;
                }
                self.grid.screen.cursor.col = c.min(cols - 1);
                self.grid.screen.cursor.pending_wrap = false;
            }
            0x0a | 0x0b | 0x0c => {
                self.linefeed();
                if self.modes.contains(Modes::LNM) {
                    self.grid.screen.cursor.col = 0;
                }
            }
            0x0d => {
                self.grid.screen.cursor.col = 0;
                self.grid.screen.cursor.pending_wrap = false;
            }
            0x0e => self.dec_graphics = true,  // SO
            0x0f => self.dec_graphics = false, // SI
            _ => {}
        }
    }

    fn hook(&mut self, _p: &Params, intermediates: &[u8], _ig: bool, action: char) {
        // Sixel is `DCS <params> q` with no intermediate. `DCS $ q` is DECRQSS
        // asking for a setting back, and shares the same final byte — checking
        // only that would turn every status request into a broken image.
        self.dcs = Vec::new();
        self.dcs_is_sixel = action == 'q' && intermediates.is_empty();
    }

    fn put(&mut self, byte: u8) {
        // Cap the payload so a stream that never terminates cannot grow it
        // without bound.
        if self.dcs.len() < 16 << 20 {
            self.dcs.push(byte);
        }
    }

    fn unhook(&mut self) {
        let data = std::mem::take(&mut self.dcs);
        if !self.dcs_is_sixel {
            return;
        }
        self.dcs_is_sixel = false;
        let Some(img) = crate::sixel::decode(&data) else { return };
        self.place_image(Arc::new(img), None, true);
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        let Some(cmd) = params.first() else { return };
        match *cmd {
            b"0" | b"1" | b"2" => {
                if params.len() > 1 {
                    self.title = osc_text(params, 1);
                }
            }
            b"4" => {
                // OSC 4 ; index ; rgb:RR/GG/BB — or `?` to ask.
                let mut i = 1;
                while i + 1 < params.len() {
                    let idx = std::str::from_utf8(params[i]).unwrap_or("").parse::<u16>();
                    match (idx, params[i + 1]) {
                        (Ok(idx), b"?") if idx < 256 => {
                            let c = self.palette.colors[idx as usize];
                            self.reply_color(&format!("4;{idx}"), c, bell_terminated);
                        }
                        (Ok(idx), spec) if idx < 256 => {
                            if let Some(rgb) = parse_xcolor(spec) {
                                self.palette.colors[idx as usize] = rgb;
                                self.damaged = true;
                            }
                        }
                        _ => {}
                    }
                    i += 2;
                }
            }
            b"104" => {
                // Reset indexed colours: the listed ones, or all of them.
                if params.len() == 1 {
                    self.palette.colors = self.default_palette.colors;
                }
                for p in &params[1..] {
                    if let Ok(idx) = std::str::from_utf8(p).unwrap_or("").parse::<usize>() {
                        if idx < 256 {
                            self.palette.colors[idx] = self.default_palette.colors[idx];
                        }
                    }
                }
                self.damaged = true;
            }
            b"10" | b"11" | b"12" => {
                // Default foreground, background and cursor colour. Programs
                // query these on startup to pick a light or dark theme, and
                // some hang until they hear back.
                // Successive parameters address successive colours, e.g.
                // OSC 10;?;? queries both foreground and background.
                let start = (cmd[1] - b'0') as usize;
                for (which, spec) in (start..3).zip(&params[1..]) {
                    if *spec == b"?" {
                        let c = match which {
                            0 => self.palette.fg,
                            1 => self.palette.bg,
                            _ => self.palette.cursor,
                        };
                        self.reply_color(&format!("1{which}"), c, bell_terminated);
                    } else if let Some(rgb) = parse_xcolor(spec) {
                        match which {
                            0 => self.palette.fg = rgb,
                            1 => self.palette.bg = rgb,
                            _ => self.palette.cursor = rgb,
                        }
                        self.damaged = true;
                    }
                }
            }
            b"7" => {
                // OSC 7 ; file://host/path — the shell's working directory.
                if params.len() < 2 {
                    return;
                }
                let uri = osc_text(params, 1);
                let path = uri
                    .strip_prefix("file://")
                    .map(|rest| rest.find('/').map_or("/", |i| &rest[i..]))
                    .unwrap_or(&uri);
                self.cwd = Some(percent_decode(path));
            }
            b"133" => {
                // Semantic prompt marks (FinalTerm / OSC 133).
                // A marks prompt start (for jump-to-prompt and retroactive PROMPT
                // stamping); B stamps `Attrs::PROMPT` across [A..B) so colored
                // prompts keep the flag across SGR 0 and partial A-only emitters
                // never poison command input.
                match params.get(1).copied() {
                    Some(b"A") => {
                        let is_rprompt = params[2..].contains(&b"k=r".as_slice());
                        let secondary_kind = params[2..]
                            .iter()
                            .any(|p| matches!(*p, b"k=r" | b"k=c" | b"k=s"));
                        let line = self.grid.scrolled + self.grid.screen.cursor.row as u64;
                        if !secondary_kind && self.prompts.last() != Some(&line) {
                            self.prompts.push(line);
                        }
                        self.prune_prompts();
                        self.prompt_start = Some((line, self.grid.screen.cursor.col, is_rprompt));
                        self.prompt_redraw_start = None;
                    }
                    Some(b"B") => {
                        let end_line = self.grid.scrolled + self.grid.screen.cursor.row as u64;
                        let end_col = if self.grid.screen.cursor.pending_wrap {
                            self.cols()
                        } else {
                            self.grid.screen.cursor.col
                        };
                        if let Some((start_line, start_col, is_rprompt)) = self.prompt_start.take() {
                            let valid = end_line >= start_line
                                && end_line - start_line <= 8
                                && (end_line > start_line || end_col > start_col);
                            if valid {
                                self.stamp_prompt(start_line, start_col, end_line, end_col);
                                if !is_rprompt {
                                    self.prompt_active = Some((start_line, start_col));
                                }
                                self.damaged = true;
                            }
                            self.prompt_redraw_start = None;
                        } else if self.prompt_active.is_some() {
                            // ZLE redrew the active prompt (e.g. on SIGWINCH or Ctrl+L)
                            // without re-running precmd / emitting OSC 133;A.
                            let (start_line, start_col) =
                                self.prompt_redraw_start.take().unwrap_or((end_line, 0));
                            let valid = end_line >= start_line
                                && end_line - start_line <= 8
                                && (end_line > start_line || end_col > start_col);
                            if valid {
                                self.stamp_prompt(start_line, start_col, end_line, end_col);
                                self.prompt_active = Some((start_line, start_col));
                                self.damaged = true;
                            }
                        }
                    }
                    Some(b"C") | Some(b"D") => {
                        self.prompt_start = None;
                        self.prompt_active = None;
                        self.prompt_redraw_start = None;
                    }
                    _ => {}
                }
            }
            b"110" => {
                self.palette.fg = self.default_palette.fg;
                self.damaged = true;
            }
            b"111" => {
                self.palette.bg = self.default_palette.bg;
                self.damaged = true;
            }
            b"112" => {
                self.palette.cursor = self.default_palette.cursor;
                self.damaged = true;
            }
            b"52" => {
                // OSC 52: set the clipboard. Params are ; <selection> ; <base64>.
                //
                // Reads are deliberately not implemented. A terminal that
                // answers OSC 52 queries lets any program that can write to the
                // tty — including one on the far end of an ssh session, or
                // anything that manages to echo a string — exfiltrate whatever
                // the user last copied. Every mainstream terminal disables
                // reads by default for this reason.
                let Some(data) = params.get(2) else { return };
                if *data == b"?" {
                    log::debug!("refusing OSC 52 clipboard read");
                    return;
                }
                match base64_decode(data) {
                    Some(bytes) => {
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        // Cap it: a runaway sequence should not be able to make
                        // us allocate without bound.
                        if text.len() <= 1 << 20 {
                            self.clipboard_write = Some(text);
                        }
                    }
                    None => log::debug!("ignoring malformed OSC 52 payload"),
                }
            }
            b"9" => {
                // iTerm2's notification: OSC 9 ; message. ConEmu reuses OSC 9
                // with a small number for other commands — 9;4 reports
                // progress — and those are not messages.
                let Some(first) = params.get(1) else { return };
                let command = std::str::from_utf8(first).ok().and_then(|s| s.parse::<u8>().ok());
                if command.is_some_and(|n| (1..=12).contains(&n)) {
                    return;
                }
                // The parser splits at every `;`, including those in the text.
                let body = notification_text(&params[1..].join(&b';'), NOTIFY_BODY_MAX);
                self.push_notification(Notification { title: String::new(), body });
            }
            b"777" => {
                // rxvt-unicode's, also Ghostty's: OSC 777 ; notify ; title ; body.
                if params.get(1) != Some(&&b"notify"[..]) {
                    return;
                }
                let title = notification_text(params.get(2).copied().unwrap_or_default(), NOTIFY_TITLE_MAX);
                let body = notification_text(&params.get(3..).unwrap_or_default().join(&b';'), NOTIFY_BODY_MAX);
                self.push_notification(Notification { title, body });
            }
            b"99" => self.kitty_notification(params),
            b"8" => {
                // OSC 8 ; params ; URI  (empty URI closes the link)
                self.link = Some(osc_text(params, 2)).filter(|uri| !uri.is_empty()).map(Arc::from);
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        self.damaged = true;
        let private = intermediates.first() == Some(&b'?');
        // First value of each param, defaulting to 0 when omitted.
        let arg = |i: usize| -> u16 { params.iter().nth(i).map_or(0, |p| p[0]) };
        // Same, but with the ANSI "omitted means 1" convention.
        let arg1 = |i: usize| -> usize { arg(i).max(1) as usize };

        // With a prefix or a suffix these are other commands: `CSI ? 2;1;0 S`
        // asks about sixel, and must not scroll the screen.
        if !intermediates.is_empty() && matches!(action, '@'..='I' | 'L'..='X' | '`'..='b' | 'd'..='g' | 'r' | 's') {
            return;
        }

        match action {
            'A' => self.move_rows(arg1(0) as isize),
            'B' => self.move_rows(-(arg1(0) as isize)),
            'C' | 'a' => {
                let cols = self.cols();
                self.grid.screen.cursor.col = (self.grid.screen.cursor.col + arg1(0)).min(cols - 1);
                self.grid.screen.cursor.pending_wrap = false;
            }
            'D' => {
                self.grid.screen.cursor.col = self.grid.screen.cursor.col.saturating_sub(arg1(0));
                self.grid.screen.cursor.pending_wrap = false;
            }
            'E' | 'F' => {
                let n = arg1(0) as isize;
                self.move_rows(if action == 'F' { n } else { -n });
                self.grid.screen.cursor.col = 0;
            }
            'G' | '`' => {
                let cols = self.cols();
                self.grid.screen.cursor.col = (arg1(0) - 1).min(cols - 1);
                self.grid.screen.cursor.pending_wrap = false;
            }
            'd' => {
                let col = self.grid.screen.cursor.col;
                self.goto(arg1(0) - 1, col);
            }
            'H' | 'f' => {
                let (r, c) = (arg1(0) - 1, arg1(1) - 1);
                self.goto(r, c);
            }
            'J' => {
                let (row, col) = (self.grid.screen.cursor.row, self.grid.screen.cursor.col);
                let (rows, cols) = (self.rows(), self.cols());
                if self.prompt_active.is_some()
                    && self.prompt_start.is_none()
                    && (arg(0) == 2 || (arg(0) == 0 && col == 0))
                {
                    self.prompt_redraw_start = Some((self.grid.scrolled + row as u64, col));
                }
                if arg(0) == 2 || (arg(0) == 0 && (row, col) == (0, 0)) {
                    // The whole screen is erased, and every picture with any
                    // part of it on the screen.
                    let (top, alt, cell_h) = (self.grid.scrolled, self.grid.in_alt(), self.cell_px.1);
                    self.images.retain(|p| p.on_alt != alt || p.line + p.rows(cell_h) <= top);
                    // What is printed next does not continue the history.
                    if let Some(above) = self.grid.scrollback.back_mut().filter(|_| !alt) {
                        above.wrapped = false;
                    }
                }
                match arg(0) {
                    0 => {
                        self.erase_in_row(row, col..cols);
                        for r in row + 1..rows {
                            self.erase_in_row(r, 0..cols);
                        }
                    }
                    1 => {
                        self.erase_in_row(row, 0..col + 1);
                        for r in 0..row {
                            self.erase_in_row(r, 0..cols);
                        }
                    }
                    2 => {
                        for r in 0..rows {
                            self.erase_in_row(r, 0..cols);
                        }
                    }
                    // The scrollback only, as xterm does: `clear` asks for
                    // the screen separately.
                    3 => {
                        self.grid.scrollback.clear();
                        self.grid.view_offset = 0;
                        self.prune_images();
                    }
                    _ => {}
                }
            }
            'K' => {
                let (row, col) = (self.grid.screen.cursor.row, self.grid.screen.cursor.col);
                let cols = self.cols();
                match arg(0) {
                    0 => self.erase_in_row(row, col..cols),
                    1 => self.erase_in_row(row, 0..col + 1),
                    2 => self.erase_in_row(row, 0..cols),
                    _ => {}
                }
            }
            'L' | 'M' => {
                // IL / DL operate within the scrolling region on the cursor row.
                let row = self.grid.screen.cursor.row;
                let (top, bot) = (self.grid.screen.scroll_top, self.grid.screen.scroll_bot);
                if row < top || row >= bot {
                    return;
                }
                let n = arg1(0).min(bot - row);
                let bg = self.grid.screen.cursor.bg;
                let cols = self.cols();
                for _ in 0..n {
                    if action == 'L' {
                        let mut r = self.grid.screen.rows.remove(bot - 1);
                        r.resize(cols);
                        r.reset(bg);
                        self.grid.screen.rows.insert(row, r);
                    } else {
                        let mut r = self.grid.screen.rows.remove(row);
                        r.resize(cols);
                        r.reset(bg);
                        self.grid.screen.rows.insert(bot - 1, r);
                    }
                }
                self.grid.screen.cursor.col = 0;
                self.grid.screen.cursor.pending_wrap = false;
            }
            'P' => {
                // DCH
                let (row, col) = (self.grid.screen.cursor.row, self.grid.screen.cursor.col);
                let cols = self.cols();
                let n = arg1(0).min(cols - col);
                let bg = self.grid.screen.cursor.bg;
                let r = &mut self.grid.screen.rows[row];
                r.split_at(col);
                r.split_at(col + n);
                r.cells.drain(col..col + n);
                let mut fill = Cell::default();
                fill.bg = bg;
                r.cells.resize(cols, fill);
                r.wrapped = false;
            }
            '@' => {
                // ICH
                let (row, col) = (self.grid.screen.cursor.row, self.grid.screen.cursor.col);
                let cols = self.cols();
                let n = arg1(0).min(cols - col);
                let bg = self.grid.screen.cursor.bg;
                let r = &mut self.grid.screen.rows[row];
                let mut fill = Cell::default();
                fill.bg = bg;
                r.split_at(col);
                drop(r.cells.splice(col..col, std::iter::repeat_n(fill, n)));
                r.resize(cols);
                r.wrapped = false;
            }
            'X' => {
                // ECH
                let (row, col) = (self.grid.screen.cursor.row, self.grid.screen.cursor.col);
                let cols = self.cols();
                let n = arg1(0);
                self.erase_in_row(row, col..(col + n).min(cols));
            }
            'S' => {
                let bg = self.grid.screen.cursor.bg;
                self.grid.scroll_up(arg1(0), bg);
            }
            'T' => {
                let bg = self.grid.screen.cursor.bg;
                self.grid.scroll_down(arg1(0), bg);
            }
            'b' => {
                // REP: repeat the last printed character.
                let Some(c) = self.last_char else { return };
                for _ in 0..arg1(0).min(self.rows() * self.cols()) {
                    self.print(c);
                }
            }
            'g' => {
                let col = self.grid.screen.cursor.col;
                match arg(0) {
                    0 => {
                        if let Some(t) = self.tab_stops.get_mut(col) {
                            *t = false;
                        }
                    }
                    3 => self.tab_stops.iter_mut().for_each(|t| *t = false),
                    _ => {}
                }
            }
            'p' if intermediates.contains(&b'$') => {
                // DECRQM — request mode.
                for p in params.iter() {
                    self.report_mode(private, p[0]);
                }
            }
            'h' => {
                for p in params.iter() {
                    self.set_mode(private, p[0], true);
                }
            }
            'l' => {
                for p in params.iter() {
                    self.set_mode(private, p[0], false);
                }
            }
            // `CSI > 4 ; 2 m` sets a keyboard mode (XTMODKEYS); it is not SGR.
            'm' if intermediates.is_empty() => self.sgr(params),
            'n' => match arg(0) {
                // The colour scheme, which is how a program picks its light
                // or dark look without guessing from the background.
                996 if private => self.report_color_scheme(),
                5 => self.replies.extend_from_slice(b"\x1b[0n"),
                6 => {
                    let (top, _) = self.row_bounds();
                    let r = self.grid.screen.cursor.row.saturating_sub(top) + 1;
                    let c = self.grid.screen.cursor.col + 1;
                    let q = if private { "?" } else { "" };
                    self.replies.extend_from_slice(format!("\x1b[{q}{r};{c}R").as_bytes());
                }
                _ => {}
            },
            // What this is: a VT220 with sixel images (4) and colour (22),
            // which is how programs find out that images work.
            'c' if intermediates.is_empty() => self.replies.extend_from_slice(b"\x1b[?62;4;22c"),
            // And its version, asked for with `CSI > c`.
            'c' if intermediates == b">" => self.replies.extend_from_slice(b"\x1b[>1;10;0c"),
            'q' if intermediates.contains(&b' ') => {
                // DECSCUSR: 0/1 blinking block, 2 steady block, 3/4 underline,
                // 5/6 bar. Zero means "whatever the terminal's default is".
                let n = arg(0);
                self.cursor_style = match n {
                    0 => CursorStyle::default(),
                    1 | 2 => CursorStyle { shape: CursorShape::Block, blink: Some(n == 1) },
                    3 | 4 => CursorStyle { shape: CursorShape::Underline, blink: Some(n == 3) },
                    5 | 6 => CursorStyle { shape: CursorShape::Bar, blink: Some(n == 5) },
                    _ => return,
                };
            }
            'r' => {
                let rows = self.rows();
                let top = arg1(0) - 1;
                let bot = if arg(1) == 0 { rows } else { arg1(1) };
                if top < bot && bot <= rows {
                    self.grid.screen.scroll_top = top;
                    self.grid.screen.scroll_bot = bot;
                    let (t, _) = self.row_bounds();
                    self.grid.screen.cursor.row = t;
                    self.grid.screen.cursor.col = 0;
                    self.grid.screen.cursor.pending_wrap = false;
                }
            }
            's' => self.grid.screen.saved_cursor = self.grid.screen.cursor,
            'u' => match intermediates.first() {
                // Kitty keyboard protocol. Plain `CSI u` is still restore-cursor.
                Some(b'?') => {
                    let f = self.kitty_flags();
                    self.replies.extend_from_slice(format!("\x1b[?{f}u").as_bytes());
                }
                Some(b'>') => {
                    // Push flags; bound the stack so a hostile stream cannot
                    // grow it without limit.
                    if self.kitty_keyboard.len() < 32 {
                        self.kitty_keyboard.push((arg(0) & 0xff) as u8);
                    }
                }
                Some(b'<') => {
                    for _ in 0..arg1(0) {
                        self.kitty_keyboard.pop();
                    }
                }
                Some(b'=') => {
                    let flags = (arg(0) & 0xff) as u8;
                    let mode = if params.iter().count() > 1 { arg(1) } else { 1 };
                    let cur = self.kitty_flags();
                    let next = match mode {
                        2 => cur | flags,  // set given bits
                        3 => cur & !flags, // clear given bits
                        _ => flags,        // replace
                    };
                    if self.kitty_keyboard.is_empty() {
                        self.kitty_keyboard.push(next);
                    } else {
                        *self.kitty_keyboard.last_mut().unwrap() = next;
                    }
                }
                _ => self.restore_cursor(),
            },
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        self.damaged = true;
        match (intermediates.first(), byte) {
            (None, b'D') => self.linefeed(),
            (None, b'E') => {
                self.linefeed();
                self.grid.screen.cursor.col = 0;
            }
            (None, b'M') => self.reverse_index(),
            (None, b'7') => self.grid.screen.saved_cursor = self.grid.screen.cursor,
            (None, b'8') => self.restore_cursor(),
            (None, b'H') => {
                let col = self.grid.screen.cursor.col;
                if let Some(t) = self.tab_stops.get_mut(col) {
                    *t = true;
                }
            }
            (None, b'c') => {
                // RIS resets application state, retaining the user's theme
                // and the palette that future OSC resets should restore.
                let (rows, cols) = (self.rows(), self.cols());
                let sb = self.grid.max_scrollback;
                let palette = self.default_palette.clone();
                let cell_px = self.cell_px;
                let bidi_mode = self.bidi_mode;
                let resets = self.resets + 1;
                *self = Terminal::new(rows, cols, sb);
                self.resets = resets;
                self.set_palette(palette);
                self.cell_px = cell_px;
                self.bidi_mode = bidi_mode;
            }
            (Some(b'('), b'0') => self.dec_graphics = true,
            (Some(b'('), _) => self.dec_graphics = false,
            _ => {}
        }
    }
}

/// Decode standard base64, rejecting anything malformed.
/// Notification text from a program: valid UTF-8, no control characters
/// apart from line breaks, and at most `max` characters.
fn notification_text(bytes: &[u8], max: usize) -> String {
    String::from_utf8_lossy(bytes).chars().filter(|&c| c == '\n' || !c.is_control()).take(max).collect()
}

fn base64_decode(input: &[u8]) -> Option<Vec<u8>> {
    #[inline]
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a') as u32 + 26,
            b'0'..=b'9' => (c - b'0') as u32 + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    }
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for &c in input {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// The text of an OSC from parameter `from` on. The parser splits at every
/// `;`, including those in the text.
fn osc_text(params: &[&[u8]], from: usize) -> String {
    String::from_utf8_lossy(&params.get(from..).unwrap_or_default().join(&b';')).into_owned()
}

/// `%xx` escapes to bytes, as in a file:// URI.
pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() + 0 && i + 2 <= bytes.len() - 1 {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_xcolor(spec: &[u8]) -> Option<Rgb> {
    let s = std::str::from_utf8(spec).ok()?;
    let hex = s.strip_prefix("rgb:")?;
    let mut it = hex.split('/');
    let mut comp = || -> Option<u8> {
        let p = it.next()?;
        let v = u32::from_str_radix(p, 16).ok()?;
        // Scale 1/2/4-hex-digit components down to 8 bits.
        Some(match p.len() {
            1 => (v * 17) as u8,
            2 => v as u8,
            4 => (v >> 8) as u8,
            _ => return None,
        })
    };
    Some(Rgb(comp()?, comp()?, comp()?))
}

/// Feed PTY bytes through the parser into terminal state.
///
/// APC sequences (`ESC _ ... ESC \`) are pulled out of the stream first: vte
/// recognises the state but discards the payload without a callback, and the
/// kitty graphics protocol lives there.
pub struct Vt {
    parser: vte::Parser,
    /// Partial APC payload carried across a chunk boundary.
    apc: Vec<u8>,
    in_apc: bool,
    /// Trailing ESC held back in case it begins an APC introducer.
    held_esc: bool,
}

impl Vt {
    pub fn new() -> Self {
        Vt { parser: vte::Parser::new(), apc: Vec::new(), in_apc: false, held_esc: false }
    }

    pub fn feed(&mut self, term: &mut Terminal, bytes: &[u8]) {
        self.parse(term, bytes);
        // Here rather than on a timer, so output alone keeps memory level.
        term.prune_images();
    }

    fn parse(&mut self, term: &mut Terminal, bytes: &[u8]) {
        let mut rest = bytes;
        // A held ESC from the previous chunk: decide now what it introduced.
        if self.held_esc {
            self.held_esc = false;
            match rest.first() {
                Some(b'_') => {
                    self.in_apc = true;
                    self.apc.clear();
                    rest = &rest[1..];
                }
                _ => self.parser.advance(term, b"\x1b"),
            }
        }

        while !rest.is_empty() {
            if self.in_apc {
                // Collect until ESC \ (or a bare BEL, which some emitters use).
                match rest.iter().position(|&b| b == 0x1b || b == 0x07) {
                    Some(i) => {
                        self.push_apc(&rest[..i]);
                        // The ESC is left for the parser below. Its backslash
                        // does nothing there, now or in the next chunk, and if
                        // the command was cut short it starts something else.
                        rest = &rest[if rest[i] == 0x1b { i } else { i + 1 }..];
                        self.finish_apc(term);
                    }
                    None => {
                        self.push_apc(rest);
                        break;
                    }
                }
                continue;
            }

            match rest.iter().position(|&b| b == 0x1b) {
                Some(i) => {
                    self.parser.advance(term, &rest[..i]);
                    match rest.get(i + 1) {
                        Some(b'_') => {
                            self.in_apc = true;
                            self.apc.clear();
                            rest = &rest[i + 2..];
                        }
                        Some(_) => {
                            self.parser.advance(term, &rest[i..i + 2]);
                            rest = &rest[i + 2..];
                        }
                        None => {
                            // Hold the ESC; the next chunk decides.
                            self.held_esc = true;
                            break;
                        }
                    }
                }
                None => {
                    self.parser.advance(term, rest);
                    break;
                }
            }
        }
    }

    fn push_apc(&mut self, bytes: &[u8]) {
        if self.apc.len() + bytes.len() <= 32 << 20 {
            self.apc.extend_from_slice(bytes);
        }
    }

    fn finish_apc(&mut self, term: &mut Terminal) {
        self.in_apc = false;
        let payload = std::mem::take(&mut self.apc);
        term.handle_apc(&payload);
    }
}

#[allow(dead_code)]
fn _assert_row(_: &Row) {}
