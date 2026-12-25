//! The pointer: selecting, following links, and reporting to programs.

use super::{Hit, Pane, Request};
use crate::selection::{logical_line, selected_text, url_at, word_at, Selection};
use crate::shortcuts::PLATFORM;
use crate::term::Modes;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase};

/// Clicks closer together than this on the same cell count as one gesture.
const MULTI_CLICK: std::time::Duration = std::time::Duration::from_millis(500);

/// Follow a link as [`link_target`] allows; false when it is refused.
fn open_url(url: &str) -> bool {
    use crate::selection::{link_target, LinkTarget};
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(target_os = "macos"))]
    let cmd = "xdg-open";
    let mut command = std::process::Command::new(cmd);
    match link_target(url) {
        Some(LinkTarget::Open(url)) => command.arg(url),
        #[cfg(target_os = "macos")]
        Some(LinkTarget::Reveal(path)) => command.arg("-R").arg(path),
        #[cfg(not(target_os = "macos"))]
        Some(LinkTarget::Reveal(path)) => {
            let folder = if path.is_dir() { path.as_path() } else { path.parent().unwrap_or(&path) };
            command.arg(folder.to_path_buf())
        }
        None => return false,
    };
    if let Err(e) = crate::notify::run_detached(&mut command) {
        log::warn!("could not open {url}: {e}");
    }
    true
}

