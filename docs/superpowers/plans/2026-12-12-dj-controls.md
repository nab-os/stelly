# DJ controls Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let the listener steer a set from the DJ view: choose each transition and its blend, mix the next track in now, see both tracks across a transition, the set's shape and what is ready, look further ahead, undo edits, and pin tracks and fill between them.

**Architecture:** stelly-mix gains a per-transition blend, a ranking of every phrase pair between two tracks, and a planner that ends on a given track (v0.8.0). Stelly's session carries the listener's choices (`picks`, `pins`, `undo`), honoured by mix edits inside mix segments and by the mixer's layout in a mixed queue. The server exposes the new rankings; the app's DJ view gets the controls.

**Tech Stack:** Rust 2021; stelly-mix (DSP/planner library, own repo); Stelly workspace: `core` (stelly-core, shared types and session logic), `server` (axum), `app` (Dioxus).

**Spec:** `docs/superpowers/specs/2026-12-12-dj-controls-design.md` — read it first; its "Calls made after the builder check" section is binding.

## Global Constraints

- Two repos. stelly-mix: `/home/sasha/Documents/repos/stelly-mix`, work on branch `per-way-blend` off `main`. Stelly: this worktree, branch `dj-controls`.
- While developing, Stelly builds against the local stelly-mix through a `[patch."https://github.com/nab-os/stelly-mix"]` entry in the workspace `Cargo.toml` pointing at `/home/sasha/Documents/repos/stelly-mix`. Task 17 replaces it with the `v0.8.0` tag. **Never push or tag-push without asking the user** (global rule).
- Every new session field: `#[serde(default)]` (plus `skip_serializing_if` where empty), declared **after** `queue` (the server cuts the session's JSON at the queue). Every new enum read from JSON has a catch-all or default so an older/newer build does not fail the session.
- Every new `MixWay`/`Way` field has a serde default; a plan without it renders exactly as today.
- Never change audio already heard: any edit to a stream being heard goes through `MixSegment::open_from`; refuse otherwise.
- Code comments and commit messages in the repo's existing voice: plain prose sentences describing behaviour (see `git log`), no model identifiers.
- Test commands: stelly-mix `cargo test` (in its repo); Stelly `cargo test -p stelly-core -p stelly-server` and `cargo test -p stelly --lib`, and `cargo check -p stelly` for the app.
- Limits from the spec: up to 5 ways shown per gap; timeline `AHEAD = 12`, folded to 3; undo stack keeps the last 10 entries.

## Review Focus

1. **A pick whose tracks are no longer neighbours, or whose way no longer fits the run's tempo** — expect it unused, kept, and the gap marked "your pick does not fit here"; never a render failure. Test in Task 7.
2. **Mix now pressed when the soonest way is too close to render in time, or the track is already mixing out** — expect a refusal with a reason and nothing changed. Test in Task 11.
3. **Undo after another device or the endless keeper changed the rows the entry touched** — expect refusal, entry dropped, rows untouched. Test in Task 6.
4. **Blend `Cut` and `Crossfade` on a track with no downbeats, or a phrase shorter than the bass-swap ramp** — expect a valid render, no NaN, no click beyond the 10 ms ramp. Test in Task 1.
5. **Fill between two pins with no plan reaching the second within the stretch limit** — expect "no way there from here", queue untouched. Test in Task 3 and Task 16.

---

### Task 1: stelly-mix — a blend per transition

**Files:**
- Modify: `stelly-mix/src/transitions.rs` (`Transition`), `stelly-mix/src/api.rs` (`Way::of`, `Way::transition`), `stelly-mix/src/render.rs` (`render_chain`, `blend`, `Cue`)
- Test: `stelly-mix/src/render.rs` tests module

**Interfaces:**
- Produces: `pub enum Blend { BassSwap, Crossfade, Cut }` in `transitions.rs`, `Serialize/Deserialize`, `#[serde(rename_all = "kebab-case")]`, `Copy, Eq`. `Transition::blend: Option<Blend>` and `Way::blend: Option<Blend>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`); `None` means `Settings::bass_swap` decides, as today.

