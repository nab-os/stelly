# Set prep in four steps — slice 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Set prep becomes one screen with four steps across the top (Brief · Build · Check · Ready | Live). A shared checklist, computed in core from `SetSummary` alone, is read the same way by Prep, the sets list and Live. "My tracks" replaces crate/pin/lock in the UI. A transition can be marked "fine as is". Old apps keep working against the new server.

**Architecture:** Core owns every rule: "fine as is" pairs and risky transitions, fit (short/over), the user's tracks (`is_mine`), anchors outside the slot, and the checklist. The server only fills the extra `SetSummary` fields (every unplayable track from every failed run, the count of accepted transitions, fit) and serves `GET /api/sets/{id}/summary`. The app moves `Prepping` up into `DjScreen` so the steps bar can read the document and summary. It then rebuilds Prep's parts into four step views, one task per step, keeping today's `Night` as the stand-in for any step not yet split.

**Tech Stack:** Rust 2021 workspace: `core` (stelly-core), `server` (stelly-server, axum + SQLite via diesel), `app` (stelly, Dioxus 0.7, WebKitGTK desktop + Android).

**Spec:** `docs/superpowers/specs/2026-12-18-prep-four-steps-design.md`. "Decisions taken with the user" and "Calls made after the builder check" are binding.

## Global Constraints

