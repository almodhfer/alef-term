//! Integration tests for opt-in RTL box-drawing tables (`rtl_tables`).

use alef_term::app::Config;
use alef_term::font::Fonts;
use alef_term::gpu::Gpu;
use alef_term::layout::RowLayout;
use alef_term::render::{Canvas, DrawOpts, Renderer};
use alef_term::selection::{selected_text, Selection};
use alef_term::table::{detect, RtlTables};
use alef_term::term::{BidiMode, Terminal, Vt};

/// 5-column Arabic bank statement table.
const STATEMENT_TABLE: &str = concat!(
    "┌───────┬────────────────┬─────────┬──────────┬──────────┐\r\n",
    "│ النوع │ الوصف          │ التاريخ │ المبلغ   │ الرصيد   │\r\n",
    "├───────┼────────────────┼─────────┼──────────┼──────────┤\r\n",
    "│ إيداع │ راتب شهري      │ 2026-01 │ +15000   │ 42500.00 │\r\n",
    "│ سحب   │ فاتورة كهرباء  │ 2026-01 │ -450.00  │ 42050.00 │\r\n",
    "│ تحويل │ إيجار شقة      │ 2026-02 │ -3500    │ 38550.00 │\r\n",
    "└───────┴────────────────┴─────────┴──────────┴──────────┘\r\n",
);

const SHOWCASE_TABLE: &str = concat!(
    "┌─────────────┬──────────┬────────┐\r\n",
    "│ \x1b[1mالاسم\x1b[0m       │ \x1b[1mالحجم\x1b[0m    │ \x1b[1mنوع\x1b[0m    │\r\n",
    "├─────────────┼──────────┼────────┤\r\n",
    "│ تقرير.pdf   │ 1.2 MB   │ مستند  │\r\n",
    "│ صورة.png    │ 340 KB   │ صورة   │\r\n",
    "└─────────────┴──────────┴────────┘\r\n",
);

fn feed_and_draw(
    script: &str,
    rows: usize,
    cols: usize,
    mode: RtlTables,
) -> (Terminal, Renderer, Fonts, Vec<u32>, usize, usize) {
    let mut fonts = Fonts::new(15.0, None).unwrap();
    let mut term = Terminal::new(rows, cols, 1000);
    term.set_cell_px(fonts.cell_w, fonts.cell_h);
    term.bidi_mode = BidiMode::Auto;
    let mut vt = Vt::new();
    vt.feed(&mut term, script.as_bytes());

    let mut renderer = Renderer::new();
    renderer.rtl_tables = mode;
    let w = (cols as f32 * fonts.cell_w).ceil() as usize + 2 * renderer.pad_x as usize;
    let h = (rows as f32 * fonts.cell_h).ceil() as usize + 2 * renderer.pad_y as usize;
    let mut buf = vec![0u32; w * h];
    let mut canvas = Canvas { buf: &mut buf, width: w, height: h };
    renderer.draw(&mut canvas, &term, &mut fonts, &DrawOpts::default());
    (term, renderer, fonts, buf, w, h)
}

fn assert_bijection(layout: &RowLayout, cols: usize, row_idx: usize) {
    for c in 0..cols {
        let v = layout.column_of(c);
        assert!(v < cols, "row {row_idx}: column_of({c}) = {v} out of range {cols}");
        assert_eq!(
            layout.cell_at(v),
            c,
            "row {row_idx}: bijection broken at cell {c} -> col {v} -> cell {}",
            layout.cell_at(v)
        );
    }
    for v in 0..cols {
        let c = layout.cell_at(v);
        assert!(c < cols, "row {row_idx}: cell_at({v}) = {c} out of range {cols}");
        assert_eq!(layout.column_of(c), v, "row {row_idx}: inverse bijection broken at col {v}");
    }
}

