---
name: Stelly
description: A music player for DJs to discover tracks and prepare sets that play by themselves.
colors:
  night: "#12131a"
  console: "#1b1d26"
  row: "#23262f"
  row-lit: "#2c303b"
  signal-blue: "#7aa2f7"
  signal-blue-lit: "#8fb3ff"
  starlight: "#e5e7ef"
  dusk-grey: "#8b90a3"
  go-green: "#9ece6a"
  caution-amber: "#e0af68"
  alarm-red: "#f7768e"
typography:
  headline:
    fontFamily: "system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "26px"
    fontWeight: 700
    lineHeight: 1.2
  lead:
    fontFamily: "system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "17px"
    fontWeight: 600
    lineHeight: 1.3
  title:
    fontFamily: "system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "15px"
    fontWeight: 600
    lineHeight: 1.4
  body:
    fontFamily: "system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.5
  small:
    fontFamily: "system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.5
  label:
    fontFamily: "system-ui, -apple-system, Segoe UI, sans-serif"
    fontSize: "11px"
    fontWeight: 600
    lineHeight: 1.4
    letterSpacing: "0.08em"
  mono:
    fontFamily: "ui-monospace, SF Mono, Menlo, Consolas, monospace"
    fontSize: "11px"
    fontWeight: 400
    lineHeight: 1.4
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
  lg: "12px"
  xl: "16px"
components:
  button:
    backgroundColor: "{colors.row}"
    textColor: "{colors.starlight}"
    typography: "{typography.body}"
    rounded: "{rounded.sm}"
    padding: "6px 12px"
  button-hover:
    backgroundColor: "{colors.row-lit}"
  button-primary:
    backgroundColor: "{colors.signal-blue}"
    textColor: "{colors.night}"
    rounded: "{rounded.sm}"
    padding: "6px 12px"
  button-primary-hover:
    backgroundColor: "{colors.signal-blue-lit}"
  button-danger:
    backgroundColor: "{colors.row}"
    textColor: "{colors.alarm-red}"
    rounded: "{rounded.sm}"
    padding: "6px 12px"
  button-danger-hover:
    backgroundColor: "{colors.alarm-red}"
    textColor: "{colors.night}"
  chip:
    backgroundColor: "{colors.row}"
    textColor: "{colors.dusk-grey}"
    rounded: "{rounded.pill}"
    padding: "2px 10px"
  chip-active:
    backgroundColor: "{colors.signal-blue}"
    textColor: "{colors.night}"
  icon-button:
    textColor: "{colors.dusk-grey}"
    rounded: "{rounded.round}"
    size: "32px"
  icon-button-hover:
    backgroundColor: "{colors.row-lit}"
    textColor: "{colors.starlight}"
  segmented:
    backgroundColor: "{colors.row}"
    rounded: "{rounded.md}"
    padding: "2px"
  segmented-active:
    backgroundColor: "{colors.signal-blue}"
    textColor: "{colors.night}"
  search-input:
    backgroundColor: "{colors.row}"
    textColor: "{colors.starlight}"
    rounded: "{rounded.sm}"
    padding: "6px 8px"
  panel:
    backgroundColor: "{colors.console}"
    rounded: "{rounded.lg}"
    padding: "12px"
  row-selected:
    backgroundColor: "{colors.signal-blue}"
    textColor: "{colors.night}"
---

# Design System: Stelly

## Overview

**Creative North Star: "The Night Console"**

Stelly is used where the lights are low: in a booth before a set, on a laptop beside the decks, on a phone at the edge of a dance floor. The interface is a console for that place. It is dark from edge to edge, so the window reads as one surface; it holds still while the music moves; and it speaks in a few precise signals that can be read at a glance, never in decoration.

The mood is calm, precise and quiet. Covers, track names, the night's timeline and the curve of a set lead; the chrome recedes into a ladder of near-black shades. Colour is spent only where it means something: the blue signal for what is selected or acted on, and a traffic light of green, amber and red for whether something fits, needs a look, or will fail. A screen with no problems on it is almost monochrome.

Depth is tonal, not physical. Surfaces are separated by shade, and shadows belong only to what floats above the page: menus, popovers, the round action button, a sheet on a phone. Rejected on purpose: lifted panels with ambient shadows, a dense pro-tool look that crams everything on screen, and a warm, playful skin that competes with the music.