- [ ] **Step 1: Write failing tests** `a_crossfade_blend_overrides_bass_swap_settings` (render a 2-track chain with `settings.bass_swap = true` and the transition's `blend = Some(Crossfade)`: the cue's `swap` is `None`, and gains at the transition's middle are equal-power: |out|²+|in|² within 1e-3 of 1), `a_cut_blend_hands_over_at_the_swap_within_10ms` (outgoing gain is 1 before `swap - 0.010 s`, 0 after `swap`; incoming the reverse; the cue's `transition` is `(swap-0.010, swap)`), `a_track_without_downbeats_cuts_at_the_phrase_middle` (no NaN, handover at the out phrase's middle), `no_blend_renders_as_before` (cue and sample sums identical to the same chain rendered on `main`'s behaviour with `blend = None`).
- [ ] **Step 2: Run** `cargo test blend` — expect compile failure (`Blend` undefined).
- [ ] **Step 3: Implement.** Each window carries its resolved `Blend` (`transition.blend` or, when `None`, `BassSwap` if `settings.bass_swap` else `Crossfade`). `blend(t, from, to, swap, rate, kind: Blend)`; `Cut` ramps both tracks equal-power over `CUT_SECONDS = 0.010` ending at `swap`. A track's lowpass is computed only if its incoming or outgoing window is `BassSwap`. `Cue::swap` is set only for `BassSwap`; `Cue::transition` for `Cut` is the ramp. `Way::of`/`Way::transition` carry `blend` both ways.
- [ ] **Step 4: Run** `cargo test` — all pass.
- [ ] **Step 5: Commit** "A transition can say how it is blended: a bass swap, a crossfade or a cut, whatever the render's settings".

### Task 2: stelly-mix — every way between two tracks

**Files:**
- Modify: `stelly-mix/src/transitions.rs`
- Test: same file's tests

**Interfaces:**
- Produces: `pub fn pairs(playing: &Track, next: &Track, to: usize, options: &Options, out_after: Option<f64>) -> Vec<Transition>` — every (out, into) phrase pair `from_allowed` would consider between the two, scored exactly as there, above the sound floor and within `max_stretch` of `options.tempo` (or `playing`'s), best first; with `out_after`, only out phrases starting at or after that second of `playing` (and then *not* restricted to `playing`'s second half). Empty when the tempo is out of reach.

- [ ] **Step 1: Write failing tests** `pairs_best_is_from_allowed_choice` (for a synthetic pair, `pairs(..)[0]` equals the transition `from(playing, &[next], ..)` returns), `pairs_are_sorted_and_distinct` (scores non-increasing, no duplicate (out, into)), `pairs_out_after_skips_earlier_phrases` (every `out` segment's start ≥ the given second, and phrases in the first half are offered when after it), `pairs_out_of_tempo_is_empty`.
- [ ] **Step 2: Run** `cargo test pairs` — fails to compile.
- [ ] **Step 3: Implement** by pulling the per-pair scoring closure out of `from_allowed` into a private `fn score_pair(playing, next, to, out, into, ratio, track_key, tempo, options) -> Transition` used by both, so the two can never score differently.
- [ ] **Step 4: Run** `cargo test` — all pass.
- [ ] **Step 5: Commit** "Every way between two tracks, ranked as the best of them is, from a second on if asked".

### Task 3: stelly-mix — a set that ends on a given track

**Files:**
- Modify: `stelly-mix/src/set.rs`, `stelly-mix/src/api.rs` (request type), `stelly-mix/Cargo.toml` (version `0.8.0`), `stelly-mix/README.md` (changelog line, if it keeps one)
- Test: `set.rs` tests

**Interfaces:**
- Produces: `pub fn bridge<T: Borrow<Track> + Sync>(library: &[T], first: usize, last: usize, between: usize, options: &Options) -> Option<Plan>` — a plan `first, m1..m_between, last`, every transition at `first`'s tempo within `max_stretch`, honouring `avoid`, `like`, `min_play`, `min_transition`; the beam grows `between` steps and only plans whose last middle track has a way into `last` (best of `transitions::pairs`) are kept; best mean score wins. `between == 0` is just the way first→last. `None` when nothing reaches `last`.

- [ ] **Step 1: Write failing tests** `a_bridge_starts_and_ends_where_asked` (tracks.first()==first, last()==last, len == between+2, transitions.len() == between+1), `a_bridge_never_repeats_or_uses_avoided` , `a_bridge_to_an_unreachable_tempo_is_none` (last at +20% tempo, stretch 6%), `a_bridge_of_none_between_is_the_direct_way`.
- [ ] **Step 2: Run** `cargo test bridge` — fails to compile.
- [ ] **Step 3: Implement** `bridge` alongside `plan`, sharing the step generation (pull the inner "grow one plan" loop body into a helper rather than copying it). Bump the crate to `0.8.0`.
- [ ] **Step 4: Run** `cargo test` and `cargo clippy --all-targets` — clean.
- [ ] **Step 5: Commit** "A set planned from one track to arrive at another, through as many as asked; stelly-mix 0.8.0". Do not tag or push.

### Task 4: Stelly builds on the local stelly-mix; ways carry their blend

**Files:**
- Modify: `Cargo.toml` (workspace `[patch."https://github.com/nab-os/stelly-mix"] stelly-mix = { path = "/home/sasha/Documents/repos/stelly-mix" }`), `server/Cargo.toml` (`tag = "v0.8.0"` is set in Task 17, leave the tag line for now), `core/src/api.rs` (`MixWay::blend`), `server/src/bridges.rs` (`wire`, `unwire`), `server/src/render.rs` (`marks_of`, `key_of`)
- Test: `server/src/render.rs` and `server/src/bridges.rs` tests

**Interfaces:**
- Consumes: `stelly_mix::transitions::Blend`, `Way::blend` (Task 1).
- Produces: `stelly_core::api::Blend { BassSwap, Crossfade, Cut }` (kebab-case serde, same words as stelly-mix; core does not depend on stelly-mix, so it is its own enum mapped in `wire`/`unwire`), `MixWay::blend: Option<Blend>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`).

