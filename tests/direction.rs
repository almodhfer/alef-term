//! Which way a sentence reads, where the margin or a first word could mislead.
use alef_term::color::Palette;
use alef_term::font::Fonts;
use alef_term::layout::{direction_at_end, Layouter, RowContext};
use alef_term::render::{Canvas, DrawOpts, Renderer};
use alef_term::term::{BidiMode, Terminal, Vt};

/// Characters of each row as drawn, left to right.
fn rows(text: &str, rows: usize, cols: usize) -> Vec<String> {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(rows, cols, 100);
    term.set_palette(Palette::dark());
    Vt::new().feed(&mut term, text.as_bytes());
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
