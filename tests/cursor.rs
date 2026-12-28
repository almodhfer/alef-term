//! The cursor on and after Arabic text, where letters do not fill their cells:
//! it belongs on the letter it is on, and while typing where the next letter
//! goes, which for Arabic is at the left end of the text.
use alef_term::color::{Palette, Rgb};
use alef_term::font::Fonts;
use alef_term::layout::{caret_at, Layouter, RowContext, RowLayout};
use alef_term::render::{Canvas, DrawOpts, Renderer};
use alef_term::selection::Selection;
use alef_term::term::{BidiMode, CursorShape, Terminal, Vt};

const COLS: usize = 80;
const LONG: &str = "لم يتم العثور على الملف المطلوب في هذا المجلد";
const FAMILIES: [Option<&str>; 4] = [None, Some("Noto Naskh Arabic"), Some("Amiri"), Some("Scheherazade New")];

fn fonts(family: Option<&str>) -> Fonts {
    Fonts::with_families(16.0, None, None, family).unwrap()
}

fn terminal(bytes: &str) -> Terminal {
    let mut term = Terminal::new(1, COLS, 0);
    term.set_palette(Palette::dark());
    Vt::new().feed(&mut term, bytes.as_bytes());
    term
}

fn layout(term: &Terminal, fonts: &mut Fonts) -> RowLayout {
    Layouter::new().layout_row(&term.grid.screen.rows[0], COLS, fonts, BidiMode::Auto, true)
}

/// Left and right ends of what the cells `from..to` draw, in cells.
fn text_ends(layout: &RowLayout, fonts: &Fonts, from: usize, to: usize) -> (f32, f32) {
    let glyphs = layout.glyphs.iter().filter(|g| (from..to).contains(&g.cell));
    let (lo, hi) = glyphs.fold((f32::MAX, f32::MIN), |(lo, hi), g| {
        let face = &fonts.faces[g.font];
        let advance = face.hb.glyph_hor_advance(rustybuzz::ttf_parser::GlyphId(g.glyph)).unwrap_or(0);
        (lo.min(g.x), hi.max(g.x + advance as f32 / face.upem * g.px * g.stretch))
    });
    (lo / fonts.cell_w, hi / fonts.cell_w)
}

/// The row as it is drawn with the cursor on it.
fn typing(term: &Terminal, fonts: &mut Fonts) -> RowLayout {
    let row = &term.grid.screen.rows[0];
    let caret = caret_at(row, COLS, term.grid.screen.cursor.col);
    Layouter::new().layout_row_ctx(row, COLS, fonts, BidiMode::Auto, true, RowContext { caret, ..Default::default() })
}

/// Where the terminal's cursor is drawn, in cells.
fn cursor(term: &Terminal, fonts: &mut Fonts) -> (f32, f32) {
    let layout = typing(term, fonts);
    let (x, w) = layout.drawn(layout.column_of(term.grid.screen.cursor.col), fonts.cell_w);
    (x / fonts.cell_w, w / fonts.cell_w)
}

/// One row of pixels per frame, from the middle of the text row.
struct Screen {
    fonts: Fonts,
    renderer: Renderer,
}

impl Screen {
    fn new() -> Screen {
        Screen { fonts: fonts(None), renderer: Renderer::new() }
    }

    fn draw(&mut self, term: &Terminal, opts: &DrawOpts) -> Vec<u32> {
        let (w, h) = (COLS * self.fonts.cell_w as usize + 24, self.fonts.cell_h as usize + 20);
        let mut buf = vec![0; w * h];
        self.renderer.draw(&mut Canvas { buf: &mut buf, width: w, height: h }, term, &mut self.fonts, opts);
        buf
    }

    /// First pixel and width of `colour` along the top of the row, clear of the
    /// letters. It must be one unbroken piece.
    fn painted(&mut self, term: &Terminal, opts: &DrawOpts, colour: Rgb) -> (usize, usize) {
        let buf = self.draw(term, opts);
        let width = COLS * self.fonts.cell_w as usize + 24;
        let top = self.renderer.pad_y as usize * width;
        let at: Vec<usize> = (0..width).filter(|x| buf[top + x] == colour.pack()).collect();
        assert!(!at.is_empty(), "nothing painted");
        assert_eq!(at[at.len() - 1] - at[0] + 1, at.len(), "painted in more than one piece");
        (at[0] - self.renderer.pad_x as usize, at.len())
    }
}

