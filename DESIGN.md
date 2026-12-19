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

<!-- impeccable:design-map -->
Name: Stelly
Colors: primary: star-blue #a9c5ff; secondary: annotation-amber #e9b45a; tertiary: night-vision-red #ff5a4e; neutral: sky #0b1124; primary: star-blue-lit #c6d8ff; tertiary: fits-green #9fd49a (+11 more in the sidecar)
Fonts: Atkinson Hyperlegible Next (headline, set-name, lead, title, body, small, label, panel-label, star-name, clock); ui-monospace (mono)
Type sizes: headline 26px, set-name 20px, lead 17px, title 15px, body 13px, small 12px, label 11px, panel-label 12px, star-name 12px, clock 11px, mono 11px
Spacing: hair 2px, xs 4px, sm 6px, md 8px, gap 10px, lg 12px, xl 16px
Radius: xs 4px, sm 6px, md 8px, lg 10px, pill 999px, round 50%
North Star: "The Night chart"
Rules:
- The Night-Vision Red Rule. Red is for what needs the eye and nothing else: a risky ring, a can't-play crosshair, a can't-render dashed ring, a destructive action, an error.
- The One Star Rule. Star Blue means selected or acted on.
- The Annotation Rule. Amber annotates: times, the energy curve, the slot, notes, ok transitions.
- The One Face Rule. One family, Atkinson Hyperlegible Next, at two weights.
- The One Plate Rule. On any screen, only the sky plate carries a frame.
- The Floating Shadow Rule. A shadow means it floats over the page (a FAB, a menu, a drawer).
- (+2 more)
Elevation:
- Floating button: 0 4px 14px rgba(0, 0, 0, 0.4)
- Popover: 0 6px 18px rgba(0, 0, 0, 0.45)
- Drawer: 0 -8px 28px rgba(0, 0, 0, 0.45)
- Tour shade: 0 0 0 2px var(--accent), 0 0 0 100vmax rgba(5, 8, 20, 0.72)
- Accent ring: inset 0 0 0 1px var(--accent)
Don't:
- Don't use red for anything that isn't asking to be fixed, or for decoration.
- Don't use Star Blue for headings, decoration or a second emphasis.
- Don't frame any surface but the sky plate, or put a shadow on anything that doesn't float.
- Don't add a second typeface or a weight beyond 400, 600 and the detail-page 700; never fall back to the webview's light native fields.
- Don't carry status by colour alone; a risky, can't-play or can't-render state always has its mark.
- Don't add more raw hex to the night chart block: its chart colours (#c9d0e6 five times, #1a2758, #131d42, #2c3a78, #1f2a56, #26326a, #16214a) are tokens only in this document today, not CSS custom properties.
- Don't take the other screens as reference yet: they still carry pre-redesign treatments (the transition editor's mix-point colours #7dcfff, #bb9af7, #ff9e64, the sync notice's #3a1d26, the title bar close's #e5484d, a second `.segmented` rule at 7px radius, and the night cha...
Components (16): Buttons, Chips, Inputs, Panels, Signature: To check, Named Rules, Button, Primary Button, Danger Button, Chip, Step Tabs, Segmented Control, Input, Panel, To Check, Sky Plate
Full: .impeccable/design-full.md (read a section when you need its detail)
