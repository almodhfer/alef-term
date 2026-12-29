//! Optional right-alignment (`rtl_align`) for standalone RTL paragraphs,
//! implemented strictly as a bijective column permutation.
use alef_term::app::Config;
use alef_term::color::Palette;
use alef_term::config;
use alef_term::font::Fonts;
use alef_term::gpu::Gpu;
use alef_term::grid::{Cell, Row};
use alef_term::layout::{caret_at, Layouter, RowContext, RowLayout};
use alef_term::render::{Canvas, DrawOpts, Renderer};
use alef_term::selection::{selected_text, Selection};
use alef_term::term::{BidiMode, Terminal, Vt};

fn make_term(rows: usize, cols: usize, input: &str) -> Terminal {
    let mut t = Terminal::new(rows, cols, 200);
    t.set_palette(Palette::dark());
    Vt::new().feed(&mut t, input.as_bytes());
    t
}

fn draw_frame(term: &Terminal, fonts: &mut Fonts, renderer: &mut Renderer) -> (Vec<u32>, usize, usize) {
    let cols = term.grid.cols;
    let rows = term.grid.rows;
    let w = (cols as f32 * fonts.cell_w).ceil() as usize + 2 * renderer.pad_x as usize;
    let h = (rows as f32 * fonts.cell_h).ceil() as usize + 2 * renderer.pad_y as usize;
    let mut buf = vec![0u32; w * h];
    let mut canvas = Canvas { buf: &mut buf, width: w, height: h };
    renderer.draw(&mut canvas, term, fonts, &DrawOpts::default());
    (buf, w, h)
}

fn assert_bijection(layout: &RowLayout, cols: usize) {
    assert_eq!(layout.visual_cells.len(), cols);
    let mut seen = vec![false; cols];
    for c in 0..cols {
        let cell = layout.cell_at(c);
        assert!(cell < cols, "visual col {c} mapped to out-of-range cell {cell}");
        assert!(!seen[cell], "cell {cell} appears more than once in visual_cells");
        seen[cell] = true;
        assert_eq!(layout.cell_at(layout.column_of(cell)), cell, "roundtrip failed for cell {cell}");
    }
}

fn assert_continuous_spans(layout: &RowLayout, cols: usize, cell_w: f32) {
    let mut expected_x = 0.0f32;
    for col in 0..cols {
        let (x, w) = layout.span(col, cell_w);
        assert!(
            (x - expected_x).abs() < 0.01,
            "hole/overlap before col {col}: expected x={expected_x}, got x={x}"
        );
        assert!(w >= 0.0, "negative width at col {col}: {w}");
        expected_x = x + w;
    }
    let total = cols as f32 * cell_w;
    assert!(
        (expected_x - total).abs() < 0.05,
        "spans end at {expected_x}, expected {total}"
    );
}

#[test]
fn rtl_align_defaults_to_false() {
    assert!(!Config::default().rtl_align);
    assert!(!RowContext::default().rtl_align);
    assert!(!Renderer::new().rtl_align);
}

#[test]
fn bijection_and_right_alignment_for_pure_mixed_and_wide_rtl() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 30;
    let cases = [
        ("مرحبا بالعالم", 13usize),
        ("مرحبا world", 11usize),
        ("مرحبا 🎉", 8usize),
        ("مرحبا.", 6usize),
    ];

    for (text, used_cols) in cases {
        let t = make_term(2, cols, &format!("{text}\x1b[?25l"));
        let row = t.grid.viewport_row(0);
        let pad = cols - used_cols;
        let layout = Layouter::new().layout_row_ctx(
            row,
            cols,
            &mut fonts,
            BidiMode::Auto,
            true,
            RowContext { rtl_align: true, ..Default::default() },
        );

        assert_bijection(&layout, cols);
        assert_continuous_spans(&layout, cols, fonts.cell_w);

        // Trailing blank logical cells occupy visual columns 0..pad in RTL order
        // (cols - 1 at visual col 0, used_cols immediately left of text at pad - 1).
        for k in 0..pad {
            assert_eq!(layout.cell_at(k), cols - 1 - k, "{text}: left pad col {k}");
        }
        // All non-blank logical cells occupy visual columns pad..cols.
        for logical in 0..used_cols {
            let vcol = layout.column_of(logical);
            assert!(
                vcol >= pad && vcol < cols,
                "{text}: logical cell {logical} landed at {vcol}, expected {pad}..{cols}"
            );
        }
        // Glyphs are anchored on the right half of the row (past left padding).
        assert!(!layout.glyphs.is_empty(), "{text}: expected glyphs");
        let min_x = layout.glyphs.iter().map(|g| g.x).fold(f32::INFINITY, f32::min);
        assert!(
            min_x >= pad as f32 * fonts.cell_w - fonts.cell_w * 0.5,
            "{text}: min_x={min_x} left of pad={}",
            pad as f32 * fonts.cell_w
        );
    }
}

