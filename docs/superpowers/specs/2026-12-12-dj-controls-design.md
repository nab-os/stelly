# DJ controls: steering a set from the DJ view

2026-12-12 · branch `dj-controls`, stacked on `queue-and-mixes` (PR #231)

## Intent

The DJ view (`app/src/ui/dj.rs`) shows a set as it plays and lets the
listener change *which tracks* come next. It does not let them change *how*
tracks go into each other, and nothing they do can be taken back. The goal is
to steer a set live, not just watch it: pick the transition, bring the next
track in early, see the set's shape and what is ready, and edit without fear.

## Goals (features 1–9 of the DJ-view review)

1. **Way chooser per gap.** Clicking a gap on the timeline lists the best
   few ways (phrase pairs) between those two tracks, not only the one the
   server picked: where each mixes out and in, its length, tempo change, key
   move, score, and a preview. Choosing one makes it the way used.
2. **Blend style per gap.** Each way can be played as a *bass swap* (today's
   Linkwitz-Riley swap), a *crossfade* (equal power), or a *cut* (the next
   track comes in hard at the hand-over, with a few milliseconds of fade).
3. **Mix now.** A button on the Now deck brings the next track in at the
   soonest way out of the playing track that can still be rendered in time.
   Greyed out, with the reason, once the track has started mixing out or
   nothing is soon enough.
4. **Two-track waveform.** The Now deck shows the incoming track's waveform
   under the outgoing one, lined up over the transition, at the set's tempo.
5. **Shape strip and drift.** Under the timeline, per track: BPM as it
   plays, Camelot key, energy (the 0–1 percentile of `core/src/energy.rs`).
   And the run's tempo drift: how far the track playing is from its own
   tempo, with a *back to native* action that replans the run's next joins
   to walk the tempo back within the stretch limit.
6. **Gap status.** Each gap of the timeline shows whether its transition is
   rendered, rendering, or a cut, and why it is a cut (not analysed, tempo
   out of reach, no phrases go, run too long), with the fix where there is
   one (analyse the track).
7. **Longer look-ahead.** The timeline shows the next 12 tracks, not 6, and
   folds to the next 3.
8. **Undo.** Every edit made from the DJ view or queue (replace, drop, put
   in, mix in next, replan, way picked, mix now, fill between) can be undone,
   last first, as long as undoing would not change what is already heard.
9. **Pins and fill between.** A track can be pinned. A replan or drop never
   moves or removes a pinned track. *Fill between* on two pinned tracks (or
   the track playing and a pin) plans the tracks between them anew so that
   the set arrives at the second.

## Non-goals

- Manual beat-matching, jog wheels, EQ knobs, loops, effects. Stelly plans
  and renders; it is not a deck.
- Headphone cueing on a second output.
- A new per-device setting for any of this. Choices live in the session so
  every device hears the same set.

## Anti-goals

- Anything that changes audio already heard, or makes the player gap or
  jump. Every change goes through the existing "never change what is heard"
  rule (`MixSegment::open_from`) and render takeover.
- Breaking older builds' sessions: every new session field has a serde
  default and goes after `queue` in the JSON.

## Constraints found in the code

- Blend style is one render-wide setting today (`stelly_mix::render::Settings::bass_swap`).
  Per-gap style needs a stelly-mix change: a `blend` on `Way`/`Transition`,
  honoured by `render_chain`, in a new tag (v0.8.0) that Stelly then pins.
- A render's key (`server/src/render.rs::key_of`/`marks_of`) must include
  the blend, so a re-blended plan is a new render that takes over from the
  old one.
- The mixed queue's joins are laid out by the server's mixer
  (`core/src/mixing.rs::lay_out` with `server/src/mixer.rs`), not edited, so
  choices there must be stored in the session for the mixer to honour.
- The set planner takes no list of tracks to leave out, and has no target
  last track. Fill between needs a planner that ends on a given track.

## Approaches considered

- **A. Choices stored in the session, honoured by mix edits and by the
  mixer (chosen).** In a mix segment a picked way is a mix edit (a new plan
  with that way), as today's edits are. In the mixed queue it is a
  `Session::picks` entry (from, to, way) that `lay_out` uses before asking
  the server's ranking. Undo, pins likewise in the session. Every device
  hears the same thing; the server's mixer and session format change.
- **B. Mixes only.** About half the work; on a mixed-queue gap the view
  would offer "make this stretch a mix" first. Rejected: the mixed queue is
  where the DJ view lives.
- **C. Client-side overrides.** Each device keeps its own choices and asks
  for renders. Rejected: devices would hear different sets, and the mixer
  would fight the client.

## Decisions

- Everything is shared through the session (approach A).
- Per-gap blend style is done properly in stelly-mix (new tag), not faked
  with short ways.
- Undo lives in the session, a short stack (the last 10 edits), shared
  across devices.
- Order of work: stelly-mix per-way blend → 1/2/3 → 4/5/6/7 → 8/9.

## Shape of the change (calls for the builder, adjustable)

- **stelly-mix v0.8.0:** `Blend { BassSwap, Crossfade, Cut }` on `Way` and
  `Transition`, serde default `BassSwap`; `render_chain` shapes each
  transition by its own blend; `Settings::bass_swap` stays as the default
  for transitions that do not say. A planner entry that plans a set from A
  that ends on B in about N tracks (beam search with B required last).
- **Stelly core:** `MixWay::blend`; `Session::picks`, `Session::pins`,
  `Session::undo`, with ops to set and clear them and to undo; `lay_out`
  honours picks.
- **Server:** `/api/mix/ways?from=&to=[&after=]` ranks the ways between two
  tracks (all phrase pairs within the stretch limit), `after` keeping only
  those out of A after a second of A; render key includes blend;
  `/api/mix/fill` plans between two tracks; `MixBrief` gains `energy`.
- **App:** a way chooser under a clicked gap (reusing `mix_pick`'s layout
  and `mix_preview`), blend switch in it, Mix now on the Now deck, the
  incoming waveform in `MixWave`, shape strip and drift under the timeline,
  status dot per gap from the render status, `AHEAD = 12` with a fold, an
  undo button in the DJ controls, a pin toggle on timeline and queue rows,
  *Fill between* in a pinned row's menu.

## Calls made after the builder check (mine, adjustable)

- **Back to native** cannot glide: a render plays at one tempo, its first
  track's. It ends the run at the next gap and starts a new one at the next
  track's own tempo; the join between them is a cut, as between any two
  runs. The drift readout says what it costs ("cuts into X").
- **Picks** are keyed by (from, to) and survive the two being moved apart
  and back; a replaced track's picks are cleared. `lay_out` honours a pick
  when it is within the stretch limit at the run's tempo and the run has
  room; otherwise the pick is set aside (kept, not used) and the gap's
  status says "your pick does not fit here". `/api/mix/ways` ranks at a
  given tempo (`tempo=`), the run's, defaulting to A's own.
- **Fill between** draws from the whole analysed library, steered by the
  surrounding mix's `like` when there is one, plans as many tracks as now lie
  between the two (at least one), and puts them in as a mix segment
  (`Op::Section`, `GroupKind::Mix`), the two pins kept.
- **Pins** are honoured by the app's edits, not enforced in
  `Session::apply`: drop and replace are not offered on a pinned row, a
  replan from before a pin fills up to it and keeps it and what follows.
  Plain moves, a group's drop, clearing the queue and endless top-ups ignore
  pins; the sort of what is upcoming keeps pinned rows where they are.
- **Undo** reverses only its own edit: each entry holds the rows (and the
  mix segment, or the pick) it replaced, and the rows that replaced them.
  It is refused, and the entry dropped with a line saying why, when those
  rows have changed since or undoing would change what is heard. Entries
  below it stay.

## Left to the builder

Exact layouts and copy (in the app's existing voice), how much lead time
Mix now needs (measured from render speed, at least the time to render one
track), how undo entries are encoded, and how the drift walk-back is
planned within the stretch limit.
