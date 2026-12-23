//! What a session keeps as it runs for days: the text of its history and what
//! belongs to it, and nothing that has gone.
use alef_term::selection::{selected_text, Selection};
use alef_term::term::{Terminal, Vt};
use std::sync::Arc;

fn session(rows: usize, cols: usize, scrollback: usize) -> (Terminal, Vt) {
    let mut t = Terminal::new(rows, cols, scrollback);
    t.set_cell_px(8.0, 16.0);
    (t, Vt::new())
}

/// A sixel picture `w` by `h`, all one colour.
fn picture(w: usize, h: usize) -> String {
    format!("\x1bPq#1;2;80;20;20#1{}\x1b\\", format!("!{w}~-").repeat(h / 6))
}

#[test]
fn history_keeps_text_and_not_the_blanks_after_it() {
    let (mut t, mut vt) = session(2, 200, 100);
    vt.feed(&mut t, "hello\r\n\r\nمرحبا\r\n\x1b[44m  \x1b[0m\r\n\x1b[4m   \x1b[0m\r\n\r\n".as_bytes());
    let kept: Vec<usize> = t.grid.scrollback.iter().map(|r| r.cells.len()).collect();
    // Blanks with a background or an underline are visible, so they stay.
    assert_eq!(kept, [5, 0, 5, 2, 3]);
    assert!(t.grid.scrollback.iter().all(|r| r.cells.capacity() == r.cells.len()));
}

#[test]
fn blank_lines_in_history_are_still_copied() {
    let (mut t, mut vt) = session(2, 40, 100);
    vt.feed(&mut t, b"one\r\n\r\nthree\r\nfour\r\nfive\r\n");
    let all = Selection { start: (0, 0), end: (4, 39), block: false };
    assert_eq!(selected_text(&t, all), "one\n\nthree\nfour\nfive");
    // Starting past the end of a line takes nothing from it.
    let tail = Selection { start: (0, 20), end: (3, 39), block: false };
    assert_eq!(selected_text(&t, tail), "three\nfour");
}

#[test]
fn history_survives_resizing_and_coming_back_to_the_screen() {
    let (mut t, mut vt) = session(3, 40, 100);
    let text = "a long line that will wrap when narrow\r\nمرحبا بالعالم\r\n\r\nshort\r\nlast";
    vt.feed(&mut t, text.as_bytes());
    let read = |t: &Terminal| {
        let end = t.grid.total_lines() - 1;
        selected_text(t, Selection { start: (0, 0), end: (end, t.grid.cols - 1), block: false }).trim_end().to_string()
    };
    let before = read(&t);
    for (rows, cols) in [(3, 10), (8, 10), (2, 60), (12, 40), (3, 40)] {
        t.resize(rows, cols);
        assert_eq!(read(&t), before, "at {rows}x{cols}");
        assert!(t.grid.screen.rows.iter().all(|r| r.cells.len() == cols), "screen rows are full width");
        // And the screen can still be written anywhere.
        vt.feed(&mut t, format!("\x1b7\x1b[1;{cols}H\x1b8").as_bytes());
    }
}

#[test]
fn a_link_is_stored_once_however_long_its_text() {
    let (mut t, mut vt) = session(2, 80, 10);
    vt.feed(&mut t, b"\x1b]8;;https://example.com/a/long/path\x1b\\link text\x1b]8;;\x1b\\");
    let target = |i: usize| t.grid.screen.rows[0].cells[i].extra.as_ref().unwrap().link.clone().unwrap();
    assert!(Arc::ptr_eq(&target(0), &target(8)));
}

#[test]
fn pictures_go_when_their_line_leaves_history() {
    let (mut t, mut vt) = session(5, 40, 20);
    vt.feed(&mut t, picture(40, 48).as_bytes());
    vt.feed(&mut t, "x\r\n".repeat(20).as_bytes());
    assert_eq!(t.images.len(), 1, "still within reach");
    vt.feed(&mut t, "x\r\n".repeat(20).as_bytes());
    assert!(t.images.is_empty(), "no resize or redraw needed");
}

#[test]
fn pictures_are_bounded_by_size_and_the_newest_stays() {
    let (mut t, mut vt) = session(5, 40, 100_000);
    for _ in 0..12 {
        vt.feed(&mut t, picture(2400, 1800).as_bytes()); // 17 MB each
    }
    let bytes: usize = t.images.iter().map(|p| p.image.rgba.len()).sum();
    assert!(bytes <= 128 << 20, "{} MB kept", bytes >> 20);
    assert!(t.images.len() >= 5);
    assert!(t.images.last().unwrap().line > t.images[0].line);
}

#[test]
fn redrawing_a_picture_in_place_replaces_it() {
    let (mut t, mut vt) = session(20, 40, 100);
    for _ in 0..30 {
        vt.feed(&mut t, format!("\x1b[H{}", picture(40, 48)).as_bytes());
    }
    assert_eq!(t.images.len(), 1);
}

#[test]
fn clearing_the_screen_and_leaving_a_program_take_their_pictures_along() {
    let (mut t, mut vt) = session(20, 40, 100);
    vt.feed(&mut t, picture(40, 48).as_bytes());
    vt.feed(&mut t, format!("\x1b[?1049h{}", picture(40, 48)).as_bytes());
    assert_eq!(t.images.len(), 2);
    vt.feed(&mut t, b"\x1b[?1049l");
    assert_eq!(t.images.iter().map(|p| p.on_alt).collect::<Vec<_>>(), [false]);
    vt.feed(&mut t, b"\x1b[H\x1b[2J");
    assert!(t.images.is_empty());
}
