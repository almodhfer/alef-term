//! What opens over the terminal: search, the theme picker and the command
//! palette.

use super::{Pane, Request};
use crate::commands::{Action, CommandPalette};
use crate::picker::ThemePicker;
use crate::selection::selected_text;
use crate::shortcuts::{Shortcut, PLATFORM};
use winit::keyboard::{Key, NamedKey};

impl Pane {
    /// Open the theme picker on the theme in use.
    pub(super) fn picker_open(&mut self) {
        self.commands = None;
        self.search = None;
        self.picker = Some(ThemePicker::with_system(&self.cfg.theme, Some(self.cfg.desktop_theme)));
        self.needs_redraw = true;
    }

    /// Show the highlighted theme in this window without committing to it.
    pub(super) fn picker_preview(&mut self) {
        let Some(t) = self.picker.as_ref().and_then(|p| p.current()) else { return };
        self.show_palette(self.cfg.palette_for(&t));
        self.needs_redraw = true;
    }

    /// Close the picker, back on the theme in use before it opened.
    pub(super) fn picker_cancel(&mut self) {
        if self.picker.take().is_some() {
            self.show_palette(self.cfg.palette.clone());
        }
    }

    /// Keys while the picker is open. Returns true when consumed.
    pub(super) fn picker_key(&mut self, key: &Key, text: Option<&str>) -> bool {
        let Some(picker) = &mut self.picker else { return false };
        let command = PLATFORM.command(self.modifiers);
        let erase_all = PLATFORM.erase_all(self.modifiers);
        // The key that opened it closes it.
        let closes = PLATFORM.shortcut(key, self.modifiers) == Some(Shortcut::Do(Action::Theme));
        let shift = self.modifiers.shift_key();
        match key {
            Key::Named(NamedKey::Escape) => {
                self.picker_cancel();
                return true;
            }
            Key::Named(NamedKey::Enter) => {
                // With nothing matching, the picker stays open.
                if let Some(t) = picker.current() {
                    self.picker = None;
                    self.request = Some(Request::SetTheme(t.name));
                    self.needs_redraw = true;
                }
                return true;
            }
            Key::Named(NamedKey::ArrowUp) => picker.step(-1),
            Key::Named(NamedKey::ArrowDown) => picker.step(1),
            Key::Named(NamedKey::Tab) => picker.step(if shift { -1 } else { 1 }),
            Key::Named(NamedKey::Backspace) => picker.pop(erase_all),
            _ if closes => {
                self.picker_cancel();
                return true;
            }
            _ if command => return false,
            _ => {
                let Some(t) = text else { return true };
                let t: String = t.chars().filter(|c| !c.is_control()).collect();
                if t.is_empty() {
                    return true;
                }
                picker.push(&t);
            }
        }
        self.picker_preview();
        true
    }

    /// Open the search bar, seeded with a one-line selection if there is one.
    pub(super) fn search_open(&mut self) {
        self.commands = None;
        self.picker_cancel();
        let seed = self
            .selection
            .map(|s| selected_text(&self.term, s))
            .filter(|t| !t.is_empty() && !t.contains('\n'));
        let mut search = self.search.take().unwrap_or_default();
        if let Some(q) = seed {
            search.query = q;
        }
        self.search = Some(search);
        self.search_run(true);
    }

    /// Re-run the query. With `jump`, the view moves to the hit nearest the
    /// bottom of what is showing; otherwise it stays put and the current hit
    /// is kept by line.
    pub(super) fn search_run(&mut self, jump: bool) {
        self.search_index.update(&self.term.grid, self.epoch);
        let Some(search) = &mut self.search else { return };
        let near = if jump {
            let bottom = self.term.grid.viewport_top() + self.term.grid.rows as isize - 1;
            Some(bottom.max(0) as usize)
        } else {
            search.current_line()
        };
        search.run(&self.search_index, near);
        if jump {
            self.search_show_current();
        }
        self.needs_redraw = true;
    }

    /// Scroll so the current hit sits mid-screen.
    pub(super) fn search_show_current(&mut self) {
        let Some(line) = self.search.as_ref().and_then(|s| s.current_line()) else { return };
        let sb = self.term.grid.scrollback.len() as isize;
        let off = (sb - line as isize + self.term.grid.rows as isize / 2).max(0) as f32;
        let max = self.scroll_max();
        self.scroll.jump_to(off, max);
        self.needs_redraw = true;
    }

    /// Keys while the search bar is open. Returns true when consumed.
    pub(super) fn search_key(&mut self, key: &Key, text: Option<&str>) -> bool {
        let Some(search) = &mut self.search else { return false };
        let command = PLATFORM.command(self.modifiers);
        let shift = self.modifiers.shift_key();
        match key {
            Key::Named(NamedKey::Escape) => {
                self.search = None;
                self.needs_redraw = true;
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::ArrowUp) | Key::Named(NamedKey::ArrowDown) => {
                let newer = matches!(key, Key::Named(NamedKey::ArrowDown)) || (matches!(key, Key::Named(NamedKey::Enter)) && shift);
                search.step(if newer { 1 } else { -1 });
                self.search_show_current();
            }
            Key::Named(NamedKey::Backspace) => {
                if PLATFORM.erase_all(self.modifiers) {
                    search.query.clear();
                } else {
                    search.query.pop();
                }
                self.search_run(true);
            }
            Key::Character(c) if command && c.as_str() == "g" => {
                search.step(if shift { 1 } else { -1 });
                self.search_show_current();
            }
            Key::Character(c) if command && c.as_str() == "v" => {
                self.paste_clipboard();
            }
            Key::Character(c) if command && c.as_str() == "f" => {
                // Cmd-F again with a selection re-seeds the query.
                self.search_open();
            }
            _ if command => return false,
            _ => {
                let Some(t) = text else { return true };
                let t: String = t.chars().filter(|c| !c.is_control()).collect();
                if !t.is_empty() {
                    search.query.push_str(&t);
                    self.search_run(true);
                }
            }
        }
        true
    }

    pub(super) fn command_open(&mut self) {
        self.picker_cancel();
        self.search = None;
        self.commands = if self.commands.is_some() { None } else { Some(CommandPalette::default()) };
        self.needs_redraw = true;
    }

    pub(super) fn command_key(&mut self, key: &Key, text: Option<&str>) -> bool {
        let Some(commands) = &mut self.commands else { return false };
        match key {
            Key::Named(NamedKey::Escape) => self.commands = None,
            Key::Named(NamedKey::Enter) => {
                if let Some(action) = commands.current() {
                    self.commands = None;
                    self.perform_action(action);
                }
            }
            Key::Named(NamedKey::ArrowUp) => commands.step(-1),
            Key::Named(NamedKey::ArrowDown) => commands.step(1),
            Key::Named(NamedKey::Tab) => commands.step(if self.modifiers.shift_key() { -1 } else { 1 }),
            Key::Named(NamedKey::Backspace) => commands.backspace(PLATFORM.erase_all(self.modifiers)),
            _ if PLATFORM.command(self.modifiers) => return false,
            _ => if let Some(text) = text { commands.push(text); },
        }
        self.needs_redraw = true;
        true
    }
}