#[test]
fn hit_testing_and_selected_text_preserve_logical_order() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 24;
    let text = "مرحبا بالعالم";
    let used = text.chars().count();
    let pad = cols - used;
    let t = make_term(2, cols, &format!("{text}\x1b[?25l"));
    let mut renderer = Renderer::new();
    renderer.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut renderer);
    let layout = renderer.row_layout(0).unwrap();

    // Clicking inside left padding maps to trailing blank logical cells.
    let cw = fonts.cell_w;
    for col in 0..pad {
        let x = (col as f32 + 0.5) * cw;
        let hit_col = layout.column_at(x, cw);
        assert_eq!(hit_col, col, "left padding x={x} mapped to col {hit_col}");
        assert!(layout.cell_at(hit_col) >= used);
    }

    // Clicking over glyphs hits the exact logical cells drawn at each span.
    for col in pad..cols {
        let (sx, sw) = layout.span(col, cw);
        if sw > 0.5 {
            let hit_col = layout.column_at(sx + sw * 0.5, cw);
            assert_eq!(hit_col, col, "glyph span col {col} hit-tested to {hit_col}");
            assert!(layout.cell_at(hit_col) < used);
        }
    }

    // Selecting the visible span from the leftmost glyph to the rightmost glyph
    // copies logical order.
    let left_cell = layout.cell_at(pad);
    let right_cell = layout.cell_at(cols - 1);
    assert_eq!(
        selected_text(&t, Selection { start: (0, left_cell), end: (0, right_cell), block: false }),
        text
    );
}

#[test]
fn wrapped_rtl_paragraph_right_aligns_short_continuation() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 14;
    let t = make_term(3, cols, "افتح الملف ثم README\x1b[?25l");
    let mut renderer = Renderer::new();
    renderer.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut renderer);

    let l0 = renderer.row_layout(0).unwrap();
    let l1 = renderer.row_layout(1).unwrap();
    assert_bijection(l0, cols);
    assert_bijection(l1, cols);
    assert_eq!(l0.continues, Some(true));

    // Row 0 is "افتح الملف ثم " (14 chars, full row, pad == 0).
    // Row 1 is the short continuation "README" (6 chars) -> pad = 8.
    let row1_text: String = (0..cols)
        .map(|c| t.grid.viewport_row(1).cells[l1.cell_at(c)].ch)
        .collect();
    assert!(
        row1_text.starts_with("        "),
        "expected 8 leading pad blanks on wrapped continuation, got {row1_text:?}"
    );
    assert_eq!(row1_text.trim_start(), "README");

    // Also verify mixed continuation with Arabic after README at cols = 11 (pad = 2).
    let cols = 11;
    let t = make_term(3, cols, "افتح الملف README ثم\x1b[?25l");
    let mut renderer = Renderer::new();
    renderer.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut renderer);
    let l0 = renderer.row_layout(0).unwrap();
    let l1 = renderer.row_layout(1).unwrap();
    assert_bijection(l0, cols);
    assert_bijection(l1, cols);
    assert_eq!(l0.continues, Some(true));
    let row1_text: String = (0..cols)
        .map(|c| t.grid.viewport_row(1).cells[l1.cell_at(c)].ch)
        .collect();
    assert!(
        row1_text.starts_with("  "),
        "expected 2 leading pad blanks on wrapped continuation, got {row1_text:?}"
    );
    assert_eq!(row1_text.trim_start(), "مث README");
}

#[test]
fn eligibility_gates_keep_non_eligible_rows_left_aligned() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 30;

    // 1. rtl_align = false leaves pure RTL left-aligned.
    let t = make_term(2, cols, "مرحبا\x1b[?25l");
    let mut r_off = Renderer::new();
    let _ = draw_frame(&t, &mut fonts, &mut r_off);
    assert_eq!(r_off.row_layout(0).unwrap().cell_at(cols - 1), cols - 1);
    assert_eq!(r_off.row_layout(0).unwrap().cell_at(0), 4);

    // Toggling rtl_align invalidates layout cache automatically.
    r_off.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut r_off);
    assert_eq!(r_off.row_layout(0).unwrap().cell_at(0), cols - 1);
    assert_eq!(r_off.row_layout(0).unwrap().cell_at(cols - 1), 0);

    // 2. LTR paragraph with an Arabic word stays left-aligned even though out.rtl is true.
    for line in ["Read مرحبا in README", "hello مرحبا"] {
        let t = make_term(2, cols, &format!("{line}\x1b[?25l"));
        let mut r = Renderer::new();
        r.rtl_align = true;
        let _ = draw_frame(&t, &mut fonts, &mut r);
        let l = r.row_layout(0).unwrap();
        assert!(l.rtl, "{line}: expected RTL run present");
        assert_eq!(l.cell_at(cols - 1), cols - 1, "{line}: must stay left-aligned");
        assert_ne!(l.cell_at(0), line.chars().count(), "{line}: must not shift left padding");
    }

    // 3. bidi disabled (?8888l) stays left-aligned.
    let t = make_term(2, cols, "\x1b[?8888lمرحبا\x1b[?25l");
    let mut r = Renderer::new();
    r.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut r);
    assert_eq!(r.row_layout(0).unwrap().cell_at(0), 0);

    // 4. Tables, box-drawing barriers, tabs, >=2 blanks, delimited records stay left-aligned.
    for line in [
        "│ مرحبا │",
        "مرحبا  عالم",
        "مرحبا\tعالم",
        "903,عنوان,مؤلف",
    ] {
        let t = make_term(2, cols, &format!("{line}\x1b[?25l"));
        let mut r = Renderer::new();
        r.rtl_align = true;
        let _ = draw_frame(&t, &mut fonts, &mut r);
        let l = r.row_layout(0).unwrap();
        assert_eq!(l.cell_at(cols - 1), cols - 1, "{line:?}: must stay left-aligned");
    }

    // 5. Alternate screen stays left-aligned.
    let t = make_term(2, cols, "\x1b[?1049hمرحبا\x1b[?25l");
    assert!(t.grid.in_alt());
    let mut r = Renderer::new();
    r.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut r);
    assert_eq!(r.row_layout(0).unwrap().cell_at(0), 4);
    assert_eq!(r.row_layout(0).unwrap().cell_at(cols - 1), cols - 1);

    // 6. Image-overlapped row stays left-aligned, while a non-overlapping row still right-aligns.
    let mut t = Terminal::new(4, cols, 100);
    t.set_palette(Palette::dark());
    t.set_cell_px(fonts.cell_w, fonts.cell_h);
    Vt::new().feed(
        &mut t,
        b"\x1bPq#0;2;100;0;0#0~~~~~~\x1b\\\r\x1b[32m\xd9\x85\xd8\xb1\xd8\xad\xd8\xa8\xd8\xa7\x1b[0m\r\n\xd9\x85\xd8\xb1\xd8\xad\xd8\xa8\xd8\xa7\x1b[?25l",
    );
    assert!(!t.images.is_empty());
    let mut r = Renderer::new();
    r.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut r);
    assert_eq!(r.row_layout(0).unwrap().cell_at(cols - 1), cols - 1, "image row stays left-aligned");
    assert_eq!(r.row_layout(1).unwrap().cell_at(cols - 1), 0, "row below image right-aligns");
}

