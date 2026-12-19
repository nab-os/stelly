---
name: Stelly
description: A music player for DJs to discover tracks and prepare sets that play by themselves.
colors:
  sky: "#0b1124"
  plate: "#111a36"
  row: "#1a2448"
  row-hover: "#24305c"
  chalk: "#e8ebf2"
  haze: "#8f99bc"
  star-blue: "#a9c5ff"
  star-blue-lit: "#c6d8ff"
  annotation-amber: "#e9b45a"
  night-vision-red: "#ff5a4e"
  fits-green: "#9fd49a"
  star-white: "#c9d0e6"
  plate-glow: "#1a2758"
  plate-edge: "#131d42"
  neatline: "#2c3a78"
  meridian: "#1f2a56"
  ring-shade: "#16214a"
typography:
  headline:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "26px"
    fontWeight: 700
    lineHeight: 1.2
  set-name:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "20px"
    fontWeight: 600
    lineHeight: 1.5
    letterSpacing: "0.005em"
  lead:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "17px"
    fontWeight: 600
    lineHeight: 1.3
  title:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "15px"
    fontWeight: 600
    lineHeight: 1.4
  body:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.5
    fontFeature: "tnum"
  small:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.5
    fontFeature: "tnum"
  label:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "11px"
    fontWeight: 600
    lineHeight: 1.5
    letterSpacing: "0.04em"
  panel-label:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "12px"
    fontWeight: 600
    lineHeight: 1.5
    letterSpacing: "0.08em"
  star-name:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "12px"
    fontWeight: 600
    lineHeight: 1
  clock:
    fontFamily: "Atkinson Hyperlegible Next, system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "11px"
    fontWeight: 400
    lineHeight: 1
    fontFeature: "tnum"
  mono:
    fontFamily: "ui-monospace, SF Mono, Menlo, Consolas, monospace"
    fontSize: "11px"
    fontWeight: 400
    lineHeight: 1.5
rounded:
  xs: "4px"
  sm: "6px"
  md: "8px"
  lg: "10px"
  pill: "999px"
  round: "50%"
spacing:
  hair: "2px"
  xs: "4px"
  sm: "6px"
  md: "8px"
  gap: "10px"
  lg: "12px"
  xl: "16px"
components:
  button:
    backgroundColor: "{colors.row}"
    textColor: "{colors.chalk}"
    typography: "{typography.body}"
    rounded: "{rounded.sm}"
    padding: "6px 12px"
  button-hover:
    backgroundColor: "{colors.row-hover}"
  button-primary:
    backgroundColor: "{colors.star-blue}"
    textColor: "{colors.sky}"
    rounded: "{rounded.sm}"
    padding: "6px 12px"
  button-primary-hover:
    backgroundColor: "{colors.star-blue-lit}"
  button-danger:
    backgroundColor: "{colors.row}"
    textColor: "{colors.night-vision-red}"
    rounded: "{rounded.sm}"
    padding: "6px 12px"
  button-danger-hover:
    backgroundColor: "{colors.night-vision-red}"
    textColor: "{colors.sky}"
  chip:
    backgroundColor: "{colors.row}"
    textColor: "{colors.haze}"
    rounded: "{rounded.pill}"
    padding: "2px 10px"
  chip-active:
    backgroundColor: "{colors.star-blue}"
    textColor: "{colors.sky}"
  icon-button:
    textColor: "{colors.haze}"
    rounded: "{rounded.round}"
    size: "32px"
  icon-button-hover:
    backgroundColor: "{colors.row-hover}"
    textColor: "{colors.chalk}"
  segmented:
    backgroundColor: "{colors.row}"
    rounded: "{rounded.md}"
    padding: "2px"
  segmented-active:
    backgroundColor: "{colors.star-blue}"
    textColor: "{colors.sky}"
  step-tab:
    backgroundColor: "{colors.row}"
    textColor: "{colors.chalk}"
    rounded: "{rounded.sm}"
    padding: "6px 18px"
  step-tab-active:
    backgroundColor: "{colors.star-blue}"
    textColor: "{colors.sky}"
  input:
    backgroundColor: "{colors.row}"
    textColor: "{colors.chalk}"
    rounded: "{rounded.sm}"
    padding: "5px 8px"
  panel:
    backgroundColor: "{colors.plate}"
    rounded: "{rounded.lg}"
    padding: "10px 12px"
  sky-plate:
    backgroundColor: "{colors.plate-edge}"
    rounded: "{rounded.lg}"
    height: "238px"
  to-check-item:
    textColor: "{colors.chalk}"
    typography: "{typography.body}"
    rounded: "{rounded.sm}"
    padding: "4px 6px"
