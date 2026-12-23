//! The space between Arabic words: even along a line, close to one blank cell,
//! and with everything drawn by column following the letters.
use alef_term::font::{Fonts, Slot};
use alef_term::layout::{Layouter, RowLayout};
use alef_term::term::{BidiMode, Terminal, Vt};

const COLS: usize = 80;

struct Line {
    fonts: Fonts,
    layout: RowLayout,
    text: Vec<char>,
}

impl Line {
    fn new(text: &str) -> Line {
        let mut fonts = Fonts::new(16.0, None).unwrap();
        let mut term = Terminal::new(1, COLS, 0);
        Vt::new().feed(&mut term, text.as_bytes());
        let layout = Layouter::new().layout_row(&term.grid.screen.rows[0], COLS, &mut fonts, BidiMode::Auto, true);
        Line { fonts, layout, text: text.chars().collect() }
    }

    /// Left and right ends of the ink of cells `from..to`, in cells.
    fn extent(&self, from: usize, to: usize) -> (f32, f32) {
        let glyphs = self.layout.glyphs.iter().filter(|g| (from..to).contains(&g.cell));
        let (lo, hi) = glyphs.fold((f32::MAX, f32::MIN), |(lo, hi), g| {
            let face = &self.fonts.faces[g.font];
            let advance = face.hb.glyph_hor_advance(rustybuzz::ttf_parser::GlyphId(g.glyph)).unwrap_or(0);
            (lo.min(g.x), hi.max(g.x + advance as f32 / face.upem * g.px))
        });
        (lo / self.fonts.cell_w, hi / self.fonts.cell_w)
    }

    fn words(&self) -> Vec<(f32, f32)> {
        let mut cell = 0;
        self.text.split(|c| *c == ' ').map(|word| {
            let from = cell;
            cell += word.len() + 1;
            self.extent(from, from + word.len())
        }).collect()
    }

    fn gaps(&self) -> Vec<f32> {
        self.words().windows(2).map(|w| w[0].0 - w[1].1).collect()
    }
}

#[test]
fn gaps_on_a_line_are_alike_and_about_one_cell() {
    for text in [
        "لم يتم العثور على الملف المطلوب في هذا المجلد",
        "افتح الملف ثم احفظ التغييرات",
        "كل عام وأنتم بخير من كل قلبي",
        "بسم الله الرحمن الرحيم",
    ] {
        let gaps = Line::new(text).gaps();
        for gap in &gaps {
            assert!((gap - gaps[0]).abs() < 0.02, "{text}: uneven gaps {gaps:?}");
            assert!((0.55..=1.3).contains(gap), "{text}: gap of {gap} cells");
        }
    }
}

#[test]
fn a_quoted_phrase_does_not_pull_its_words_apart() {
    let line = Line::new("echo \"مرحبا بالعالم\"");
    let (first, second) = (line.extent(6, 11), line.extent(12, 19));
    assert!(first.0 - second.1 <= 1.3, "gap of {} cells", first.0 - second.1);
}

#[test]
fn a_file_name_stays_against_its_extension() {
    // At the margin, after other text, and inside a table.
    for (text, from) in [("تقرير.pdf", 0), ("ls تقرير.pdf", 3), ("│ تقرير.pdf │", 2)] {
        let line = Line::new(text);
        let (_, right) = line.extent(from, from + 5);
        let dot = line.layout.column_of(from + 5) as f32;
        assert!((dot - right).abs() < 0.3, "{text}: {} cells between the name and the dot", dot - right);
    }
}

#[test]
fn arabic_keeps_one_size_along_ordinary_text() {
    let line = Line::new("هل تريد حذف الملف نهائيا أم نقله إلى سلة المهملات");
    let full = line.fonts.px_for(Slot::Arabic);
    assert!(line.layout.glyphs.iter().all(|g| (g.px - full).abs() < 0.01));
}

#[test]
fn columns_follow_the_letters_and_leave_no_holes() {
    let line = Line::new("error: لم يتم العثور على الملف 'main.rs' (السطر ٤٢ من 128)");
    let cell_w = line.fonts.cell_w;
    let mut x = 0.0;
    for col in 0..COLS {
        let (left, width) = line.layout.span(col, cell_w);
        assert!((left - x).abs() < 0.01, "column {col} starts at {left}, not {x}");
        x = left + width;
        if width > 1.0 {
            assert_eq!(line.layout.column_at(left + width / 2.0, cell_w), col, "a click lands on its column");
        }
    }
    assert!((x - COLS as f32 * cell_w).abs() < 0.01, "the row keeps its width");
    // Each letter is drawn inside the column that is highlighted for it.
    for g in line.layout.glyphs.iter().filter(|g| ('ء'..='ي').contains(&line.text[g.cell])) {
        let (left, width) = line.layout.span(line.layout.column_of(g.cell), cell_w);
        assert!(g.x > left - cell_w * 0.6 && g.x < left + width + cell_w * 0.6,
            "{:?} drawn at {} but its column is {left}..{}", line.text[g.cell], g.x, left + width);
    }
    // Latin text never leaves the grid.
    for cell in (0..6).chain(31..38) {
        let col = line.layout.column_of(cell);
        assert_eq!(line.layout.span(col, cell_w), (col as f32 * cell_w, cell_w), "cell {cell}");
    }
}

#[test]
fn a_word_partly_in_bold_is_not_broken_apart() {
    // Only the style changes, so the two parts must meet.
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(1, COLS, 0);
    Vt::new().feed(&mut term, "و\x1b[1mعريض\x1b[0m".as_bytes());
    let layout = Layouter::new().layout_row(&term.grid.screen.rows[0], COLS, &mut fonts, BidiMode::Auto, true);
    let (waw, _) = layout.span(layout.column_of(0), fonts.cell_w);
    let (ain, width) = layout.span(layout.column_of(1), fonts.cell_w);
    assert!((waw - (ain + width)).abs() < 0.01);
}

#[test]
fn room_freed_by_closing_punctuation_passes_to_the_next_words() {
    // The bracket and comma close up to their word; the words after them follow
    // rather than leaving the room behind as one wide gap.
    let line = Line::new("(الجزء الثالث), شكيب أرسلان");
    let comma = line.layout.span(line.layout.column_of(14), line.fonts.cell_w).0 / line.fonts.cell_w;
    let (_, next) = line.extent(16, 20);
    assert!((0.5..=1.6).contains(&(comma - next)), "{} cells after the comma", comma - next);
    let (last_word, _) = line.extent(7, 13);
    let bracket = line.layout.span(line.layout.column_of(13), line.fonts.cell_w);
    assert!((last_word - (bracket.0 + bracket.1) / line.fonts.cell_w).abs() < 0.3, "the bracket touches its word");
}