#[test]
fn short_retired_scrollback_row_never_panics() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 20;
    let text = "مرحبا";
    let cells: Vec<Cell> = text.chars().map(|ch| Cell { ch, ..Default::default() }).collect();
    let row = Row { cells, wrapped: false };
    assert_eq!(row.cells.len(), 5);

    let layout = Layouter::new().layout_row_ctx(
        &row,
        cols,
        &mut fonts,
        BidiMode::Auto,
        true,
        RowContext { rtl_align: true, ..Default::default() },
    );
    assert_eq!(layout.visual_cells.len(), cols);
    assert_eq!(layout.cell_to_column.len(), 5);
    for c in 0..5 {
        assert_eq!(layout.cell_at(layout.column_of(c)), c);
        assert!(layout.column_of(c) >= cols - 5);
    }
    for k in 0..(cols - 5) {
        assert_eq!(layout.cell_at(k), cols - 1 - k);
    }

    // Also render through Renderer with scrolled-back short row.
    let mut t = make_term(2, cols, "مرحبا\r\nسطر ثاني\r\nسطر ثالث\x1b[?25l");
    t.grid.view_offset = 1;
    let mut r = Renderer::new();
    r.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut r);
    let l = r.row_layout(0).unwrap();
    assert_eq!(l.cell_at(cols - 1), 0);
}

#[test]
fn caret_at_eol_on_promptless_right_aligned_line() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 24;
    let t = make_term(2, cols, "مرحبا ");
    let row = t.grid.viewport_row(0);
    let cur = t.grid.screen.cursor.col;
    assert_eq!(cur, 6);
    let caret = caret_at(row, cols, cur);
    assert_eq!(caret, Some(6));

    let layout = Layouter::new().layout_row_ctx(
        row,
        cols,
        &mut fonts,
        BidiMode::Auto,
        true,
        RowContext { caret, rtl_align: true, ..Default::default() },
    );
    assert_bijection(&layout, cols);
    assert_continuous_spans(&layout, cols, fonts.cell_w);

    // Caret occupies visual col cols - 7 (immediately left of the 6-cell "مرحبا ").
    let caret_col = layout.column_of(6);
    assert_eq!(caret_col, cols - 7);
    assert!(layout.is_rtl(6));
    assert_eq!(layout.column_of(0), cols - 1);
    let (cx, _) = layout.drawn(caret_col, fonts.cell_w);
    let (tx, _) = layout.drawn(layout.column_of(5), fonts.cell_w);
    assert!(cx < tx, "caret ({cx}) should sit immediately left of the space/text ({tx})");
}