fn border_cols(term: &Terminal, row: usize) -> Vec<usize> {
    let r = term.grid.viewport_row(row);
    (0..term.grid.cols)
        .filter(|&c| {
            r.cells
                .get(c)
                .is_some_and(|cell| matches!(cell.ch, '┌' | '┬' | '┐' | '├' | '┼' | '┤' | '│' | '└' | '┴' | '┘'))
        })
        .collect()
}

#[test]
fn rtl_tables_defaults_to_off_and_validates_config() {
    assert_eq!(Config::default().rtl_tables, RtlTables::Off);

    for (raw, expected) in [
        ("off", RtlTables::Off),
        ("align", RtlTables::Align),
        ("mirror", RtlTables::Mirror),
    ] {
        let mut cfg = Config::default();
        alef_term::config::parse(&format!("rtl_tables = \"{raw}\""))
            .unwrap()
            .apply(&mut cfg)
            .unwrap();
        assert_eq!(cfg.rtl_tables, expected);
    }

    let mut cfg = Config::default();
    assert!(alef_term::config::parse("rtl_tables = \"bogus\"")
        .unwrap()
        .apply(&mut cfg)
        .is_err());

    let (cli_cfg, _) = alef_term::cli::parse(["--rtl-tables", "mirror"].map(String::from)).unwrap();
    assert_eq!(cli_cfg.rtl_tables, RtlTables::Mirror);
}

