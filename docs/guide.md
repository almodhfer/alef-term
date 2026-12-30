# Using Alef

[Back to the README](../README.md) · [How it draws Arabic](how-it-works.md) · [Development](development.md)

- [Everyday use](#everyday-use)
- [Shortcuts](#shortcuts): [macOS](#macos), [Linux](#linux)
- [Themes](#themes)
- [Fonts](#fonts) and [Arabic font styles](#arabic-font-styles)
- [Configuration](#configuration) and [command-line options](#command-line-options)
- [What programs can use](#what-programs-can-use)

## Everyday use

Shortcuts below are given for macOS; Linux uses `Ctrl Shift` instead of `Cmd`,
as listed under [Linux](#linux).

`Cmd Shift P` opens a searchable command palette. Type a few words, use the
arrow keys, and press Enter. It includes tabs, windows, search, themes,
clipboard actions, zoom, settings reload, and explicit text-direction choices.

On macOS, `Cmd T` opens a native tab with an independent shell. `Cmd Shift [`
and `Cmd Shift ]` switch tabs; `Cmd 1` through `Cmd 8` choose a tab, and `Cmd 9`
selects the last one. `Cmd N` starts a separate window, and `Cmd W` closes only
the current tab. Shell-provided titles appear in the tab bar; otherwise sessions
are numbered. Hidden tabs still receive output, but do not repaint until shown.

Command shortcuts remain available with an Arabic keyboard layout active.
`Cmd A` selects all available text, and `Cmd C` copies it. Selecting text alone
keeps the clipboard intact; set `copy_on_select = true` for automatic copying.
Hold Shift while dragging to select text inside mouse-aware programs such as
editors. Dragging files into the window inserts quoted shell paths. Pasted
CRLF, CR and LF line endings are normalized consistently, while Arabic marks
and joiners are preserved. `Cmd K` clears scrollback and keeps the live screen.

`Cmd V`, the Paste command, and middle-click also accept copied files and
screenshots. Copied files insert their quoted paths; an image on the clipboard
is saved as a PNG in the system temporary directory and its quoted path is
inserted. These temporary images remain available after the terminal closes,
until the system cleans them up. Search and picker fields accept text only.

`Cmd Shift R` reloads settings in every open tab and window. Invalid settings
leave running sessions unchanged and show a message. Removing a setting restores
its default; command-line overrides still take precedence. Fonts, spacing,
themes, direction, cursor, scroll tuning, and clipboard preferences apply live.
Renderer selection, initial dimensions, and starting directory apply to new
sessions. `Cmd 0` resets to the configured font size. Validate the file without
opening a window with `alef-term --check-config`.

Programs can raise notifications — a finished build, an agent waiting for
input — with OSC 9 (iTerm2's form), OSC 777 (urxvt's, also Ghostty's) or
OSC 99 (kitty's). While the window has focus they appear as a notice inside
it; otherwise they go to the desktop, at most one a second, and the window
asks for attention, as it also does when the bell rings in the background.

Set `working_directory = "~/projects"`, or use `--working-directory <path>`, to
choose the initial folder. Otherwise a shell inherits the launch directory;
Dock/Finder launches from `/` start at home. New sessions use the current shell's
folder when it reports OSC 7. `--exec` runs only in the first session. Missing
UTF-8 locale defaults and the unsupported macOS `C.UTF-8` locale are repaired
for child processes, while explicit supported locale preferences are preserved.

## Shortcuts

### macOS

| Key | Action |
| --- | --- |
| `Cmd` `+` / `-` / `0` | font size |
| `Cmd R` | cycle base direction: auto → LTR → RTL |
| `Cmd Shift T` | choose a theme, previewed live; type to filter, `Enter` keeps it, `Esc` cancels |
| `Cmd T` / `Cmd N` / `Cmd W` / `Cmd Q` | new native tab / new window / close current tab / quit |
| `Cmd Shift [` / `Cmd Shift ]` | previous / next tab |
| `Cmd 1` … `Cmd 9` | choose a tab; 9 selects the last |
| `Cmd Shift P` | searchable command palette |
| `Cmd Shift R` | reload settings without restarting sessions |
| `Cmd A` / `Cmd K` | select all text / clear scrollback |
| `Cmd C` / `Cmd V` | copy / paste |
| `Cmd F` | search the scrollback; `Enter` / `Shift Enter` (or the arrows) step to older / newer hits, `Cmd G` likewise, `Esc` closes |
| double / triple click | select a word / a whole line, soft wraps included |
| `Cmd` + click | open the link under the pointer (OSC 8 or a bare URL), also inside tmux and other mouse-using programs; web and mail links open, `file://` links are shown in Finder, other schemes are refused; hold `Cmd` to see it underlined |
| scroll wheel | smooth scrollback, or the application if it grabbed the mouse |
| `Shift` + wheel | always the terminal's own scrollback |
| `Shift` `PgUp` / `PgDn` | scroll by a page |
| `Shift` `Home` / `End` | oldest line / back to the live screen |
| `Shift` `↑` / `↓` | previous / next prompt, when the shell marks them with OSC 133 |

### Linux

Linux desktops reserve Super for themselves, so shortcuts move to `Ctrl Shift`,
as in GNOME Terminal, Konsole and kitty. Plain `Ctrl` keys still reach the
program — `Ctrl C` interrupts, `Ctrl W` deletes a word — apart from zoom, and a
`Ctrl Shift` key that is not a shortcut is passed on as well.

| Key | Action |
| --- | --- |
| `Ctrl Shift C` / `Ctrl Shift V` | copy / paste |
| `Ctrl Shift P` | command palette, which also holds the theme, Arabic font and reload commands |
| `Ctrl Shift F` | search the scrollback; `Ctrl Shift G` steps like `Cmd G` |
| `Ctrl Shift R` | cycle base direction: auto → LTR → RTL |
| `Ctrl Shift A` / `Ctrl Shift K` | select all text / clear scrollback |
| `Ctrl Shift T` / `Ctrl Shift N` | new tab / new window |
| `Ctrl Shift W` / `Ctrl Shift Q` | close tab / quit |
| `Ctrl Tab` / `Ctrl Shift Tab` | next / previous tab; `Ctrl PgDn` / `Ctrl PgUp` too |
| `Ctrl Shift 1` … `Ctrl Shift 9` | choose a tab; 9 selects the last |
| `Ctrl` `+` / `-` / `0` | font size |
| `Ctrl` + click | open the link under the pointer |
| `Ctrl` + `Backspace` | clear the palette, picker or search field |
| select / middle click | set / paste the primary selection |

<img src="images/tabs.png" alt="A window with three tabs, named in Arabic after their folders" width="424">

On macOS tabs are the system's own window tabs. Linux has no such thing, so
Alef draws them: a window with more than one tab shows a bar across its
top, one tab per session sharing the width, and a click on a tab shows it.
Hidden tabs keep reading their shell's output but draw nothing until shown.
Closing the window closes all its tabs. Geeza Pro, which only macOS ships, is
left out of the palette.

## Themes

<img src="images/themes.png" alt="Nine of the eighteen built-in themes, each showing the same Arabic and English text" width="100%">

Eighteen themes are built in: `dark` and `light` (the macOS default is
`dark`), Dracula, Nord, Gruvbox (dark and light), Solarized (dark and light),
Tokyo Night, Catppuccin (Mocha and Latte), One Dark, Monokai, GitHub (dark and
light), Rosé Pine, Kanagawa and Everforest. On Linux there is also `system`,
the default when no theme is selected. `alef-term --list-themes` prints the
names.

On Linux, `system` follows the desktop and shell live, without a restart. It
reads full terminal palettes from DMS/Dux (`~/.cache/dms/dms-colors.json`),
Caelestia (`~/.local/state/caelestia/scheme.json`), Quickshell/end-4
(`~/.local/state/quickshell/user/generated/colors.json`), Noctalia custom
palettes, and pywal (`~/.cache/wal/colors.json`). Otherwise it reads the
freedesktop portal's light/dark preference and accent, with GNOME `gsettings`,
KDE `kdeglobals`, XFCE and GTK settings as fallbacks. When only an accent is
known, it goes on the cursor, selection, search highlight and ANSI blue slots;
light/dark comes from the desktop or the shell's palette. With no signal it
falls back to `dark`.

Any palette tool (matugen, Noctalia, Caelestia, Quickshell templates) can also
write a flat `~/.config/alef-term/theme.json`; a matugen template is shipped in
`docs/matugen/alef-term.json`. It accepts `background`/`bg`, `foreground`/`fg`/
`text`, `cursor`, `selection_bg`, `accent`/`primary`, `mode` (`dark` or
`light`), and an optional 16-entry `ansi` array. A full palette keeps its exact
ANSI colours; without one, Alef's dark/light base gets the accent applied.

Press `Cmd Shift T` to pick a theme from inside the terminal. On Linux `System`
is the first entry and selecting it follows the desktop again; picking a
built-in theme wins completely over the desktop accent. The list is filtered
as you type, the window previews the theme under the highlight, `Enter` keeps
it and `Esc` goes back. The choice applies to every open window and is saved as
the `theme` line of the configuration file; nothing else in the file is
touched, and a file with an error in it is left alone. `[colors]` overrides
apply on top of whichever theme is chosen.

Selection and search highlights keep coloured text where it is readable and
use a contrasting foreground where needed. Dim text blends toward its cell
background in both light and dark themes. A terminal reset keeps the selected
theme, including configured colour overrides.

Text has a configurable contrast floor (`minimum_contrast = 4.5`). Pale RGB
and 256-colour text from applications started in dark mode remains readable
when switching to light. Only unreadable foreground ink is adjusted, retaining
its colour; backgrounds, images, block art and Powerline surfaces stay exact.
Text a program hides by drawing it in its background's colour stays hidden.
Dim text uses a lower floor so it remains secondary. Set `minimum_contrast = 1`
to preserve application colours exactly, and press Cmd Shift R to apply it.

Full-screen applications can also have their own themes. Alef reports
its current colours and light/dark appearance; applications that draw explicit
RGB or 256-colour backgrounds must choose their own matching light scheme.

[Herdr](https://herdr.dev/docs/configuration/#theme) is one of those: its bars
and menus are Catppuccin whatever the terminal's theme is, dark ones over a light
window included. To give them Alef's colours instead, in every theme and as soon
as you switch, set this in `~/.config/herdr/config.toml` on each machine:

```toml
[theme]
name = "terminal"
```

To keep Herdr's own themes and only follow light and dark:

```toml
[theme]
auto_switch = true
dark_name = "catppuccin"
light_name = "catppuccin-latte"
```

Shared `[theme.custom]` overrides in Herdr apply to both appearances. Put dark
background overrides under `[theme.custom.dark]` and light ones under
`[theme.custom.light]` so sidebar and selection backgrounds follow the switch.

## Fonts

Fonts are picked in this order:

| Slot | Preferred | Falls back to |
| --- | --- | --- |
| monospace | JetBrains Mono Nerd Font Mono (`~/Library/Fonts`, `~/.local/share/fonts`) | Menlo, DejaVu Sans Mono, Liberation Mono |
| Arabic | Geeza Pro (macOS), Noto Naskh Arabic (Linux) | Noto Sans Arabic, Amiri, DejaVu Sans |
| icons | whatever the monospace face covers | Symbols Nerd Font Mono |
| emoji | Apple Color Emoji (macOS), Noto Color Emoji (Linux) | |

Characters none of these cover — Chinese, Japanese, Korean, Hebrew,
Devanagari, Thai and the rest — are drawn with whichever installed font has
them, trying well-known faces first (Noto Sans CJK, PingFang, Hiragino, Noto
Sans Hebrew, Noto Sans). Each character is looked up once; only the fonts'
character maps are read while searching. Private-use codepoints are left to
the icon font, since each font gives them a different meaning.

A Nerd Font is preferred for monospace because it carries the private-use icons
that status bars, file trees and workspace managers draw with; without one they
render as empty boxes. The "Mono" cut keeps those icons one cell wide.

### Arabic font styles

<img src="images/arabic-fonts.png" alt="A line of poetry in Noto Naskh Arabic, Amiri and Scheherazade New" width="100%">

Press `Cmd Shift F` to choose an Arabic font, or open `Cmd Shift P` and type
`Arabic font`. Four installed-family presets are offered:

| Font | Character |
| --- | --- |
| Noto Naskh Arabic | Clear, balanced Naskh |
| Amiri | Traditional book Naskh |
| Scheherazade New | More calligraphic Naskh |
| Geeza Pro | Familiar macOS Arabic |

Enter applies the choice to every open terminal and saves `arabic_font` in the
configuration. The Latin font and column width stay unchanged; row height adapts
to each Arabic face. Amiri and Scheherazade New need rows about half as tall
again as Noto Naskh, so they show fewer in the same window; a lower
`arabic_scale` brings rows closer together with smaller letters. Noto Naskh's variable weight is applied to
both shaping and drawing, so bold Arabic is actually bold. Fonts are loaded from
the system, not bundled: an unavailable choice reports that it is missing and
keeps the current font. Repeated switching reuses font data already in memory.

`cargo run --example arabic_fonts` renders comparison samples through the same
shaper and renderer as the app. Set `OUT_DIR` to choose the output directory.

## Configuration

Settings live in `~/.config/alef-term/config.toml` (or the file named by
`$ALEF_TERM_CONFIG` or `--config`). Every key is optional and flags override
the file; a typo is reported on startup rather than ignored. See
[`config.example.toml`](config.example.toml) for the full list: fonts,
size, scrollback, scroll speed, cursor shape and blink, the visual bell and copy flash, the
theme, and `#rrggbb` overrides for the foreground, background, cursor,
selection and the 16 ANSI colours.

The grid has 12 logical pixels of horizontal padding and 10 vertically; these
insets scale with Retina displays. The default line box fits Latin text and
unvocalised Arabic; stacked diacritics may reach a little into the rows beside
them, and a word that would reach further is drawn smaller. `line_height` adds
leading without stretching glyphs. `ligatures = false` turns off the font's
programming ligatures, which keeps ASCII art intact. The initial window size
includes these margins, so `cols` and `rows` describe the usable grid. Light
box-drawing strokes follow the font's column width, so increasing line spacing
does not make borders heavier.

```toml
padding_x = 12
padding_y = 10
line_height = 1.0           # 1.0..2.0, based on the shared Arabic/Latin line box
ligatures = true            # programming ligatures such as -> and !=
native_tabs = true          # macOS: false keeps tabs in one window (for tiling window managers)
bidi_mode = "auto"         # auto | ltr | rtl
```

## Command-line options

```
--font-size <px>              base font size (default 15)
--arabic-scale <f>            Arabic face scale (default: derived from metrics)
--line-height <1..2>          line spacing multiplier (default 1)
--bidi-mode <auto|ltr|rtl>    text direction (default auto)
--size <cols>x<rows>          initial grid size (default 96x28)
--working-directory, -d <p>   starting folder
--exec, -e <cmd>              run a command in the first session
--scroll-lines <n>            lines per wheel notch (default 3)
--touch-scroll <f>            trackpad scroll speed (default 3)
--no-alternate-scroll         do not turn the wheel into arrow keys
--theme <name>                colour theme (default dark)
--list-themes                 print the built-in themes
--renderer <gpu|software>     drawing backend (default gpu)
--config <path>               settings file
--check-config                validate settings without opening a window
```

Set `ALEF_TERM_PROFILE=1` to print per-phase frame times to stderr.

## What programs can use

Colours (16 / 256 / truecolour, both `;` and `:` SGR forms), bold/dim/italic/
strikeout/inverse, underlines in five styles — straight, double, wavy, dotted
and dashed — with their own colour (`SGR 4:n`, 21, 58, 59) as editors use for
diagnostics, cursor addressing, erase and insert/delete of
characters and lines, `DECSTBM` scroll regions, the alternate screen, scrollback,
autowrap with deferred wrap at the margin, wide (CJK) characters with spacers,
combining marks, DEC line-drawing charset, bracketed paste, focus events, window title (OSC 0/2), palette changes (OSC 4),
hyperlinks (OSC 8), default colour set/query/reset (OSC 10/11/12, 104, 110–112) so
programs can learn the background and pick a theme, light/dark scheme reports
(`CSI ?996n`, and mode 2031 to be told when the theme changes), the working directory
(OSC 7) and prompt marks (OSC 133) for jumping between commands and keeping
shell prompts left-to-right beside Arabic input (even in forced RTL mode),
cursor shape (DECSCUSR:
block, underline, bar, blinking or steady), a visual bell, desktop notifications (OSC 9, 777 and 99), clipboard writes (OSC 52), synchronized output (?2026) so
full-screen programs do not tear mid-repaint, mode reporting (DECRQM) so they
can detect it, device status reports, mouse
reporting (click, drag, any-motion, wheel; legacy and SGR), the kitty
keyboard protocol's disambiguation flag, images via sixel and part of the kitty
graphics protocol (see above), selection and clipboard, and resize propagated to the child
via `TIOCSWINSZ`. Resizing reflows: rows broken by autowrap are joined back into
the lines the program wrote and re-broken at the new width, in the screen and
the scrollback, with the cursor and any images following their text. Explicit
newlines are kept and the alternate screen is left to the program that owns it.

Images — sixel, or the kitty graphics protocol — are pinned to the line they
were drawn on, so they scroll with their text:

<img src="images/picture.png" alt="A tile pattern shown in the terminal by chafa" width="424">

They go when their line leaves the scrollback, when the screen is cleared, when
another picture replaces them, or, for a full-screen program's, when it exits. A
session keeps at most 256 of them and 128 MB of pixels; past that the ones hidden
behind others go first, then the oldest.

### Shell prompt marks in zsh (with Conda)

Fish 4.0 and newer emit OSC 133 automatically. For zsh, add this after
`conda initialize` and theme setup in `~/.zshrc` so prompts (including Conda's
`(base) ` prefix) stay isolated from Arabic input even in forced RTL mode
(`Cmd R`), and `Shift` `↑` / `↓` jump between commands:

```zsh
# Place AFTER conda initialize / theme setup in ~/.zshrc
_alef_precmd()  { printf '\e]133;D;%s\e\\\e]133;A\e\\' "$?"; }
_alef_preexec() { printf '\e]133;C\e\\'; }
autoload -Uz add-zsh-hook
add-zsh-hook precmd  _alef_precmd
add-zsh-hook preexec _alef_preexec
PROMPT+=$'%{\e]133;B\e\\%}'
```

`OSC 133;A` runs in `precmd` before Conda prepends `(base) `, and `OSC 133;B`
is wrapped in `%{...%}` at the end of `PROMPT` so zsh's width calculation is
unaffected. When ZLE redraws the prompt on window resize (`SIGWINCH`) or
`Ctrl L` without re-running `precmd`, Alef keeps the prompt phase active until
`OSC 133;C` / `D` and re-stamps the redrawn prompt on `OSC 133;B`.
