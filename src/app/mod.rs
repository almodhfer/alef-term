//! Windows, tabs and the event loop. Each session is a [`Pane`]; what it does
//! with keys, the pointer, drawing and so on is in the files beside this one.

mod draw;
mod keyboard;
mod mouse;
mod overlays;
mod pane;
mod paste;
mod scrolling;
mod tab_bar;

use draw::Profile;
use crate::color::{find_theme, Theme};
use crate::commands::CommandPalette;
use crate::font::Fonts;
use crate::frame::FramePacer;
use crate::gpu::Gpu;
use crate::picker::ThemePicker;
use crate::pty::Pty;
use crate::render::Renderer;
use crate::search::{Index, Search};
use crate::selection::{Selection, Span};
use crate::shortcuts::{Platform, PLATFORM};
use crate::term::{BidiMode, CursorShape, Terminal, Vt};
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

/// A pointer position resolved into grid coordinates.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Hit {
    /// Row within the visible viewport, which is what an application is told.
    row: usize,
    /// Absolute line across scrollback and screen, which is what a selection
    /// anchors to.
    line: usize,
    /// Logical cell, mapped back through the row's visual order.
    cell: usize,
}

/// Woken by the PTY reader thread so the UI redraws without polling.
#[derive(Debug, Clone, Copy)]
pub struct Wake;

#[derive(Clone)]
pub struct Config {
    /// Monospace and Arabic families to try first; `None` uses the built-in
    /// preference lists.
    pub font: Option<String>,
    pub arabic_font: Option<String>,
    pub font_size: f32,
    /// `None` derives the Arabic scale from font metrics.
    pub arabic_scale: Option<f32>,
    pub line_height: f32,
    /// Insets in logical pixels, scaled with the display's backing scale.
    pub padding_x: f32,
    pub padding_y: f32,
    pub bidi_mode: BidiMode,
    pub rtl_align: bool,
    pub copy_on_select: bool,
    pub ligatures: bool,
    /// macOS window tabs; when false, tabs share one window and its own bar.
    pub native_tabs: bool,
    pub minimum_contrast: f32,
    pub working_directory: Option<String>,
    /// Reapplied after reading the file on an explicit settings reload.
    pub cli_overrides: crate::config::File,
    pub startup_warning: Option<String>,
    pub scrollback: usize,
    pub cols: usize,
    pub rows: usize,
    /// Text written to the shell once it starts — handy for demos and for
    /// driving the terminal from a test.
    pub startup_cmd: Option<String>,
    /// How far a wheel notch or a trackpad gesture scrolls.
    pub wheel: crate::scroll::WheelTuning,
    /// Translate the wheel into arrow keys for full-screen programs that have
    /// not asked for mouse events. Useful for `less` and `man`; unwanted for
    /// anything that binds the arrows to something destructive.
    pub alternate_scroll: bool,
    /// Cursor look when the application has not asked for one.
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    /// Flash the window edge on BEL.
    pub visual_bell: bool,
    /// Flash the window edge, in green, when text reaches the clipboard.
    pub copy_flash: bool,
    pub palette: crate::color::Palette,
    /// The selected theme (`"system"` follows the live desktop palette).
    pub theme: Theme,
    /// The latest system/desktop theme, kept even while a built-in is selected
    /// so the picker can preview System and new windows start current.
    pub desktop_theme: Theme,
    pub colors: crate::color::Overrides,
    /// The configuration file, where a theme chosen in the picker is
    /// remembered. `None` keeps the choice for this run only.
    pub config_path: Option<std::path::PathBuf>,
    /// Draw on the CPU even when a GPU is available.
    pub software: bool,
}

/// Where frames go: the GPU compositor, or the software canvas presented
/// through softbuffer when there is no usable GPU or the user asked for it.
enum Output {
    Gpu(Gpu),
    Software(softbuffer::Surface<Arc<Window>, Arc<Window>>),
}

