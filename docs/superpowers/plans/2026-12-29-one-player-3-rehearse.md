# One player, step 3: rehearsing in the player

Spec: `../specs/2026-12-28-one-player-design.md`. Playing the set for good and the Live tab stay as they are.

## Decisions

- `Op::Rehearse { rehearsal, name, pieces, parts, second, into }` puts the set's pieces on as `StartSet` does, without `Session::set`: so no clock, no guard, no record of what played. `second` is where in the night, `into` the transition into a track. What played is kept for *Back to*, as for a dig.
- `Session::rehearsal: Option<Rehearsal>`, `Rehearsal { set, from, starts, ends, only }`: the set (none for a pair), the minute its slot starts, the second of the night each track starts at, and whether only its transitions are heard. It leaves with the queue it came with.
- `Kind::Rehearsal { set }`. An older app reads it as a list and plays the same pieces.
- Transitions are read from the queue's own mixes, `LEAD` before to `TAIL` after, not sent. `Session::heard_out` says where the output goes once one is over.
- `Op::At { index, position }`: a row from a second of it, for a press on the night and between two transitions. `Op::Only { on }`: transitions only, or not.
- While only transitions are heard, next and previous go from one to the next, whoever presses: the bar, the queue, a second device, the lock screen. A place between two of them is the next one.
- `Update::rehearses`: the server knows of it. Without it the app says the server is to be updated where it offers to rehearse.
- No listen, no skip and no "heard in a dig" is noted while rehearsing.
- A transition not rendered yet is waited for, since a cut in its place would be a lie, and the wait is said on every device: `Trouble::Rendering { done }`. In the whole night the tracks play as they are meanwhile, and that is said: `Trouble::Unmixed`. Next goes on past either.
- A pair is a rehearsal of two tracks with `only`, set none, named "One into Two". A track offered for a gone one is a rehearsal of its part.
- The night: `timeline.rs`'s drawing without Prep's own context, for the steps and the player, `press` given a second.
- Notes go through `/api/sets/{id}` as today, from the player too, against the set as it is at that moment.
- The open set is the working set: `OPEN_SET` is what is kept. The card names it, opens it and closes it.
- A set's line is one sentence, the first of: can't play, can't render, not built, rendering, risky, over or short, notes, ready.
- Start, the offline copy, the export and the rest are in the set: Start in Ready, the rest in its ⋯.
- Gone: `preview.js`, `set-player.js`, `mix_preview.rs`, `prep/listen.rs`, `listen_bar.rs`, `listen_player.rs`, and what of `stelly_core::listen` only they used. The server still answers `/api/sets/{id}/runs` for older apps.

## Order

1. Core: rehearsal, transitions, At, Only, Back.
2. Server: listens, rooms, `rehearses`.
3. App: the output, waiting for a render, the questions, starting one from a set, a pair and a part.
4. App: the one night, the player's shape, the bar.
5. App: the steps, a track's page, the pickers, gone tracks; the old listening out.
6. App: the list, the open set, the ⋯.
7. The lab: each at both sizes, a render unfinished, a live set, a room, a second device, 2.23.0 each way.

## Tests

Loads as the night does with no set; each place of the night and back; transitions inside a mix, across a cut, of a short track, next, previous, end; a seek between two; Back once, after a dig, over a live set; no listen; JSON both ways with 2.23.0. The output: starts at the transition asked, first of all (finding 3 of the last review), goes on at the end of each, waits and says so.
