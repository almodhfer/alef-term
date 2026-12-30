//! One session: its shell, its settings, and its part of the event loop.

use super::draw::Profile;
use super::{Config, Hit, Output, Pane, Request, Wake};
use crate::color::Theme;
use crate::font::Fonts;
use crate::frame::FramePacer;
use crate::gpu::Gpu;
use crate::pty::Pty;
use crate::render::Renderer;
use crate::search::Index;
use crate::selection::keep_selection;
use crate::term::{Modes, Terminal, Vt};
use std::sync::Arc;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

/// The window decoration that suits a palette: macOS draws the title bar in
/// the system appearance otherwise, a dark bar over a light theme.
fn window_theme(p: &crate::color::Palette) -> winit::window::Theme {
    if p.is_dark() {
        winit::window::Theme::Dark
    } else {
        winit::window::Theme::Light
    }
}

/// Half a blink period.
const BLINK_HALF: std::time::Duration = std::time::Duration::from_millis(530);
/// How long the bell flash lasts.
pub(super) const BELL_FLASH: std::time::Duration = std::time::Duration::from_millis(150);
/// How long the copy flash lasts; a little longer, as it confirms rather than warns.
pub(super) const COPY_FLASH: std::time::Duration = std::time::Duration::from_millis(250);

impl Pane {
    pub fn new(cfg: Config, proxy: EventLoopProxy<Wake>, start_dir: Option<String>) -> anyhow::Result<Pane> {
        let mut fonts = Fonts::with_families(
            cfg.font_size,
            cfg.arabic_scale,
            cfg.font.as_deref(),
            cfg.arabic_font.as_deref(),
        )?;
        fonts.set_line_height(cfg.line_height);
        fonts.set_ligatures(cfg.ligatures);
        let mut renderer = Renderer::new();
        renderer.pad_x = cfg.padding_x;
        renderer.pad_y = cfg.padding_y;
        renderer.minimum_contrast = cfg.minimum_contrast;
        renderer.rtl_align = cfg.rtl_align;
        let mut term = Terminal::new(cfg.rows, cfg.cols, cfg.scrollback);
        term.set_palette(cfg.palette.clone());
        term.bidi_mode = cfg.bidi_mode;
        Ok(Pane {
            base_font_size: cfg.font_size,
            tab_group: String::new(),
            occluded: false,
            mouse_bypass: false,
            link_click: false,
            commands: None,
            notice: cfg.startup_warning.as_ref().map(|text| (text.clone(), std::time::Instant::now() + std::time::Duration::from_secs(10))),
            session_title: "alef-term".into(),
            cfg,
            start_dir,
            request: None,
            window: None,
            output: None,
            atlas_generation: 0,
            term,
            vt: Vt::new(),
            pty: None,
            fonts,
            renderer,
            proxy,
            modifiers: ModifiersState::empty(),
            scale: 1.0,
            focused: true,
            selection: None,
            selecting: false,
            mouse_at: Hit::default(),
            mouse_held: None,
            clicks: 0,
            last_click: None,
            hover_link: None,
            search: None,
            search_index: Index::default(),
            search_due: None,
            picker: None,
            epoch: 0,
            clipboard: arboard::Clipboard::new().map_err(|error| {
                log::warn!("could not initialize clipboard: {error}");
            }).ok(),
            needs_redraw: true,
            exited: false,
            frame_hold: crate::frame_hold::FrameHold::new(),
            scroll: Default::default(),
            wheel_remainder: 0.0,
            last_frame: None,
            scrollbar_fade: 0.0,
            profile: std::env::var_os("ALEF_TERM_PROFILE").map(|_| Profile::new()),
            blink_on: true,
            blink_at: std::time::Instant::now() + BLINK_HALF,
            bell_at: None,
            copied_at: None,
            notified_at: None,
            tabs: None,
            pointer: PhysicalPosition::new(0.0, 0.0),
            frames: FramePacer::default(),
            pty_pending: false,
            refresh_millihertz: None,
        })
    }