#[test]
fn statement_table_off_align_mirror_bijection_borders_and_selection() {
    let rows = 10;
    let cols = 72;

    // Logical border positions in the 5-col Arabic statement table.
    let (term_off, rend_off, ..) = feed_and_draw(STATEMENT_TABLE, rows, cols, RtlTables::Off);
    let logical_borders = border_cols(&term_off, 0);
    assert_eq!(logical_borders.len(), 6, "5 columns => 6 borders");
    let right = *logical_borders.last().unwrap();
    let pad = cols - (right + 1);
    assert!(pad > 0, "table should have trailing room on 72-col terminal");

    // Off: left-anchored, zero mirroring.
    for r in 0..7 {
        let lay = rend_off.row_layout(r).unwrap();
        assert_bijection(lay, cols, r);
        assert!(!lay.mirror_boxdraw);
        for &b in &logical_borders {
            assert_eq!(lay.column_of(b), b, "off mode row {r} border {b} must stay logical");
        }
    }

    // Align: uniform +pad shift, straight borders, no HL6 mirroring, exact bijection.
    let (term_al, rend_al, ..) = feed_and_draw(STATEMENT_TABLE, rows, cols, RtlTables::Align);
    for r in 0..7 {
        let lay = rend_al.row_layout(r).unwrap();
        assert_bijection(lay, cols, r);
        assert!(!lay.mirror_boxdraw, "align mode must not mirror boxdraw");
        for &b in &logical_borders {
            assert_eq!(
                lay.column_of(b),
                pad + b,
                "align mode row {r} border {b} should shift by +{pad}"
            );
        }
        // Trailing blanks map contiguously (reversed) to 0..pad.
        for c in (right + 1)..cols {
            assert_eq!(lay.column_of(c), cols - 1 - c);
        }
    }
    let sel_header = Selection { start: (1, 0), end: (1, right), block: false };
    let text_al = selected_text(&term_al, sel_header);
    assert!(text_al.contains("النوع") && text_al.contains("الرصيد"), "got: {text_al}");

    // Mirror: reversed column slices, straight borders at pad + (right - b), HL6 mirroring,
    // right-hugging Arabic padding, and unchanged logical selected_text.
    let (term_mi, rend_mi, ..) = feed_and_draw(STATEMENT_TABLE, rows, cols, RtlTables::Mirror);
    for r in 0..7 {
        let lay = rend_mi.row_layout(r).unwrap();
        assert_bijection(lay, cols, r);
        assert!(lay.mirror_boxdraw, "mirror mode must set mirror_boxdraw on row {r}");
        for &b in &logical_borders {
            assert_eq!(
                lay.column_of(b),
                pad + (right - b),
                "mirror mode row {r} border {b} misaligned"
            );
        }
    }

    // Column 0 header (النوع) must appear rightmost; column 4 header (الرصيد) leftmost.
    let hdr = rend_mi.row_layout(1).unwrap();
    let hdr_row = term_mi.grid.viewport_row(1);
    let col_of_char = |ch: char| -> usize {
        let cell = hdr_row.cells.iter().position(|c| c.ch == ch).unwrap();
        hdr.column_of(cell)
    };
    let col_alif_type = col_of_char('ن'); // inside النوع (col 0)
    let col_sad_bal = col_of_char('ص'); // inside الرصيد (col 4)
    assert!(
        col_alif_type > col_sad_bal,
        "col 0 (النوع, vis {col_alif_type}) must sit right of col 4 (الرصيد, vis {col_sad_bal})"
    );

    // Right-hugging Arabic cell padding: in row 1 col 1 (" الوصف          "),
    // there is 1 space adjacent to its right border and trailing spaces on the left.
    let b1_vis = hdr.column_of(logical_borders[1]); // border to the right of col 1 in mirror
    let b2_vis = hdr.column_of(logical_borders[2]); // border to the left of col 1 in mirror
    assert!(b2_vis < b1_vis);
    let right_neighbor = hdr_row.cells[hdr.cell_at(b1_vis - 1)].ch;
    let first_ink_from_right = (b2_vis + 1..b1_vis)
        .rev()
        .find(|&v| hdr_row.cells[hdr.cell_at(v)].ch != ' ')
        .unwrap();
    assert_eq!(right_neighbor, ' ', "keep 1 padding space against the right border");
    assert_eq!(
        first_ink_from_right,
        b1_vis - 2,
        "Arabic cell content should hug the right border (1 space away)"
    );
    let left_blanks = (b2_vis + 1..b1_vis)
        .take_while(|&v| hdr_row.cells[hdr.cell_at(v)].ch == ' ')
        .count();
    assert!(left_blanks >= 5, "excess padding blanks should move left (got {left_blanks})");

    // Logical selection text must preserve exact un-mirrored corners and column order.
    let sel_top = Selection { start: (0, 0), end: (0, right), block: false };
    let top_text = selected_text(&term_mi, sel_top);
    assert!(top_text.starts_with('┌') && top_text.ends_with('┐'), "got: {top_text}");
    assert_eq!(selected_text(&term_mi, sel_header), text_al);

    // Contiguous drag across a mirrored Arabic word selects logical characters with no gaps.
    let sel_cell = Selection { start: (1, logical_borders[0] + 2), end: (1, logical_borders[1] - 1), block: false };
    let cell_text = selected_text(&term_mi, sel_cell);
    assert_eq!(cell_text, "النوع", "contiguous logical drag across mirrored col 0 must yield 'النوع'");
    let drag_vis_cols: Vec<usize> = (logical_borders[0] + 2..logical_borders[1] - 1)
        .map(|c| hdr.column_of(c))
        .collect();
    let (vmin, vmax) = (*drag_vis_cols.iter().min().unwrap(), *drag_vis_cols.iter().max().unwrap());
    assert_eq!(vmax - vmin + 1, drag_vis_cols.len(), "mirrored word must occupy contiguous visual columns");
}

#[test]
fn showcase_table_passes_and_ltr_cell_keeps_left_padding() {
    let (term, rend, ..) = feed_and_draw(SHOWCASE_TABLE, 10, 66, RtlTables::Mirror);
    let borders = border_cols(&term, 0);
    let right = *borders.last().unwrap();
    let pad = 66 - (right + 1);
    let lay = rend.row_layout(3).unwrap(); // │ تقرير.pdf   │ 1.2 MB   │ مستند  │
    assert!(lay.mirror_boxdraw);
    assert_bijection(lay, 66, 3);
    assert_eq!(lay.column_of(borders[0]), pad + (right - borders[0]));

    // Middle cell " 1.2 MB   " is LTR, so its left side stays at 1 space from its left border.
    let left_b = lay.column_of(borders[2]);
    let right_b = lay.column_of(borders[1]);
    let row = term.grid.viewport_row(3);
    let first_ink = ((left_b + 1)..right_b)
        .find(|&v| row.cells[lay.cell_at(v)].ch != ' ')
        .unwrap();
    assert_eq!(first_ink, left_b + 2, "LTR cell '1.2 MB' must stay left-aligned");
}

