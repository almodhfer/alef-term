//! Which way a sentence reads, where the margin or a first word could mislead.
use alef_term::color::Palette;
use alef_term::font::Fonts;
use alef_term::layout::{direction_at_end, Layouter, RowContext};
use alef_term::render::{Canvas, DrawOpts, Renderer};
use alef_term::selection::{logical_line, selected_text, Selection};
use alef_term::term::{BidiMode, Terminal, Vt};

/// Characters of each row as drawn, left to right.
fn rows(text: &str, rows: usize, cols: usize) -> Vec<String> {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(rows, cols, 100);
    term.set_palette(Palette::dark());
    Vt::new().feed(&mut term, text.as_bytes());
    // A cursor at the end of the text would take a column in it.
    Vt::new().feed(&mut term, b"\x1b[?25l");
    let (w, h) = ((cols as f32 * fonts.cell_w) as usize + 24, (rows as f32 * fonts.cell_h) as usize + 20);
    let mut buf = vec![0; w * h];
    let mut renderer = Renderer::new();
    renderer.draw(&mut Canvas { buf: &mut buf, width: w, height: h }, &term, &mut fonts, &DrawOpts::default());
    (0..rows).map(|r| {
        let (row, layout) = (term.grid.viewport_row(r), renderer.row_layout(r).unwrap());
        (0..cols).map(|c| row.cells[layout.cell_at(c)].ch).collect::<String>().trim_end().to_string()
    }).collect()
}

#[test]
fn a_wrapped_sentence_keeps_its_direction_on_the_next_row() {
    // 11 columns: the second row starts with the English word.
    let drawn = rows("افتح الملف README ثم", 3, 11);
    assert_eq!(drawn[0].trim(), "فلملا حتفا");
    assert_eq!(drawn[1], "مث README", "README comes first, so it belongs on the right");
}

#[test]
fn a_wrapped_english_sentence_stays_left_to_right() {
    let drawn = rows("Please open مرحبا now", 3, 12);
    assert_eq!(drawn[1], "ابحرم now");
}

#[test]
fn direction_is_found_when_the_sentence_starts_above_the_screen() {
    // Two rows visible; the start of the sentence has scrolled away.
    let drawn = rows("افتح الملف README ثم، README أيضا", 2, 11);
    assert_eq!(drawn[0], "،مث README");
    assert_eq!(drawn[1], "اضيأ README");
}

#[test]
fn a_new_column_does_not_inherit_a_direction() {
    assert_eq!(direction_at_end("مرحبا بالعالم", None), Some(true));
    assert_eq!(direction_at_end("مرحبا  hello there", None), Some(false));
    assert_eq!(direction_at_end("hello │ مرحبا", None), Some(true));
    assert_eq!(direction_at_end("مرحبا  ", None), None);
}

#[test]
fn decimals_and_arabic_alternatives_are_not_paths() {
    let visual = |text: &str| {
        let mut fonts = Fonts::new(16.0, None).unwrap();
        let mut term = Terminal::new(1, 40, 0);
        Vt::new().feed(&mut term, text.as_bytes());
        let row = &term.grid.screen.rows[0];
        let l = Layouter::new().layout_row_ctx(row, 40, &mut fonts, BidiMode::Auto, true, RowContext::default());
        (0..40).map(|c| row.cells[l.cell_at(c)].ch).collect::<String>().trim_end().to_string()
    };
    assert_eq!(visual("3.5 مليون"), "نويلم 3.5");
    assert_eq!(visual("و/أو الملف README"), "README فلملا وأ/و");
    // Real paths and file names still read left to right.
    assert_eq!(visual("src/ملف مرحبا"), "src/ابحرم فلم");
    assert_eq!(visual("تقرير.pdf مرحبا"), "ريرقت.pdf ابحرم");
}