- [ ] **Step 1: Write failing tests** `a_ways_blend_survives_wire_and_unwire`, `a_reblended_plan_has_another_key_and_marks` (same tracks/ways, one way's blend changed → different `key_of` and `marks_of` from that way's track on, identical before it), `an_unblended_plan_keeps_its_old_key` (key unchanged from today for `blend: None`, so existing caches stay valid).
- [ ] **Step 2: Run** `cargo test -p stelly-server blend` — fails.
- [ ] **Step 3: Implement.** A mark/key includes the blend only when it is `Some`.
- [ ] **Step 4: Run** `cargo test -p stelly-core -p stelly-server` — all pass (includes existing render-takeover tests).
- [ ] **Step 5: Commit** "A way carries how it is blended, into the render and its key; built against stelly-mix 0.8.0 from beside it until it is tagged".

### Task 5: Server — the ways between two tracks, fill between, energy in briefs

**Files:**
- Modify: `server/src/bridges.rs` (`ways`, `fill`), `server/src/routes.rs` (routes + handlers next to `mix_between`), `core/src/api.rs` (`MixWaysRequest`, `MixFillRequest`, `MixBrief::energy`), the brief handler (`mix_briefs`)
- Test: `server/src/bridges.rs` tests (use `tests::synthetic`)

**Interfaces:**
- Consumes: `transitions::pairs` (Task 2), `set::bridge` (Task 3).
- Produces:
  - `GET /api/mix/ways?from=A&to=B[&tempo=BPM][&after=SECONDS][&count=N]` → `Vec<MixWay>`, best first, `count` default 5, max 20. `tempo` defaults to A's own; `after` in A's seconds. 404 for an unknown or unanalysed track. `pub fn ways(mix: &Mix, scale: SoundScale, from: i64, to: i64, tempo: Option<f64>, after: Option<f64>, count: usize) -> Result<Vec<MixWay>, Refused>`.
  - `POST /api/mix/fill` body `MixFillRequest { from: i64, to: i64, between: usize, like: Option<String>, avoid: Vec<i64>, stretch: f64 }` → `MixPlan` (tracks from..to inclusive, ways between) or 422 `{"error":"no way there from here"}`. `pub fn fill(mix: &Mix, scale: SoundScale, ask: &MixFillRequest) -> Result<MixPlan, Refused>`. `like` is scored the way `/api/mix/set` scores it.
  - `MixBrief::energy: Option<f32>` — the track's 0..1 energy percentile from `core::energy` (the same values the energy wave uses), `#[serde(default)]`.

- [ ] **Step 1: Write failing tests** `ways_between_two_are_the_pairs_best_first` (len ≤ count, first equals `bridges::way` for the same pair), `ways_after_a_second_start_after_it`, `ways_at_a_tempo_drop_those_beyond_the_stretch`, `fill_starts_and_ends_on_the_two_and_avoids`, `fill_unreachable_is_refused`, `a_brief_carries_energy_when_the_space_has_it`.
- [ ] **Step 2: Run** `cargo test -p stelly-server ways fill brief` — fails.
- [ ] **Step 3: Implement**, reusing `Scales` as `between` does. Register routes beside `/api/mix/between`. Add client methods `mix_ways(..)` and `mix_fill(..)` to the app's backend trait and its remote implementation (`app/src/backend/`), mirroring `mix_between`.
- [ ] **Step 4: Run** `cargo test -p stelly-core -p stelly-server` and `cargo check -p stelly`.
- [ ] **Step 5: Commit** "The server ranks every way between two tracks, plans a fill from one to another, and says each track's energy".

### Task 6: Session — picks, pins and an undo stack

