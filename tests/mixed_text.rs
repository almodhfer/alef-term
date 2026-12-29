//! Mixed-direction regressions: the English word, punctuation and caret must
//! agree with the visual cell map while the terminal stores logical text.
use alef_term::font::Fonts;
use alef_term::layout::Layouter;
use alef_term::term::{BidiMode, Terminal, Vt};

fn visual(text: &str, mode: BidiMode) -> String {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(1, 100, 0);
    Vt::new().feed(&mut term, text.as_bytes());
    let row = &term.grid.screen.rows[0];
    let layout = Layouter::new().layout_row(row, 100, &mut fonts, mode, true);
    for cell in 0..100 {
        assert_eq!(layout.cell_at(layout.column_of(cell)), cell);
    }
    (0..100).map(|col| row.cells[layout.cell_at(col)].ch).collect::<String>().trim_end().to_string()
}

#[test]
fn arabic_sentence_with_one_english_word_keeps_sentence_order_by_default() {
    assert_eq!(visual("افتح الملف README ثم احفظ التغييرات", BidiMode::default()),
        "تارييغتلا ظفحا مث README فلملا حتفا");
}

#[test]
fn english_sentences_and_shell_prompts_keep_their_frame() {
    for text in ["$ مرحبا README", "% مرحبا README", "❯ مرحبا README", "> مرحبا README",
                 "~/مشاريع $ echo مرحبا", "Read مرحبا in README"] {
        assert_eq!(visual(text, BidiMode::Auto), visual(text, BidiMode::ForceLtr), "{text}");
    }
}

#[test]
fn automatic_direction_preserves_table_columns_and_latin_numbers() {
    assert_eq!(visual("│افتح README الآن│  123.45  │abc│", BidiMode::Auto),
        "│نآلا README حتفا│  123.45  │abc│");
}

#[test]
fn table_cell_padding_stays_on_its_own_side_of_an_arabic_field() {
    assert_eq!(visual("│ مؤانسة     │ والمؤانسة» │", BidiMode::Auto),
        "│ ةسناؤم     │ »ةسناؤملاو │");
}

#[test]
fn english_sentence_opening_with_an_arabic_word_stays_left_to_right() {
    for text in ["- حفيف (Hafeef): the rustle of leaves and turning pages.",
                 "- طرس (Tirs): a written page or parchment, plural طروس."] {
        assert_eq!(visual(text, BidiMode::Auto), visual(text, BidiMode::ForceLtr), "{text}");
    }
}

#[test]
fn editor_line_number_stays_in_the_gutter_of_an_arabic_line() {
    assert_eq!(visual("\x1b[90m  2 \x1b[0mنص عربي هنا", BidiMode::Auto), "  2 انه يبرع صن");
    // The editor window sits beside a file tree.
    assert_eq!(visual("src │\x1b[90m  11 \x1b[0m11,بدر البدور,كامل كيلاني,1,2012", BidiMode::Auto),
        "src │  11 11,رودبلا ردب,يناليك لماك,1,2012");
    // Same colour as the text: a sentence that opens with a number.
    assert_eq!(visual("3 كتب جديدة", BidiMode::Auto), "ةديدج بتك 3");
    assert_eq!(visual("1. أولا", BidiMode::Auto), "الوأ .1");
}

#[test]
fn delimited_record_keeps_its_columns_in_order() {
    assert_eq!(visual("903,الحلل السندسية (الجزء الثالث),شكيب أرسلان,1,2014,46", BidiMode::Auto),
        "903,)ثلاثلا ءزجلا( ةيسدنسلا للحلا,نالسرأ بيكش,1,2014,46");
    assert_eq!(visual("\x1b[90m 19 \x1b[0m902,ملقى السبيل,إسماعيل مظهر,2.5", BidiMode::Auto),
        " 19 902,ليبسلا ىقلم,رهظم ليعامسإ,2.5");
    assert_eq!(visual("12:نص عربي", BidiMode::Auto), "12:يبرع صن");
    // A comma followed by a blank is punctuation inside a sentence.
    assert_eq!(visual("3,أولا, ثم ثانيا", BidiMode::Auto), "3,ايناث مث ,الوأ");
}

