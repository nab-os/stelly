---
version: 1
slug: "app-src-ui-prep-check-rs"
primary_target: "app/src/ui/prep/check.rs"
related_targets: ["app/src/ui/prep/timeline.rs","app/assets/style.css"]
---

# Surface: set prep, Check step (and the shared night timeline)

- Scope: Prep's Check step first; the night timeline component it shares with Brief and Build; the app-wide tokens (palette, type) the Night chart world sets, which every screen then inherits.
- Mode: Operate.
- Audience and job: a DJ checking a set before the night, finding what is risky or can't play and fixing it; also listening to the rendered night and dropping notes.
- Constraints: dark interface (user); Atkinson Hyperlegible bundled with the app, offline (user, replacing the sketch's italic serif); phone width from 360px; WebKitGTK desktop and Android webview; standard controls only; status never optimistic (PRODUCT.md).
- Open decisions: how far the star plate replaces blocks on Build, where dragging needs a track's length; settled at build time against the Build step's drag.

## Direction contract

THESIS: The night is a star chart: every track a star sized by its energy, every transition a line between two stars, so a set reads as one constellation across the clock. It refuses the category default of a waveform over a grey track table.

OWN-WORLD: Deep navy chart ground with a lighter navy plate, chalk-white stars and text, amber for annotations (times, the energy curve as a dotted ecliptic), red only for what needs the eye (a ring on a risky transition, a crosshair on a track that can't play). One sans, Atkinson Hyperlegible, weight and size for hierarchy, tabular figures. Standard buttons, tabs, segmented controls on navy.

STORY: The DJ opens Check and sees the whole night as one sky: red rings show at once how many spots need a look and when; they pick one, read why it is risky and the suggested fix, keep it or hear it, and watch the ring go out; the To check index lists what remains.

FIRST VIEWPORT: Top bar with the set name, slot and the Brief / Build / Check / Ready / Live tabs plus the checklist; the listen bar; the sky plate full width (about a third of the height) with the clock grid, stars, constellation line, rings and playhead; under it, the chosen transition (left, primary action Keep the suggestion) and To check (right, about 420px).

FORM: assigned direction, grounded list position 7 of 7 (star atlas), fused with the catalog star atlas grammar; seed:8e8a98e5d4eb645e. Raised by: density courage (Japanese high-density web), a named mark per state (acetate manual), one geometry for timeline, selection and listening (guide map), one drag redraws the sky (type specimen).

FINISH: "unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance"
