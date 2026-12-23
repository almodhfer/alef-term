//! Drawing a frame: what the renderer is told, and how long it took.

use super::pane::{BELL_FLASH, COPY_FLASH};
use super::{Output, Pane};
use crate::render::{Canvas, DrawOpts, PickerView, SearchBar, TabBar};

/// Per-phase frame times, reported to stderr every 60 frames.
pub(super) struct Profile {
    frames: u32,
    sum: [std::time::Duration; 3],
    max: [std::time::Duration; 3],
    since: std::time::Instant,
}

impl Profile {
    pub(super) fn new() -> Profile {
        Profile {
            frames: 0,
            sum: Default::default(),
            max: Default::default(),
            since: std::time::Instant::now(),
        }
    }

    fn record(&mut self, phases: [std::time::Duration; 3]) {
        self.frames += 1;
        for (i, d) in phases.iter().enumerate() {
            self.sum[i] += *d;
            self.max[i] = self.max[i].max(*d);
        }
        if self.frames == 60 {
            let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
            let total: std::time::Duration = self.sum.iter().sum();
            let n = self.frames as f64;
            eprintln!(
                "frames: {} in {:.0} ms; avg {:.2} ms/frame  \
                 [scroll {:.2}/{:.2}  draw {:.2}/{:.2}  present {:.2}/{:.2}] (avg/max ms)",
                self.frames,
                ms(self.since.elapsed()),
                ms(total) / n,
                ms(self.sum[0]) / n, ms(self.max[0]),
                ms(self.sum[1]) / n, ms(self.max[1]),
                ms(self.sum[2]) / n, ms(self.max[2]),
            );
            *self = Profile::new();
        }
    }
}

impl Pane {
    /// Draw a frame and put it on screen.
    pub(super) fn draw(&mut self) {
        let t0 = std::time::Instant::now();
        self.step_scroll();
        // Content may have changed under an open search: keep the hits
        // honest without yanking the view around.
        self.search_due = self.search.as_mut()
            .and_then(|s| s.refresh(&mut self.search_index, &self.term.grid, self.epoch));
        let t1 = std::time::Instant::now();
        let cursor_on = self.blink_on || !self.blinking();
        let (Some(win), Some(output)) = (&self.window, &mut self.output) else { return };
        let size = win.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        let bell = self
            .bell_at
            .map(|t| 1.0 - t.elapsed().as_secs_f32() / BELL_FLASH.as_secs_f32())
            .filter(|b| *b > 0.0)
            .unwrap_or(0.0);
        let copied = self
            .copied_at
            .map(|t| 1.0 - t.elapsed().as_secs_f32() / COPY_FLASH.as_secs_f32())
            .filter(|b| *b > 0.0)
            .unwrap_or(0.0);
        let bar = self.search.as_ref().map(|s| SearchBar {
            query: &s.query,
            total: s.matches.len(),
            current: s.current,
        });
        let picker_themes = self.picker.as_ref().map(|p| p.matches()).unwrap_or_default();
        let picker = self.picker.as_ref().map(|p| PickerView {
            query: &p.query,
            themes: &picker_themes,
            selected: p.selected,
        });
        let opts = DrawOpts {
            selection: self.selection,
            focused: self.focused,
            cursor_on,
            cursor_shape: self.cfg.cursor_shape,
            bell,
            copied,
            hover_link: self.hover_link.as_ref().map(|l| l.0),
            highlights: self.search.as_ref().map_or(&[], |s| s.spans.as_slice()),
            current: self.search.as_ref().map_or(&[], |s| s.current_spans()),
            search: bar,
            picker,
            commands: self.commands.as_ref(),
            notice: self.notice.as_ref().map(|(text, _)| text.as_str()),
            tabs: self.tabs.as_ref().map(|(titles, active)| TabBar { titles, active: *active }),
        };
        let t2;
        let mut shown = true;
        match output {
            Output::Gpu(gpu) => {
                gpu.resize(size.width, size.height);
                if self.fonts.generation() != self.atlas_generation {
                    gpu.clear_glyphs();
                    self.atlas_generation = self.fonts.generation();
                }
                gpu.begin();
                self.renderer.draw(gpu, &self.term, &mut self.fonts, &opts);
                t2 = std::time::Instant::now();
                match gpu.flush(win) {
                    Ok(done) => shown = done,
                    Err(e) => log::warn!("present failed: {e:#}"),
                }
            }
            Output::Software(surface) => {
                let (Some(w), Some(h)) = (
                    std::num::NonZeroU32::new(size.width),
                    std::num::NonZeroU32::new(size.height),
                ) else {
                    return;
                };
                if surface.resize(w, h).is_err() {
                    return;
                }
                let Ok(mut buffer) = surface.buffer_mut() else { return };
                let mut canvas = Canvas {
                    buf: &mut buffer,
                    width: size.width as usize,
                    height: size.height as usize,
                };
                self.renderer.draw(&mut canvas, &self.term, &mut self.fonts, &opts);
                t2 = std::time::Instant::now();
                win.pre_present_notify();
                let _ = buffer.present();
            }
        }
        let t3 = std::time::Instant::now();
        self.frames.presented(t3);
        // A frame the window was not ready for is owed again.
        self.needs_redraw = !shown;
        if let Some(p) = &mut self.profile {
            p.record([t1 - t0, t2 - t1, t3 - t2]);
        }

        let title = self.tab_title();
        if win.title() != title {
            win.set_title(&title);
        }
    }
}
