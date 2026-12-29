# How Alef draws Arabic

[Back to the README](../README.md) · [Using Alef](guide.md) · [Development](development.md)

<img src="images/how-it-works.png" alt="Three steps: the grid stores the characters of سلام vim in the order they were written; their reading order is found; whole words are drawn, with the letters joined." width="880">

Arabic breaks in most terminals for a structural reason: a terminal is a grid of
fixed cells, but Arabic needs the opposite of fixed cells. Letters change shape
depending on their neighbours, some pairs must fuse into a single glyph, vowel
marks stack on top of the letter they belong to without taking any width, and
the whole line runs right-to-left while any numbers or Latin words inside it
still run left-to-right. A terminal that stamps one glyph per cell cannot do
any of that, so Arabic comes out as disconnected letters in the wrong order.

Alef keeps the grid — a program's columns stay where it put them, so
`vim`, `htop` and `git log --graph` keep working — and does the Arabic work at
draw time instead.

**The grid stores logical order.** Cells hold exactly the characters the program
wrote, in the order it wrote them. Nothing is reordered or pre-shaped in
storage, so the column arithmetic every full-screen program relies on stays
true, and copying text gives back what the program actually emitted.

**Reordering and shaping happen at render time**, per row:

1. **Segment.** The row is cut at *reorder barriers* — box-drawing characters
   and any run of two or more blanks. Text reorders freely inside a field, but
   never across one. This is what stops a single Arabic word from dragging a
   table's column separator, or a whole `ls` column, across the screen.
