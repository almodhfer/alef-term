//! Text going to the program: typing, pasting, and replies; and copying out.

use super::Pane;
use crate::term::Modes;

impl Pane {
    /// Put text on the clipboard and flash the edge to confirm; false when the
    /// clipboard refused it.
    pub(super) fn copy(&mut self, text: String) -> bool {
        if self.clipboard.as_mut().is_none_or(|cb| cb.set_text(text).is_err()) {
            return false;
        }
        if self.cfg.copy_flash {
            self.copied_at = Some(std::time::Instant::now());
            self.needs_redraw = true;
        }
        true
    }

    /// Write bytes the terminal generates on the application's behalf — mouse
    /// reports, focus notifications. These must not disturb the view: reporting
    /// a wheel tick that the application is about to act on should not also
    /// yank the screen to the bottom.
    pub(super) fn write_pty(&mut self, bytes: &[u8]) {
        if let Some(p) = &mut self.pty {
            p.write(bytes);
        }
    }

    /// Write bytes the user typed. Typing returns to the live screen, as every
    /// terminal does.
    pub(super) fn send(&mut self, bytes: &[u8]) {
        self.write_pty(bytes);
        if !self.scroll.at_bottom() {
            self.scroll.snap_to_bottom();
            self.term.grid.view_offset = 0;
            self.renderer.scroll_frac = 0.0;
            self.needs_redraw = true;
        }
    }

    /// Middle-click paste: the primary selection on X11 and Wayland, the
    /// clipboard on macOS, which has no primary selection.
    pub(super) fn paste_primary(&mut self) {
        #[cfg(target_os = "macos")]
        self.paste_clipboard();
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let Some(clipboard) = &mut self.clipboard else { return };
            match crate::clipboard::primary_text(clipboard) {
                Ok(Some(text)) => self.paste(&text),
                Ok(None) => {}
                Err(error) => log::warn!("primary selection paste failed: {error:#}"),
            }
        }
    }

    pub(super) fn paste_clipboard(&mut self) {
        let allow_paths = self.commands.is_none() && self.picker.is_none() && self.search.is_none();
        let Some(clipboard) = &mut self.clipboard else {
            self.notify("Clipboard is unavailable");
            return;
        };
        match crate::clipboard::paste_text(clipboard, allow_paths) {
            Ok(Some(text)) => self.paste(&text),
            Ok(None) => self.notify(if allow_paths {
                "No text, files, or image is available on the clipboard"
            } else {
                "No text is available on the clipboard"
            }),
            Err(error) => {
                log::warn!("clipboard paste failed: {error:#}");
                self.notify(error.to_string());
            }
        }
    }

    pub(super) fn paste(&mut self, text: &str) {
        if let Some(commands) = &mut self.commands {
            commands.push(text);
            self.needs_redraw = true;
        } else if let Some(picker) = &mut self.picker {
            picker.push(&text.chars().filter(|c| !c.is_control()).collect::<String>());
            self.picker_preview();
        } else if let Some(search) = &mut self.search {
            search.query.extend(text.chars().filter(|c| !c.is_control()));
            self.search_run(true);
        } else {
            let bytes = crate::input::paste_bytes(text, self.term.modes.contains(Modes::BRACKETED_PASTE));
            if !bytes.is_empty() { self.send(&bytes); }
        }
    }
}