- **Back-compat:** JSON changes are additive only. Every new field is `#[serde(default)]` and skipped when empty or false. No renames. Stored sets and old apps keep reading and working.
- **Undo:** every user edit is one undo step through `Prepping::edit`/`edits` (`undo::edit_with_undo`). Multi-edit actions such as "anywhere" and "make it mine" are sent as one `edits(vec![..])` call.
- **Phone width:** every new view must work at 360 px. The steps bar becomes compact (numbers and ✓, plus the active step's name). Panels stack under the 900 px media block.
- **The user's tracks:** nothing in slice 1 moves, removes or re-times a track that `SetDoc::is_mine` says is the user's, unless the user clicked that very action.
- **Readiness never lies:** "ready" and Ready ✓ come only from `checklist::ready_to_start` / `all_done`. A set not rendered ahead is not rendered.
- **Test-first:** each task starts with its failing test, named as a sentence, in the owning file's `mod tests`.
- **Build target:** build and test from the worktree root with its own `./target`. Run every cargo command as `env -u CARGO_TARGET_DIR cargo …`. Never use a shared `CARGO_TARGET_DIR`, and never touch `target/release` or trial processes.
- **Commits:** one line, a sentence saying what now happens, no prefixes and no trailers. Use the plan's message verbatim, with no attribution or Co-Authored-By lines.
- **No GUI launches:** do not run the app, `dx serve` or anything that opens a window. Verify with `cargo test` / `cargo check` only.
- **Full checks before each commit:** `env -u CARGO_TARGET_DIR cargo test -p stelly-core -p stelly-server` (core/server tasks); `env -u CARGO_TARGET_DIR cargo test -p stelly --lib` and `env -u CARGO_TARGET_DIR cargo check -p stelly` (any task touching app or core types the app uses). Clippy must show no new warnings in touched files.

## Review Focus

1. **A set with no slot** (a former saved mix). It has no fit and reads "no slot" in the checklist. Brief is not ✓, Build is disabled with the reason, and it can still start from Live.
   - Tests: Task 3 `a_set_without_a_slot_or_tracks_has_no_fit`, Task 4 `an_empty_set_or_one_without_a_slot_is_not_ready`, Task 9 `a_step_is_done_by_its_own_rule`.
2. **An empty set.** It lands on Brief and reads "no tracks yet". Check is not ✓ just because there is nothing to check, and the set is never "ready".
   - Tests: Task 4 `an_empty_set_or_one_without_a_slot_is_not_ready`, Task 9 `a_set_lands_where_there_is_something_to_do` and `a_step_is_done_by_its_own_rule`.
3. **A set whose summary is not rendered ahead** (`render: None`). Rendered is Todo "not rendered ahead", can't-play is Waiting, and neither Ready ✓ nor Live's "ready" appears.
   - Tests: Task 4 `a_set_not_rendered_ahead_is_not_ready_and_says_so`, Task 16 `live_says_how_ready_a_set_is` (extended).
4. **A transition accepted, then one of its tracks swapped.** The pair is forgotten and the transition counts as risky again, even if the two later become neighbours again.
   - Tests: Task 1 `a_fine_transition_is_forgotten_once_its_tracks_part`, Task 6 `a_sets_summary_counts_what_is_fine_apart_and_says_how_short`.
5. **A slot shortened under anchors.** The edit is allowed with no clamping. Brief warns and names the tracks, and Check lists them until fixed.
   - Tests: Task 3 `anchors_left_outside_a_shortened_slot_are_listed`, Task 12 `shortening_the_slot_warns_about_tracks_set_at_a_time_outside`, Task 9 `what_is_left_to_check_comes_from_the_set_and_its_summary`.

---

### Task 1: Core — a transition can be marked fine as is

**Files:** Modify `core/src/sets.rs`. Test: `core/src/sets.rs` (`mod tests`).

**Interfaces**
- Consumes: `SetDoc`, `SetEdit`, `sync_plan`, `mixing::{level_of_score, Level}`.
- Produces:
  - `SetDoc` field: `#[serde(skip_serializing_if = "Vec::is_empty")] pub fine: Vec<(i64, i64)>`. These are the `(from, to)` pairs the user called fine as is.
  - `SetEdit::Fine { from: i64, to: i64, fine: bool }`, serde tag `"fine"`.
  - `impl SetDoc { pub fn is_fine(&self, from: i64, to: i64) -> bool }`
  - `impl SetDoc { pub fn tidy(&mut self) }`. It forgets fine pairs that are no longer neighbours. `apply` calls it right after `sync_plan()`.
  - `pub fn risky_transitions(doc: &SetDoc) -> Vec<(i64, i64)>`. Returns every neighbouring pair whose transition is risky, fine or not: a cut (no way into `to`), or a way with `level_of_score(score) == Level::Risky`. Pairs come in row order.

- [ ] **Step 1: write the failing tests**
```rust
#[test]
fn a_transition_marked_fine_is_not_counted_risky() {
    let mut set = doc(&[1, 2, 3, 4]);
    for way in &mut set.plan.ways { way.score = 0.8; }
    set.plan.ways[1].score = 0.2;                 // 2 → 3 weak
    set.plan.ways.retain(|way| way.to != 4);      // 3 → 4 a cut
    assert_eq!(risky_transitions(&set), vec![(2, 3), (3, 4)]);
    set.apply(SetEdit::Fine { from: 2, to: 3, fine: true }).unwrap();
    assert!(set.is_fine(2, 3));
    assert_eq!(set.fine, vec![(2, 3)]);
    assert_eq!(risky_transitions(&set), vec![(2, 3), (3, 4)], "still risky; fine is said apart");
    assert_eq!(set.apply(SetEdit::Fine { from: 1, to: 3, fine: true }), Err("those two are not next to each other"));
    set.apply(SetEdit::Fine { from: 2, to: 3, fine: false }).unwrap();
    assert!(!set.is_fine(2, 3));
    assert!(serde_json::to_value(&set).unwrap().get("fine").is_none(), "absent when empty");
    let old: SetDoc = serde_json::from_str(r#"{"id":4,"name":"Old"}"#).unwrap();
    assert!(old.fine.is_empty());
    let edit: SetEdit = serde_json::from_str(r#"{"edit":"fine","from":2,"to":3,"fine":true}"#).unwrap();
    assert_eq!(edit, SetEdit::Fine { from: 2, to: 3, fine: true });
}

#[test]
fn a_fine_transition_is_forgotten_once_its_tracks_part() {
    let mut set = doc(&[1, 2, 3]);
    set.apply(SetEdit::Fine { from: 2, to: 3, fine: true }).unwrap();
    // A swap: 9 in for 3.
    set.apply(SetEdit::Place { track: 9, at: 2 }).unwrap();
    set.apply(SetEdit::Remove { track: 3 }).unwrap();
    assert!(set.fine.is_empty());
    // Neighbours again, it is not fine by itself.
    set.apply(SetEdit::Place { track: 3, at: 2 }).unwrap();
    assert!(!set.is_fine(2, 3));
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core fine`. Expect it to fail to compile (no `fine`, no `Fine`).
- [ ] **Step 3: implement** in `core/src/sets.rs`:
  - `Fine { fine: true }` refuses unless `to` is the row after `from`, with the existing words `"those two are not next to each other"`. It pushes the pair if absent.
  - `fine: false` removes the pair; absent is Ok.
  - `tidy` keeps only pairs found in `tracks.windows(2)`.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core` (passes), then `env -u CARGO_TARGET_DIR cargo check -p stelly-server -p stelly`.
- [ ] **Step 5: commit** `git add core/src/sets.rs` with message: "A transition can be called fine as is, kept on the set until its two tracks are no longer neighbours".

### Task 2: Core — a track can be placed as Stelly's

**Files:** Modify `core/src/sets.rs`, `app/src/ui/prep/mod.rs` (`drop_edit`), `app/src/ui/prep/editor.rs` (`swap_edits` and its test). Test: `core/src/sets.rs`.

**Interfaces**
- Produces: `SetEdit::Place { track: i64, at: usize, #[serde(default, skip_serializing_if = "std::ops::Not::not")] stellys: bool }`.
  - With `stellys: true`, a new row comes in `open: true, mine: false`, and a row already in the set is moved keeping its `mine`/`open`.
  - With `false`, behaviour is today's (`mine = true`).
  - Slice 1 call sites all pass `stellys: false`; slice 3 fixes use `true`.

- [ ] **Step 1: write the failing test**
```rust
#[test]
fn a_track_placed_as_stellys_stays_stellys() {
    let mut set = doc(&[1, 2, 3]);
    set.apply(SetEdit::Place { track: 9, at: 1, stellys: true }).unwrap();
    assert_eq!((set.tracks[1].id, set.tracks[1].mine, set.tracks[1].open), (9, false, true));
    set.apply(SetEdit::Place { track: 2, at: 0, stellys: true }).unwrap();
    assert_eq!((set.tracks[0].id, set.tracks[0].mine, set.tracks[0].open), (2, false, true), "moved as it was");
    set.apply(SetEdit::Place { track: 8, at: 0, stellys: false }).unwrap();
    assert!(set.tracks[0].mine, "by hand it is the person's");
    let old: SetEdit = serde_json::from_str(r#"{"edit":"place","track":5,"at":1}"#).unwrap();
    assert_eq!(old, SetEdit::Place { track: 5, at: 1, stellys: false });
    assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"edit":"place","track":5,"at":1}"#);
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core a_track_placed_as_stellys_stays_stellys`. Expect a compile failure.
- [ ] **Step 3: implement.** Add the field to `Place`. Update every `SetEdit::Place { track, at }` literal to `stellys: false`:
  - `core/src/sets.rs` tests (lines ~678, ~811, and Task 1's test)
  - `app/src/ui/prep/mod.rs::drop_edit` (2 sites)
  - `app/src/ui/prep/editor.rs::swap_edits` and the `a_swap_sends_the_pickers_ways_in_and_out` assertion
  - `server/src/routes.rs` uses `SetEdit::Place { .. }` and is unchanged.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core -p stelly-server` and `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep`. Both pass.
- [ ] **Step 5: commit** `git add core/src/sets.rs app/src/ui/prep/mod.rs app/src/ui/prep/editor.rs` with message: "A track can be put in a set as Stelly's pick, open and not the person's, for fixes to come".

### Task 3: Core — fit, my tracks, and anchors outside the slot

**Files:** Modify `core/src/sets.rs`. Test: same.

**Interfaces**
- Produces:
  - `pub fn played_seconds(doc: &SetDoc) -> f64`. This is the last start from `starts()` plus the last track's length (or `UNKNOWN_LENGTH`), and 0.0 with no tracks. It moves server `mixes::seconds_of` here verbatim.
  - `#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub struct Fit { pub short_by: Option<u32>, pub over_by: Option<u32> }`
  - `const OVER_AFTER: f64 = 60.0;` (seconds)
  - `pub fn fit(doc: &SetDoc) -> Fit`:
    - With no slot or no tracks it returns `Fit::default()`.
    - `short_by = round((slot.length()*60 − played_seconds)/60)` when it is ≥ 1.
    - `over_by` is set only when there are ≥ 2 tracks and the second-to-last start is ≥ slot end + `OVER_AFTER`; it is `round((starts[last] − slot end)/60)`. A night may run one track over, as a build ends it.
  - `impl SetDoc { pub fn is_mine(&self, track: i64) -> bool }`. True when the track is in `crate_tracks`, or is a row with `!open || mine` (spec call 1).
  - `pub fn outside_the_slot(doc: &SetDoc) -> Vec<(i64, u32)>`. Returns crate entries whose `anchor` fails `doc.holds(anchor)`, as `(track, minute)` sorted by minute.
  - `tidy()` extended: `doesnt_fit` keeps only tracks loose in the crate (`anchor: None`) and not in `tracks`.

- [ ] **Step 1: write the failing tests**
```rust
fn timed(lengths: &[f64], start: u16, end: u16) -> SetDoc {
    let ids: Vec<i64> = (1..=lengths.len() as i64).collect();
    let mut set = doc(&ids);
    set.plan.ways.clear();
    set.lengths = lengths.iter().map(|&l| Some(l)).collect();
    set.slot = Some(Slot { date: None, start, end, utc_offset: 0 });
    set
}

#[test]
fn a_set_says_how_short_or_over_its_slot_it_is() {
    let fits = timed(&[1200.0; 3], 22 * 60, 23 * 60);
    assert_eq!(played_seconds(&fits), 3600.0);
    assert_eq!(fit(&fits), Fit::default());
    assert_eq!(fit(&timed(&[900.0; 3], 22 * 60, 23 * 60)), Fit { short_by: Some(15), over_by: None });
    assert_eq!(fit(&timed(&[1195.0; 3], 22 * 60, 23 * 60)), Fit::default(), "under a minute short is not short");
    // The last may come in after the end, as a build ends a night.
    assert_eq!(fit(&timed(&[1500.0; 4], 22 * 60, 23 * 60)), Fit::default());
    assert_eq!(fit(&timed(&[1500.0; 5], 22 * 60, 23 * 60)), Fit { short_by: None, over_by: Some(40) });
}

#[test]
fn a_set_without_a_slot_or_tracks_has_no_fit() {
    assert_eq!(fit(&SetDoc { slot: None, ..timed(&[60.0], 22 * 60, 23 * 60) }), Fit::default());
    let empty = timed(&[], 22 * 60, 23 * 60);
    assert_eq!((played_seconds(&empty), fit(&empty)), (0.0, Fit::default()));
}

#[test]
fn my_tracks_are_the_crates_and_the_rows_kept_by_hand() {
    let mut set = doc(&[1, 2, 3, 4]);
    set.crate_tracks = vec![CrateEntry { track: 1, anchor: None }, CrateEntry { track: 7, anchor: None }];
    set.tracks[0].mine = true;   // a loose crate track the build placed
    set.tracks[1].open = false;  // locked
    set.tracks[2].mine = true;   // put there by hand
    assert_eq!([1, 2, 3, 4, 7, 8].map(|id| set.is_mine(id)), [true, true, true, false, true, false]);
}

#[test]
fn anchors_left_outside_a_shortened_slot_are_listed() {
    let mut set = doc(&[1, 2, 3]);
    set.slot = Some(Slot { date: None, start: 22 * 60, end: 2 * 60, utc_offset: 0 });
    set.apply(SetEdit::CrateAdd { track: 7, anchor: Some(200) }).unwrap();
    set.apply(SetEdit::CrateAdd { track: 8, anchor: Some(110) }).unwrap();
    set.apply(SetEdit::CrateAdd { track: 9, anchor: Some(124) }).unwrap();
    set.apply(SetEdit::Move { track: 2, to_minute: 150 }).unwrap();
    assert!(outside_the_slot(&set).is_empty());
    // Shortened to end at midnight: allowed, nothing clamped, both said by minute.
    set.apply(SetEdit::Slot { slot: Some(Slot { date: None, start: 22 * 60, end: 0, utc_offset: 0 }) }).unwrap();
    assert_eq!(outside_the_slot(&set), vec![(2, 150), (7, 200)], "124 is within the five minutes past the end");
    assert_eq!(set.crate_tracks.iter().find(|e| e.track == 7).unwrap().anchor, Some(200));
}

#[test]
fn a_track_that_doesnt_fit_is_forgotten_once_it_leaves_the_crate_or_is_placed() {
    let mut set = doc(&[1, 2]);
    set.crate_tracks = [7, 8, 9].map(|track| CrateEntry { track, anchor: None }).to_vec();
    set.doesnt_fit = vec![7, 8, 9];
    set.apply(SetEdit::CrateRemove { track: 7 }).unwrap();
    set.apply(SetEdit::Place { track: 8, at: 0, stellys: false }).unwrap();
    set.apply(SetEdit::CratePin { track: 9, anchor: Some(30) }).unwrap();
    assert!(set.doesnt_fit.is_empty());
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core sets`. Expect a compile failure.
- [ ] **Step 3: implement** the signatures above in `core/src/sets.rs`.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core -p stelly-server`. Passes.
- [ ] **Step 5: commit** `git add core/src/sets.rs` with message: "A set says how short or over its slot it is, which tracks are the person's, and which of their times fall outside the slot".

### Task 4: Core — the summary's new fields and the shared checklist

**Files:** Modify `core/src/api.rs` (`SetSummary`). Create `core/src/checklist.rs` (`pub mod checklist;` in `core/src/lib.rs`, not behind `engine`). Test: `core/src/api.rs`, `core/src/checklist.rs`.

**Interfaces**
- Produces on `SetSummary` (additive):
  - `#[serde(skip_serializing_if = "Option::is_none")] pub over_by: Option<u32>`
  - `#[serde(skip_serializing_if = "Vec::is_empty")] pub unplayables: Vec<Unplayable>`
  - `pub accepted: usize` (risky transitions marked fine as is)
  - Doc comments change: `risky` now excludes fine ones; `short_by` is now computed by `sets::fit`; `unplayable` is kept as the first of `unplayables` for old apps.
- In `core/src/checklist.rs`:
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Check { Fits, Risky, CantPlay, Rendered, Offline }`
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Mark { Done, Todo, Waiting, Unavailable }`
  - `#[derive(Clone, Debug, PartialEq)] pub struct Item { pub check: Check, pub mark: Mark, pub words: String }`
  - `pub fn checklist(s: &SetSummary) -> Vec<Item>`. Always five items, in `Check` order.
  - `pub fn all_done(items: &[Item]) -> bool`. True when every item is `Done` or `Unavailable`.
  - `pub fn cant_play(s: &SetSummary) -> usize`. Returns `unplayables.len()`, or 1 when only the old `unplayable` is set.
  - `pub fn ready_to_start(s: &SetSummary) -> bool`. True when `tracks > 0`, `render >= 1.0`, `cant_play == 0` and `render_failed.is_none()`. This is exactly Live's rule today.
  - `pub fn live_warnings(s: &SetSummary) -> Vec<String>`. Gives the Risky Todo words, then the Fits words only when short or over; never "no slot".
- Pinned words:

| Check | Condition | Mark | Words |
|---|---|---|---|
| Fits | no slot | Todo | "no slot" |
| Fits | 0 tracks | Todo | "no tracks yet" |
| Fits | short | Todo | "{n} min short" |
| Fits | over | Todo | "{n} min over" |
| Fits | otherwise | Done | "fits the slot" |
| Risky | risky > 0 | Todo | "{n} risky" |
| Risky | accepted > 0 | Done | "{a} fine as is" |
| Risky | otherwise | Done | "no risky transitions" |
| CantPlay | 1 | Todo | "1 track can't play" |
| CantPlay | n > 1 | Todo | "{n} tracks can't play" |
| CantPlay | render ≥ 1 | Done | "every track plays" |
| CantPlay | otherwise | Waiting | "known once rendered" |
| Rendered | 0 tracks | Waiting | "nothing to render" |
| Rendered | `render_failed` | Todo | "can't render" |
| Rendered | ≥ 1 | Done | "rendered" |
| Rendered | 0 < d < 1 | Waiting | "{floor(d*100)}% rendered" |
| Rendered | 0 | Waiting | "waiting to render" |
| Rendered | None | Todo | "not rendered ahead" |
| Offline | always | Unavailable | "offline copy: not available yet" |

- [ ] **Step 1: write the failing tests** (`checklist.rs`):
```rust
fn summary() -> SetSummary {
    SetSummary { id: 1, name: "Friday".into(), slot: Some(Slot { start: 22 * 60, end: 2 * 60, ..Slot::default() }),
        tracks: 40, seconds: 4.0 * 3600.0, render: Some(1.0), ..SetSummary::default() }
}

#[test]
fn a_set_rendered_whole_that_fits_with_nothing_risky_is_ready() {
    let list = checklist(&summary());
    assert_eq!(list.iter().map(|i| (i.check, i.mark, i.words.as_str())).collect::<Vec<_>>(), vec![
        (Check::Fits, Mark::Done, "fits the slot"),
        (Check::Risky, Mark::Done, "no risky transitions"),
        (Check::CantPlay, Mark::Done, "every track plays"),
        (Check::Rendered, Mark::Done, "rendered"),
        (Check::Offline, Mark::Unavailable, "offline copy: not available yet"),
    ]);
    assert!(all_done(&list) && ready_to_start(&summary()));
}

#[test]
fn each_check_says_what_is_left() {
    use crate::api::{Unavailable::{Gone, NoProvider}, Unplayable};
    let s = SetSummary { short_by: Some(12), risky: 2, accepted: 1,
        unplayables: vec![Unplayable { track: 7, why: Gone }, Unplayable { track: 9, why: NoProvider }],
        unplayable: Some(Unplayable { track: 7, why: Gone }), render_failed: Some("track 7 is no longer available".into()),
        render: Some(0.25), ..summary() };
    let said: Vec<(Mark, String)> = checklist(&s).into_iter().map(|i| (i.mark, i.words)).collect();
    assert_eq!(said, vec![(Mark::Todo, "12 min short".into()), (Mark::Todo, "2 risky".into()),
        (Mark::Todo, "2 tracks can't play".into()), (Mark::Todo, "can't render".into()),
        (Mark::Unavailable, "offline copy: not available yet".into())]);
    assert!(!ready_to_start(&s));
    assert_eq!(live_warnings(&s), vec!["2 risky".to_string(), "12 min short".to_string()]);
    assert_eq!(checklist(&SetSummary { over_by: Some(40), ..summary() })[0].words, "40 min over");
    assert_eq!(checklist(&SetSummary { accepted: 3, ..summary() })[1], Item { check: Check::Risky, mark: Mark::Done, words: "3 fine as is".into() });
    let old = SetSummary { unplayable: Some(Unplayable { track: 7, why: Gone }), ..summary() };
    assert_eq!((cant_play(&old), checklist(&old)[2].words.as_str()), (1, "1 track can't play"));
    assert!(!ready_to_start(&old));
}

#[test]
fn a_set_not_rendered_ahead_is_not_ready_and_says_so() {
    let s = SetSummary { render: None, ..summary() };
    let list = checklist(&s);
    assert_eq!((list[2].mark, list[2].words.as_str()), (Mark::Waiting, "known once rendered"));
    assert_eq!((list[3].mark, list[3].words.as_str()), (Mark::Todo, "not rendered ahead"));
    assert!(!all_done(&list) && !ready_to_start(&s));
    assert_eq!(checklist(&SetSummary { render: Some(0.5), ..summary() })[3].words, "50% rendered");
    assert_eq!(checklist(&SetSummary { render: Some(0.0), ..summary() })[3].words, "waiting to render");
}

#[test]
fn an_empty_set_or_one_without_a_slot_is_not_ready() {
    let empty = SetSummary { tracks: 0, seconds: 0.0, render: None, ..summary() };
    let list = checklist(&empty);
    assert_eq!((list[0].mark, list[0].words.as_str()), (Mark::Todo, "no tracks yet"));
    assert_eq!((list[3].mark, list[3].words.as_str()), (Mark::Waiting, "nothing to render"));
    assert!(!all_done(&list) && !ready_to_start(&empty));
    let unslotted = SetSummary { slot: None, ..summary() };
    assert_eq!(checklist(&unslotted)[0], Item { check: Check::Fits, mark: Mark::Todo, words: "no slot".into() });
    assert!(ready_to_start(&unslotted), "a former mix still starts; only Ready waits for a slot");
    assert!(live_warnings(&unslotted).is_empty());
}
```
  And in `api.rs`:
```rust
#[test]
fn a_summary_from_an_old_server_reads_with_nothing_new() {
    let old: SetSummary = serde_json::from_str(r#"{"id":1,"risky":2,"unplayable":{"track":7,"why":"gone"}}"#).unwrap();
    assert_eq!((old.over_by, old.unplayables.clone(), old.accepted), (None, vec![], 0));
    let json = serde_json::to_value(SetSummary::default()).unwrap();
    assert!(json.get("over_by").is_none() && json.get("unplayables").is_none());
    assert_eq!(json["accepted"], 0);
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core checklist` and `… a_summary_from_an_old_server`. Expect compile failures.
- [ ] **Step 3: implement.** `server/src/mixes.rs::summary` builds `SetSummary` as a full literal. Add `over_by: None, unplayables: Vec::new(), accepted: 0` there for now (Task 6 fills them).
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core -p stelly-server` and `env -u CARGO_TARGET_DIR cargo check -p stelly`.
- [ ] **Step 5: commit** `git add core/src/api.rs core/src/checklist.rs core/src/lib.rs server/src/mixes.rs` with message: "A set's checklist, whether it fits, what is risky, what can't play, how far it is rendered and its offline copy, is worked out from its summary in one place".

### Task 5: Server — the render keeper keeps every failure

**Files:** Modify `server/src/set_renders.rs`. Test: same file.

**Interfaces**
- Produces:
  - `type Readiness = (String, f32, Vec<String>);`
  - `pub fn readiness(doc: &SetDoc, now: i64) -> (Option<f32>, Vec<String>)`
  - `fn readiness_of(seen: Option<&Readiness>, doc: &SetDoc, now: i64) -> (Option<f32>, Vec<String>)`
  - `pub(crate) fn failures(&self, id: i64) -> Vec<String>`. Every run's `failed`, in run order.
  - `Keeper::failure` is kept as `failures(id).into_iter().next()`, because `render.rs:2776` uses it.
- Consumers: `mixes::summary`. Until Task 6 it takes `failed.first().cloned()`.

- [ ] **Step 1: write the failing test**
```rust
#[tokio::test]
async fn every_failing_piece_is_said() {
    let renders = Fake::default();
    let mut keeper = Keeper::default();
    let mut doc = set(2, &[20, 21, 22, 23], Some(soon()), 5);
    doc.seams = vec![2];
    renders.failing.lock().unwrap().extend(["[20, 21]".to_string(), "[22, 23]".to_string()]);
    keeper.tick(&renders, std::slice::from_ref(&doc), NOW).await;
    assert_eq!(keeper.failures(2), vec!["no".to_string(), "no".to_string()]);
    assert_eq!(keeper.failure(2).as_deref(), Some("no"));
    assert_eq!(readiness_of(keeper.readiness(2).as_ref(), &doc, NOW).1.len(), 2);
}
```
  Update `readiness_is_said_only_of_the_set_as_it_is` so its `None` second halves read `Vec::new()`.
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-server every_failing_piece_is_said`. Expect a failure.
- [ ] **Step 3: implement** the signatures. In `mixes::summary`, use `failed.first().cloned()` for `failure_of`.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-server`.
- [ ] **Step 5: commit** `git add server/src/set_renders.rs server/src/mixes.rs` with message: "The render keeper says why each piece of a set can't be rendered, not only the first".

### Task 6: Server — the full summary, refreshed fit, and `GET /api/sets/{id}/summary`

**Files:** Modify `server/src/mixes.rs`, `server/src/hub.rs`, `server/src/routes.rs`. Test: `server/src/mixes.rs`.

**Interfaces**
- Consumes: `sets::{fit, played_seconds, risky_transitions, SetDoc::is_fine, SetDoc::tidy}`, `set_renders::readiness`.
- Produces in `mixes.rs`:
  - `fn unplayables_of(doc: &SetDoc, failed: &[String]) -> Vec<Unplayable>`. Each failure goes through `render::unplayable`. Results are kept only for the set's tracks and only when `why != Unavailable::Unknown`, deduplicated by track, in failure order.
  - `fn risky_of(doc: &SetDoc) -> (usize, usize)`. Returns (risky not fine, risky fine).
  - `summary()` fills:
    - `risky`, `accepted` from `risky_of`
    - `short_by`, `over_by` from `fit(doc)`
    - `unplayables`
    - `unplayable = unplayables.first().copied()`
    - `render_failed` from `failure_of(doc, failed.first().cloned()).0`
  - `seconds_of` is replaced by `played_seconds`.
  - `write()` calls `doc.tidy()` and sets `doc.short_by = fit(&doc).short_by` before serialising.
  - `pub fn set_summary(conn: &mut SqliteConnection, user_id: i64, id: i64) -> Result<Option<SetSummary>>`
- In `hub.rs`: `pub async fn set_summary(&self, user_id: i64, id: i64) -> Result<Option<SetSummary>>`.
- In `routes.rs`: `.route("/api/sets/{id}/summary", get(get_set_summary))` and `async fn get_set_summary(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<SetSummary>`. It returns 404 via `no_set(id)`.

- [ ] **Step 1: write the failing tests**
```rust
#[test]
fn every_track_that_cant_be_fetched_is_listed() {
    let doc = SetDoc { tracks: [3, 2369922, 41].map(|id| SetTrack { id, ..SetTrack::default() }).to_vec(), ..SetDoc::default() };
    let gone = "fetching track 2369922: HTTP 404: track 2369922 is not streamable, likely delisted: no url in the answer: {} (provider 404)";
    let nowhere = "fetching track 41: no music provider that is answering has track 41";
    let timeout = "fetching track 3: error sending request: operation timed out";
    let other = "fetching track 11: HTTP 404 (provider 404)";
    assert_eq!(
        unplayables_of(&doc, &[timeout.into(), gone.into(), nowhere.into(), gone.into(), other.into()]),
        vec![Unplayable { track: 2369922, why: Unavailable::Gone }, Unplayable { track: 41, why: Unavailable::NoProvider }]
    );
    assert!(unplayables_of(&doc, &[]).is_empty());
}

#[test]
fn a_sets_summary_counts_what_is_fine_apart_and_says_how_short() {
    let conn = &mut conn();
    let made = new_set(conn, 1, "Friday", dated("2026-12-18"), Shape::default(), 50).unwrap();
    let doc = set_tracks(conn, made.id, &[4, 5, 6]);
    let summary = set_summary(conn, 1, made.id).unwrap().unwrap();
    // Starts 0, 127.5 and 232.5 s, the last 240 s: 7.9 of 240 minutes.
    assert_eq!((summary.short_by, summary.over_by, summary.risky), (Some(232), None, 0));
    assert_eq!(set(conn, 1, made.id).unwrap().unwrap().short_by, Some(232), "refreshed on every save");
    let mut doc = doc;
    doc.plan.ways[1].score = 0.2;   // 5 → 6 weak
    doc.plan.ways.remove(0);        // 4 → 5 a cut
    let Saved::Done(doc) = save_set(conn, 1, &doc, doc.revision, &NoPlanning).unwrap() else { panic!("stale") };
    assert_eq!(set_summary(conn, 1, made.id).unwrap().map(|s| (s.risky, s.accepted)), Some((2, 0)));
    edit_set(conn, 1, made.id, doc.revision, SetEdit::Fine { from: 5, to: 6, fine: true }, &NoPlanning).unwrap();
    assert_eq!(set_summary(conn, 1, made.id).unwrap().map(|s| (s.risky, s.accepted)), Some((1, 1)));
    assert_eq!(sets(conn, 1, NOW).unwrap()[0].risky, 1, "the list says the same");
    // Swapped away: fine forgotten, risky again.
    let now = set(conn, 1, made.id).unwrap().unwrap();
    edit_set(conn, 1, made.id, now.revision, SetEdit::Remove { track: 6 }, &NoPlanning).unwrap();
    assert!(set(conn, 1, made.id).unwrap().unwrap().fine.is_empty());
    assert!(set_summary(conn, 2, made.id).unwrap().is_none(), "nobody else's");
}
```
  `a_track_that_cant_be_fetched_is_named_short` stays unchanged.
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-server mixes`. Expect a failure.
- [ ] **Step 3: implement** the signatures above.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core -p stelly-server`.
- [ ] **Step 5: commit** `git add server/src/mixes.rs server/src/hub.rs server/src/routes.rs` with message: "A set's summary lists every track that can't play, counts transitions called fine apart from the risky, says how short or over it is after every edit, and can be asked for on its own".

### Task 7: Core + server — a build remembers the curve it followed

**Files:** Modify `core/src/sets.rs` (field), `server/src/draft.rs` (`into_doc`). Test: `server/src/draft.rs`, `core/src/sets.rs`.

**Interfaces**
- Produces: `SetDoc` field `#[serde(skip_serializing_if = "Option::is_none")] pub built_curve: Option<Curve>`. `Drafter::into_doc` sets `built_curve: doc.curve.clone()`.

- [ ] **Step 1: write the failing tests**
```rust
// server/src/draft.rs
#[test]
fn a_build_remembers_the_curve_it_followed() {
    let (mix, ids) = library(400);
    let doc = set(30, Shape::WarmUpPeakClose);
    let out = drafted(&mix, &ids, &doc);
    assert!(out.built_curve.is_some());
    assert_eq!(out.built_curve, doc.curve);
}
```
  Extend core `a_set_without_a_slot_reads_and_starts_from_zero` with `assert!(set.built_curve.is_none() && set.fine.is_empty());`.
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-server a_build_remembers_the_curve_it_followed`. Expect a failure.
- [ ] **Step 3: implement.**
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly-core -p stelly-server`.
- [ ] **Step 5: commit** `git add core/src/sets.rs server/src/draft.rs` with message: "A built set remembers the curve it was built to, so the app can say when the curve has changed since".

### Task 8: App — ask for one set's summary; undo keeps a hundred

**Files:** Modify `app/src/backend/sets_client.rs`, `app/src/ui/prep/undo.rs`. Test: same files.

**Interfaces**
- Produces:
  - `impl Remote { pub async fn set_summary(&self, id: i64) -> Result<SetSummary> }`. It is `self.get(&format!("/api/sets/{id}/summary"))`.
  - `pub const UNDO_STEPS: usize = 100;`

- [ ] **Step 1: write the failing tests**
```rust
// sets_client.rs
#[tokio::test]
async fn a_sets_summary_is_asked_of_its_own() {
    let body = r#"{"id":7,"name":"Saturday","tracks":3,"risky":1,"accepted":2,"over_by":5}"#;
    let (base, asked) = answering("200 OK", body.to_string()).await;
    let summary = Remote::new(base, "token").set_summary(7).await.unwrap();
    assert_eq!((summary.id, summary.risky, summary.accepted, summary.over_by), (7, 1, 2, Some(5)));
    assert!(asked.await.unwrap().starts_with("GET /api/sets/7/summary "));
}
```
  In `undo.rs`, rename `undo_keeps_twenty_and_restores_the_document` to `undo_keeps_a_hundred_and_restores_the_document`:
  - Use 110 tracks and 105 one-edit steps; then `assert_eq!(undo.len(), UNDO_STEPS)` and `assert_eq!(doc.tracks.len(), 5)`.
  - The swap leaves `undo.len() == UNDO_STEPS`.
  - Undone to the oldest kept: `assert_eq!(doc.tracks.len(), 110 - 6)` and `assert_eq!(doc.tracks[0].id, 7)`.
  - Add `assert_eq!(UNDO_STEPS, 100)`.
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib a_sets_summary_is_asked_of_its_own undo_keeps_a_hundred`. Expect failures.
- [ ] **Step 3: implement.** Update the `undo.rs` module doc ("the last hundred edits").
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib`.
- [ ] **Step 5: commit** `git add app/src/backend/sets_client.rs app/src/ui/prep/undo.rs` with message: "The app asks for one set's summary on its own, and Prep undoes up to a hundred edits".

### Task 9: App — the steps bar replaces the Prep/Live tabs

**Files:** Create `app/src/ui/prep/steps.rs`. Modify `app/src/ui/prep/mod.rs`, `app/src/ui/dj.rs`, `app/src/ui/sets.rs` (`open_in_prep`), `app/src/ui/live.rs` (coming-up line), `app/assets/style.css`. Test: `app/src/ui/prep/steps.rs`.

**Interfaces**
- Consumes: `sets::{risky_transitions, outside_the_slot}`, `SetDoc::is_fine`, `checklist::{checklist, all_done}`, `Remote::set_summary`.
- Produces in `steps.rs`:
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Step { Brief, Build, Check, Ready }`
  - `pub const STEPS: [(Step, &str); 4] = [(Step::Brief, "Brief"), (Step::Build, "Build"), (Step::Check, "Check"), (Step::Ready, "Ready")];`
  - `pub static STEP: GlobalSignal<Option<Step>>`. `None` means land when loaded.
  - `#[derive(Clone, Debug, PartialEq)] pub enum ToCheck { Risky { from: i64, to: i64 }, CantPlay(Unplayable), Outside { track: i64, minute: u32 } }`
  - `pub fn to_check(doc: &SetDoc, summary: Option<&SetSummary>) -> Vec<ToCheck>`. It lists:
    - risky (from `risky_transitions`, not fine) in row order;
    - then can't play (summary `unplayables`, else `unplayable`), only the set's tracks and `why != Unknown`, in row order;
    - then `outside_the_slot`.
  - `pub fn step_done(step: Step, doc: &SetDoc, summary: Option<&SetSummary>, left: &[ToCheck]) -> bool`:
    - Brief: `doc.slot.is_some()`
    - Build: `!doc.tracks.is_empty()`
    - Check: `!doc.tracks.is_empty() && left.is_empty()`
    - Ready: `summary.is_some_and(|s| all_done(&checklist(s)))`
  - `pub fn landing(doc: &SetDoc, left: &[ToCheck]) -> Step`. Brief if there are no tracks, else Check if `left` is non-empty, else Ready.
  - `pub fn step_label(at: usize, name: &str, done: bool) -> String`. Gives "1 Brief ✓" / "4 Ready".
  - `#[component] pub fn StepsBar() -> Element`
- In `mod.rs`:
  - `Prepping` gains `pub summary: Signal<Option<SetSummary>>` and `pub summary_in: Signal<bool>`.
  - `pub fn use_prepping() -> Prepping` takes over `Prep()`'s context provider and its OPEN_SET/RELOAD/DROPPED effects. It refreshes the summary on revision change and every 30 s, and sets `STEP` once the doc is loaded and `summary_in` is true while `STEP` is `None`.
  - `pub async fn summary_of(id: i64) -> Option<SetSummary>`. It calls `backend().set_summary(id)` and falls back to `backend().sets()` find on error.
  - `pub mod steps;` and `pub use steps::{Step, STEP};`.
- In `dj.rs`, `DjScreen` calls `super::prep::use_prepping()` and renders `super::prep::StepsBar {}`.
  - Content: `Tab::Prep` with `OPEN_SET` set shows `Prep {}`; otherwise `Live {}` (spec call 13).
  - `Prep` renders `Night` for every step until Tasks 12–15 replace each.
- Elsewhere:
  - `open_in_prep` also sets `STEP` to `None`.
  - Live's coming-up line sets `STEP` to `Some(Step::Check)`.

- [ ] **Step 1: write the failing tests**
```rust
fn night(scores: &[f64]) -> SetDoc {
    let ids: Vec<i64> = (1..=scores.len() as i64 + 1).collect();
    SetDoc {
        tracks: ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect(),
        plan: MixPlan { tracks: ids.clone(), ways: ids[1..].iter().zip(scores).map(|(&to, &score)| MixWay { to, score, ..MixWay::default() }).collect(), ..MixPlan::default() },
        ..super::tests::set()
    }
}

#[test]
fn a_set_lands_where_there_is_something_to_do() {
    let empty = super::tests::set();
    assert_eq!(landing(&empty, &to_check(&empty, None)), Step::Brief);
    let mut doc = night(&[0.8, 0.2]);
    let left = to_check(&doc, None);
    assert_eq!(left, vec![ToCheck::Risky { from: 2, to: 3 }]);
    assert_eq!(landing(&doc, &left), Step::Check);
    doc.fine = vec![(2, 3)];
    assert_eq!(landing(&doc, &to_check(&doc, None)), Step::Ready);
}

#[test]
fn what_is_left_to_check_comes_from_the_set_and_its_summary() {
    let mut doc = night(&[0.8, 0.2]);
    doc.crate_tracks = vec![CrateEntry { track: 9, anchor: Some(200) }];
    doc.slot = Some(Slot { end: 0, ..doc.slot.clone().unwrap() }); // 23:00–00:00
    let summary = SetSummary { unplayables: vec![Unplayable { track: 1, why: Unavailable::Gone },
        Unplayable { track: 44, why: Unavailable::Gone }, Unplayable { track: 2, why: Unavailable::Unknown }], ..SetSummary::default() };
    assert_eq!(to_check(&doc, Some(&summary)), vec![
        ToCheck::Risky { from: 2, to: 3 },
        ToCheck::CantPlay(Unplayable { track: 1, why: Unavailable::Gone }),
        ToCheck::Outside { track: 9, minute: 200 },
    ]);
}

#[test]
fn a_step_is_done_by_its_own_rule() {
    let empty = super::tests::set();
    let none = to_check(&empty, None);
    assert!(step_done(Step::Brief, &empty, None, &none));
    assert!(!step_done(Step::Build, &empty, None, &none));
    assert!(!step_done(Step::Check, &empty, None, &none), "nothing to check in an empty set is not checked");
    assert!(!step_done(Step::Ready, &empty, None, &none));
    assert!(!step_done(Step::Brief, &SetDoc { slot: None, ..night(&[0.8]) }, None, &[]));
    let doc = night(&[0.8]);
    let ready = SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(1.0), ..SetSummary::default() };
    assert!(step_done(Step::Check, &doc, Some(&ready), &[]));
    assert!(step_done(Step::Ready, &doc, Some(&ready), &[]));
    assert!(!step_done(Step::Ready, &doc, Some(&SetSummary { render: None, ..ready.clone() }), &[]), "not rendered ahead is not ready");
    assert!(!step_done(Step::Ready, &doc, None, &[]));
    assert_eq!((step_label(0, "Brief", true), step_label(3, "Ready", false)), ("1 Brief ✓".to_string(), "4 Ready".to_string()));
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::steps`. Expect a compile failure.
- [ ] **Step 3: implement.** `StepsBar` reuses the `set-tabs` / `set-tab` classes:
  - Each step is a `button.set-tab` containing `span.step-name`, followed by `span.set-tabs-gap` and the Live button.
  - CSS: `.set-tab .step-done { margin-left: 4px; }`, `.set-tabs-gap { width: 1px; background: var(--row-hover); margin: 4px 6px; }`.
  - Inside the 900 px block: `.set-tab:not(.active) .step-name { display: none; }`.
  - Clicking a step sets `TAB` to Prep and `STEP` to `Some(step)`.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib` and `env -u CARGO_TARGET_DIR cargo check -p stelly`.
- [ ] **Step 5: commit** `git add app/src/ui/prep/steps.rs app/src/ui/prep/mod.rs app/src/ui/dj.rs app/src/ui/sets.rs app/src/ui/live.rs app/assets/style.css` with message: "The Set screen's tabs are the four steps of a set, Brief, Build, Check and Ready, each ticked when done, beside Live, and opening a set lands where there is something to do".

### Task 10: App — the timeline shows mine and Stelly's, fine transitions, and every track that can't play

**Files:** Modify `app/src/ui/prep/layout.rs`, `app/src/ui/prep/timeline.rs`, `app/src/ui/prep/mod.rs` (`risky_words`, `Night`'s `Timeline` call), `app/src/ui/prep/editor.rs` (test `Bar` literals), `app/assets/style.css`. Test: `layout.rs`, `timeline.rs`, `mod.rs`.

**Interfaces**
- Produces:
  - `Bar` gains `pub fine: bool` (`doc.is_fine(from, to)`). `step_risky` and `risky_words` skip bars with `fine` set.
  - `Block::mine` becomes `doc.is_mine(row.id)`. `Block::opacity` and `STELLYS` are removed.
  - `fn block_class(known: bool, unplayable: bool, mine: bool) -> String` gives `"prep-block"` + `" mine"` + `" unknown"` + `" unplayable"`, in that order.
  - `Timeline` props: `unplayable: Vec<i64>` (was `Option<i64>`), and `#[props(default)] shaping: bool`. Handles are drawn only when `shaping`; letting go of one sends `SetEdit::Curve { curve: Some(dragged) }` via `prepping.edit` and never drafts. Blocks get no `fill` attributes.
  - CSS: `.prep-block { fill: var(--row-hover); }`, `.prep-block.mine { fill: var(--accent); }`, `.prep-bar.fine .prep-bar-line { opacity: 0.45; }`.
- Consumers: `Night` passes `shaping: true` and `unplayable: summary unplayables ∩ doc tracks` until Tasks 12–14 split it.

- [ ] **Step 1: write the failing tests**
```rust
// layout.rs
#[test]
fn fine_transitions_are_drawn_apart_and_stepped_over() {
    let mut doc = set(4, night());
    doc.plan.ways = vec![way(2, 0.2), way(3, 0.2), way(4, 0.8)];
    doc.fine = vec![(2, 3)];
    let laid = laid(&doc, Zoom::Night, 1600.0);
    assert_eq!(laid.bars.iter().map(|bar| (bar.to, bar.level, bar.fine)).collect::<Vec<_>>(),
        vec![(2, Level::Risky, false), (3, Level::Risky, true), (4, Level::Smooth, false)]);
    assert_eq!(step_risky(&laid.bars, Some(2), true), Some(2), "the fine one is passed over");
}

#[test]
fn a_crate_track_the_build_placed_is_drawn_as_mine() {
    let mut doc = set(4, night());
    doc.crate_tracks = vec![CrateEntry { track: 1, anchor: None }];
    let laid = laid(&doc, Zoom::Night, 1600.0);
    assert_eq!(laid.blocks.iter().map(|b| b.mine).collect::<Vec<_>>(), [true, true, false, true]);
}

// timeline.rs, replacing an_unplayable_block_is_drawn_apart
#[test]
fn a_block_is_drawn_as_mine_or_stellys_and_unplayable_apart() {
    assert_eq!(block_class(true, false, false), "prep-block");
    assert_eq!(block_class(true, false, true), "prep-block mine");
    assert_eq!(block_class(false, true, true), "prep-block mine unknown unplayable");
    assert_eq!(block_class(true, true, false), "prep-block unplayable");
}
```
  In `mod.rs` `the_header_sums_the_night_up`, add a fourth risky bar with `fine: true` and keep `"2 risky"`. Add `fine: false` to every other `Bar { .. }` literal (`layout.rs`, `editor.rs`, `mod.rs` tests). `block_height_follows_energy_and_mine_is_solid` asserts `two.mine && !one.mine` instead of opacity.
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::layout prep::timeline`. Expect a compile failure.
- [ ] **Step 3: implement.**
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib` and `env -u CARGO_TARGET_DIR cargo check -p stelly`.
- [ ] **Step 5: commit** `git add app/src/ui/prep/layout.rs app/src/ui/prep/timeline.rs app/src/ui/prep/mod.rs app/src/ui/prep/editor.rs app/assets/style.css` with message: "The night draws the person's tracks in the accent and Stelly's picks plain, hatches every track that can't play, steps over transitions called fine, and a curve handle let go only saves the curve".

### Task 11: App — My tracks

**Files:** Modify `app/src/ui/prep/crate_panel.rs` (component renamed `MyTracks`), `app/src/ui/prep/mod.rs` (call site), `app/assets/style.css`. Test: `crate_panel.rs`.

**Interfaces**
- Consumes: `SetDoc::is_mine`, `pin_minute`, `starts`.
- Produces:
  - `#[derive(Clone, Debug, PartialEq)] pub struct MyTrack { pub track: i64, pub at: Option<u32>, pub in_crate: bool }`
  - `pub fn my_tracks(doc: &SetDoc, starts: &[f64]) -> Vec<MyTrack>`. Crate entries come first, in crate order (`at = anchor`). Then come rows not in the crate with `!open || mine`, in row order, with `at = Some(round(start/60))`.
  - `pub fn anywhere_edits(doc: &SetDoc, track: i64) -> Vec<SetEdit>`. In the crate: `[CratePin { anchor: None }]`. Otherwise: `[CrateAdd { anchor: None }, Lock { open: true }]`.
  - `pub fn at_edit(doc: &SetDoc, track: i64, minute: u32) -> SetEdit`. In the crate: `CratePin { anchor: Some(minute) }`. Otherwise: `Move { to_minute: minute }`; the caller sends a `Move` through `edit_then_draft`.
  - `pub fn row_words(doc: &SetDoc, minute: u32) -> String` gives "at ~HH:MM".
  - `where_words` new vocabulary:

| `Where` | Words |
|---|---|
| `Pinned { used: true }` | "at 23:04" |
| `Pinned { used: false }` | "at 00:30 · not in the set" |
| `Plays` | "anywhere · plays 23:08" |
| `Fits` | "anywhere · fits ~23:08" |
| `NotWeighed` | "anywhere · not in the set" |
| other variants | unchanged |

  - `#[component] pub(super) fn MyTracks(doc: SetDoc, starts: Vec<f64>, titles: HashMap<i64, TrackMeta>) -> Element`:
    - heading "My tracks";
    - search with "add" (`CrateAdd` anywhere);
    - a `segmented` anywhere | at switch per row, where at opens the time input;
    - × sends `CrateRemove` (crate) or `Remove` (row, titled "take it out of the set");
    - a checkbox "Only my tracks (no Stelly's picks)" sends `CrateOnly { on }`.

- [ ] **Step 1: write the failing tests**
```rust
#[test]
fn my_tracks_are_the_crate_and_the_rows_kept_by_hand() {
    let doc = doc(); // rows 1 (locked, not in the crate), 2 at 4, 3; crate 2@4, 3, 7, 8, 9@90
    assert_eq!(my_tracks(&doc, &starts(&doc)), vec![
        MyTrack { track: 2, at: Some(4), in_crate: true },
        MyTrack { track: 3, at: None, in_crate: true },
        MyTrack { track: 7, at: None, in_crate: true },
        MyTrack { track: 8, at: None, in_crate: true },
        MyTrack { track: 9, at: Some(90), in_crate: true },
        MyTrack { track: 1, at: Some(0), in_crate: false },
    ]);
    assert_eq!(row_words(&doc, 8), "at ~23:08");
}

#[test]
fn a_track_of_mine_is_let_go_anywhere_without_leaving_the_set() {
    let mut doc = doc();
    assert_eq!(anywhere_edits(&doc, 2), vec![SetEdit::CratePin { track: 2, anchor: None }]);
    assert_eq!(at_edit(&doc, 1, 30), SetEdit::Move { track: 1, to_minute: 30 });
    assert_eq!(at_edit(&doc, 3, 30), SetEdit::CratePin { track: 3, anchor: Some(30) });
    let edits = anywhere_edits(&doc, 1);
    assert_eq!(edits, vec![SetEdit::CrateAdd { track: 1, anchor: None }, SetEdit::Lock { track: 1, open: true }]);
    for edit in edits { doc.apply(edit).unwrap(); }
    assert_eq!(my_tracks(&doc, &starts(&doc)).last(), Some(&MyTrack { track: 1, at: None, in_crate: true }));
    assert_eq!(doc.tracks[0].id, 1, "still in the set");
}
```
  Update `a_crate_entry_says_where_it_fits_or_that_it_doesnt` to the new words: "at 23:04", "anywhere · plays 23:08", "at 00:30 · not in the set", "anywhere · fits ~23:08", "anywhere · fits ~23:12", "anywhere · not in the set".
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::crate_panel`. Expect a failure.
- [ ] **Step 3: implement.** The "anywhere" switch sends `prepping.edits(anywhere_edits(..))`, which is one undo step.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib` and `env -u CARGO_TARGET_DIR cargo check -p stelly`.
- [ ] **Step 5: commit** `git add app/src/ui/prep/crate_panel.rs app/src/ui/prep/mod.rs app/assets/style.css` with message: "The crate is My tracks: each the person's track plays anywhere or at about a time, switched in one click, with Only my tracks as a plain option under them".

### Task 12: App — Brief: the slot, the energy, My tracks

**Files:** Create `app/src/ui/prep/brief.rs`. Modify `app/src/ui/prep/mod.rs` (`Prep` shows `BriefStep` for `Step::Brief`), `app/src/ui/sets.rs` (`DayField` becomes `pub(super)`), `app/assets/style.css`. Test: `brief.rs`.

**Interfaces**
- Consumes: `sets::outside_the_slot`, `sets::slot_from_form`, `SlotForm`, `SHAPES`, `shape_words`, `layout::shape_of`, `MyTracks`, `Timeline { shaping: true }`.
- Produces:
  - `pub fn slot_fields(slot: &Slot) -> (String, String, String)`: (date or "", "HH:MM", "HH:MM").
  - `pub fn slot_warning(doc: &SetDoc, slot: &Slot, titles: &HashMap<i64, TrackMeta>) -> Option<String>`. Tracks are listed by minute as `«Title» at HH:MM` (no title gives `track {id}`), joined by ", ".
    - One track: "1 of your tracks falls outside it: … — it stays, and Check lists it".
    - n tracks: "{n} of your tracks fall outside it: … — they stay, and Check lists them".
  - `pub fn preset_edit(shape: Shape) -> SetEdit`. It is `SetEdit::Curve { curve: Some(Curve::preset(shape)) }`.
  - `#[component] pub(super) fn BriefStep(doc: SetDoc) -> Element`:
    - Slot: with a slot, the fields prefilled. "Change slot" shows `slot_warning`, then "change anyway" / "never mind", and sends `SetEdit::Slot`. With none, today's `SlotForm` sends `slot_edits`.
    - Energy: preset chips (active = `shape_of`) and a `Timeline` with `shaping: true`. The hint reads "Changing the energy only saves it: Rebuild in Build to follow it."
    - `MyTracks`.

- [ ] **Step 1: write the failing tests**
```rust
#[test]
fn shortening_the_slot_warns_about_tracks_set_at_a_time_outside() {
    let mut doc = super::tests::set(); // 23:00–02:00 on 2026-12-19
    doc.crate_tracks = vec![CrateEntry { track: 7, anchor: Some(150) }, CrateEntry { track: 8, anchor: Some(30) }];
    let shorter = Slot { end: 0, ..doc.slot.clone().unwrap() };
    let titles = HashMap::from([(7, TrackMeta { track_id: 7, title: "Late One".into(), ..TrackMeta::default() })]);
    assert_eq!(slot_warning(&doc, &shorter, &titles).as_deref(),
        Some("1 of your tracks falls outside it: «Late One» at 01:30 — it stays, and Check lists it"));
    doc.crate_tracks.push(CrateEntry { track: 9, anchor: Some(100) });
    assert_eq!(slot_warning(&doc, &shorter, &titles).as_deref(),
        Some("2 of your tracks fall outside it: track 9 at 00:40, «Late One» at 01:30 — they stay, and Check lists them"));
    assert_eq!(slot_warning(&doc, doc.slot.as_ref().unwrap(), &titles), None);
    assert_eq!(slot_fields(&shorter), ("2026-12-19".to_string(), "23:00".to_string(), "00:00".to_string()));
}

#[tokio::test]
async fn an_energy_preset_only_saves_the_curve() {
    let store = super::tests::Fake::new(super::tests::set());
    let (doc, said) = edit_with_undo(&store, &mut PrepUndo::default(), &super::tests::set(), vec![preset_edit(Shape::Closing)]).await;
    assert_eq!((doc.curve, said), (Some(Curve::preset(Shape::Closing)), None));
    assert_eq!(*store.asked.borrow(), ["edit at 5"], "no build");
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::brief`. Expect a compile failure.
- [ ] **Step 3: implement.** The CSS `.brief` is a two-column grid on wide screens and one column inside the 900 px block.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib` and `env -u CARGO_TARGET_DIR cargo check -p stelly`.
- [ ] **Step 5: commit** `git add app/src/ui/prep/brief.rs app/src/ui/prep/mod.rs app/src/ui/sets.rs app/assets/style.css` with message: "Brief holds the set's slot, which can be changed with a word about tracks it would leave outside, its energy, which only saves, and My tracks".

### Task 13: App — Build: Build/Rebuild, what changed, no shape dropdown

**Files:** Create `app/src/ui/prep/build.rs`. Modify `app/src/ui/prep/mod.rs` (`Prepping.built`, `Prepping::draft` / `edit_then_draft` / `follow` record it; `Prep` shows `BuildStep`; the shape `select` is removed), `app/assets/style.css`. Test: `build.rs`.

**Interfaces**
- Produces:
  - `#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub struct Changed { pub kept: usize, pub picked: usize, pub dropped: usize }`
  - `pub fn what_changed(before: &SetDoc, after: &SetDoc) -> Changed`. `kept` is rows of `after` in `before`; `picked` is rows of `after` not in `before`; `dropped` is rows of `before` not in `after`.
  - `pub fn changed_words(changed: &Changed) -> String`. Gives "{k} kept · {p} new picks · {d} taken out", zero parts left out; all zero gives "nothing changed".
  - `pub fn build_label(doc: &SetDoc) -> &'static str`. Gives "Build the night" with no tracks, else "Rebuild".
  - `pub fn curve_changed(doc: &SetDoc) -> bool`. True when `doc.built_curve.is_some() && doc.built_curve != doc.curve`.
  - `#[derive(Clone, Debug, PartialEq)] pub struct Built { pub id: i64, pub revision: u64, pub changed: Changed }`
  - `Prepping` gains `pub built: Signal<Option<build::Built>>`. It is set only when `follow_draft` returned `Some(drafted)`, against the doc before the draft or the edit.
  - `#[component] pub(super) fn BuildStep(doc: SetDoc) -> Element`. It shows:
    - the button `build_label` (disabled without `draftable`, title "give the set a slot in Brief to build it"), with "building N%" and "cancel" while running;
    - the muted hint "curve changed since the last build" when `curve_changed`;
    - the what-changed card (`changed_words` + "undo", calling `prepping.undo()`) while `built.id == doc.id && built.revision == doc.revision`;
    - the `Timeline` (`shaping: false`), with `MyTracks` aside so blocks can be dragged onto the night.

- [ ] **Step 1: write the failing tests**
```rust
fn rows(ids: &[i64]) -> Vec<SetTrack> { ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect() }

#[test]
fn what_a_build_changed_is_counted() {
    let before = SetDoc { tracks: rows(&[1, 2, 3, 4]), ..super::tests::set() };
    let after = SetDoc { tracks: rows(&[1, 5, 3, 6, 7]), ..super::tests::set() };
    let changed = what_changed(&before, &after);
    assert_eq!(changed, Changed { kept: 2, picked: 3, dropped: 2 });
    assert_eq!(changed_words(&changed), "2 kept · 3 new picks · 2 taken out");
    assert_eq!(changed_words(&what_changed(&super::tests::set(), &after)), "5 new picks");
    assert_eq!(changed_words(&what_changed(&after, &after)), "5 kept");
    assert_eq!(changed_words(&Changed::default()), "nothing changed");
}

#[test]
fn rebuild_says_when_the_curve_changed_since() {
    let mut doc = super::tests::set();
    assert_eq!(build_label(&doc), "Build the night");
    doc.tracks = rows(&[1, 2]);
    assert_eq!(build_label(&doc), "Rebuild");
    assert!(!curve_changed(&doc), "never built: nothing to compare");
    doc.built_curve = doc.curve.clone();
    assert!(!curve_changed(&doc));
    doc.built_curve = Some(Curve::preset(Shape::Steady));
    assert!(curve_changed(&doc));
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::build`. Expect a compile failure.
- [ ] **Step 3: implement.** Remove the `select.prep-shape` block and the "crate only" chip from the header (now in My tracks). `SHAPES`/`shape_words` stay, since Brief and `sets.rs` use them.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib` and `env -u CARGO_TARGET_DIR cargo check -p stelly`.
- [ ] **Step 5: commit** `git add app/src/ui/prep/build.rs app/src/ui/prep/mod.rs app/assets/style.css` with message: "Build builds or rebuilds the night, says when the curve changed since the last build, and what the last build kept, picked and took out, with undo".

### Task 14: App — Check: To check, fine as is, make it mine

**Files:** Create `app/src/ui/prep/check.rs`. Modify `app/src/ui/prep/editor.rs` (`Editor`, `BlockCard`), `app/src/ui/prep/mod.rs` (`Prep` shows `CheckStep`; the unplayable line moves into To check), `app/assets/style.css`. Test: `editor.rs`, `check.rs`.

**Interfaces**
- Consumes: `steps::{to_check, ToCheck}`, `layout::{focus_on, step_risky}`, `SetDoc::{is_mine, is_fine}`.
- Produces in `editor.rs`:
  - `pub fn make_mine(doc: &SetDoc, track: i64) -> Vec<SetEdit>`. It is `Move { track, to_minute: round(start/60) }`, then `Way` edits putting back the ways into and out of the track that the move drops. It is empty when the track is already mine or not in the set.
  - `pub fn fine_edit(doc: &SetDoc, bar: &Bar) -> Option<SetEdit>`. It is `Some(Fine { from, to, fine: !doc.is_fine(from, to) })` only when `bar.level == Level::Risky`.
  - In `Editor`, the open/locked chip is replaced by a "fine as is" chip (active when fine; shown when `fine_edit` is `Some`) and a "make it mine" chip when `!doc.is_mine(to)`.
  - `BlockCard`: prop `open: bool` becomes `mine: bool`; the lock chip becomes "make it mine" (sent with `prepping.edits(make_mine(..))`) when not mine, else the label "yours".
- Produces in `check.rs`:
  - `pub fn to_check_words(item: &ToCheck, doc: &SetDoc, titles: &HashMap<i64, TrackMeta>) -> String`:
    - Risky: "«A» → «B» · risky"
    - CantPlay: "«A» {why.words()}"
    - Outside: "«A» at HH:MM is outside the slot"
    - With no title, `track {id}`.
  - `#[component] pub(super) fn CheckStep(doc: SetDoc) -> Element`:
    - the risky ‹ n › stepper (as today), the `Timeline` (`shaping: false`) and the editor/card;
    - aside, "To check" lists `to_check(doc, summary)`. Clicking an item goes to the transition (Risky), `focus_on` (CantPlay) or `STEP = Brief` (Outside).
    - An empty list reads "Nothing left to check." Each `li.to-check-item` has a `div.to-check-fix` slot, empty in slice 1 (for slice 3).

- [ ] **Step 1: write the failing tests**
```rust
// editor.rs
#[test]
fn making_a_pick_mine_keeps_it_where_it_plays_and_how_it_mixes() {
    let doc = three();
    let start = (stelly_core::sets::starts(&doc)[1] / 60.0).round() as u32;
    let edits = make_mine(&doc, 2);
    assert_eq!(edits[0], SetEdit::Move { track: 2, to_minute: start });
    let mut mine = doc.clone();
    for edit in edits { mine.apply(edit).unwrap(); }
    assert_eq!(mine.plan.ways, doc.plan.ways, "the ways in and out are put back, blend and all");
    assert!(mine.is_mine(2));
    assert_eq!(mine.crate_tracks, vec![stelly_core::sets::CrateEntry { track: 2, anchor: Some(start) }]);
    assert!(make_mine(&mine, 2).is_empty(), "mine already");
    assert!(make_mine(&doc, 9).is_empty(), "not in the set");
}

#[test]
fn a_risky_transition_can_be_called_fine_and_back() {
    use stelly_core::mixing::Level;
    let mut doc = three();
    doc.plan.ways[1].score = 0.2;
    let bar = |level| Bar { from: 2, to: 3, x: 0.0, level, why: None, seam: false, fine: false };
    assert_eq!(fine_edit(&doc, &bar(Level::Smooth)), None);
    let edit = fine_edit(&doc, &bar(Level::Risky)).unwrap();
    assert_eq!(edit, SetEdit::Fine { from: 2, to: 3, fine: true });
    doc.apply(edit).unwrap();
    assert_eq!(fine_edit(&doc, &bar(Level::Risky)), Some(SetEdit::Fine { from: 2, to: 3, fine: false }));
}

// check.rs
#[test]
fn each_thing_to_check_says_what_it_is() {
    let doc = super::tests::set();
    let titles = HashMap::from([(1, TrackMeta { track_id: 1, title: "Intro".into(), ..TrackMeta::default() }),
                                (2, TrackMeta { track_id: 2, title: "Tune".into(), ..TrackMeta::default() })]);
    assert_eq!(to_check_words(&ToCheck::Risky { from: 1, to: 2 }, &doc, &titles), "«Intro» → «Tune» · risky");
    assert_eq!(to_check_words(&ToCheck::CantPlay(Unplayable { track: 2, why: Unavailable::Gone }), &doc, &titles), "«Tune» is no longer available");
    assert_eq!(to_check_words(&ToCheck::Outside { track: 9, minute: 150 }, &doc, &titles), "track 9 at 01:30 is outside the slot");
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::editor prep::check`. Expect a compile failure.
- [ ] **Step 3: implement.**
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib` and `env -u CARGO_TARGET_DIR cargo check -p stelly`.
- [ ] **Step 5: commit** `git add app/src/ui/prep/check.rs app/src/ui/prep/editor.rs app/src/ui/prep/mod.rs app/assets/style.css` with message: "Check lists what is left, risky transitions, tracks that can't play and times outside the slot, and a risky transition can be called fine as is, and a Stelly's pick made the person's where it plays".

### Task 15: App — Ready, and the checklist row on every step

**Files:** Create `app/src/ui/prep/checks.rs`, `app/src/ui/prep/ready.rs`. Modify `app/src/ui/prep/mod.rs` (the header row on every step becomes name · `ChecklistRow` · undo · zoom (Build/Check); `Prep` shows `ReadyStep`; `Night` is removed now that every step has its view), `app/assets/style.css`. Test: `checks.rs`.

**Interfaces**
- Consumes: `checklist::{checklist, all_done, Check, Item, Mark}`, `sets::{start_noted, asks_first, ReplaceAsk, Note}`, `dj_export::DjExport`.
- Produces in `checks.rs`:
  - `pub fn mark_class(mark: Mark) -> &'static str`: "done" / "todo" / "waiting" / "na".
  - `pub fn item_step(item: &Item, summary: &SetSummary) -> Option<Step>`:
    - Fits goes to Brief when `slot` is `None` or there are no tracks, else Build.
    - Risky and CantPlay go to Check.
    - Rendered and Offline give `None`.
  - `#[component] pub fn Dots(summary: SetSummary) -> Element`. One `span.check-dot.{mark_class}` per item, titled with its words.
  - `#[component] pub(super) fn ChecklistRow(summary: Option<SetSummary>) -> Element`. Each item's words are a button to `item_step`; with no summary it reads "checking…".
- Produces in `ready.rs`: `#[component] pub(super) fn ReadyStep(doc: SetDoc) -> Element`:
  - the expanded checklist, one line per item with its mark and words, and the "go there" link from `item_step`;
  - a heading "Ready to play" only when `all_done`;
  - the big "Start this set" (`live-btn primary`), as `StartHere` does: `asks_first`, then `ReplaceAsk`, then `start_noted`;
  - `DjExport { id: doc.id }`.

- [ ] **Step 1: write the failing test**
```rust
#[test]
fn each_check_goes_where_it_is_fixed() {
    let summary = SetSummary { tracks: 3, slot: Some(Slot::default()), short_by: Some(10), risky: 1, render: Some(1.0), ..SetSummary::default() };
    let list = checklist(&summary);
    assert_eq!(list.iter().map(|item| item_step(item, &summary)).collect::<Vec<_>>(),
        vec![Some(Step::Build), Some(Step::Check), Some(Step::Check), None, None]);
    let unslotted = SetSummary { slot: None, ..summary.clone() };
    assert_eq!(item_step(&checklist(&unslotted)[0], &unslotted), Some(Step::Brief));
    assert_eq!(list.iter().map(|item| mark_class(item.mark)).collect::<Vec<_>>(), ["todo", "todo", "done", "done", "na"]);
}
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib prep::checks`. Expect a compile failure.
- [ ] **Step 3: implement.** CSS:
  - `.check-dot { width: 8px; height: 8px; border-radius: 50%; display: inline-block; }`
  - `.check-dot.done { background: var(--path-a); }`
  - `.check-dot.todo { background: var(--danger); }`
  - `.check-dot.waiting { background: #e0af68; }`
  - `.check-dot.na { background: var(--row-hover); }`
  - Inside the 900 px block, `.checklist-row` wraps onto its own line.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib` and `env -u CARGO_TARGET_DIR cargo check -p stelly`.
- [ ] **Step 5: commit** `git add app/src/ui/prep/checks.rs app/src/ui/prep/ready.rs app/src/ui/prep/mod.rs app/assets/style.css` with message: "Every step shows the set's checklist, each item a link to where it is fixed, and Ready shows it in full with Start this set and the export".

### Task 16: App — the sets list and Live read the same checklist

**Files:** Modify `app/src/ui/sets.rs` (`start_label`, `SetRow`), `app/src/ui/live.rs` (`StartHere`), `app/assets/style.css`. Test: `app/src/ui/sets.rs`.

**Interfaces**
- Consumes: `checklist::{ready_to_start, live_warnings}`, `prep::checks::Dots`, `prep::summary_of`.
- Produces:
  - `start_label(s, named)` keeps its signature. The base word comes from today's branches, with "ready" only when `ready_to_start(s)`; then `live_warnings(s)` follow, joined " · ".
  - `SetRow`:
    - `span.title` name, the slot (`slot_words`), `Dots { summary }` and the `failure_line` when present;
    - buttons "Open" (`open_in_prep`) and "Start" (as today, with `ReplaceAsk`);
    - a "⋯" chip toggling `div.set-more`, which holds rename, duplicate, delete and `DjExport { id }` inline.
    - The `summary_words` line becomes the row's `title` tooltip.
  - `StartHere` reads `summary_of(id)` instead of the whole list, and `ready = ready_to_start(&set)`.

- [ ] **Step 1: write the failing test.** Extend `live_says_how_ready_a_set_is`:
```rust
assert_eq!(start_label(&SetSummary { short_by: Some(12), risky: 2, ..set.clone() }, None), "ready · 2 risky · 12 min short");
assert_eq!(start_label(&SetSummary { over_by: Some(40), ..set.clone() }, None), "ready · 40 min over");
assert_eq!(start_label(&SetSummary { render: None, short_by: Some(12), ..set.clone() }, None), "not rendered ahead · 12 min short");
assert_eq!(start_label(&SetSummary { accepted: 3, ..set.clone() }, None), "ready", "fine as is is no warning");
```
- [ ] **Step 2: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib live_says_how_ready_a_set_is`. Expect a failure.
- [ ] **Step 3: implement.** CSS: `.set-item .row` holds the name, slot and dots on one line, and wraps on a phone. `.set-more` is an `actions` row.
- [ ] **Step 4: run** `env -u CARGO_TARGET_DIR cargo test -p stelly --lib`, `env -u CARGO_TARGET_DIR cargo check -p stelly` and `env -u CARGO_TARGET_DIR cargo test -p stelly-core -p stelly-server`.
- [ ] **Step 5: commit** `git add app/src/ui/sets.rs app/src/ui/live.rs app/assets/style.css` with message: "The sets list shows each set's checklist as dots with Open and Start, the rest under ⋯, and Live calls a set ready by the same rule, its risk and fit said beside it".

---

## Self-review

**Covered in slice 1:**
- Steps bar with ✓ rules and landing (Task 9).
- Checklist in core from `SetSummary` alone (Task 4), used by the Prep row (Task 15), the sets-list dots (Tasks 15–16) and Live (Task 16).
- `SetSummary` fields `over_by` / `unplayables` / `accepted`, and `GET /api/sets/{id}/summary` (Tasks 4–6).
- Fit refreshed after every save, and `doesnt_fit` tidied (Tasks 3, 6).
- "Fine as is", excluded from risky everywhere: server `risky_of`, layout bars, stepper, checklist and To check (Tasks 1, 6, 10, 14).
- `Place.stellys`. It was cheap: 5 literal sites, done in Task 2.
- Undo set to 100 (Task 8); Brief (Tasks 11–12), Build (Task 13), Check (Task 14), Ready (Task 15), and the sets-list rows with ⋯ (Task 16).

**Deferred:**
- Slice 2: the set player, transitions-only listening, playhead, `SetDoc.notes` / `SetEdit::Note`, `GET /api/sets/{id}/renders`.
- Slice 3: `POST /api/sets/{id}/fixes`, suggested fix strip, Hear it, Fix all, the grouped "undo all fixes" (spec call 11's second half), and using `stellys: true`. Check leaves an empty `div.to-check-fix` slot for it.
- Slice 4: download the mix, listen again, the evening-before re-check and notification.
- The offline copy stays "not available yet" until part 3.

**Contradictions found, and how the plan resolves them:**
1. **What the checklist is computed from.** The slice-1 text says "from `SetDoc` + `SetSummary`"; call 6 says "from `SetSummary` alone". The plan follows call 6. Only To check and step ✓ also read the doc, because anchors outside the slot exist only there.
2. **What counts as the user's tracks.** The slice-1 text calls them "crate tracks and locked rows"; call 1 adds `mine` rows. The plan follows call 1 via `SetDoc::is_mine`, used for timeline colour, My tracks and "make it mine".
3. **What "over" means.** The spec says "over by N" from `starts()`, but a build always runs one track past the end by design (`the_draft_ends_at_the_first_transition_after_the_end`). Counting that as over would mean Ready never goes green. So "over" means more than the last track starting past the end, by `OVER_AFTER` (60 s).
4. **Make it mine drops the ways.** "Make it mine = `Move` to its current minute" (call 1), but `Move` drops the ways in and out, which would make two risky cuts. The plan's `make_mine` adds `Way` edits that restore them, in the same undo step, and does not redraft.
5. **Curve handles on Build.** "Changing the curve on Brief only saves it" (call 9), while handles today redraft from the timeline. The plan shows handles only on Brief, so there is one curve behaviour. The Build timeline draws the curve read-only. Block drags still redraft, as call 9 asks.
6. **Which track is `unplayable`.** Today `unplayable` derives from the first failure only. Call 7 makes it "first of `unplayables`", so a timeout first and a Gone second now names the Gone track. `render_failed` still words the first failure, so old apps read as before.
7. **New `SetDoc` fields under old apps.** `fine` and `built_curve` are additive. An old app's undo (`Replace` with its own copy of the doc) clears them. That is acceptable under "additive only", and an old app can't show them anyway. A new app sending `SetEdit::Fine` to an old server gets a 422, so the app should only meet servers of its own version.
8. **When `short_by` is right.** `SetDoc.short_by` was set only by a build. `write()` now sets it from `fit` on every save, so the old app's header stays right. The drafter's own `short_by` uses the same formula, so the numbers agree.

### Critical Files for Implementation
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/core/src/sets.rs
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/core/src/checklist.rs (new) and /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/core/src/api.rs
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/server/src/mixes.rs (with /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/server/src/set_renders.rs)
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/app/src/ui/prep/mod.rs (with the new steps.rs, brief.rs, build.rs, check.rs, checks.rs, ready.rs beside it)
- /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/app/src/ui/dj.rs and /home/sasha/Documents/repos/stelly/.claude/worktrees/queue/app/src/ui/sets.rs