/// A frame in the off half of the cursor's blink.
fn no_cursor() -> DrawOpts<'static> {
    DrawOpts { cursor_on: false, ..Default::default() }
}

#[test]
fn the_cursor_stays_on_the_letter_it_is_on() {
    for family in FAMILIES {
        let mut fonts = fonts(family);
        for (text, from, to) in [
            (LONG, 0, 45),
            ("$ echo مرحبا بالعالم", 7, 20),
            ("echo \"مرحبا بالعالم\"", 6, 19),
            ("لا إله إلا الله", 0, 15),
            ("│ الاسم      │ مستند  │", 2, 7),
            ("ls   ملفاتي   src", 5, 11),
        ] {
            let layout = layout(&terminal(text), &mut fonts);
            let (left, right) = text_ends(&layout, &fonts, from, to);
            for cell in from..to {
                let (x, w) = layout.drawn(layout.column_of(cell), fonts.cell_w);
                let (x, end) = (x / fonts.cell_w, (x + w) / fonts.cell_w);
                assert!(w > 0.0, "{family:?} {text:?}: cell {cell} has no width");
                assert!(x > left - 0.05 && end < right + 0.05,
                    "{family:?} {text:?}: cell {cell} at {x:.2}..{end:.2}, but the text is at {left:.2}..{right:.2}");
            }
        }
    }
}

#[test]
fn the_cursor_is_left_of_the_arabic_being_typed() {
    // At a prompt, on a bare line, in quotes, with something at the right of
    // the row, in a box, and in bold, which is wider.
    for (before, after) in [
        ("$ ", ""), ("", ""), ("$ git commit -m \"", ""),
        ("$ ", "\x1b7\x1b[70G~/dir\x1b8"), ("│ > ", "\x1b7\x1b[80G│\x1b8"), ("> ", "\x1b[1m"),
    ] {
        for family in FAMILIES {
            let mut fonts = fonts(family);
            let mut term = terminal(before);
            Vt::new().feed(&mut term, after.as_bytes());
            let from = before.chars().count();
            let mut spaces = 0;
            for (n, ch) in LONG.chars().enumerate() {
                Vt::new().feed(&mut term, ch.to_string().as_bytes());
                spaces = if ch == ' ' { spaces + 1 } else { 0 };
                let (x, w) = cursor(&term, &mut fonts);
                let (left, _) = text_ends(&typing(&term, &mut fonts), &fonts, from, from + n + 1);
                assert_eq!((x, w), (from as f32, 1.0), "{family:?} {before:?}: it stays put, the text grows away from it");
                let (least, most) = if spaces == 0 { (-0.01, 0.5) } else { (0.5, 1.6) };
                let gap = left - (x + w);
                assert!((least..=most).contains(&gap), "{family:?} {before:?} {after:?}: {gap:.2} cells after {ch:?}");
            }
        }
    }
}

#[test]
fn the_cursor_is_where_the_next_letter_appears() {
    // Whatever was typed last, more of the same goes where the cursor was.
    for (text, next) in [
        ("$ echo مرحبا", "ب"), ("$ echo مرحبا ", "ب"), ("مرحبا", "ب"), ("مرحبا ", "ب"), ("مرحبا، ", "ب"),
        ("$ echo مرحبا،", "ب"), ("$ echo مرحبا ،", "ب"), ("$ echo مرحبا، ", "ب"), ("$ echo مرحبا. ", "ب"), ("$ echo مرحبا: ", "ب"),
        ("$ echo مرحبا file", "s"), ("$ echo مرحبا 42", "7"), ("$ echo مرحبا ٤٢", "٧"),
        ("مرحبا file", "s"), ("مرحبا 42", "7"), ("$ echo hello", "s"),
    ] {
        let mut fonts = fonts(None);
        let mut term = terminal(text);
        let cell = term.grid.screen.cursor.col;
        let before = typing(&term, &mut fonts).column_of(cell);
        Vt::new().feed(&mut term, next.as_bytes());
        let after = typing(&term, &mut fonts);
        let landed = after.column_of(cell);
        assert!(before.abs_diff(landed) <= 1, "{text:?}: cursor in column {before}, but {next:?} appeared in {landed}");
        // And it moved on to the far side of what was typed.
        let rtl = after.is_rtl(cell);
        let now = after.column_of(cell + 1);
        assert_eq!(now < landed, rtl, "{text:?}: {next:?} in {landed}, cursor in {now}");
    }
}