impl Pane {
    /// A button pressed or released: on a tab, for the program, or to select.
    pub(super) fn mouse_button(&mut self, state: ElementState, button: MouseButton) {
        if state == ElementState::Pressed {
            // The release of an earlier click on a link may have gone elsewhere.
            self.link_click = false;
        }
        if self.commands.is_some() || self.picker.is_some() {
            if state == ElementState::Released {
                self.end_drag();
            }
            return;
        }
        // A drag that ends over the tab bar still has to end.
        let ends_drag = state == ElementState::Released && self.mouse_held.is_some();
        if let Some(index) = self.tab_at(self.pointer).filter(|_| !ends_drag) {
            if state == ElementState::Pressed && button == MouseButton::Left {
                self.request = Some(Request::ShowTab(index));
            }
            return;
        }
        // Output may have moved the text since the pointer last did.
        self.mouse_at = self.hit_test(self.pointer);
        // Cmd-click (Ctrl-click on Linux) follows a link even while a
        // program such as tmux has the mouse; mouse reports cannot
        // carry Cmd anyway.
        if button == MouseButton::Left {
            if state == ElementState::Pressed && PLATFORM.link(self.modifiers) {
                if let Some((_, url)) = url_at(&self.term, self.mouse_at.line, self.mouse_at.cell) {
                    if !open_url(&url) {
                        self.notify("Link not opened: only web, mail and file links are followed");
                    }
                    self.link_click = true;
                    return;
                }
            } else if state == ElementState::Released && std::mem::take(&mut self.link_click) {
                return;
            }
        }
        let bypass = self.mouse_bypass || self.modifiers.shift_key();
        self.mouse_bypass = state == ElementState::Pressed && bypass;
        let at = self.mouse_at;
        let btn = match button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            _ => return,
        };
        if state == ElementState::Pressed {
            self.mouse_held = Some(btn);
        } else {
            self.mouse_held = None;
        }
        if self.mouse_grabbed() && !bypass {
            self.mouse_report(btn, state == ElementState::Pressed, at.row, at.cell);
            return;
        }
        match (button, state) {
            (MouseButton::Left, ElementState::Pressed) => {
                let now = std::time::Instant::now();
                self.clicks = match self.last_click {
                    Some((t, h)) if h == at && now.duration_since(t) < MULTI_CLICK => (self.clicks % 3) + 1,
                    _ => 1,
                };
                self.last_click = Some((now, at));
                let block = self.modifiers.alt_key();
                self.selection = match self.clicks {
                    // A word; a blank cell selects nothing.
                    2 => word_at(&self.term, at.line, at.cell).map(|w| Selection {
                        start: (w.line, w.start),
                        end: (w.line, w.end - 1),
                        block: false,
                    }),
                    // The whole logical line, soft wraps included.
                    3 => {
                        let (first, last) = logical_line(&self.term, at.line);
                        Some(Selection {
                            start: (first, 0),
                            end: (last, self.term.grid.cols.saturating_sub(1)),
                            block: false,
                        })
                    }
                    _ => Some(Selection { start: (at.line, at.cell), end: (at.line, at.cell), block }),
                };
                self.selecting = self.clicks == 1;
                self.needs_redraw = true;
            }
            (MouseButton::Left, ElementState::Released) => {
                self.selecting = false;
                let t = self.selection.map(|s| selected_text(&self.term, s)).unwrap_or_default();
                #[cfg(all(unix, not(target_os = "macos")))]
                if !t.is_empty() {
                    if let Some(cb) = &mut self.clipboard {
                        let _ = crate::clipboard::set_primary(cb, t.clone());
                    }
                }
                if self.cfg.copy_on_select && !t.is_empty() {
                    self.copy(t);
                }
            }
            (MouseButton::Middle, ElementState::Pressed) => {
                self.paste_primary();
            }
            _ => {}
        }
    }

    /// Forget a button held down: its release will not be seen here.
    pub(super) fn end_drag(&mut self) {
        self.selecting = false;
        self.mouse_held = None;
        self.link_click = false;
    }

    /// The pointer moved, possibly dragging a selection.
    pub(super) fn mouse_moved(&mut self, position: PhysicalPosition<f64>) {
        self.pointer = position;
        if self.commands.is_some() || self.picker.is_some() { return; }
        let hit = self.hit_test(position);
        if hit != self.mouse_at {
            self.mouse_at = hit;
            self.update_hover();
            if self.mouse_grabbed() && !self.mouse_bypass && !self.modifiers.shift_key() {
                // Viewport row, not absolute line.
                self.motion_report(hit.row, hit.cell);
                return;
            }
            if self.selecting {
                // Output may have carried off all that was selected so far.
                let here = (hit.line, hit.cell);
                let start = self.selection.unwrap_or(Selection { start: here, end: here, block: self.modifiers.alt_key() });
                self.selection = Some(Selection { end: here, ..start });
                self.needs_redraw = true;
            }
        }
    }

    /// The wheel or a trackpad: for the program, or our own scrollback.
    pub(super) fn mouse_wheel(&mut self, delta: MouseScrollDelta, phase: TouchPhase) {
        if self.commands.is_some() || self.picker.is_some() { return; }
        // A gesture starting fresh must not inherit a stale remainder.
        if phase == TouchPhase::Started {
            self.wheel_remainder = 0.0;
        }
        let grabbed = self.mouse_grabbed();
        // The multiplier is a convenience for discrete wheel notches.
        // It must not apply to a trackpad's continuous deltas, nor when
        // the movement is being reported to an application — inflating
        // a report tells the program the user scrolled further than
        // they did.
        let raw = crate::scroll::wheel_to_lines(
            match delta {
                MouseScrollDelta::LineDelta(_, y) => crate::scroll::WheelDelta::Lines(y),
                MouseScrollDelta::PixelDelta(p) => {
                    crate::scroll::WheelDelta::Pixels(p.y as f32)
                }
            },
            self.fonts.cell_h,
            self.cfg.wheel,
            grabbed,
        );
        if raw == 0.0 {
            return;
        }
        // Carry sub-line movement across events, discarding the
        // remainder on a direction change so a stale opposite-sign
        // residue cannot swallow the first notch of the new direction.
        if raw.signum() != self.wheel_remainder.signum() {
            self.wheel_remainder = 0.0;
        }
        self.wheel_remainder += raw;

        if self.modifiers.shift_key() {
            // Shift is the escape hatch: never report, always scroll
            // our own history. Consume the remainder wholesale, since
            // the scroller carries fractions itself.
            let lines = std::mem::take(&mut self.wheel_remainder);
            self.scroll_wheel(lines);
            return;
        }

        // Whole lines only from here; the fraction stays banked.
        let lines = self.wheel_remainder.trunc();
        if lines == 0.0 {
            return;
        }
        self.wheel_remainder -= lines;
        let ticks = (lines.abs() as usize).clamp(1, 32);

        if grabbed {
            let button = if lines > 0.0 {
                crate::mouse::BTN_WHEEL_UP
            } else {
                crate::mouse::BTN_WHEEL_DOWN
            };
            let at = self.mouse_at;
            // One report per line, which is how applications see wheel
            // acceleration. The wheel is press-only.
            for _ in 0..ticks {
                self.mouse_report(button, true, at.row, at.cell);
            }
            return;
        }

        if self.term.grid.in_alt() {
            // A full-screen program with no mouse grab: offer cursor
            // keys, which is how `less` and `man` scroll.
            if self.cfg.alternate_scroll && self.term.modes.contains(Modes::ALT_SCROLL) {
                // Honour DECCKM: an application that put the keypad in
                // application mode expects SS3, not CSI.
                let app = self.term.modes.contains(Modes::APP_CURSOR);
                let seq: &[u8] = match (lines > 0.0, app) {
                    (true, true) => b"\x1bOA",
                    (true, false) => b"\x1b[A",
                    (false, true) => b"\x1bOB",
                    (false, false) => b"\x1b[B",
                };
                let mut buf = Vec::with_capacity(ticks * 3);
                for _ in 0..ticks {
                    buf.extend_from_slice(seq);
                }
                self.write_pty(&buf);
            }
            return;
        }

        self.scroll_wheel(lines);
    }

    /// Where a pixel position lands, in both coordinate spaces.
    ///
    /// The two must not be confused. Selection needs the **absolute line**, so
    /// it stays on its text as the view scrolls. Mouse reports need the
    /// **viewport row**, because that is the only thing the application knows
    /// about — it has no idea our scrollback exists.
    pub(super) fn hit_test(&self, pos: PhysicalPosition<f64>) -> Hit {
        let (cw, ch) = self.cell_size();
        let (px, py) = (self.renderer.pad_x, self.renderer.pad_y + self.tab_bar_height());
        let row = (((pos.y as f32 - py) / ch).floor().max(0.0) as usize)
            .min(self.term.grid.rows.saturating_sub(1));
        let last = self.term.grid.cols.saturating_sub(1);
        let x = (pos.x as f32 - px).max(0.0);
        let cell = match self.renderer.row_layout(row) {
            Some(l) => l.cell_at(l.column_at(x, cw).min(last)),
            None => ((x / cw) as usize).min(last),
        };
        Hit {
            row,
            line: (self.term.grid.viewport_top() + row as isize).max(0) as usize,
            cell,
        }
    }

    /// Underline the link under the pointer while Cmd (Ctrl on Linux) is held.
    pub(super) fn update_hover(&mut self) {
        let at = self.mouse_at;
        let link = if PLATFORM.link(self.modifiers) && !self.mouse_grabbed() {
            url_at(&self.term, at.line, at.cell)
        } else {
            None
        };
        if link.as_ref().map(|l| l.0) != self.hover_link.as_ref().map(|l| l.0) {
            self.needs_redraw = true;
        }
        self.hover_link = link;
    }

    /// True when an application has asked to receive mouse events.
    #[inline]
    pub(super) fn mouse_grabbed(&self) -> bool {
        self.term
            .modes
            .intersects(Modes::MOUSE_CLICK | Modes::MOUSE_DRAG | Modes::MOUSE_MOTION)
    }

    pub(super) fn mouse_report(&mut self, button: u8, pressed: bool, row: usize, col: usize) {
        if !self.mouse_grabbed() {
            return;
        }
        // Never report a position inside the scrollback: the application knows
        // nothing about our history and would act on the wrong cell.
        if self.term.grid.view_offset != 0 {
            return;
        }
        let Some(seq) = crate::mouse::encode(
            button,
            pressed,
            row,
            col,
            self.modifiers,
            self.term.modes.contains(Modes::MOUSE_SGR),
        ) else {
            return;
        };
        self.write_pty(&seq);
    }

    /// Report pointer motion, for the drag (1002) and any-motion (1003) modes.
    ///
    /// These were previously accepted as modes but never honoured, so an
    /// application that asked for them saw a dead mouse.
    pub(super) fn motion_report(&mut self, row: usize, cell: usize) {
        use crate::mouse::{BTN_NONE, MOTION};
        let dragging = self.mouse_held.is_some();
        if self.term.modes.contains(Modes::MOUSE_MOTION) {
            let b = self.mouse_held.unwrap_or(BTN_NONE);
            self.mouse_report(MOTION + b, true, row, cell);
        } else if dragging && self.term.modes.contains(Modes::MOUSE_DRAG) {
            // 1002 reports motion only while a button is down.
            let b = self.mouse_held.unwrap_or(BTN_NONE);
            self.mouse_report(MOTION + b, true, row, cell);
        }
    }
}
