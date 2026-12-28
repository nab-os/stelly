# One player, step 1: the player and the queue

Spec: `../specs/2026-12-28-one-player-design.md`. Dig, rehearsing, Kept and the Live tab stay as they are.

## Decisions

- `Session::what: Option<What>`, `What { name, kind }`, `Kind` tagged by `is`: `album {id}`, `playlist {id}`, `likes`, `track`, `artist {id}`, `list`, `radio`, `mix`, `night {set}`, any other read as `Other`. Later steps add `dig` and `rehearsal`. Sent with `Op::Load`, optional both ways. `Session::what_plays()` is what the screens read: the set, else `what`, else what the group of the track playing says, so a 2.21.0 server or app still gives a name for albums, radios and sets.
- `Session::next: Vec<i64>`: tracks put next by hand. `Session::by_hand()` is the run of them right after the track playing. `PlayNext` from a device goes in after that run. Picking a row past them moves them after it, so they still come next. A 2.21.0 server sends none: the section is not shown and the newest goes first, as there.
- A `Load` that says `what` decides whether the queue goes on: a radio does, anything else stops at its end, whatever *Keep going* was. One that does not say keeps the old rule.
- A radio, a mix and any other generated list replace what plays, as an album does, and ask first during a set. One made from the track playing goes on from it: `Load { on: true }` leaves the position alone.
- The player is a screen over the workspace, `Player::full_open`. On a computer it leaves the bar and the open queue in view, on a phone it covers everything and the queue opens over it. Back and Escape close the topmost.
- The queue has two shapes, `queue::Everyday` and `queue::Night`. Both draw the same row. The night's is not played by a tap: its menu has *Play now*.
- What the cards could do and is still wanted sits under the queue title's ⋯: show on the map, save as a playlist, save the mix, empty the queue. Not on a set.
- A tap on a track plays it in every list, its page is under *More*. The + shows while a set is worked on, and the set's card gets a *Close*.
- The server's work is said in Settings. A failure is said where it was, in the sidebar and the phone's top bar.

## Order

1. Core: `what`, `next`, `Load`'s two new fields, tests in `core/src/session.rs` and `mix_edit.rs` (undo of a track put after others).
2. Faults: (a) `Mirror::answered`, scene in `app/src/ui/player/scenes.rs`; (b) `Tracker::away`, tests in `server/src/listens.rs` and `playback.rs`; (c) `resume_of` and `Op::Restore`, tests in core and playback.
3. App: every start says `what` (`player.rs`, `library.rs`, `screens.rs`, `station.rs`, `generate.rs`, `menu.rs`), *Add to queue* goes.
4. App: `ui/queue.rs` written again, with `queue-drag.js` without its cards.
5. App: `ui/playing.rs`, the player, and the bar.
6. Extras: artist *Play*, + and taps, server's chores, tooltips, the track menu, words of a set.
7. The lab: album, radio, set, a second device, a server started again, 2.21.0 app and server each way.

## Tests

What a session of an older server names; what a load without `what` keeps; order of what is put next, twice the same, in a set; jump past it; stop at the end of an album after a radio; old JSON both ways. Scenes and `app/tests/player.test.mjs` stay green.
