//! Changing the size of the window: nothing is lost, and what is pinned to a
//! line of text stays with it.

use alef_term::grid::Attrs;
use alef_term::term::{Terminal, Vt};

fn term(rows: usize, cols: usize, input: &str) -> Terminal {
    let mut t = Terminal::new(rows, cols, 100);
    feed(&mut t, input);
    t
}

fn feed(t: &mut Terminal, input: &str) {
    Vt::new().feed(t, input.as_bytes());
}

fn row(t: &Terminal, line: usize) -> String {
    let cells = &t.grid.line(line as isize).unwrap().cells;
    cells.iter().map(|c| c.ch).collect::<String>().trim_end().to_string()
}

/// Every line with text, scrollback first.
fn text(t: &Terminal) -> Vec<String> {
    (0..t.grid.total_lines()).map(|i| row(t, i)).filter(|s| !s.is_empty()).collect()
}

/// The text beside each prompt mark.
fn prompts(t: &mut Terminal) -> Vec<String> {
    let first = t.grid.scrolled - t.grid.scrollback.len() as u64;
    let lines: Vec<u64> = t.prompt_lines().iter().map(|&l| l as u64).collect();
    lines.into_iter().map(|l| row(t, (l - first) as usize)).collect()
}

const FIVE: &str = "1\r\n2\r\n3\r\n4\r\n5";

#[test]
fn a_taller_window_keeps_the_history_behind_a_full_screen_program() {
    let mut t = term(3, 10, FIVE);
    feed(&mut t, "\x1b[?1049h");
    t.resize(5, 10);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(text(&t), ["1", "2", "3", "4", "5"]);
}

#[test]
fn a_shorter_window_keeps_the_shell_behind_a_full_screen_program() {
    let mut t = term(5, 10, FIVE);
    feed(&mut t, "\x1b[?1049h");
    t.resize(3, 10);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(text(&t), ["1", "2", "3", "4", "5"]);
    assert_eq!(t.grid.screen.cursor.row, 2, "still on the last line");
}

#[test]
fn going_back_to_a_cursor_saved_below_the_new_bottom_is_safe() {
    for restore in ["\x1b8", "\x1b[u", "\x1b[?1048l"] {
        let mut t = term(10, 10, "\x1b[9;9H\x1b7\x1b[H");
        t.resize(3, 4);
        feed(&mut t, &format!("{restore}x"));
        assert!(t.grid.screen.cursor.row < 3 && t.grid.screen.cursor.col < 4, "{restore:?}");
    }
}

#[test]
fn prompt_marks_follow_their_lines() {
    let mut t = term(4, 10, "\x1b]133;A\x07one\r\n2\r\n3\r\n\x1b]133;A\x07two");
    for rows in [2, 6, 3, 1, 4] {
        t.resize(rows, 10);
        assert_eq!(prompts(&mut t), ["one", "two"], "{rows} rows");
    }

    let mut t = term(6, 10, "aaaaaaaaaaaaaaaaaaaa\r\n\x1b]133;A\x07one\r\n2");
    for cols in [5, 20, 7] {
        t.resize(6, cols);
        assert_eq!(prompts(&mut t), ["one"], "{cols} columns");
    }
}

#[test]
fn a_wide_character_ending_a_line_stays_whole() {
    let mut t = term(4, 10, "abc漢\r\nd");
    for cols in [8, 5, 4, 12] {
        t.resize(4, cols);
        for line in 0..t.grid.total_lines() {
            let cells = &t.grid.line(line as isize).unwrap().cells;
            for (i, c) in cells.iter().enumerate().filter(|(_, c)| c.attrs.contains(Attrs::WIDE_LEADING)) {
                let half = cells.get(i + 1).is_some_and(|c| c.attrs.contains(Attrs::WIDE_SPACER));
                assert!(half, "{} lost its second half at {cols} columns", c.ch);
            }
        }
    }
}

#[test]
fn tab_stops_set_by_a_program_survive() {
    let mut t = term(2, 20, "\x1b[3g\x1b[1;5H\x1bH");
    t.resize(2, 30);
    feed(&mut t, "\r\tx");
    assert_eq!(row(&t, 0), "    x");
}

#[test]
fn a_window_shortened_to_the_prompt_keeps_every_line_on_screen() {
    let mut t = term(6, 10, "1\r\n2\r\n3");
    t.resize(3, 10);
    assert!(t.grid.scrollback.is_empty(), "the blank rows below went, not the text above");
    assert_eq!(text(&t), ["1", "2", "3"]);
    assert_eq!(t.grid.screen.cursor.row, 2);
}