    pub(super) fn window_id(&self) -> Option<WindowId> {
        self.window.as_ref().map(|w| w.id())
    }

    /// Create the window and start the shell. A tab joining a window takes
    /// that window's size as `like`: asking for the configured grid instead
    /// would resize and move the whole tab group.
    pub(super) fn open(&mut self, el: &ActiveEventLoop, like: Option<winit::dpi::PhysicalSize<u32>>) {
        if self.window.is_some() {
            return;
        }
        let (cw, ch) = self.cell_size();
        let attrs = Window::default_attributes()
            .with_title(&self.session_title)
            .with_theme(Some(window_theme(&self.cfg.palette)));
        let attrs = match like {
            Some(size) => attrs.with_inner_size(size),
            None => attrs.with_inner_size(LogicalSize::new(
                self.cfg.cols as f32 * cw + 2.0 * self.cfg.padding_x,
                self.cfg.rows as f32 * ch + 2.0 * self.cfg.padding_y,
            )),
        };
        #[cfg(target_os = "macos")]
        let attrs = {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs.with_tabbing_identifier(&self.tab_group)
        };
        // The X11 class and Wayland app id, which the desktop matches against
        // alef-term.desktop for the launcher icon and window grouping.
        #[cfg(all(unix, not(target_os = "macos")))]
        let attrs = {
            use winit::platform::x11::WindowAttributesExtX11;
            attrs.with_name("alef-term", "alef-term")
        };
        let win = Arc::new(el.create_window(attrs).expect("create window"));
        win.set_ime_allowed(true); // needed for Arabic input methods

        self.set_display_scale(win.scale_factor() as f32);
        // Recompute the initial size from the physical font metrics: rounding
        // at Retina scale need not be twice the rounding at logical scale.
        if like.is_none() {
            let _ = win.request_inner_size(winit::dpi::PhysicalSize::new(
                (self.cfg.cols as f32 * self.fonts.cell_w + 2.0 * self.renderer.pad_x) as u32,
                (self.cfg.rows as f32 * self.fonts.cell_h + 2.0 * self.renderer.pad_y) as u32,
            ));
        }

        let gpu = if self.cfg.software {
            None
        } else {
            match Gpu::new(win.clone()) {
                Ok(g) => Some(g),
                Err(e) => {
                    eprintln!("alef-term: no GPU ({e:#}); drawing in software");
                    None
                }
            }
        };
        let output = match gpu {
            Some(g) => Output::Gpu(g),
            None => {
                let ctx = softbuffer::Context::new(win.clone()).expect("softbuffer context");
                Output::Software(softbuffer::Surface::new(&ctx, win.clone()).expect("softbuffer surface"))
            }
        };
        self.atlas_generation = self.fonts.generation();
        self.start(win, output);
    }

    /// Draw in `win` through `output` and start the shell. A new window comes
    /// here from `open`; a new tab brings its window and that window's surface.
    pub(super) fn start(&mut self, win: Arc<Window>, output: Output) {
        self.output = Some(output);
        self.window = Some(win);

        let (cw, ch) = self.cell_size();
        let proxy = self.proxy.clone();
        match Pty::spawn(
            None,
            self.term.grid.rows as u16,
            self.term.grid.cols as u16,
            cw as u16,
            ch as u16,
            self.start_dir.as_deref(),
            move || {
                let _ = proxy.send_event(Wake);
            },
        ) {
            Ok(mut p) => {
                if let Some(cmd) = self.cfg.startup_cmd.clone() {
                    p.write(cmd.as_bytes());
                }
                self.pty = Some(p)
            }
            Err(e) => {
                eprintln!("failed to start shell: {e}");
                self.exited = true;
            }
        }
        self.reflow();
    }

