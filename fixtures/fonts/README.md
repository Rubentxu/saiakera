# Licensed fixture font (SAI-179)

`LiberationSans-Regular.ttf` is a verbatim copy of the system
package `liberation-sans-fonts` (Red Hat, SIL Open Font License
1.1 — see `OFL.txt` in this directory). It is test material
for the vector title-card plate (`examples/orbita-vector.json`):
the caption "Órbita · 2 s" needs Latin-1 coverage (Ó, í, ·),
which Liberation Sans provides.

The font is never loaded by the default build; tests read it
from this path and hand the bytes to the caller side of the
recipe boundary (`vector::render::FontSet`).