#[test]
fn merged_colspan_table_downgrades_from_mirror_to_align() {
    let merged = concat!(
        "┌────────────────────────┐\r\n",
        "│        تقرير مالي      │\r\n",
        "├───────────┬────────────┤\r\n",
        "│ النوع     │ المبلغ     │\r\n",
        "│ إيداع     │ +15000     │\r\n",
        "└───────────┴────────────┘\r\n",
    );
    let (term, rend, ..) = feed_and_draw(merged, 8, 50, RtlTables::Mirror);
    let top_borders = border_cols(&term, 0);
    let right = *top_borders.last().unwrap();
    let pad = 50 - (right + 1);
    for r in 0..6 {
        let lay = rend.row_layout(r).unwrap();
        assert_bijection(lay, 50, r);
        assert!(
            !lay.mirror_boxdraw,
            "merged/colspan table row {r} must downgrade from Mirror to Align"
        );
        assert_eq!(lay.column_of(0), pad, "downgraded row {r} must still block right-align");
        assert_eq!(lay.column_of(right), pad + right);
    }
}

#[test]
fn anti_false_positive_suite_rejects_all_non_qualifying_content() {
    let cases: Vec<(&str, &str)> = vec![
        (
            "english table with 1 arabic cell",
            concat!(
                "┌───────────┬────────┐\r\n",
                "│ File      │ Size   │\r\n",
                "├───────────┼────────┤\r\n",
                "│ تقرير.pdf │ 1.2 MB │\r\n",
                "└───────────┴────────┘\r\n",
            ),
        ),
        (
            "unclosed streaming table",
            concat!(
                "┌───────┬────────┐\r\n",
                "│ الاسم │ الحجم  │\r\n",
                "├───────┼────────┤\r\n",
                "│ تقرير │ ١٢     │\r\n",
            ),
        ),
        (
            "tmux vertical divider",
            concat!(
                "مرحبا │ hello\r\n",
                "عالم  │ world\r\n",
                "اختبار│ test \r\n",
            ),
        ),
        (
            "tree open right edge",
            concat!(
                "مجلد\r\n",
                "├── ملف١.txt\r\n",
                "└── ملف٢.txt\r\n",
            ),
        ),
        (
            "callout bar",
            concat!(
                "│ ملاحظة عربية\r\n",
                "│ سطر ثانٍ\r\n",
                "│ سطر ثالث\r\n",
            ),
        ),
        (
            "trailing text after right border",
            concat!(
                "┌───────┬────────┐  note\r\n",
                "│ الاسم │ الحجم  │\r\n",
                "│ تقرير │ ١٢     │\r\n",
                "└───────┴────────┘\r\n",
            ),
        ),
        (
            "side-by-side tables",
            concat!(
                "┌───────┐ ┌───────┐\r\n",
                "│ الاسم │ │ الحجم │\r\n",
                "│ تقرير │ │ كبير  │\r\n",
                "└───────┘ └───────┘\r\n",
            ),
        ),
        (
            "alternate screen closed arabic table",
            concat!(
                "\x1b[?1049h",
                "┌───────┬────────┐\r\n",
                "│ الاسم │ الحجم  │\r\n",
                "│ تقرير │ كبير   │\r\n",
                "└───────┴────────┘\r\n",
            ),
        ),
    ];

    for mode in [RtlTables::Align, RtlTables::Mirror] {
        for (name, script) in &cases {
            let (_term, rend, ..) = feed_and_draw(script, 8, 60, mode);
            for r in 0..5 {
                let lay = rend.row_layout(r).unwrap();
                assert!(!lay.mirror_boxdraw, "{name} ({mode:?}) row {r} must not mirror");
                // Left edge must not be shifted right by table logic.
                assert_eq!(
                    lay.column_of(0),
                    if lay.is_rtl(0) { lay.column_of(0) } else { 0 },
                    "{name} ({mode:?}) row {r} unexpectedly shifted"
                );
            }
            // Extra strict check on left border for box-starting cases.
            if name.starts_with("english")
                || name.starts_with("unclosed")
                || name.starts_with("trailing")
                || name.starts_with("side-by-side")
                || name.starts_with("alternate")
            {
                assert_eq!(
                    rend.row_layout(0).unwrap().column_of(0),
                    0,
                    "{name} ({mode:?}) top border must stay at col 0"
                );
            }
        }
    }

    // Wrapped row inside table must reject.
    {
        let fonts = Fonts::new(15.0, None).unwrap();
        let mut term = Terminal::new(8, 60, 1000);
        term.set_cell_px(fonts.cell_w, fonts.cell_h);
        Vt::new().feed(&mut term, SHOWCASE_TABLE.as_bytes());
        term.grid.screen.rows[3].wrapped = true;
        let det = detect(&term, RtlTables::Mirror, 0, 7, true, fonts.cell_h);
        assert!(det.row_for(0).is_none(), "wrapped row must reject entire table");
    }

    // Image overlapping a row inside table must reject (including after scrollback eviction).
    {
        let fonts = Fonts::new(15.0, None).unwrap();
        let mut term = Terminal::new(10, 60, 4);
        term.set_cell_px(fonts.cell_w, fonts.cell_h);
        let mut vt = Vt::new();
        for i in 0..16 {
            vt.feed(&mut term, format!("history line {i}\r\n").as_bytes());
        }
        assert!(term.grid.scrolled > term.grid.scrollback.len() as u64);
        vt.feed(&mut term, SHOWCASE_TABLE.as_bytes());
        // Place a sixel image overlapping the table after scrollback eviction.
        vt.feed(&mut term, b"\x1b[4;1H\x1bPq#0;2;100;0;0#0~~~~~~~~~~~~\x1b\\");
        assert!(!term.images.is_empty(), "expected sixel image to be placed");
        let top = term.grid.viewport_top();
        let det = detect(&term, RtlTables::Mirror, top, top + 9, true, fonts.cell_h);
        assert!(
            (top..top + 10).all(|abs| det.row_for(abs).is_none()),
            "image-overlapped table must be rejected after scrollback eviction"
        );
    }
}

