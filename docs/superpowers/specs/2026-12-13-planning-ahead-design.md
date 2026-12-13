# Planning ahead in the DJ view

2026-12-13 · branch `dj-controls` (after the DJ controls work)

## Intent

The DJ view now lets the listener steer a set gap by gap. Planning further
ahead, the next half hour or the way to a track they want at a given time,
is still slow: one gap at a time, no sense of time, no way to tell what is
locked from what the server may still change, and pins only work inside one
mix. These eight features (from the list of ten; keyboard control and an
energy curve left out) make planning ahead quick and trustworthy.

## Features

1. **Auto-advance.** Choosing a way in *Ways to mix* moves the chooser, and
   the selection, on to the next gap that is not planned yet (no pick, not a
   mix segment's own way, not a pin's fill). At the end of the timeline it
   closes.
3. **Mine or the server's.** Each gap of the timeline is marked *yours* (a
   pick, or a way chosen in a mix segment), *mix* (a mix segment's planned
   way), *pinned* (a fill arriving at a pin) or *server* (the mixer's own,
   which may still change). *Keep the next N as planned* (N = what the
   timeline shows) picks the way each server gap mixes by now, in one undoable
   edit.
4. **One step further.** Every candidate track (the shelf, *Ways to mix*'s
   targets, the insert picker) shows how many good ways lead out of it at the
   run's tempo: "3 ways on" or "dead end". From a new server ranking,
   `/api/mix/onward`, one count per track, cached.
5. **Time axis.** Each gap shows the clock time it mixes, and the timeline's
   head the planned stretch's end time and length. An *end at* time (this
   device only, not shared) shows how far over or under the plan is.
6. **Rehearse.** A *rehearse* button plays the previews of the next N
   transitions back to back (each the existing *Hear* preview, about 30 s),
   the gap being heard highlighted; any click stops it.
7. **Fill between pins anywhere.** Across segments and in a mixed queue, not
   only inside one mix. A new core op puts a planned mix in place of the rows
   between two rows, as one mix segment.
9. **Crate.** A shared list of tracks to play "at some point", in the
   session. Each shows the gap it fits best among those the timeline shows
   (the existing `/api/mix/fits`) and its score there; dragging it to a gap,
   or *put in best gap*, places it the way the shelf does.
10. **Render what is planned.** *Render ahead* has the server lay out and
   render the mixed queue up to the last planned gap (pick or pin) instead of
   ten minutes ahead, so the status dots turn ready before playback gets
   there.

## Non-goals

Keyboard control, an energy curve, changing how sets are planned.

## Anti-goals

Nothing heard changes; the rules of the DJ controls (never change heard
audio, undo, shared session, older/newer builds) hold for all of it.

## Approaches

- **A. Mostly client-side, three server additions (chosen).** Auto-advance,
  the marks, the time axis and rehearse are the app's alone, from what the
  session and the previews already know. Server: `/api/mix/onward` (4), an
  `Op::Fill` (7), and a planned-horizon field the mixer honours (10). The
  crate is a session field (9).
- **B. Server renders a rehearsal stream** of the transition windows. Better
  sound continuity, but a new kind of render for something the previews
  already do. Rejected for now.
- **C. Fill across segments by chaining existing ops** (removes, places and
  picks). No core change, but not one undoable edit and racy against the
  mixer. Rejected.

## Calls (mine, adjustable)

- *Keep the next N as planned* only picks in the mixed queue; a mix segment's
  ways are already its plan and are shown *mix*.
- `Op::Fill { from: usize, to: usize, tracks, kind }` replaces the rows
  strictly between rows `from` and `to` (both kept, both still to come) with
  `tracks` as one group of `kind`. Its undo is an `Op::Fill` back with the old
  tracks as plain rows joining the segment before: their old grouping is not
  restored, and the undo label says so ("fill to X — the old rows come back
  ungrouped"). It is on the `Op::Edit` allow-list.
- The planned horizon is `Session::plan_until: Option<i64>` (a track id),
  set by *render ahead* and cleared once played past; the mixer lays out to
  the further of ten minutes and that track.
- The crate keeps at most 50 tracks, oldest dropped; a track played or put in
  the queue leaves it.
- The *end at* time is kept in the device's preferences.
- `/api/mix/onward` counts ways out scoring at least the set planner's
  `min_transition` (0.35), within the stretch limit, at the given tempo.

## Left to the builder

Layout and wording in the app's voice; how many crate fits are asked at once;
cache sizes.