#[test]
fn rtl_punctuation_glyphs_stay_centered_on_their_own_cells() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(1, 40, 0);
    Vt::new().feed(&mut term, "مرحبا...بالعالم".as_bytes());
    let row = &term.grid.screen.rows[0];
    let layout = Layouter::new().layout_row(row, 40, &mut fonts, BidiMode::ForceLtr, true);
    let offsets: Vec<f32> = layout.glyphs.iter().filter(|g| row.cells[g.cell].ch == '.')
        .map(|g| g.x - layout.column_of(g.cell) as f32 * fonts.cell_w).collect();
    assert_eq!(offsets.len(), 3);
    for offset in &offsets {
        assert!((offset - offsets[0]).abs() < 0.01, "punctuation drifted: {offsets:?}");
    }
}

#[test]
fn closing_punctuation_sits_against_the_arabic_word_it_follows() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(1, 40, 0);
    Vt::new().feed(&mut term, "(الجزء الثالث),التالي".as_bytes());
    let row = &term.grid.screen.rows[0];
    let layout = Layouter::new().layout_row(row, 40, &mut fonts, BidiMode::Auto, true);
    let x_of = |ch: char| layout.glyphs.iter().find(|g| row.cells[g.cell].ch == ch).unwrap().x;
    let cell_x = |ch: char| {
        let cell = row.cells.iter().position(|c| c.ch == ch).unwrap();
        layout.column_of(cell) as f32 * fonts.cell_w
    };
    // The word's leftmost ink, and the bracket that closes it one cell left.
    let word_left = layout.glyphs.iter().filter(|g| (7..=12).contains(&g.cell))
        .map(|g| g.x).fold(f32::MAX, f32::min);
    let pulled = x_of(')') - cell_x(')');
    assert!(pulled > 1.0, "closing bracket was left in the middle of its cell");
    assert!(x_of(')') < word_left, "closing bracket overlaps the word");
    assert!((x_of(',') - cell_x(',') - pulled).abs() < 1.0, "the comma must follow the bracket");
    // The opening bracket already touches the word's leading edge.
    assert!(x_of('(') - cell_x('(') < fonts.cell_w);
}

#[test]
fn cursor_direction_is_local_to_the_character() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(1, 40, 0);
    let text = "مرحبا README عالم";
    Vt::new().feed(&mut term, text.as_bytes());
    let layout = Layouter::new().layout_row(&term.grid.screen.rows[0], 40,
        &mut fonts, BidiMode::Auto, true);
    assert!(layout.is_rtl(0));
    for cell in 6..12 {
        assert!(!layout.is_rtl(cell), "English cell {cell} must have an LTR caret");
    }
    assert!(layout.is_rtl(13));
    assert!(!layout.is_rtl(39), "empty cells keep the terminal's logical cursor");
}

#[test]
fn wide_characters_round_trip_in_reordered_fields() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(1, 40, 0);
    Vt::new().feed(&mut term, "مرحبا 😀 README عالم".as_bytes());
    let layout = Layouter::new().layout_row(&term.grid.screen.rows[0], 40,
        &mut fonts, BidiMode::Auto, true);
    for cell in 0..40 {
        assert_eq!(layout.cell_at(layout.column_of(cell)), cell, "cell {cell}");
    }
}

#[test]
fn file_extensions_and_paths_keep_their_terminal_order() {
    for text in ["تقرير.pdf", "مجلد/README.md", "~/مشاريع", "./برنامج"] {
        assert_eq!(visual(text, BidiMode::Auto), visual(text, BidiMode::ForceLtr), "{text}");
    }
}

#[test]
fn changing_direction_preserves_logical_copy_order() {
    use alef_term::selection::{selected_text, Selection};
    let mut term = Terminal::new(1, 80, 0);
    let text = "افتح الملف README ثم احفظ التغييرات";
    Vt::new().feed(&mut term, text.as_bytes());
    term.bidi_mode = BidiMode::Auto;
    assert_eq!(selected_text(&term, Selection {
        start: (0, 0), end: (0, text.chars().count() - 1), block: false,
    }), text);
}