impl Default for Config {
    fn default() -> Self {
        let desktop_theme = crate::desktop::initial_theme();
        let theme = if cfg!(target_os = "linux") {
            desktop_theme
        } else {
            *crate::color::default_theme()
        };
        Config {
            font: None,
            arabic_font: None,
            font_size: 15.0,
            arabic_scale: None,
            line_height: 1.0,
            padding_x: 12.0,
            padding_y: 10.0,
            bidi_mode: BidiMode::default(),
            rtl_align: false,
            copy_on_select: false,
            ligatures: true,
            native_tabs: true,
            minimum_contrast: 4.5,
            working_directory: None,
            cli_overrides: Default::default(),
            startup_warning: None,
            scrollback: 10_000,
            cols: 96,
            rows: 28,
            startup_cmd: None,
            wheel: Default::default(),
            alternate_scroll: true,
            cursor_shape: CursorShape::Bar,
            cursor_blink: false,
            visual_bell: true,
            copy_flash: true,
            palette: crate::color::Palette::from_theme(&theme),
            theme,
            desktop_theme,
            colors: Default::default(),
            config_path: None,
            software: std::env::var_os("ALEF_TERM_SOFTWARE").is_some(),
        }
    }
}

impl Config {
    /// `t`'s colours with the configuration file's overrides on top.
    pub fn palette_for(&self, t: &Theme) -> crate::color::Palette {
        let mut p = crate::color::Palette::from_theme(t);
        self.colors.apply(&mut p);
        p
    }

    pub fn set_theme(&mut self, t: &Theme) {
        self.theme = *t;
        self.palette = self.palette_for(t);
    }

    /// Whether the selected theme follows the desktop live.
    pub fn follows_desktop(&self) -> bool {
        self.theme.name == crate::color::SYSTEM_NAME
    }
}

/// Something a pane asks the application to do on its behalf.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Request {
    NewWindow,
    NewTab,
    Close,
    Quit,
    /// Switch every window to the named theme, and remember it.
    SetTheme(&'static str),
    SetArabicFont(crate::font::ArabicFont),
    Reload,
    /// Show the window's tab at this index. On Linux, where the application
    /// draws tabs itself, the tabs of a window share it.
    ShowTab(usize),
}

/// One window: its terminal, shell, fonts and everything drawn in it.
pub struct Pane {
    cfg: Config,
    base_font_size: f32,
    tab_group: String,
    session_title: String,
    occluded: bool,
    mouse_bypass: bool,
    /// The left button went down on a link, which was opened; its release
    /// belongs to that click too.
    link_click: bool,
    commands: Option<CommandPalette>,
    notice: Option<(String, std::time::Instant)>,
    /// Directory the shell starts in, for windows opened from another.
    start_dir: Option<String>,
    request: Option<Request>,
    window: Option<Arc<Window>>,
    output: Option<Output>,
    /// Font generation the GPU glyph atlas was built for.
    atlas_generation: u64,
    term: Terminal,
    vt: Vt,
    pty: Option<Pty>,
    fonts: Fonts,
    renderer: Renderer,
    proxy: EventLoopProxy<Wake>,
    modifiers: ModifiersState,
    scale: f32,
    focused: bool,
    selection: Option<Selection>,
    selecting: bool,
    mouse_at: Hit,
    /// Button currently held, for drag reporting.
    mouse_held: Option<u8>,
    /// Consecutive clicks on the same cell: 1, 2 or 3, and when the last was.
    clicks: u8,
    last_click: Option<(std::time::Instant, Hit)>,
    /// The link under the pointer while Cmd is held, and its target.
    hover_link: Option<(Span, String)>,
    /// The search bar, while open, and the index behind it.
    search: Option<Search>,
    search_index: Index,
    /// When output not yet searched may be, while the search bar is open.
    search_due: Option<std::time::Instant>,
    /// The theme picker, while open.
    picker: Option<ThemePicker>,
    /// Bumped whenever the terminal's content changes, so the search index
    /// knows when it is stale.
    epoch: u64,
    clipboard: Option<arboard::Clipboard>,
    needs_redraw: bool,
    exited: bool,
    /// Withholds frames while an application is mid-update (mode 2026).
    frame_hold: crate::frame_hold::FrameHold,
    scroll: crate::scroll::Scroller,
    /// Fractional wheel movement not yet worth a whole line. Trackpads deliver
    /// deltas far smaller than a row; without carrying the remainder, either
    /// nothing ever fires or every tiny event fires a full line.
    wheel_remainder: f32,
    last_frame: Option<std::time::Instant>,
    scrollbar_fade: f32,
    frames: FramePacer,
    pty_pending: bool,
    refresh_millihertz: Option<u32>,
    /// Frame timing, enabled with `ALEF_TERM_PROFILE=1`.
    profile: Option<Profile>,
    /// Cursor blink: the current phase and when it next flips. Typing resets
    /// the phase to visible, so the cursor never vanishes under the fingers.
    blink_on: bool,
    blink_at: std::time::Instant,
    /// When the last bell rang, for the flash.
    bell_at: Option<std::time::Instant>,
    /// When text was last copied, for the flash.
    copied_at: Option<std::time::Instant>,
    /// When the last desktop notification went out, for rate limiting.
    notified_at: Option<std::time::Instant>,
    /// Titles of the tabs in this window and which one is on show, while it
    /// has more than one; set by the application.
    tabs: Option<(Vec<String>, usize)>,
    /// Where the pointer is, in physical pixels.
    pointer: PhysicalPosition<f64>,
}

