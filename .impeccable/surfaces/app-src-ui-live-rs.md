---
version: 1
slug: "app-src-ui-live-rs"
primary_target: "app/src/ui/live.rs"
related_targets: ["app/src/ui/dj.rs"]
---

# Surface: Live

- Scope: the Live view (app/src/ui/live.rs, with the now deck it shares from dj.rs); extends the established Night chart world, no DESIGN.md change.
- Mode: Operate.
- Audience and job: a DJ at the event. The laptop by the sound system is glanced at from across the booth; the phone in hand takes a request or just watches.
- Must read at a glance (user): what plays and how long is left, what comes next and whether it is safe, where we are in the set.
- Would fail (user): too much to read, easy to misclick, a bright screen, hiding the set's plan.
- Constraints: dark; Night chart tokens and marks; standard controls; desktop and phone.

## Direction contract

THESIS: One thing at a time: what plays now owns the screen at stage-monitor size, with the next track waiting just under it; the category default it refuses is two equal decks and a wall of small controls.

OWN-WORLD: Night chart unchanged: navy sky and plate, chalk text, star-blue accent for the one action, amber for times and the countdown, the night's marks (ring risky, dashed amber ok, solid smooth) on the transitions; Atkinson Hyperlegible, tabular figures.

STORY: The DJ glances: the title and a huge amber countdown say what plays and when it changes; the tray under it says what comes next and whether its way in and out is safe; the star strip on top says where the night is. Taking a request is the one prominent action; stopping the set asks for a second press.

FIRST VIEWPORT: The set's star strip with the playhead across the top; a large now card (cover, title, artist and tempo, countdown at display size, the transition it counts to); under it the next tray (next title, its in and out marks, Take a request); coming-up and the rest of the controls below the fold.

FORM: surface roll, dealt lead of the second hand ("Focus card"), grounded list position 7 of 7; seed:2f6bfc8432d73653. Raised by: on a phone the next track is one swipe away and the now card owns the screen (vertical feed); a change ahead stays lit until seen (gate board).

FINISH: "unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance"
