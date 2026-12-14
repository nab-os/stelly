# The Set screen, part 1: Live

2026-12-14 · branch from `dj-controls` (stacked on `queue-and-mixes`, PR #231)

## Intent

Stelly is for DJs to discover tracks and to prepare sets that play by
themselves during an event, with someone able to steer when they want to.
The DJ view and queue built up to `dj-controls` work, but they are not
intuitive. A review of the running app (screenshots in
`~/Pictures/stelly-dj-review-2026-12-14/`) found that:

- two mixing systems are exposed at once: mix segments and the mixed queue,
  the `mixed` chip, and the `cut` style;
- the queue panel and the DJ view show and edit the same tracks side by side;
- about 25 concepts have to be learned: picks, pins, *yours / mix / pinned /
  server* marks, keep N, fill, crate, render ahead, rehearse, mix now, back to
  native, end at, onward counts, and more;
- numbers carry no meaning for a DJ: scores such as 0.24, "2116 ways on",
  "out 2:42 · in 3:15 · 14 s";
- the timeline spends its room on covers, so gaps show as cut-off text;
- disabled controls look like faint text and give no reason.

Sasha confirmed this matched what they felt.

The redesign replaces the DJ view and, while it shows, the queue panel with
one **Set screen** that has two tabs, **Prep** and **Live**. It is three
projects, built in this order:

1. **Live** (this document): playing and steering the night.
2. **Saved sets and Prep**: a set is a document saved ahead of time
   (Library → Sets), with a time slot, an energy curve, anchors, a crate and
   the chosen transitions. It is planned on a timeline of the night and
   loaded into Live with *Start set*. Today's saved mixes become sets with no
   slot and no curve.
3. **Make offline**: the night streams from the server as today (venue
   internet is assumed reliable). *Make offline* downloads a set's whole
   render to the device as a backup, and Live switches to that copy if the
   server stops answering.

Each gets its own design and plan. Live comes first because it is the
smallest, it reuses what is already built, it works on today's queue before
sets exist, and it settles Auto and steering, which Prep's energy curve
builds on.

## Goals

**Live** is what the person at the event looks at and touches. It works on a
phone held as a remote, and on the desktop.

1. **Two decks.**
   - *Now*: cover, title, artist, tempo and key, and its waveform (`MixWave`)
     with the stretch where it mixes out shaded, the playhead, and a countdown
     ("mixes out in 1:42 · bass swap", "ends in 0:40" for a cut).
   - *Next*: the same for the incoming track, its waveform lined up under
     *Now* over the transition (today's incoming lane), and its state: ✓
     ready, rendering, or the reason it will cut.
2. **Coming up.** The next three transitions after *Next*, one line each:
   the two tracks, the clock time it happens, and a level, *smooth*, *ok* or
   *risky*, with the reason in words for *ok* and *risky* ("key clash",
   "tempo −6%", "not analysed", "no phrases fit"). A tap opens that
   transition in the Prep tab.
3. **Auto**, one switch, shared by every device (in the session).
   - *On*: Stelly may change anything that is not locked. It keeps the night
     going past the end of what is queued (today's endless), and it replaces
     an unlocked upcoming track whose transition in is *risky* or whose render
     failed, with the best track that bridges, before it reaches the lock
     horizon.
   - *Off*: what is queued plays as it is, mixed where it can be and cut where
     it cannot, and the night stops at the end of the queue.
4. **Steer: calmer / hold / more energy.** Three buttons, one of them lit,
   or none. Pressing one replans the unlocked tracks after the lock horizon,
   about the next 20 minutes, so that energy (the percentile from
   `core/src/energy.rs`) goes down, stays level, or goes up from the track
   playing. A lit button **keeps steering** for as long as it is lit: as the
   night moves on, the unlocked tracks coming within those 20 minutes are
   reshaped too, and what Auto adds follows it. Pressing it again turns it
   off, and pressing another switches to that one. It works with Auto on or
   off. Steering **may swap unlocked tracks for others from the library**,
   keeping their number and roughly their length, because the person asked
   for it. With Auto off it never adds tracks beyond the end of the queue.
5. **Mix now.** On *Now*: brings *Next* in at the soonest way out that can
   still be rendered in time (today's feature). When it cannot, it is
   disabled with the reason shown beside it, not just greyed.
6. **Request…** A search field. The chosen track is placed in the best gap
   after the lock horizon within the next ~20 minutes, by `/api/mix/fits`,
   and locked. Live says where it landed ("plays at 23:42, after Silence").
   When nothing fits there, it goes in at the first gap after the horizon
   with a cut, and Live says so.
7. **Undo.** Today's server-side undo stack, one button, with the label of
   what it will undo.
8. **Locks are automatic.** Auto and Steer never change what is locked:
   - single tracks the person put in themselves: a request, a track from the
     picker, one dragged in, a play next or add to queue;
   - transitions they picked (`picks`);
   - pinned tracks (`pins`, which the server has to start honouring).

   Albums, generated lists and mixes in the queue are **not** locked as a
   whole: Auto may fix a risky transition inside them, and Steer may reshape
   them. (Once sets exist, part 2, everything in a set the person prepared
   is locked unless they mark it open in Prep.) A hand-put track's lock
   needs a home in the session. Whether that is a pin or its own field is
   left to the builder. Everything up to the **lock horizon** is locked too: the track
   playing, *Next*, and whatever is already rendered within about the next 10
   minutes. Nobody presses *lock* in Live; Prep (part 2) gets an explicit
   lock.

## The Prep tab in this part

Until part 2, Prep holds today's planning tools, tidied up but not
redesigned: the timeline with its gaps, the ways chooser with blends, the
picker (replace, insert, drop), pins and fill between, and the crate. This
way nothing is lost before sets exist. It takes the clean-ups below.

## Removed from the screens

These stay in the code wherever part 2 will need them.

- The `mixed` chip. Opening the Set screen on a queue that is not mixed
  offers one button, *Mix this queue*. Live assumes mixing.
- The `cut` style chips (*like a DJ / mostly whole*). Live always uses
  *like a DJ*. The setting stays in Settings for the plain queue.
- The *yours / mix / pinned / server* marks, *keep N as planned*,
  *rehearse*, *render ahead* (always on now, up to the furthest locked
  track), *back to native*, *end at* (moves to sets), and the candidates
  shelf (*Out of X*). Prep's picker and *Request…* cover finding the next
  track.
- Raw scores and onward counts everywhere. A score becomes *smooth / ok /
  risky*. An onward count shows only as a *dead end* warning when it is zero.
- The queue panel while the Set screen is showing. The queue head's
  *DJ ▸* chip becomes *Set ▸*.

## Non-goals

- Saved sets, the energy curve, the timeline redesign, *Start set*,
  offline (parts 2 and 3).
- Decks to play by hand: jog wheels, EQ, loops, effects, headphone cueing.
- Changing how the plain queue panel works outside the Set screen.

## Anti-goals

- Anything that changes audio already heard, or makes the player gap or
  jump. Every change goes through the existing "never change what is heard"
  rules (`MixSegment::open_from`, render takeover, undo's refusals).
- A Live screen that has to be read: at a glance, at night, on a phone, it
  must say what plays, when it changes, and whether what comes is fine.
- A control that looks disabled without saying why.
- New concepts the person has to learn. Locks, the horizon and the levels
  come with Live, and nothing else does.
- Breaking older builds: new session fields get serde defaults and are left
  out when empty, as `picks`, `pins` and `crate` were.

## Constraints found in the code

- The session (`core/src/session.rs`) already holds `endless`, `mixed`,
  `cut`, `picks`, `pins`, `crate_tracks`, `plan_until` and the undo stack,
  and its ops include `Place`, `Fill`, `Pick(s)`, `Pin`, `PlanUntil`,
  `Edit`/`Undo`. Auto, Steer and Request are built from these, with new
  state only for what has no home yet (Auto's replacing, Steer's direction).
- The endless keeper (`server/src/endless.rs`) carries the queue on in the
  last list's mode or, for a mix, by planning a set `like` the mix. Steer's
  direction has to reach it.
- stelly-mix's set planner (`stelly-mix/src/set.rs`, `plan`) has no notion
  of energy. Stelly decides which tracks are eligible: the server hands the
  planner a library cut to the wanted energy band, or ranks by energy
  afterwards. Energy is Stelly's percentile, not stelly-mix's.
- `MIX_NOW_LEAD` (20 s) has not been measured against real render speed. The
  lock horizon depends on the same thing.
- Transition scores: `MIN_TRANSITION` is 0.35 (the onward count's
  threshold).

## Approaches considered

- **A. Build on `dj-controls`, replacing its screens (chosen).** Its server
  work is what the new design needs under other names: pins become anchors
  and locks, fill becomes filling to an anchor, the crate stays, the ways
  become the editor's mix points, onward counts become dead-end warnings,
  render ahead becomes rendering ahead to the horizon, and undo stays as it
  is. Its DJ view does not ship as it is.
- B. Ship `dj-controls` as it is, then redesign. Rejected: it would ship
  a screen already known to confuse, only to be taken apart.
- C. Start again from #231 and bring over only what is needed. Rejected: it
  redoes debugged work (picks, pins, fill and undo across segments) for no
  gain.

Order chosen: Live, then saved sets and Prep, then offline.

## Decided with Sasha

- One Set screen with two tabs, Prep and Live; Prep is a timeline of the
  night (part 2).
- Auto means "Stelly may change what is not locked"; off means the plan
  plays as written. The steer buttons work in both.
- Sets are prepared and saved ahead of time (part 2).
- What is locked: tracks put in by hand, picked transitions and pins;
  albums, lists and mixes are open to Auto and Steer (goal 8).
- Steer may swap unlocked tracks for others, even with Auto off, and a lit
  button keeps steering as the night moves on (goal 4).
- Streaming from the server, with *Make offline* as a backup (part 3).

## Calls (mine, adjustable)

- Levels: *smooth* for a way scoring 0.5 or more, *ok* from 0.35 to 0.5,
  *risky* below 0.35, a cut, or a failed render. The thresholds are to be
  checked by ear on a few sets.
- Lock horizon: the track playing, *Next*, and what is rendered up to 10
  minutes ahead, never less than *Next*.
- Steer replans the stretch from the horizon to about 20 minutes ahead, in
  one undoable edit. Steps per track are about ±0.1 of energy percentile for
  calmer and more, and ±0.05 band for hold.
- Steer's direction lives in the session, so every device sees which button
  is lit.
- A tap on a *Coming up* line switches to Prep with that gap selected,
  rather than opening an editor inside Live, so Live stays simple.
- Undo and Auto: each change Auto or a lit Steer makes is its own undo
  entry with a label ("Auto replaced Spirit Estuary", "Steer: calmer, 4
  tracks"). Undo takes back the last change whoever made it, and its button
  says which. The existing refusals hold.
- A queue that is one mix segment counts as mixed in Live even with `mixed`
  off. Live reads levels from whichever system mixes the gap.
- On a phone: the decks stacked, *Coming up* under them, and the buttons in
  a grid of large targets at the bottom.

## Left to the builder

- Whether Auto is the existing `endless` plus a new flag, or a new field that
  implies `endless`.
- How Auto picks a replacement (bridges ranking between the neighbours
  within the energy band) and when it gives up and lets a cut stand.
- How the energy band is applied to the planner (pre-filter or re-rank).
- Measuring `MIX_NOW_LEAD` and the horizon against real render times.
- How *Request…*'s search reuses the existing search box.
- Exact visual design, within the mockups in
  `.superpowers/brainstorm/*/content/layout.html` (option A).
