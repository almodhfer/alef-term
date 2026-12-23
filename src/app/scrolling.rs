//! Moving through the scrollback.

use super::Pane;


impl Pane {
    /// Scroll to the previous (`-1`) or next (`+1`) prompt the shell marked
    /// with OSC 133, putting it at the top of the view. Returns false when
    /// there is none to go to, so the key can fall through.
    pub(super) fn jump_prompt(&mut self, dir: i32) -> bool {
        let prompts = self.term.prompt_lines().to_vec();
        let grid = &self.term.grid;
        let base = grid.scrolled as i64 - grid.scrollback.len() as i64;
        // The absolute line at the top of the view now.
        let top = base + grid.viewport_top() as i64;
        let target = if dir < 0 {
            prompts.iter().rev().find(|&&l| (l as i64) < top).copied()
        } else {
            prompts.iter().find(|&&l| (l as i64) > top).copied()
        };
        let Some(line) = target else {
            if dir > 0 && !self.scroll.at_bottom() {
                self.scroll_to(0.0);
                return true;
            }
            return false;
        };
        // Offset back from the live screen that puts `line` at the top.
        let off = (grid.scrolled as i64 - line as i64).max(0) as f32;
        let max = self.scroll_max();
        self.scroll.jump_to(off, max);
        self.needs_redraw = true;
        true
    }

    /// Advance the scroll animation by one frame, and mirror the result into
    /// the grid and renderer. Returns true while anything is still moving.
    pub(super) fn step_scroll(&mut self) -> bool {
        let now = std::time::Instant::now();
        let dt = self
            .last_frame
            .map(|t| (now - t).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .clamp(0.0, 0.1);
        self.last_frame = Some(now);

        let max = self.scroll_max();
        let moving = self.scroll.step(dt, max);

        if self.term.grid.view_offset != self.scroll.offset() {
            self.term.grid.view_offset = self.scroll.offset();
            self.needs_redraw = true;
        }
        if (self.renderer.scroll_frac - self.scroll.frac()).abs() > 0.001 {
            self.renderer.scroll_frac = self.scroll.frac();
            self.needs_redraw = true;
        }

        // The scrollbar shows while scrolled or moving, then fades away.
        let want = if moving || !self.scroll.at_bottom() { 1.0 } else { 0.0 };
        let fading = (self.scrollbar_fade - want).abs() > 0.01;
        if fading {
            let k = 1.0 - (0.02f32).powf(dt);
            self.scrollbar_fade += (want - self.scrollbar_fade) * k;
            self.needs_redraw = true;
        } else {
            self.scrollbar_fade = want;
        }
        self.renderer.scrollbar_alpha = self.scrollbar_fade;

        moving || fading
    }

    /// Apply a wheel movement to our own scrollback. Accumulate only; the
    /// frame applies it, so a burst of trackpad events costs one redraw.
    pub(super) fn scroll_wheel(&mut self, lines: f32) {
        self.scroll.nudge(lines);
        self.needs_redraw = true;
    }

    /// How far back the view may go. The alternate screen keeps no history of
    /// its own, and showing the primary screen's scrollback above alt-screen
    /// rows would splice two unrelated buffers together — so while a
    /// full-screen program is up, there is nowhere to scroll.
    #[inline]
    pub(super) fn scroll_max(&self) -> f32 {
        if self.term.grid.in_alt() {
            0.0
        } else {
            self.term.grid.scrollback.len() as f32
        }
    }

    /// Scroll by a number of lines. Positive moves back into history.
    pub(super) fn scroll_by(&mut self, lines: f32) {
        self.scroll.nudge(lines);
        self.needs_redraw = true;
    }

    pub(super) fn scroll_to(&mut self, lines: f32) {
        let max = self.scroll_max();
        self.scroll.jump_to(lines, max);
        self.needs_redraw = true;
    }
}