#[test]
fn scroll_stability_keeps_table_mirrored_when_top_scrolled_off() {
    let mut fonts = Fonts::new(15.0, None).unwrap();
    let (rows, cols) = (5usize, 72usize);
    let mut term = Terminal::new(rows, cols, 1000);
    term.set_cell_px(fonts.cell_w, fonts.cell_h);
    let mut vt = Vt::new();
    // Feed 7-row statement table + 1 blank line into a 5-row screen so the top cap
    // scrolls off into scrollback.
    vt.feed(&mut term, STATEMENT_TABLE.as_bytes());
    vt.feed(&mut term, b"\r\n");

    let mut rend = Renderer::new();
    rend.rtl_tables = RtlTables::Mirror;
    let w = (cols as f32 * fonts.cell_w).ceil() as usize + 2 * rend.pad_x as usize;
    let h = (rows as f32 * fonts.cell_h).ceil() as usize + 2 * rend.pad_y as usize;
    let mut buf = vec![0u32; w * h];
    let mut canvas = Canvas { buf: &mut buf, width: w, height: h };
    rend.draw(&mut canvas, &term, &mut fonts, &DrawOpts::default());

    // STATEMENT_TABLE has 7 rows (0..=6), trailing \r\n leaves cursor on line 7,
    // and the extra \r\n moves cursor to line 8. On a 5-row screen, lines 4..=8
    // are visible: rows 0..3 are body + bottom cap of the table whose top cap
    // is in scrollback, and rows 3..5 are blank.
    for r in 0..3 {
        let lay = rend.row_layout(r).unwrap();
        assert!(lay.mirror_boxdraw, "scrolled table row {r} must stay mirrored");
        assert_bijection(lay, cols, r);
    }
    assert!(!rend.row_layout(3).unwrap().mirror_boxdraw);
}

