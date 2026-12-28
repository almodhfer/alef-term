//! End-to-end: run a real shell on a PTY and check its output reaches the grid.

use alef_term::grid::Attrs;
use alef_term::pty::{Pty, PtyEvent};
use alef_term::term::{Terminal, Vt};
use std::time::{Duration, Instant};

fn row_text(t: &Terminal, r: usize) -> String {
    t.grid.screen.rows[r]
        .cells
        .iter()
        .filter(|c| !c.attrs.contains(Attrs::WIDE_SPACER))
        .map(|c| {
            let mut s = String::new();
            s.push(c.ch);
            for m in c.marks() {
                s.push(*m);
            }
            s
        })
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn screen(t: &Terminal) -> String {
    (0..t.grid.rows).map(|r| row_text(t, r)).collect::<Vec<_>>().join("\n")
}

/// Pump the PTY into the terminal until `pred` holds or we run out of time.
fn pump_until(
    pty: &Pty,
    term: &mut Terminal,
    vt: &mut Vt,
    timeout: Duration,
    pred: impl Fn(&Terminal) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match pty.rx.recv_timeout(Duration::from_millis(100)) {
            Ok(PtyEvent::Output(b)) => vt.feed(term, &b),
            Ok(PtyEvent::Exited) => {}
            Err(_) => {}
        }
        if pred(term) {
            return true;
        }
    }
    false
}

#[test]
fn shell_output_reaches_the_grid() {
    let mut term = Terminal::new(10, 60, 100);
    let mut vt = Vt::new();
    let mut pty = Pty::spawn(Some("/bin/sh"), 10, 60, 8, 16, None, || {}).expect("spawn pty");

    pty.write(b"printf 'hello-from-shell\\n'\n");
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(10), |t| {
        screen(t).contains("hello-from-shell")
    });
    assert!(ok, "shell output never arrived; screen was:\n{}", screen(&term));
    pty.kill();
}

#[test]
fn arabic_survives_the_round_trip_through_the_pty() {
    // The bytes the shell echoes must land in the grid as the same codepoints,
    // one cell per letter, with diacritics attached rather than spread out.
    let mut term = Terminal::new(10, 60, 100);
    let mut vt = Vt::new();
    let mut pty = Pty::spawn(Some("/bin/sh"), 10, 60, 8, 16, None, || {}).expect("spawn pty");

    pty.write("printf 'مرحبا بالعالم\\n'\n".as_bytes());
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(10), |t| {
        screen(t).contains("مرحبا بالعالم")
    });
    assert!(ok, "Arabic never arrived; screen was:\n{}", screen(&term));

    let line = (0..10).map(|r| row_text(&term, r)).find(|l| l.contains("مرحبا بالعالم")).unwrap();
    assert!(line.chars().any(|c| c == 'م'));
    pty.kill();
}

#[test]
fn resize_is_reported_to_the_child() {
    let mut term = Terminal::new(10, 60, 100);
    let mut vt = Vt::new();
    let mut pty = Pty::spawn(Some("/bin/sh"), 10, 60, 8, 16, None, || {}).expect("spawn pty");

    pty.resize(24, 97, 8, 16);
    // stty reads the window size straight from the tty.
    pty.write(b"stty size\n");
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(10), |t| {
        screen(t).contains("24 97")
    });
    assert!(ok, "child never saw the new size; screen was:\n{}", screen(&term));
    pty.kill();
}

