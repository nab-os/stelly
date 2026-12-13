# Planning Ahead Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make planning a set ahead in the DJ view quick and trustworthy: auto-advance, plan marks and "keep as planned", onward counts, a time axis, rehearse, fill between pins anywhere, a crate, and render ahead.

**Architecture:** Mostly app-side over what the session and previews already know. Three server-side additions: `Op::Fill` (core), `Session::crate_tracks` and `Session::plan_until` (core, honoured by the mixer), and `/api/mix/onward` (server).

**Tech Stack:** Rust 2021; Stelly workspace `core` (stelly-core), `server` (axum), `app` (Dioxus). No stelly-mix change.

**Spec:** `docs/superpowers/specs/2026-12-13-planning-ahead-design.md` — its "Calls" section is binding.

## Global Constraints

- Branch `dj-controls` in worktree `/home/sasha/Documents/repos/stelly/.claude/worktrees/queue`. Never push.
- Commits: one line, no trailers, the repo's prose voice; the plan's message verbatim.
- New session fields: after `queue`, `#[serde(default)]`, skipped when empty; new ops readable by older/newer builds per the existing patterns.
- Every edit the listener makes goes through `player::commit_undoable` (`Op::Edit`); new undoable ops join the `Op::undo_could_make` allow-list.
- Never change heard audio (`MixSegment::open_from` / `Session::refuses` rules).
- Limits: crate at most 50 tracks; onward counts ways scoring ≥ 0.35 (`MIN_TRANSITION`) within the stretch limit; rehearse plays the next N transitions where N = the timeline's shown count.
- Tests: `cargo test -p stelly-core -p stelly-server`, `cargo test -p stelly --lib`, `cargo check -p stelly`.

## Review Focus

1. **A fill whose rows changed meanwhile** (another device dropped one between the pins) — refused with "the queue has changed since", nothing changed. Test in Task 1.
2. **Undo of a cross-segment fill after the first new track is already playing** — refused as changing what is heard. Test in Task 1.
3. **Auto-advance when every following gap is planned** — the chooser closes rather than looping back. Test in Task 6.
4. **A crate track that gets queued, played, or is already in the crate** — it leaves / is not added twice. Test in Task 2.
5. **`plan_until` naming a track that left the queue** — cleared, the mixer falls back to ten minutes. Test in Task 3.

---

### Task 1: Core — `Op::Fill`

**Files:** Modify `core/src/session.rs`. Test: same file.

**Interfaces — Produces:** `Op::Fill { from: usize, to: usize, tracks: Vec<RemoteTrack>, kind: Option<GroupKind> }`: replaces the rows strictly between rows `from` and `to` (both still to come or `from` the playing row; `to > from`) with `tracks`; `kind: Some(k)` makes them one new group of `k` placed between, `None` makes them plain rows joining the segment of row `from`. Addresses rows (stale-checked). Refused (no change) if `to <= from`, `to` out of range, `from < index`, or any replaced row is heard (`refuses` rules: the playing row, and `index+1` while mixing out). On the `undo_could_make` allow-list. Picks/pins of tracks removed are forgotten as elsewhere.

- [ ] Step 1: tests `a_fill_puts_a_mix_in_place_of_the_rows_between` (queue [1,2,3,4,5], index 0, Fill{from:1,to:4,tracks:[7,8],kind:Some(Mix(..))} → [1,2,7,8,5], 7 and 8 one Mix group, 2 and 5 kept), `a_fill_with_no_kind_joins_the_segment_before`, `a_fill_on_a_stale_queue_is_refused` (Review Focus 1), `a_fill_over_a_row_being_heard_is_refused` (Review Focus 2: from = index, the run mixing into index+1), `an_edit_of_a_fill_is_kept_to_undo` (Op::Edit{Fill} pushes its undo; Op::Edit allow-list includes Fill).
- [ ] Step 2: run `cargo test -p stelly-core fill` — fails to compile.
- [ ] Step 3: implement in `Session::apply` beside `Section`/`Place`, reusing their grouping helpers.
- [ ] Step 4: `cargo test -p stelly-core -p stelly-server` passes.
- [ ] Step 5: commit "A planned mix can go in place of the rows between any two, whatever segments they were in".

