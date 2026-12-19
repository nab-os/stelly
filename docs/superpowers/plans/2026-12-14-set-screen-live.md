# Set Screen, Part 1: Live — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the DJ view with a Set screen whose Live tab shows Now/Next decks, the next three transitions as smooth/ok/risky, and big controls (Auto, calmer/hold/more energy, mix now, request, undo), backed by automatic locks and two server keepers (Auto and Steer); Prep keeps today's tools, cleaned up.

**Architecture:** Core gains locks, the lock horizon, levels, `auto`/`steer` session state, a steered energy walk, and `undo_of` (moved from the app) so the server can make labelled undoable edits. The server gains two keepers beside `endless` and `mixer`: `auto` (replaces an unlocked track whose way in is risky) and `steer` (reshapes the unlocked stretch ahead). The app gains `ui/live.rs`, `View::Dj` becomes the Set screen with a Prep/Live tab, and Prep loses the controls the spec removes.

**Tech Stack:** Rust 2021; Stelly workspace `core` (stelly-core), `server` (axum), `app` (Dioxus 0.7). No stelly-mix change.

**Spec:** `docs/superpowers/specs/2026-12-14-set-screen-live-design.md`. Its "Decided with Sasha" and "Calls" sections are binding.

## Global Constraints

- Branch `set-live` in worktree `/home/sasha/Documents/repos/stelly/.claude/worktrees/queue`. Never push.
- Commits: one line, no trailers, the repo's prose voice (a sentence saying what now happens); the plan's message verbatim.
- New session fields: `#[serde(default)]`, skipped when empty or false, placed after `queue` like `crate_tracks`. New ops and recipes must not break older builds' reads: `Recipe::Other` and `GroupKind::Other` already catch unknowns.
- Never change heard audio: every change goes through `Session::refuses`, `MixSegment::open_from` and render takeover; keepers never touch rows at or before the lock row.
- Every edit the listener makes goes through `player::commit_undoable` (`Op::Edit`). Every edit a keeper makes goes through `Playback::edit` (Task 3) with a label.
- Values: smooth ≥ 0.5, ok ≥ 0.35 (`stelly_mix::set::MIN_TRANSITION`), risky below or a cut or a failed render; `LOCK_AHEAD = 600.0` s; `STEER_AHEAD = 1200.0` s; steer step ±0.1 energy percentile per track (clamped to 0.02..0.98); hold keeps within ±0.05 of the start's energy.
- Copy: buttons read exactly *Auto*, *calmer*, *hold*, *more energy*, *mix now*, *request…*, *undo*; levels *smooth* / *ok* / *risky*; the queue chip *Set ▸*; the tabs *Prep* / *Live*; the offer *Mix this queue*.
- Tests: `cargo test -p stelly-core -p stelly-server`, `cargo test -p stelly --lib`, `cargo clippy --workspace --all-targets -- -D warnings`.

## Review Focus