#[test]
fn terminal_reset_keeps_the_users_direction_preference() {
    let mut term = Terminal::new(1, 20, 0);
    term.bidi_mode = BidiMode::ForceLtr;
    Vt::new().feed(&mut term, b"\x1bc");
    assert_eq!(term.bidi_mode, BidiMode::ForceLtr);
}

#[test]
fn osc_133_prompt_isolates_arabic_input_in_auto_and_force_rtl() {
    let text = "\x1b]133;A\x07(base) user@host ~ % \x1b]133;B\x07بسم الله الرحمن الرحيم my name is Abdulrahman";
    for mode in [BidiMode::Auto, BidiMode::ForceRtl] {
        let out = visual(text, mode);
        assert!(
            out.starts_with("(base) user@host ~ % "),
            "{mode:?}: prompt reversed or moved: {out:?}"
        );
        let rest = &out["(base) user@host ~ % ".len()..];
        assert!(
            rest.starts_with("my name is Abdulrahman "),
            "{mode:?}: English should sit left of Arabic inside RTL input: {rest:?}"
        );
        assert!(rest.contains("ميحرلا نمحرلا هللا مسب"), "{mode:?}: Arabic words missing/reordered: {rest:?}");
    }
}

#[test]
fn osc_133_prompt_with_arabic_directory_keeps_chrome_ltr() {
    let text = "\x1b]133;A\x07~/مشاريع % \x1b]133;B\x07افتح الملف README ثم احفظ";
    let out = visual(text, BidiMode::Auto);
    assert!(out.starts_with("~/عيراشم % "), "prompt chrome broken: {out:?}");
    let rest = &out["~/عيراشم % ".len()..];
    assert_eq!(rest, "ظفحا مث README فلملا حتفا");
    let rtl_out = visual(text, BidiMode::ForceRtl);
    assert_eq!(rtl_out, out);
}

#[test]
fn osc_133_prompt_with_english_command_keeps_command_left() {
    let text = "\x1b]133;A\x07(base) user@host ~ % \x1b]133;B\x07echo مرحبا بالعالم";
    let out = visual(text, BidiMode::Auto);
    assert_eq!(out, "(base) user@host ~ % echo ملاعلاب ابحرم");
}

fn visual_w(text: &str, mode: BidiMode, cols: usize) -> String {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(1, cols, 0);
    Vt::new().feed(&mut term, text.as_bytes());
    let row = &term.grid.screen.rows[0];
    let layout = Layouter::new().layout_row(row, cols, &mut fonts, mode, true);
    for cell in 0..cols {
        assert_eq!(layout.cell_at(layout.column_of(cell)), cell, "bijection failed for {text:?} at cell {cell}");
    }
    (0..cols).map(|col| row.cells[layout.cell_at(col)].ch).collect::<String>().trim_end().to_string()
}