---

# Design System: Stelly

## Overview

**Creative North Star: "The Night chart"**

An astronomer's star atlas, read under red light. The night of a set is drawn as a sky: each track a star, sized and lifted by its energy; each transition a line between two stars, so the whole set reads as one constellation across the clock. Everything else in the app is the observatory around that chart: a deep navy ground, a lighter plate, chalk-white text, and only three colours that carry meaning beyond it (amber for annotations, night-vision red for what needs the eye, green for what fits).

The mood is calm, precise and quiet. Dark is not a theme choice: the app is read in a dark booth and at home late at night, so the ground stays near-black navy and nothing glows that does not need to. Surfaces are flat tonal layers stepped by shade; the sky plate is the one framed thing on a screen, edged with a 1px neatline like a printed chart. Shadows belong only to what floats.

The chart refuses the category default of a waveform over a grey track table. Where a waveform is the right tool (the transition editor), it sits under the sky, never in place of it.

**Key Characteristics:**
- Deep navy sky, a lighter navy plate, chalk text, one blue-white star accent.
- One bundled sans (Atkinson Hyperlegible Next), weight and size for hierarchy, tabular figures everywhere.
- A named mark per state: ring, crosshair, dashed ring, amber dot, halo, double ring.
- Flat tonal layers; one framed surface (the sky plate); shadows only on floating things.
- Dense where the chart is dense, quiet everywhere else.

## Colors

A night-sky palette: three navies and a chalk white carry the page, a blue-white star marks what you chose or did, and three signal colours each keep one meaning.

