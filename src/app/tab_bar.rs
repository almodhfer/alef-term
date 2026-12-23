//! Tabs as one pane sees them; the application keeps the list.

use super::{Pane, Request};
use winit::dpi::PhysicalPosition;

impl Pane {
    pub(super) fn tab_bar_height(&self) -> f32 {
        if self.tabs.is_some() { crate::render::tab_bar_height(&self.fonts) } else { 0.0 }
    }

    /// The title shown for this session: the program's, or the session name.
    pub(super) fn tab_title(&self) -> String {
        if self.term.title.is_empty() || self.term.title == "alef-term" {
            self.session_title.clone()
        } else {
            self.term.title.clone()
        }
    }

    pub(super) fn set_tabs(&mut self, tabs: Option<(Vec<String>, usize)>) {
        if tabs == self.tabs {
            return;
        }
        let bar_changed = tabs.is_some() != self.tabs.is_some();
        self.tabs = tabs;
        if self.output.is_some() {
            if bar_changed {
                self.reflow();
            }
            self.needs_redraw = true;
        }
    }

    /// The tab under `pos`, when it is on the tab bar.
    pub(super) fn tab_at(&self, pos: PhysicalPosition<f64>) -> Option<usize> {
        let (titles, _) = self.tabs.as_ref()?;
        if pos.y as f32 >= self.tab_bar_height() {
            return None;
        }
        let width = self.window.as_ref()?.inner_size().width.max(1) as f64;
        Some(((pos.x.max(0.0) / width * titles.len() as f64) as usize).min(titles.len() - 1))
    }

    /// Ask for the tab `step` along from this one, wrapping at the ends.
    pub(super) fn step_tab(&mut self, step: isize) {
        if let Some((titles, active)) = &self.tabs {
            let index = (*active as isize + step).rem_euclid(titles.len() as isize) as usize;
            self.request = Some(Request::ShowTab(index));
        }
    }

    /// Ask for tab `number`, counting from 1; 9 is always the last.
    pub(super) fn select_tab(&mut self, number: usize) {
        if let Some((titles, _)) = &self.tabs {
            let index = if number == 9 { titles.len() - 1 } else { number - 1 };
            if index < titles.len() {
                self.request = Some(Request::ShowTab(index));
            }
        }
    }
}