#[test]
fn leading_commit_tags_and_full_hex_digests_isolate_at_rtl_start() {
    use alef_term::selection::{selected_text, Selection};
    let sha40 = "a1b2c3d4e5f6789012345678901234567890abcd ";
    let sha64 = "a1b2c3d4e5f6789012345678901234567890abcd1234567890abcdef12345678 ";
    let cases = [
        (sha40, "إصلاح مشكلة في الترميز"),
        (sha64, "إصلاح مشكلة في الترميز"),
        ("[main a3f9c21] ", "إصلاح خطأ في الترميز"),
        ("[main a3f9c21] ", "إصلاح مشكلة API في لوحة التحكم"),
        ("[feature/rtl-fix 9f8e7d6] ", "تحديث توثيق الواجهة"),
    ];
    for (prefix, msg) in cases {
        let line = format!("{prefix}{msg}");
        let p_trim = prefix.trim_end();
        assert_eq!(
            visual_w(&line, BidiMode::Auto, 140),
            format!("{prefix}{}", visual_w(msg, BidiMode::ForceRtl, 140)),
            "{line}"
        );
        // Verify prefix cells stay LTR (brackets unmirrored) and clipboard has zero LRI/PDI.
        let mut fonts = Fonts::new(16.0, None).unwrap();
        let mut term = Terminal::new(1, 140, 0);
        Vt::new().feed(&mut term, line.as_bytes());
        let layout = Layouter::new().layout_row(&term.grid.screen.rows[0], 140, &mut fonts, BidiMode::Auto, true);
        for c in 0..p_trim.chars().count() {
            assert!(!layout.is_rtl(c), "prefix cell {c} must be LTR in {line:?}");
        }
        assert_eq!(
            {
                let line_len = line.chars().count();
                let mut tight = Terminal::new(1, line_len, 0);
                Vt::new().feed(&mut tight, line.as_bytes());
                Layouter::new().layout_row(&tight.grid.screen.rows[0], line_len, &mut fonts, BidiMode::Auto, true).continues
            },
            Some(true),
            "continuation must be RTL for {line:?}"
        );
        let copied = selected_text(&term, Selection {
            start: (0, 0), end: (0, line.chars().count() - 1), block: false,
        });
        assert_eq!(copied, line, "clipboard leaked isolate chars");
        assert!(!copied.contains('\u{2066}') && !copied.contains('\u{2069}'));
    }
    // Colored commit tag preserves prefix pinning and logical text.
    assert_eq!(
        visual_w("\x1b[32m[main a3f9c21]\x1b[0m إصلاح خطأ في الترميز", BidiMode::Auto, 140),
        format!("[main a3f9c21] {}", visual_w("إصلاح خطأ في الترميز", BidiMode::ForceRtl, 140))
    );
    // Leading inside a pane after a box-drawing barrier, and after an editor line number.
    assert_eq!(
        visual_w("src │[main a3f9c21] إصلاح خطأ", BidiMode::Auto, 140),
        format!("src │[main a3f9c21] {}", visual_w("إصلاح خطأ", BidiMode::ForceRtl, 140))
    );
    assert_eq!(
        visual_w("\x1b[90m  2 \x1b[0m[main a3f9c21] إصلاح خطأ", BidiMode::Auto, 140),
        format!("  2 [main a3f9c21] {}", visual_w("إصلاح خطأ", BidiMode::ForceRtl, 140))
    );
}