#[test]
fn the_row_moves_only_for_a_cursor_at_the_end_of_arabic() {
    let mut fonts = fonts(None);
    let placed = |l: &RowLayout| (l.visual_cells.clone(), l.glyphs.iter().map(|g| (g.cell, g.x)).collect::<Vec<_>>());
    let end = LONG.chars().count();
    for (text, cells) in [
        // On the letters, on a space between words, and away from the text.
        (LONG.to_string(), (0..end).chain(end + 2..COLS).collect::<Vec<_>>()),
        ("$ echo hello world".into(), (0..COLS).collect()),
        ("مرحبا     hello".into(), (13..COLS).collect()),
    ] {
        let mut term = terminal(&text);
        let still = placed(&layout(&term, &mut fonts));
        for cell in cells {
            term.grid.screen.cursor.col = cell;
            assert!(placed(&typing(&term, &mut fonts)) == still, "{text:?}: moved for a cursor on cell {cell}");
        }
    }
    // And then by one cell. The two blanks after the text go with it, and
    // everything past them stays where it is.
    let term = terminal(&format!("$ echo مرحبا\x1b7\x1b[70G~/dir\x1b8"));
    let (still, moved) = (layout(&term, &mut fonts), typing(&term, &mut fonts));
    let mut columns = moved.visual_cells.clone();
    columns.sort_unstable();
    assert_eq!(columns, (0..COLS).collect::<Vec<_>>(), "every cell has one column");
    for cell in (0..7).chain(15..COLS) {
        assert_eq!(still.drawn(still.column_of(cell), 1.0), moved.drawn(moved.column_of(cell), 1.0), "cell {cell}");
    }
    for cell in 7..12 {
        assert_eq!(moved.column_of(cell), still.column_of(cell) + 1);
    }
}

#[test]
fn the_cursor_has_a_place_after_every_kind_of_ending() {
    let mut fonts = fonts(None);
    for text in ["42|مرحبا|", "903,عنوان,", "12:", "12:نص", "│مرحبا", "\tمرحبا", "مرحبا\u{200f}", "مرحبا日", "مرحبا🎉", "🎉 مرحبا", "مرحبا (", "42 مرحبا"] {
        for spaced in ["", " "] {
            let term = terminal(&format!("{text}{spaced}"));
            let layout = typing(&term, &mut fonts);
            let mut cells = layout.visual_cells.clone();
            cells.sort_unstable();
            assert_eq!(cells, (0..COLS).collect::<Vec<_>>(), "{text:?}{spaced:?}");
            let cell = term.grid.screen.cursor.col;
            assert!(layout.glyphs.iter().all(|g| g.cell != cell), "{text:?}: something is drawn for the cursor");
        }
    }
}

#[test]
fn a_blinking_cursor_does_not_move_the_row() {
    let mut screen = Screen::new();
    let term = terminal("$ echo مرحبا");
    let mut columns = |on| {
        screen.draw(&term, &DrawOpts { cursor_on: on, ..Default::default() });
        screen.renderer.row_layout(0).unwrap().visual_cells.clone()
    };
    assert_eq!(columns(true), columns(false));
}

#[test]
fn a_bar_stands_against_the_letters() {
    let mut screen = Screen::new();
    let cw = screen.fonts.cell_w;
    let opts = DrawOpts { cursor_shape: CursorShape::Bar, ..Default::default() };
    let mut bar = |text: &str| screen.painted(&terminal(text), &opts, Palette::dark().cursor);
    // At the right of its cell when the text is on its right.
    for (text, edge) in [("$ echo مرحبا", 8.0), ("مرحبا", 1.0), ("$ echo hello", 12.0), ("$ echo مرحبا 42", 9.0)] {
        let (x, w) = bar(text);
        assert!(w as f32 <= (cw * 0.2).max(2.0), "{w} pixels thick");
        let nearest = (x as f32 - edge * cw).abs().min(((x + w) as f32 - edge * cw).abs());
        assert!(nearest <= 1.0, "{text:?}: bar at {x}, not {}", edge * cw);
    }
}