**Key Characteristics:**
- One dark surface edge to edge, the title bar included.
- Depth from a four-step shade ladder, not from shadows.
- One signal colour; a three-colour traffic light with fixed meanings.
- Small, quiet type (13px body) with uppercase labels for sections.
- Pills are tags and toggles; rectangles are actions.

## Colors

A near-black blue ladder with one cool signal and a traffic light, borrowed from the Tokyo Night family and used sparingly.

### Primary
- **Signal Blue** (#7aa2f7): the only accent. Selected rows, the active option of a segmented control, the primary button, focus borders on inputs, the playing track, the title bar mark. Lit to **Signal Blue Lit** (#8fb3ff) on hover.

### Status
- **Go Green** (#9ece6a): fits the slot, smooth transitions, ready, a route's first point on the map.
- **Caution Amber** (#e0af68): ok-but-watch transitions, notes, waiting to render.
- **Alarm Red** (#f7768e): risky transitions, tracks that can't play, destructive actions, a route's last point.

### Neutral
- **Night** (#12131a): the page and window background, and the text colour on any Signal Blue or status fill.
- **Console** (#1b1d26): panels, the main area, the player.
- **Row** (#23262f): rows, buttons, chips, inputs, segmented tracks, the timeline's ground.
- **Row Lit** (#2c303b): hover on any of the above; scrollbar thumbs.
- **Starlight** (#e5e7ef): body text.
- **Dusk Grey** (#8b90a3): secondary text, section labels, idle icons and chips.

### Named Rules

**The One Signal Rule.** Signal Blue means "this is selected, active or the thing you act on", nothing else. It is never decoration, never a heading colour, never a second brand tint.

**The Traffic Light Rule.** Green, amber and red mean fits / needs a look / will fail, with the same meaning on every screen: the timeline, the checklist dots, the sets list, Live's readiness and the map's route ends. A status colour never carries any other meaning.

**The Quiet Screen Rule.** A screen with nothing to fix is close to monochrome. If a calm screen shows several colours, something is spending colour without meaning.

## Typography

**Body Font:** the system UI face (system-ui, -apple-system, Segoe UI, sans-serif), so Stelly looks native on Linux, Windows and Android and costs no download.
**Mono Font:** ui-monospace (SF Mono, Menlo, Consolas) for technical readouts only.

The scale is small and tight, as a console's labels are: most text is 11 to 13px, with size steps reserved for the few things that name where you are.

### Hierarchy
- **Headline** (700, 26px, 1.2; 22px on a phone): a detail page's subject, the track, album or artist name in its hero. With the map's route-end marks, the only 700 in the app.
- **Lead** (600, 17px, 1.3): the heading of a step or card, such as Ready's verdict, a tour card, the set waiting to start on Live.
- **Title** (600, 15px, 1.4): the name of the open set or screen section.
- **Body** (400, 13px, 1.5): everything by default; rows, buttons, forms.
- **Small** (400, 12px, 1.5): secondary lines, muted notes, segmented options; the most-used size of all.
- **Label** (600, 11px, uppercase, 0.08em tracking): section headings in panels and top bars, in Dusk Grey; chips at 11px without the uppercase.
- **Mono** (400, 11px): technical values such as the last step of a pipeline.

### Named Rules

**The Small Steps Rule.** Weight 600 and a few size steps carry hierarchy; 700 belongs to the detail-page headline and the map's route ends alone. A bigger size is earned by naming the page or the step, not by emphasis.

## Layout

Two rows fill the window: the workspace, then the player across its full width. The workspace is the main area with a panel docked to its right (12px gaps and outer padding, 0 at the bottom). Below 900px the docked panel leaves the row and slides over the main area as a drawer that stops at the player; 480px tightens a few screens further.

The main area has one scroller, padded 14px 16px with 96px at the bottom so the last row clears the floating buttons. Spacing follows a 2 / 4 / 6 / 8 / 12 / 16px rhythm, with 8px the default gap between siblings and 6px inside controls; 10px appears often as panel and card padding and is the one off-scale value in common use.

Interaction density follows the pointer, not the width: `(hover: hover) and (pointer: fine)` reveals hover-only affordances such as a row's more button; `(hover: none)` keeps them visible, and narrow screens raise tap targets to 36 to 44px.

## Elevation & Depth

Flat, with tonal layering. Night is the floor, Console sits on it, Row sits on Console, Row Lit answers the pointer. Shadows exist only for things that float over the page.

### Shadow Vocabulary
- **Float** (`0 4px 14px rgba(0, 0, 0, 0.4)`): small floating controls and popovers.
- **Sheet** (`0 8px 28px rgba(0, 0, 0, 0.5)`): menus, dialogs and drawers over the workspace.
- **Lit ring** (`inset 0 0 0 1px #7aa2f7`): a chip or option lit without being filled.
- **Go ring** (`inset 0 0 0 1px rgba(158, 206, 106, 0.55)`): a drop target that fits.

### Named Rules

**The Shade Ladder Rule.** Separate surfaces by stepping one shade up the ladder (Night, Console, Row, Row Lit), never by adding a shadow or a border. A shadow on something that does not float is a bug.

## Shapes

Gently rounded everywhere, and rounder as things get smaller and more touchable: panels and the main area at 10px, cards and segmented tracks at 8px, buttons and inputs at 6px, small marks at 4px. Pills (999px) are reserved for chips; circles (50%) for icon buttons, avatars and artist images. Borders are rare: a 1px Row line under top bars, and a 1px transparent input border that turns Signal Blue on focus.

**The Pill-or-Rectangle Rule.** A pill is a tag or a toggle; a rectangle is a verb. Never put an action that changes something in a pill, nor a filter or state in a rectangle.

## Components

### Buttons
Quiet rectangles that become loud only when they are the one thing to do.
- **Default:** Row fill, Starlight text, 6px radius, 6px 12px padding, 6px gap to an icon (16px). Hover: Row Lit. Disabled: 40% opacity, default cursor.
- **Primary:** Signal Blue fill, Night text, weight 600; hover Signal Blue Lit. One per view.
- **Danger:** Row fill with Alarm Red text; hover fills Alarm Red with Night text.

### Chips
Small pills for tags, filters and toggles: Row fill, Dusk Grey text, 11px, 2px 10px padding. Active: Signal Blue fill, Night text (hover Signal Blue Lit). Lit (on but not chosen): Signal Blue text with the Lit ring. Danger chips follow the danger button.

### Icon buttons
32px circles, transparent, Dusk Grey icon (18px). Hover: Row Lit fill, Starlight icon. Active or liked: Signal Blue icon.

### Segmented control
Two to four options, exactly one lit: a Row track (8px radius, 2px padding and gap) holding transparent Small-type buttons; the active one fills Signal Blue with Night text, weight 600.

### Inputs
Search and text fields: Row fill, 1px transparent border, 6px radius, 6px 8px padding, inherited font. Focus: border turns Signal Blue.

### Panels
Console fill, 10px radius, 12px padding, flex column. Headed by a Label in Dusk Grey, uppercase with 0.08em tracking.

### Rows
List rows on Console, Row Lit on hover. Selected: Signal Blue fill with Night text (artist and muted lines too). Playing: Signal Blue text, title at weight 600. Names that open a page stay text-coloured until pointed at.

### Signature: the night timeline
Prep's timeline of a set: blocks as wide as each track plays and as tall as its energy, the person's own tracks in Signal Blue, Stelly's picks in a neutral shade, tracks that can't play hatched in Alarm Red; a row of transition pieces under the blocks in the traffic-light colours; the energy curve over it in Caution Amber; the clock beneath. It is the one place where colour is dense, because every colour there is a status.

## Do's and Don'ts

### Do:
- **Do** take colours from the tokens (`var(--accent)`, `var(--row)`…); the text on any filled Signal Blue or status colour is Night (#12131a).
- **Do** keep status colours to their meanings: Go Green fits, Caution Amber needs a look, Alarm Red fails.
- **Do** separate surfaces by stepping the shade ladder (Night → Console → Row → Row Lit).
- **Do** use a pill for a tag or toggle and a rectangle for an action.
- **Do** keep hover-only affordances behind `(hover: hover) and (pointer: fine)` and visible on touch.
- **Do** honour `prefers-reduced-motion`, as the drawers and moving rows already do.

### Don't:
- **Don't** hard-code #12131a, #8fb3ff or #e0af68 in rules; they are tokens today only by convention and appear raw 17, 5 and 15 times.
- **Don't** put a shadow on anything that doesn't float, or lift panels off the page.
- **Don't** use Signal Blue for decoration, headings or a second emphasis.
- **Don't** remove an outline without giving keyboard focus a visible replacement; today no control has a `:focus-visible` style.
- **Don't** define a component twice: `.segmented` has two conflicting rule sets (8px and 7px radius).
- **Don't** reach for weight 700 or a new size for emphasis outside the detail-page headline; use 600, Dusk Grey or a label instead.