#[test]
fn config_cli_and_reload_handle_rtl_align() {
    let mut cfg = Config::default();
    assert!(!cfg.rtl_align);
    config::parse("rtl_align = true").unwrap().apply(&mut cfg).unwrap();
    assert!(cfg.rtl_align);
    config::parse("rtl_align = false").unwrap().apply(&mut cfg).unwrap();
    assert!(!cfg.rtl_align);

    let (cli_cfg, _) = alef_term::cli::parse(["--rtl-align".to_string()]).unwrap();
    assert!(cli_cfg.rtl_align);

    let dir = std::env::temp_dir().join(format!("alef-rtl-align-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");

    // Reloading with rtl_align removed resets to false when no CLI override.
    std::fs::write(&cfg_path, "rtl_align = true\n").unwrap();
    let (mut cfg, _) = alef_term::cli::parse(["--config".into(), cfg_path.to_string_lossy().into()]).unwrap();
    assert!(cfg.rtl_align);
    std::fs::write(&cfg_path, "").unwrap();
    cfg = config::reload(&cfg).unwrap();
    assert!(!cfg.rtl_align);

    // CLI --rtl-align survives reload even when config.toml sets false.
    std::fs::write(&cfg_path, "rtl_align = false\n").unwrap();
    let (cli_cfg, _) = alef_term::cli::parse([
        "--config".into(),
        cfg_path.to_string_lossy().into(),
        "--rtl-align".into(),
    ]).unwrap();
    assert!(cli_cfg.rtl_align);
    assert!(config::reload(&cli_cfg).unwrap().rtl_align);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reversed_left_padding_keeps_cursor_selection_and_colored_blanks_contiguous() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 30;

    // 1. Cursor moves smoothly leftward one column at a time, including on the 2nd trailing space
    //    where caret_at returns None.
    let mut col_for = |input: &str| {
        let t = make_term(2, cols, input);
        let row = t.grid.viewport_row(0);
        let cur = t.grid.screen.cursor.col;
        let caret = caret_at(row, cols, cur);
        let layout = Layouter::new().layout_row_ctx(
            row,
            cols,
            &mut fonts,
            BidiMode::Auto,
            true,
            RowContext { caret, rtl_align: true, ..Default::default() },
        );
        assert_bijection(&layout, cols);
        layout.column_of(cur)
    };
    assert_eq!(col_for("مرحبا"), 24);
    assert_eq!(col_for("مرحبا "), 23);
    assert_eq!(col_for("مرحبا  "), 22);

    // 2. Dragging selection from left padding (col 10) into RTL text (col 20)
    //    highlights columns 10..=20 contiguously with no hole or detached left segment.
    let text = "مرحبا بالعالم";
    let t = make_term(2, cols, &format!("{text}\x1b[?25l"));
    let mut renderer = Renderer::new();
    renderer.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut renderer);
    let layout = renderer.row_layout(0).unwrap();
    assert_bijection(layout, cols);
    let sel = Selection { start: (0, layout.cell_at(10)), end: (0, layout.cell_at(20)), block: false };
    assert_eq!(layout.cell_at(10), 19);
    assert_eq!(layout.cell_at(20), 9);
    let highlighted: Vec<usize> = (0..cols).filter(|&vcol| sel.contains(0, layout.cell_at(vcol))).collect();
    assert_eq!(highlighted, (10..=20).collect::<Vec<_>>());

    // 3. Colored trailing spaces stay attached immediately left of the RTL text.
    let t = make_term(2, cols, "\x1b[44mمرحبا     \x1b[0m\x1b[?25l");
    let mut renderer = Renderer::new();
    renderer.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut renderer);
    let layout = renderer.row_layout(0).unwrap();
    assert_bijection(layout, cols);
    let blue_cols: Vec<usize> = (0..cols)
        .filter(|&vcol| t.grid.viewport_row(0).cells[layout.cell_at(vcol)].bg != alef_term::color::Color::Default)
        .collect();
    assert_eq!(blue_cols, (20..30).collect::<Vec<_>>());
    assert_eq!((5..10).map(|c| layout.column_of(c)).collect::<Vec<_>>(), vec![24, 23, 22, 21, 20]);
}

#[test]
fn indented_rtl_lists_right_align_with_indent_from_right_margin() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 52;
    let cases = [
        (" مرحبا", 1usize),
        ("  3. لوحة الأوامر: افتح Cmd+Shift+P أو غيره.", 2usize),
        ("    - عنصر قائمة", 4usize),
    ];

    for (line, indent) in cases {
        let used = line.chars().count();
        let pad = cols - used;
        let t = make_term(2, cols, &format!("{line}\x1b[?25l"));
        let mut r = Renderer::new();
        r.rtl_align = true;
        let _ = draw_frame(&t, &mut fonts, &mut r);
        let l = r.row_layout(0).unwrap();

        assert_bijection(l, cols);
        assert_continuous_spans(l, cols, fonts.cell_w);

        // Trailing blanks reversed at 0..pad.
        for k in 0..pad {
            assert_eq!(l.cell_at(k), cols - 1 - k, "{line:?}: left pad col {k}");
        }
        // Leading indent blanks reversed at cols - indent .. cols (right margin).
        for k in 0..indent {
            assert_eq!(l.column_of(k), cols - 1 - k, "{line:?}: indent cell {k}");
        }
        // Non-blank text occupies pad .. cols - indent.
        for logical in indent..used {
            let vcol = l.column_of(logical);
            assert!(
                vcol >= pad && vcol < cols - indent,
                "{line:?}: cell {logical} landed at {vcol}, expected {pad}..{}",
                cols - indent
            );
        }
        // Rightmost Arabic glyph sits flush against the right-side indent
        // (ends_field must not push slack onto the indent side).
        if line == " مرحبا" || line == "    - عنصر قائمة" {
            let max_glyph_col = l.glyphs.iter().map(|g| g.x).fold(f32::NEG_INFINITY, f32::max);
            let indent_left = (cols - indent) as f32 * fonts.cell_w;
            assert!(
                max_glyph_col > indent_left - 2.0 * fonts.cell_w,
                "{line:?}: max_glyph_x={max_glyph_col} drifted too far left of indent_left={indent_left}"
            );
        }
    }

    // Contiguous drag selection from left padding into right-margin indent.
    let cols = 30;
    let line = "  مرحبا بالعالم";
    let t = make_term(2, cols, &format!("{line}\x1b[?25l"));
    let mut r = Renderer::new();
    r.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut r);
    let l = r.row_layout(0).unwrap();
    let sel = Selection { start: (0, l.cell_at(5)), end: (0, l.cell_at(cols - 1)), block: false };
    let highlighted: Vec<usize> = (0..cols).filter(|&vcol| sel.contains(0, l.cell_at(vcol))).collect();
    assert_eq!(highlighted, (5..cols).collect::<Vec<_>>());

    // Monotonic cursor progression across EOL spaces on an indented RTL line.
    let mut col_for = |input: &str| {
        let t = make_term(2, cols, input);
        let row = t.grid.viewport_row(0);
        let cur = t.grid.screen.cursor.col;
        let caret = caret_at(row, cols, cur);
        let l = Layouter::new().layout_row_ctx(
            row,
            cols,
            &mut fonts,
            BidiMode::Auto,
            true,
            RowContext { caret, rtl_align: true, ..Default::default() },
        );
        assert_bijection(&l, cols);
        l.column_of(cur)
    };
    assert_eq!(col_for("  مرحبا"), cols - 8);
    assert_eq!(col_for("  مرحبا "), cols - 9);
    assert_eq!(col_for("  مرحبا  "), cols - 10);

    // Short retired scrollback row with leading indentation never panics.
    let text = "  مرحبا";
    let cells: Vec<Cell> = text.chars().map(|ch| Cell { ch, ..Default::default() }).collect();
    let row = Row { cells, wrapped: false };
    let l = Layouter::new().layout_row_ctx(
        &row,
        cols,
        &mut fonts,
        BidiMode::Auto,
        true,
        RowContext { rtl_align: true, ..Default::default() },
    );
    assert_eq!(l.visual_cells.len(), cols);
    assert_eq!(l.column_of(0), cols - 1);
    assert_eq!(l.column_of(1), cols - 2);
}

