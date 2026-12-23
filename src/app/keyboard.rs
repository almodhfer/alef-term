//! Keys: what each press does, and what shortcuts and menu actions run.

use super::{Pane, Request};
use crate::commands::{Action, CommandPalette};
use crate::selection::{selected_text, Selection};
use crate::shortcuts::{Platform, Shortcut, PLATFORM};
use crate::term::{BidiMode, Modes};
use winit::event::ElementState;
use winit::keyboard::{Key, NamedKey};

/// The key a chord was pressed on, for matching shortcuts. macOS reports
/// Command chords this way already, Shift aside; X11 and Wayland report what
/// the modifiers produce (Ctrl+Shift+1 is `!`), so ask for the bare key.
fn unmodified_key(event: &winit::event::KeyEvent) -> Key {
    #[cfg(target_os = "macos")]
    return event.logical_key.clone();
    #[cfg(not(target_os = "macos"))]
    {
        use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
        event.key_without_modifiers()
    }
}

impl Pane {
    /// A key press, offered to whatever has the keyboard: an open overlay, the
    /// shortcuts, our own scrollback, and then the program.
    pub(super) fn key_event(&mut self, event: winit::event::KeyEvent) {
        if event.state != ElementState::Pressed {
            return;
        }
        self.blink_reset();
        let key = if PLATFORM.chord(self.modifiers) {
            crate::input::command_key(&unmodified_key(&event), event.physical_key)
        } else { event.logical_key.clone() };
        if self.commands.is_some() && self.command_key(&key, event.text.as_deref()) { return; }
        if self.picker.is_some() && self.picker_key(&key, event.text.as_deref()) {
            return;
        }
        if self.search.is_some() && self.search_key(&key, event.text.as_deref()) {
            return;
        }
        if let Some(shortcut) = PLATFORM.shortcut(&key, self.modifiers) {
            if !PLATFORM.passes(shortcut, self.tabs.is_some()) {
                self.run_shortcut(shortcut);
                return;
            }
        }
        // Command chords never reach the program on macOS. On Linux a
        // Ctrl+Shift key that is not a shortcut still does, unless an
        // overlay has the keyboard.
        let overlay = self.commands.is_some() || self.picker.is_some() || self.search.is_some();
        if PLATFORM.command(self.modifiers) && (PLATFORM == Platform::Mac || overlay) {
            return;
        }
        // Shift + navigation keys drive our scrollback rather than
        // being sent on, matching xterm and every terminal since.
        if self.modifiers.shift_key() && !self.term.grid.in_alt() {
            let page = self.term.grid.rows.saturating_sub(1) as f32;
            let handled = match &event.logical_key {
                // Previous / next prompt, when the shell marks them.
                Key::Named(NamedKey::ArrowUp) => self.jump_prompt(-1),
                Key::Named(NamedKey::ArrowDown) => self.jump_prompt(1),
                Key::Named(NamedKey::PageUp) => {
                    self.scroll_by(page);
                    true
                }
                Key::Named(NamedKey::PageDown) => {
                    self.scroll_by(-page);
                    true
                }
                Key::Named(NamedKey::Home) => {
                    self.scroll_to(f32::MAX);
                    true
                }
                Key::Named(NamedKey::End) => {
                    self.scroll_to(0.0);
                    true
                }
                _ => false,
            };
            if handled {
                return;
            }
        }

        let text = event.text.as_deref();
        let key = if self.modifiers.control_key() {
            crate::input::control_key(&event.logical_key, event.physical_key)
        } else { event.logical_key.clone() };
        if let Some(bytes) = self.key_bytes(&key, text) {
            self.send(&bytes);
            if self.selection.take().is_some() {
                self.needs_redraw = true;
            }
        }
    }

    pub(super) fn key_bytes(&self, key: &Key, text: Option<&str>) -> Option<Vec<u8>> {
        crate::keys::encode(
            key,
            text,
            self.modifiers,
            crate::keys::KeyContext {
                app_cursor: self.term.modes.contains(Modes::APP_CURSOR),
                kitty_flags: self.term.kitty_flags(),
            },
        )
    }

