# Embedded UI icon font

`icons.ttf` is a 24-glyph subset of **Tabler Icons 3.60.0** (outline TTF),
licensed under the MIT License (see `LICENSE-tabler-icons.txt`).

Source: <https://github.com/tabler/tabler-icons> (`@tabler/icons-webfont`).
The font keeps Tabler's original Private Use Area codepoints; the Rust mapping
lives in `src/lib.rs` (`icons::Icon::glyph`). `cargo test -p iris-fonts` fails
if any mapped codepoint is missing from the subset.

Regenerate from the `@tabler/icons-webfont` package (extract the tarball first):

```sh
python -m fontTools.subset \
  package/dist/fonts/tabler-icons-outline.ttf \
  --unicodes=U+EA24,U+EA38,U+EA51,U+EA5F,U+EA7A,U+EB04,U+EB41,U+EB55,U+EB62,U+EB77,U+EB78,U+EB8B,U+EC38,U+EC63,U+EC9C,U+ED37,U+EF11,U+EF1D,U+EF3F,U+EF8C,U+F02E,U+F204,U+F265,U+F51B \
  --no-hinting --glyph-names \
  --output-file=icons.ttf
```

Glyphs: pointer (select), rectangle, oval, bulb (spotlight), arrow-up-right
(arrow), vector-bezier (polyline), pencil (pen), highlight (highlighter),
letter-t (text), list-numbers (number), texture (mosaic), blur, eraser,
chevron-down (submenu), arrow-back-up (undo), arrow-forward-up (redo),
trash (clear), adjustments-horizontal (tone curve), text-recognition (OCR),
pin, copy, device-floppy (save), bolt (quick save), x (close).