**Files:**
- Modify: `core/src/session.rs`
- Test: `core/src/session.rs` tests

**Interfaces:**
- Produces (all fields after `queue`, serde-defaulted, skipped when empty):
  - `pub struct Pick { pub from: i64, pub to: i64, pub way: Option<MixWay> }` — the listener's way from `from` into `to` in a mixed queue; `way: None` means *cut here* (used by back to native). `Session::picks: Vec<Pick>`, at most one per (from, to).
  - `Session::pins: Vec<i64>` (track ids).
  - `pub struct Undo { pub label: String, pub ops: Vec<Op>, pub expect: Vec<(usize, i64)> }` — ops that revert one edit, and the (row, track id) pairs the queue must still hold for them to apply. `Session::undo: Vec<Undo>`, last 10 kept (oldest dropped).
  - Ops: `Op::Pick { pick: Pick }` (replace any pick for that pair), `Op::Unpick { from: i64, to: i64 }`, `Op::Pin { track: i64, on: bool }`, `Op::Remember { undo: Undo }`, `Op::Undo`. A track replaced or removed from the queue drops its picks and pin (in the same place `Place { replace: true }`, `Remove`, `Section` replacing rows forget a row).
  - `Op::Undo` applies the top entry's ops in order iff every `expect` pair holds and none of the ops is refused (apply to a clone; commit only if all succeed). Either way the entry is popped. The result says which: add `Session::undone: Option<String>` (`skip_serializing`, not persisted) or use the existing update/notice mechanism if there is one, so the app can show "undone: <label>" or "can't undo <label>: the queue has changed since".
  - `Op::Undo` and `Op::Remember` are not `addresses_rows` (they carry their own guard).

- [ ] **Step 1: Write failing tests** `a_pick_replaces_the_one_for_the_same_pair`, `unpick_removes_it`, `a_replaced_track_forgets_its_picks_and_pin`, `pins_toggle`, `the_undo_stack_keeps_ten`, `undo_applies_the_top_entry_and_pops_it`, `undo_refuses_when_the_rows_changed_and_drops_the_entry` (Review Focus 3: another `Place` moved row 5 → entry dropped, queue unchanged, `undone` says why), `undo_that_would_fail_midway_changes_nothing`, `a_session_without_the_new_fields_reads` (old JSON round-trips), `a_session_with_an_unknown_op_in_undo_still_reads` (unknown entry dropped, rest kept).
- [ ] **Step 2: Run** `cargo test -p stelly-core session` — fails.
- [ ] **Step 3: Implement.** Guarding against heard audio is the ops' own business: an inverse `Section` on the mix playing is refused by the same check edits already pass (see `MixSegment::open_from` use in the session); add that refusal where it is missing.
- [ ] **Step 4: Run** `cargo test -p stelly-core -p stelly-server`.
- [ ] **Step 5: Commit** "The session keeps the listener's ways picked for a mixed queue, their pinned tracks and the last ten edits to undo".

### Task 7: The mixer honours picks, and says why it cuts

**Files:**
- Modify: `core/src/mixing.rs` (`lay_out`, `Layout`), `server/src/mixer.rs` (`way_on`, `rendered`), `core/src/session.rs` (`Op::Mixing` carries reasons; `Session::cut_why`)
- Test: `core/src/mixing.rs` tests, `server/src/mixer.rs` tests

