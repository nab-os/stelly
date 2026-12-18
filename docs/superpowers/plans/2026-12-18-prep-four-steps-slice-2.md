# Set prep in four steps — slice 2 (listen and notes) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** On Build and Check, the DJ can play the set's own renders in a player of its own. It plays from the top, from any point, or transitions only. A playhead runs on the night. Clicking the clock while listening seeks. Runs not rendered yet wait with "rendering…". Tracks that can't play are skipped with a mark. N, or the note button, drops a note at the playhead. Open notes show on the night and in To check, where each can be marked done or removed. The session queue is never edited. A session playing on this device is held while listening and let go after. Nothing plays while a set is live.

**Architecture:**
- **Core**
  - Owns the notes on `SetDoc`: `Note`, the edits `NoteAdd`, `NoteDone` and `NoteRemove`, and `open_notes`.
  - Owns the wire types `SetRun` and `SetRenders`.
  - Adds a new module `listen`, made of pure functions:
    - set second ↔ a place in a run's stream (`place_at`, `second_at`);
    - transitions-only stretches (`stretches`, `stretch_at`);
    - `ready`, `cant_play` and `track_named`.
- **Server**
  - The keeper publishes what it knows of each run: its key and why it failed (`Seen`).
  - `GET /api/sets/{id}/renders` answers from that and from the renderer's status alone. It is cheap: no plan is built and nothing is rendered.
- **App**
  - `prep/listen.rs` decides what to play next, from the runs and a cursor. It is pure and tested.
  - `prep/listen_player.rs` drives a new long-lived `assets/set-player.js` (its own `<audio>`, holding the session as `preview.js` does). It also polls renders, and asks for one or a two-track rehearsal where a run isn't rendered.
  - `prep/listen_bar.rs` is the bar on Build and Check, the playhead, the seek strip and the note input.
  - Notes join `steps::to_check`, the timeline and Check.

**Tech Stack:** Rust 2021 workspace:
- `core` (stelly-core);
- `server` (stelly-server, axum + SQLite);
- `app` (stelly, Dioxus 0.7 desktop WebKitGTK + Android; JS assets run through `document::eval`).

**Spec:** `docs/superpowers/specs/2026-12-18-prep-four-steps-design.md`, "Slice 2 — listen and notes". "Calls made after the builder check" item 12 is binding.

## Global Constraints

- **Back-compat:** JSON changes are additive only.
  - `SetDoc.notes` is `#[serde(default)]` and skipped when empty. `Note.text` is skipped when `None`, and `Note.done` when false.
  - New edits are new variants (`note-add`, `note-done`, `note-remove`). An old server refuses them, and the app shows that error like any edit error.
  - `GET /api/sets/{id}/renders` returning 404 makes the bar say "this server can't play a set here — update it" and disables it.
  - An old app's `Replace` (no `whole`) keeps the set's notes, as it keeps its vibe.