#[test]
fn a_sentence_that_wraps_just_before_a_space_keeps_its_direction() {
    // 10 columns: the first row ends with the word, so the second starts with
    // the blank after it.
    let drawn = rows("افتح الملف README ثم", 3, 10);
    assert_eq!(drawn[1], " مث README");
    // The same once the first row is above the screen.
    let drawn = rows("افتح الملف README ثم\r\n\n", 3, 10);
    assert_eq!(drawn[0], " مث README");
    // Two blanks set off a column of their own, which reads by its own words.
    assert_eq!(rows("افتح الملف  README ثم", 3, 10)[1], "  README ث");
}

#[test]
fn two_blanks_across_the_margin_still_separate_columns() {
    // One blank ends the first row and the other starts the second, which then
    // reads by its own words, as it does when the text fits on one row.
    let text = "افتح الملف  README ثم";
    assert_eq!(rows(text, 2, 11)[1], " README مث");
    assert!(rows(text, 1, 40)[0].ends_with("README مث"));
    // The same once the first row is above the screen.
    assert_eq!(rows(&format!("{text}\r\n"), 2, 11)[0], " README مث");
}

#[test]
fn a_cleared_or_other_screen_does_not_continue_the_history_above_it() {
    // The command wraps, its first row scrolls into the history and the second
    // is at the top of the screen when something else takes its place.
    let above = "echo one two three\r\n\r\n";
    let alone = rows("سلام vim", 1, 12)[0].clone();
    assert_eq!(alone, "vim مالس");
    for next in ["\x1b[H\x1b[2J", "\x1b[H\x1b[J", "\x1b[?1049h\x1b[H"] {
        assert_eq!(rows(&format!("{above}{next}سلام vim"), 3, 12)[0], alone, "{next:?}");
        // Nor do the two become one line when copied.
        let mut term = Terminal::new(3, 12, 100);
        Vt::new().feed(&mut term, format!("{above}{next}top").as_bytes());
        let first = term.grid.scrollback.len();
        assert_eq!(first, 1, "one row in the history");
        assert_eq!(logical_line(&term, first), (first, first), "{next:?}");
        let all = Selection { start: (0, 0), end: (first, 11), block: false };
        assert_eq!(selected_text(&term, all), "echo one two\ntop", "{next:?}");
    }
    // Back on the first screen the command is one line again.
    let mut term = Terminal::new(3, 12, 100);
    Vt::new().feed(&mut term, format!("{above}\x1b[?1049htop\x1b[?1049l").as_bytes());
    assert_eq!(logical_line(&term, 0), (0, 1));
}

#[test]
fn wrapped_arabic_command_after_osc_133_prompt_keeps_rtl_when_scrolled() {
    // 14 cols: row 0 ("user@h % افتح ") scrolls above the 2-row viewport, so
    // row 1 starts with an LTR token ("README") and must inherit RTL via
    // direction_above after skipping the PROMPT cells.
    let prompt_and_cmd = "\x1b]133;A\x07user@h % \x1b]133;B\x07افتح README ثم، عربي";
    let drawn = rows(prompt_and_cmd, 2, 14);
    assert_eq!(drawn[0], "برع ،مث README", "second row should inherit RTL after scrolled prompt row");
    assert_eq!(drawn[1], "ي");
}

#[test]
fn wrapped_arabic_command_with_trailing_rprompt_keeps_rtl_when_scrolled() {
    // Row 0 has a left prompt, Arabic input, and a trailing k=r RPROMPT wrapped
    // in OSC 133;A;k=r .. 133;B. direction_above must skip the leading prompt
    // and filter out the trailing RPROMPT without skipping past the Arabic input.
    let cols = 20;
    let prompt_and_cmd = concat!(
        "\x1b]133;A\x07user@h % \x1b]133;B\x07افتح ",
        "\x1b]133;A;k=r\x07 12:34\x1b]133;B\x07",
        "README ثم، عربي هنان\r\n"
    );
    let drawn = rows(prompt_and_cmd, 2, cols);
    assert_eq!(
        drawn[0], "نانه يبرع ،مث README",
        "row 1 starting with README must inherit RTL even when row 0 has a trailing k=r RPROMPT"
    );
}