/// Editors that predate shaping terminals write Arabic out as presentation
/// forms. Check a real editor's output arrives as ordinary Arabic letters, so
/// the shaper has something it can actually join.
#[test]
fn editor_pre_shaped_arabic_arrives_as_base_letters() {
    let Some(nvim) = ["/opt/homebrew/bin/nvim", "/usr/local/bin/nvim", "/usr/bin/vim"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
    else {
        eprintln!("no vim/nvim available; skipping");
        return;
    };

    let dir = std::env::temp_dir().join("alef-term-test");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("ar.txt");
    std::fs::write(&file, concat!(
        "مرحبا بالعالم\n",
        "إنشاء الرئيسية المؤشرات أفضل آفاق README مكتمل\n",
    )).unwrap();

    let mut term = Terminal::new(24, 80, 100);
    let mut vt = Vt::new();
    let mut pty = Pty::spawn(Some("/bin/sh"), 24, 80, 8, 16, None, || {}).expect("spawn pty");
    // Open the file by its short name: a long temporary path makes vim's
    // "file read" message overflow the last line, and it then waits at a
    // "Press ENTER" prompt instead of drawing the buffer.
    pty.write(format!("cd '{}' && {nvim} -u NONE ar.txt\n", dir.display()).as_bytes());

    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(20), |t| {
        t.grid.in_alt() && screen(t).contains("مكتمل")
    });
    pty.write(b"\x1b:q!\n");
    pty.kill();

    assert!(ok, "editor output never arrived as base letters; screen was:\n{}", screen(&term));
    for word in ["مرحبا", "إنشاء", "الرئيسية", "المؤشرات", "أفضل", "آفاق", "README"] {
        assert!(screen(&term).contains(word), "{word} was corrupted in editor output:\n{}", screen(&term));
    }
    // And explicitly: no Arabic Presentation Forms survived into the grid.
    let has_forms = screen(&term)
        .chars()
        .any(|c| matches!(c as u32, 0xFB50..=0xFDFF | 0xFE70..=0xFEFF));
    assert!(!has_forms, "presentation forms reached the grid:\n{}", screen(&term));
}

/// Type a string the way the app does: through the key encoder, one key at a
/// time, then Enter.
fn type_line(pty: &mut Pty, s: &str) {
    use alef_term::keys::{encode, KeyContext};
    use winit::keyboard::{Key, ModifiersState, NamedKey, SmolStr};
    let k = KeyContext::default();
    for c in s.chars() {
        let key = Key::Character(SmolStr::new(c.to_string()));
        let bytes = encode(&key, Some(&c.to_string()), ModifiersState::empty(), k)
            .expect("every printable key encodes");
        pty.write(&bytes);
    }
    let enter = encode(&Key::Named(NamedKey::Enter), None, ModifiersState::empty(), k).unwrap();
    pty.write(&enter);
}

#[test]
fn typing_through_the_key_encoder_drives_a_real_shell() {
    let mut term = Terminal::new(10, 60, 100);
    let mut vt = Vt::new();
    let mut pty = Pty::spawn(Some("/bin/sh"), 10, 60, 8, 16, None, || {}).expect("spawn pty");

    type_line(&mut pty, "printf 'typed-ok\\n'");
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(10), |t| {
        screen(t).contains("typed-ok")
    });
    assert!(ok, "typed command never ran; screen was:\n{}", screen(&term));
    pty.kill();
}

#[test]
fn typing_arabic_reaches_the_shell_and_comes_back() {
    // The full round trip: key encoder -> PTY -> shell -> VT -> grid, with no
    // special handling for Arabic anywhere along it.
    let mut term = Terminal::new(10, 60, 100);
    let mut vt = Vt::new();
    let mut pty = Pty::spawn(Some("/bin/sh"), 10, 60, 8, 16, None, || {}).expect("spawn pty");

    type_line(&mut pty, "printf 'مرحبا\\n'");
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(10), |t| {
        screen(t).matches("مرحبا").count() >= 2 // once echoed, once printed
    });
    assert!(ok, "Arabic typing did not round-trip; screen was:\n{}", screen(&term));
    pty.kill();
}