### Task 2: Core — the crate, and many picks at once

**Files:** Modify `core/src/session.rs`. Test: same file.

**Interfaces — Produces:** `Session::crate_tracks: Vec<RemoteTrack>` (after `queue`, serde default, skipped when empty, at most `CRATE_KEPT = 50`, oldest dropped); `Op::Crate { track: RemoteTrack }` (adds, no duplicate by id; a track already queued still-to-come is not added), `Op::Uncrate { track_id: i64 }`. A track leaves the crate when it is put in the queue as a row still to come or played. Neither op `addresses_rows`; both count as `edits()` (clear `undone`); not on the undo allow-list.

Also `Op::Picks { picks: Vec<Pick> }` (sets each as `Op::Pick` would) and `Op::Unpicks { pairs: Vec<(i64, i64)> }`, both on the `undo_could_make` allow-list, so keeping many gaps as planned is one undoable edit whose inverse is one `Unpicks` (or `Picks` of the previous picks).

- [ ] Step 1: tests `many_picks_at_once_are_one_edit_and_one_undo`, `the_crate_keeps_fifty_and_no_twice`, `a_crate_track_leaves_once_queued_or_played` (Review Focus 4), `uncrate_removes_it`, `a_session_without_a_crate_reads`.
- [ ] Step 2: run, fails. Step 3: implement (leaving on queue change where `forget_unqueued` runs). Step 4: core+server tests pass.
- [ ] Step 5: commit "The session keeps a crate of tracks to play at some point, which they leave once queued".

### Task 3: Core + server — render ahead to a planned track

**Files:** Modify `core/src/session.rs`, `core/src/mixing.rs` (`lay_out`), `server/src/mixer.rs` (re-lay on change). Tests: same files.

**Interfaces — Produces:** `Session::plan_until: Option<i64>` (track id), `Op::PlanUntil { track: Option<i64> }` (edits; not undoable). Cleared by the session when that track is played past or leaves the queue. `lay_out` lays out to the further of `HORIZON` and the end of the row holding `plan_until`. The mixer re-lays when `plan_until` changes (add it to `Laid`).

- [ ] Step 1: tests `lay_out_reaches_the_planned_track_past_the_horizon`, `plan_until_is_cleared_once_played_past_or_gone` (Review Focus 5), mixer `the_mixer_lays_out_again_when_the_plan_reaches_further`.
- [ ] Step 2–4: run (fail), implement, core+server tests pass.
- [ ] Step 5: commit "The mixed queue is laid out and rendered as far as the last planned track when asked, not only ten minutes ahead".

### Task 4: Server — onward counts

**Files:** Modify `server/src/bridges.rs`, `server/src/routes.rs`, `core/src/api.rs`, `app/src/backend/remote.rs`. Tests: `server/src/bridges.rs`.

