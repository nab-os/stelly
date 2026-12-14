# Set Screen, Part 2: Saved Sets and Prep — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Sets prepared ahead of time — a document with a slot, an energy curve, a crate with approximate anchors, and its tracks and transitions — drafted by the server, planned on Prep's timeline of the night, rendered in the background, and started in Live.

**Architecture:** Core gains the set document (`core/src/sets.rs`: types, the curve, edits, timeline layout maths). The server stores sets in the existing `mixes` table (new nullable columns, so old builds still read them as saved mixes), drafts them in a new `server/src/draft.rs` on top of `bridges::fill`, runs drafts as cancellable jobs, and renders sets in the background. The app gains Library → Sets, a new Prep (`app/src/ui/prep/`: timeline, editor, crate) replacing the old DJ-view body, and *Start set* in Live; the session learns which set is playing so open tracks follow its curve.

**Tech Stack:** Rust 2021; Stelly workspace `core` (stelly-core), `server` (axum, SQLite via `db.rs`), `app` (Dioxus 0.7). stelly-mix unchanged (`set::bridge` via `bridges::fill`).

**Spec:** `docs/superpowers/specs/2026-12-14-sets-and-prep-design.md` — "Decided with Sasha", both "Calls" sections are binding. Part 1 (`2026-12-14-set-screen-live-design.md`) and its code are the base.

## Global Constraints