### Primary
- **Star Blue** (#a9c5ff, `--accent`): what is selected or acted on: the active step tab, the active segment or chip, the primary button, the person's own stars and their halo, keyboard focus rings, text selection (at 35%). Also the native `accent-color`.
- **Star Blue Lit** (#c6d8ff, `--accent-lit`): hover on anything filled Star Blue.

### Secondary
- **Annotation Amber** (#e9b45a, `--amber`): annotations on the chart and around it: clock figures and ticks, the energy curve drawn as a dotted ecliptic, the set's slot beside its name, notes (the filled amber dot), transitions that are ok but worth a glance (dashed amber line), waiting checklist items.

### Tertiary
- **Night-Vision Red** (#ff5a4e, `--danger`, also `--path-b`): only what needs the eye: the ring on a risky transition, the crosshair on a track that can't play, the dashed ring on one that can't render, a can't-play star's outline and name, destructive actions on hover, errors, and the map route's end.
- **Fits Green** (#9fd49a, `--path-a`): fits, ready and done: "fits the slot", the Ready heading, done checklist dots, and the map route's start.

### Neutral
- **Sky** (#0b1124, `--bg`): the page ground and title bar; also the text on any filled Star Blue, red or amber (`--on-accent`).
- **Plate** (#111a36, `--panel`): every panel and the main area, one step up from the Sky.
- **Row** (#1a2448, `--row`): buttons, chips, fields, segmented tracks, hairline dividers between list items.
- **Row Hover** (#24305c, `--row-hover`): hover on rows and quiet buttons, slider tracks, the scrollbar thumb.
- **Chalk** (#e8ebf2, `--text`): text, the playhead, the chosen transition's ring.
- **Haze** (#8f99bc, `--muted`): secondary text, panel labels, idle icons, the empty To check mark.
- **Star White** (#c9d0e6): Stelly's own picks as stars, their trails and the plain constellation line.
- **Plate Glow / Plate Edge** (#1a2758 / #131d42): the sky plate's radial gradient, lighter above the middle where the energy peaks.
- **Neatline** (#2c3a78): the sky plate's 1px frame.
- **Meridian** (#1f2a56): the dotted vertical line at each mark of the clock.
- **Ring Shade** (#16214a): the fill inside a risky ring, so the line through it is hidden and the ring reads as a mark, not a bead.

### Named Rules
**The Night-Vision Red Rule.** Red is for what needs the eye and nothing else: a risky ring, a can't-play crosshair, a can't-render dashed ring, a destructive action, an error. If it is not asking to be fixed, it is not red.

**The One Star Rule.** Star Blue means selected or acted on. It is never a heading colour, a decoration or a second emphasis; a column of names stays Chalk until one is pointed at.

**The Annotation Rule.** Amber annotates: times, the energy curve, the slot, notes, ok transitions. It never fills a button or marks a failure.

## Typography

**Body Font:** Atkinson Hyperlegible Next (variable, weights 200 to 800), bundled in `fonts.css` as two subsets so the app needs no network on desktop or Android; system-ui fallbacks.
**Mono Font:** ui-monospace, SF Mono, Menlo, Consolas, for logs and pipeline output only.

One face, built for legibility at a glance in low light. Hierarchy comes from weight (400 and 600) and size; the body sets `font-variant-numeric: tabular-nums`, so every time, count and duration lines up.

### Hierarchy
- **Headline** (700, 26px, 1.2): the track, album or artist name on a detail page. The only weight-700 text.
- **Set name** (600, 20px, 0.005em): a set's name at the head of Prep, with the slot beside it in amber.
- **Lead** (600, 17px, 1.3): a dialog or Ready heading.
- **Title** (600, 15px, 1.4): titles inside lists and cards.
- **Body** (400, 13px, 1.5): the default for everything, including To check entries and buttons.
- **Small** (400, 12px): secondary lines, hints, the listen bar's position, checklist items. The most used size.
- **Label** (600, 11px, uppercase, 0.04em): section heads inside a panel (To check, Crate).
- **Panel label** (12px, uppercase, 0.08em, Haze): a panel's or top bar's own heading ("Set").
- **Star name** (600, 12px, Chalk with a 3px Plate halo stroke): a track's name beside its star; red when it can't play.
- **Clock** (400, 11px, amber, tabular): the times under the chart.

### Named Rules
**The One Face Rule.** One family, Atkinson Hyperlegible Next, at two weights. Emphasis is 600, Haze, or a label; never a new size, never italic, never a second display face.

## Layout

Two rows: the workspace (the main area with the generate panel docked right, 12px gaps and padding) and a full-width player. Below 900px the docked panel slides over the main area instead, Prep's columns collapse to one, and touch targets grow to 36px to 44px.

On Check, the sky plate runs the full width (200px of plot, an 8px transition lane and a 22px clock, 238px in all), then the chosen transition on the left and To check in a 400px column on the right (`grid-template-columns: minmax(0, 1fr) 400px`, gaps 12px by 16px). On a phone the order is sky, To check, then the editor.

Spacing steps 2, 4, 6, 8, 10, 12, 16px; 10px is the gap between Prep's panels and the radius of every panel. Density is allowed where it carries information (the chart, To check, the checklist row) and nowhere else.

The chart's geometry: a star's radius runs from 2.5 to 9 units with energy and its height is its energy over the plot; names are written only for the person's own tracks, one that can't play, the chosen one, or where a track is wide enough (90 units) to hold its name.

## Elevation & Depth

Flat, tonal layering. Sky, then Plate, then Row, then Row Hover: each surface is one shade up from what it sits on, and nothing is lifted with a shadow to separate it.

The sky plate is the single framed surface: a radial gradient from Plate Glow to Plate Edge with a 1px Neatline border, drawn like a printed plate. No other panel has a border.

**Shadow Vocabulary:**
- **Floating button** (`0 4px 14px rgba(0, 0, 0, 0.4)`): the map button and other FABs over the main area.
- **Popover** (`0 6px 18px rgba(0, 0, 0, 0.45)` to `0 8px 28px rgba(0, 0, 0, 0.5)`): menus and sheets laid over content.
- **Drawer** (`0 -8px 28px rgba(0, 0, 0, 0.45)`): the phone drawer rising from the bottom.
- **Tour shade** (`0 0 0 2px var(--accent), 0 0 0 100vmax rgba(5, 8, 20, 0.72)`): the tour's ring over the dimmed page.
- **Accent ring** (`inset 0 0 0 1px var(--accent)`): a toggled action or a lit chip. A ring, not a shadow.

### Named Rules
**The One Plate Rule.** On any screen, only the sky plate carries a frame. Every other surface is separated by shade alone.

**The Floating Shadow Rule.** A shadow means it floats over the page (a FAB, a menu, a drawer). Anything that sits in the flow has none.

## Shapes

Gently rounded rectangles for surfaces and actions, full pills for tags and toggles, circles for icon buttons and every mark on the chart.

- 10px: panels, the main area, the sky plate.
- 8px: segmented controls, status strips.
- 6px: buttons, step tabs, fields, To check lines.
- 4px: covers in lists, scrollbar thumbs.
- 999px: chips.
- 50%: icon buttons, stars, rings, checklist dots.

The chart's marks are drawn in strokes of 1 to 2.4px: hairline constellation lines, a 1.6px risky ring, a 1.5px crosshair or dashed ring in lists. Dashes have meaning: a dashed amber line is an ok transition, a dashed ring is can't render, a dashed star outline is unknown energy, and the energy curve is a round-capped dotted line (`1 5`).

### Named Rules
**The Pill and Rectangle Rule.** A pill is a tag or a toggle; a rectangle is an action. A step tab, a button, a To check line: rectangles. A filter, a count, an on/off: pills.

## Components

### Buttons
Quiet rectangles on Row; the one action that matters filled Star Blue.
- **Default:** Row fill, Chalk text, 6px radius, 6px 12px padding, inherited 13px type, 16px icon with 6px gap. Hover Row Hover. Disabled at 40% opacity.
- **Primary** (the one action that fixes what is shown, such as "Swap the track…" on a risky transition): Star Blue fill, Sky text, 600. Hover Star Blue Lit.
- **Danger:** Row fill with Night-Vision Red text; hover fills red with Sky text.
- **Toggled action** (`.on` in the editor's actions): Star Blue text with a 1px inset Star Blue ring.
- **Focus:** a 2px Star Blue outline, offset 2px, on every button, link and focusable control.

### Chips
Pills on Row, Haze text, 11px, 2px 10px. Active: Star Blue fill, Sky text. Lit: a 1px inset Star Blue ring with Star Blue text.

### Step tabs and segmented controls
- **Step tabs** (Brief, Build, Check, Ready, Live): rectangles on Row, 600, 6px 18px, the step's number and a check icon when done. The current step filled Star Blue with Sky text. A 1px Row Hover rule separates Live from the steps. 44px tall and equal width on a phone.
- **Segmented** (whole night / transitions, night / 1 h / 20 min, the blend): a Row track with 2px padding and 8px radius; segments transparent with Haze text, the active one filled Star Blue with Sky text at 600.

### Inputs
Row fill, Chalk text, 1px transparent border, 6px radius, 5px 8px padding, Haze placeholder. Focus turns the border Star Blue; no outline glow. Sliders: a 4px Row Hover track and a 14px Chalk thumb.

### Panels
Plate fill, 10px radius, 10px 12px padding. Headed by a Label (11px, 600, uppercase) or a Panel label in Haze. No border, no shadow.

### Signature: the sky plate (night chart)
The set's night as a star chart, shared by Brief, Build and Check.
- **Ground:** radial gradient Plate Glow to Plate Edge, 1px Neatline frame, 10px radius; a dotted Meridian at each clock mark; amber clock figures and ticks beneath.
- **Stars:** Stelly's picks in Star White, the person's own in Star Blue with a halo (radius + 4, 1px, 70%). A faint trail behind each as long as it plays. Unknown energy: a dashed outline. Off-vibe: 45% fill.
- **Constellation:** a line between consecutive stars, its style by the transition's level: plain Star White at 50% for good, dashed amber for ok, solid red 2px for risky; "fine as is" fades to 30% and dots.
- **Marks:** see the rule below. The chosen transition is a white double ring (the red ring plus a 15-unit Chalk ring) with its line at full weight; a picked star gets a 2px Chalk outline.
- **Energy curve:** amber, 1.5px, dotted `1 5`, round caps: the ecliptic. Handles amber with a Plate stroke where it can be dragged.
- **Playhead:** 2px Chalk line.

### Signature: To check
An index of what needs the eye, each line wearing the chart's own mark in a 12px circle before it: red ring for risky, red crosshair for can't play or can't render, filled amber dot for a note, Haze ring for anything else. Lines are full-width rectangles (6px radius, 4px 6px padding, 32px min height, 44px on a phone), Row Hover on hover, divided by 1px Row rules. Done notes drop to Haze. The step-head checklist uses the same marks as 10px dots (crosshair, ring, dashed ring), with Fits Green for done and amber for waiting.

### Named Rules
**The Named Mark Rule.** Every state on the chart has its own shape, so it reads without colour: ring = risky, crosshair = can't play, dashed ring = can't render, amber dot = note, halo = your own track, white double ring = chosen. The same mark appears wherever the state is listed.

## Do's and Don'ts

### Do:
- **Do** take colours from the tokens (`var(--accent)`, `var(--panel)`, `var(--amber)`…); the text on any filled Star Blue, red or amber is Sky (#0b1124, `var(--on-accent)`).
- **Do** keep each signal colour to its one meaning: Fits Green fits, Annotation Amber annotates, Night-Vision Red needs the eye.
- **Do** separate surfaces by stepping the shade ladder (Sky → Plate → Row → Row Hover).
- **Do** use a pill for a tag or toggle and a rectangle for an action.
- **Do** give every state on the chart its named mark, and reuse that mark wherever the state is listed.
- **Do** keep figures tabular and times amber on the chart.
- **Do** keep hover-only affordances behind `(hover: hover) and (pointer: fine)`, and grow touch targets to 44px below 900px.
- **Do** honour `prefers-reduced-motion`, as the tour, the detail-page header and the loading bars already do.

### Don't:
- **Don't** use red for anything that isn't asking to be fixed, or for decoration.
- **Don't** use Star Blue for headings, decoration or a second emphasis.
- **Don't** frame any surface but the sky plate, or put a shadow on anything that doesn't float.
- **Don't** add a second typeface or a weight beyond 400, 600 and the detail-page 700; never fall back to the webview's light native fields.
- **Don't** carry status by colour alone; a risky, can't-play or can't-render state always has its mark.
- **Don't** add more raw hex to the night chart block: its chart colours (#c9d0e6 five times, #1a2758, #131d42, #2c3a78, #1f2a56, #26326a, #16214a) are tokens only in this document today, not CSS custom properties.
- **Don't** take the other screens as reference yet: they still carry pre-redesign treatments (the transition editor's mix-point colours #7dcfff, #bb9af7, #ff9e64, the sync notice's #3a1d26, the title bar close's #e5484d, a second `.segmented` rule at 7px radius, and the night chart restyled by cascading over the old timeline's `.prep-block` and `.prep-scroll` rules rather than replacing them). Bringing them into the Night chart is the next work.