/// The application: one pane per window.
pub struct App {
    cfg: Config,
    proxy: EventLoopProxy<Wake>,
    panes: Vec<Pane>,
    desktop: Option<crate::desktop::Watcher>,
    next_group: u64,
    next_session: u64,
}

impl App {
    fn reload_settings(&mut self) -> anyhow::Result<()> {
        let cfg = crate::config::reload(&self.cfg)?;
        // Prepare every fallible part before changing any running window.
        let fonts = self.panes.iter().map(|pane| {
            if pane.cfg.font != cfg.font || pane.cfg.arabic_font != cfg.arabic_font
                || pane.cfg.arabic_scale != cfg.arabic_scale {
                Fonts::with_families(cfg.font_size * pane.scale, cfg.arabic_scale,
                    cfg.font.as_deref(), cfg.arabic_font.as_deref()).map(Some)
            } else { Ok(None) }
        }).collect::<anyhow::Result<Vec<_>>>()?;
        for (pane, fonts) in self.panes.iter_mut().zip(fonts) { pane.apply_config(&cfg, fonts); }
        self.cfg = cfg;
        Ok(())
    }

    fn set_arabic_font(&mut self, choice: crate::font::ArabicFont) -> anyhow::Result<()> {
        let family = choice.family();
        let fonts = self.panes.iter().map(|pane| {
            let fonts = Fonts::with_families(pane.cfg.font_size * pane.scale,
                pane.cfg.arabic_scale, pane.cfg.font.as_deref(), Some(family))?;
            if fonts.arabic_family != family {
                return Err(anyhow::anyhow!("{family} is not installed"));
            }
            Ok(fonts)
        }).collect::<anyhow::Result<Vec<_>>>()?;
        self.cfg.arabic_font = Some(family.to_string());
        for (pane, fonts) in self.panes.iter_mut().zip(fonts) {
            pane.apply_arabic_font(family, fonts);
        }
        if let Some(path) = &self.cfg.config_path {
            if let Err(error) = crate::config::save_arabic_font(path, family) {
                log::warn!("could not save Arabic font: {error:#}");
                for pane in &mut self.panes { pane.notify(format!("{family} active; could not save settings")); }
            }
        }
        Ok(())
    }

    pub fn new(cfg: Config, proxy: EventLoopProxy<Wake>) -> anyhow::Result<App> {
        // Fail early on what every pane needs, before the event loop starts.
        Fonts::with_families(cfg.font_size, cfg.arabic_scale, cfg.font.as_deref(), cfg.arabic_font.as_deref())?;
        let wake_proxy = proxy.clone();
        let desktop = crate::desktop::Watcher::start(move || {
            let _ = wake_proxy.send_event(Wake);
        });
        Ok(App { cfg, proxy, panes: Vec::new(), desktop, next_group: 0, next_session: 0 })
    }

    fn apply_desktop_theme(&mut self, theme: Theme) {
        self.cfg.desktop_theme = theme;
        if self.cfg.follows_desktop() {
            self.cfg.set_theme(&theme);
        }
        for pane in &mut self.panes {
            pane.desktop_theme_changed(theme);
        }
    }

    /// Panes sharing pane `i`'s window, in tab order.
    fn tabs_of(&self, i: usize) -> Vec<usize> {
        let id = self.panes[i].window_id();
        (0..self.panes.len()).filter(|&j| self.panes[j].window_id() == id).collect()
    }