#[test]
fn leading_iso_timestamps_and_log_tags_isolate_at_rtl_start() {
    let cases = [
        ("2026-12-28 20:52:05 [WARN] ", "فرق في رصيد الصفحة #141 بمقدار 0.05 SAR"),
        ("2026-12-28 20:52:05 [INFO] ", "تم التحقق من الكشف بنجاح (629 صفحة)"),
        ("2026-12-28 20:52:05,123 [INFO] ", "تم تشغيل الخدمة بنجاح"),
        ("2026-12-28 20:52:05 [my-svc] ", "اكتمل تحميل الملفات"),
        ("2026-12-28 20:52:05 [worker-2] [WARN] ", "فرق في الرصيد"),
        ("2026-12-28T20:52:05Z [INFO] ", "تم تشغيل الخدمة بنجاح"),
        ("2026-12-28T20:52:05.123Z [INFO] ", "اكتمل الفهرس"),
        ("2026-12-28T20:52:05.123456789+03:00 [DEBUG] ", "فحص الاستعلام"),
        ("2026-12-28 20:52:05.5-0500 [ERROR] ", "فشل الاتصال بقاعدة البيانات PostgreSQL"),
        ("2026-12-28T20:52:05+00:00 ", "تم حفظ الملف"),
        ("2026-12-28 20:52:05 ", "تم حفظ الملف"),
        ("20:52:05 [ERROR] ", "فشل قراءة الملف"),
        ("20:52:05.042 [INFO] ", "تم بدء المعالجة في الخادم"),
        ("20:52:05 ", "تم تحديث الفهرس"),
        ("[WARN]: ", "تم تجاوز المهلة المحددة"),
        ("[ERROR] ", "فشل قراءة الملف"),
        ("[DEBUG] ", "فحص الاستعلام"),
        ("[INFO] ", "تم تحميل 120 وثيقة من doc-index الصفحة #42"),
        ("[CRITICAL] ", "توقف الخادم"),
        ("[warn] ", "تنبيه خفيف"),
    ];
    for (prefix, msg) in cases {
        let line = format!("{prefix}{msg}");
        assert_eq!(
            visual_w(&line, BidiMode::Auto, 140),
            format!("{prefix}{}", visual_w(msg, BidiMode::ForceRtl, 140)),
            "{line}"
        );
    }
    // By default (rtl_align = false), the timestamp + [WARN] column stays pinned
    // left so it lines up straight with surrounding English log lines while the
    // Arabic message reorders cleanly beside it with 0.05 SAR intact.
    let warn_line = "2026-12-28 20:52:05 [WARN] فرق في رصيد الصفحة #141 بمقدار 0.05 SAR";
    let warn_vis = visual_w(warn_line, BidiMode::Auto, 140);
    assert!(warn_vis.starts_with("2026-12-28 20:52:05 [WARN] "), "expected prefix pinned left, got: {warn_vis:?}");
    let warn_msg = &warn_vis["2026-12-28 20:52:05 [WARN] ".len()..];
    assert!(warn_msg.starts_with("SAR 0.05 "), "expected SAR 0.05 at left of RTL message, got: {warn_msg:?}");

    // Verify prefix cells (including `[` and `]`) are LTR (not mirrored) and Arabic cells are RTL.
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let mut term = Terminal::new(1, 140, 0);
    Vt::new().feed(&mut term, warn_line.as_bytes());
    let layout = Layouter::new().layout_row(&term.grid.screen.rows[0], 140, &mut fonts, BidiMode::Auto, true);
    for c in 0..26 {
        assert!(!layout.is_rtl(c), "prefix cell {c} must be LTR");
    }
    assert!(layout.is_rtl(27), "first Arabic letter must be RTL");

    // Chained with editor line number, pane barrier, and colon-delimited text.
    assert_eq!(
        visual_w("\x1b[90m 12 \x1b[0m2026-12-28 20:52:05 [WARN] فرق في الرصيد", BidiMode::Auto, 140),
        format!(" 12 2026-12-28 20:52:05 [WARN] {}", visual_w("فرق في الرصيد", BidiMode::ForceRtl, 140))
    );
    assert_eq!(
        visual_w("log │20:52:05 [ERROR] خطأ في الخادم", BidiMode::Auto, 140),
        format!("log │20:52:05 [ERROR] {}", visual_w("خطأ في الخادم", BidiMode::ForceRtl, 140))
    );
    assert_eq!(
        visual_w("2026-12-28 20:52:05 [WARN] 12:نص عربي", BidiMode::Auto, 140),
        "2026-12-28 20:52:05 [WARN] 12:يبرع صن"
    );
    // Log where message itself starts with a Latin identifier stays LTR after tag.
    assert_eq!(
        visual_w("2026-12-28 20:52:05 [INFO] doc-index تم تحميل الصفحة #42", BidiMode::Auto, 140),
        visual_w("2026-12-28 20:52:05 [INFO] doc-index تم تحميل الصفحة #42", BidiMode::ForceLtr, 140)
    );
}

#[test]
fn wrapped_prefixed_lines_keep_rtl_direction_after_scroll() {
    use alef_term::layout::direction_at_end;
    for row1 in [
        "2026-12-28 20:52:05 [WARN] فرق في رصيد الصفحة #141 بمقدار",
        "2026-12-28T20:52:05Z [INFO] تم تشغيل الخدمة بنجاح في",
        "2026-12-28 20:52:05,123 [my-svc] تم تحميل البيانات من",
        "[main a3f9c21] إصلاح مشكلة API في لوحة التحكم",
        "a1b2c3d4e5f6789012345678901234567890abcd إصلاح مشكلة في",
    ] {
        assert_eq!(direction_at_end(row1, None), Some(true), "expected RTL continuation for: {row1}");
    }
    // Non-matching lines must still return LTR.
    for row1 in [
        "cafe2026 مطعم جديد في المدينة",
        "[Hello world!] مرحبا بكم",
        "2026-12-28 20:52:05 [INFO] doc-index تم تحميل",
    ] {
        assert_eq!(direction_at_end(row1, None), Some(false), "expected LTR continuation for: {row1}");
    }
    // Already-inherited LTR continuation wins when start == 0.
    assert_eq!(direction_at_end("2026-12-28 20:52:05 [WARN] نص", Some(false)), Some(false));
    // Barrier before a prefixed log line resets continuation and peels the prefix.
    assert_eq!(direction_at_end("log │2026-12-28 20:52:05 [WARN] نص عربي", Some(false)), Some(true));
}

