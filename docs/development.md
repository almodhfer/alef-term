# Developing Alef

[Back to the README](../README.md) · [Using Alef](guide.md) · [How it draws Arabic](how-it-works.md)

- [Build and run](#build-and-run)
- [Testing](#testing)
- [Design notes](#design-notes)
- [Source layout](#source-layout)

## Build and run

Requires Rust 1.85+. On Linux, drawing uses Vulkan, falling back to software
rendering when no Vulkan driver is present; both X11 and Wayland support are
built in, though an X11 session needs `libxkbcommon-x11` installed.

From the project directory on macOS:

```sh
make run       # build and open the macOS app
make restart   # rebuild, close existing sessions, and reopen the app
make test      # run the test suite
```

On Linux:

```sh
make install   # build, then install to ~/.local/bin with a launcher entry
make run       # build and open a window from this checkout
make restart   # rebuild, close existing sessions, and reopen
make test      # run the test suite
```

`make install` puts the executable in `~/.local/bin`, an icon in
`~/.local/share/icons`, and `alef-term.desktop` in
`~/.local/share/applications`, so Alef appears in the application
launcher and its windows are grouped under its icon. Run it again to update.
`PREFIX` and `XDG_DATA_HOME` choose other locations.

`make restart` works from inside Alef too. It finishes the build before
closing running Alef app instances, including copies launched from the
Dock or Finder, then opens the newly built app in the background. Restarting
closes those windows and their shell sessions. Relaunch errors are recorded in
`target/restart.log`. Run `make help` to list the available commands.

To build or run the executable directly:

```sh
cargo build --release
./target/release/alef-term
```

`scripts/bundle.sh` builds `target/bundle/Alef.app`, with an icon, for
the Dock, Spotlight and `open`. Or build and launch in one step with `cargo run --release`. Plain `cargo run`
selects the development build even after `cargo build --release`; the development
profile also enables optimization so scrolling and text shaping remain responsive.

## Testing

```sh
cargo test
```

GitHub runs the suite on Linux for every push and pull request
([`ci.yml`](../.github/workflows/ci.yml)), and on macOS before a release is
published ([`release.yml`](../.github/workflows/release.yml)). Run it on a Mac
before tagging one.

The test suite covers: VT and grid behaviour; the built-in themes, the theme
picker and saving its choice; font coverage and fallback; the
Arabic layout itself (reordering, ligatures, diacritics, bracket mirroring,
column pinning, cell-grid alignment, even word gaps, joining and direction across
a soft wrap); what a long session keeps in memory; key encoding
including the kitty protocol; selection and copy; sixel and kitty graphics
decoding; mouse event encoding; synchronized output and its watchdog; scroll
easing, coalescing, and its interaction with incoming output; and end-to-end
tests that drive a real shell — and a real editor — over a PTY, typing Arabic
through the key encoder and interrupting a running command with Ctrl+C.

`cargo run --release --example tui_probe -- /bin/sh "htop\n<<PAUSE>>"` drives a
full-screen program through the terminal and dumps both the grid and a render,
which is how the editor and htop cases above were verified.

`cargo run --release --example render_test` renders a showcase screen to a file
without opening a window, which is handy for eyeballing layout changes.
Add `-- --theme light --highlights` to check selection, search and dim text in
a light theme; `OUT=/tmp/theme.ppm` sets the output file.
`cargo run --release --example word_gaps` measures the gaps between Arabic words
in each installed font, and `cargo run --release --example soak -- log` runs a
long session, printing memory and frame times as it goes; `soak -- words`,
`marks`, `links`, `images`, `tui`, `search` and `tabs` do other kinds of work.

`cargo run --release --example bench` reports frame times for a static screen,
a screen with one row changed, and a screen with every row changed — the last
being what a multiplexer produces whenever one pane scrolls, since each row
mixes content from several panes — first through the software canvas and then
through the GPU, where the CPU cost of building and submitting the frame is
reported separately from the wait for the GPU to finish, since the app never
waits. Compositing is where the GPU pays off: a static Retina QHD frame
(75×284 cells, 5120×3679 px) costs about 0.4 ms of CPU against 5 ms of software
blitting, and the running app's draw phase averages a quarter of a millisecond
at that size. A frame where every row changed costs about 4 ms either way,
because that is layout and shaping: the rustybuzz shaping plan is built once
per face and script rather than once per word, and glyph and layout caches
are keyed through a folded-multiply hasher rather than SipHash.

## Design notes

### Mouse wheel

The wheel goes to the application when it has asked for mouse events, and to
the terminal's own scrollback otherwise; `Shift` always chooses the scrollback.
Scrolling back is not disturbed by output arriving underneath it — the view
follows the retiring lines so the same text stays on screen, and only snaps to
the bottom when it was already there or when you type.

### Scrolling

Scrolling is smooth at sub-line precision, with wheel events coalesced so a
burst of trackpad ticks costs one redraw rather than one each, and the easing is
framerate-independent.

Redraws are paced to the monitor's refresh rate, with immediate updates after
idle. PTY wakes are coalesced and queued output is bounded to 1 MiB. Each event-loop
turn parses at most 128 KiB or about 2 ms of output (checked between 16 KiB chunks),
then yields to input before continuing, so a busy full-screen program cannot
monopolize the UI with a multi-megabyte parse pass.
Input writes run on a separate thread so a child that stops reading cannot
freeze mouse and keyboard handling.

### Long sessions

Memory levels off once the scrollback is full, and frame times do not grow with
the age of a session. Lines in the scrollback keep only the cells up to the end
of their text, 24 bytes each, so ten thousand lines of ordinary output in a
200-column window add about 25 MB, and at most 48 MB when every line is full.
Links store their address once however long their text is, and the search index
is freed when the search bar closes.

### Search

`Cmd F` opens a bar at the top right, seeded with the selection if there is
one. Typing narrows as you go, every hit is highlighted, the view jumps to the
nearest one above the bottom of the screen, and `Enter` walks back through
history. Case is ignored unless the query has a capital; Arabic vowel marks in
the query are ignored, so a word typed without harakat finds text written
with them; spellings Arabic writers use interchangeably find each other, as
in Arabic search engines — أ إ آ ٱ and ا, ى and ي, ة and ه — so `احمد` finds
`أحمد`; a hit broken by the margin is still found and highlighted on both
rows. The grid is flattened into one string and searched with a SIMD
substring finder: forty thousand lines index in about 15 ms, only when the
content changed, and a query over them takes a millisecond or two. While output
streams under an open search bar, indexing gets at most about a tenth of the
time: hits already found move with their lines, and new ones appear a moment
later.

### Rendering

Layout, shaping and glyph rasterisation happen on the CPU; only compositing
is on the GPU, through [wgpu]. The renderer emits rectangles, glyphs and
images to a `Target` trait, and the GPU target turns each into one instanced
quad: glyphs are rasterised by swash once and uploaded to an atlas, images
become textures, and the quads are drawn in emission order so layering is
identical to the software canvas. The software canvas is kept as the second
`Target`: the headless tests and examples render through it, the window falls
back to it (through softbuffer) when there is no usable GPU or when the
configuration says `renderer = "software"`, and `tests/gpu.rs` renders a busy
screen both ways and requires every pixel to match within rounding.

It deliberately does **not** do damage tracking. Repainting a whole frame is a
few thousand quads, cheaper than the bookkeeping to avoid it, so the renderer
repaints whole frames and spends its effort on not drawing frames nobody asked
for.

## Source layout

| | |
| --- | --- |
| `src/layout.rs` | bidi, segmentation, shaping, glyph placement — the core |
| `src/term.rs` | VT/ANSI interpretation |
| `src/grid.rs` | cells, rows, screens, scrollback |
| `src/render.rs` | software rasterisation and blending |
| `src/font.rs` | font loading, script fallback, glyph cache |
| `src/boxdraw.rs` | procedural box-drawing glyphs |
| `src/commands.rs` | command palette and action filtering |
| `src/input.rs` | layout-independent shortcuts, paste normalization, path quoting |
| `src/cli.rs` | validated command-line options |
| `src/keys.rs` | key presses to terminal byte sequences |
| `src/frame_hold.rs` | withholding frames during a synchronized update |
| `src/scroll.rs` | scroll position and easing |
| `src/selection.rs` | selection, words, lines and links |
| `src/search.rs` | scrollback search |
| `src/sixel.rs` | sixel image decoding |
| `src/kitty_graphics.rs` | kitty graphics protocol |
| `src/pty.rs` | PTY and the shell process |
| `src/gpu.rs` | GPU compositor: glyph atlas, image textures, instanced quads |
| `src/config.rs` | the configuration file |
| `src/app/` | windows, tabs and the event loop, with keyboard, mouse, overlays and drawing in files of their own |

Built on [rustybuzz] (shaping), [swash] (rasterisation), [unicode-bidi] (UAX #9),
[vte] (ANSI parsing), [portable-pty], [winit] and [wgpu].

[rustybuzz]: https://github.com/harfbuzz/rustybuzz
[swash]: https://github.com/dfrg/swash
[unicode-bidi]: https://github.com/servo/unicode-bidi
[vte]: https://github.com/alacritty/vte
[portable-pty]: https://github.com/wez/wezterm
[winit]: https://github.com/rust-windowing/winit
[wgpu]: https://github.com/gfx-rs/wgpu
