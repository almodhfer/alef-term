//! Linux desktop and shell theme detection.
//!
//! Full terminal palettes come first (DMS/Dux, Caelestia, Quickshell, Noctalia,
//! pywal, and a flat `alef-term/theme.json` for matugen and other templates),
//! then the freedesktop portal's light/dark preference and accent, with GNOME,
//! KDE and GTK files as fallbacks. One bounded watcher follows changes live.

use crate::color::Theme;

#[cfg(not(target_os = "linux"))]
pub fn initial_theme() -> Theme {
    *crate::color::default_theme()
}

/// No-op on platforms whose appearance is not followed by this module.
#[cfg(not(target_os = "linux"))]
pub struct Watcher;

#[cfg(not(target_os = "linux"))]
impl Watcher {
    pub fn start(_wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        None
    }
    pub fn take(&self) -> Option<Theme> {
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::color::{find_theme, mix, refresh_search, system_theme, with_accent, Rgb, SYSTEM_NAME};
    use serde_json::Value;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::Duration;

    const POLL: Duration = Duration::from_secs(2);
    const PORTAL_TIMEOUT: Duration = Duration::from_millis(500);
    const COMMAND_TIMEOUT: Duration = Duration::from_millis(800);
    const MAX_FILE: u64 = 256 * 1024;

    struct Env {
        config: Option<PathBuf>,
        state: Option<PathBuf>,
        cache: Option<PathBuf>,
        desktop: String,
        no_config_home: Option<PathBuf>,
        no_state_home: Option<PathBuf>,
    }

    impl Env {
        fn current() -> Self {
            let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
            let xdg = |key: &str, fallback: &str| {
                std::env::var_os(key)
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| home.as_ref().map(|h| h.join(fallback)))
            };
            Env {
                config: xdg("XDG_CONFIG_HOME", ".config"),
                state: xdg("XDG_STATE_HOME", ".local/state"),
                cache: xdg("XDG_CACHE_HOME", ".cache"),
                no_config_home: std::env::var_os("NOCTALIA_CONFIG_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| xdg("XDG_CONFIG_HOME", ".config")),
                no_state_home: std::env::var_os("NOCTALIA_STATE_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| xdg("XDG_STATE_HOME", ".local/state")),
                desktop: std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            }
        }
    }

    fn read_small(path: &Path) -> Option<String> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_FILE {
            return None;
        }
        std::fs::read_to_string(path).ok()
    }

    fn parse_hex(text: &str) -> Option<Rgb> {
        let h = text.trim().trim_start_matches('#');
        if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        Some(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }

    fn is_dark(c: Rgb) -> bool {
        0.2126 * c.0 as f32 + 0.7152 * c.1 as f32 + 0.0722 * c.2 as f32 <= 128.0
    }

    fn value_color(v: &Value) -> Option<Rgb> {
        parse_hex(v.as_str()?)
    }

    fn color_at(v: &Value, keys: &[&str]) -> Option<Rgb> {
        keys.iter().find_map(|key| v.get(*key).and_then(value_color))
    }

    fn dark_base() -> Theme {
        *find_theme("dark").expect("dark built in")
    }

    fn light_base() -> Theme {
        *find_theme("light").expect("light built in")
    }

    fn system_from_builtin(dark: bool) -> Theme {
        let mut t = if dark { dark_base() } else { light_base() };
        t.name = SYSTEM_NAME;
        t.title = "System";
        t
    }

    fn fallback_fg(dark: bool) -> Rgb {
        if dark {
            Rgb(0xe6, 0xea, 0xf0)
        } else {
            Rgb(0x20, 0x24, 0x2c)
        }
    }

    fn fallback_selection(bg: Rgb, accent: Rgb) -> Rgb {
        let s = mix(bg, accent, 96);
        if s == bg { mix(accent, if is_dark(bg) { Rgb(255, 255, 255) } else { Rgb(0, 0, 0) }, 80) } else { s }
    }

    /// A Material-style palette: Alef's dark/light base plus the shell's
    /// background, foreground and accent.
    fn material_theme(v: &Value) -> Option<Theme> {
        let bg = color_at(v, &["background", "bg", "surface", "mSurface", "surfaceContainerLowest"]);
        let fg = color_at(v, &[
            "foreground", "fg", "text", "on_background", "onBackground", "on_surface", "mOnSurface",
            "onSurface", "surfaceText",
        ]);
        let accent = color_at(v, &["accent", "primary", "mPrimary", "primaryFixed", "surface_tint", "surfaceTint"]);
        if bg.is_none() && fg.is_none() && accent.is_none() {
            return None;
        }
        let dark = bg.map(is_dark).unwrap_or(true);
        let mut t = system_from_builtin(dark);
        if let Some(bg) = bg {
            t.bg = bg;
            t.fg = fg.unwrap_or_else(|| fallback_fg(dark));
        } else if let Some(fg) = fg {
            t.fg = fg;
        }
        let selection = color_at(v, &[
            "selection_bg", "selection_background", "selectionBg", "selectionBackground",
            "primary_container", "primaryContainer", "mPrimaryContainer", "surface_container_high",
            "surfaceContainerHigh", "surface_variant", "mSurfaceVariant",
        ]);
        let cursor = color_at(v, &["cursor"]);
        if let Some(accent) = accent {
            t = with_accent(t, accent);
        }
        if let Some(sel) = selection {
            t.selection_bg = sel;
        }
        if let Some(cursor) = cursor {
            t.cursor = cursor;
        }
        refresh_search(&mut t);
        Some(t)
    }

    fn ansi_from_terminal(term: &Value) -> Option<[Rgb; 16]> {
        let normal = term.get("normal")?;
        let bright = term.get("bright")?;
        let names = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
        let mut ansi = [Rgb(0, 0, 0); 16];
        for (i, name) in names.iter().enumerate() {
            ansi[i] = normal.get(*name).and_then(value_color)?;
            ansi[i + 8] = bright.get(*name).and_then(value_color)?;
        }
        Some(ansi)
    }

    fn theme_from_terminal(term: &Value, outer: &Value) -> Option<Theme> {
        let ansi = ansi_from_terminal(term)?;
        let bg = color_at(term, &["background"]).or_else(|| color_at(outer, &["background", "bg", "surface"]))?;
        let dark = is_dark(bg);
        let fg = color_at(term, &["foreground"])
            .or_else(|| color_at(outer, &["foreground", "fg", "text", "on_background", "on_surface", "surfaceText"]))
            .unwrap_or_else(|| fallback_fg(dark));
        let accent = color_at(outer, &["accent", "primary"]).unwrap_or(ansi[4]);
        let cursor = color_at(term, &["cursor"]).unwrap_or(accent);
        let selection = color_at(term, &["selection_bg", "selection_background", "selectionBg"])
            .or_else(|| color_at(outer, &["primary_container", "surface_variant"]))
            .unwrap_or_else(|| fallback_selection(bg, accent));
        Some(system_theme(ansi, fg, bg, cursor, selection))
    }

    fn parse_ansi_array(v: Option<&Value>) -> Option<[Rgb; 16]> {
        let arr = v?.as_array()?;
        if arr.len() < 16 {
            return None;
        }
        let mut ansi = [Rgb(0, 0, 0); 16];
        for (i, item) in ansi.iter_mut().enumerate() {
            *item = value_color(&arr[i])?;
        }
        Some(ansi)
    }

    /// `~/.config/alef-term/theme.json` (matugen and other templates).
    fn parse_theme_json(text: &str) -> Option<Theme> {
        let v: Value = serde_json::from_str(text).ok()?;
        if !v.is_object() {
            return None;
        }
        if v.get("dark").is_some() || v.get("light").is_some() {
            return parse_variants(&v, v.get("mode").and_then(Value::as_str));
        }
        if let Some(term) = v.get("terminal") {
            if let Some(t) = theme_from_terminal(term, &v) {
                return Some(t);
            }
        }
        let bg = color_at(&v, &["background", "bg", "surface"]);
        let fg = color_at(&v, &["foreground", "fg", "text", "on_background", "on_surface"]);
        let accent = color_at(&v, &["accent", "primary"]);
        if let (Some(ansi), Some(bg), Some(fg)) = (parse_ansi_array(v.get("ansi")), bg, fg) {
            let cursor = color_at(&v, &["cursor"]).unwrap_or_else(|| accent.unwrap_or(ansi[4]));
            let selection = color_at(&v, &["selection_background", "selection_bg"])
                .unwrap_or_else(|| fallback_selection(bg, accent.unwrap_or(ansi[4])));
            return Some(system_theme(ansi, fg, bg, cursor, selection));
        }
        material_theme(&v)
    }

    fn parse_variants(v: &Value, mode: Option<&str>) -> Option<Theme> {
        let dark = match mode.map(|m| m.trim().to_ascii_lowercase()) {
            Some(m) if m == "light" => false,
            Some(m) if m == "dark" => true,
            _ => true,
        };
        let variant = v
            .get(if dark { "dark" } else { "light" })
            .or_else(|| v.get(if dark { "light" } else { "dark" }))?;
        if let Some(term) = variant.get("terminal") {
            if let Some(t) = theme_from_terminal(term, variant) {
                return Some(t);
            }
        }
        // Noctalia v2 exposes a nested terminal block, or a plain token map.
        material_theme(variant)
    }

    fn parse_dms(text: &str) -> Option<Theme> {
        let v: Value = serde_json::from_str(text).ok()?;
        let colors = v.get("colors")?;
        let hint = v.get("mode").and_then(Value::as_str);
        let mut dark = match hint {
            Some("light") => false,
            Some("dark") => true,
            _ => true,
        };
        let c = colors
            .get(if dark { "dark" } else { "light" })
            .or_else(|| colors.get("dark"))
            .or_else(|| colors.get("light"))?;
        let bg = color_at(c, &["background", "surface"]);
        if hint.is_none() {
            if let Some(bg) = bg {
                dark = is_dark(bg);
            }
        }
        let bg = bg.unwrap_or_else(|| if dark { Rgb(0x14, 0x16, 0x1b) } else { Rgb(0xfa, 0xfa, 0xf7) });
        let fg = color_at(c, &["on_surface", "onSurface", "on_background", "onBackground", "surfaceText"])
            .unwrap_or_else(|| fallback_fg(dark));
        let accent = color_at(c, &["primary", "surface_tint"]);
        let cursor = accent.unwrap_or(fg);
        let selection = color_at(c, &["primary_container", "surface_variant", "secondary_container"])
            .unwrap_or_else(|| fallback_selection(bg, accent.unwrap_or(fg)));
        if let Some(dank) = v.get("dank16") {
            if let Some(ansi) = parse_dank16(dank, if dark { "dark" } else { "light" }) {
                return Some(system_theme(ansi, fg, bg, cursor, selection));
            }
        }
        material_theme(c)
    }

    fn parse_dank16(v: &Value, mode: &str) -> Option<[Rgb; 16]> {
        let mut ansi = [Rgb(0, 0, 0); 16];
        for (i, item) in ansi.iter_mut().enumerate() {
            let key = format!("color{i}");
            let entry = v.get(&key)?;
            let color = entry.get(mode)
                .or_else(|| entry.get("default"))
                .or_else(|| entry.get("dark"))
                .or_else(|| entry.get("light"))
                .and_then(value_color)?;
            *item = color;
        }
        Some(ansi)
    }

    fn parse_caelestia(text: &str) -> Option<Theme> {
        let v: Value = serde_json::from_str(text).ok()?;
        let colours = v.get("colours")?;
        let bg = color_at(colours, &["background", "surface"]);
        let hint = v.get("mode").and_then(Value::as_str);
        let dark = match hint {
            Some("light") => false,
            Some("dark") => true,
            _ => bg.map(is_dark).unwrap_or(true),
        };
        if let Some(ansi) = parse_terms(colours) {
            let bg = bg.unwrap_or_else(|| if dark { Rgb(0x14, 0x16, 0x1b) } else { Rgb(0xfa, 0xfa, 0xf7) });
            let fg = color_at(colours, &[
                "onBackground", "on_background", "onSurface", "on_surface", "foreground",
            ]).unwrap_or_else(|| fallback_fg(is_dark(bg)));
            let accent = color_at(colours, &["primary"]).unwrap_or(ansi[4]);
            let cursor = color_at(colours, &["primary"]).unwrap_or(accent);
            let selection = color_at(colours, &[
                "primaryContainer", "primary_container", "surfaceVariant", "surface_variant",
            ]).unwrap_or_else(|| fallback_selection(bg, accent));
            return Some(system_theme(ansi, fg, bg, cursor, selection));
        }
        material_theme(colours)
    }

    fn parse_terms(v: &Value) -> Option<[Rgb; 16]> {
        let mut ansi = [Rgb(0, 0, 0); 16];
        for (i, item) in ansi.iter_mut().enumerate() {
            let key = format!("term{i}");
            *item = v.get(&key).and_then(value_color)?;
        }
        Some(ansi)
    }

    fn parse_pywal(text: &str) -> Option<Theme> {
        let v: Value = serde_json::from_str(text).ok()?;
        let colors = v.get("colors").unwrap_or(&v);
        let mut ansi = [Rgb(0, 0, 0); 16];
        for (i, item) in ansi.iter_mut().enumerate() {
            let key = format!("color{i}");
            *item = colors.get(&key).or_else(|| v.get(&key)).and_then(value_color)?;
        }
        let special = v.get("special");
        let bg = special.and_then(|s| color_at(s, &["background"]))
            .unwrap_or_else(|| if is_dark(ansi[0]) { ansi[0] } else { ansi[15] });
        let fg = special.and_then(|s| color_at(s, &["foreground"]))
            .unwrap_or_else(|| if is_dark(bg) { ansi[15] } else { ansi[0] });
        let cursor = special.and_then(|s| color_at(s, &["cursor"])).unwrap_or(ansi[4]);
        let selection = fallback_selection(bg, ansi[4]);
        Some(system_theme(ansi, fg, bg, cursor, selection))
    }

    /// Noctalia's custom palette file (v2 and v1 `m*` keys) or token map.
    fn parse_noctalia_palette(text: &str, mode: Option<&str>) -> Option<Theme> {
        let v: Value = serde_json::from_str(text).ok()?;
        if v.get("dark").is_some() || v.get("light").is_some() {
            return parse_variants(&v, mode);
        }
        material_theme(&v)
    }

    /// Read `[theme]` values from Noctalia's config/state toml files.
    fn noctalia_settings(env: &Env) -> Option<(Option<String>, Option<String>, Option<String>)> {
        let mut values: HashMap<String, String> = HashMap::new();
        let mut files: Vec<PathBuf> = Vec::new();
        if let Some(dir) = &env.no_config_home {
            let dir = dir.join("noctalia");
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                        files.push(path);
                    }
                }
            }
        }
        if let Some(dir) = &env.no_state_home {
            let path = dir.join("noctalia/settings.toml");
            if path.is_file() {
                files.push(path);
            }
        }
        files.sort();
        for path in files {
            let Some(text) = read_small(&path) else { continue };
            let Ok(doc) = text.parse::<toml::Value>() else { continue };
            let Some(theme) = doc.get("theme").and_then(|t| t.as_table()) else { continue };
            for key in ["source", "custom_palette", "mode"] {
                if let Some(value) = theme.get(key).and_then(|v| v.as_str()) {
                    values.insert(key.to_string(), value.trim().to_string());
                }
            }
        }
        if values.is_empty() {
            return None;
        }
        Some((
            values.get("source").cloned(),
            values.get("custom_palette").cloned(),
            values.get("mode").cloned(),
        ))
    }

    fn noctalia_theme(env: &Env, dark_hint: Option<bool>) -> Option<Theme> {
        let (source, custom, mode) = noctalia_settings(env)?;
        if source.as_deref() != Some("custom") {
            return None;
        }
        let name = custom?;
        let dir = env.no_config_home.as_ref()?.join("noctalia");
        let candidates = [
            dir.join("palettes").join(format!("{name}.json")),
            dir.join("colorschemes").join(&name).join(format!("{name}.json")),
        ];
        let text = candidates.iter().find_map(|p| read_small(p))?;
        let mode = mode.as_deref();
        let mode = match mode {
            Some(m) if m.eq_ignore_ascii_case("light") => Some("light"),
            Some(m) if m.eq_ignore_ascii_case("dark") => Some("dark"),
            _ => dark_hint.map(|d| if d { "dark" } else { "light" }),
        };
        parse_noctalia_palette(&text, mode)
    }

    fn bounded_output(command: &mut std::process::Command) -> Option<String> {
        use std::io::Read;
        use std::process::Stdio;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = std::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    let mut out = String::new();
                    child.stdout.take()?.take(256).read_to_string(&mut out).ok()?;
                    return Some(out);
                }
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(Some(_)) => return None,
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }

    fn gsettings(args: &[&str]) -> Option<String> {
        bounded_output(std::process::Command::new("gsettings").args(args))
    }

    fn gnome_unquote(s: &str) -> &str {
        s.trim().trim_matches('\'')
    }

    fn gnome_named_accent(name: &str) -> Option<Rgb> {
        let rgb = match name {
            "" | "blue" => 0x3584e4,
            "teal" => 0x2190a4,
            "green" => 0x3a944a,
            "yellow" => 0xc88800,
            "orange" => 0xed5b00,
            "red" => 0xe62d42,
            "pink" => 0xd56199,
            "purple" => 0x9141ac,
            "slate" => 0x6f8396,
            _ => return None,
        };
        Some(Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
    }

    fn gnome_session(env: &Env) -> bool {
        let d = env.desktop.to_ascii_uppercase();
        ["GNOME", "UNITY", "BUDGIE"].iter().any(|name| d.contains(name))
    }

    fn gnome_accent(env: &Env) -> Option<Rgb> {
        if !gnome_session(env) {
            return None;
        }
        let out = gsettings(&["get", "org.gnome.desktop.interface", "accent-color"])?;
        gnome_named_accent(gnome_unquote(&out))
    }

    fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
        let mut inside = false;
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                inside = name == section;
            } else if inside {
                if let Some((k, v)) = line.split_once('=') {
                    if k.trim() == key {
                        return Some(v.trim().to_string());
                    }
                }
            }
        }
        None
    }

    fn parse_kde_color(text: &str) -> Option<Rgb> {
        let text = text.trim();
        if text.contains(',') {
            let mut parts = text.split(',').map(|p| p.trim().parse::<u8>().ok());
            let (r, g, b) = (parts.next()??, parts.next()??, parts.next()??);
            if parts.next().is_some() {
                return None;
            }
            return Some(Rgb(r, g, b));
        }
        parse_hex(text)
    }

    fn kde_theme(env: &Env) -> Option<(Option<Rgb>, Option<bool>)> {
        let text = read_small(&env.config.as_ref()?.join("kdeglobals"))?;
        let accent = ini_value(&text, "General", "AccentColor")
            .or_else(|| ini_value(&text, "Colors:Selection", "BackgroundNormal"))
            .and_then(|v| parse_kde_color(&v));
        let dark = ini_value(&text, "General", "ColorScheme")
            .or_else(|| ini_value(&text, "UiSettings", "ColorScheme"))
            .and_then(|name| {
                let lower = name.to_ascii_lowercase();
                if lower.contains("dark") {
                    Some(true)
                } else if lower.contains("light") {
                    Some(false)
                } else {
                    None
                }
            })
            .or_else(|| {
                ini_value(&text, "Colors:Window", "BackgroundNormal")
                    .and_then(|v| parse_kde_color(&v))
                    .map(is_dark)
            });
        Some((accent, dark))
    }

    fn gtk_dark(env: &Env) -> Option<bool> {
        let text = read_small(&env.config.as_ref()?.join("gtk-3.0/settings.ini"))?;
        let prefer = ini_value(&text, "Settings", "gtk-application-prefer-dark-theme");
        let name = ini_value(&text, "Settings", "gtk-theme-name");
        if name.as_deref().is_some_and(|n| n.to_ascii_lowercase().contains("dark"))
            || matches!(prefer.as_deref(), Some("true" | "1"))
        {
            return Some(true);
        }
        name.map(|_| false)
    }

    fn gsettings_dark(env: &Env) -> Option<bool> {
        let scheme = gsettings(&["get", "org.gnome.desktop.interface", "color-scheme"]);
        let scheme = scheme.as_deref().map(gnome_unquote);
        match scheme {
            Some("prefer-dark") => return Some(true),
            Some("prefer-light") => return Some(false),
            _ => {}
        }
        let desktop = env.desktop.to_ascii_uppercase();
        let schema = if desktop.contains("CINNAMON") {
            "org.cinnamon.desktop.interface"
        } else if desktop.contains("MATE") {
            "org.mate.interface"
        } else {
            "org.gnome.desktop.interface"
        };
        let gtk_theme = gsettings(&["get", schema, "gtk-theme"]);
        let gtk_theme = gtk_theme.as_deref().map(gnome_unquote);
        if let Some(name) = gtk_theme {
            if name.to_ascii_lowercase().contains("dark") {
                return Some(true);
            }
        }
        if gnome_session(env) || scheme.is_some() && gtk_theme.is_some() {
            Some(false)
        } else {
            None
        }
    }

    fn xfce_dark(env: &Env) -> Option<bool> {
        if !env.desktop.to_ascii_uppercase().contains("XFCE") {
            return None;
        }
        let out = bounded_output(std::process::Command::new("xfconf-query").args([
            "-c", "xsettings", "-p", "/Net/ThemeName",
        ]))?;
        Some(out.to_ascii_lowercase().contains("dark"))
    }

    fn accent_from_floats(r: f64, g: f64, b: f64) -> Option<Rgb> {
        let channel = |v: f64| (0.0..=1.0).contains(&v).then(|| (v * 255.0).round() as u8);
        Some(Rgb(channel(r)?, channel(g)?, channel(b)?))
    }

    struct Detector {
        env: Env,
        portal: Option<zbus::blocking::Connection>,
    }

    impl Detector {
        fn new() -> Self {
            Self { env: Env::current(), portal: None }
        }

        fn portal_read<T>(
            &mut self,
            key: &str,
            parse: impl FnOnce(zbus::zvariant::Value<'_>) -> Option<T>,
        ) -> Result<Option<T>, ()> {
            use zbus::zvariant::Value;
            if self.portal.is_none() {
                let conn = zbus::blocking::connection::Builder::session()
                    .ok()
                    .and_then(|b| b.method_timeout(PORTAL_TIMEOUT).build().ok());
                self.portal = conn;
            }
            let Some(conn) = self.portal.as_ref() else { return Err(()) };
            let reply = conn.call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Settings"),
                "ReadOne",
                &("org.freedesktop.appearance", key),
            );
            match reply {
                Ok(msg) => {
                    let body = msg.body();
                    let mut value: Value = match body.deserialize() {
                        Ok(v) => v,
                        Err(_) => return Ok(None),
                    };
                    while let Value::Value(inner) = value {
                        value = *inner;
                    }
                    Ok(parse(value))
                }
                Err(zbus::Error::MethodError(..)) => Ok(None),
                Err(_) => {
                    self.portal = None;
                    Err(())
                }
            }
        }

        fn portal_values(&mut self) -> (Option<bool>, Option<Rgb>) {
            let dark = match self.portal_read("color-scheme", |v| match v {
                zbus::zvariant::Value::U32(1) => Some(true),
                zbus::zvariant::Value::U32(0 | 2) => Some(false),
                zbus::zvariant::Value::I32(1) => Some(true),
                zbus::zvariant::Value::I32(0 | 2) => Some(false),
                _ => None,
            }) {
                Ok(Some(dark)) => Some(dark),
                _ => None,
            };
            let accent = match self.portal_read("accent-color", |v| {
                let (r, g, b) = <(f64, f64, f64)>::try_from(v).ok()?;
                accent_from_floats(r, g, b)
            }) {
                Ok(a) => a,
                Err(()) => None,
            };
            (dark, accent)
        }

        fn fallback_dark(&self) -> Option<bool> {
            if let Some(dark) = gsettings_dark(&self.env) {
                return Some(dark);
            }
            if let Some((_, Some(dark))) = kde_theme(&self.env) {
                return Some(dark);
            }
            if let Some(dark) = xfce_dark(&self.env) {
                return Some(dark);
            }
            gtk_dark(&self.env)
        }

        fn fallback_accent(&self) -> Option<Rgb> {
            gnome_accent(&self.env)
                .or_else(|| kde_theme(&self.env).and_then(|(accent, _)| accent))
                .or_else(|| {
                    let path = self.env.cache.as_ref()?.join("wal/colors.json");
                    let text = read_small(&path)?;
                    let v: Value = serde_json::from_str(&text).ok()?;
                    let special = v.get("special");
                    color_at(&v, &["color4"])
                        .or_else(|| v.get("colors").and_then(|c| c.get("color4")).and_then(value_color))
                        .or_else(|| special.and_then(|s| color_at(s, &["cursor"])))
                })
        }

        fn detect(&mut self) -> Theme {
            let config = self.env.config.clone();
            let state = self.env.state.clone();
            let cache = self.env.cache.clone();

            if let Some(path) = config.as_ref().map(|d| d.join("alef-term/theme.json")) {
                if let Some(t) = read_small(&path).and_then(|text| parse_theme_json(&text)) {
                    return t;
                }
            }
            // DMS and Dux.
            if let Some(cache) = &cache {
                for path in [cache.join("dms/dms-colors.json"), cache.join("DankMaterialShell/dms-colors.json")] {
                    if let Some(t) = read_small(&path).and_then(|text| parse_dms(&text)) {
                        return t;
                    }
                }
            }
            // Caelestia.
            if let Some(state) = &state {
                if let Some(t) = read_small(&state.join("caelestia/scheme.json"))
                    .and_then(|text| parse_caelestia(&text))
                {
                    return t;
                }
            }
            // Quickshell (end-4 / illogical-impulse generated material colors).
            if let Some(state) = &state {
                if let Some(t) = read_small(&state.join("quickshell/user/generated/colors.json"))
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok().as_ref().and_then(material_theme))
                {
                    return t;
                }
            }

            let (portal_dark, portal_accent) = self.portal_values();

            // Noctalia custom palettes (its templates or built-ins can also write
            // alef-term/theme.json above).
            if let Some(t) = noctalia_theme(&self.env, portal_dark) {
                return t;
            }

            // pywal.
            if let Some(cache) = &cache {
                if let Some(t) = read_small(&cache.join("wal/colors.json")).and_then(|text| parse_pywal(&text)) {
                    return t;
                }
            }

            let dark = portal_dark.or_else(|| self.fallback_dark()).unwrap_or(true);
            let accent = portal_accent.or_else(|| self.fallback_accent());
            let mut t = system_from_builtin(dark);
            if let Some(accent) = accent {
                t = with_accent(t, accent);
            }
            t
        }
    }

    /// The first desktop theme snapshot, cached for the process lifetime.
    pub fn initial_theme() -> Theme {
        static INITIAL: OnceLock<Theme> = OnceLock::new();
        *INITIAL.get_or_init(|| Detector::new().detect())
    }

    /// One background thread, one D-Bus connection, and a latest-value slot.
    pub struct Watcher {
        slot: Arc<Mutex<Option<Theme>>>,
        stop: Arc<(Mutex<bool>, Condvar)>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Watcher {
        pub fn start(wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
            let slot = Arc::new(Mutex::new(None));
            let stop = Arc::new((Mutex::new(false), Condvar::new()));
            let thread_slot = slot.clone();
            let thread_stop = stop.clone();
            let thread = std::thread::Builder::new()
                .name("alef-desktop-theme".into())
                .spawn(move || {
                    let mut detector = Detector::new();
                    let mut last: Option<Theme> = None;
                    loop {
                        let theme = detector.detect();
                        if last != Some(theme) {
                            if let Ok(mut slot) = thread_slot.lock() {
                                *slot = Some(theme);
                            }
                            last = Some(theme);
                            wake();
                        }
                        let (lock, cv) = &*thread_stop;
                        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        let (guard, _) = cv
                            .wait_timeout_while(guard, POLL, |stopped| !*stopped)
                            .unwrap_or_else(|e| e.into_inner());
                        if *guard {
                            break;
                        }
                    }
                })
                .ok()?;
            Some(Watcher { slot, stop, thread: Some(thread) })
        }

        pub fn take(&self) -> Option<Theme> {
            self.slot.lock().ok()?.take()
        }
    }

    impl Drop for Watcher {
        fn drop(&mut self) {
            let (lock, cv) = &*self.stop;
            if let Ok(mut stopped) = lock.lock() {
                *stopped = true;
                cv.notify_all();
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn dms_dark16_and_light_mode() {
            let text = r##"{
                "mode": "dark",
                "dank16": {
                    "color0": {"dark": "#111111", "light": "#eeeeee"},
                    "color1": {"dark": "#aa0000", "light": "#880000"},
                    "color2": {"dark": "#00aa00", "light": "#008800"},
                    "color3": {"dark": "#aaaa00", "light": "#888800"},
                    "color4": {"dark": "#0000aa", "light": "#000088"},
                    "color5": {"dark": "#aa00aa", "light": "#880088"},
                    "color6": {"dark": "#00aaaa", "light": "#008888"},
                    "color7": {"dark": "#aaaaaa", "light": "#888888"},
                    "color8": {"dark": "#555555", "light": "#777777"},
                    "color9": {"dark": "#ff5555", "light": "#aa0000"},
                    "color10": {"dark": "#55ff55", "light": "#00aa00"},
                    "color11": {"dark": "#ffff55", "light": "#aaaa00"},
                    "color12": {"dark": "#5555ff", "light": "#0000aa"},
                    "color13": {"dark": "#ff55ff", "light": "#aa00aa"},
                    "color14": {"dark": "#55ffff", "light": "#00aaaa"},
                    "color15": {"dark": "#ffffff", "light": "#000000"}
                },
                "colors": {
                    "dark": {"background": "#101010", "on_background": "#e0e0e0", "primary": "#123456", "primary_container": "#203040"},
                    "light": {"background": "#f0f0f0", "on_background": "#202020", "primary": "#654321"}
                }
            }"##;
            let t = parse_dms(text).unwrap();
            assert_eq!(t.name, SYSTEM_NAME);
            assert_eq!(t.bg, Rgb(0x10, 0x10, 0x10));
            assert_eq!(t.fg, Rgb(0xe0, 0xe0, 0xe0));
            assert_eq!(t.ansi[4], Rgb(0x00, 0x00, 0xaa));
            assert_eq!(t.cursor, Rgb(0x12, 0x34, 0x56));
            assert_eq!(t.selection_bg, Rgb(0x20, 0x30, 0x40));
            assert!(parse_dms(&text.replace("\"mode\": \"dark\"", "\"mode\": \"light\"")).unwrap().bg == Rgb(0xf0, 0xf0, 0xf0));
        }

        #[test]
        fn caelestia_state_uses_term_0_to_15() {
            let mut terms = String::new();
            for i in 0..16 {
                terms.push_str(&format!("\"term{i}\":\"{:02x}0000\",", i));
            }
            let text = format!(r##"{{
                "name":"test","flavour":"default","mode":"dark",
                "colours":{{"background":"101010","onBackground":"e0e0e0","primary":"336699","primaryContainer":"223344",{terms}"surface":"101010"}}
            }}"##);
            let t = parse_caelestia(&text).unwrap();
            assert_eq!(t.ansi[15], Rgb(0x0f, 0, 0));
            assert_eq!(t.bg, Rgb(0x10, 0x10, 0x10));
            assert_eq!(t.cursor, Rgb(0x33, 0x66, 0x99));
            assert_eq!(t.selection_bg, Rgb(0x22, 0x33, 0x44));
        }

        #[test]
        fn quickshell_material_tokens_apply_accent() {
            let text = r##"{
                "background":"#101010","on_background":"#eeeeee","primary":"#ff6600",
                "primary_container":"#402010","surface":"#101010"
            }"##;
            let t = parse_theme_json(text).unwrap();
            assert_eq!(t.bg, Rgb(0x10, 0x10, 0x10));
            assert_eq!(t.fg, Rgb(0xee, 0xee, 0xee));
            assert_eq!(t.cursor, Rgb(0xff, 0x66, 0x00));
            assert_eq!(t.ansi[4], Rgb(0xff, 0x66, 0x00));
            assert_eq!(t.selection_bg, Rgb(0x40, 0x20, 0x10));
        }

        #[test]
        fn pywal_full_palette_and_special_colors() {
            let text = r##"{
                "special":{"background":"#0a0a0a","foreground":"#f0f0f0","cursor":"#abcdef"},
                "colors":{
                    "color0":"#000000","color1":"#111111","color2":"#222222","color3":"#333333",
                    "color4":"#444444","color5":"#555555","color6":"#666666","color7":"#777777",
                    "color8":"#888888","color9":"#999999","color10":"#aaaaaa","color11":"#bbbbbb",
                    "color12":"#cccccc","color13":"#dddddd","color14":"#eeeeee","color15":"#ffffff"
                }
            }"##;
            let t = parse_pywal(text).unwrap();
            assert_eq!(t.bg, Rgb(0x0a, 0x0a, 0x0a));
            assert_eq!(t.fg, Rgb(0xf0, 0xf0, 0xf0));
            assert_eq!(t.cursor, Rgb(0xab, 0xcd, 0xef));
            assert_eq!(t.ansi[4], Rgb(0x44, 0x44, 0x44));
        }

        #[test]
        fn generic_theme_json_full_and_accent_fallback() {
            let ansi = (0..16).map(|i| format!("\"#{i:02x}{i:02x}{i:02x}\"")).collect::<Vec<_>>().join(",");
            let text = format!(r##"{{
                "background":"#010203","foreground":"#fefefe","cursor":"#ff0000",
                "selection":"#112233","ansi":[{ansi}]
            }}"##);
            let t = parse_theme_json(&text).unwrap();
            assert_eq!(t.bg, Rgb(1, 2, 3));
            assert_eq!(t.ansi[15], Rgb(15, 15, 15));
            let light = parse_theme_json(r##"{"background":"#fafafa","accent":"#0066cc"}"##).unwrap();
            assert_eq!(light.bg, Rgb(0xfa, 0xfa, 0xfa));
            assert!(!is_dark(light.bg));
            assert_eq!(light.ansi[4], Rgb(0x00, 0x66, 0xcc));
        }

        #[test]
        fn noctalia_v2_palette_and_generated_map() {
            let text = r##"{
                "version":2,
                "dark":{"primary":"#a6e22e","surface":"#272822","on_surface":"#f8f8f2",
                    "terminal":{"background":"#272822","foreground":"#f8f8f2","cursor":"#f8f8f2",
                        "selection_bg":"#444444",
                        "normal":{"black":"#111111","red":"#ff0000","green":"#00ff00","yellow":"#ffff00","blue":"#0000ff","magenta":"#ff00ff","cyan":"#00ffff","white":"#ffffff"},
                        "bright":{"black":"#555555","red":"#ff5555","green":"#55ff55","yellow":"#ffff55","blue":"#5555ff","magenta":"#ff55ff","cyan":"#55ffff","white":"#ffffff"}}},
                "light":{"primary":"#000000","surface":"#ffffff","on_surface":"#000000"}
            }"##;
            let t = parse_noctalia_palette(text, Some("dark")).unwrap();
            assert_eq!(t.bg, Rgb(0x27, 0x28, 0x22));
            assert_eq!(t.ansi[1], Rgb(0xff, 0, 0));
            assert_eq!(t.selection_bg, Rgb(0x44, 0x44, 0x44));
            let q = parse_noctalia_palette(r##"{"primary":"#123456","surface":"#ffffff","on_surface":"#000000"}"##, None).unwrap();
            assert_eq!(q.bg, Rgb(255, 255, 255));
            assert_eq!(q.cursor, Rgb(0x12, 0x34, 0x56));
        }

        #[test]
        fn portal_channels_and_named_accents() {
            assert_eq!(accent_from_floats(0.0, 0.5, 1.0), Some(Rgb(0, 128, 255)));
            assert_eq!(accent_from_floats(-1.0, 0.5, 0.5), None);
            assert_eq!(gnome_named_accent("blue"), Some(Rgb(0x35, 0x84, 0xe4)));
            assert_eq!(gnome_named_accent("default"), None);
        }

        #[test]
        fn accent_only_derives_cursor_selection_and_blues() {
            let mut t = system_from_builtin(true);
            let accent = Rgb(0x12, 0x34, 0x56);
            t = with_accent(t, accent);
            assert_eq!(t.cursor, accent);
            assert_eq!(t.ansi[4], accent);
            assert_ne!(t.ansi[12], accent);
            assert_ne!(t.selection_bg, t.bg);
            assert_eq!(t.search_bg, mix(t.bg, t.ansi[3], 72));
        }

        #[test]
        fn system_palette_stays_valid_for_built_in_invariants() {
            for dark in [true, false] {
                let t = system_from_builtin(dark);
                assert_eq!(t.name, SYSTEM_NAME);
                assert_ne!(t.selection_bg, t.bg);
                assert_ne!(t.search_bg, t.search_current_bg);
            }
        }

        #[test]
        fn file_sources_follow_priority() {
            let dir = std::env::temp_dir().join(format!("alef-desktop-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let config = dir.join("config");
            let cache = dir.join("cache");
            let state = dir.join("state");
            std::fs::create_dir_all(config.join("alef-term")).unwrap();
            std::fs::create_dir_all(cache.join("dms")).unwrap();
            std::fs::create_dir_all(cache.join("wal")).unwrap();
            std::fs::create_dir_all(&state).unwrap();
            let env = Env {
                config: Some(config.clone()),
                state: Some(state),
                cache: Some(cache.clone()),
                desktop: String::new(),
                no_config_home: Some(config.clone()),
                no_state_home: None,
            };
            std::fs::write(
                cache.join("dms/dms-colors.json"),
                r##"{"mode":"dark","colors":{"dark":{"background":"#222222","on_surface":"#dddddd","primary":"#112233"}}}"##,
            ).unwrap();
            std::fs::write(
                cache.join("wal/colors.json"),
                r##"{"special":{"background":"#010203","foreground":"#fefefe"},"colors":{"color0":"#000000","color1":"#111111","color2":"#222222","color3":"#333333","color4":"#444444","color5":"#555555","color6":"#666666","color7":"#777777","color8":"#888888","color9":"#999999","color10":"#aaaaaa","color11":"#bbbbbb","color12":"#cccccc","color13":"#dddddd","color14":"#eeeeee","color15":"#ffffff"}}"##,
            ).unwrap();
            let mut detector = Detector { env, portal: None };
            assert_eq!(detector.detect().bg, Rgb(0x22, 0x22, 0x22), "DMS outranks pywal");
            std::fs::write(
                config.join("alef-term/theme.json"),
                r##"{"background":"#123456","foreground":"#ffffff","accent":"#ff0000"}"##,
            ).unwrap();
            assert_eq!(detector.detect().bg, Rgb(0x12, 0x34, 0x56), "the explicit theme.json wins");
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn malformed_inputs_are_ignored() {
            assert!(parse_dms("{bad").is_none());
            assert!(parse_caelestia("{}").is_none());
            assert!(parse_pywal("{\"colors\":{}}").is_none());
            assert!(parse_theme_json("[]").is_none());
        }
    }

}

#[cfg(target_os = "linux")]
pub use linux::{initial_theme, Watcher};
