<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/hero-dark.png">
    <img src="docs/images/hero-light.png" width="100%" alt="Alef, the terminal where Arabic reads right. A terminal window shows Arabic file names, a git log with Arabic messages and two lines of poetry with full vowel marks.">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/almodhfer/alef-term/releases"><img src="https://img.shields.io/github/v/release/almodhfer/alef-term?label=release&labelColor=14161b&color=62a0ea" alt="Latest release"></a>
  <a href="https://github.com/almodhfer/alef-term/actions/workflows/ci.yml"><img src="https://github.com/almodhfer/alef-term/actions/workflows/ci.yml/badge.svg" alt="Tests"></a>
  <img src="https://img.shields.io/badge/runs_on-macOS_and_Linux-62a0ea?labelColor=14161b" alt="Runs on macOS and Linux">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-62a0ea?labelColor=14161b" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#install"><b>Install</b></a> ·
  <a href="#what-you-get">What you get</a> ·
  <a href="docs/guide.md">Guide</a> ·
  <a href="docs/how-it-works.md">How it works</a> ·
  <a href="#بالعربية">بالعربية</a>
</p>

**Alef** (ألف, the first letter of the Arabic alphabet) is a terminal emulator
written in Rust and built for Arabic first. Letters join, vowel marks sit on the
letters they belong to, and sentences run right to left with the English in
them still reading left to right. `vim`, `htop` and `git log --graph` keep
every column where they put it.

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/demo-still.png">
    <img src="docs/images/demo.webp" width="720" alt="A poem with vowel marks; Arabic typed at a shell prompt, its letters joining as they arrive; a search that finds a word despite its marks; and themes previewed live.">
  </picture>
</p>

## The problem

A terminal is a grid of fixed cells, and Arabic needs the opposite. Its letters
change shape with their neighbours, some pairs fuse into one, vowel marks take
no width at all, and the line runs from the right. Stamp one letter into each
cell and this is what comes out:

![The same text in Alacritty, with letters apart and in the wrong order, and in Alef, joined and in order](docs/images/comparison.png)

*The same bytes in Alacritty 0.16.1 (left) and in Alef (right), with the same
font, size, line height and colours.*

## Install

**macOS (Apple Silicon)**

```sh
brew install --cask almodhfer/tap/alef-term
```

This installs `Alef.app` and puts `alef-term` on the PATH.