**Interfaces:**
- Consumes: `Session::picks` (Task 6), `ways` (Task 5) for checking a pick at the run's tempo.
- Produces:
  - `pub enum CutWhy { NotAnalysed(i64), Tempo, NoPhrases, RunFull, Picked, PickDoesNotFit, Unknown }` (serde kebab-case, `#[serde(other)] Unknown`).
  - `lay_out(session, way: impl FnMut(&MixPlan, i64, Option<&MixWay>) -> Result<MixWay, CutWhy>) -> Layout`; `Layout::cuts: Vec<(i64, CutWhy)>`.
  - `Session::cut_why: Vec<(i64, CutWhy)>` alongside `cuts` (keep `cuts: Vec<i64>` as is, for older apps). `Op::Mixing { runs, cuts, #[serde(default)] why: Vec<(i64, CutWhy)> }`.
  - In `lay_out`, before asking `way`, a pick for (last of run, next): `way: None` → cut with `CutWhy::Picked`; `Some(w)` → passed to `way` as the `own` argument (so the server re-checks it at the run's tempo and room); if the server says it does not fit, it is laid out as the server's own best instead (not cut) and recorded as `PickDoesNotFit` in a separate `Layout::unfit: Vec<i64>` → `Session::unfit` (the `from` ids), so the gap can say "your pick does not fit here". A pick wins over a mix segment's own way.

- [ ] **Step 1: Write failing tests** `a_pick_is_laid_out_in_place_of_the_servers_way`, `a_cut_pick_ends_the_run_there`, `a_pick_that_no_longer_fits_is_set_aside_not_cut` (Review Focus 1), `a_pick_between_tracks_no_longer_neighbours_is_ignored`, `a_pick_wins_over_a_segments_own_way`, `cuts_say_why` (unanalysed track → `NotAnalysed(id)`, tempo → `Tempo`), and in the mixer: `the_mixer_sends_why_with_its_cuts`.
- [ ] **Step 2: Run** `cargo test -p stelly-core mixing` and `cargo test -p stelly-server mixer` — fail.
- [ ] **Step 3: Implement.** `way_on` returns `Result<MixWay, CutWhy>`; with `own` from a pick, it checks the way's ratio against the run's tempo and the stretch limit and the run's length against `RUN_UP_TO`.
- [ ] **Step 4: Run** `cargo test -p stelly-core -p stelly-server`.
- [ ] **Step 5: Commit** "A mixed queue mixes by the ways the listener picked where they still fit, cuts where they asked, and says why it cuts".

### Task 8: Core — a mix with one way changed, and a mix cut in two

**Files:**
- Modify: `core/src/mix_edit.rs`
- Test: same file

**Interfaces:**
- Produces: `pub fn rewayed(plan: MixPlan, at: usize, way: MixWay) -> Option<MixPlan>` — the plan with `ways[at]` replaced (`way.to` must equal `tracks[at+1]`, else `None`), `seconds`/`mean_score` recomputed as the module already does; `pub fn split(plan: MixPlan, at: usize) -> Option<(MixPlan, MixPlan)>` — tracks `..=at` and `at+1..`, each with its own ways; `None` if either half would be empty.

- [ ] **Step 1: Write failing tests** `rewayed_changes_only_that_way`, `rewayed_into_another_track_is_none`, `split_keeps_each_halfs_ways`, `split_at_the_end_is_none`.
- [ ] **Step 2–4:** run (fail), implement, run `cargo test -p stelly-core mix_edit` (pass).
- [ ] **Step 5: Commit** "A mix's plan with one way changed, or cut in two".

### Task 9: App — the way chooser and blend switch on a gap

**Files:**
- Create: `app/src/ui/dj_ways.rs`
- Modify: `app/src/ui/dj.rs` (`TimelineGap` opens it), `app/src/ui/mix_edit.rs` (`reway`), `app/src/ui/mod.rs`, `app/assets/style.css`
- Test: `app/src/ui/dj_ways.rs` tests (pure helpers)

**Interfaces:**
- Consumes: `backend().mix_ways(..)` (Task 5), `rewayed` (Task 8), `Op::Pick` (Task 6), `Hear`/`HearLine` (`mix_preview`), `key_move`/`tempo_change`/`score_class` (`mix_next`).
- Produces: `#[component] pub fn WayChooser(row: usize, from: i64, to: i64, current: Option<MixWay>) -> Element`; `pub async fn reway(player: Player, group: u64, at: usize, way: MixWay) -> Result<(), String>` in `mix_edit.rs` (goes through the same render-and-`Op::Section` path as the other edits, refused if the way out is already heard); `pub fn choose_way(player: Player, row: usize, way: MixWay)` deciding: row in a mix segment that still follows its plan → `reway`; else → `Op::Pick { from, to, way: Some(way) }`. A blend change is the same way with `blend` set.
- Behaviour: clicking a gap's score opens the chooser under the gap (the existing click still aims the shelf). It lists up to 5 ways from `/api/mix/ways` at the run's tempo (the current render's first track's BPM, or `from`'s own when played plainly): mixes out at m:ss of A, in at m:ss of B, length, tempo change, key move, score, Hear; the current way marked. A three-way switch *bass swap · crossfade · cut* applies to the selected way. A gap whose way out is already heard shows the chooser read-only with "already mixing".

- [ ] **Step 1: Write failing tests** for the pure helpers: `way_line_reads_out_in_and_length` (e.g. out_at (182.0, 214.0), into_at (16.0, 48.0) → "out 3:02 · in 0:16 · 32 s"), `the_current_way_is_marked_by_its_phrases` (same out/into ⇒ current even if score differs), `choose_way_in_a_mix_rewires_the_plan_else_picks` (a function `fn how_to_choose(session: &Session, row: usize) -> Choose { Reway { group, at }, Pick }`).
- [ ] **Step 2: Run** `cargo test -p stelly --lib dj_ways` — fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p stelly --lib` and `cargo check -p stelly`.
- [ ] **Step 5: Commit** "A gap of the DJ view's timeline offers its best few ways and how each is blended, the one chosen played from then on".

### Task 10: App — undo recorded for every edit

Placed before Mix now and pins so those record undo entries from the start.

**Files:**
- Modify: `app/src/ui/mix_edit.rs` (every public edit: `put_next`, `drop_at`, `remove_row`, replace via picker, replan, `reway`), `app/src/ui/player.rs` (`place_at`, `remove_at` callers from the DJ view and queue), `app/src/ui/dj.rs` (`DjControls` gets an *undo* button with the top entry's label as its title, disabled when the stack is empty; shows `undone` text for a few seconds)
- Test: `app/src/ui/mix_edit.rs` tests

**Interfaces:**
- Consumes: `Undo`, `Op::Remember`, `Op::Undo` (Task 6).
- Produces: `pub fn inverse_of_section(session: &Session, group: u64) -> Undo` (the group's current rows and `GroupKind` as an `Op::Section { replace: Some(group) }`, `expect` = the rows the edit will produce), `pub fn inverse_of_place(..)`, `pub fn inverse_of_remove(..)`, `pub fn inverse_of_pick(session, from, to) -> Undo`; each edit sends `Op::Remember` right after its own op succeeds. Labels: "replace <title>", "drop <title>", "put in <title>", "mix in <title>", "replan from <title>", "way into <title>", "mix now", "fill to <title>".

- [ ] **Step 1: Write failing tests** `undoing_a_drop_puts_the_row_and_its_mix_back` (apply edit ops then the inverse to a `Session` in-memory: queue and groups equal the original), `undoing_a_pick_restores_the_previous_pick_or_none`, `undoing_a_reway_restores_the_old_way`.
- [ ] **Step 2–4:** run (fail), implement, `cargo test -p stelly --lib` and `cargo check -p stelly`.
- [ ] **Step 5: Commit** "Every edit from the queue or the DJ view can be undone, last first, from the DJ view's controls".

### Task 11: App — Mix now

**Files:**
- Modify: `app/src/ui/dj.rs` (`NowDeck`: button beside the countdown), `app/src/ui/mix_edit.rs` (`mix_now`)
- Test: `app/src/ui/dj.rs` tests

**Interfaces:**
- Consumes: `/api/mix/ways` with `after` (Task 5), `choose_way` (Task 9), undo (Task 10).
- Produces: `pub const MIX_NOW_LEAD: f64 = 20.0;` (seconds of the playing track's own time a render needs ahead — adjust only after measuring); `pub fn soonest(ways: &[MixWay], position: f64, lead: f64, current: Option<&MixWay>) -> Result<MixWay, NotNow>` with `enum NotNow { Mixing, NothingSoon, NoNext, Earlier }` — the way with the smallest `out_at.0 ≥ position + lead`, ties by score; `Earlier` if it would not mix out before the current way does; `Mixing` when the current way has started; `pub async fn mix_now(player: Player) -> Result<(), String>`.
- Behaviour: the button reads "mix now"; disabled with a title for each `NotNow` ("already mixing", "nothing to mix into soon enough", "nothing after this track", "it mixes out sooner already"). Pressed: asks for the ways from the playing track into the next with `after = position + MIX_NOW_LEAD` at the run's tempo, picks `soonest`, applies it through `choose_way`, records undo "mix now".

- [ ] **Step 1: Write failing tests** `soonest_takes_the_first_way_out_after_the_lead`, `soonest_refuses_when_nothing_is_far_enough` (Review Focus 2), `soonest_refuses_while_mixing`, `soonest_refuses_a_way_later_than_the_current`.
- [ ] **Step 2–4:** run (fail), implement, `cargo test -p stelly --lib`, `cargo check -p stelly`.
- [ ] **Step 5: Commit** "Mix now brings the next track in at the soonest way out that can still be rendered in time".

### Task 12: App — the incoming track's waveform on the Now deck

**Files:**
- Modify: `app/src/ui/waveform.rs` (`MixWave` gains an incoming lane), `app/src/ui/dj.rs` (passes it), `app/assets/style.css`
- Test: `app/src/ui/waveform.rs` tests

**Interfaces:**
- Produces: `pub struct Incoming { pub track_id: i64, pub into_at: (f64, f64), pub ratio: f64 }`, `MixWave(.., incoming: Option<Incoming>)`; `pub fn incoming_span(out_at: (f64, f64), into_at: (f64, f64), ratio: f64, length: f64) -> (f64, f64)` — where in the outgoing track's seconds the incoming lane's drawn audio starts and ends, the incoming track's seconds scaled by `ratio` (it plays `ratio` slower), aligned so `into_at.0` sits under `out_at.0`, clipped to `[0, length]`.
- Behaviour: a second, thinner lane under the outgoing waveform, drawn from the incoming track's peaks (same `mix_peaks` fetch), visible from where the incoming track enters to the end of the outgoing lane, the transition window shaded across both lanes.

- [ ] **Step 1: Write failing tests** `the_incoming_lane_starts_under_the_way_out` (out_at (180,212), into_at (16,48), ratio 1.0, length 300 → starts at 164.0), `a_slowed_incoming_track_is_drawn_longer` (ratio 1.05 stretches its seconds by 1.05), `the_lane_is_clipped_to_the_track`.
- [ ] **Step 2–4:** run (fail), implement, `cargo test -p stelly --lib`, `cargo check -p stelly`.
- [ ] **Step 5: Commit** "The Now deck shows the incoming track under the one playing, lined up over the transition".

### Task 13: App — the shape strip, tempo drift and back to native

**Files:**
- Create: `app/src/ui/dj_shape.rs`
- Modify: `app/src/ui/dj.rs` (strip under the timeline), `app/src/ui/mix_edit.rs` (`back_to_native`), `app/assets/style.css`
- Test: `app/src/ui/dj_shape.rs` tests

**Interfaces:**
- Consumes: `/api/mix/briefs` with `energy` (Task 5), `split` (Task 8), `Op::Pick { way: None }` (Task 6), undo (Task 10).
- Produces: `pub struct Shape { pub bpm: Option<f64>, pub plays_at: Option<f64>, pub camelot: Option<String>, pub energy: Option<f32> }`; `pub fn shape_of(rows: &[i64], briefs: &[MixBrief], tempo_of_run: impl Fn(usize) -> Option<f64>) -> Vec<Shape>`; `pub fn drift(own_bpm: f64, plays_at: f64) -> f64` (percent, signed); `pub async fn back_to_native(player: Player, row: usize) -> Result<(), String>`.
- Behaviour: one cell per timeline track: BPM as it plays (own BPM in the title), key, an energy bar 0–1. Above the strip, "playing at +3.1 % of its own tempo" when |drift| ≥ 0.5 %, with *back to native*: at the gap after the playing track (or the first gap whose way out is not yet heard), mixed queue → `Op::Pick { way: None }`; mix segment → `split` there and queue the tail as its own mix segment (`Op::Section` for the head, `Op::After` for the tail), so the tail renders at its first track's own tempo. Its title says it cuts into the next track.

- [ ] **Step 1: Write failing tests** `drift_is_signed_percent` (`drift(120.0, 123.72)` ≈ 3.1), `a_track_in_a_run_plays_at_the_runs_tempo` (shape_of with tempo_of_run → plays_at = run's tempo folded the way `fold` does for half/double time), `unknown_briefs_leave_cells_empty`.
- [ ] **Step 2–4:** run (fail), implement, `cargo test -p stelly --lib`, `cargo check -p stelly`.
- [ ] **Step 5: Commit** "The DJ view shows the set's tempo, key and energy track by track, how far the run has pulled the playing track off its tempo, and a way back to it".

### Task 14: App — gap status and the longer, foldable timeline

**Files:**
- Modify: `app/src/ui/dj.rs` (`AHEAD = 12`, fold to 3, `Link` gains status), `app/assets/style.css`
- Test: `app/src/ui/dj.rs` tests

**Interfaces:**
- Consumes: `Session::cut_why`, `Session::unfit` (Task 7), the render status (`MixRender::rendered`, already polled for the stream; reuse that poll rather than adding one).
- Produces: `pub enum Ready { Rendered, Rendering, Cut(CutWhy), Plain }`; `pub fn ready(session: &Session, row: usize, rendered: Option<f64>) -> Ready` — a mixed gap is `Rendered` when the stream's `rendered` ≥ the way's end in stream seconds (the next cue's `transition.1`), else `Rendering`. `const FOLDED: usize = 3;` and a fold toggle stored in a `use_signal` (not persisted).
- Behaviour: a dot on each gap (rendered / rendering / cut), the cut's reason in words ("not analysed for mixing", "tempo too far", "no phrases go together", "run too long", "cut here by you"), an *analyse* action for `NotAnalysed(id)` calling the existing `/api/mix/tracks/{id}/analyse` client, and "your pick does not fit here" for `unfit`.

- [ ] **Step 1: Write failing tests** `a_gap_is_rendered_once_the_stream_passes_its_way`, `a_gap_short_of_it_is_rendering`, `a_cut_gap_says_why`, `the_timeline_shows_twelve_or_three_folded`.
- [ ] **Step 2–4:** run (fail), implement, `cargo test -p stelly --lib`, `cargo check -p stelly`.
- [ ] **Step 5: Commit** "The timeline looks twelve tracks ahead, folds to three, and says at each gap whether its transition is ready and why one is a cut".

### Task 15: App — pins

**Files:**
- Modify: `app/src/ui/dj.rs` (`TimelineTrack`: pin toggle), `app/src/ui/queue.rs` (row menu: pin/unpin, pinned mark), `app/src/ui/mix_edit.rs` (drop/replace refuse pinned rows; replan stops at the first pin after the row and fills up to it)
- Test: `app/src/ui/mix_edit.rs` tests

**Interfaces:**
- Consumes: `Op::Pin` (Task 6), `fill` (Task 16 uses the same client; replan-to-pin calls `backend().mix_fill` directly).
- Produces: `pub fn next_pin(session: &Session, after_row: usize) -> Option<usize>`; replan from row r with a pin at p>r → `mix_fill { from: track r, to: track p, between: p - r - 1, like, avoid: played + rows after p }`, the rows p.. kept as they were.
- Behaviour: a pin icon on hover, filled when pinned. Drop and replace are absent from a pinned row's menu and its swipe. Sorting what is upcoming (`Op::Upcoming` from the drawer) keeps pinned rows at their positions.

- [ ] **Step 1: Write failing tests** `a_pinned_row_cannot_be_dropped_or_replaced`, `replan_before_a_pin_fills_up_to_it_and_keeps_it`, `the_sort_keeps_pinned_rows_in_place`.
- [ ] **Step 2–4:** run (fail), implement, `cargo test -p stelly --lib`, `cargo check -p stelly`.
- [ ] **Step 5: Commit** "A track can be pinned: an edit never drops or replaces it, and a replan before it arrives at it".

### Task 16: App — fill between

**Files:**
- Modify: `app/src/ui/mix_edit.rs` (`fill_between`), `app/src/ui/dj.rs` and `app/src/ui/queue.rs` (a pinned row's menu: *fill from here to the next pin*, also offered from the playing track when a pin follows)
- Test: `app/src/ui/mix_edit.rs` tests

**Interfaces:**
- Consumes: `backend().mix_fill` (Task 5), `next_pin` (Task 15), undo (Task 10).
- Produces: `pub async fn fill_between(player: Player, from_row: usize, to_row: usize) -> Result<(), String>` — `between = max(1, to_row - from_row - 1)`, `like` from the mix segment around `from_row` if any, `avoid` = the queue's other tracks; the result goes in as a mix segment (`Op::Section` with `GroupKind::Mix`) in place of the rows between, the two pinned tracks kept; refused with "no way there from here" on 422 (Review Focus 5), queue untouched; records undo "fill to <title>".

- [ ] **Step 1: Write failing tests** `fill_asks_for_as_many_as_lie_between_at_least_one`, `fill_carries_the_surrounding_mixs_like`, `a_refused_fill_leaves_the_queue` (with a fake backend as other `mix_edit` tests do).
- [ ] **Step 2–4:** run (fail), implement, `cargo test -p stelly --lib`, `cargo check -p stelly`.
- [ ] **Step 5: Commit** "The tracks between two pinned ones can be planned anew to arrive at the second".

### Task 17: Docs, stelly-mix tag, and the release dependency

**Files:**
- Modify: `docs/queue-plan.md` (a "DJ controls" section in its existing voice: ways per gap and blends, mix now and its lead, the shape strip and back to native, gap status, undo semantics, pins and fill), `dj.rs` module comment (new parts of the view), `Cargo.toml` (remove the `[patch]`), `server/Cargo.toml` (`tag = "v0.8.0"`)

- [ ] **Step 1:** Write the docs and module comment.
- [ ] **Step 2:** Run the full suites: stelly-mix `cargo test && cargo clippy --all-targets`; Stelly `cargo test -p stelly-core -p stelly-server && cargo test -p stelly --lib && cargo clippy --workspace --all-targets`.
- [ ] **Step 3:** **Ask the user** before pushing stelly-mix `per-way-blend`, opening its PR, and tagging `v0.8.0`. Until they agree, keep the `[patch]` and stop here.
- [ ] **Step 4:** Once tagged: drop the `[patch]`, set the tag, `cargo update -p stelly-mix`, rerun Step 2.
- [ ] **Step 5: Commit** "The queue plan describes the DJ view's controls; Stelly builds on stelly-mix 0.8.0".