    /// Tell each pane about the tabs in its window, for the tab bar. A window
    /// with one tab has no bar.
    fn refresh_tabs(&mut self) {
        for i in 0..self.panes.len() {
            let tabs = self.tabs_of(i);
            let bar = (tabs.len() > 1).then(|| {
                let titles = tabs.iter().map(|&j| self.panes[j].tab_title()).collect();
                let active = tabs.iter().position(|&j| self.panes[j].output.is_some()).unwrap_or(0);
                (titles, active)
            });
            self.panes[i].set_tabs(bar);
        }
    }

    /// Show tab `to` in place of `from`, in the same window: the surface moves
    /// across, and so do focus and the modifier keys held.
    fn switch_tab(&mut self, from: usize, to: usize) {
        if from == to || self.panes[from].output.is_none() {
            return;
        }
        let output = self.panes[from].output.take();
        let (focused, modifiers, occluded) = (self.panes[from].focused, self.panes[from].modifiers, self.panes[from].occluded);
        let scale = self.panes[from].scale;
        // A button still held is released over the other tab.
        self.panes[from].end_drag();
        if focused {
            self.panes[from].set_focus(false);
        }
        let pane = &mut self.panes[to];
        pane.output = output;
        // Glyph ids are numbered per pane, so the atlas holds another pane's.
        pane.atlas_generation = u64::MAX;
        pane.modifiers = modifiers;
        pane.occluded = occluded;
        if focused {
            pane.set_focus(true);
        }
        // The window may have been resized, or moved to a screen with another
        // scale, while this tab was hidden.
        if pane.scale != scale {
            pane.set_display_scale(scale);
        }
        pane.reflow();
        if let Some(w) = &pane.window {
            w.request_redraw();
        }
    }

    /// Open a tab in pane `i`'s window, just after it, and show it.
    fn open_tab(&mut self, i: usize, start_dir: Option<String>) {
        let Some(win) = self.panes[i].window.clone() else { return };
        if self.panes[i].output.is_none() {
            return;
        }
        let mut cfg = self.cfg.clone();
        cfg.startup_cmd = None;
        cfg.startup_warning = None;
        let start_dir = start_dir.or_else(|| cfg.working_directory.clone());
        let mut pane = match Pane::new(cfg, self.proxy.clone(), start_dir) {
            Ok(pane) => pane,
            Err(e) => {
                self.panes[i].notify(format!("Cannot open a tab: {e}"));
                return;
            }
        };
        self.next_session += 1;
        pane.session_title = format!("Shell {}", self.next_session);
        pane.tab_group = self.panes[i].tab_group.clone();
        // Lay the new shell out below the bar that is about to appear.
        pane.tabs = Some((Vec::new(), 0));
        pane.set_display_scale(win.scale_factor() as f32);
        pane.atlas_generation = u64::MAX;
        let output = self.panes[i].output.take();
        pane.start(win, output.expect("checked above"));
        if pane.exited {
            self.panes[i].output = pane.output.take();
            self.panes[i].needs_redraw = true;
            return;
        }
        let (focused, modifiers) = (self.panes[i].focused, self.panes[i].modifiers);
        if focused {
            self.panes[i].set_focus(false);
        }
        pane.focused = focused;
        pane.modifiers = modifiers;
        self.panes.insert(i + 1, pane);
        self.refresh_tabs();
    }

    /// Close pane `i`. A tab on show first hands the window to a neighbour,
    /// so the window stays open while it has tabs.
    fn close_pane(&mut self, i: usize) {
        let tabs = self.tabs_of(i);
        if tabs.len() > 1 && self.panes[i].output.is_some() {
            let at = tabs.iter().position(|&j| j == i).unwrap_or(0);
            let next = if at + 1 < tabs.len() { tabs[at + 1] } else { tabs[at - 1] };
            self.switch_tab(i, next);
        }
        self.panes.remove(i);
        self.refresh_tabs();
    }