#[test]
fn gpu_frame_matches_software_canvas_with_rtl_tables() {
    let (rows, cols) = (10usize, 72usize);
    let mut fonts = Fonts::new(15.0, None).unwrap();
    let mut term = Terminal::new(rows, cols, 1000);
    term.set_cell_px(fonts.cell_w, fonts.cell_h);
    Vt::new().feed(&mut term, STATEMENT_TABLE.as_bytes());

    let mut rend = Renderer::new();
    let w = (cols as f32 * fonts.cell_w).ceil() as usize + 2 * rend.pad_x as usize;
    let h = (rows as f32 * fonts.cell_h).ceil() as usize + 2 * rend.pad_y as usize;
    let Ok(mut gpu) = Gpu::headless(w as u32, h as u32) else {
        eprintln!("no GPU available; skipping");
        return;
    };

    for mode in [RtlTables::Align, RtlTables::Mirror] {
        rend.rtl_tables = mode;
        rend.invalidate_layouts();
        let mut cpu = vec![0u32; w * h];
        let mut canvas = Canvas { buf: &mut cpu, width: w, height: h };
        rend.draw(&mut canvas, &term, &mut fonts, &DrawOpts::default());

        gpu.begin();
        rend.draw(&mut gpu, &term, &mut fonts, &DrawOpts::default());
        let frame = gpu.read_back().unwrap();
        assert_eq!(frame.len(), cpu.len());
        let diffs = cpu
            .iter()
            .zip(&frame)
            .filter(|(&a, &b)| {
                (0..3).map(|s| ((a >> (8 * s)) & 0xff).abs_diff((b >> (8 * s)) & 0xff)).max().unwrap() > 2
            })
            .count();
        assert_eq!(diffs, 0, "{mode:?}: {diffs} pixels differ between CPU and GPU");
    }
}

#[test]
fn prompt_cells_reject_table_detection() {
    let fonts = Fonts::new(15.0, None).unwrap();
    for mark_row in [0usize, 1, 2, 3, 5] {
        let mut term = Terminal::new(8, 60, 1000);
        term.set_cell_px(fonts.cell_w, fonts.cell_h);
        Vt::new().feed(&mut term, SHOWCASE_TABLE.as_bytes());
        term.grid.screen.rows[mark_row].cells[0].attrs |= alef_term::grid::Attrs::PROMPT;
        let det = detect(&term, RtlTables::Mirror, 0, 7, true, fonts.cell_h);
        assert!(
            (0..6).all(|r| det.row_for(r).is_none()),
            "Attrs::PROMPT on row {mark_row} must reject the entire table"
        );
    }
}