- Branch `set-live` in worktree `/home/sasha/Documents/repos/stelly/.claude/worktrees/queue`. Never push. Never touch `target/release`, the trial server or the trial app processes (a trial runs from `~/.claude/jobs/334b6415/tmp/target`); build and test in the default debug target only.
- Commits: one line, no trailers, the repo's prose voice (a sentence saying what now happens); the plan's message verbatim.
- Older builds: `mixes` gains only nullable columns (migration in `server/src/db.rs` `migrate()`); `/api/mixes*` keeps answering old apps unchanged; new session fields `#[serde(default)]`, skipped when empty.
- Copy: *Sets* (Library chip), *New set*, *Draft the set*, *Draft again*, *crate only*, *Start set*, *doesn't fit*, *open* / *locked*, levels *smooth* / *ok* / *risky* (part 1), shapes *warm-up → peak → close* (default), *steady*, *build all night*, *two peaks*; the short-set line "ends HH:MM · N min short"; the as-played name "<set name> as played".
- Values: curve 3–7 handles; draft band ±0.08 around the curve, widening by 0.04 up to ±0.2 while fewer than 20 tracks qualify; a run at most 60 tracks (`RUN_UP_TO`); Prep undo 20 steps; render cache default 5 GB (`STELLY_MIX_CACHE_GB` still overrides); evict renders of sets dated over 7 days ago or undated and not opened for 7 days first, oldest first; renders one set at a time, soonest first, undated after dated.
- No raw scores or timestamps where a level, a colour or a picture says it (part 1's rule).
- Tests: `cargo test -p stelly-core -p stelly-server --all-features`, `cargo test -p stelly --lib`, `cargo check -p stelly`; clippy: no new warnings in touched files (19 pre-existing sites elsewhere are known).

## Review Focus

1. **A slot crossing midnight** (23:00–02:00, or a set started late at 00:30): times, anchors and *Start late* treat 02:00 as the next day. Test in Task 1 (`Slot`) and Task 9 (start late).
2. **Two devices editing the same set** (or an edit landing while a draft runs): the older revision is refused, the app reloads, nothing is silently merged; a running draft is cancelled by the newer edit. Test in Task 2 and Task 4.
3. **A crate track that mixes with nothing** (or an anchor no bridge can reach): listed as *doesn't fit* / the anchor's stretch is a cut marked risky with its reason; the draft never fails as a whole. Test in Task 3.
4. **A former saved mix opened as a set** (no slot, no curve): Prep shows it from 0:00, Draft is off until a slot is given, and an old app still lists and plays it. Test in Task 2 and Task 6.
5. **Editing a set that is playing in Live**: the saved document changes, the session's copy does not, and nothing heard changes. Test in Task 9.

---

### Task 1: Core — the set document

**Files:** Create `core/src/sets.rs` (add `pub mod sets;` in `core/src/lib.rs`). Test: same file.

**Interfaces — Produces:**
- `pub struct Slot { pub date: Option<String> /* YYYY-MM-DD */, pub start: u16 /* minutes after local midnight */, pub end: u16, pub utc_offset: i32 /* minutes */ }` with `fn length(&self) -> u32` (minutes; `end <= start` means the next day) and `fn minute_at(&self, unix: i64) -> Option<u32>` (minutes into the slot, None before it starts).
- `pub enum Shape { WarmUpPeakClose, Steady, BuildAllNight, TwoPeaks }` (kebab-case serde, default `WarmUpPeakClose`).
- `pub struct Curve { pub points: Vec<(f32 /* 0..1 of the slot */, f32 /* energy 0..1 */)> }` with `fn preset(shape: Shape) -> Curve` (3–7 points), `fn at(&self, x: f32) -> f32` (monotone cubic between points, clamped 0..1), `fn set_point(&mut self, i: usize, x: f32, e: f32)` (keeps points ordered, 3–7).
- `pub struct CrateEntry { pub track: i64, pub anchor: Option<u32> /* minute into the slot */ }`.
- `pub struct SetTrack { pub id: i64, pub mine: bool, pub open: bool, pub asked_at: Option<u32> }` (`asked_at` = the anchor time for an anchor).
- `pub struct SetDoc { pub id: i64, pub name: String, pub revision: u64, pub slot: Option<Slot>, pub curve: Option<Curve>, pub crate_tracks: Vec<CrateEntry>, pub crate_only: bool, pub tracks: Vec<SetTrack>, pub plan: MixPlan, pub doesnt_fit: Vec<i64>, pub short_by: Option<u32> /* minutes */, pub opened_at: i64, pub created_at: i64 }` — `plan.tracks` mirrors `tracks` ids; `plan.ways` are the transitions (picks are ways chosen by hand).
- `pub enum SetEdit { Rename{name}, Slot{slot: Option<Slot>}, Curve{curve}, CrateAdd{track, anchor}, CrateRemove{track}, CratePin{track, anchor: Option<u32>}, CrateOnly{on}, Move{track, to_minute: u32}, Place{track, at: usize}, Remove{track}, Lock{track, open: bool}, Way{from, to, way: MixWay}, Replace{doc: Box<SetDoc>} }` (tag `edit`, kebab-case) and `fn SetDoc::apply(&mut self, edit: SetEdit) -> Result<(), &'static str>`: edits only the document; `Move` makes the track an anchor (`asked_at`, `mine: true`, adds/updates its crate entry); `Place`/`Move`/`Remove` drop the ways into and out of the rows they touch (to be re-planned); `Replace` is undo's whole-document restore; every successful edit bumps `revision`.
- `pub fn starts(doc: &SetDoc) -> Vec<f64>`: each track's start in seconds from the slot's start, from `plan.ways`' mix-out points (`MixWay::out_at`) and track lengths (`UNKNOWN_LENGTH` when unknown) — the timeline's and *Start late*'s clock.

- [ ] Step 1: tests `a_slot_crossing_midnight_lasts_until_the_next_day` (23:00–02:00 → 180; `minute_at` at 00:30 local → 90) [Review Focus 1], `presets_have_three_to_seven_points_and_stay_in_range`, `the_curve_passes_through_its_points_and_is_smooth_between`, `moving_a_track_makes_it_an_anchor_and_bumps_the_revision`, `removing_a_track_drops_its_ways`, `replace_restores_a_whole_document`, `starts_follow_the_mix_out_points`, `a_set_without_a_slot_reads_and_starts_from_zero`.
- [ ] Step 2: run `cargo test -p stelly-core sets` — fails to compile.
- [ ] Step 3: implement; serde on every type (defaults on optional fields).
- [ ] Step 4: `cargo test -p stelly-core -p stelly-server --all-features` passes.
- [ ] Step 5: commit "A set is a document: its slot, its energy curve, its crate and anchors, its tracks and the edits that change them".

### Task 2: Server — sets stored and served

**Files:** Modify `schema.sql` (comment the new columns), `server/src/db.rs` (`migrate()`: add nullable `set_json TEXT`, `revision INTEGER`, `opened_at INTEGER`, `set_date TEXT` to `mixes`), `server/src/mixes.rs`, `server/src/routes.rs`, `core/src/api.rs` (`SetSummary`). Tests: `server/src/mixes.rs`.

**Interfaces:**
- Consumes Task 1's types.
- Produces: `pub struct SetSummary { id, name, slot: Option<Slot>, tracks: usize, seconds: f64, risky: usize, render: Option<f32> /* 0..1 */, short_by: Option<u32>, created_at }` in `core/src/api.rs`; in `server/src/mixes.rs`: `fn sets(conn, user_id) -> Result<Vec<SetSummary>>` (sets and old saved mixes, dated soonest first then newest), `fn set(conn, user_id, id) -> Result<Option<SetDoc>>` (an old saved mix becomes a `SetDoc` with no slot, no curve, every track `mine: true, open: false`), `fn new_set(conn, user_id, name, slot, shape, now) -> Result<SetDoc>`, `fn save_set(conn, user_id, doc: &SetDoc, expected_revision: u64) -> Result<Saved>` with `enum Saved { Done(SetDoc), Stale(SetDoc) }`, `fn edit_set(conn, user_id, id, revision, edit) -> Result<Saved>`, `fn duplicate(…)`, and `plan_json`/`first_track`/`track_count`/`seconds` kept in step with the document so `/api/mixes` still serves it.
- Routes: `GET/POST /api/sets`, `GET/DELETE /api/sets/{id}`, `POST /api/sets/{id}/edit` (body `{revision, edit}` → 200 `SetDoc` | 409 `SetDoc` current), `POST /api/sets/{id}/duplicate`, `POST /api/sets/{id}/opened`. Play scope, per account.

- [ ] Step 1: tests `a_saved_mix_reads_as_a_set_without_a_slot` [Review Focus 4], `an_edit_on_an_older_revision_is_refused_with_the_current_set` [Review Focus 2], `a_set_is_still_listed_and_planned_as_a_saved_mix`, `sets_are_listed_soonest_first_then_undated`, `duplicate_copies_under_a_new_name`, `migrate_adds_the_columns_once`.
- [ ] Step 2–4: run (fail), implement, server tests pass.
- [ ] Step 5: commit "Sets are kept beside saved mixes, edited against a revision, and old apps still see them as mixes".

### Task 3: Server — drafting a set

**Files:** Create `server/src/draft.rs` (mod line in `main.rs`). Modify `server/src/bridges.rs` (a `fill` variant over a given subset). Tests: `server/src/draft.rs` (synthetic `Mix` library and energies, as `bridges.rs` tests build them).

**Interfaces:**
- Consumes `bridges::fill`, Task 1's `SetDoc`, `Curve`, `starts`.
- Produces `pub fn draft(mix: &Mix, energy: &dyn Fn(i64) -> Option<f32>, space: &[i64] /* ids the draft may use */, doc: &SetDoc, cancel: &AtomicBool) -> Result<SetDoc, Drafted>` with `enum Drafted { Cancelled }` and `pub fn bridge_in_band(mix, energy, pool: &[i64], from: i64, to: Option<i64>, minutes: f64, band: (f32, f32), avoid: &[i64]) -> Option<MixPlan>`.

**Behaviour (the spec's Goal 3 and Calls):**
1. Kept = tracks not `open` (mine or locked) + crate anchors. Open Stelly-made tracks are dropped.
2. Anchors in time order. For each stretch between two kept tracks (or the slot's start/end), choose `between` (number of bridging tracks) so the arrival time is nearest the anchor's `asked_at`: try counts around `gap_minutes / 4` ±3, keep the plan whose arrival is nearest (approximate anchors).
3. Pool: `crate_only` → loose crate tracks only; else loose crate tracks first (each is placed where its energy is nearest the curve at the candidate time and both its ways score best: run `bridge_in_band` once with the crate track forced as the target), then the space. Band = curve energy at the stretch's middle ±0.08, widened by 0.04 while fewer than 20 pool tracks qualify, up to ±0.2.
4. A stretch with no plan becomes a cut (no way) and stays — never fails the whole draft. A crate track placed nowhere goes to `doesnt_fit`.
5. End: stop at the first transition after the slot's end (may run one track over); with `crate_only` and too few tracks, stop and set `short_by`.
6. Over 60 tracks: split into runs at the calmest transition scoring ≥ 0.5 nearest the middle of each 60-track window; record split points as no-way gaps marked as seams (Task 7 draws them).
7. Check `cancel` between stretches.

- [ ] Step 1: tests `the_draft_keeps_mine_and_locked_and_replaces_only_open` , `an_anchor_lands_within_a_track_of_its_time`, `drafted_tracks_follow_the_curve_within_the_band`, `the_band_widens_when_too_few_qualify`, `a_crate_track_that_mixes_with_nothing_doesnt_fit` [Review Focus 3], `an_unreachable_anchor_leaves_a_risky_cut_not_a_failure` [Review Focus 3], `crate_only_stops_short_and_says_how_short`, `the_draft_ends_at_the_first_transition_after_the_end`, `a_long_set_splits_at_a_calm_smooth_transition`, `a_cancelled_draft_returns_cancelled`.
- [ ] Step 2–4: run (fail), implement, server tests pass.
- [ ] Step 5: commit "A set is drafted along its curve: anchors where they were asked for, the crate where it fits, the space for the rest".

### Task 4: Server — drafts as jobs

**Files:** Create `server/src/drafts.rs` (a per-account job table on `AppState`), modify `server/src/routes.rs`, `server/src/main.rs`. Tests: `server/src/drafts.rs`.

**Interfaces — Produces:** `POST /api/sets/{id}/draft` (body `{revision}`) → 202 `{job}`; `GET /api/sets/{id}/draft` → `{state: "running"|"done"|"cancelled"|"failed", progress: f32, doc: Option<SetDoc>}`; `DELETE /api/sets/{id}/draft` cancels. A new draft or an edit to the same set cancels a running one. A finished draft saves through `save_set` against the revision it started from; if the set moved meanwhile it is discarded (`state: "cancelled"`). `draft` runs on the blocking pool (`spawn_blocking`), energy from `energy_axes`/`Engine::energy` as `generate_for` loads it.

- [ ] Step 1: tests `a_draft_runs_and_saves_the_set`, `an_edit_cancels_a_running_draft` [Review Focus 2], `a_second_draft_replaces_the_first`, `a_draft_on_a_moved_set_is_discarded`.
- [ ] Step 2–4: run (fail), implement, server tests pass.
- [ ] Step 5: commit "A set is drafted as a job that shows how far it got, and any newer edit stops it".

### Task 5: Server — sets rendered ahead

**Files:** Create `server/src/set_renders.rs` (keeper started at server start), modify `server/src/render.rs` (`CACHE_GB` 5.0; `evict` takes a priority so stale sets go first), `server/src/mixes.rs` (`SetSummary::render`). Tests: same files.

**Interfaces — Produces:** a keeper that renders one set at a time, soonest dated first, then undated by `opened_at`, through the existing render (`render_plan`, keyed by plan so *Start set* streams the same render); re-renders a set when its plan changes (the render takeover reuses what agrees); reports `render: Some(0..1)` per set; `evict(priority: impl Fn(&key) -> u8)` evicts sets dated over 7 days ago or undated and not opened for 7 days first, oldest first.

- [ ] Step 1: tests `sets_render_soonest_first_one_at_a_time`, `an_edited_set_renders_again`, `old_sets_are_evicted_first`, `the_cache_defaults_to_five_gb`.
- [ ] Step 2–4: run (fail), implement, server tests pass.
- [ ] Step 5: commit "Sets render in the background, the soonest first, so they are ready by the gig".

### Task 6: App — Library → Sets

**Files:** Create `app/src/ui/sets.rs` (list, *New set* dialog). Modify `app/src/ui/library.rs` (`View::Sets`, `View::Set { id }` opening Prep; the *Sets* chip beside *mixes*; *mixes* stays for old saved mixes or folds into Sets — Sets lists both), `app/src/backend/remote.rs` (the `/api/sets*` client), `app/src/ui/menu.rs` (a row's "Add to set …"). Tests: `app/src/ui/sets.rs`.

**Interfaces — Produces:** `fn summary_words(s: &SetSummary, now_local: Option<…>) -> String` ("Sat 23:00–02:00 · 41 tracks · 2 risky · rendering 40%", "ends 01:20 · 40 min short"); *New set*: name, date (optional), start, end, shape (the four presets) → `POST /api/sets` then opens it in Prep; rows: open, *Start set*, rename, duplicate, delete, export (the saved-mix export route).

- [ ] Step 1: tests `a_set_reads_its_slot_size_and_readiness`, `a_short_set_says_how_short`, `a_former_mix_reads_without_a_slot` [Review Focus 4].
- [ ] Step 2–4: run (fail), implement, `cargo test -p stelly --lib` + `cargo check -p stelly`.
- [ ] Step 5: commit "Library lists sets, makes a new one from a slot and a shape, and a track can be added to a set from its menu".

### Task 7: App — Prep's timeline of the night

**Files:** Create `app/src/ui/prep/mod.rs`, `app/src/ui/prep/timeline.rs`, `app/src/ui/prep/layout.rs`; modify `app/src/ui/dj.rs` (Prep tab shows the open set's Prep, or "Open a set from Library → Sets, or start one" with *New set*; the old body is dropped from the screen — its `#[allow(dead_code)]` helpers that nothing uses any more are deleted), `app/assets/style.css`. Tests: `app/src/ui/prep/layout.rs`.

**Interfaces — Produces:** `fn layout(doc: &SetDoc, starts: &[f64], energy: &dyn Fn(i64) -> Option<f32>, zoom: Zoom, width: f32) -> Layout` with `struct Block { track, x, w, h, key_colour, mine, open }`, `struct Bar { from, to, x, level: Level, why: Option<String>, seam: bool }`, `struct Handle { i, x, y }`; `enum Zoom { Night, Minutes(u32) }`. Rendered in SVG: blocks (height = energy, colour = Camelot key, Stelly's lighter), the curve with draggable handles (release → `SetEdit::Curve` then `POST …/draft`), bars coloured by level with the reason on hover/tap, the header "23:00–02:00 · 41 tracks · 2 risky · rendered to 23:48" + shape + *Draft the set* / *Draft again* + *crate only*, seams, a now-line when this set is playing. Whole-night zoom fits 1600 px without sideways scroll; zoom to ~20 min scrolls. A set without a slot: axis from 0:00, curve and Draft hidden, "Give it a slot to draft" [Review Focus 4]. On a phone the whole night still fits the width and a tap on a bar opens the editor below it (Task 8).

- [ ] Step 1: tests `the_night_fits_the_width`, `block_height_follows_energy_and_mine_is_solid`, `bars_take_their_level`, `a_seam_is_drawn_where_a_long_set_splits`, `a_set_without_a_slot_lays_out_from_zero`.
- [ ] Step 2–4: run (fail), implement, app tests + check.
- [ ] Step 5: check by hand later (controller). Commit "Prep shows the night: the tracks against the clock as tall as their energy, the curve to drag and each transition's colour".

### Task 8: App — the transition editor, editing and the crate

**Files:** Create `app/src/ui/prep/editor.rs`, `app/src/ui/prep/crate_panel.rs`, `app/src/ui/prep/undo.rs`; reuse `waveform.rs` (`MixWave`), `mix_preview.rs` (hear), part 1's ways (`/api/mix/ways`) and picker ranking (`/api/mix/between`), drag markers (`mix_drag.rs`, `/api/mix/fits`). Tests: those files.

**Interfaces — Produces:**
- Editor (click a bar): both waveforms aligned at the run's tempo with each way's out/in points as markers on them (click one to choose → `SetEdit::Way`), blend chips (bass swap / crossfade / cut), *hear* (30 s), *swap the track* (picker → `SetEdit::Place` + `Remove`), *lock* / *open* (`SetEdit::Lock`).
- Blocks: drag along the timeline → `SetEdit::Move` (becomes an anchor; the real start shows beside the asked time); drop a crate/search track on a gap (gaps glow by fit) → `SetEdit::Place`; remove; lock/open; a card (cover, title, artist, BPM, key, energy).
- Crate panel: each entry with its anchor time or where it fits best, used or *doesn't fit*; add (search box, and Task 6's "Add to set …"), pin/unpin a time, remove.
- `struct PrepUndo { stack: Vec<SetDoc> /* ≤ 20 */ }` — every edit pushes the document before it; undo sends `SetEdit::Replace`.
- Every edit goes through `POST …/edit` with the revision; a 409 reloads the set and says "changed elsewhere — reloaded" [Review Focus 2].

- [ ] Step 1: tests `choosing_a_mix_point_sends_the_way`, `dragging_a_block_makes_an_anchor_at_the_new_time`, `undo_keeps_twenty_and_restores_the_document`, `a_refused_edit_reloads_and_says_so`, `a_crate_entry_says_where_it_fits_or_that_it_doesnt`.
- [ ] Step 2–4: run (fail), implement, app tests + check.
- [ ] Step 5: commit "A transition is edited on its two waveforms, tracks are moved and dropped on the night, the crate is kept beside it, and Prep undoes its last twenty edits".

### Task 9: Core + server + app — *Start set*, its curve in Live, and *as played*

**Files:** Modify `core/src/session.rs` (`Session::set: Option<Playing>` with `struct Playing { id: i64, name: String, slot: Option<Slot>, curve: Option<Curve>, revision: u64 }`, `Op::StartSet { playing, tracks, kind, locked: Vec<i64>, from: usize }`, `Op::EndSet`), `server/src/endless.rs` and `server/src/auto.rs` (while `set` has a curve and no steer is lit, what they add or swap follows `Recipe::Steer { steer: Hold, from_energy: Some(curve.at(now)) }`), `app/src/ui/live.rs` and `app/src/ui/sets.rs` (*Start set*), `app/src/ui/player.rs`. Tests: those files.

**Interfaces — Produces:**
- *Start set*: loads the set's plan as one mix segment per run (Task 3's seams), back to back, via the existing replay path (`Generator::replay` / `queue_section` with `GroupKind::Mix`, the render keyed by plan so the background render streams); every non-open track goes into `locked`; started late (clock inside the slot) it starts at the track that should be playing by `starts()`, from its beginning [Review Focus 1].
- The session's copy is independent: later Prep edits change the saved set only; Live shows "this set was edited since it started" with no action in part 2 [Review Focus 5].
- When the set's last track ends or the person stops it (`Op::EndSet`), Live offers "Keep as played" → `POST /api/sets` with the played rows' plan, name "<set name> as played", no slot.

- [ ] Step 1: tests `start_set_loads_its_runs_and_locks_what_is_not_open`, `starting_late_starts_at_the_track_due_now_across_midnight` [Review Focus 1], `editing_the_saved_set_changes_nothing_heard` [Review Focus 5], `endless_follows_the_sets_curve_unless_a_steer_is_lit`, `auto_swaps_in_tracks_near_the_curve`, `as_played_saves_what_played`.
- [ ] Step 2–4: run (fail), implement, all suites pass.
- [ ] Step 5: commit "A set is started in Live where the clock says, its open tracks follow its curve, and what played can be kept".

### Task 10: Docs and finish

**Files:** Modify `docs/queue-plan.md` (a "Sets and Prep" section in the file's voice: the document, drafting, the timeline, the editor, readiness, *Start set*, the Calls as built; a Steps row with PR `set-live`).

- [ ] Step 1: write the section; check each claim against the code.
- [ ] Step 2: all suites and `cargo check -p stelly`; clippy on touched files.
- [ ] Step 3: commit "The queue plan describes sets and Prep's timeline of the night".
