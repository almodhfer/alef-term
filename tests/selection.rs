//! Selection and copy, including across reordered Arabic and soft wraps.

use alef_term::font::Fonts;
use alef_term::layout::Layouter;
use alef_term::selection::{selected_text, url_at, word_at, keep_selection, Selection};
use alef_term::term::{BidiMode, Terminal, Vt};

fn term(rows: usize, cols: usize, input: &str) -> Terminal {
    let mut t = Terminal::new(rows, cols, 100);
    Vt::new().feed(&mut t, input.as_bytes());
    t
}

fn sel(a: (usize, usize), b: (usize, usize)) -> Selection {
    Selection { start: a, end: b, block: false }
}

#[test]
fn selects_a_span_of_latin() {
    let t = term(3, 20, "hello world");
    assert_eq!(selected_text(&t, sel((0, 0), (0, 4))), "hello");
    assert_eq!(selected_text(&t, sel((0, 6), (0, 10))), "world");
}

#[test]
fn selection_is_direction_agnostic() {
    let t = term(3, 20, "hello");
    // Dragging right-to-left selects the same text.
    assert_eq!(selected_text(&t, sel((0, 4), (0, 0))), "hello");
}

#[test]
fn arabic_copies_in_logical_order() {
    // The screen shows ابحرم; what gets copied must be مرحبا — the order the
    // program wrote, which is what a shell will accept back.
    let t = term(3, 20, "مرحبا");
    assert_eq!(selected_text(&t, sel((0, 0), (0, 4))), "مرحبا");
}

#[test]
fn visual_columns_map_back_to_logical_cells_for_selection() {
    // A drag gives visual columns; those must be translated through the row
    // layout before they mean anything as a selection.
    let mut fonts = Fonts::new(16.0, None).unwrap();
    let t = term(3, 20, "مرحبا");
    let mut l = Layouter::new();
    let layout =
        l.layout_row(&t.grid.screen.rows[0], 20, &mut fonts, BidiMode::ForceLtr, true);

    // Visual column 0 is the last logical letter of the word.
    assert_eq!(layout.cell_at(0), 4);
    assert_eq!(layout.cell_at(4), 0);

    // Selecting the whole visual span selects the whole word, logically.
    let (a, b) = (layout.cell_at(0), layout.cell_at(4));
    assert_eq!(selected_text(&t, sel((0, a), (0, b))), "مرحبا");
}

#[test]
fn diacritics_travel_with_their_letter() {
    let t = term(3, 20, "بِسْمِ");
    // Three cells, but the copied text carries all six codepoints.
    let got = selected_text(&t, sel((0, 0), (0, 2)));
    assert_eq!(got, "بِسْمِ");
    assert_eq!(got.chars().count(), 6);
}

#[test]
fn a_soft_wrapped_line_is_rejoined_on_copy() {
    // 10 columns, so this wraps; copying must give back the original command,
    // not the way the screen happened to break it.
    let t = term(3, 10, "echo hello-world");
    assert!(t.grid.screen.rows[0].wrapped, "line should have wrapped");
    let joined = selected_text(&t, sel((0, 0), (1, 9)));
    assert_eq!(joined, "echo hello-world");
}

#[test]
fn separate_lines_keep_their_newline() {
    let t = term(3, 20, "one\r\ntwo");
    assert_eq!(selected_text(&t, sel((0, 0), (1, 2))), "one\ntwo");
}

#[test]
fn trailing_blanks_are_trimmed() {
    let t = term(3, 20, "hi");
    assert_eq!(selected_text(&t, sel((0, 0), (0, 19))), "hi");
}

#[test]
fn block_selection_takes_a_rectangle() {
    let t = term(3, 20, "abcdef\r\nghijkl\r\nmnopqr");
    let s = Selection { start: (0, 1), end: (2, 3), block: true };
    assert_eq!(selected_text(&t, s), "bcd\nhij\nnop");
}

#[test]
fn wide_characters_are_not_duplicated() {
    // A double-width character occupies two cells but is one character.
    let t = term(3, 20, "日本");
    assert_eq!(selected_text(&t, sel((0, 0), (0, 3))), "日本");
}

#[test]
fn a_selection_stays_on_its_text_when_output_arrives() {
    // Selection rows are absolute lines, not viewport rows. Anchored to the
    // viewport, a selection would slide over the text as output pushed lines
    // into scrollback — ending up covering different characters than the ones
    // that were dragged over.
    let mut t = Terminal::new(4, 20, 500);
    let mut vt = Vt::new();
    for i in 1..=6 {
        vt.feed(&mut t, format!("line{i}\r\n").as_bytes());
    }
    // Find the absolute line holding "line3" and select it.
    let abs = (0..t.grid.total_lines())
        .find(|&i| {
            t.grid
                .line(i as isize)
                .map(|r| r.cells.iter().map(|c| c.ch).collect::<String>().starts_with("line3"))
                .unwrap_or(false)
        })
        .expect("line3 is somewhere");
    let s = sel((abs, 0), (abs, 4));
    assert_eq!(selected_text(&t, s), "line3");

    // Output arrives, pushing more lines into scrollback.
    for i in 7..=15 {
        vt.feed(&mut t, format!("line{i}\r\n").as_bytes());
    }
    assert_eq!(selected_text(&t, s), "line3", "selection still covers its text");
}