    pub(super) fn run_shortcut(&mut self, shortcut: Shortcut) {
        match shortcut {
            Shortcut::Do(action) => self.perform_action(action),
            Shortcut::Palette => self.command_open(),
            Shortcut::CycleDirection => self.perform_action(match self.term.bidi_mode {
                BidiMode::Auto => Action::DirectionLtr,
                BidiMode::ForceLtr => Action::DirectionRtl,
                BidiMode::ForceRtl => Action::DirectionAuto,
            }),
            Shortcut::SelectTab(number) => {
                #[cfg(target_os = "macos")]
                if let (true, Some(window)) = (self.cfg.native_tabs, &self.window) {
                    use winit::platform::macos::WindowExtMacOS;
                    window.select_tab_at_index(if number == 9 { window.num_tabs().saturating_sub(1) } else { number - 1 });
                    return;
                }
                self.select_tab(number);
            }
            Shortcut::Close => self.request = Some(Request::Close),
            Shortcut::Quit => self.request = Some(Request::Quit),
        }
    }

    pub(super) fn perform_action(&mut self, action: Action) {
        match action {
            Action::NewTab => self.request = Some(Request::NewTab),
            Action::NextTab | Action::PreviousTab => {
                #[cfg(target_os = "macos")]
                if let (true, Some(window)) = (self.cfg.native_tabs, &self.window) {
                    use winit::platform::macos::WindowExtMacOS;
                    if action == Action::NextTab { window.select_next_tab(); }
                    else { window.select_previous_tab(); }
                    return;
                }
                self.step_tab(if action == Action::NextTab { 1 } else { -1 });
            }
            Action::NewWindow => self.request = Some(Request::NewWindow),
            Action::Search => self.search_open(),
            Action::Theme => self.picker_open(),
            Action::ArabicFonts => {
                self.picker_cancel();
                self.search = None;
                let mut commands = CommandPalette::default();
                commands.push("Arabic font");
                self.commands = Some(commands);
            }
            Action::ArabicFont(font) => self.request = Some(Request::SetArabicFont(font)),
            Action::Reload => self.request = Some(Request::Reload),
            Action::Copy => {
                let text = self.selection.map(|s| selected_text(&self.term, s)).unwrap_or_default();
                if !text.is_empty() && !self.copy(text) {
                    self.notify("Could not copy to the clipboard");
                }
            }
            Action::Paste => self.paste_clipboard(),
            Action::SelectAll => {
                let start = if self.term.grid.in_alt() { self.term.grid.scrollback.len() } else { 0 };
                let end = self.term.grid.scrollback.len() + self.term.grid.rows - 1;
                self.selection = Some(Selection { start: (start, 0), end: (end, self.term.grid.cols - 1), block: false });
            }
            Action::ClearHistory => {
                self.term.grid.scrollback.clear();
                self.selection = None;
                self.search = None;
                self.scroll_to(0.0);
                self.term.prune_images();
                self.epoch += 1;
                self.notify("Scrollback cleared");
            }
            Action::ZoomIn => self.set_font_size(self.cfg.font_size + 1.0),
            Action::ZoomOut => self.set_font_size(self.cfg.font_size - 1.0),
            Action::ZoomReset => self.set_font_size(self.base_font_size),
            Action::DirectionAuto | Action::DirectionLtr | Action::DirectionRtl => {
                let (mode, label) = match action {
                    Action::DirectionAuto => (BidiMode::Auto, "Text direction: automatic"),
                    Action::DirectionLtr => (BidiMode::ForceLtr, "Text direction: left to right"),
                    _ => (BidiMode::ForceRtl, "Text direction: right to left"),
                };
                self.term.bidi_mode = mode;
                self.notify(label);
            }
        }
        self.needs_redraw = true;
    }
}
