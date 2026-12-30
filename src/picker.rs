//! The theme picker: the System entry and built-in themes, filtered by what
//! has been typed, with one of them highlighted. The window previews the
//! highlighted theme live; Enter keeps it and Esc goes back to the one in use
//! before.

use crate::color::{Theme, THEMES};

pub struct ThemePicker {
    pub query: String,
    /// Index into [`ThemePicker::matches`] of the highlighted theme.
    pub selected: usize,
    /// Name of the theme in use when the picker opened, restored on cancel.
    pub original: String,
    /// The current live desktop palette, shown as the System entry on Linux.
    system: Option<Theme>,
}

impl ThemePicker {
    /// Open on the theme in use, with the current detected desktop palette.
    pub fn new(current: &Theme) -> Self {
        Self::with_system(current, if cfg!(target_os = "linux") {
            Some(crate::desktop::initial_theme())
        } else {
            None
        })
    }

    pub fn with_system(current: &Theme, system: Option<Theme>) -> Self {
        let picker = ThemePicker {
            query: String::new(),
            selected: 0,
            original: current.name.to_string(),
            system: if cfg!(target_os = "linux") { system } else { None },
        };
        let selected = picker
            .all()
            .iter()
            .position(|t| t.name == current.name)
            .unwrap_or(0);
        ThemePicker { selected, ..picker }
    }

    /// Recolour the System entry after a live desktop theme change.
    pub fn update_system(&mut self, system: Theme) {
        if self.system.is_some() {
            self.system = Some(system);
        }
    }

    fn all(&self) -> Vec<Theme> {
        let mut themes = Vec::with_capacity(THEMES.len() + 1);
        if let Some(system) = &self.system {
            themes.push(*system);
        }
        themes.extend_from_slice(THEMES);
        themes
    }

    /// Themes whose title or name contains the query, ignoring case.
    pub fn matches(&self) -> Vec<Theme> {
        let q = self.query.to_lowercase();
        self.all()
            .into_iter()
            .filter(|t| t.title.to_lowercase().contains(&q) || t.name.contains(&q))
            .collect()
    }

    /// The highlighted theme, if anything matches.
    pub fn current(&self) -> Option<Theme> {
        self.matches().get(self.selected).copied()
    }

    /// Move the highlight down (`+1`) or up (`-1`), wrapping around.
    pub fn step(&mut self, dir: i32) {
        let n = self.matches().len() as i64;
        if n > 0 {
            self.selected = (self.selected as i64 + dir as i64).rem_euclid(n) as usize;
        }
    }

    pub fn push(&mut self, text: &str) {
        let keep = self.current();
        self.query.push_str(text);
        self.refilter(keep);
    }

    /// Delete the last character, or with `all` the whole query.
    pub fn pop(&mut self, all: bool) {
        let keep = self.current();
        if all {
            self.query.clear();
        } else {
            self.query.pop();
        }
        self.refilter(keep);
    }

    /// Keep the highlight on the same theme if it still matches, else the
    /// first match.
    fn refilter(&mut self, keep: Option<Theme>) {
        let matches = self.matches();
        self.selected = keep
            .and_then(|k| matches.iter().position(|t| t.name == k.name))
            .unwrap_or(0);
    }
}