    pub(super) fn handle(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.request = Some(Request::Close);
            }
            WindowEvent::Occluded(hidden) => {
                self.occluded = hidden;
                if !hidden { self.needs_redraw = true; }
            }
            WindowEvent::Focused(f) => self.set_focus(f),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.set_display_scale(scale_factor as f32);
                self.reflow();
            }
            WindowEvent::Resized(_) => self.reflow(),
            WindowEvent::Moved(_) => {
                self.refresh_millihertz = self.window.as_ref()
                    .and_then(|w| w.current_monitor())
                    .and_then(|m| m.refresh_rate_millihertz());
            }
            WindowEvent::ModifiersChanged(m) => {
                self.modifiers = m.state();
                self.update_hover();
            }
            WindowEvent::Ime(winit::event::Ime::Commit(s)) => {
                if let Some(commands) = &mut self.commands {
                    commands.push(&s);
                    self.needs_redraw = true;
                } else if let Some(picker) = &mut self.picker {
                    picker.push(&s);
                    self.picker_preview();
                } else if let Some(search) = &mut self.search {
                    search.query.push_str(&s);
                    self.search_run(true);
                } else {
                    self.send(s.as_bytes());
                }
            }
            WindowEvent::KeyboardInput { event, .. } => self.key_event(event),
            WindowEvent::DroppedFile(path) => {
                if let Some(quoted) = crate::input::quoted_path(&path) { self.paste(&quoted); }
                else { self.notify("This path contains unsupported characters"); }
            }
            WindowEvent::MouseInput { state, button, .. } => self.mouse_button(state, button),
            WindowEvent::CursorMoved { position, .. } => self.mouse_moved(position),
            WindowEvent::MouseWheel { delta, phase, .. } => self.mouse_wheel(delta, phase),
            WindowEvent::RedrawRequested => self.draw(),
            _ => {}
        }
    }

    /// Drain output, advance animations, and say when the loop should wake
    /// again for this pane (`None` when it can sleep until an event).
    pub(super) fn tick(&mut self) -> Option<std::time::Instant> {
        // The index is two copies of the whole history; keep it only while
        // the search bar is open.
        if self.search.is_none() && !self.search_index.is_empty() {
            self.search_index = Index::default();
            self.search_due = None;
        }
        self.drain_pty();
        if self.exited {
            return None;
        }
        // Only ask for another frame while something is actually moving; when
        // idle the loop goes back to blocking on events rather than spinning.
        let settled = self.scroll.at_bottom() || self.scroll.pending == 0.0;
        let animating = !settled
            || (self.scroll.target - self.scroll.pos).abs() > 0.01
            || self.renderer.scrollbar_alpha > 0.01 && self.scroll.at_bottom();
        let now = std::time::Instant::now();
        // Drawing is what searches new output. Not in the middle of an update
        // the program is holding back, though: that would show half of it.
        let search_due = self.search_due.filter(|_| !self.frame_hold.holding());
        if search_due.is_some_and(|due| due <= now) {
            self.needs_redraw = true;
        }
        let mut deadline = self.notice.as_ref().map(|(_, until)| *until);
        if deadline.is_some_and(|until| now >= until) {
            self.notice = None;
            self.needs_redraw = true;
            deadline = None;
        }
        if self.blinking() {
            if now >= self.blink_at {
                self.blink_on = !self.blink_on;
                self.blink_at = now + BLINK_HALF;
                self.needs_redraw = true;
            }
            deadline = Some(deadline.map_or(self.blink_at, |d| d.min(self.blink_at)));
        } else if !self.blink_on {
            self.blink_on = true;
            self.needs_redraw = true;
        }
        let bell_active = self.bell_at.is_some_and(|t| t.elapsed() < BELL_FLASH);
        if !bell_active {
            self.bell_at = None;
        }
        let copy_active = self.copied_at.is_some_and(|t| t.elapsed() < COPY_FLASH);
        if !copy_active {
            self.copied_at = None;
        }
        let animating = animating || bell_active || copy_active;
        // A tab not on show keeps reading its shell but draws nothing.
        if (self.needs_redraw || animating) && !self.occluded && self.output.is_some() {
            if let Some(w) = &self.window {
                let due = self.frames.deadline(now, self.refresh_millihertz);
                if due <= now {
                    w.request_redraw();
                } else {
                    deadline = Some(deadline.map_or(due, |d| d.min(due)));
                }
            }
        }
        if self.pty_pending {
            // The reader may already have queued all output and gone idle.
            // Explicitly continue after a budget yield, without depending on
            // another read to wake us or spinning before input is dispatched.
            let resume = now + std::time::Duration::from_millis(1);
            deadline = Some(deadline.map_or(resume, |d| d.min(resume)));
        }
        // A hold ends either when the application closes it or when the
        // watchdog fires. The latter needs the loop to wake on its own, since
        // a crashed program will send nothing more.
        if let Some(hold) = self.frame_hold.deadline() {
            deadline = Some(deadline.map_or(hold, |d| d.min(hold)));
        }
        // Once it has passed, the redraw above is what the loop waits for; a
        // deadline in the past would keep it spinning until then.
        if let Some(due) = search_due.filter(|&due| due > now && !self.occluded && self.output.is_some()) {
            deadline = Some(deadline.map_or(due, |d| d.min(due)));
        }
        deadline
    }

    pub(super) fn drain_pty(&mut self) {
        let Some(pty) = &self.pty else { return };
        let was_at_bottom = self.scroll.at_bottom();
        let retired_before = self.term.grid.scrolled;
        let result = keep_selection(&mut self.term, &mut self.selection, |term| {
            pty.drain(|bytes| self.vt.feed(term, bytes))
        });
        self.pty_pending = result.yielded;
        if result.bytes > 0 {
            self.epoch += 1;
            // A full reset starts counting again.
            let retired = self.term.grid.scrolled.saturating_sub(retired_before) as f32;

            if was_at_bottom {
                // Following the tail: stay pinned to the live screen.
                self.scroll.snap_to_bottom();
                self.term.grid.view_offset = 0;
                self.renderer.scroll_frac = 0.0;
            } else if retired > 0.0 {
                // Scrolled back. Output must not drag the view along — a
                // program that repaints continuously would otherwise make
                // scrolling impossible, cancelling it within milliseconds.
                // Follow the retiring lines so the same text stays on screen.
                let max = self.scroll_max();
                self.scroll.shift(retired, max);
                self.term.grid.view_offset = self.scroll.offset();
                self.needs_redraw = true;
            }
        }
        let bells = std::mem::take(&mut self.term.bells);
        if bells > 0 && self.cfg.visual_bell {
            self.bell_at = Some(std::time::Instant::now());
            self.needs_redraw = true;
        }
        if bells > 0 && !self.focused {
            self.request_attention();
        }
        for n in std::mem::take(&mut self.term.notifications) {
            self.show_notification(n);
        }
        if let Some(text) = self.term.clipboard_write.take() {
            self.copy(text);
        }
        if !self.term.replies.is_empty() {
            let replies = std::mem::take(&mut self.term.replies);
            if let Some(p) = &mut self.pty {
                p.write(&replies);
            }
        }
        // Synchronized output. The mode is read *after* parsing the batch: a
        // program often brackets an entire repaint inside one write, and in
        // that case the update is already complete and nothing should be held.
        let damaged = std::mem::take(&mut self.term.damaged);
        let syncing = self.term.modes.contains(Modes::SYNC_OUTPUT);
        let out = self.frame_hold.poll(syncing, damaged, std::time::Instant::now());
        if out.drop_mode {
            // The hold overran its watchdog, so the program that opened it is
            // not going to close it. Stop honouring the mode rather than
            // freezing the display.
            log::debug!("synchronized output watchdog fired; releasing the frame");
            self.term.modes.remove(Modes::SYNC_OUTPUT);
        }
        if out.redraw {
            self.needs_redraw = true;
        }
        if result.exited {
            self.exited = true;
        }
    }

    /// Recompute the grid from the window size and tell the child about it.
    pub(super) fn reflow(&mut self) {
        let Some(win) = &self.window else { return };
        self.refresh_millihertz = win.current_monitor().and_then(|m| m.refresh_rate_millihertz());
        let size = win.inner_size();
        let (cw, ch) = self.cell_size();
        let (px, py) = (self.renderer.pad_x, self.renderer.pad_y);
        let cols = (((size.width as f32 - 2.0 * px) / cw).floor() as usize).max(1);
        let rows = (((size.height as f32 - 2.0 * py - self.tab_bar_height()) / ch).floor() as usize).max(1);
        if cols != self.term.grid.cols || rows != self.term.grid.rows {
            keep_selection(&mut self.term, &mut self.selection, |term| term.resize(rows, cols));
            self.epoch += 1;
        }
        self.term.set_cell_px(cw, ch);
        self.term.prune_images();
        if let Some(pty) = &self.pty {
            pty.resize(rows as u16, cols as u16, cw as u16, ch as u16);
        }
        self.needs_redraw = true;
    }

    pub(super) fn cell_size(&self) -> (f32, f32) {
        (self.fonts.cell_w, self.fonts.cell_h)
    }

    /// Whether the cursor is blinking right now: the application or the
    /// configuration asked for it, the window is focused, and the view is on
    /// the live screen where the cursor is drawn at all.
    pub(super) fn blinking(&self) -> bool {
        self.term.cursor_style.blink.unwrap_or(self.cfg.cursor_blink)
            && self.focused && !self.occluded
            && self.term.modes.contains(Modes::CURSOR_VISIBLE)
            && self.term.grid.view_offset == 0
    }

    /// Show the cursor and restart the blink period, as on every keystroke.
    pub(super) fn blink_reset(&mut self) {
        if !self.blink_on {
            self.needs_redraw = true;
        }
        self.blink_on = true;
        self.blink_at = std::time::Instant::now() + BLINK_HALF;
    }

    /// Focus arriving or leaving, from the window or from switching tabs,
    /// reported to programs that asked for it.
    pub(super) fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
        if self.term.modes.contains(Modes::FOCUS_EVENTS) {
            self.write_pty(if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
        self.needs_redraw = true;
    }

    pub(super) fn apply_arabic_font(&mut self, family: &str, mut fonts: Fonts) {
        self.cfg.arabic_font = Some(family.to_string());
        fonts.set_line_height(self.cfg.line_height);
        fonts.set_ligatures(self.cfg.ligatures);
        self.fonts = fonts;
        self.renderer.invalidate_layouts();
        self.atlas_generation = u64::MAX;
        self.selection = None;
        self.search = None;
        self.reflow();
        self.notify(format!("Arabic font: {family}"));
    }

    /// Switch to `t` for good: this window's colours, and what it restores
    /// when a program resets them.
    pub(super) fn apply_theme(&mut self, t: &Theme) {
        self.cfg.set_theme(t);
        self.show_palette(self.cfg.palette.clone());
    }

    /// A new desktop palette arrived. Built-in selections keep their colours;
    /// System updates in place with no restart.
    pub(super) fn desktop_theme_changed(&mut self, t: Theme) {
        self.cfg.desktop_theme = t;
        if let Some(picker) = &mut self.picker {
            picker.update_system(t);
        }
        if self.cfg.follows_desktop() {
            self.cfg.set_theme(&t);
            self.show_palette(self.cfg.palette.clone());
        } else if self
            .picker
            .as_ref()
            .and_then(|p| p.current())
            .is_some_and(|current| current.name == crate::color::SYSTEM_NAME)
        {
            self.show_palette(self.cfg.palette_for(&t));
        }
    }

    pub(super) fn apply_config(&mut self, cfg: &Config, fonts: Option<Fonts>) {
        self.picker = None;
        self.commands = None;
        self.selection = None;
        self.search = None;
        if let Some(fonts) = fonts { self.fonts = fonts; }
        self.fonts.set_line_height(cfg.line_height);
        self.fonts.set_ligatures(cfg.ligatures);
        self.base_font_size = cfg.font_size;
        let renderer_changed = self.cfg.software != cfg.software;
        self.cfg = cfg.clone();
        self.set_display_scale(self.scale);
        self.renderer.invalidate_layouts();
        self.renderer.minimum_contrast = cfg.minimum_contrast;
        self.renderer.rtl_align = cfg.rtl_align;
        self.atlas_generation = u64::MAX;
        self.term.bidi_mode = cfg.bidi_mode;
        self.term.grid.max_scrollback = cfg.scrollback;
        let excess = self.term.grid.scrollback.len().saturating_sub(cfg.scrollback);
        self.term.grid.scrollback.drain(..excess);
        self.scroll_to(self.scroll.pos.min(self.scroll_max()));
        self.epoch += 1;
        self.show_palette(cfg.palette.clone());
        self.reflow();
        self.notify(if renderer_changed {
            "Settings reloaded; renderer changes apply to new windows"
        } else { "Settings reloaded" });
    }

    /// Draw with `p` from the next frame, title bar included.
    pub(super) fn show_palette(&mut self, p: crate::color::Palette) {
        if let Some(w) = &self.window {
            w.set_theme(Some(window_theme(&p)));
        }
        self.term.set_palette(p);
        self.needs_redraw = true;
        // A program that asked (mode 2031) hears about the change now, not
        // whenever the shell next writes something.
        if !self.term.replies.is_empty() {
            let replies = std::mem::take(&mut self.term.replies);
            self.write_pty(&replies);
        }
    }

    pub(super) fn set_font_size(&mut self, size: f32) {
        self.cfg.font_size = size.clamp(6.0, 72.0);
        self.fonts.set_size(self.cfg.font_size * self.scale);
        self.reflow();
    }

    pub(super) fn set_display_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.fonts.set_size(self.cfg.font_size * scale);
        self.renderer.pad_x = (self.cfg.padding_x * scale).round();
        self.renderer.pad_y = (self.cfg.padding_y * scale).round();
    }

    /// Show a notification a program asked for. In a window the user is
    /// looking at, a notice is enough; otherwise it goes to the desktop, at
    /// most one a second so a runaway program cannot flood it, and the window
    /// asks for attention.
    pub(super) fn show_notification(&mut self, n: crate::term::Notification) {
        let title = if !n.title.is_empty() {
            n.title
        } else if self.term.title != "alef-term" && !self.term.title.is_empty() {
            self.term.title.clone()
        } else {
            "Alef".to_string()
        };
        if self.focused {
            let text = if n.body.is_empty() { title } else { format!("{title}: {}", n.body) };
            self.notify(text.replace('\n', " "));
            return;
        }
        let now = std::time::Instant::now();
        if self.notified_at.is_some_and(|t| now.duration_since(t) < std::time::Duration::from_secs(1)) {
            log::debug!("dropping a notification: more than one a second");
            return;
        }
        self.notified_at = Some(now);
        crate::notify::show(&title, &n.body);
        self.request_attention();
    }

    /// Mark the window as wanting attention: the dock bounces on macOS, and
    /// the task bar highlights it on Linux. Focusing the window clears it.
    pub(super) fn request_attention(&self) {
        if let Some(window) = &self.window {
            window.request_user_attention(Some(winit::window::UserAttentionType::Informational));
        }
    }

    pub(super) fn notify(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), std::time::Instant::now() + std::time::Duration::from_secs(4)));
        self.needs_redraw = true;
    }
}