#[test]
fn horizontal_decorative_rtl_headers_right_align_bijectively() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 60;
    let headers = [
        "══ 1. الوصل و«لا» والتشكيل الكثيف ══",
        "── عنوان ──",
        "━━ عنوان رئيسي ━━",
        "  ══ عنوان ══",
    ];

    for line in headers {
        let used = line.chars().count();
        let pad = cols - used;
        let t = make_term(2, cols, &format!("{line}\x1b[?25l"));
        let mut r = Renderer::new();
        r.rtl_align = true;
        let _ = draw_frame(&t, &mut fonts, &mut r);
        let l = r.row_layout(0).unwrap();

        assert_bijection(l, cols);
        assert_continuous_spans(l, cols, fonts.cell_w);

        // Trailing blanks reversed at 0..pad.
        for k in 0..pad {
            assert_eq!(l.cell_at(k), cols - 1 - k, "{line:?}: left pad col {k}");
        }
        // Leading border characters (e.g. "══ " or "  ══ ") sit flush at the right margin.
        let lead_len = line
            .chars()
            .take_while(|&c| c == ' ' || matches!(c, '─' | '━' | '═'))
            .count();
        for k in 0..lead_len {
            assert_eq!(l.column_of(k), cols - 1 - k, "{line:?}: leading border cell {k}");
        }
        // Trailing border characters sit immediately right of the left padding.
        let trail_len = line
            .chars()
            .rev()
            .take_while(|&c| c == ' ' || matches!(c, '─' | '━' | '═'))
            .count();
        for k in 0..trail_len {
            let logical = used - 1 - k;
            assert_eq!(l.column_of(logical), pad + k, "{line:?}: trailing border cell {logical}");
        }

        // Contiguous drag selection from left padding into the right-margin border.
        let sel = Selection { start: (0, l.cell_at(4)), end: (0, l.cell_at(cols - 1)), block: false };
        let highlighted: Vec<usize> = (0..cols).filter(|&vcol| sel.contains(0, l.cell_at(vcol))).collect();
        assert_eq!(highlighted, (4..cols).collect::<Vec<_>>(), "{line:?}: drag selection");

        // Short retired scrollback row never panics.
        let cells: Vec<Cell> = line.chars().map(|ch| Cell { ch, ..Default::default() }).collect();
        let row = Row { cells, wrapped: false };
        let short_l = Layouter::new().layout_row_ctx(
            &row,
            cols,
            &mut fonts,
            BidiMode::Auto,
            true,
            RowContext { rtl_align: true, ..Default::default() },
        );
        assert_eq!(short_l.visual_cells.len(), cols);
        assert_eq!(short_l.column_of(0), cols - 1);
    }
}

#[test]
fn decorative_and_indented_safety_gates_reject_tables_columns_and_ltr() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 50;
    let rejected = [
        "  1. Cmd+R       : يبدّل اتجاه النص",
        "│ مرحبا │",
        "║ مرحبا ║",
        "┌── عنوان ──┐",
        "├── عنوان ──┤",
        "══ 1. English header ══",
        "  English indented line",
        "══ 1. مرحبا  عالم ══",
        "مرحبا   ──",
        "══   ══",
    ];

    for line in rejected {
        let t = make_term(2, cols, &format!("{line}\x1b[?25l"));
        let mut r = Renderer::new();
        r.rtl_align = true;
        let _ = draw_frame(&t, &mut fonts, &mut r);
        let l = r.row_layout(0).unwrap();
        assert_bijection(l, cols);
        assert_eq!(
            l.cell_at(cols - 1),
            cols - 1,
            "{line:?}: must remain left-aligned (trailing blank at col {cols} - 1)"
        );
    }

    // A literal tab cell (Vt expands \t to spaces) must also be rejected as a barrier.
    let mut cells: Vec<Cell> = "\tمرحبا".chars().map(|ch| Cell { ch, ..Default::default() }).collect();
    cells.resize(cols, Cell::default());
    let row = Row { cells, wrapped: false };
    let l = Layouter::new().layout_row_ctx(
        &row,
        cols,
        &mut fonts,
        BidiMode::Auto,
        true,
        RowContext { rtl_align: true, ..Default::default() },
    );
    assert_bijection(&l, cols);
    assert_eq!(l.cell_at(0), 0, "literal tab must stay pinned left");
    assert_eq!(l.cell_at(cols - 1), cols - 1, "literal tab row must remain left-aligned");
}

