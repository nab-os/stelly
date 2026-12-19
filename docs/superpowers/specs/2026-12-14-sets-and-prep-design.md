# The Set screen, part 2: saved sets and Prep

2026-12-14 · branch from `set-live` (part 1, unpushed; stacked on `dj-controls` → PR #231)

## Intent

Stelly is for DJs to discover tracks and to prepare sets that play by
themselves during an event. Part 1 made the night playable and steerable
(Live). Part 2 is the preparation: on the evening before a gig, shape a
three-hour night, check its risky transitions, and trust it to play.

Today's Prep tab is the old DJ-view timeline, tidied: a sideways row of big
covers with cut-off text between them. About seven tracks fit on screen,
nothing shows the night's shape, and the plan lives only in the queue that is
playing now. Sasha found it impractical (screenshot, 2026-12-14). In the
mockups Sasha chose a **timeline of the night** (option 1) over a setlist.

A **set** becomes a document prepared ahead of time, kept in Library → Sets,
planned in Prep, and loaded into Live with *Start set*.

## Decided with Sasha

- One Set screen with two tabs, Prep and Live (part 1 built Live).
- Prep is a timeline of the night against clock time (mockup option 1, in
  `.superpowers/brainstorm/*/content/prep.html`), not a setlist.
- Sets are prepared and saved ahead of time; several can exist, one per gig.
- At the event the night streams from the server; *Make offline* is part 3.
- Auto and Steer (part 1) keep their meaning. Everything in a prepared set is
  locked unless marked open in Prep.
- Source of tracks: **both, crate first**. A set has a crate of hand-picked
  tracks, each pinned to a time (an anchor) or loose. *Draft the set* places
  anchors, fits the loose crate tracks, and fills the rest from the space. A
  **crate only** switch drafts from the crate alone.
- Today's saved mixes become sets with no time slot and no curve.
- **Anchor times are approximate.** The draft picks how many tracks bridge
  to an anchor so it lands as near its time as it can, usually within a
  minute or two. The timeline shows the time the track actually starts, next
  to the time asked for. No exact anchors.

## Goals

1. **Library → Sets.** A list of sets, newest first: name, date and time slot,
   length, track count, and how ready it is ("rendered", "rendering 40%",
   "2 risky"). Actions: open in Prep, start (loads into Live), rename,
   duplicate, delete, export to the provider as a playlist (as saved mixes do
   today). *New set* asks for a name, start and end time, and an energy shape.
   The existing saved mixes show here too, as sets without a slot.
2. **The set document** (server-side, per account) holds:
   - name; optional date; start and end clock times (or none, for a former
     saved mix);
   - the energy curve: a few control points (time → energy percentile 0–1),
     from a preset shape the person then drags;
   - the crate: tracks with an optional anchor time each;
   - the tracks in order, each marked *mine* (from the crate or placed by
     hand), *Stelly's* (drafted) and *open* or *locked*;
   - the transitions: the way chosen per pair and its blend (as part 1's
     picks), or the planner's;
   - a *crate only* flag.
3. **Draft the set.** In one go, Stelly:
   - places the anchors at their times;
   - fits the loose crate tracks between them where the curve's energy and
     the mixing suit them best;
   - fills each remaining stretch between two kept tracks with a planned
     bridge whose tracks follow the curve's energy there, from the space, or
     only from the crate with *crate only*;
   - aims for the slot's length, ending near the end time.

   Drafting replaces only open, Stelly-made tracks, never the person's own or
   locked ones. *Draft again* re-rolls the open ones.
4. **The timeline (Prep).**
   - Tracks are blocks along the clock: width = how long it plays, height =
     energy, colour = key. Mine are solid; Stelly's are lighter.
   - The energy curve is drawn over the blocks, with handles to drag;
     releasing one redrafts the open tracks it affects.
   - Each transition is a thin bar between blocks, coloured by level
     (smooth / ok / risky, part 1's), with the reason on hover or tap.
   - The header reads the summary: "23:00–02:00 · 41 tracks · 2 risky ·
     rendered to 23:48", and the shape preset.
   - It zooms from the whole night to about 20 minutes; it scrolls sideways
     and fits a 1600 px window without horizontal scrolling at the whole-night
     zoom.
5. **The transition editor.** Clicking a transition bar opens it under the
   timeline:
   - the two waveforms lined up at the run's tempo, the mix points marked;
   - the blend (bass swap / crossfade / cut);
   - hear 30 s;
   - other mix points (part 1's ways, as choices on the waveform, not a list
     of timestamps);
   - swap the incoming track (the picker ranks the bridging tracks);
   - lock or open.
6. **Editing tracks.** On a block:
   - drag it along the timeline to move it (it becomes an anchor at its new
     time);
   - drop a crate or search track onto the timeline (the gaps glow by fit);
   - remove it;
   - lock or open it;
   - see its card (cover, title, artist, BPM, key, energy).

   Every edit is undoable within Prep.
7. **The crate.** A side panel listing the set's crate: each track with its
   anchor time, or where it fits best if loose, and whether the draft used it.
   Add tracks from search, Library, the map, or a track's menu ("Add to set
   …"). Pin a time, or unpin.
8. **Readiness.** Once a set is saved, the server renders it in the background
   (part 1's render machinery), so it is ready by the gig. The header and the
   Sets list say how far the render has got. A risky transition stays visible
   until fixed or accepted.
9. **Start set (Live).** Loads the set into the play session as one mix
   segment, from its first track, or from where the clock says it should be
   when started late. It is locked except where marked open. Live, Auto and
   Steer then work as in part 1. The saved set stays as prepared. Starting
   offers to keep what actually played as a new set afterwards ("Saturday as
   played").

## Non-goals

- Make offline (part 3).
- Sharing sets between accounts, or collaborative editing.
- Live performance on decks (EQ, loops, jog), as in part 1.
- A setlist (list) view; the timeline is the view.

## Anti-goals

- A Prep that needs scrolling to see the shape of the night.
- Raw scores, timestamps or numbers where a level, a colour or a picture says
  it (part 1's rule).
- Stelly changing a track the person chose, or one they locked.
- Changing what is heard when a set is edited while it is playing: a set in
  Live is the session's copy, and Prep edits the saved document only.
- Breaking older builds: new routes, new tables and serde defaults, as before.

## Constraints found in the code

- **Saved mixes** are the table `mixes(id, user_id, name, sounds_like,
  plan_json, first_track, track_count, seconds, created_at)`, with
  `/api/mixes` and `/api/mixes/{id}` (get, rename, delete), `.../export`, and
  Library views `View::Mixes`, `View::SavedMix` (core `api::SavedMix`).
  `plan_json` is a `MixPlan` (tracks and ways). Sets extend this or sit beside
  it; schema changes need a migration in `db.rs` `migrate()`.
- **Planning towards a track:** stelly-mix `set::bridge(library, first, last,
  between, options)` plans from one track to arrive at another through N.
  Every transition is at `first`'s tempo, within `max_stretch`, and the
  planner knows nothing of energy. The server's `bridges::fill` and
  `/api/mix/fill` already use it, and `Options::avoid` excludes tracks.
- **Energy** is Stelly's percentile (`core/src/energy.rs`, `Engine::energy`).
  The draft must limit the library handed to the planner to the tracks whose
  energy fits the curve over that stretch (as Steer does with its band), or
  re-rank afterwards.
- **Tempo** within a bridge stays at its first track's tempo. A night that
  moves tempo does so at kept tracks (anchors, crate tracks), where a new
  stretch starts at that track's own tempo, or by cutting.
- **Rendering:** `/api/mix/render` renders a `MixPlan` to an MP3 stream
  (192 kbps, ≈86 MB an hour), ahead of the playhead, a track at a time; a
  whole set at once is more memory than the server has, so it renders
  stretch by stretch and keeps the result on disk.
- **The run cap:** a mixed run is at most 60 tracks (`RUN_UP_TO`). A
  three-hour set of about 45 tracks fits in one, and a longer one is split.
- Part 1's levels, `Session::gap`, locks and the undo stack are the vocabulary
  for transitions and edits in the session. Prep edits a document, not the
  session, so it needs its own undo.

## Approaches considered

- **A. Sets as their own document and table, the planner run server-side per
  stretch (chosen).** A `sets` table (or `mixes` extended with the new
  columns), a `/api/sets` family of routes, drafting on the server where the
  space, energy and the mix library live, and the app editing the document
  through small ops, as the session does. This keeps Prep's edits off the
  playing session and reuses the render and fill machinery.
- B. Sets as a frozen copy of the session (save the queue with its picks and
  pins). This is quick, but drafting, the curve and the crate do not fit the
  session's shape, and editing a set would mean loading it to play.
- C. Drafting in the app. Rejected: the app has neither the mix library nor
  the energies, and phones would struggle.

## Calls (mine, adjustable)

- Shapes offered: warm-up → peak → close (default), steady, build all night,
  two peaks. A curve has 3–7 handles, and the energy between them is smooth.
- A drafted track's energy may sit within ±0.08 of the curve at its start
  time. When fewer than 20 tracks qualify, the band widens step by step to
  ±0.2.
- A loose crate track goes where its energy is nearest the curve and both of
  its transitions score best. A crate track that fits nowhere is listed in
  the crate as "doesn't fit", never forced in.
- *Crate only* leaves a stretch it cannot fill as a cut, marked risky with
  the reason "nothing in the crate mixes here".
- The slot's end time is a target. The draft stops at the first transition
  after it, and a set may run up to one track over.
- Prep's undo covers the last 20 edits to the document, kept in the app per
  open set.
- Starting late picks the track that should be playing at the clock time and
  starts there at its beginning, not mid-track.
- Background render: one set at a time, the set starting soonest first. A
  set is re-rendered from the first changed transition after an edit.
- "As played" history: offered by Live when a started set ends or is
  stopped. One tap saves it as a new set (no slot).

## Calls after the builder check (mine, adjustable)

- **What Start set plays.** Start loads the set's plan as a mix segment. A
  render is keyed by its plan, so the render prepared ahead of time is the
  one Live streams. Only stretches that change in Live (open tracks re-filled,
  steered, swapped) render anew, through part 1's render takeover.
- **More than 60 tracks.** A set over the run cap is split into consecutive
  runs at the calmest transition scoring *smooth* nearest the middle. The
  split shows as a seam on the timeline, and Start loads one mix segment per
  run, back to back.
- **Sets without a slot** (former saved mixes, "as played" sets). The
  timeline counts from 0:00 as time into the set. Drafting and the curve are
  off until a slot is given, which can be added in Prep. Sets extend the
  `mixes` table with nullable columns, so old builds keep reading these rows
  as saved mixes.
- **The curve in Live.** Open tracks of a started set follow the set's curve
  at that clock time when Auto or endless fills them. A lit steer button
  overrides the curve for as long as it is lit (part 1's Steer).
- **Redrafting.** A draft is a server job with progress, cancellable; a newer
  edit to the same set cancels and replaces a running one. A redraft is one
  undo step. The document has a revision number; a save against an older
  revision is refused and the app reloads it, so the last save wins.
- **Clock and time zone.** A set stores the UTC offset of the device that made
  it; start, end, anchors and *Start late* use it. A slot crossing midnight
  ends the next day. Undated sets render after dated ones.
- **Crate only, too few tracks.** The draft stops where the crate runs out and
  the header says so ("ends 01:20 · 40 min short"). It never pads with
  cuts.
- **Render budget.** Everything in a set renders, open tracks included, so it
  is ready if nothing changes. Renders of sets dated more than a week ago, or
  undated and not opened for a week, are evicted first, oldest first, when
  the cache passes 5 GB.

## Left to the builder

- Whether sets extend `mixes` or get their own table (with saved mixes
  migrated or shown through a view).
- How the curve's handles are stored and interpolated.
- How drafting is split into server jobs and reports progress.
- Timeline rendering in the app (SVG or canvas, as the map uses canvas) and
  its zoom levels.
- The exact phone layout of Prep (Prep is for desktop first; on a phone it
  must at least show the night and open the editor).