#[test]
fn arabic_technical_prose_with_syntax_tokens_stays_rtl() {
    for text in [
        "3. لوحة الأوامر: افتح Cmd+Shift+P أو Cmd+Shift+T (سمة) أو Cmd+Shift+F (خط عربي).",
        "3. لوحة الأوامر: افتح Cmd+Shift+P أو Cmd+Shift+T أو Cmd+Shift+F.",
        "اضغط Ctrl+Alt+Delete",
        "اضغط Ctrl+C لإيقاف الخادم",
        "عدّل src/renderer/metal.rs",
        "شغّل cargo test --locked --release ثم افتح النتيجة",
        "تصفح https://example.com/docs/getting-started/install",
        "عيّن MY_LONG_CONFIG_ENV_VAR=production",
        "تحديث إعدادات TypeScript وESLint في المشروع",
        "فحص API عبر curl وjq قبل النشر",
        "بسم الله الرحمن الرحيم",
    ] {
        assert_eq!(
            visual_w(text, BidiMode::Auto, 140),
            visual_w(text, BidiMode::ForceRtl, 140),
            "{text}"
        );
    }
}

#[test]
fn short_english_glossaries_stay_left_to_right() {
    for text in [
        "- حفيف (Hafeef): the rustle of leaves and turning pages.",
        "- طرس (Tirs): a written page or parchment, plural طروس.",
        "حفيف means rustle",
        "سلام (Salam): peace",
        "مرحبا: Hello world",
        "العربية (Arabic): RTL script",
        "حفيف (Hafeef) وطرس (Tirs) وكتاب (Kitab): three classic Arabic nouns used in manuscripts.",
        "مرحبا means hello in Arabic",
    ] {
        assert_eq!(
            visual_w(text, BidiMode::Auto, 140),
            visual_w(text, BidiMode::ForceLtr, 140),
            "glossary should stay LTR: {text}"
        );
    }
}

#[test]
fn structured_prefix_hostile_negatives_stay_unsplit() {
    // Non-matching leading tokens whose first strong char is Arabic remain one RTL paragraph.
    for text in [
        "1234567 كتاب جديد",
        "12345678 رقم طويل",
        "[ ] مهمة أولى",
        "[1] العنصر الأول",
        "[42]: البند الثاني",
        "[ب] الخيار",
        "[لا] ليس كذلك",
        "[معلومة] نص عربي",
        "[] قوسان فارغان",
        "10:30 صباحا",
        "2026 هو عام النجاح",
        "3.5 مليون مستخدم",
        "99:99:99 وقت غير صالح",
        "2026-13-45 20:52:05 تاريخ غير صالح",
        "قال (نعم) ثم [لا]",
        "نص [WARN] داخل الجملة",
        "نص [main a3f9c21] داخل الجملة",
        "نص 20:52:05 داخل الجملة",
    ] {
        assert_eq!(
            visual_w(text, BidiMode::Auto, 140),
            visual_w(text, BidiMode::ForceRtl, 140),
            "should stay RTL unsplit: {text}"
        );
    }

    // Non-matching leading Latin/invalid tokens must NOT be peeled (they stay LTR as whole line).
    for text in [
        // Short hex-like words & years must NEVER be treated as SHAs.
        "cafe2026 مطعم جديد",
        "beef2026 قائمة الأسعار",
        "facade1 نص عربي",
        "decade1 نص عربي",
        "feed123 نص عربي",
        "defaced النص العربي",
        "effaced نص عربي",
        "deadbeef نص عربي",
        "acceded نص عربي",
        "coffee1 نص عربي",
        "a1b2c3d إصلاح مشكلة API في لوحة التحكم",
        "0123456789abcdef0123456789abcdef012345678 نص",
        // Non-log standalone brackets, checklists, and prose brackets must NEVER be peeled.
        "[x] مهمة ثانية",
        "[a] الخيار",
        "[Hello world!] مرحبا",
        "[Ref A] التقرير",
        "[sic] النص",
        "[API] النص",
        "[PDF] التقرير",
        "[aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa] نص عربي",
        "[WARN]بدون مسافة",
        "[INFO][API] نص عربي",
        "[link](https://example.com) نص",
        // Malformed timestamps.
        "2026-12-28T20:52:05. نص عربي",
        "2026-12-28T20:52:05, نص عربي",
        "2026-12-28T20:52:05.1234567890Z نص عربي",
        "20:52:05Z نص عربي",
        "2026-12-28T20:52:05+25:00 نص عربي",
        // Shell commands, URLs, pure English, neutral.
        "echo مرحبا بالعالم يا صديقي",
        "rg مرحبا src/",
        "echo مرحبا | grep مرحبا",
        "https://example.com/2026-12-28T20:52:05Z/a1b2c3d نص",
        "https://example.com/#a1b2c3d شرح الرابط",
        "Pure English line with [WARN] and 2026-12-28 20:52:05",
        "--- ... 123 ---",
    ] {
        assert_eq!(
            visual_w(text, BidiMode::Auto, 140),
            visual_w(text, BidiMode::ForceLtr, 140),
            "should stay LTR unsplit: {text}"
        );
    }

    // Delimited CSV records and editor line numbers keep existing behavior.
    assert_eq!(visual_w("903,عنوان,مؤلف,2014", BidiMode::Auto, 140), "903,ناونع,فلؤم,2014");
    assert_eq!(visual_w("\x1b[90m  7 \x1b[0mنص عربي", BidiMode::Auto, 140), "  7 يبرع صن");
}