#[test]
fn gpu_frame_matches_software_canvas_with_rtl_align() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let (rows, cols) = (6usize, 40usize);
    let script = concat!(
        "مرحبا بالعالم\r\n",
        "افتح الملف README ثم احفظ التغييرات\r\n",
        "بِسْمِ اللَّهِ الرَّحْمَٰنِ الرَّحِيمِ\r\n",
        "Read مرحبا in README\r\n",
        "مرحبا 🎉\r\n",
        "مرحبا ",
    );
    let t = make_term(rows, cols, script);
    let mut renderer = Renderer::new();
    renderer.rtl_align = true;
    renderer.minimum_contrast = 4.5;
    let w = (cols as f32 * fonts.cell_w).ceil() as usize + 2 * renderer.pad_x as usize;
    let h = (rows as f32 * fonts.cell_h).ceil() as usize + 2 * renderer.pad_y as usize;

    let Ok(mut gpu) = Gpu::headless(w as u32, h as u32) else {
        eprintln!("no GPU available; skipping");
        return;
    };

    let opts = DrawOpts::default();
    let mut cpu = vec![0u32; w * h];
    renderer.draw(&mut Canvas { buf: &mut cpu, width: w, height: h }, &t, &mut fonts, &opts);

    gpu.begin();
    renderer.draw(&mut gpu, &t, &mut fonts, &opts);
    let frame = gpu.read_back().unwrap();
    assert_eq!(frame.len(), cpu.len());
    let mut off = Vec::new();
    for (i, (a, b)) in cpu.iter().zip(&frame).enumerate() {
        let d = (0..3)
            .map(|s| ((a >> (8 * s)) & 0xff).abs_diff((b >> (8 * s)) & 0xff))
            .max()
            .unwrap();
        if d > 2 {
            let (x, y) = (i % w, i / w);
            off.push(format!("({x},{y}): cpu {a:06x} gpu {b:06x}"));
        }
    }
    assert!(off.is_empty(), "{} pixels differ:\n{}", off.len(), off.join("\n"));
}

#[test]
fn inline_quoted_box_drawing_prose_right_aligns() {
    let cols = 80;
    let line = "* راجع استقامة الخطوط العمودية (│) والأرقام على اليمين واليسار.";
    let len = line.chars().count();
    assert!(len < cols);
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let t = make_term(1, cols, line);
    let row = &t.grid.screen.rows[0];
    let mut layouter = Layouter::new();
    let lay = layouter.layout_row_ctx(
        row,
        cols,
        &mut fonts,
        BidiMode::Auto,
        true,
        RowContext { rtl_align: true, ..RowContext::default() },
    );
    // Rightmost visual column must hold logical cell 0 ('*').
    assert_eq!(lay.cell_at(cols - 1), 0, "prose line with (│) must flush right");
    // Leading columns must be the reversed trailing blanks (0..pad).
    let pad = cols - len;
    for col in 0..pad {
        assert_eq!(row.cells[lay.cell_at(col)].ch, ' ');
    }
    // Bijection holds across the whole row.
    for cell in 0..cols {
        assert_eq!(lay.cell_at(lay.column_of(cell)), cell);
    }
}

#[test]
fn row_has_image_uses_session_line_after_scrollback_eviction() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 40;
    let mut t = Terminal::new(4, cols, 5); // tiny scrollback capacity = 5
    t.set_palette(Palette::dark());
    t.set_cell_px(fonts.cell_w, fonts.cell_h);
    let mut vt = Vt::new();
    // Push enough lines to overflow scrollback so scrolled > scrollback.len().
    for i in 0..12 {
        vt.feed(&mut t, format!("line {i}\r\n").as_bytes());
    }
    assert!(
        t.grid.scrolled > t.grid.scrollback.len() as u64,
        "expected evicted scrollback: scrolled={} len={}",
        t.grid.scrolled,
        t.grid.scrollback.len()
    );
    // Clear back to top of visible screen? Keep cursor on row 0 via CUP and place a sixel + Arabic text.
    vt.feed(&mut t, b"\x1b[1;1H\x1bPq#0;2;100;0;0#0~~~~~~\x1b\\\r\xd9\x85\xd8\xb1\xd8\xad\xd8\xa8\xd8\xa7\r\n\xd9\x85\xd8\xb1\xd8\xad\xd8\xa8\xd8\xa7\x1b[?25l");
    assert!(!t.images.is_empty());
    let mut r = Renderer::new();
    r.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut r);
    // Row 0 overlaps the image (session_line matches p.line) -> stays left-aligned.
    assert_eq!(
        r.row_layout(0).unwrap().cell_at(cols - 1),
        cols - 1,
        "Arabic row beside image after scrollback eviction must stay left-aligned"
    );
    // Row 1 is below the image -> still right-aligns.
    assert_eq!(r.row_layout(1).unwrap().cell_at(cols - 1), 0);
}