#[test]
fn ctrl_c_interrupts_a_running_command() {
    use alef_term::keys::{encode, KeyContext};
    use winit::keyboard::{Key, ModifiersState, SmolStr};

    let mut term = Terminal::new(10, 60, 100);
    let mut vt = Vt::new();
    let mut pty = Pty::spawn(Some("/bin/sh"), 10, 60, 8, 16, None, || {}).expect("spawn pty");

    pty.write(b"sleep 30\n");
    std::thread::sleep(Duration::from_millis(500));

    let ctrl_c = encode(
        &Key::Character(SmolStr::new("c")),
        Some("c"),
        ModifiersState::CONTROL,
        KeyContext::default(),
    )
    .unwrap();
    assert_eq!(ctrl_c, b"\x03", "Ctrl+C must encode to ETX for the line discipline");
    pty.write(&ctrl_c);

    // Queue a command behind it. The shell only reads this once the foreground
    // sleep is gone, so seeing it well inside the 30s sleep is exactly the
    // proof that the interrupt landed — and it does not depend on how a
    // particular shell treats the rest of a command list after SIGINT.
    pty.write(b"printf 'PROMPT-BACK\n'\n");
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(5), |t| {
        screen(t).contains("PROMPT-BACK")
    });
    assert!(
        ok,
        "shell still blocked on sleep 5s after Ctrl+C; screen was:\n{}",
        screen(&term)
    );
    pty.kill();
}

#[test]
fn osc_133_prompt_and_mixed_input_round_trip_through_pty() {
    use alef_term::font::Fonts;
    use alef_term::layout::Layouter;
    use alef_term::term::BidiMode;

    let mut term = Terminal::new(10, 80, 100);
    let mut vt = Vt::new();
    let mut pty = Pty::spawn(Some("/bin/sh"), 10, 80, 8, 16, None, || {}).expect("spawn pty");

    let ready = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(5), |t| {
        let s = screen(t);
        s.contains('$') || s.contains('#')
    });
    assert!(ready, "shell prompt never appeared; screen was:\n{}", screen(&term));

    let cmd = "printf '\\033]133;A\\007(base) user@host ~ %% \\033]133;B\\007بسم الله الرحمن الرحيم my name is Abdulrahman\\n'\n";
    pty.write(cmd.as_bytes());
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(10), |t| {
        (0..t.grid.rows).any(|r| {
            let s = row_text(t, r);
            s.contains("(base) user@host ~ % ") && s.contains("my name is Abdulrahman") && s.contains("بسم الله")
        })
    });
    pty.kill();
    assert!(ok, "OSC 133 line never arrived; screen was:\n{}", screen(&term));

    let r = (0..term.grid.rows)
        .find(|&r| {
            let s = row_text(&term, r);
            s.contains("(base) user@host ~ % ") && s.contains("بسم الله")
        })
        .expect("OSC 133 output row not found");
    let row = &term.grid.screen.rows[r];
    let prompt_len = "(base) user@host ~ % ".chars().count();
    for (c, cell) in row.cells.iter().enumerate().take(prompt_len) {
        assert!(cell.attrs.contains(Attrs::PROMPT), "prompt cell {c} missing PROMPT");
    }
    for (c, cell) in row.cells.iter().enumerate().skip(prompt_len).take(10) {
        assert!(!cell.attrs.contains(Attrs::PROMPT), "input cell {c} should not have PROMPT");
    }

    let mut fonts = Fonts::new(16.0, None).unwrap();
    for mode in [BidiMode::Auto, BidiMode::ForceRtl] {
        let layout = Layouter::new().layout_row(row, 80, &mut fonts, mode, true);
        let vis: String = (0..80).map(|c| row.cells[layout.cell_at(c)].ch).collect::<String>().trim_end().to_string();
        assert!(vis.starts_with("(base) user@host ~ % "), "{mode:?}: {vis:?}");
        let rest = &vis["(base) user@host ~ % ".len()..];
        assert!(rest.starts_with("my name is Abdulrahman "), "{mode:?}: {rest:?}");
    }
}