#[test]
fn a_selection_reaches_into_scrollback() {
    // The oldest retained line must be selectable, not just what is on screen.
    let mut t = Terminal::new(3, 20, 500);
    let mut vt = Vt::new();
    for i in 1..=12 {
        vt.feed(&mut t, format!("line{i}\r\n").as_bytes());
    }
    assert!(t.grid.scrollback.len() > 3, "content retired into scrollback");
    assert_eq!(selected_text(&t, sel((0, 0), (0, 4))), "line1");
}

mod gestures {
    use super::term;
    use alef_term::selection::{logical_line, url_at, word_at, Span};

    #[test]
    fn double_click_takes_a_word() {
        let t = term(3, 40, "hello wonderful world");
        assert_eq!(word_at(&t, 0, 8), Some(Span { line: 0, start: 6, end: 15 }));
        assert_eq!(word_at(&t, 0, 0), Some(Span { line: 0, start: 0, end: 5 }));
        assert_eq!(word_at(&t, 0, 5), None, "a blank selects nothing");
        assert_eq!(word_at(&t, 0, 30), None);
    }

    #[test]
    fn a_word_stops_at_shell_punctuation_but_keeps_paths() {
        let t = term(3, 40, "ls (src/main.rs) \"x\"");
        assert_eq!(word_at(&t, 0, 6), Some(Span { line: 0, start: 4, end: 15 }));
        assert_eq!(word_at(&t, 0, 18), Some(Span { line: 0, start: 18, end: 19 }));
    }

    #[test]
    fn arabic_words_are_words_too() {
        let t = term(3, 40, "قال مرحبا بالعالم");
        let w = word_at(&t, 0, 5).unwrap();
        assert_eq!((w.start, w.end), (4, 9));
    }

    #[test]
    fn triple_click_takes_the_logical_line_across_soft_wraps() {
        let t = term(6, 10, "0123456789abcdefghij_and\r\nnext");
        assert_eq!(logical_line(&t, 0), (0, 2));
        assert_eq!(logical_line(&t, 1), (0, 2));
        assert_eq!(logical_line(&t, 2), (0, 2));
        assert_eq!(logical_line(&t, 3), (3, 3));
    }

    #[test]
    fn bare_urls_are_found_and_trailing_punctuation_dropped() {
        let t = term(3, 60, "see https://example.com/a/b?q=1. and (http://x.org/p_(1)) now");
        let (span, url) = url_at(&t, 0, 10).unwrap();
        assert_eq!(url, "https://example.com/a/b?q=1");
        assert_eq!((span.start, span.end), (4, 31));
        let (_, url) = url_at(&t, 0, 40).unwrap();
        assert_eq!(url, "http://x.org/p_(1)", "a bracket the URL opened is kept");
        assert!(url_at(&t, 0, 1).is_none(), "plain words are not links");
        assert!(url_at(&t, 0, 32).is_none(), "the dropped full stop is not part of the link");
    }

    #[test]
    fn a_url_broken_by_the_margin_is_followed_across_rows() {
        let t = term(4, 20, "go to https://example.com/some/long/path/here ok");
        // "go to https://exampl" | "e.com/some/long/path" | "/here ok"
        let (span, url) = url_at(&t, 1, 3).unwrap();
        assert_eq!(url, "https://example.com/some/long/path/here");
        assert_eq!((span.line, span.start, span.end), (1, 0, 20));
        let (span, _) = url_at(&t, 2, 2).unwrap();
        assert_eq!((span.line, span.start, span.end), (2, 0, 5));
    }

    #[test]
    fn osc8_links_win_over_the_text() {
        let t = term(3, 40, "\x1b]8;;https://example.com/hidden\x1b\\click here\x1b]8;;\x1b\\ plain");
        let (span, url) = url_at(&t, 0, 3).unwrap();
        assert_eq!(url, "https://example.com/hidden");
        assert_eq!((span.start, span.end), (0, 10));
        assert!(url_at(&t, 0, 12).is_none());
    }
}