#[test]
fn typing_arabic_under_rtl_align_keeps_right_edge_pinned_and_caret_adjacent() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 60;
    let cell_w = fonts.cell_w;
    let full: Vec<char> = "بسم الله الرحمن الرحيم مرحبا بكم هنا!".chars().collect();
    assert_eq!(full.len(), 37);

    let mut right_edges: Vec<f32> = Vec::new();
    for len in 1..=full.len() {
        let prefix: String = full[..len].iter().collect();
        let t = make_term(2, cols, &prefix);
        let row = &t.grid.screen.rows[0];
        let caret = caret_at(row, cols, t.grid.screen.cursor.col);
        assert!(caret.is_some(), "expected caret at step {len} ({prefix:?})");
        let caret_cell = caret.unwrap();
        let lay = Layouter::new().layout_row_ctx(
            row,
            cols,
            &mut fonts,
            BidiMode::Auto,
            true,
            RowContext { caret, rtl_align: true, ..RowContext::default() },
        );
        assert_bijection(&lay, cols);

        let caret_col = lay.column_of(caret_cell);
        let (cx, cw) = lay.drawn(caret_col, cell_w);
        // Find the drawn horizontal span of all non-space glyphs.
        let mut max_x = f32::NEG_INFINITY;
        for (c, cell) in row.cells.iter().enumerate().take(len) {
            if cell.ch != ' ' {
                let col = lay.column_of(c);
                let (gx, gw) = lay.drawn(col, cell_w);
                max_x = max_x.max(gx + gw);
            }
        }
        assert!(max_x.is_finite(), "no visible glyphs at step {len}");
        right_edges.push(max_x);
        // Rightmost edge must stay pinned right at cols * cell_w (within < 1.0 * cell_w).
        let margin = cols as f32 * cell_w;
        assert!(
            (margin - max_x).abs() < cell_w,
            "step {len} ({prefix:?}): right edge drifted from {margin:.2} to {max_x:.2} (delta={:.2} > cell_w={cell_w:.2})",
            margin - max_x
        );
        // Caret must sit immediately left of the leftmost typed cell (no multi-cell gap).
        let left_cell = lay.cell_at(caret_col + 1);
        let (lx, _) = lay.drawn(lay.column_of(left_cell), cell_w);
        let gap = lx - (cx + cw);
        assert!(
            gap.abs() < cell_w * 0.6,
            "step {len} ({prefix:?}): caret gap too large: {gap:.2} (caret_right={:.2}, text_left={lx:.2})",
            cx + cw
        );
    }
    let min_r = right_edges.iter().copied().fold(f32::INFINITY, f32::min);
    let max_r = right_edges.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max_r - min_r < cell_w,
        "right edge drifted across typing: min={min_r:.2} max={max_r:.2} spread={:.2} cell_w={cell_w:.2}",
        max_r - min_r
    );
}

#[test]
fn multiline_prompt_keeps_indented_arabic_left_while_arabic_list_right_aligns() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 70;
    let row_str = |t: &Terminal, r: &Renderer, idx: usize| -> String {
        let row = t.grid.viewport_row(idx);
        let lay = r.row_layout(idx).unwrap();
        (0..cols).map(|vc| row.cells[lay.cell_at(vc)].ch).collect()
    };

    // 1. Multiline input starting with ❯ on line 1 and indented line 2 -> BOTH stay left-aligned.
    let t1 = make_term(4, cols, "❯ مرحبا بالعالم\r\n  تكملة الإدخال العربي\x1b[?25l");
    let mut r1 = Renderer::new();
    r1.rtl_align = true;
    let _ = draw_frame(&t1, &mut fonts, &mut r1);
    assert_eq!(r1.row_layout(0).unwrap().column_of(0), 0, "❯ line must stay left-aligned");
    assert_eq!(r1.row_layout(1).unwrap().cell_at(cols - 1), cols - 1, "indented continuation after ❯ must stay left-aligned");
    assert!(row_str(&t1, &r1, 0).starts_with("❯ "));
    assert!(row_str(&t1, &r1, 1).starts_with("  "));

    // 2. Arabic heading followed by indented list items (even after a 2-col row) -> BOTH right-align.
    let t2 = make_term(
        6,
        cols,
        "قائمة التجارب اليدوية:\r\n  2. Cmd+F       : جرّب البحث\r\n  3. لوحة الأوامر: افتح Cmd+Shift+P\x1b[?25l",
    );
    let mut r2 = Renderer::new();
    r2.rtl_align = true;
    let _ = draw_frame(&t2, &mut fonts, &mut r2);
    assert_eq!(r2.row_layout(0).unwrap().cell_at(cols - 1), 0, "Arabic heading right-aligns");
    assert_eq!(r2.row_layout(1).unwrap().cell_at(cols - 1), cols - 1, "2-col row stays unaligned");
    assert_eq!(r2.row_layout(2).unwrap().cell_at(cols - 1), 0, "single-col indented item still right-aligns");
    assert!(row_str(&t2, &r2, 2).ends_with("  "), "2-space right indent preserved");

    // 3. Soft-wrapped ❯ line continuing onto indented row 2 -> stays left-aligned.
    let cols_wrap = 24;
    let t3 = make_term(4, cols_wrap, "❯ بسم الله الرحمن الرحيم   تكملة\x1b[?25l");
    let mut r3 = Renderer::new();
    r3.rtl_align = true;
    let _ = draw_frame(&t3, &mut fonts, &mut r3);
    assert_eq!(r3.row_layout(0).unwrap().column_of(0), 0);
    assert_eq!(r3.row_layout(1).unwrap().cell_at(cols_wrap - 1), cols_wrap - 1);

    // 4. Prefixed Arabic log under rtl_align = true -> right-aligned with intact LTR prefix on right start.
    let log = "2026-12-28 20:52:05 [WARN] فرق في رصيد الصفحة #141 بمقدار 0.05 SAR";
    let cols_log = 90;
    let t4 = make_term(2, cols_log, &format!("{log}\x1b[?25l"));
    let mut r4 = Renderer::new();
    r4.rtl_align = true;
    let _ = draw_frame(&t4, &mut fonts, &mut r4);
    let lay4 = r4.row_layout(0).unwrap();
    assert_bijection(lay4, cols_log);
    let s4: String = (0..cols_log).map(|vc| t4.grid.screen.rows[0].cells[lay4.cell_at(vc)].ch).collect();
    assert!(s4.starts_with(" "), "prefixed log should right-align: {s4:?}");
    let s4_trim = s4.trim_start();
    assert!(s4_trim.ends_with("2026-12-28 20:52:05 [WARN]"), "prefix should sit intact LTR on right: {s4_trim:?}");
    assert!(s4_trim.starts_with("SAR 0.05"), "message end should sit on left: {s4_trim:?}");
    for c in 0..26 {
        assert!(!lay4.is_rtl(c), "prefix cell {c} must stay LTR");
    }
}