**Linux (x86-64 and aarch64).** Download the package for your architecture from
the [releases page](https://github.com/almodhfer/alef-term/releases).

Debian or Ubuntu (`amd64` or `arm64`):

```sh
sudo apt install ./alef-term_<version>-1_amd64.deb   # -1_arm64.deb on aarch64
```

Fedora or RHEL (`x86_64` or `aarch64`):

```sh
sudo dnf install ./alef-term-<version>-1.x86_64.rpm   # .aarch64.rpm on aarch64
```

Arch Linux (`x86_64` or `aarch64`):

```sh
sudo pacman -U ./alef-term-<version>-1-x86_64.pkg.tar.zst   # -aarch64 on aarch64
```

Alternatively, the x86-64 tarball installs for the current user:

```sh
tar -xzf alef-term-*-linux-x86_64.tar.gz
cd alef-term-*-linux-x86_64 && ./install.sh
```

This installs the executable to `~/.local/bin` and adds a launcher entry.

**From source**, with Rust 1.85 or newer:

```sh
git clone https://github.com/almodhfer/alef-term && cd alef-term
make run       # macOS: build Alef.app and open it
make install   # Linux: install to ~/.local/bin with a launcher entry
```

<details>
<summary>macOS without Homebrew</summary>

Download `Alef-<version>-macos-arm64.zip`, unzip it and move `Alef.app` to
Applications. The app is not signed with an Apple developer certificate, so
macOS refuses to open it the first time. Either right-click the app, choose
Open, and confirm, or clear the download flag:

```sh
xattr -dr com.apple.quarantine /Applications/Alef.app
```

</details>

## What you get

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/editor.png" width="100%" alt="Python code with Arabic comments in Neovim">
      <br><b>Your editor, in Arabic.</b> Comments and strings read properly, and line numbers and indentation stay put.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/search.png" width="100%" alt="Searching for احمد highlights two spellings of the name">
      <br><b>Search that knows Arabic.</b> Type <code>احمد</code> and find <code>أحمد</code>, with vowel marks or without.
    </td>
  </tr>
  <tr>
    <td valign="top">
      <img src="docs/images/theme-picker.png" width="100%" alt="The theme picker, with each theme drawn in its own colours">
      <br><b>Themes you can try on.</b> The window changes as you move down the list. Enter keeps one, Esc goes back.
    </td>
    <td valign="top">
      <img src="docs/images/picture.png" width="100%" alt="A tile pattern shown in the terminal by chafa">
      <br><b>Pictures in the terminal.</b> By sixel or the kitty graphics protocol, scrolling with the text around them.
    </td>
  </tr>
</table>

**Arabic**

- Letters are shaped by a full text shaper with the font's own ligatures and mark
  positions, and words are spaced evenly.
- Direction is found for each sentence and each table cell on its own. One
  shortcut forces it either way when a line is ambiguous.
- Copying gives back the text in the order the program wrote it, ready to paste
  into a shell.
- Shortcuts keep working with an Arabic keyboard layout active, and a notch on the
  cursor shows which way it will move.

**Everything else**

- Tabs, a command palette, clickable links, desktop notifications and smooth
  scrolling.
- Drawn on the GPU, with a software fallback that looks the same.
- Memory levels off in long sessions: ten thousand lines of ordinary output add
  about 25 MB in a wide window.
- Every setting is optional and lives in [one file](docs/config.example.toml); most
  of them apply without a restart.

### Three Arabic hands

Noto Naskh is clear and balanced, Amiri is a traditional book face, and
Scheherazade New is more calligraphic. Pick one from the command palette, and every
open window changes. They are read from your system rather than bundled, so install
the ones you like. macOS has Geeza Pro as well.

![A line of poetry in Noto Naskh Arabic, Amiri and Scheherazade New](docs/images/arabic-fonts.png)

### Eighteen themes, and your desktop's

On Linux, Alef starts on **System**: it follows your desktop's light/dark mode,
accent and shell palette (DMS/Dux, Caelestia, Quickshell, Noctalia, pywal, KDE,
GNOME, GTK and the freedesktop portal), updating live. Pick a built-in theme
and it stays put instead. See [Using Alef](docs/guide.md#themes).

![Nine of the built-in themes, each showing the same Arabic and English text](docs/images/themes.png)

## How it works

![Three steps: the grid stores the characters of سلام vim in the order they were written; their reading order is found; whole words are drawn, with the letters joined](docs/images/how-it-works.png)

The grid never changes, so programs that count columns keep working. The Arabic
happens only when a row is drawn. [How Alef draws Arabic](docs/how-it-works.md)
has the details, the decisions behind them, and a comparison with GNOME Terminal,
Konsole and mlterm.

## Known limitations

- **Linux is new.** It has been run on Ubuntu 24.04 with GNOME on X11 and an
  NVIDIA GPU; Wayland sessions and other GPUs have not been tried yet. Windows
  is not supported.
- **A line that opens in English is read as English.** In `git log --oneline` the
  commit id comes first, so an Arabic message with an English word in the middle
  shows its two halves in left-to-right order.
- **Indic scripts are drawn one syllable per cell.** Devanagari and its
  relatives are legible but look spaced out, as in most terminals.
- **The kitty graphics protocol is partial.** Images sent in the stream work:
  raw or PNG, compressed or not, shown at once or stored and placed later, scaled
  to a box of cells, and deleted by id. Files, shared memory, animation, stacking
  order, cropping and Unicode placeholders do not. Programs that ask for files,
  shared memory, animation or placeholders are told so.
- **IME composition is not drawn.** Committed text from an input method arrives
  correctly, but the text being composed is not shown while it is typed.

## Documentation

- **[Using Alef](docs/guide.md)**: shortcuts, themes, fonts, settings, and what
  programs can use.
- **[How Alef draws Arabic](docs/how-it-works.md)**: the method, the policies, and
  other terminals.
- **[Developing Alef](docs/development.md)**: building, testing, design notes and
  source layout.

## بالعربية

<div dir="rtl">

**ألِف** طرفيّة مفتوحة المصدر لنظامَي macOS وLinux، مكتوبة بلغة Rust، والعربية فيها أصلٌ لا إضافة.

- الحروف متّصلة، والتشكيل في موضعه، و«لا» تُرسم كما أرادها الخطّ.
- تُعرف جهة كلّ جملة من نصّها، وتبقى الكلمات الإنجليزية والأرقام في مكانها منها.
- تحافظ الجداول والبرامج مثل `vim` و`htop` على أعمدتها.
- البحث عن `احمد` يجد `أحمد`، مشكولةً كانت أو غير مشكولة.
- ثماني عشرة سمة لونية، وخطوط نسخ تختار منها: نوتو نسخ وأميري وشهرزاد.

للتثبيت انظر [Install](#install)، وللاختصارات والإعدادات انظر [دليل الاستخدام](docs/guide.md) (بالإنجليزية).

</div>

## License

MIT. See [LICENSE](LICENSE).

Built on [rustybuzz] (shaping), [swash] (rasterisation), [unicode-bidi] (UAX #9),
[vte] (ANSI parsing), [portable-pty], [winit] and [wgpu].

[rustybuzz]: https://github.com/harfbuzz/rustybuzz
[swash]: https://github.com/dfrg/swash
[unicode-bidi]: https://github.com/servo/unicode-bidi
[vte]: https://github.com/alacritty/vte
[portable-pty]: https://github.com/wez/wezterm
[winit]: https://github.com/rust-windowing/winit
[wgpu]: https://github.com/gfx-rs/wgpu