1. **A keeper edit landing while the listener edits the same rows** (another device, or the listener's own request): the later one is refused as stale, nothing is lost, and the keeper tries again on the next change rather than looping. Test in Task 6 and Task 7.
2. **Steer or Auto near the end of a track that is mixing out**: rows up to and including `index + 1` while mixing out are never touched. Test in Task 1 (`lock_row`) and Task 7.
3. **Undo after a keeper edit**: the undo button undoes the keeper's edit first, labelled; the listener's earlier edit is then undone or refused with its reason, never silently dropped. Test in Task 3.
4. **Auto finding no better track**: it leaves the cut standing, remembers the pair, and does not ask again until the queue or the row playing moves. Test in Task 6.
5. **An older app reading a session with `auto`, `steer`, `locked`, `steered_to` and `Recipe::Steer` groups**: it reads the session (unknown recipe as `Other`). Test in Task 2.

---

### Task 1: Core — locks and the lock row

**Files:** Modify `core/src/session.rs`. Test: same file.

**Interfaces — Produces:**
- `Session::locked: Vec<i64>`: track ids put in by hand. It is added to when a device (`from != 0`) applies `Op::Place`, or `Op::PlayNext`/`Op::Append` carrying exactly one track. It is pruned in `forget_unqueued`.
- `pub const LOCK_AHEAD: f64 = 600.0;`
- `Session::lock_row(&self, position: f64) -> usize`: the last row that is locked by time. That is the greatest of three: `index + 1` (`index + 2` while `mixing_out()`), and the last row that starts within `LOCK_AHEAD` seconds of `position`, by `length()`. It is clamped to `queue.len() - 1`.
- `Session::is_locked(&self, row: usize, position: f64) -> bool`: true when `row <= lock_row`, when the track is in `locked` or `pins`, or when it is the `from` or `to` of a pick.

- [ ] Step 1: Write the tests.
  - `a_track_placed_by_a_device_is_locked`: `Place` from 7 locks it. The same op from 0 (the server) does not.
  - `play_next_of_one_track_locks_it_but_an_album_does_not`
  - `the_lock_row_reaches_ten_minutes_ahead`: rows of 240 s each, position 0, index 0, so `lock_row == 2`.
  - `the_lock_row_is_never_before_next`
  - `the_lock_row_covers_the_track_being_mixed_into`
  - `pins_and_picks_lock_their_tracks`
  - `a_locked_track_that_leaves_the_queue_is_forgotten`
- [ ] Step 2: Run `cargo test -p stelly-core lock`. Expect it to fail to compile.
- [ ] Step 3: Implement it next to `pins`. The field goes after `pins` with `skip_serializing_if = "Vec::is_empty"`.
- [ ] Step 4: Run `cargo test -p stelly-core -p stelly-server`. Expect it to pass.
- [ ] Step 5: Commit "A track put in by hand is locked, and so is what plays in the next ten minutes".

### Task 2: Core — Auto, Steer, levels and the steered walk

**Files:**
- Modify `core/src/session.rs`, `core/src/mixing.rs`, `core/src/api.rs` (Recipe), `core/src/paths.rs`, `core/src/energy.rs`.
- Tests go in the same files.

**Interfaces — Produces:**
- `#[serde(rename_all = "kebab-case")] pub enum Steer { Calmer, Hold, More }`, in `session.rs`.
- Session fields `auto: bool` (default false, skipped when false), `steer: Option<Steer>`, and `steered_to: Option<i64>` (the track id of the last row steered so far).
- `Op::Auto { on: bool }` sets `auto`, and sets `endless` to the same value. `Op::Steer { steer: Option<Steer> }` sets `steer` and clears `steered_to`. `Op::Steered { to: i64 }` sets `steered_to`. None of these address rows, and none go on the undo allow-list. `Auto` and `Steer` count as `edits()`.
- In `mixing.rs`:
  - `pub enum Level { Smooth, Ok, Risky }`
  - `pub const SMOOTH_FROM: f64 = 0.5; pub const OK_FROM: f64 = 0.35;`
  - `pub fn level(way: Option<&MixWay>, cut: Option<CutWhy>) -> Level`
  - `pub fn level_why(way: Option<&MixWay>, cut: Option<CutWhy>) -> Option<&'static str>`. It returns words for *ok* or *risky*: "key clash" when `key_steps` > 2, "tempo ±N%" when `|ratio − 1|` > 0.04, and otherwise the cut's words, reusing the wording of `dj::cut_words`. Move that wording into core as `CutWhy::words()`, and have the app call it.
- `Recipe::Steer { seed: i64, steer: Steer, from_energy: Option<f32> }` in `api.rs`.
- `energy::steered_targets(start: f32, steer: Steer, count: usize) -> Vec<f32>`. Step k (from 1) is `start ± 0.1·k` for calmer and more, clamped to 0.02..0.98, and `start` for hold.
- `Navigator::steered(&self, seed: i64, steer: Steer, from_energy: Option<f32>, count: usize, artist_penalty: f32, history: &History, energy: &[f32], c: &Constraints) -> Vec<Step>`. It is the wave's walk with `steered_targets` in place of `energy::targets(shape, …)`, starting after the seed (the seed is not included). `from_energy` defaults to the seed's energy. For hold, a step whose energy is more than 0.05 off is penalised with the wave's pull doubled.

- [ ] Step 1: Write the tests.
  - `auto_on_makes_the_queue_endless_and_off_stops_it`
  - `steer_clears_how_far_it_had_steered`
  - `a_session_with_auto_and_steer_reads_in_an_older_shape`: deserialize into a struct without these fields, as the `GroupKind::Other` test does. This is Review Focus 5.
  - `levels_follow_the_thresholds`: 0.5 is smooth, 0.49 and 0.35 are ok, 0.34 is risky, a cut is risky, `RenderFailed` is risky.
  - `level_why_names_a_key_clash_and_a_tempo_jump`
  - `steered_targets_climb_fall_or_hold_and_stay_in_range`
  - `a_steered_walk_rises_for_more_energy` (in `paths.rs`): on a synthetic space, the mean energy of the last third is greater than that of the first third.
  - `an_unknown_recipe_still_reads_as_other`
- [ ] Step 2: Run the tests. Expect them to fail to compile.
- [ ] Step 3: Implement it, keeping `Navigator::wave` and `Navigator::steered` sharing their walk through one private helper that takes the targets.
- [ ] Step 4: Run `cargo test -p stelly-core -p stelly-server`. Expect it to pass.
- [ ] Step 5: Commit "The session can be on Auto and steered calmer, level or higher, and a walk can follow that".

### Task 3: Core + server — undo made in core, and edits by the server

**Files:**
- Move `undo_of` and its private helpers (`applied`, the `inverse_of_*` functions) from `app/src/ui/mix_edit.rs` to `core/src/mix_edit.rs`, and re-export them in the app so its call sites do not change.
- Modify `server/src/playback.rs`.
- Tests: `core/src/mix_edit.rs` (move the existing `undo_of` tests with it) and `server/src/playback.rs`.

**Interfaces — Produces:**
- `stelly_core::mix_edit::undo_of(session: &Session, op: &Op, label: String) -> Option<Undo>`, with no change in behaviour.
- `Playback::edit(&self, op: Op, label: String, queue_version: u64) -> bool`. It computes `undo_of` on the current snapshot, applies `Op::Edit { edit: op, undo }` from device `0`, publishes, and returns whether the queue changed. It is refused (returns `false`) when `queue_version` is stale.

- [ ] Step 1: Write the tests.
  - `a_server_edit_is_undone_first_and_says_so`: a device edit, then a server `edit` labelled "Auto replaced X". `undo_top == "Auto replaced X"`. One `Op::Undo` reverts the server edit, and the device's edit is then on top. This is Review Focus 3.
  - `a_stale_server_edit_changes_nothing`
- [ ] Step 2: Run them. Expect them to fail.
- [ ] Step 3: Do the move (a pure refactor), then add `Playback::edit`.
- [ ] Step 4: Run `cargo test -p stelly-core -p stelly-server` and `cargo test -p stelly --lib`. Expect both to pass.
- [ ] Step 5: Commit "The server can make an edit that is undone like a listener's, under its own label".

### Task 4: Server — the steered recipe, and the endless keeper following Steer

**Files:**
- Modify `server/src/routes.rs` (`generate_for`: `Recipe::Steer` loads the energy axes as `Recipe::Wave` does, and calls `Navigator::steered`).
- Modify `server/src/endless.rs` (`carry_on`).
- Modify `core/src/session.rs` (`Recipe::carried_on` for `Steer`: it goes on from the last track with the same steer and no `from_energy`).
- Tests: `server/src/endless.rs`.

**Interfaces — Consumes:** Task 2's `Recipe::Steer` and `Session::steer`.

**Behaviour:** When `session.steer` is `Some` and the keeper carries on by generating, it asks for `Recipe::Steer { seed: onward.from, steer, from_energy: None }` instead of the onward recipe. A mix carried on is unchanged, and Task 7 reshapes it.

- [ ] Step 1: Write the tests (with the fake `Hands`).
  - `an_endless_queue_on_steer_asks_for_a_steered_list`
  - `without_steer_it_carries_on_as_before`
- [ ] Step 2: Run them, then implement, then run `cargo test -p stelly-server`. Expect a pass.
- [ ] Step 3: Commit "What an endless queue adds follows the way it is steered".

### Task 5: Core + server — render as far as the furthest lock

**Files:** Modify `core/src/mixing.rs` (`lay_out`) and `server/src/mixer.rs` (`Laid`). Tests: same files.

**Behaviour:** `lay_out` reaches the further of `HORIZON`, the row of `plan_until`, and the last row that `is_locked` by track (locked, pinned or picked). The mixer re-lays when `locked` changes. Prep's *render ahead* button goes away in Task 9, because this does its job.

- [ ] Step 1: Write the tests.
  - `lay_out_reaches_the_furthest_locked_track`
  - `the_mixer_lays_out_again_when_a_track_is_locked`
- [ ] Step 2: Run them, then implement, then run the core and server tests. Expect a pass.
- [ ] Step 3: Commit "A mixed queue is rendered as far as the furthest track put in by hand, pinned or picked".

### Task 6: Server — the Auto keeper

**Files:**
- Create `server/src/auto.rs`.
- Modify `server/src/main.rs` (the `mod` line) and `server/src/routes.rs`, starting it where `endless::keep` and `mixer::keep` are started (line ~406).
- Modify `server/src/playback.rs`: `claim_auto`/`release_auto`, as the keeper and mixer claims work.
- Tests: `server/src/auto.rs`.

**Interfaces:**
- Consumes `Session::is_locked`, `lock_row`, `mixing::level`, `Playback::edit` and `bridges::between`.
- Produces `pub fn keep(state: AppState, user_id: i64)`, and a testable core `async fn run(playback: &Playback, hands: &impl AutoHands)` with `trait AutoHands { fn bridge(&self, before: i64, after: Option<i64>, exclude: Vec<i64>) -> impl Future<Output = Option<(RemoteTrack, f64)>> + Send; }`. It returns the best track between `before` and `after`, with its combined score from `bridges::between` and `bridges::combined`.

**Behaviour:**
- On each session change, while `auto` is on, look at the rows after `lock_row(position)` that start within `STEER_AHEAD`.
- For each row `r` whose way in from `r − 1` is *risky* by `level`, where `r` is not locked and the cut's reason is not `Picked` or `Playing`, ask `bridge(queue[r−1], queue.get(r+1))`, excluding every queued id.
- If the score is at least `OK_FROM`, call `Playback::edit(Op::Place { track, at: r, replace: true }, format!("Auto replaced {}", old.title), queue_version)`.
- Fix at most one row per change, the earliest first.
- Remember the pairs `(queue[r−1].id, queue[r].id)` that found nothing or were refused, until `queue_version` or `index` moves.
- Stop when `auto` turns off.

- [ ] Step 1: Write the tests (with a fake `AutoHands` and a real `Playback`).
  - `auto_replaces_an_unlocked_track_whose_way_in_is_risky`
  - `auto_leaves_a_locked_track_alone`
  - `auto_never_touches_the_lock_row_or_before`
  - `auto_with_nothing_better_leaves_the_cut_and_does_not_ask_again` (Review Focus 4)
  - `a_stale_auto_edit_is_dropped_and_tried_on_the_next_change` (Review Focus 1)
  - `auto_off_changes_nothing`
- [ ] Step 2: Run them, then implement, then run `cargo test -p stelly-server`. Expect a pass.
- [ ] Step 3: Commit "On Auto, the server swaps a track it cannot mix into well for one it can, while there is time".

### Task 7: Server — the Steer keeper

**Files:**
- Create `server/src/steer.rs`.
- Modify `server/src/main.rs`, `server/src/routes.rs` (start it beside the others) and `server/src/playback.rs` (claims).
- Tests: `server/src/steer.rs`.

**Interfaces:**
- Consumes `Recipe::Steer`, `Op::Fill`, `Op::Steered`, `is_locked`, `lock_row` and `Playback::edit`.
- Produces `pub fn keep(state: AppState, user_id: i64)`, and `async fn run(playback: &Playback, hands: &impl SteerHands)` with `trait SteerHands { fn walk(&self, recipe: Recipe, count: usize, exclude: Vec<i64>) -> impl Future<Output = Vec<RemoteTrack>> + Send; }`.

**Behaviour:**
- While `steer` is `Some`, take the window: rows after `lock_row(position)` that start within `STEER_AHEAD`, and after the row holding `steered_to` if there is one.
- Split the window into maximal runs of unlocked rows. Each run is bounded by row `a` (locked, or the lock row) and row `b` (locked, or the end of the window plus one).
- For each run, walk `count = b − a − 1` tracks from `queue[a]` with `from_energy` set to the energy the steer reached so far. Apply `Playback::edit(Op::Fill { from: a, to: b, tracks, kind: None }, format!("Steer: {}, {} tracks", words, count), queue_version)`.
- Then `Op::Steered { to: last steered id }` from 0.
- A run at the end of the queue with no `b` uses `to = queue.len()`; if `Op::Fill` does not take that, use `Op::Upcoming` on the tail.
- With `auto` off it never lengthens the queue (`count` equals the number of rows replaced).
- A stale edit is dropped and tried on the next change.

- [ ] Step 1: Write the tests.
  - `steer_reshapes_the_unlocked_rows_ahead_in_one_labelled_edit`
  - `steer_keeps_locked_rows_where_they_are`
  - `steer_never_touches_the_lock_row_or_before` (Review Focus 2)
  - `a_lit_steer_carries_on_as_the_night_moves`: move the position on by 5 min, and only the newly reached rows are steered.
  - `steer_with_auto_off_keeps_the_queue_length`
  - `steer_off_stops`
  - `a_stale_steer_edit_is_tried_again` (Review Focus 1)
- [ ] Step 2: Run them, then implement, then run `cargo test -p stelly-server`. Expect a pass.
- [ ] Step 3: Commit "A steered night keeps reshaping the next twenty minutes calmer, level or higher, around what is locked".

### Task 8: App — the Live tab

**Files:**
- Create `app/src/ui/live.rs` (the `mod` line goes in `app/src/ui/mod.rs`).
- Modify `app/src/ui/dj.rs`: `DjScreen` becomes the Set screen, with `static TAB: GlobalSignal<Tab>`, `enum Tab { Prep, Live }`, defaulting to `Live`. The old body is the Prep tab.
- Modify `app/src/ui/player.rs`: `set_auto(player, on)` and `set_steer(player, Option<Steer>)`, both plain `commit`. Also `request(player, track)` (below).
- Modify `app/assets/style.css`.
- Tests: `app/src/ui/live.rs`.

**Interfaces — Produces:**
- `pub struct ComingUp { from: RemoteTrack, to: RemoteTrack, row: usize, at: Option<f64>, level: Level, why: Option<&'static str> }`
- `pub fn coming_up(session: &Session, position: f64, n: usize) -> Vec<ComingUp>`: the `n` transitions after *Next*'s way in. The way and cut come from the mixed run or mix segment, as `dj::link` reads them; `at` comes from `dj::mix_times`.
- `pub enum NextState { Ready, Rendering, Cuts(&'static str) }` and `pub fn next_state(session: &Session, rendered: Option<f64>) -> NextState`, built on `dj::ready`.
- `pub fn needs_mixing(session: &Session) -> bool`: false when `mixed` is on, or when the playing row is in a mix segment.
- `pub fn request_spot(session: &Session, position: f64, fits: &[(usize, f64)]) -> (usize, bool)`. It takes each candidate row with its combined score, as `/api/mix/fits` scores the gaps after `lock_row` within `STEER_AHEAD`. It returns the row to place at and whether it mixes (the best score is at least `OK_FROM`). Otherwise it returns `lock_row + 1` and `false`.

**Screen** (option A of the mockup):
- The *Now* deck is today's `NowDeck`, with the incoming lane and countdown.
- The *Next* deck shows the title, artist, tempo, key and `NextState` in words ("✓ ready", "rendering…", or the reason).
- *Coming up* shows three lines: "Silence → Spirit Estuary · 23:13 · risky: key clash". A tap sets `TAB` to Prep and `AIM` to that gap.
- The controls row has *Auto* (lit when on), *calmer / hold / more energy* (one lit, pressing the lit one turns it off), *mix now* (today's `MixNow`, with its `NotNow` reason as visible text beside it, not only a tooltip), *request…*, and *undo* (labelled with `undo_top`, hidden when the stack is empty).
- *request…* opens the existing search box component inline. Choosing a track calls `/api/mix/fits`, then `request_spot`, then `commit_undoable(Op::Place { at, replace: false })`, which locks it. It says "plays at HH:MM, after X", adding " — cut in, nothing mixes there" when it does not mix.
- When `needs_mixing`, Live shows only the decks and one *Mix this queue* button, which sends `Op::Mixed { on: true }`.
- Phone (narrow layout): the decks stack, *Coming up* sits below them, and the controls form a grid with targets at least 48 px high, at the bottom.

- [ ] Step 1: Write the tests.
  - `coming_up_lists_the_three_after_next_with_their_levels`
  - `a_cut_reads_as_risky_with_its_reason`
  - `next_state_says_why_it_cuts`
  - `a_queue_in_a_mix_segment_needs_no_mixing_even_unmixed`
  - `a_request_goes_where_it_mixes_best_after_the_lock_row`
  - `a_request_that_fits_nowhere_goes_after_the_lock_row_as_a_cut`
- [ ] Step 2: Run `cargo test -p stelly --lib live`. Expect a failure.
- [ ] Step 3: Implement the functions, then the components.
- [ ] Step 4: Run `cargo test -p stelly --lib` and clippy. Expect both to pass.
- [ ] Step 5: Check by hand in the headless trial: build `cargo build --release -p stelly`, run it, and screenshot Live with the queue mixed and with it unmixed. The decks, Coming up and controls should all be readable at 1600×1000 and at 420×900.
- [ ] Step 6: Commit "The Set screen's Live tab: what plays, what comes and whether it is fine, and the controls to steer the night".

### Task 9: App — Prep cleaned up, the queue hidden, *Set ▸*

**Files:** Modify `app/src/ui/dj.rs`, `dj_ways.rs`, `dj_shelf.rs` (no longer mounted), `dj_shape.rs`, `onward.rs`, `queue.rs` and `app/src/ui/mod.rs` (the shell hides the queue panel while `View::Dj` shows). Tests: `app/src/ui/dj.rs`.

**Removals from the screens.** The code that Prep part 2 will need stays, unmounted:
- the `mixed` and `cut` chips in `DjControls`
- the plan marks (`planned_words`) and *keep N as planned* (`keep_op` UI)
- *rehearse*, the `RenderAhead` component and *back to native*
- the *end at* field
- the candidates shelf (*Out of X*)

**Replacements:**
- Scores shown as numbers in the ways chooser, the gaps, the picker and the crate become *smooth / ok / risky* via `mixing::level`.
- An onward count shows only as "dead end" when it is 0.
- The queue head's chip reads *Set ▸*.

**Tests:**
- `a_gap_shows_a_level_not_a_score`: the gap's words come from `level`.
- `an_onward_count_shows_only_as_a_dead_end`
- [ ] Step 1: Write those tests and run them. Expect a failure.
- [ ] Step 2: Make the removals and replacements.
- [ ] Step 3: Run `cargo test -p stelly --lib` and clippy. Expect both to pass.
- [ ] Step 4: Check by hand in the headless trial: Prep shows no `mixed` or `cut` chips, no numbers, and no queue panel; the queue panel comes back outside the Set screen.
- [ ] Step 5: Commit "Prep keeps the timeline, the ways, the picker, pins and the crate, in words rather than scores, and the queue steps aside while the Set screen shows".

### Task 10: Measure, document, finish

**Files:** Modify `app/src/ui/dj.rs` (`MIX_NOW_LEAD` if the measurement says so), `core/src/session.rs` (`LOCK_AHEAD` likewise) and `docs/queue-plan.md`.

- [ ] Step 1: On the trial server (`~/stelly-dj-try`, `127.0.0.1:7701`), time 10 transition renders from the server log or `/api/mix/render/{key}` status, from asking to ready. Set `MIX_NOW_LEAD` to the 90th percentile plus 5 s. Keep `LOCK_AHEAD` at 600 s unless the renders take more than a minute. Write the measured numbers in the constant's doc comment.
- [ ] Step 2: Update `docs/queue-plan.md`. Add a "Set screen: Live" section in the existing voice covering Live, locks, Auto, Steer and request. Mark the DJ view's removed controls as moved or gone. Add a row to the Steps table with PR `set-live`.
- [ ] Step 3: Run `cargo test -p stelly-core -p stelly-server`, `cargo test -p stelly --lib` and `cargo clippy --workspace --all-targets -- -D warnings`. Expect all to pass.
- [ ] Step 4: Commit "Mix now's lead measured against the server's renders, and the queue plan describes the Set screen's Live tab".