**Interfaces — Produces:** `POST /api/mix/onward` body `MixOnwardRequest { tracks: Vec<i64>, tempo: Option<f64> }` (at most 50 tracks, else 400) → `Vec<MixOnward { track_id: i64, ways: Option<u32> }>` (`None` = not analysed). `ways` = number of distinct tracks reachable by a way scoring ≥ `stelly_mix::set::MIN_TRANSITION` within `STRETCH` at `tempo` (or the track's own). `pub fn onward(mix: &Mix, scale: SoundScale, ids: &[i64], tempo: Option<f64>) -> Vec<MixOnward>`. Client `mix_onward(tracks, tempo) -> Result<Vec<MixOnward>>`.

- [ ] Step 1: tests `onward_counts_the_good_ways_out` (synthetic library; equals the count of `transitions::from` results ≥ 0.35), `an_unanalysed_track_has_no_count`, `too_many_tracks_is_a_bad_request`.
- [ ] Step 2–4: run (fail), implement (rayon over ids, as `between` does), server tests + `cargo check -p stelly`.
- [ ] Step 5: commit "The server counts the good ways out of each of a few tracks".

### Task 5: App — fill between pins anywhere

**Files:** Modify `app/src/ui/mix_edit.rs` (`fill_ask`, `fill_plan`, `fill_offer`, `fill_between`), `app/src/ui/player.rs` (a `fill_rows` commit via `commit_undoable`), `app/src/ui/mix_edit.rs` `undo_of` (inverse of Fill: `Op::Fill` back with the old tracks, `kind: None`, label "fill to <title> — the old rows come back ungrouped").

**Interfaces — Consumes:** `Op::Fill` (Task 1). **Produces:** `fill_offer` true for any pinned row (or the playing row) with a later pin, whatever segments lie between; within one mix segment keeps today's path (Section of that mix); otherwise renders the planned mix and sends `Op::Fill { from, to, tracks, kind: Some(Mix(segment)) }`.

- [ ] Step 1: tests `fill_is_offered_across_segments`, `a_fill_across_segments_asks_for_a_fill_op` (pure decision: which op), `undoing_a_fill_across_segments_brings_the_rows_back_ungrouped`.
- [ ] Step 2–4: run (fail), implement, app tests + check.
- [ ] Step 5: commit "Fill between works across segments and in a mixed queue".

### Task 6: App — plan marks, keep as planned, auto-advance

**Files:** Modify `app/src/ui/dj.rs`, `app/src/ui/dj_ways.rs`, `app/assets/style.css`.

**Interfaces — Produces:** `pub enum Planned { Yours, Mix, Pinned, Server, None }` and `pub fn planned(session: &Session, row: usize) -> Planned` (Yours = a pick for the gap, or a way changed in a mix by the listener — treat a mix segment's ways as `Mix` unless the gap has a pick; Pinned = the gap lies between two pinned rows; Server = mixed-queue gap without a pick); a mark on each gap. `pub fn keep_op(session: &Session, end: usize) -> Option<Op>` = one `Op::Picks` (Task 2) of the current way for every `Server` gap from the playing row to `end`, `None` when there is none; sent through `commit_undoable` with label "keep the next N as planned" (inverse from `undo_of`, extended for `Picks`/`Unpicks`). `pub fn next_unplanned(session: &Session, after_row: usize, end: usize) -> Option<usize>`; after a way is chosen the chooser and selection move there, or close when `None` (Review Focus 3).

- [ ] Step 1: tests `gaps_say_whose_plan_they_are`, `keeping_as_planned_picks_every_server_gap_shown`, `the_chooser_moves_on_to_the_next_unplanned_gap`, `with_nothing_left_unplanned_the_chooser_closes`.
- [ ] Step 2–4: run (fail), implement, app tests + check.
- [ ] Step 5: commit "Each gap says whose plan it is, the server's can be kept as they are in one go, and choosing a way moves on to the next gap to plan".

### Task 7: App — onward counts on candidates

**Files:** Modify `app/src/ui/dj_shelf.rs`, `app/src/ui/dj_ways.rs`, `app/src/ui/mix_pick.rs`; a small cache module `app/src/ui/onward.rs`.

**Interfaces — Consumes:** `mix_onward` (Task 4). **Produces:** `pub fn use_onward(ids: Vec<i64>, tempo: Option<f64>) -> HashMap<i64, Option<u32>>` (cached per (id, tempo rounded to 0.1 BPM), last 500); `pub fn onward_words(ways: Option<u32>) -> &'static str`-like helper giving "dead end" (0), "1 way on", "N ways on", "" (None). Shown on each candidate tile/row.

- [ ] Step 1: tests `onward_words_say_how_many_ways_lead_on`, cache test `the_onward_cache_asks_only_for_what_it_lacks`.
- [ ] Step 2–4: run (fail), implement, app tests + check.
- [ ] Step 5: commit "Each candidate says how many good ways lead on from it".

### Task 8: App — time axis and end-at

**Files:** Modify `app/src/ui/dj.rs`, `app/src/ui/prefs.rs` (`end_at: Option<String>` "HH:MM", device-local), `app/assets/style.css`.

**Interfaces — Produces:** `pub fn mix_times(session: &Session, position: f64, rows: Range<usize>) -> Vec<f64>` (seconds from now at which each gap after a row mixes: the way's out start in stream/own seconds for mixed gaps, the row's end for cut/whole gaps); clock labels from the local time; head shows "ends 23:41 · 48 min"; with `end_at`, "+6 min over" / "4 min short".

- [ ] Step 1: tests `gaps_mix_at_their_ways_out`, `a_cut_gap_mixes_at_the_tracks_end`, `the_plan_is_over_or_short_of_the_end_at_time` (pure over a fixed "now").
- [ ] Step 2–4: run (fail), implement, app tests + check.
- [ ] Step 5: commit "The timeline says when each gap mixes and when the plan ends, against an end time if one is set".

### Task 9: App — rehearse

**Files:** Modify `app/src/ui/mix_preview.rs`, `app/src/ui/dj.rs`.

**Interfaces — Produces:** `pub fn rehearsal(session: &Session, rows: Range<usize>) -> Vec<(i64, MixWay)>` (the mixed gaps' (from, way) in order); a *rehearse* button that plays each through the existing preview, one after the other, highlighting the gap heard; any other preview or a click on the button stops it.

- [ ] Step 1: tests `a_rehearsal_is_the_mixed_gaps_in_order` (cut/whole gaps skipped).
- [ ] Step 2–4: run (fail), implement (sequence on the preview's end), app tests + check.
- [ ] Step 5: commit "Rehearse plays the next transitions' previews one after the other".

### Task 10: App — the crate

**Files:** Create `app/src/ui/dj_crate.rs`; modify `app/src/ui/dj.rs`, `app/src/ui/menu.rs` (track menus: "to the crate"), `app/src/ui/player.rs` (mirror `crate_tracks`), `app/assets/style.css`.

**Interfaces — Consumes:** `Op::Crate`/`Op::Uncrate` (Task 2), `mix_fits` (existing), `mix_drag` (existing). **Produces:** a crate panel in the DJ view: each track with its best gap among those shown (`mix_fits` over the timeline's spots) and score; drag to a gap; *put in best gap* (as the shelf places, through the existing `drop_at`/`put_next`); remove. `pub fn best_spot(fits: &[MixBridge], spots: &[MixSpot]) -> Option<(usize, f64)>`.

- [ ] Step 1: tests `the_best_spot_is_the_highest_fit`, `no_fit_anywhere_has_no_best_spot`.
- [ ] Step 2–4: run (fail), implement, app tests + check.
- [ ] Step 5: commit "A crate keeps tracks to play at some point, each showing where it fits best".

### Task 11: App — render ahead

**Files:** Modify `app/src/ui/dj.rs` (controls), `app/src/ui/player.rs`.

**Interfaces — Consumes:** `Op::PlanUntil` (Task 3), `planned` (Task 6). **Produces:** `pub fn last_planned(session: &Session) -> Option<i64>` (the track after the furthest Yours/Pinned gap); a *render ahead* control sending `Op::PlanUntil { track: last_planned }`, showing "rendering ahead to <title>" while set, and a way to stop (`track: None`).

- [ ] Step 1: tests `the_last_planned_track_is_after_the_furthest_planned_gap`, `with_nothing_planned_there_is_nothing_to_render_ahead`.
- [ ] Step 2–4: run (fail), implement, app tests + check.
- [ ] Step 5: commit "Render ahead has the server render the mixed queue as far as it is planned".

### Task 12: Docs

**Files:** Modify `docs/queue-plan.md` ("Planning ahead" section after "DJ controls"), `app/src/ui/dj.rs` module comment. Run all suites and `cargo clippy --workspace --all-targets` (no new warnings in branch code). Commit "The queue plan describes planning ahead".