#[test]
fn inline_quoted_box_drawing_stays_unbroken_rtl_without_breaking_tables() {
    use alef_term::layout::direction_at_end;
    let mut fonts = Fonts::new(16.0, None).unwrap();

    // Parenthesized and backtick-quoted box-drawing mentions stay one unbroken RTL run.
    let paren_line = "* راجع استقامة الخطوط العمودية (│) والأرقام على اليمين واليسار.";
    let backtick_line = "رمز `│` في النص";
    for line in [paren_line, backtick_line] {
        let len = line.chars().count();
        let mut term = Terminal::new(1, 140, 0);
        Vt::new().feed(&mut term, line.as_bytes());
        let row = &term.grid.screen.rows[0];
        let layout = Layouter::new().layout_row(row, 140, &mut fonts, BidiMode::Auto, true);
        let box_cell = (0..len).find(|&c| row.cells[c].ch == '│').unwrap();
        assert!(
            layout.is_rtl(box_cell),
            "inline quoted │ must stay inside the RTL run: {line:?}"
        );
        // Verify full bijection and unbroken RTL ordering around (│).
        for cell in 0..140 {
            assert_eq!(layout.cell_at(layout.column_of(cell)), cell);
        }
        assert_eq!(
            visual_w(line, BidiMode::Auto, 140),
            visual_w(line, BidiMode::ForceRtl, 140),
            "Auto and ForceRtl must match for {line:?}"
        );
        assert_eq!(
            direction_at_end(line, None),
            Some(true),
            "wrapped continuation must stay RTL for {line:?}"
        );
    }
    // Check parens flank `│` properly in visual order.
    let vis_paren = visual_w(paren_line, BidiMode::Auto, 140);
    assert!(
        vis_paren.contains("(│)") || vis_paren.contains(")│("),
        "parens must flank │ in visual order: {vis_paren:?}"
    );
    assert!(vis_paren.ends_with("عجار *"), "opening '* راجع' must sit on the right: {vis_paren:?}");
    assert!(vis_paren.starts_with(".راسيللاو") || vis_paren.starts_with(".راسيلاو"), "closing word must sit on the left: {vis_paren:?}");

    let vis_bt = visual_w(backtick_line, BidiMode::Auto, 140);
    assert!(vis_bt.contains("`│`"), "backticks must flank │: {vis_bt:?}");
    assert!(vis_bt.ends_with("زمر"), "opening word must sit on the right: {vis_bt:?}");

    // Real table rows must still split on `│` as hard barriers.
    assert_eq!(visual_w("│افتح README الآن│", BidiMode::Auto, 140), "│نآلا README حتفا│");
    assert_eq!(visual_w("│ نص │", BidiMode::Auto, 140), "│ صن │");
}