- **Undo:** each note add, done or remove is one edit through `Prepping::edit`, so one undo step. Listening itself never edits the set.
- **Never edit the session queue:** the player has its own element and never sends a session command. Holding the session is only pausing its element (a media key's pause), as `preview.js` does.
- **Readiness never lies:**
  - `/renders` never touches `SetSummary` or the keeper's readiness.
  - The bar never says "rendered". It says what it is waiting for.
  - Open notes keep Check and Ready open, and never make anything look more ready.
- **Phone width:** everything works at 360 px. The bar wraps to two rows, and the note input takes the full width. Phones have no N key; the note button is always there.
- **Build target:** run every cargo command from the worktree root as `env -u CARGO_TARGET_DIR cargo …`.
- **Full checks before each commit:**
  - Core and server tasks: `env -u CARGO_TARGET_DIR cargo test -p stelly-core --features engine -p stelly-server`.
  - Any task touching the app, or core types the app uses: `env -u CARGO_TARGET_DIR cargo test -p stelly --lib` and `env -u CARGO_TARGET_DIR cargo check -p stelly`.
  - Clippy: no new warnings in touched files.
- **Commits:** one line, a sentence saying what now happens. No prefixes, no trailers, no Co-Authored-By. Use the plan's message verbatim.
- **No GUI launches:** no `dx serve`, and never run the app. Verify only with `cargo test` and `cargo check`.

## Decisions pinned here

**Placement.**
- `ListenBar` is the first child of `div.prep` on Build and on Check, above `PrepHead`, so it sits right under the steps bar.
- Its state lives in a `Listening` context provided by `use_prepping`, so switching between Build and Check keeps playing.
- Listening stops (the session is let go) when any of these happen:
  - a step other than Build or Check is shown;
  - Live is opened;
  - another set is opened;
  - the Set screen goes;
  - the set ends;
  - Stop is pressed.
- The rule is `keeps_listening(tab, step, open, listening_set)`.

**Keyboard.**
- `set-player.js` installs one document `keydown` listener. It acts only while `stellySetPlayer.keys(true)` is set, which `ListenBar` turns on when it mounts and off when it unmounts.
- It ignores the event when:
  - any of ctrl, meta or alt is held;
  - `event.repeat` is set;
  - the target's tag is in `["INPUT", "TEXTAREA", "SELECT", "BUTTON", "A"]`;
  - the target is contenteditable.
- Otherwise, " " (space) is play/pause and "n"/"N" is note. Both are `preventDefault`ed and sent as `{type:"key"}` with the tag. Rust checks again with `key_action`, which uses the same list.
- Space on a focused button is left to the button. The play button toggles anyway.

**Session hold.**
- At listening start, `stellySetPlayer.hold()` pauses `#player` if it is sounding and remembers its src.
- It takes over a hold from a playing `stellyPreview` or a rehearsal's `stellyHeld`.
- The hold lasts through pause, render waits and run changes.
- `stop("stopped"|"left"|"ended")` resumes the session if its element still holds that src.
- If the session's element plays meanwhile, `stop("taken")` ends listening and the playhead stays.
- If the person presses "hear 30 s" on Check, `preview.js` calls `stellySetPlayer.stop("replaced")`, which hands the hold to the preview. The player goes to Paused at its second.

**Gig time.**
- Listening is off whenever the session has a set live (`player.set` is `Some(p)` with `!p.ended`), whatever the state of that set.
- The bar shows `LIVE_NOW = "a set is live: listening here would pause it"` and every control is disabled.
- A plain (non-set) session playing on this device is held and let go as above.

**Set time → run + offset** (`listen::place_at`).
- Runs are `render_runs(doc)` in order. Run i covers set seconds `[from, to)`:
  - `from = starts[first row]`;
  - `to = starts[first row of run i+1]`, or for the last run `played_seconds(doc)`.
- A second before 0 is run 0 at 0. A second at or past the last `to` is `None`, the end.
- Within a run that has a render whose `tracks.len() == run.tracks.len()`, the mapping is piecewise linear per row:
  - row k covers set `[starts[k], starts[k+1] or to]`;
  - the stream span starts at 0 for k = 0, else at the middle of `cues[k-1].transition`;
  - it ends at the next row's stream start, or at `render.seconds` for the last row.
- Otherwise (no render, or a one-track run) the stream second is `second − from`.
- Runs play back to back, each to its own stream end. At a seam, the run's last track therefore plays whole in a stretch the set's clock shows shorter, so the playhead moves faster there.
- `second_at` is the inverse, clamped to `[from, to]`.

**Transitions only** (`listen::stretches`, `LEAD = TAIL = 8.0` s).
- **Inside a rendered run:** for each cue with a transition `(t0, t1)`, play `Stream { start: max(0, t0 − LEAD), end: min(seconds, t1 + TAIL) }`. Its `second` is `second_at(run, t0)`.
- **Between runs i and i+1** (a cut or a seam): two pieces back to back.
  - The last `LEAD` s of run i: `[seconds_i − LEAD, seconds_i]`, where seconds is `render.seconds`, else `to − from`.
  - Then the first `TAIL` s of run i+1: `[0, TAIL]`.
  - Both have `into` = the first track of run i+1, and `second` = run i+1's `from`.
- **Inside a run not rendered** (no cues): `Piece::Rehearse { from, to }` per internal way, with `second = starts[k]`. This is the only use of the rehearse path, as item 12 binds.
- A boundary piece of an unrendered run is a `Stream` that waits for its render.
- Seeking in this mode plays the stretch whose `second` is nearest; ties go to the earlier one.

**Not rendered yet.**
- The player waits with "rendering…".
- If `render` is `None`, it sends `POST /api/mix/render` with `render_runs(doc)[run]`. It then polls `GET /api/mix/render/{key}?at=` every 1.5 s until one of these holds:
  - `done`;
  - `rendered ≥ min(at + READY_AHEAD, seconds)`, with `READY_AHEAD = 15.0`.
- No "skip unrendered" option. While waiting, the bar offers "skip ahead", which seeks to the run's `to`. That covers the per-play choice without a setting.
- While playing a render that isn't done, the player says `?at=` every 5 s so the render stays ahead.

**Can't play.** The player skips and adds a mark `(track, why)` when:
- the keeper said the run fails;
- the render failed at or before the place;
- a one-track run's track is in the summary's unplayables, or its `file_url` fails;
- a run that isn't ready contains a track in the summary's unplayables.

The mark shows on the bar ("skipped «A»: why") and hatches the block on the night (it joins the `unplayable` list). The player then goes on from the run's `to`, or from the next stretch.

**One-track runs** play the track's own file, from `file_url(track, Quality::Lossy)`, from its own second. They are never rendered, as the keeper already does.

**Edits while listening.**
- On every new `doc.revision`, the player reads `/renders` again.
- If the current run's tracks and key are unchanged (note edits never change runs), it plays on.
- Otherwise it starts again from the same set second (Night mode), or from `stretch_at(second)`.

**Notes.**
- `Note { id: u32, minute: u32, text: Option<String>, done: bool }`, kept sorted by `(minute, id)`. A new note's id is max + 1.
- The minute is `floor(playhead_second / 60)`.
- Limits:
  - `NOTE_LONGEST = 200` chars, trimmed, with empty text stored as `None`;
  - `NOTES_MOST = 200`.
- A note is accepted at a minute up to `max(slot.length() + 5, ceil(played_seconds / 60))`, or `ceil(played_seconds / 60)` with no slot. Past that it is refused with `PAST_THE_END = "that time is past the end of the set"`. Notes are never clamped or dropped later.
- N or the note button captures the minute and opens an inline input in the bar, with the placeholder "what's at HH:MM? (optional)":
  - Enter or "add" sends one `NoteAdd`;
  - Escape cancels;
  - playback goes on meanwhile.
- The note button and N are off without a playhead, and off while a build runs (any edit would cancel the build).
- Open notes are appended to `to_check` after the other items, by minute. They count in "left", so Check isn't ticked, Ready isn't done, and a set with open notes lands on Check.
- Done notes leave To check. They show under it as "N notes done · show", with "reopen" and "×".
- Clicking a note picks the track playing at its minute (its card shows). While listening, it also plays from `NOTE_LEAD = 10.0` s before the note.
- On the night, a note is a small flag at `x_at(minute·60)`, clamped into the drawing: accent when open, faded when done, its text as title.

**Seeking on the timeline.**
- While a listen is under way (the player has a playhead), an HTML `div.listen-scrub` lies over the clock strip:
  - absolutely placed at `top: PLOT_H px`, height `AXIS_H px`, width the drawing's width;
  - inside `.prep-scroll`, which becomes `position: relative`.
- A click seeks to `element_coordinates().x / per_second`. This avoids the SVG offset problem `timeline.rs` documents.
- Transition bars stay clickable on the bar itself.
- Check's track card gains "play from here" at the row's start.

**Phone layout.**
- Under 900 px the bar wraps. The first row has play/pause, the mode switch, note and stop, each at least 36 px tall. The second row is the status words, full width with an ellipsis.
- The note input row is full width.
- The mode switch reads "whole night" and "transitions".

## Review Focus

1. **A set with no renders yet** (never opened, the keeper not there yet, or evicted). `render` is `None` and the key may be `None`. The player waits with "rendering…" rather than failing.
   - Tests: Task 2 `a_run_is_ready_where_its_render_reaches`; Task 3 `a_sets_runs_say_their_place_key_and_render`; Task 6 `a_run_not_rendered_waits_for_its_render`.
2. **An unplayable track mid-run.** The keeper's failure, or a render that stopped part way: what was rendered plays, then the run is skipped with a mark naming the track.
   - Tests: Task 2 `a_run_that_cant_play_says_which_track`; Task 6 `an_unplayable_track_is_skipped_with_a_mark`.
3. **Seeking past the end, or before the start.** Past the end is the end of the set and nothing plays. Before the start is the top.
   - Tests: Task 2 `a_second_of_the_set_is_a_place_in_a_runs_stream`; Task 6 `seeking_past_the_end_ends_the_set`.
4. **A note at a minute outside the slot.** It is accepted while the set still plays there, refused past both the set and the slot, kept when the slot shrinks, and drawn at the night's edge.
   - Tests: Task 1 `a_note_past_the_end_of_the_set_and_its_slot_is_refused`; Task 5 `a_note_past_the_night_is_marked_at_its_edge`.
5. **Pressing N or space while typing** in the note input, a search box or the vibe words.
   - Tests: Task 6 `keys_are_heard_only_outside_text`; Task 7 `the_script_ignores_the_same_elements_rust_does`.
6. **Playing while the session plays on this device, or while a set is live.** A live set disables listening. A session taken back ends listening and the playhead stays.
   - Tests: Task 6 `listening_is_off_while_a_set_is_live`; Task 7 `a_session_taken_back_stops_listening`.

---

### Task 1: Core — a set keeps notes

**Files:**
- Modify `core/src/sets.rs` (the types, `apply`, `open_notes`, and tests in `mod tests`).

**Interfaces**
- Consumes: `SetDoc::apply`, `played_seconds`, `Slot::length`, `ANCHOR_SLACK`.
- Produces in `core/src/sets.rs`:
```rust
pub const NOTE_LONGEST: usize = 200; // chars
pub const NOTES_MOST: usize = 200;
pub const PAST_THE_END: &str = "that time is past the end of the set";
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    pub id: u32,
    pub minute: u32,
    #[serde(skip_serializing_if = "Option::is_none")] pub text: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub done: bool,
}
// on SetDoc, after built_vibe:
#[serde(skip_serializing_if = "Vec::is_empty")] pub notes: Vec<Note>,
// SetEdit (serialised "note-add", "note-done", "note-remove"):
NoteAdd { minute: u32, #[serde(default, skip_serializing_if = "Option::is_none")] text: Option<String> },
NoteDone { id: u32, done: bool },
NoteRemove { id: u32 },
impl SetDoc { pub fn notes_reach(&self) -> u32 } // the last minute a note may be at
pub fn open_notes(doc: &SetDoc) -> Vec<&Note>   // not done, by (minute, id)
```

- [ ] **Step 1: write the failing tests**
```rust
#[test]
fn a_note_is_kept_at_a_minute_with_words_done_and_removed_each_one_edit() {
    let mut set = timed(&[1200.0; 3], 22 * 60, 23 * 60);
    set.apply(SetEdit::NoteAdd { minute: 30, text: Some("  too long a blend ".into()) }).unwrap();
    set.apply(SetEdit::NoteAdd { minute: 12, text: Some("   ".into()) }).unwrap();
    assert_eq!(set.notes, vec![
        Note { id: 2, minute: 12, text: None, done: false },
        Note { id: 1, minute: 30, text: Some("too long a blend".into()), done: false },
    ]);
    assert_eq!(set.revision, 2);
    set.apply(SetEdit::NoteDone { id: 1, done: true }).unwrap();
    assert!(set.notes[1].done);
    assert_eq!(open_notes(&set).iter().map(|note| note.id).collect::<Vec<_>>(), vec![2]);
    set.apply(SetEdit::NoteRemove { id: 2 }).unwrap();
    assert_eq!(set.notes.len(), 1);
    assert_eq!(set.apply(SetEdit::NoteRemove { id: 9 }), Err("no such note"));
    assert_eq!(set.apply(SetEdit::NoteDone { id: 9, done: true }), Err("no such note"));
    assert_eq!(set.apply(SetEdit::NoteAdd { minute: 5, text: Some("a".repeat(201)) }), Err("a note is at most 200 characters"));
    set.apply(SetEdit::NoteAdd { minute: 5, text: Some("a".repeat(200)) }).unwrap();
    assert_eq!(set.notes.iter().map(|note| note.id).max(), Some(3), "a new id past the highest");
    while set.notes.len() < NOTES_MOST {
        set.apply(SetEdit::NoteAdd { minute: 1, text: None }).unwrap();
    }
    assert_eq!(set.apply(SetEdit::NoteAdd { minute: 1, text: None }), Err("a set keeps at most 200 notes"));
    let edit: SetEdit = serde_json::from_str(r#"{"edit":"note-add","minute":7}"#).unwrap();
    assert_eq!(edit, SetEdit::NoteAdd { minute: 7, text: None });
    assert_eq!(serde_json::to_string(&SetEdit::NoteDone { id: 1, done: true }).unwrap(), r#"{"edit":"note-done","id":1,"done":true}"#);
    assert_eq!(serde_json::to_string(&Note { id: 1, minute: 3, text: None, done: false }).unwrap(), r#"{"id":1,"minute":3}"#);
    let old: SetDoc = serde_json::from_str(r#"{"id":4,"name":"Old"}"#).unwrap();
    assert!(old.notes.is_empty());
    assert!(serde_json::to_value(SetDoc::default()).unwrap().get("notes").is_none());
}

#[test]
fn a_note_past_the_end_of_the_set_and_its_slot_is_refused() {
    // A 60-minute slot and a set playing 100 minutes: notes up to minute 100.
    let mut long = timed(&[1200.0; 5], 22 * 60, 23 * 60);
    long.apply(SetEdit::NoteAdd { minute: 100, text: None }).unwrap();
    assert_eq!(long.apply(SetEdit::NoteAdd { minute: 101, text: None }), Err(PAST_THE_END));
    // A short set in a long slot: up to the slot's end and its slack.
    let mut short = timed(&[600.0], 22 * 60, 23 * 60);
    short.apply(SetEdit::NoteAdd { minute: 65, text: None }).unwrap();
    assert_eq!(short.apply(SetEdit::NoteAdd { minute: 66, text: None }), Err(PAST_THE_END));
    assert_eq!(short.revision, 1, "refused: unchanged");
    // Kept, not clamped, when the slot is shortened under it.
    short.apply(SetEdit::Slot { slot: Some(Slot { date: None, start: 22 * 60, end: 22 * 60 + 30, utc_offset: 0 }) }).unwrap();
    assert_eq!(short.notes[0].minute, 65);
}

#[test]
fn an_undo_from_an_app_that_knows_no_notes_keeps_them() {
    let mut set = doc(&[1, 2, 3]);
    let before = set.clone();
    set.apply(SetEdit::NoteAdd { minute: 0, text: Some("intro too long".into()) }).unwrap();
    let old: SetEdit = serde_json::from_value(serde_json::json!({"edit": "replace", "doc": before})).unwrap();
    set.apply(old).unwrap();
    assert_eq!(set.notes.len(), 1);
    set.apply(SetEdit::Replace { doc: Box::new(before), whole: true }).unwrap();
    assert!(set.notes.is_empty(), "this app's undo takes it back");
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core note`. Expect a compile failure: there is no `Note` and no `NoteAdd`.
- [ ] **Step 3: implement** in `core/src/sets.rs`.
  - `notes_reach()`:
    - `ceil(played_seconds(self) / 60)` as u32;
    - with a slot, the max of that and `slot.length() + ANCHOR_SLACK`.
  - `NoteAdd`:
    - trim the text, and an empty text is `None`;
    - refuse a text over `NOTE_LONGEST` chars with "a note is at most 200 characters";
    - refuse at `NOTES_MOST` notes with "a set keeps at most 200 notes";
    - refuse `minute > notes_reach()` with `PAST_THE_END`;
    - otherwise push with id `max + 1` (1 when there are none), then sort by `(minute, id)`.
  - `NoteDone` and `NoteRemove`: find by id, else `Err("no such note")`.
  - `Replace`: take `notes` with `vibe` and `built_vibe`, and restore them unless `whole`.
  - `open_notes`: filter `!done`, sorted by `(minute, id)`.
  - Fix any exhaustive `SetDoc { .. }` literal and `match edit` the compiler names, in core, the server and the app.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core`, then the full checks.
- [ ] **Step 5: commit** `git add core/src/sets.rs` (plus any file the compiler made you touch) with message: "A set keeps notes at a minute, each added, done or removed as one edit, which an undo from an app that knows none leaves as they are".

### Task 2: Core — where a second of the set plays, and transitions only

**Files:**
- Modify `core/src/api.rs` (`SetRun`, `SetRenders`).
- Create `core/src/listen.rs`.
- Modify `core/src/lib.rs` (`pub mod listen;`, not behind `engine`).
- Tests go in `core/src/listen.rs` `mod tests`.

**Interfaces**
- Consumes: `api::{MixRender, MixCue}`.
- Produces:
```rust
// core/src/api.rs
/// One run of a set as the server renders it, by the set's clock.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetRun {
    pub tracks: Vec<i64>,
    /// Each of its tracks' start, set seconds, as `sets::starts`.
    pub starts: Vec<f64>,
    pub from: f64,
    pub to: f64,
    #[serde(skip_serializing_if = "Option::is_none")] pub key: Option<String>,
    /// Its render on the server, stream and cues, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")] pub render: Option<MixRender>,
    /// Why the keeper can't render it.
    #[serde(skip_serializing_if = "Option::is_none")] pub failed: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetRenders { pub revision: u64, pub runs: Vec<SetRun> }

// core/src/listen.rs
pub const LEAD: f64 = 8.0;
pub const TAIL: f64 = 8.0;
pub const READY_AHEAD: f64 = 15.0;
#[derive(Clone, Copy, Debug, PartialEq)] pub struct Place { pub run: usize, pub at: f64 }
pub fn place_at(runs: &[SetRun], second: f64) -> Option<Place>;
pub fn second_at(run: &SetRun, at: f64) -> f64;
pub fn stream_seconds(run: &SetRun) -> f64; // render.seconds when > 0, else to - from
#[derive(Clone, Debug, PartialEq)] pub enum Piece { Stream { run: usize, start: f64, end: f64 }, Rehearse { from: i64, to: i64 } }
#[derive(Clone, Debug, PartialEq)] pub struct Stretch { pub into: i64, pub second: f64, pub piece: Piece }
pub fn stretches(runs: &[SetRun]) -> Vec<Stretch>;
pub fn stretch_at(stretches: &[Stretch], second: f64) -> Option<usize>;
pub fn ready(run: &SetRun, start: f64, end: f64) -> bool;
pub fn cant_play(run: &SetRun, at: f64) -> Option<(i64, String)>;
pub fn track_named(why: &str) -> Option<i64>;
pub fn track_at(run: &SetRun, at: f64) -> Option<i64>;
```

- [ ] **Step 1: write the failing tests**
```rust
fn cue(track_id: i64, transition: Option<(f64, f64)>) -> MixCue {
    MixCue { track_id, enters: 0.0, leaves: 0.0, transition, swap: None, own: None }
}
fn rendered(seconds: f64, tracks: Vec<MixCue>, rendered: f64, done: bool) -> MixRender {
    MixRender { key: "k".into(), stream: "/api/mix/render/k/stream/s".into(), seconds, rendered, done, failed: None, tracks }
}
fn runs() -> Vec<SetRun> {
    vec![
        SetRun { tracks: vec![1, 2], starts: vec![0.0, 200.0], from: 0.0, to: 400.0, key: Some("k".into()),
                 render: Some(rendered(500.0, vec![cue(1, Some((190.0, 210.0))), cue(2, None)], 500.0, true)), failed: None },
        SetRun { tracks: vec![3], starts: vec![400.0], from: 400.0, to: 640.0, ..SetRun::default() },
        SetRun { tracks: vec![4, 5], starts: vec![640.0, 820.0], from: 640.0, to: 1000.0, key: Some("c".into()), ..SetRun::default() },
    ]
}

#[test]
fn a_second_of_the_set_is_a_place_in_a_runs_stream() {
    let runs = runs();
    assert_eq!(place_at(&runs, 100.0), Some(Place { run: 0, at: 100.0 }));
    assert_eq!(place_at(&runs, 300.0), Some(Place { run: 0, at: 350.0 }), "the run's last track plays whole: 200 s of the set are 300 of its stream");
    assert_eq!(second_at(&runs[0], 350.0), 300.0);
    assert_eq!(second_at(&runs[0], 9_999.0), 400.0, "never past its run");
    assert_eq!(place_at(&runs, 450.0), Some(Place { run: 1, at: 50.0 }), "one track: its own seconds");
    assert_eq!(place_at(&runs, 700.0), Some(Place { run: 2, at: 60.0 }), "not rendered: by the set's clock");
    assert_eq!(place_at(&runs, -5.0), Some(Place { run: 0, at: 0.0 }));
    assert_eq!(place_at(&runs, 1000.0), None, "past the end");
    assert_eq!(place_at(&[], 0.0), None, "a set with no runs");
    assert_eq!(track_at(&runs[0], 350.0), Some(2));
}

#[test]
fn transitions_only_plays_each_way_and_each_join_between_runs() {
    let got = stretches(&runs());
    assert_eq!(got, vec![
        Stretch { into: 2, second: 190.0, piece: Piece::Stream { run: 0, start: 182.0, end: 218.0 } },
        Stretch { into: 3, second: 400.0, piece: Piece::Stream { run: 0, start: 492.0, end: 500.0 } },
        Stretch { into: 3, second: 400.0, piece: Piece::Stream { run: 1, start: 0.0, end: 8.0 } },
        Stretch { into: 4, second: 640.0, piece: Piece::Stream { run: 1, start: 232.0, end: 240.0 } },
        Stretch { into: 4, second: 640.0, piece: Piece::Stream { run: 2, start: 0.0, end: 8.0 } },
        Stretch { into: 5, second: 820.0, piece: Piece::Rehearse { from: 4, to: 5 } },
    ]);
    assert_eq!(stretch_at(&got, 600.0), Some(3), "the nearest, the earlier of a join's two");
    assert_eq!(stretch_at(&got, 0.0), Some(0));
    assert_eq!(stretch_at(&[], 10.0), None);
}

#[test]
fn a_run_is_ready_where_its_render_reaches() {
    let runs = runs();
    assert!(ready(&runs[0], 0.0, 15.0));
    assert!(ready(&runs[1], 0.0, 15.0), "one track plays as it is");
    assert!(!ready(&runs[2], 0.0, 15.0), "no render yet");
    let going = SetRun { render: Some(rendered(360.0, vec![], 100.0, false)), ..runs[2].clone() };
    assert!(ready(&going, 80.0, 95.0));
    assert!(!ready(&going, 90.0, 105.0));
    let near_end = SetRun { render: Some(rendered(360.0, vec![], 360.0, false)), ..runs[2].clone() };
    assert!(ready(&near_end, 350.0, 365.0), "its end is as far as there is");
}

#[test]
fn a_run_that_cant_play_says_which_track() {
    let runs = runs();
    assert_eq!(cant_play(&runs[0], 0.0), None);
    let refused = SetRun { failed: Some("track 5 has no mix analysis".into()), ..runs[2].clone() };
    assert_eq!(cant_play(&refused, 0.0), Some((5, "track 5 has no mix analysis".into())));
    let vague = SetRun { failed: Some("the disk is full".into()), ..runs[2].clone() };
    assert_eq!(cant_play(&vague, 0.0), Some((4, "the disk is full".into())), "none named: the run's first");
    let mut stopped = rendered(360.0, vec![], 120.0, false);
    stopped.failed = Some("HTTP 404: track 5 is not streamable".into());
    let part = SetRun { render: Some(stopped), ..runs[2].clone() };
    assert_eq!(cant_play(&part, 60.0), None, "what was rendered still plays");
    assert_eq!(cant_play(&part, 120.0).map(|(track, _)| track), Some(5));
    assert_eq!(track_named("track 12x"), Some(12));
    assert_eq!(track_named("no track here"), None);
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core listen`. Expect a compile failure: there is no `listen` module and no `SetRun`.
- [ ] **Step 3: implement** per "Set time → run + offset" and "Transitions only" above.
  - `ready`:
    - a one-track run is always ready;
    - no render is not ready;
    - otherwise ready when `done || rendered >= end.min(render.seconds)`.
  - `cant_play`:
    - `run.failed` gives `(track_named(why) or tracks[0], why)`;
    - otherwise, a render that failed and has `rendered <= at` gives `(track_named or track_at(at) or tracks[0], why)`.
  - `track_named`: the digits after the first "track " that parse.
  - `track_at`: the row whose stream span holds `at` (by the same anchors as `place_at`).
  - `stretch_at`: min by `|second − asked|`, ties to the lower index.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core`, then the full checks.
- [ ] **Step 5: commit** `git add core/src/api.rs core/src/listen.rs core/src/lib.rs` with message: "A second of a set is a place in one of its runs' streams, and transitions only plays each way and each join between runs".

### Task 3: Server — a set's runs and their renders

**Files:**
- Modify `server/src/set_renders.rs`:
  - add `Seen`, `SEEN`, `Keeper::seen`, publishing in `publish`, `seen_of`, `seen_runs` and `runs_of`;
  - tests go in its `mod tests`.
- Modify `server/src/routes.rs`:
  - the route `.route("/api/sets/{id}/renders", get(get_set_renders))` next to `/vibe`;
  - the handler.

**Interfaces**
- Consumes: `render_runs`, `starts`, `spans`, `played_seconds`, `RenderService::status(key, None)`, `api::{SetRun, SetRenders, MixRender}`.
- Produces:
```rust
// server/src/set_renders.rs
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Seen { pub key: Option<String>, pub failed: Option<String> }
static SEEN: Mutex<Option<HashMap<i64, (String, Vec<Seen>)>>> = Mutex::new(None);
impl Keeper { pub(crate) fn seen(&self, id: i64) -> Option<(String, Vec<Seen>)> }
fn seen_of(published: Option<&(String, Vec<Seen>)>, doc: &SetDoc) -> Vec<Seen>; // keeper's when its signature is the doc's, else Seen::default() per run
pub(crate) fn seen_runs(doc: &SetDoc) -> Vec<Seen>;
pub(crate) fn runs_of(doc: &SetDoc, seen: &[Seen], status: impl Fn(&str) -> Option<MixRender>) -> Vec<SetRun>;
// server/src/routes.rs
async fn get_set_renders(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<SetRenders>;
```

- [ ] **Step 1: write the failing tests**
```rust
#[test]
fn a_sets_runs_say_their_place_key_and_render() {
    // [20, 21] | seam | [22] | cut | [23, 24]
    let mut doc = set(2, &[20, 21, 22, 23, 24], Some(soon()), 5);
    doc.seams = vec![2];
    doc.plan.ways.retain(|way| way.to != 23);
    let seen = vec![Seen { key: Some("a".into()), failed: None }, Seen { key: Some("b".into()), failed: None }, Seen { key: Some("c".into()), failed: None }];
    let status = |key: &str| (key == "a").then(|| MixRender { key: "a".into(), stream: "/api/mix/render/a/stream/s".into(), seconds: 400.0, rendered: 100.0, done: false, failed: None, tracks: vec![] });
    let runs = runs_of(&doc, &seen, status);
    assert_eq!(runs.iter().map(|run| run.tracks.clone()).collect::<Vec<_>>(), vec![vec![20, 21], vec![22], vec![23, 24]]);
    assert_eq!(runs.iter().map(|run| (run.from, run.to)).collect::<Vec<_>>(), vec![(0.0, 367.5), (367.5, 600.0), (600.0, 1027.5)]);
    assert_eq!(runs[0].starts, vec![0.0, 187.5]);
    assert_eq!(runs[0].render.as_ref().map(|render| render.stream.as_str()), Some("/api/mix/render/a/stream/s"));
    assert_eq!((runs[1].key.clone(), runs[1].render.clone()), (None, None), "one track plays as it is");
    assert_eq!((runs[2].key.as_deref(), runs[2].render.is_none()), (Some("c"), true), "not rendered, or evicted");
    let refused = runs_of(&doc, &[Seen { key: None, failed: Some("track 21 has no mix analysis".into()) }], |_| None);
    assert_eq!(refused[0].failed.as_deref(), Some("track 21 has no mix analysis"));
    assert!(refused[2].key.is_none(), "unseen: no key");
    assert!(runs_of(&SetDoc::default(), &[], |_| None).is_empty(), "no tracks, no runs");
}

#[tokio::test]
async fn the_keeper_says_each_runs_key_for_the_set_as_it_is() {
    let renders = Fake::default();
    let mut keeper = Keeper::default();
    let mut doc = set(2, &[20, 21, 22, 23], Some(soon()), 5);
    doc.seams = vec![2];
    renders.finish(&[20, 21]);
    renders.failing.lock().unwrap().insert("[22, 23]".into());
    keeper.tick(&renders, std::slice::from_ref(&doc), NOW).await;
    let published = keeper.seen(2).unwrap();
    assert_eq!(published.1, vec![Seen { key: Some("[20, 21]".into()), failed: None }, Seen { key: Some("[22, 23]".into()), failed: Some("no".into()) }]);
    assert_eq!(seen_of(Some(&published), &doc), published.1);
    let edited = set(2, &[20, 21, 24, 23], Some(soon()), 5);
    assert_eq!(seen_of(Some(&published), &edited), vec![Seen::default()], "another version's keys are not its");
    assert_eq!(seen_of(None, &doc), vec![Seen::default(); 2]);
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-server set_renders`. Expect a compile failure: there is no `Seen` and no `runs_of`.
- [ ] **Step 3: implement.**
  - `Keeper::seen` is `(kept.signature, runs → Seen { key, failed })`. `publish` also writes `SEEN`.
  - `runs_of`, per `render_runs` run:
    - tracks, and starts sliced from `starts(doc)`;
    - `from = starts[first]`, and `to` the next run's first start or `played_seconds(doc)`;
    - for a one-track run, key, render and failed are all `None`;
    - otherwise `key = seen.key`, `render = key.and_then(status)`, `failed = seen.failed`.
    - `seen` shorter than the runs reads as `Seen::default()`.
  - `get_set_renders`:
    - load the doc (404 via `no_set`);
    - `seen_runs(&doc)`;
    - run `runs_of` in `spawn_blocking` with `state.hub.render().status(key, None)`;
    - answer `SetRenders { revision: doc.revision, runs }`.
  - It never asks a render and never builds a `Plan`.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-server set_renders`, then the full checks.
- [ ] **Step 5: commit** `git add server/src/set_renders.rs server/src/routes.rs` with message: "The server says a set's runs, where each plays in the set, its render's key and stream, and why one can't be rendered".

### Task 4: App backend — reading a set's renders

**Files:**
- Modify `app/src/backend/sets_client.rs` (the method and a test in its `mod tests`).

**Interfaces**
- Consumes: `Remote::get`, `NotFound` (as `mix_render_status` does), `api::SetRenders`.
- Produces:
```rust
/// The set's runs as the server renders them; `None` from a server too old to say.
pub async fn set_renders(&self, id: i64) -> Result<Option<stelly_core::api::SetRenders>>;
```
- [ ] **Step 1: write the failing test**
```rust
#[tokio::test]
async fn a_sets_runs_are_asked_of_its_own_and_an_old_server_says_none() {
    let body = r#"{"revision":4,"runs":[{"tracks":[1,2],"starts":[0.0,200.0],"from":0.0,"to":400.0,"key":"k","render":{"key":"k","stream":"/api/mix/render/k/stream/s","seconds":500.0,"rendered":500.0,"done":true,"failed":null,"tracks":[]}},{"tracks":[3],"starts":[400.0],"from":400.0,"to":640.0}]}"#;
    let (base, asked) = answering("200 OK", body.to_string()).await;
    let renders = Remote::new(base, "token").set_renders(7).await.unwrap().unwrap();
    assert_eq!((renders.revision, renders.runs.len()), (4, 2));
    assert!(renders.runs[0].render.as_ref().is_some_and(|render| render.done));
    assert_eq!(renders.runs[1].render, None);
    assert!(asked.await.unwrap().starts_with("GET /api/sets/7/renders "));
    let (base, _) = answering("404 Not Found", r#"{"error":"not found"}"#.to_string()).await;
    assert_eq!(Remote::new(base, "token").set_renders(7).await.unwrap(), None);
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib sets_client`. Expect a compile failure: there is no `set_renders`.
- [ ] **Step 3: implement** like `mix_render_status`: `Ok(Some)`, `NotFound` → `Ok(None)`, any other error → `Err`.
- [ ] **Step 4: run** the full checks.
- [ ] **Step 5: commit** `git add app/src/backend/sets_client.rs` with message: "The app reads a set's runs and their renders, and hears an old server that can't say them".

### Task 5: App — notes on the night and in To check

**Files:**
- Modify `app/src/ui/prep/steps.rs`:
  - `ToCheck::Note`, appended in `to_check`;
  - `failed_track` delegates to `stelly_core::listen::track_named`.
- Modify `app/src/ui/prep/check.rs`:
  - the words, `go_to_item`, the buttons (done, ×), and "N notes done · show" with reopen and ×;
  - `row_at`.
- Modify `app/src/ui/prep/ready.rs` (`unshown`: `ToCheck::Note { .. } => true`).
- Modify `app/src/ui/prep/timeline.rs` (`NoteMark`, `note_marks`, the prop `notes`, the flags).
- Modify `app/src/ui/prep/build.rs` (pass `notes: note_marks(&doc.notes, &night.laid)` to `Timeline`).
- Modify `app/assets/style.css` (`.prep-note`, `.to-check-note`).

**Interfaces**
```rust
// steps.rs
ToCheck::Note { id: u32, minute: u32, text: Option<String> },
// check.rs
pub const NOTE_LEAD: f64 = 10.0;
pub fn row_at(starts: &[f64], second: f64) -> Option<usize>;
// timeline.rs
#[derive(Clone, Debug, PartialEq)] pub struct NoteMark { pub id: u32, pub x: f32, pub open: bool, pub title: String }
pub fn note_marks(notes: &[Note], laid: &Layout) -> Vec<NoteMark>;
// Timeline prop:
#[props(default)] notes: Vec<NoteMark>,
```
- [ ] **Step 1: write the failing tests**
```rust
// steps.rs
#[test]
fn open_notes_are_left_to_check_after_the_rest() {
    use stelly_core::sets::Note;
    let mut doc = night(&[0.2]);
    doc.notes = vec![
        Note { id: 1, minute: 40, text: Some("muddy".into()), done: false },
        Note { id: 2, minute: 10, text: None, done: true },
        Note { id: 3, minute: 5, text: None, done: false },
    ];
    assert_eq!(to_check(&doc, None), vec![
        ToCheck::Risky { from: 1, to: 2 },
        ToCheck::Note { id: 3, minute: 5, text: None },
        ToCheck::Note { id: 1, minute: 40, text: Some("muddy".into()) },
    ]);
    let ready = SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(1.0), ..SetSummary::default() };
    let calm = SetDoc { fine: vec![(1, 2)], ..doc.clone() };
    let left = to_check(&calm, Some(&ready));
    assert!(!step_done(Step::Check, &calm, Some(&ready), &left), "an open note keeps Check open");
    assert!(!ready_done(Some(&ready), &left));
    assert_eq!(landing(&calm, &left), Step::Check);
    let noted = SetDoc { notes: vec![], ..calm };
    assert!(step_done(Step::Check, &noted, Some(&ready), &to_check(&noted, Some(&ready))));
}
// check.rs
#[test]
fn a_note_says_when_it_is_and_what_it_says() {
    let doc = super::super::tests::set(); // slot from 23:00
    let titles = HashMap::new();
    assert_eq!(to_check_words(&ToCheck::Note { id: 1, minute: 40, text: Some("muddy".into()) }, &doc, &titles), "note at 23:40 · muddy");
    assert_eq!(to_check_words(&ToCheck::Note { id: 2, minute: 5, text: None }, &doc, &titles), "note at 23:05");
    assert_eq!(row_at(&[0.0, 200.0, 400.0], 250.0), Some(1));
    assert_eq!(row_at(&[0.0, 200.0], -1.0), Some(0));
    assert_eq!(row_at(&[], 10.0), None);
}
// timeline.rs
#[test]
fn a_note_past_the_night_is_marked_at_its_edge() {
    use stelly_core::sets::Note;
    let doc = SetDoc { tracks: [1, 2].map(|id| SetTrack { id, open: true, ..SetTrack::default() }).to_vec(), lengths: vec![Some(240.0); 2], ..set() };
    let laid = layout(&doc, &starts(&doc), &|_| Some(0.5), Zoom::Night, 1800.0);
    let notes = [
        Note { id: 1, minute: 30, text: Some("muddy".into()), done: false },
        Note { id: 2, minute: 9_000, text: None, done: true },
    ];
    let marks = note_marks(&notes, &laid);
    assert_eq!(marks[0], NoteMark { id: 1, x: laid.x_at(1800.0), open: true, title: "muddy".into() });
    assert_eq!((marks[1].x, marks[1].open, marks[1].title.as_str()), (laid.width, false, "a note"));
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep`. Expect a compile failure: there is no `ToCheck::Note` and no `note_marks`.
- [ ] **Step 3: implement.**
  - `to_check` chains `open_notes(doc)` mapped to `ToCheck::Note`, after `outside`.
  - The words:
    - `format!("note at {} · {text}", at_words(doc, minute))`, or without ` · …` when there is no text.
  - `go_to_item` for a note:
    - `BLOCK = row_at(&night.starts, minute·60)`'s track, with `CHOSEN = None`;
    - while listening, `listen_player::seek(listening, minute·60 − NOTE_LEAD)`. Wire that call in Task 8; leave a `// Task 8` hook here.
  - Each note item gets "done" (`NoteDone { done: true }`) and "×" (`NoteRemove`) chips.
  - Done notes are listed under a toggle, with "reopen" (`NoteDone { done: false }`) and "×".
  - `note_marks`:
    - x is `laid.x_at(minute·60)` clamped to `0..=laid.width`;
    - the title is the text, or "a note".
  - Draw `path { class: "prep-note open|done", d: "M{x},0 L{x+7},4 L{x},8 Z" }` with a `title`, above the blocks, `pointer-events: none` except the title.
  - CSS: `.prep-note.open { fill: var(--accent) }` and `.prep-note.done { fill: var(--muted); opacity: .45 }`.
  - Fix the exhaustive matches the compiler names: `ready.rs::unshown`, and `check.rs` titles ("go to it on the night").
- [ ] **Step 4: run** the full checks.
- [ ] **Step 5: commit** `git add app/src/ui/prep/steps.rs app/src/ui/prep/check.rs app/src/ui/prep/ready.rs app/src/ui/prep/timeline.rs app/src/ui/prep/build.rs app/assets/style.css` with message: "Open notes are left to check, on the night and in To check, where each can be done or removed".

### Task 6: App — what listening plays next

**Files:**
- Create `app/src/ui/prep/listen.rs` (pure: state, decisions, gating).
- Modify `app/src/ui/prep/mod.rs` (`mod listen;`).
- Tests go in `listen.rs` `mod tests`.

**Interfaces**
- Consumes: `stelly_core::listen::*`, `api::{SetRun, SetRenders}`, `session::Playing`, `dj::Tab`, `steps::Step`.
- Produces:
```rust
pub const LIVE_NOW: &str = "a set is live: listening here would pause it";
pub const TYPING_TAGS: [&str; 5] = ["INPUT", "TEXTAREA", "SELECT", "BUTTON", "A"];
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub enum Mode { #[default] Night, Transitions }
#[derive(Clone, Copy, Debug, PartialEq)] pub enum Cursor { Night(f64), Stretch(usize) }
#[derive(Clone, Debug, PartialEq)]
pub enum Play {
    Stream { run: usize, at: f64, end: Option<f64> },
    Track { run: usize, track: i64, at: f64, end: Option<f64> },
    Render { run: usize, at: f64, end: f64 },
    Rehearse { from: i64, to: i64 },
    Skip { track: i64, why: String, then: Cursor },
    End,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Now { #[default] Idle, Asking, Rendering { ahead: f64 }, Starting, Playing, Paused, Ended, Failed(String) }
#[derive(Clone, Debug, PartialEq)]
pub struct Listen { pub set: i64, pub mode: Mode, pub cursor: Cursor, pub second: f64, pub now: Now, pub skipped: Vec<(i64, String)>, pub id: u64, pub renders: Option<SetRenders> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Key { Toggle, Note }
pub fn what_to_play(runs: &[SetRun], stretches: &[Stretch], cursor: Cursor, unplayable: &[i64]) -> Play;
pub fn after_ended(runs: &[SetRun], cursor: Cursor, run: usize) -> Cursor;
pub fn seek(runs: &[SetRun], stretches: &[Stretch], mode: Mode, second: f64) -> Cursor;
pub fn blocked(live: Option<&Playing>) -> Option<&'static str>;
pub fn key_action(key: &str, tag: &str, editable: bool) -> Option<Key>;
pub fn keeps_listening(tab: Tab, step: Option<Step>, open: Option<i64>, set: i64) -> bool;
pub fn note_minute(second: f64) -> u32;
pub fn on_over(now: &Now, reason: &str) -> Now;
pub fn same_run(old: &SetRenders, new: &SetRenders, run: usize) -> bool;
```
- [ ] **Step 1: write the failing tests** (the `runs()` fixture is copied from Task 2's tests).
```rust
#[test]
fn a_run_not_rendered_waits_for_its_render() {
    let runs = runs();
    assert_eq!(what_to_play(&runs, &[], Cursor::Night(100.0), &[]), Play::Stream { run: 0, at: 100.0, end: None });
    assert_eq!(what_to_play(&runs, &[], Cursor::Night(700.0), &[]), Play::Render { run: 2, at: 60.0, end: 75.0 });
    assert_eq!(what_to_play(&runs, &[], Cursor::Night(450.0), &[]), Play::Track { run: 1, track: 3, at: 50.0, end: None });
    let got = stretches(&runs);
    assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(4), &[]), Play::Render { run: 2, at: 0.0, end: 8.0 }, "a join of a run not rendered waits");
    assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(5), &[]), Play::Rehearse { from: 4, to: 5 }, "a way inside it is rehearsed");
    assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(2), &[]), Play::Track { run: 1, track: 3, at: 0.0, end: Some(8.0) });
    assert_eq!(after_ended(&runs, Cursor::Night(390.0), 0), Cursor::Night(400.0));
    assert_eq!(after_ended(&runs, Cursor::Stretch(2), 1), Cursor::Stretch(3));
}

#[test]
fn an_unplayable_track_is_skipped_with_a_mark() {
    let runs = runs();
    assert_eq!(what_to_play(&runs, &[], Cursor::Night(450.0), &[3]),
        Play::Skip { track: 3, why: "can't be fetched to render".into(), then: Cursor::Night(640.0) });
    assert_eq!(what_to_play(&runs, &[], Cursor::Night(700.0), &[5]),
        Play::Skip { track: 5, why: "can't be fetched to render".into(), then: Cursor::Night(1000.0) }, "not rendered and can't be: no wait");
    let mut failed = runs.clone();
    failed[2].failed = Some("track 5 has no mix analysis".into());
    assert_eq!(what_to_play(&failed, &[], Cursor::Night(700.0), &[]),
        Play::Skip { track: 5, why: "track 5 has no mix analysis".into(), then: Cursor::Night(1000.0) });
}

#[test]
fn seeking_past_the_end_ends_the_set() {
    let runs = runs();
    let got = stretches(&runs);
    assert_eq!(seek(&runs, &got, Mode::Night, 5000.0), Cursor::Night(5000.0));
    assert_eq!(what_to_play(&runs, &got, Cursor::Night(5000.0), &[]), Play::End);
    assert_eq!(seek(&runs, &got, Mode::Night, -30.0), Cursor::Night(0.0));
    assert_eq!(seek(&runs, &got, Mode::Transitions, 600.0), Cursor::Stretch(3));
    assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(6), &[]), Play::End);
    assert_eq!(what_to_play(&[], &[], Cursor::Night(0.0), &[]), Play::End, "a set with no runs");
    assert_eq!(note_minute(3599.9), 59);
}

#[test]
fn listening_is_off_while_a_set_is_live() {
    let live = Playing { id: 3, ended: false, ..Playing::default() };
    assert_eq!(blocked(Some(&live)), Some(LIVE_NOW));
    assert_eq!(blocked(Some(&Playing { ended: true, ..live })), None);
    assert_eq!(blocked(None), None);
    assert!(keeps_listening(Tab::Prep, Some(Step::Check), Some(3), 3));
    assert!(keeps_listening(Tab::Prep, Some(Step::Build), Some(3), 3));
    assert!(!keeps_listening(Tab::Prep, Some(Step::Ready), Some(3), 3));
    assert!(!keeps_listening(Tab::Live, Some(Step::Check), Some(3), 3));
    assert!(!keeps_listening(Tab::Prep, Some(Step::Check), Some(4), 3), "another set opened");
}

#[test]
fn keys_are_heard_only_outside_text() {
    assert_eq!(key_action("space", "BODY", false), Some(Key::Toggle));
    assert_eq!(key_action("note", "DIV", false), Some(Key::Note));
    for tag in TYPING_TAGS {
        assert_eq!(key_action("note", tag, false), None, "{tag}");
    }
    assert_eq!(key_action("note", "DIV", true), None, "contenteditable");
    assert_eq!(key_action("other", "BODY", false), None);
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::listen`. Expect a compile failure: there is no module.
- [ ] **Step 3: implement** per "Not rendered yet" and "Can't play" above.
  - `what_to_play` for `Night`:
    - with no place, `End`;
    - `cant_play` gives `Skip` with `then: Night(run.to)`;
    - a one-track run: `Skip` if its track is unplayable, else `Track`;
    - a ready run with a render: `Stream`;
    - a run with any of its tracks unplayable: `Skip { first such, "can't be fetched to render" }`;
    - otherwise `Render { end: at + READY_AHEAD }`.
  - `what_to_play` for `Stretch(i)`: the same checks on `Piece::Stream`, with `end: Some(end)` and `then: Stretch(i + 1)`. `Rehearse` is skipped when `from` or `to` is unplayable.
  - `on_over`:
    - "taken", "stopped", "left" and "ended" give `Idle`;
    - "replaced" gives `Paused`;
    - anything else leaves the state as it is.
  - `same_run`: equal tracks and key at `run` in both.
- [ ] **Step 4: run** the full checks.
- [ ] **Step 5: commit** `git add app/src/ui/prep/listen.rs app/src/ui/prep/mod.rs` with message: "Listening decides what to play from where: a run's stream, a track of its own, a render to wait for, a transition rehearsed, or a skip".

### Task 7: App — the set's own element, the session held, and the driver

**Files:**
- Create `app/assets/set-player.js`.
- Create `app/src/ui/prep/listen_player.rs`.
- Modify `app/src/ui/prep/mod.rs` (`mod listen_player;`, and call `listen_player::use_listening()` inside `use_prepping`).
- Modify `app/src/ui/mix_preview.rs`:
  - `pub(crate)` on `Window`, `Ready`, `window` and `readiness`;
  - use `stelly_core::listen::{LEAD, TAIL}` in place of its own constants.
- Modify `app/assets/preview.js`: before line 45, `if (window.stellySetPlayer) held = window.stellySetPlayer.stop("replaced") || held;`.

**Interfaces**
- JS: `window.stellySetPlayer = { hold(), play(url, at, end, id), pause(), resume(), seek(at), stop(reason) /* returns held src for "replaced" */, keys(on) }`.
- Messages sent:
  - `{type:"started",id}`, `{type:"at",id,at}` (stream seconds, every 250 ms), `{type:"ended",id}` (reached `end` or the stream's end), `{type:"failed",id,message}`;
  - `{type:"over",reason}` with reason taken, stopped, replaced or left;
  - `{type:"key",key:"space"|"note",tag,editable}`.
- The script carries `const TYPING = ["INPUT", "TEXTAREA", "SELECT", "BUTTON", "A"];`.
- Rust:
```rust
#[derive(Clone, Copy, PartialEq)] pub struct Listening(pub Signal<Option<Listen>>);
pub fn use_listening() -> Listening; // installs set-player.js once (use_future), routes its messages by id, applies the stop rules (effect on TAB, STEP, OPEN_SET, Player.set), re-reads renders on doc revision, stops on use_drop
pub fn play(listening: Listening, doc: &SetDoc, mode: Mode, from: f64);
pub fn toggle(listening: Listening, doc: &SetDoc);
pub fn seek(listening: Listening, second: f64);
pub fn stop(listening: Listening, reason: &str);
pub fn set_mode(listening: Listening, doc: &SetDoc, mode: Mode);
pub(super) fn play_call(url: &str, at: f64, end: Option<f64>, id: u64) -> String;
#[derive(Debug, PartialEq)] pub(super) enum Said { Started(u64), At(u64, f64), Ended(u64), Failed(u64, String), Over(String), Key(String, String, bool) }
pub(super) fn said(message: &serde_json::Value) -> Option<Said>;
const RENDER_POLL: Duration = Duration::from_millis(1500);
const KEEP_AHEAD_EVERY: Duration = Duration::from_secs(5);
```
- [ ] **Step 1: write the failing tests**
```rust
#[test]
fn the_script_is_called_with_its_place() {
    assert_eq!(play_call("http://s/a\"b", 12.5, None, 3), r#"window.stellySetPlayer && window.stellySetPlayer.play("http://s/a\"b", 12.5, null, 3);"#);
    assert!(play_call("u", 182.0, Some(218.0), 4).ends_with(r#"("u", 182, 218, 4);"#));
}

#[test]
fn the_elements_messages_are_read() {
    use serde_json::json;
    assert_eq!(said(&json!({"type": "at", "id": 3, "at": 12.5})), Some(Said::At(3, 12.5)));
    assert_eq!(said(&json!({"type": "ended", "id": 3})), Some(Said::Ended(3)));
    assert_eq!(said(&json!({"type": "failed", "id": 3, "message": "no"})), Some(Said::Failed(3, "no".into())));
    assert_eq!(said(&json!({"type": "over", "reason": "taken"})), Some(Said::Over("taken".into())));
    assert_eq!(said(&json!({"type": "key", "key": "note", "tag": "BODY", "editable": false})), Some(Said::Key("note".into(), "BODY".into(), false)));
    assert_eq!(said(&json!({"type": "at"})), None);
}

#[test]
fn the_script_ignores_the_same_elements_rust_does() {
    let script = include_str!("../../../assets/set-player.js");
    let listed = format!("const TYPING = [{}];", TYPING_TAGS.map(|tag| format!("\"{tag}\"")).join(", "));
    assert!(script.contains(&listed), "{listed}");
    assert!(script.contains("event.repeat") && script.contains("isContentEditable"));
}

#[test]
fn a_session_taken_back_stops_listening() {
    assert_eq!(on_over(&Now::Playing, "taken"), Now::Idle);
    assert_eq!(on_over(&Now::Playing, "replaced"), Now::Paused, "a transition heard on Check: paused where it was");
    assert_eq!(on_over(&Now::Rendering { ahead: 3.0 }, "left"), Now::Idle);
}
```
`on_over` lives in `listen.rs`; this test goes in `listen_player.rs`'s tests through `use super::super::listen::*`.
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::listen_player`. Expect a compile failure.
- [ ] **Step 3: implement.**
  - **The JS:**
    - one `new Audio()`, its volume taken from `#player`;
    - the hold, take-over, release and "taken" logic as in `preview.js`, kept for the whole listening session;
    - `play` sets src, seeks on `loadedmetadata`, plays, and sends `ended` at `end`;
    - the keydown filter as pinned.
  - **The driver** (`spawn` per play request, ids like `mix_preview`):
    - read `/renders` when there are none, or they are of another revision;
    - compute `stretches`, then act on `what_to_play`:
      - `Stream`: `play_call(base + render.stream, at, end, id)`.
      - `Track`: `backend().file_url(track, Quality::Lossy)` and play; an error is a `Skip` with the error words.
      - `Render`: `mix_render(&render_runs(doc)[run])` if the render is `None`, then poll `mix_render_status(key, Some(at))` every `RENDER_POLL` until `ready`, showing `Rendering { ahead: rendered − at }`. `Ok(None)` re-POSTs; a failed render becomes a `Skip`.
      - `Rehearse`: `mix_render` of the two tracks and the doc's way, `mix_preview::window`/`readiness` as `hear` does, then play the window. The playhead sits at the stretch's `second`.
      - `Skip`: push to `skipped`, set the cursor to `then`, loop.
      - `End`: `Now::Ended`, the playhead at the last `to`, `stop("ended")`.
    - On `At`, set `second = second_at(run, at)` (Night, Stream and Track). While playing a render that isn't done, call `mix_render_status(key, Some(at))` every `KEEP_AHEAD_EVERY`.
    - `Ended` gives `after_ended` and drives again. `Failed` is a skip mark, then `after_ended`.
    - `Over` gives `on_over`.
    - `Key` gives `key_action`, then `toggle`, or opens the note draft (a `Signal<Option<u32>>` in `Listening`, the captured minute), unless `doc` is drafting.
  - **Revision change:** if `same_run` holds, swap the renders in; otherwise drive again from `seek(…, second)`.
  - **Stop rules:** `keeps_listening` false, or `blocked(...)` some, gives `stop("left")`.
- [ ] **Step 4: run** the full checks.
- [ ] **Step 5: commit** `git add app/assets/set-player.js app/assets/preview.js app/src/ui/prep/listen_player.rs app/src/ui/prep/listen.rs app/src/ui/prep/mod.rs app/src/ui/mix_preview.rs` with message: "A set plays in an element of its own, holding the session on this device and letting it go after, and space and N are heard outside text".

### Task 8: App — the listen bar, playhead, seeking and notes at the playhead

**Files:**
- Create `app/src/ui/prep/listen_bar.rs` (`ListenBar`, `ListenScrub`, helpers, tests).
- Modify `app/src/ui/prep/build.rs` and `app/src/ui/prep/check.rs`:
  - `ListenBar` first in `div.prep`;
  - `ListenScrub` inside `NightScroll` after `Timeline`;
  - `playhead` and `notes` passed to `Timeline`;
  - the skipped tracks added to `unplayable`;
  - the Task 5 note hook wired to `seek`.
- Modify `app/src/ui/prep/timeline.rs` (`#[props(default)] playhead: Option<f32>`, drawn as `line.prep-playhead`).
- Modify `app/src/ui/prep/editor.rs` (`BlockCard` gains `start: f64` and a "play from here" chip, hidden when `blocked`; `ChosenEditor` passes `starts[row]`).
- Modify `app/assets/style.css`:
  - `.listen-bar`, `.listen-where`, `.listen-note`, `.listen-scrub`, `.prep-playhead`;
  - `.prep-scroll { position: relative }`;
  - the 900 px wrap rules.

**Interfaces**
```rust
#[component] pub(super) fn ListenBar(doc: SetDoc, titles: HashMap<i64, TrackMeta>, unplayable: Vec<i64>) -> Element;
#[component] pub(super) fn ListenScrub(width: f32, per_second: f32) -> Element; // rendered only while a playhead exists
pub fn playhead_x(laid: &Layout, listen: Option<&Listen>, set: i64) -> Option<f32>;
pub fn scrub_second(x: f64, per_second: f32) -> f64;
pub fn where_words(listen: &Listen, doc: &SetDoc, titles: &HashMap<i64, TrackMeta>) -> String;
pub fn disabled_words(doc: &SetDoc, live: Option<&Playing>, old_server: bool) -> Option<&'static str>;
```
- [ ] **Step 1: write the failing tests**
```rust
#[test]
fn the_playhead_is_drawn_for_this_set_only() {
    let doc = SetDoc { tracks: [1, 2].map(|id| SetTrack { id, open: true, ..SetTrack::default() }).to_vec(), lengths: vec![Some(240.0); 2], ..set() };
    let laid = layout(&doc, &starts(&doc), &|_| Some(0.5), Zoom::Night, 1800.0);
    let listen = Listen { set: doc.id, mode: Mode::Night, cursor: Cursor::Night(120.0), second: 120.0, now: Now::Playing, skipped: vec![], id: 1, renders: None };
    assert_eq!(playhead_x(&laid, Some(&listen), doc.id), Some(laid.x_at(120.0)));
    assert_eq!(playhead_x(&laid, Some(&listen), doc.id + 1), None);
    assert_eq!(playhead_x(&laid, Some(&Listen { now: Now::Idle, ..listen }), doc.id), None, "stopped: no playhead");
    assert_eq!(scrub_second(300.0, 0.5), 600.0);
    assert_eq!(scrub_second(-4.0, 0.5), 0.0);
}

#[test]
fn the_bar_says_what_it_plays_waits_for_or_skipped() {
    let doc = set();
    let titles = HashMap::from([(3, TrackMeta { track_id: 3, title: "Tune".into(), ..TrackMeta::default() })]);
    let base = Listen { set: doc.id, mode: Mode::Night, cursor: Cursor::Night(600.0), second: 600.0, now: Now::Rendering { ahead: 4.0 }, skipped: vec![], id: 1, renders: None };
    assert_eq!(where_words(&base, &doc, &titles), "23:10 · rendering… 4 s of 15 ready");
    let skipped = Listen { now: Now::Playing, skipped: vec![(3, "is no longer available".into())], ..base.clone() };
    assert_eq!(where_words(&skipped, &doc, &titles), "23:10 · skipped «Tune»: is no longer available");
    assert_eq!(where_words(&Listen { now: Now::Ended, ..base }, &doc, &titles), "end of the set");
    let live = Playing { id: 9, ..Playing::default() };
    assert_eq!(disabled_words(&doc, Some(&live), false), Some(LIVE_NOW));
    assert_eq!(disabled_words(&doc, None, false), Some("no tracks to play yet"));
    let tracked = SetDoc { tracks: vec![SetTrack { id: 1, ..SetTrack::default() }], ..doc };
    assert_eq!(disabled_words(&tracked, None, true), Some("this server can't play a set here — update it"));
    assert_eq!(disabled_words(&tracked, None, false), None);
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::listen_bar`. Expect a compile failure.
- [ ] **Step 3: implement.**
  - **The bar, in order:**
    - play/pause `icon-btn` (titles "play the set (space)" / "pause (space)");
    - `div.segmented.listen-mode` with "whole night" and "transitions";
    - `span.listen-where.ellipsis` with `where_words`, plus "skip ahead" while `Rendering`;
    - the "note (N)" chip, disabled without a playhead or while drafting;
    - the stop `icon-btn`.
  - **When noting:** a full-width `form.listen-note` with an input (autofocused, placeholder `what's at {clock}? (optional)`), "add" and "cancel".
    - Submit sends `prepping.edit(SetEdit::NoteAdd { minute, text })`.
    - Escape cancels.
  - **`where_words`:**
    - while playing or paused: `"{clock} · «title»"`;
    - the last skip, if any, as in the test;
    - `Ended` gives "end of the set";
    - `Failed(w)` gives `w`.
  - On mount, `ListenBar` calls `stellySetPlayer.keys(true)`; `use_drop` calls `keys(false)`.
  - `ListenScrub` is a `div.listen-scrub` with style `top: {PLOT_H}px; height: {AXIS_H}px; width: {width}px` and title "click to play from here". `onclick` calls `seek(listening, scrub_second(e.element_coordinates().x, per_second))`.
  - CSS:
    - `.listen-bar`: flex, wrap, gap 8px, padding 6px 10px, radius 10px, `var(--panel)`;
    - `.prep-playhead`: stroke `var(--text)`, width 2, `pointer-events: none`;
    - under 900 px: `.listen-where { flex-basis: 100%; order: 1 }`, `.listen-note { flex-basis: 100% }`, `.listen-note input { width: 100% }`, `.listen-bar button { min-height: 36px }`.
- [ ] **Step 4: run** the full checks.
- [ ] **Step 5: commit** `git add app/src/ui/prep/listen_bar.rs app/src/ui/prep/build.rs app/src/ui/prep/check.rs app/src/ui/prep/timeline.rs app/src/ui/prep/editor.rs app/src/ui/prep/mod.rs app/assets/style.css` with message: "Build and Check play the set from the top, any point or transition by transition, with a playhead, seeking on the clock and a note at the playhead".

---

## Self-review

**Spec coverage.**

| Spec item | Where |
|---|---|
| Own player, never the queue | Tasks 7–8 |
| Session held and resumed on this device | Task 7, the hold in `set-player.js` |
| Runs in order, from the top or any point | `place_at`, `what_to_play`, `ListenScrub`, "play from here" |
| "rendering…" wait, skip per play | `Play::Render`, "skip ahead" |
| Unplayable tracks skipped with a mark | `cant_play`, `Play::Skip`, hatched blocks |
| Whole night and transitions-only modes | `Mode`, `stretches` |
| Playhead, seek on click | Task 8 |
| Notes `{minute, text?}`, done, on the night and in To check, one undo each | Tasks 1 and 5 |

Item 12 is followed as written:
- the set's own renders;
- `GET /api/sets/{id}/renders` with keys, stream URLs (inside `render`), offsets, and rendered/done;
- ±8 s around run-internal transitions;
- rehearse only for internal ways of runs not rendered.

**Contradictions with the code, and how they are resolved.**
- **Rehearsal code.** The spec calls the fallback "the existing rehearse code", but `mix_preview::rehearse` plays in the preview's element and keeps its own session hold. Two elements fighting over the hold would break "resumes after". Only its pure `window` and `readiness` are reused. `rehearse`, `use_rehearse` and `is_rehearsing` stay unused for slice 3's "Hear it".
- **Note edits.** The spec says `SetEdit::Note{add/remove}`. The code's style is flat kebab variants (`crate-add`, `crate-pin`), so the plan uses `note-add`, `note-done` and `note-remove`.
- **Set clock vs streams.** The set's clock (`starts`) and the streams differ: tempo stretch, and at a seam a run's last track plays whole. Mapping is piecewise linear per row, anchored at the transition middles that `starts` also uses. Runs play back to back, not cut at the seam.
- **Cost of `/renders`.** The keeper doesn't publish keys today. `Seen` is added beside `PROGRESS` rather than widening `Readiness`, so `readiness_of` and its tests are untouched. `/renders` builds no `Plan`; unrendered runs get their cues from the app's own `POST /api/mix/render`.
- **Edits and builds.** Any edit cancels a running build (`on_set_edited`), so notes are off during a build.
- **Old apps' undo.** An old app's undo (`Replace` without `whole`) would wipe notes. It keeps them, as the vibe is kept.
- **Seeking in the SVG.** `timeline.rs` documents that the webview can't place SVG elements, so seeking uses an HTML strip over the clock, not an SVG hit area.

### Critical Files for Implementation
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/core/src/sets.rs
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/core/src/listen.rs (new) and core/src/api.rs
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/server/src/set_renders.rs
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/app/src/ui/prep/listen.rs, listen_player.rs and listen_bar.rs (new), with app/assets/set-player.js (new)
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/app/src/ui/mix_preview.rs and app/assets/preview.js