2. **Resolve.** Each segment goes through the Unicode Bidirectional Algorithm
   (UAX #9) to get runs of uniform direction, in visual order.
3. **Assign columns.** Each run's cells are laid onto the columns it owns —
   reversed for a right-to-left run. This is a *permutation of cells onto
   columns*, never a change in how many there are.
4. **Shape.** Each run is shaped whole by [rustybuzz], so letters join across
   cell boundaries, لا becomes one ligature, and diacritics get their proper
   GPOS anchors. Runs are split by font, **never by colour** — a colour change
   in the middle of a word must not break the joining.
5. **Place.** Latin text is snapped to its cells — `cell_w` is a whole number of
   pixels but a glyph advance is not, so a long run laid out by advances drifts
   about a third of a pixel per character. Snapping is safe there because Latin
   has no joins to protect. Arabic is spaced as text instead. A word is almost
   never exactly as wide as its columns, and leaving it at the edge of them
   makes every gap on the line different. So the words between two fixed points
   (a Latin letter, a bracket, a border) share the columns they own together:
   each word keeps the font's own advances, and what is left over is divided
   equally among the gaps, so a word of wide letters (`قصص`) runs into the room
   its neighbours leave. Only words with more ink than columns are narrowed, all
   by the same factor, split between size and width. Closing punctuation is
   drawn against the word it follows.

Within such a stretch a column is as wide as the letter drawn in it.
Underlines, the selection and the cursor follow the letters, by asking the
layout where a column is rather than multiplying. The room a stretch does not
use still belongs to its outermost columns, so a click there finds the text and
a coloured panel keeps its edges. The first two blanks after the text follow it
too; from the third on, where a new field would start, columns are exactly on
the grid.

**The cursor goes where the next letter will appear.** At the end of an Arabic
sentence that is on its left, though the blank it stands on comes after the
text in the grid. So while the cursor is at the end of a text with Arabic in it,
the layout gives it a cell of its own among the letters, on the side the text is
growing: left of an Arabic word, and still left after a space, but right of a
number or a Latin word. The letters move over by that one cell and go back when
the cursor leaves. A cursor that a program paints itself, with the terminal's
hidden, is found by its lone coloured blank and placed the same way.

**Pre-shaped Arabic is undone on the way in.** Editors that predate shaping
terminals convert Arabic to Arabic Presentation Forms before writing it out —
vim and neovim do this by default, via `'arabicshape'`. Those codepoints are
frozen letter shapes, so passing them to a real shaper yields disconnected
letters. Each one that maps back to a single base letter is restored, including
hamza and madda letters such as `إ أ ؤ ئ آ`. Compatibility decomposition is
followed by canonical recomposition so their marks do not get mistaken for
extra letters. This prevents boxed characters in fonts such as Scheherazade New
and lets the shaper join properly. Lam-alef, which an editor writes as one
ligature codepoint in one cell, becomes a lam carrying its alef in that cell,
so the letter before it can join. Other multi-character ligature forms retain
their single cell so the editor's following columns do not move.

## Two decisions worth explaining

**Base direction is automatic within each field by default.** An Arabic
sentence such as `افتح الملف README ثم احفظ التغييرات` needs an RTL base so
that the phrases on either side of `README` stay in sentence order; the English
word itself still reads left-to-right. Table separators and multiple-space
column gutters stay fixed. Common shell prefixes (`$`, `%`, `#`, `>`, `❯`,
`➜`) and path-like first tokens retain an LTR base, and so does a field with
more Latin prose letters than Arabic ones: an English sentence that merely opens
with an Arabic word stays left-to-right, while technical syntax tokens
(keyboard shortcuts, CLI flags, paths, URLs, env assignments) do not count as
Latin prose so they do not flip Arabic sentences to LTR. An editor's line
number stays in its gutter, leading ISO timestamps (including comma fractional
seconds), machine bracket tags (any ASCII tag right after a timestamp, standard
log severity levels such as `[WARN]`, or git commit tags such as
`[main a3f9c21]`), and full 40/64-char mixed hex digests are pinned on the left
by default so timestamp and tag columns stay straight with surrounding English
log lines while the Arabic message reorders beside them (and when `rtl_align`
is enabled, they stay inside the single segment with draw-time `LRI…PDI`
isolation so the prefix sits intact LTR at the right start of the line), and a
delimited record such as
`903,عنوان,مؤلف,2014` keeps its columns in order, each reordering inside itself.
A sentence that wraps keeps its
direction on the following rows, whichever language they start with. This is a terminal policy
on top of the [Unicode Bidirectional Algorithm](https://www.unicode.org/reports/tr9/),
not an attempt to parse every shell or programming language. For ambiguous
output, set `bidi_mode = "ltr"` or `"rtl"`, or press `Cmd R` to cycle through
auto → LTR → RTL. Text storage and copying always remain in logical order.

**The Arabic font is scaled to match the cell.** Naskh faces set much narrower
on the em than a monospace Latin face, so Arabic drawn at the Latin size looks
thin and detached from its columns. The scale is derived at startup by shaping
sample words and comparing their width to the columns they would occupy, then
backing off slightly — overshooting is worse than undershooting, because a word
wider than its columns spills into its neighbour and swallows the space between
words. The size is also held back where it would make rows much taller than the
Latin text needs. Amiri and Scheherazade New are the exception: their letters are
narrow for their height, so they are drawn at 1.35 in taller rows rather than
small with wide blanks around them. Override with `--arabic-scale` if you prefer.

Box-drawing characters are drawn procedurally rather than from the font, because
the line box is taller than the monospace face's natural line — it has to be, to
leave room for stacked diacritics — and font glyphs would no longer tile.

## Stated policies

These are deliberate choices, not omissions:

- **No contextual digit substitution.** `123` is displayed as `123`, never as
  `١٢٣`. The terminal shows the codepoints the program sent; anything else makes
  `grep`, column arithmetic and copy/paste disagree with the screen.
- **No kashida justification.** Slack is shared evenly by the gaps between
  words, not put into synthetically elongated letters.
- **Copy yields logical order**, which is what a shell expects back.
- **Paste is sanitised**: control characters are stripped, so a pasted
  right-to-left override cannot make a command line display as something other
  than what runs.

## Compared with other terminals

Several terminals reorder Arabic and join its letters. What differs is how the
letters are drawn. This is from reading their source and documentation in
December 2026, not from using them side by side:

| | Letter shapes | Placement | Direction of a wrapped line |
| --- | --- | --- | --- |
| Alef | the font's own, by a full shaper, with its ligatures and mark positions | whole words, evenly spaced | kept from row to row |
| GNOME Terminal and others on [VTE][vte-bidi] | Unicode presentation forms; ligatures such as لا are turned off | one letter per cell | worked out for the whole paragraph |
| [Konsole][konsole-bidi] | Unicode presentation forms; لا is split back into two letters | one letter per cell | worked out for each row on its own |
| [mlterm][mlterm-bidi] | presentation forms, or the font's own with `-otl` | with `-otl`, "all glyphs are left-justified" | not checked |

VTE does something this terminal does not: programs can set the direction
themselves, with the escape sequences of the
[BiDi in terminals](https://terminal-wg.pages.freedesktop.org/bidi/) proposal.
Here the direction is found from the text, or forced for the whole window.

[vte-bidi]: https://gitlab.gnome.org/GNOME/vte/-/blob/master/src/bidi.cc
[konsole-bidi]: https://invent.kde.org/utilities/konsole/-/blob/master/src/terminalDisplay/TerminalDisplay.cpp
[mlterm-bidi]: https://github.com/arakiken/mlterm/blob/master/doc/en/README.bidi

[rustybuzz]: https://github.com/harfbuzz/rustybuzz