#[test]
fn scroll_invariance_long_prompt_blank_lines_and_wrapped_ltr() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 70;
    let rows = 8;

    // 1. 25-row indented ❯ message (with blank lines inside) followed by a
    // non-indented Arabic heading and indented Arabic list items separated by a
    // blank line. Every line must keep the exact same side across EVERY view_offset.
    let mut script = String::from("❯ فقرة أولى داخل رسالة طويلة\r\n");
    for i in 1..=24 {
        if i == 10 || i == 20 {
            script.push_str("\r\n");
        } else {
            script.push_str(&format!("  تكملة عربية رقم {i}\r\n"));
        }
    }
    script.push_str("عنوان عربي جديد:\r\n");
    script.push_str("  1. بند عربي أول\r\n");
    script.push_str("\r\n");
    script.push_str("  2. بند عربي ثان\x1b[?25l");

    let mut t = Terminal::new(rows, cols, 200);
    t.set_palette(Palette::dark());
    Vt::new().feed(&mut t, script.as_bytes());
    let total_lines = t.grid.scrollback.len() + rows;

    let mut aligned_by_abs: std::collections::BTreeMap<usize, bool> = std::collections::BTreeMap::new();
    for offset in 0..=t.grid.scrollback.len() {
        t.grid.view_offset = offset;
        let top = t.grid.viewport_top();
        let mut r = Renderer::new();
        r.rtl_align = true;
        let _ = draw_frame(&t, &mut fonts, &mut r);
        for ri in 0..rows {
            let abs = (top + ri as isize) as usize;
            assert!(abs < total_lines);
            let lay = r.row_layout(ri).unwrap();
            assert_bijection(lay, cols);
            let is_right = lay.cell_at(cols - 1) != cols - 1;
            if let Some(&prev) = aligned_by_abs.get(&abs) {
                assert_eq!(
                    is_right, prev,
                    "scroll invariance violated at abs={abs} (view_offset={offset}, ri={ri}): prev_right={prev} now_right={is_right}"
                );
            } else {
                aligned_by_abs.insert(abs, is_right);
            }
            let row = t.grid.viewport_row(ri);
            let text: String = row.cells.iter().take(cols).map(|c| c.ch).collect();
            let trimmed = text.trim();
            if trimmed.starts_with("تكملة عربية") {
                assert!(
                    !is_right,
                    "indented line inside ❯ block (abs={abs}, offset={offset}) flipped right: {trimmed:?}"
                );
            } else if trimmed == "عنوان عربي جديد:"
                || trimmed == "1. بند عربي أول"
                || trimmed == "2. بند عربي ثان"
            {
                assert!(
                    is_right,
                    "Arabic heading/list after ❯ block (abs={abs}, offset={offset}) failed to right-align: {trimmed:?}"
                );
            }
        }
    }

    // 2. Soft-wrapped LTR row continuing onto an indented Arabic row stays
    // left-aligned both live AND when the first row is scrolled off the top.
    let cols_wrap = 24;
    let mut tw = Terminal::new(3, cols_wrap, 20);
    tw.set_palette(Palette::dark());
    let wrap_script = "Hello world from ASCII!!  تكملة عربية\r\nسطر أخير\r\nثالث\x1b[?25l";
    Vt::new().feed(&mut tw, wrap_script.as_bytes());
    assert!(tw.grid.runs_on(0), "expected row 0 to soft-wrap onto row 1");
    for offset in 0..=tw.grid.scrollback.len() {
        tw.grid.view_offset = offset;
        let top = tw.grid.viewport_top();
        let mut r = Renderer::new();
        r.rtl_align = true;
        let _ = draw_frame(&tw, &mut fonts, &mut r);
        for ri in 0..3usize {
            let abs = top + ri as isize;
            if abs == 1 {
                let lay = r.row_layout(ri).unwrap();
                assert_bijection(lay, cols_wrap);
                assert_eq!(
                    lay.cell_at(cols_wrap - 1),
                    cols_wrap - 1,
                    "soft-wrapped LTR -> indented Arabic row flipped right at view_offset={offset}"
                );
            }
        }
    }
}

#[test]
fn blank_line_inside_prompt_keeps_second_paragraph_left_aligned() {
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let cols = 70;
    let script = "❯ فقرة أولى\r\n  تكملة\r\n\r\n  فقرة ثانية\r\nعنوان عربي\r\n  3. بند\x1b[?25l";
    let t = make_term(8, cols, script);
    let mut r = Renderer::new();
    r.rtl_align = true;
    let _ = draw_frame(&t, &mut fonts, &mut r);
    assert_eq!(r.row_layout(0).unwrap().column_of(0), 0, "❯ فقرة أولى");
    assert_eq!(r.row_layout(1).unwrap().cell_at(cols - 1), cols - 1, "  تكملة");
    assert_eq!(r.row_layout(3).unwrap().cell_at(cols - 1), cols - 1, "  فقرة ثانية after blank line stays left");
    assert_eq!(r.row_layout(4).unwrap().cell_at(cols - 1), 0, "non-indented Arabic heading resets and right-aligns");
    assert_eq!(r.row_layout(5).unwrap().cell_at(cols - 1), 0, "indented Arabic item after heading right-aligns");
}