#[test]
fn zsh_prompt_keeps_attrs_after_sigwinch_and_ctrl_l() {
    use alef_term::font::Fonts;
    use alef_term::layout::Layouter;
    use alef_term::term::BidiMode;
    use std::path::Path;

    if !Path::new("/bin/zsh").exists() {
        eprintln!("no /bin/zsh available; skipping");
        return;
    }

    let zdotdir = std::env::temp_dir().join(format!("alef-zsh-wave2-{}", std::process::id()));
    std::fs::create_dir_all(&zdotdir).unwrap();
    let zshrc = concat!(
        "_alef_precmd()  { printf '\\e]133;D;%s\\e\\\\\\e]133;A\\e\\\\' \"$?\"; }\n",
        "_alef_preexec() { printf '\\e]133;C\\e\\\\'; }\n",
        "autoload -Uz add-zsh-hook\n",
        "add-zsh-hook precmd  _alef_precmd\n",
        "add-zsh-hook preexec _alef_preexec\n",
        "PROMPT='(base) user@host ~ %% '\n",
        "PROMPT+=$'%{\\e]133;B\\e\\\\%}'\n",
    );
    std::fs::write(zdotdir.join(".zshrc"), zshrc).unwrap();

    let mut term = Terminal::new(12, 80, 100);
    let mut vt = Vt::new();
    let mut pty = Pty::spawn(Some("/bin/sh"), 12, 80, 8, 16, None, || {}).expect("spawn pty");
    pty.write(
        format!(
            "exec env ZDOTDIR='{}' TERM=xterm-256color /bin/zsh -i\n",
            zdotdir.display()
        )
        .as_bytes(),
    );

    let prompt = "(base) user@host ~ % ";
    let prompt_len = prompt.chars().count();

    let got_prompt = |t: &Terminal| {
        (0..t.grid.rows).any(|r| {
            let s = row_text(t, r);
            s.starts_with(prompt.trim_end())
                && t.grid.screen.rows[r].cells[0].attrs.contains(Attrs::PROMPT)
        })
    };
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(10), got_prompt);
    assert!(ok, "initial zsh prompt never arrived:\n{}", screen(&term));

    // Trigger SIGWINCH via resize (width change triggers reflow too).
    term.resize(12, 72);
    pty.resize(12, 72, 8, 16);
    std::thread::sleep(Duration::from_millis(250));
    let _ = pump_until(&pty, &mut term, &mut vt, Duration::from_millis(400), |_| false);

    // Trigger Ctrl+L clear-and-redraw (ZLE emits CSI H CSI 2J + prompt + 133;B, no 133;A).
    pty.write(b"\x0c");
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(5), |t| {
        row_text(t, 0).starts_with(prompt.trim_end())
    });
    assert!(ok, "Ctrl+L prompt never appeared on row 0:\n{}", screen(&term));

    // Type mixed Arabic + English directly into ZLE without executing it.
    let typed = "بسم الله الرحمن الرحيم my name is Abdulrahman";
    pty.write(typed.as_bytes());
    let ok = pump_until(&pty, &mut term, &mut vt, Duration::from_secs(5), |t| {
        let s = row_text(t, 0);
        s.contains("بسم الله") && s.contains("Abdulrahman")
    });
    pty.kill();
    let _ = std::fs::remove_dir_all(&zdotdir);
    assert!(ok, "typed mixed text never echoed on row 0:\n{}", screen(&term));

    let row = &term.grid.screen.rows[0];
    for (c, cell) in row.cells.iter().enumerate().take(prompt_len) {
        assert!(
            cell.attrs.contains(Attrs::PROMPT),
            "prompt cell {c} ({:?}) lost PROMPT after SIGWINCH+Ctrl+L",
            cell.ch
        );
    }
    for (c, cell) in row.cells.iter().enumerate().skip(prompt_len).take(6) {
        assert!(
            !cell.attrs.contains(Attrs::PROMPT),
            "input cell {c} ({:?}) erroneously got PROMPT",
            cell.ch
        );
    }

    let mut fonts = Fonts::new(16.0, None).unwrap();
    for mode in [BidiMode::Auto, BidiMode::ForceRtl] {
        let layout = Layouter::new().layout_row(row, 72, &mut fonts, mode, true);
        let vis: String = (0..72)
            .map(|c| row.cells[layout.cell_at(c)].ch)
            .collect::<String>()
            .trim_end()
            .to_string();
        assert!(vis.starts_with(prompt), "{mode:?}: prompt reversed/lost: {vis:?}");
        let rest = &vis[prompt.len()..];
        assert!(
            rest.starts_with("my name is Abdulrahman "),
            "{mode:?}: English should sit left of Arabic: {rest:?}"
        );
    }
}
