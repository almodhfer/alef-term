//! Measures the space drawn between Arabic words, in cells.
//!
//! A gap should look like one blank cell, and every gap on a line should look
//! alike. Prints the spread over ordinary sentences for each installed Arabic
//! font, and how many words had to be set smaller to fit.
use alef_term::font::Fonts;
use alef_term::layout::Layouter;
use alef_term::term::{BidiMode, Terminal, Vt};

const LINES: &[&str] = &[
    "بسم الله الرحمن الرحيم",
    "افتح الملف ثم احفظ التغييرات",
    "لم يتم العثور على الملف المطلوب في هذا المجلد",
    "اللغة العربية تكتب من اليمين إلى اليسار",
    "تم إنشاء المشروع بنجاح ويمكنك الآن تشغيله",
    "إصلاح خطأ في الترميز عند قراءة الملفات الكبيرة",
    "السلام عليكم ورحمة الله وبركاته",
    "كل عام وأنتم بخير من كل قلبي",
    "هل تريد حذف الملف نهائيا أم نقله إلى سلة المهملات",
    "الذكاء الاصطناعي يغير طريقة كتابة البرامج",
    "قال المعلم لطلابه اكتبوا الدرس ثم راجعوه جيدا",
    "سبحان الله وبحمده سبحان الله العظيم",
];

fn main() {
    let size: f32 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(15.0);
    println!("{size} px; gaps in cells");
    println!("{:20} {:>6} {:>7}  {:>5} {:>5} {:>5} {:>7} {:>7}",
        "font", "scale", "row px", "min", "mean", "max", "spread", "shrunk");
    for family in ["Noto Naskh Arabic", "Amiri", "Scheherazade New", "Geeza Pro", "Noto Sans Arabic", "DejaVu Sans"] {
        let mut fonts = Fonts::with_families(size, None, None, Some(family)).unwrap();
        if fonts.arabic_family != family {
            continue;
        }
        let full = fonts.px_for(alef_term::font::Slot::Arabic);
        let (mut gaps, mut spread, mut shrunk) = (Vec::new(), 0.0f32, 0);
        for line in LINES {
            let mut term = Terminal::new(1, 100, 0);
            Vt::new().feed(&mut term, line.as_bytes());
            let row = &term.grid.screen.rows[0];
            let layout = Layouter::new().layout_row(row, 100, &mut fonts, BidiMode::Auto, true);
            // The pen extent of each word, right to left.
            let mut words: Vec<(f32, f32)> = Vec::new();
            let mut cell = 0;
            for word in line.split(' ') {
                let n = word.chars().count();
                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                for g in layout.glyphs.iter().filter(|g| (cell..cell + n).contains(&g.cell)) {
                    let face = &fonts.faces[g.font];
                    let advance = face.hb.glyph_hor_advance(rustybuzz::ttf_parser::GlyphId(g.glyph)).unwrap_or(0);
                    lo = lo.min(g.x);
                    hi = hi.max(g.x + advance as f32 / face.upem * g.px);
                }
                if layout.glyphs.iter().any(|g| (cell..cell + n).contains(&g.cell) && g.px < full - 0.01) {
                    shrunk += 1;
                }
                words.push((lo, hi));
                cell += n + 1;
            }
            let line_gaps: Vec<f32> = words.windows(2).map(|w| (w[0].0 - w[1].1) / fonts.cell_w).collect();
            let (lo, hi) = line_gaps.iter().fold((f32::MAX, f32::MIN), |(a, b), &g| (a.min(g), b.max(g)));
            spread = spread.max(hi - lo);
            gaps.extend(line_gaps);
        }
        gaps.sort_by(f32::total_cmp);
        let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
        println!("{family:20} {:>6.2} {:>7}  {:>5.2} {mean:>5.2} {:>5.2} {spread:>7.2} {shrunk:>7}",
            fonts.arabic_scale, fonts.cell_h, gaps[0], gaps[gaps.len() - 1]);
    }
}