#[test]
fn past_two_blanks_the_cursor_is_where_the_next_character_appears() {
    let mut fonts = fonts(None);
    for col in [47, 48, 60, 79] {
        let mut term = terminal(&format!("{LONG}\x1b[{}G", col + 1));
        let (x, _) = cursor(&term, &mut fonts);
        Vt::new().feed(&mut term, b"X");
        let layout = layout(&term, &mut fonts);
        let drawn = layout.glyphs.iter().find(|g| g.cell == col).unwrap().x / fonts.cell_w;
        assert!((drawn - x).abs() < 0.5, "cursor at {x} but the character at {drawn}");
        assert_eq!(x, col as f32);
        assert_eq!(layout.column_at((col as f32 + 0.5) * fonts.cell_w, fonts.cell_w), col, "a click lands on it");
    }
}

#[test]
fn every_cursor_shape_is_drawn_on_the_first_letter() {
    let term = terminal(&format!("{LONG}\x1b[1G"));
    let mut screen = Screen::new();
    let (_, right) = text_ends(&layout(&term, &mut screen.fonts), &screen.fonts, 0, 45);
    let cw = screen.fonts.cell_w;
    for (shape, focused) in [(CursorShape::Block, true), (CursorShape::Bar, true), (CursorShape::Block, false)] {
        let opts = DrawOpts { cursor_shape: shape, focused, ..Default::default() };
        let (x, w) = screen.painted(&term, &opts, term.palette.cursor);
        assert!(w as f32 <= cw * 1.5, "{shape:?}: {w} pixels wide");
        assert!(((x + w) as f32 - right * cw).abs() < cw * 0.5, "{shape:?}: ends at {} not {}", x + w, right * cw);
    }
}

#[test]
fn a_cursor_the_program_paints_is_placed_like_ours() {
    let mut screen = Screen::new();
    let cw = screen.fonts.cell_w;
    let blue = Palette::dark().colors[4];
    // After the text and after a typed space, where the next letter goes.
    for text in [LONG.to_string(), format!("{LONG} ")] {
        let term = terminal(&format!("\x1b[?25l> {text}\x1b[44m \x1b[0m"));
        let (x, w) = screen.painted(&term, &DrawOpts::default(), blue);
        assert_eq!((x, w), (2 * cw as usize, cw as usize), "{text:?}");
    }
    // On the first letter.
    let term = terminal(&format!("\x1b[?25l> \x1b[44mل\x1b[0m{}", &LONG["ل".len()..]));
    let (_, right) = text_ends(&layout(&term, &mut screen.fonts), &screen.fonts, 2, 47);
    let (x, w) = screen.painted(&term, &DrawOpts::default(), blue);
    assert!(w as f32 <= cw * 1.05, "{w} pixels wide");
    assert!(((x + w) as f32 / cw - right).abs() < 0.6, "ends at {} not {right}", (x + w) as f32 / cw);
}

#[test]
fn panels_and_coloured_blanks_keep_their_columns() {
    let mut screen = Screen::new();
    let cw = screen.fonts.cell_w as usize;
    let blue = Palette::dark().colors[4];
    for (bytes, from, columns) in [
        // Exactly as wide as its text, with a blank after it, and with more.
        (format!("\x1b[44m{LONG}\x1b[0m"), 0, 45),
        (format!("\x1b[44m{LONG} \x1b[0m"), 0, 46),
        (format!("\x1b[44m{LONG}     \x1b[0m"), 0, 50),
        // A block of colour after plain text, and one on its own.
        (format!("{LONG}\x1b[44m     \x1b[0m"), 45, 5),
        (format!("{LONG}\x1b[60G\x1b[44m \x1b[0m"), 59, 1),
        (format!("{LONG}\x1b[48G\x1b[44m \x1b[0m"), 47, 1),
        // Inside a table.
        ("│ \x1b[44mالاسم\x1b[0m      │".into(), 2, 5),
    ] {
        let at = screen.painted(&terminal(&format!("\x1b[?25l{bytes}")), &no_cursor(), blue);
        assert_eq!(at, (from * cw, columns * cw), "{bytes:?}");
    }
}