#[test]
fn rtl_tables_composes_cleanly_with_rtl_align_and_prompts() {
    let cols = 76usize;
    let rows = 16usize;
    let script = concat!(
        "\x1b]133;A\x07user@host ~ % \x1b]133;B\x07مرحبا\r\n",
        "2026-12-28 20:52:05 [WARN] فرق في رصيد الصفحة #141 بمقدار 0.05 SAR\r\n",
        "══ ملخص الحساب ══\r\n",
        "  قائمة التجارب اليدوية:\r\n",
        "┌───────┬────────────────┬─────────┬──────────┬──────────┐\r\n",
        "│ النوع │ الوصف          │ التاريخ │ المبلغ   │ الرصيد   │\r\n",
        "├───────┼────────────────┼─────────┼──────────┼──────────┤\r\n",
        "│ إيداع │ راتب شهري      │ 2026-01 │ +15000   │ 42500.00 │\r\n",
        "│ سحب   │ فاتورة كهرباء  │ 2026-01 │ -450.00  │ 42050.00 │\r\n",
        "│ تحويل │ إيجار شقة      │ 2026-02 │ -3500    │ 38550.00 │\r\n",
        "└───────┴────────────────┴─────────┴──────────┴──────────┘\r\n",
        "* راجع استقامة الخطوط العمودية (│) والأرقام على اليمين واليسار.\r\n",
    );

    let mut fonts = Fonts::new(15.0, None).unwrap();
    let mut term = Terminal::new(rows, cols, 1000);
    term.set_cell_px(fonts.cell_w, fonts.cell_h);
    term.bidi_mode = BidiMode::Auto;
    Vt::new().feed(&mut term, script.as_bytes());

    for table_mode in [RtlTables::Align, RtlTables::Mirror] {
        let mut rend = Renderer::new();
        rend.rtl_align = true;
        rend.rtl_tables = table_mode;
        let w = (cols as f32 * fonts.cell_w).ceil() as usize + 2 * rend.pad_x as usize;
        let h = (rows as f32 * fonts.cell_h).ceil() as usize + 2 * rend.pad_y as usize;
        let mut buf = vec![0u32; w * h];
        let mut canvas = Canvas { buf: &mut buf, width: w, height: h };
        rend.draw(&mut canvas, &term, &mut fonts, &DrawOpts::default());

        // Row 0: OSC 133 prompt stays pinned left.
        let p_lay = rend.row_layout(0).unwrap();
        assert_bijection(p_lay, cols, 0);
        assert_eq!(p_lay.column_of(0), 0, "OSC 133 prompt must stay left-aligned");

        // Row 1: prefixed Arabic log right-anchors with intact LTR timestamp on the right.
        let log_lay = rend.row_layout(1).unwrap();
        assert_bijection(log_lay, cols, 1);
        assert_eq!(log_lay.column_of(0) + 1, log_lay.column_of(1), "timestamp prefix stays LTR");
        assert!(log_lay.column_of(0) > 10, "prefixed RTL log should right-anchor under rtl_align");

        // Row 2: decorative header right-aligns to the right margin.
        let hdr_lay = rend.row_layout(2).unwrap();
        assert_bijection(hdr_lay, cols, 2);
        assert_eq!(hdr_lay.column_of(0), cols - 1, "decorated header should anchor right");

        // Row 3: indented Arabic heading right-aligns preserving 2-space right indent.
        let ind_lay = rend.row_layout(3).unwrap();
        assert_bijection(ind_lay, cols, 3);
        assert_eq!(ind_lay.column_of(0), cols - 1, "leading indent stays on the right margin");
        assert_eq!(ind_lay.column_of(1), cols - 2);

        // Rows 4..=10: closed Arabic statement table aligns/mirrors cleanly.
        let borders = border_cols(&term, 4);
        let right = *borders.last().unwrap();
        let pad = cols - (right + 1);
        for r in 4..=10 {
            let t_lay = rend.row_layout(r).unwrap();
            assert_bijection(t_lay, cols, r);
            if table_mode == RtlTables::Mirror {
                assert!(t_lay.mirror_boxdraw, "row {r} must mirror in Mirror mode");
                assert_eq!(t_lay.column_of(borders[0]), pad + (right - borders[0]));
            } else {
                assert!(!t_lay.mirror_boxdraw, "row {r} must not mirror in Align mode");
                assert_eq!(t_lay.column_of(borders[0]), pad + borders[0]);
            }
        }

        // Row 11: inline quoted (│) prose caption right-aligns cleanly under the table.
        let cap_lay = rend.row_layout(11).unwrap();
        assert_bijection(cap_lay, cols, 11);
        assert!(!cap_lay.mirror_boxdraw);
        assert_eq!(cap_lay.column_of(0), cols - 1, "(│) prose caption should right-align");
    }
}