#[test]
fn links_only_open_web_and_mail_and_reveal_files() {
    use alef_term::selection::{link_target, LinkTarget};
    assert_eq!(link_target("https://example.com/a?b"), Some(LinkTarget::Open("https://example.com/a?b".into())));
    assert_eq!(link_target("mailto:a@example.com"), Some(LinkTarget::Open("mailto:a@example.com".into())));
    // A local file could be a script; it is shown in its folder, not run.
    assert_eq!(link_target("file:///tmp/My%20Dir/run.command"),
        Some(LinkTarget::Reveal("/tmp/My Dir/run.command".into())));
    assert_eq!(link_target("file://host/tmp/x#frag"), Some(LinkTarget::Reveal("/tmp/x".into())));
    for url in ["x-apple.systempreferences:com.apple.preference", "javascript:alert(1)",
                "ssh://host", "vscode://file/tmp/x", "/etc/passwd", "file://host"] {
        assert_eq!(link_target(url), None, "{url}");
    }
}

#[test]
fn lines_do_not_join_once_the_end_of_the_first_is_gone() {
    for erase in ["\x1b[H\x1b[2J", "\x1b[H\x1b[K"] {
        let t = term(4, 5, &format!("aaaaabb{erase}one\r\n\x1b[Ktwo"));
        assert_eq!(selected_text(&t, sel((0, 0), (1, 4))), "one\ntwo", "{erase:?}");
    }
}

#[test]
fn a_selection_follows_its_text_as_history_is_dropped() {
    let s = sel((5, 3), (8, 2));
    assert_eq!(s.follow(4), Some(sel((1, 3), (4, 2))));
    // Its first lines have gone: what is left starts at the first one kept.
    assert_eq!(s.follow(7), Some(sel((0, 0), (1, 2))));
    assert_eq!(s.follow(9), None);
}

#[test]
fn a_double_click_takes_a_whole_word_in_any_script() {
    let word = |text: &str, cell: usize| word_at(&term(2, 40, text), 0, cell).map(|w| (w.start, w.end));
    assert_eq!(word("漢字 x", 0), Some((0, 4)));
    assert_eq!(word("漢字 x", 3), Some((0, 4)), "on the second half of a character");
    assert_eq!(word("مرحبا، نعم", 1), Some((0, 5)));
    assert_eq!(word("«مرحبا»؟", 2), Some((1, 6)));
}

#[test]
fn arabic_punctuation_after_a_link_is_not_part_of_it() {
    for end in ["،", "؛", "؟", "»", "."] {
        let t = term(2, 60, &format!("انظر https://example.com/a{end} ثم"));
        assert_eq!(url_at(&t, 0, 8).unwrap().1, "https://example.com/a", "{end}");
    }
}

#[test]
fn a_selection_stays_on_its_text_through_output_and_a_new_height() {
    let shell = |history: usize| {
        let mut t = Terminal::new(8, 10, history);
        Vt::new().feed(&mut t, (0..20).map(|i| format!("line {i}\r\n")).collect::<String>().as_bytes());
        t
    };
    // With room in the history, and with it full.
    for history in [100, 10] {
        for change in [
            (&|t: &mut Terminal| t.resize(5, 10)) as &dyn Fn(&mut Terminal),
            &|t| t.resize(12, 10),
            &|t| Vt::new().feed(t, b"more\r\nand more\r\n"),
            &|t| Vt::new().feed(t, b"\x1b[3J"),
        ] {
            let mut t = shell(history);
            let line = t.grid.scrollback.len() + 2;
            let mut s = Some(sel((line, 0), (line, 9)));
            keep_selection(&mut t, &mut s, change);
            assert_eq!(selected_text(&t, s.expect("still there")), "line 15", "history of {history}");
        }
    }
}

#[test]
fn a_selection_is_dropped_when_its_text_is_somewhere_else() {
    let follows = |start: &str, change: &dyn Fn(&mut Terminal)| {
        let mut t = term(5, 10, "1\r\n2\r\n3\r\n4\r\n5");
        Vt::new().feed(&mut t, start.as_bytes());
        let mut s = Some(sel((1, 0), (1, 5)));
        keep_selection(&mut t, &mut s, change);
        s.is_some()
    };
    // The shell behind a full-screen program gave lines to the history.
    assert!(!follows("\x1b[?1049h", &|t| t.resize(3, 10)));
    assert!(follows("\x1b[?1049h", &|t| Vt::new().feed(t, b"more\r\n")));
    assert!(!follows("", &|t| t.resize(5, 8)), "another width");
    assert!(!follows("", &|t| Vt::new().feed(t, b"\x1b[?1049h")), "another screen");
    assert!(!follows("\r\n6", &|t| Vt::new().feed(t, b"\x1bc")), "a reset");
}

#[test]
fn a_reset_drops_the_selection_however_much_comes_after_it() {
    for (start, after) in [("one\r\ntwo", "\x1bcnew1\r\nnew2"), ("1\r\n2\r\n3\r\n4\r\n5\r\n6", "\x1bca\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng")] {
        let mut t = term(5, 10, start);
        let mut s = Some(sel((1, 0), (1, 5)));
        keep_selection(&mut t, &mut s, |t| Vt::new().feed(t, after.as_bytes()));
        assert_eq!(s, None, "{after:?}");
    }
}