#[test]
fn recolouring_a_row_does_not_depend_on_what_was_drawn_before() {
    let mut kept = Screen::new();
    let mut term = terminal(LONG);
    kept.draw(&term, &DrawOpts::default());
    for bytes in ["\x1b[61G\x1b[44m \x1b[0m", "\x1b[46G\x1b[44m \x1b[0m", "\x1b[46G\x1b[7m \x1b[0m", "\x1b[1G\x1b[41mل\x1b[0m"] {
        Vt::new().feed(&mut term, bytes.as_bytes());
        let opts = DrawOpts::default();
        assert!(kept.draw(&term, &opts) == Screen::new().draw(&term, &opts), "{bytes:?}: differs from a fresh frame");
    }
}

#[test]
fn a_line_number_that_changes_colour_goes_to_its_gutter() {
    // Editors light up the number of the line the cursor is on. A number in a
    // colour of its own is a gutter, and one like the text belongs to it.
    let mut kept = Screen::new();
    let mut term = terminal("\x1b[?25l42 افتح الملف");
    for bytes in ["", "\x1b[1G\x1b[33m42\x1b[0m", "\x1b[1G\x1b[2m42\x1b[0m", "\x1b[1G42"] {
        Vt::new().feed(&mut term, bytes.as_bytes());
        let opts = DrawOpts::default();
        assert!(kept.draw(&term, &opts) == Screen::new().draw(&term, &opts), "{bytes:?}: differs from a fresh frame");
    }
}

#[test]
fn the_selection_covers_the_letters_and_not_the_room_after_them() {
    let mut screen = Screen::new();
    let cw = screen.fonts.cell_w;
    // With the cursor at the end of the text, and with it elsewhere.
    for bytes in [LONG.to_string(), format!("{LONG}\x1b[70G")] {
        let term = terminal(&bytes);
        let layout = typing(&term, &mut screen.fonts);
        for (from, to) in [(0, 44), (0, 1), (40, 44)] {
            let (left, right) = text_ends(&layout, &screen.fonts, from, to + 1);
            let opts = DrawOpts { selection: Some(Selection { start: (0, from), end: (0, to), block: false }), ..no_cursor() };
            let (x, w) = screen.painted(&term, &opts, term.palette.selection_bg);
            assert!((x as f32 / cw - left).abs() < 0.3, "{from}..={to} starts at {x}");
            assert!(((x + w) as f32 / cw - right).abs() < 0.3, "{from}..={to} ends at {}", x + w);
        }
        // On to the next line it is one piece, to the edge.
        let opts = DrawOpts { selection: Some(Selection { start: (0, 0), end: (1, 0), block: false }), ..no_cursor() };
        assert_eq!(screen.painted(&term, &opts, term.palette.selection_bg), (0, COLS * cw as usize));
    }
}

#[test]
fn the_cursor_changes_nothing_outside_itself() {
    // A block over part of a joined letter must not wipe out the rest of it.
    let mut screen = Screen::new();
    for family in FAMILIES {
        screen.fonts = fonts(family);
        let width = COLS * screen.fonts.cell_w as usize + 24;
        for text in ["لا إله إلا الله", "أرسلان", "fine \x1b[3mitalic\x1b[0m قصص"] {
            let mut term = terminal(text);
            for cell in 0..term.grid.screen.cursor.col {
                term.grid.screen.cursor.col = cell;
                screen.renderer = Renderer::new();
                let without = screen.draw(&term, &no_cursor());
                let with = screen.draw(&term, &DrawOpts::default());
                let layout = screen.renderer.row_layout(0).unwrap();
                let (x, w) = layout.drawn(layout.column_of(cell), screen.fonts.cell_w);
                let cw = screen.fonts.cell_w;
                let (w, x) = (w.max(cw * 0.5), x - (w.max(cw * 0.5) - w) * 0.5 + screen.renderer.pad_x);
                let inside = x.round() as usize..(x + w).round() as usize;
                let changed = without.iter().zip(&with).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i % width);
                for px in changed {
                    assert!(inside.contains(&px), "{family:?} {text:?}: cursor on cell {cell} covers {inside:?} but changed {px}");
                }
            }
        }
    }
}

#[test]
fn caret_does_not_jump_into_arabic_prompt_dir() {
    let term = terminal("\x1b]133;A\x07~/مشاريع % \x1b]133;B\x07");
    let row = &term.grid.screen.rows[0];
    let col = term.grid.screen.cursor.col;
    assert_eq!(caret_at(row, COLS, col), None, "empty input after Arabic prompt dir must not pull caret into prompt");
}