    fn open_pane(&mut self, el: &ActiveEventLoop, start_dir: Option<String>, tab_group: Option<String>) {
        let like = tab_group.as_ref().and_then(|group| {
            let pane = self.panes.iter().find(|p| &p.tab_group == group && p.window.is_some())?;
            pane.window.as_ref().map(|w| w.inner_size())
        });
        let group = tab_group.unwrap_or_else(|| {
            self.next_group += 1;
            format!("alef-term-{}-{}", std::process::id(), self.next_group)
        });
        let mut cfg = self.cfg.clone();
        // A startup command belongs to the first window only.
        cfg.startup_cmd = self.cfg.startup_cmd.take();
        cfg.startup_warning = self.cfg.startup_warning.take();
        let start_dir = start_dir.or_else(|| cfg.working_directory.clone());
        match Pane::new(cfg, self.proxy.clone(), start_dir) {
            Ok(mut pane) => {
                pane.tab_group = group;
                self.next_session += 1;
                pane.session_title = format!("Shell {}", self.next_session);
                pane.open(el, like);
                if !pane.exited {
                    self.panes.push(pane);
                }
            }
            Err(e) => eprintln!("alef-term: cannot open a window: {e:#}"),
        }
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.panes.is_empty() {
            self.open_pane(el, None, None);
            if self.panes.is_empty() {
                el.exit();
            }
        }
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, _: Wake) {
        // Output is drained once in about_to_wait, after input events have
        // been delivered. A wake must not itself start another parse/redraw.
        if let Some(theme) = self.desktop.as_ref().and_then(|w| w.take()) {
            self.apply_desktop_theme(theme);
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::CloseRequested) {
            // The window's close button closes every tab in it.
            self.panes.retain(|p| p.window_id() != Some(id));
            self.refresh_tabs();
            if self.panes.is_empty() {
                el.exit();
            }
            return;
        }
        // Events go to the tab on show; the others in its window are hidden.
        let Some(i) = self.panes.iter().position(|p| p.window_id() == Some(id) && p.output.is_some()) else { return };
        self.panes[i].handle(event);
        match self.panes[i].request.take() {
            Some(Request::NewWindow) => {
                // A new window starts where this one's shell is.
                let dir = self.panes[i].term.cwd.clone();
                self.open_pane(el, dir, None);
            }
            Some(Request::NewTab) if PLATFORM == Platform::Linux || !self.cfg.native_tabs => {
                let dir = self.panes[i].term.cwd.clone();
                self.open_tab(i, dir);
            }
            Some(Request::ShowTab(index)) => {
                if let Some(&to) = self.tabs_of(i).get(index) {
                    self.switch_tab(i, to);
                    self.refresh_tabs();
                }
            }
            Some(Request::NewTab) => {
                let dir = self.panes[i].term.cwd.clone();
                let group = self.panes[i].tab_group.clone();
                self.open_pane(el, dir, Some(group));
            }
            Some(Request::Close) => {
                // Dropping the pane ends its shell, and closes its window
                // with its last tab.
                self.close_pane(i);
                if self.panes.is_empty() {
                    el.exit();
                }
            }
            Some(Request::Quit) => el.exit(),
            Some(Request::Reload) => {
                if let Err(error) = self.reload_settings() {
                    log::warn!("settings reload failed: {error:#}");
                    self.panes[i].notify(format!("Settings unchanged: {error}"));
                }
            }
            Some(Request::SetArabicFont(font)) => {
                if let Err(error) = self.set_arabic_font(font) {
                    self.panes[i].notify(format!("Font unchanged: {error}"));
                }
            }
            Some(Request::SetTheme(name)) => {
                let t = if crate::color::is_system_theme(name) {
                    self.cfg.desktop_theme
                } else {
                    let Some(t) = find_theme(name) else { return };
                    *t
                };
                // New windows start with it too.
                self.cfg.set_theme(&t);
                for pane in &mut self.panes {
                    pane.apply_theme(&t);
                }
                if let Some(path) = &self.cfg.config_path {
                    if let Err(e) = crate::config::save_theme(path, t.name) {
                        eprintln!("alef-term: could not save the theme: {e:#}");
                    }
                }
            }
            None => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let mut deadline: Option<std::time::Instant> = None;
        for pane in &mut self.panes {
            let due = pane.tick();
            if !pane.exited {
                deadline = match (deadline, due) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
            }
        }
        while let Some(i) = self.panes.iter().position(|p| p.exited) {
            self.close_pane(i);
        }
        // Titles change as programs set them, in hidden tabs too.
        self.refresh_tabs();
        if self.panes.is_empty() {
            el.exit();
            return;
        }
        el.set_control_flow(match deadline {
            Some(due) => ControlFlow::WaitUntil(due),
            None => ControlFlow::Wait,
        });
    }
}
