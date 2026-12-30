# A set on one page: build plan

**Goal:** one page for a set (night on top; To do, My tracks, Plan) in place of Brief, Build, Check and Ready.

**Architecture:** the app only (`app/src/ui/prep/`, `app/assets/style.css`). The parts that work are moved, not rewritten: `Timeline`, `MyTracks`, `ChosenEditor`, `Suggested`, `rehearse::OnStep`, `CopyButton`, `DjExport`, `StartButton`, `Prepping`. The server and stored sets do not change.

**Spec:** `docs/superpowers/specs/2026-12-29-set-one-page-design.md`. It decides wherever this plan is silent. Its two tables are the list of cases to test.

## Constraints

- Every edit goes through `Prepping`, so it is undone as today. A fix never touches a track of the person's.
- Phone below 901 px wide, computer from 901 px, as in the rest of the stylesheet. Side by side only when the page itself has room for two columns of 360 px; else tabs, on the computer too.
- Touch targets 44 px on the phone. Colours, radii and sheets as the stylesheet has them (`.sheet-over`, `.sheet`); nothing new where there is one.
- Words: Feel, Energy, My tracks, Stelly's pick, smooth, ok, risky, mixing, mixed. Never Brief, Build, Check, Ready, vibe, curve, render on screen. No dash as punctuation.
- Old servers: no fixes means lines without a suggestion and no Fix button; no rehearsal means its button is not there.

## Watch for

1. A set changed on another device while a sheet is open on a place that no longer exists: the sheet closes, or goes to the next place, and never acts on the old one.
2. A suggestion that comes back for an older revision: dropped, never kept.
3. Keep pressed twice quickly, or on two lines sharing a track: the second does nothing wrong and is said.
4. The phone's Back: closes the sheet, then leaves the set. Never both.
5. 60 places on a slow server: three asked at a time, stopped when the set is left or changed.

Each has its test in the task named beside it: 1 and 4 in task 3, 2, 3 and 5 in task 2.

## Task 1: the page

Files: create `prep/page.rs`; rename `steps.rs` to `left.rs`; modify `mod.rs`, `dj.rs`, `sets.rs`, `style.css`.

- `pub enum Tab { Todo, Mine, Plan }`, `pub static TAB: GlobalSignal<Option<Tab>>`, `pub fn lands_on(doc: &SetDoc) -> Tab`: Plan with no tracks, else Todo, without waiting for the summary.
- `ToCheck::Length { short: bool, minutes: u32 }`, from the summary's `short_by` and `over_by`, so the count, Ready and the list of sets agree. `to_check` ends sorted by where each is in the night, those without a time last. `ready_done` as it is.
- `pub fn state_words(doc, summary, left: &[ToCheck]) -> String`: the one thing after the slot and the size. Order: can't mix, can't play, short or over, risky, mixing 40%, ready; "checking…" without a summary.
- `SetPage { doc }`: head (name, ⋯, Undo when there is one, Start lit by `ready_done`), line, night with one `use_night`, the bar for what runs, the tabs with counts, then for now `CheckStep`'s list, `MyTracks`, and Brief's parts inside the tabs.
- The night sticks to the top of its scroller, except below 600 px of height.
- `CHOOSE_ON_OPEN` and `check_transition` lead to Todo with that place chosen.
- Tests: `lands_on`; `state_words` for each state; the order of `to_check`; `ready_done` false when short; the count, `ready_done` and the list's "ready" agree over a table of summaries.

## Task 2: To do

Files: create `prep/todo.rs`; modify `fixing.rs`, `page.rs`, `style.css`.

- `pub enum Suggest { Looking, Keep(Fix), Open(String) }` and `pub fn suggest_of(answer: &Answer) -> Suggest`: Keep for the first of `fixes`; Open with why for only `costly`, or none.
- `pub async fn suggestions<S: SetStore>(store: &S, doc: &SetDoc, places: Vec<FixAt>, told: impl FnMut(FixAt, Suggest))`: three at a time, in the order of the night; ends at the first `Stale`. Kept by set and revision, so that going to another tab does not ask again.
- `pub struct Line { item: ToCheck, at: Option<String>, what: String, under: String, does: Does }`, `pub enum Does { Keep(Fix), Open, Done(u32), Plan, Nothing }`, `pub fn line_of(...) -> Line`: the spec's table, row by row.
- "Fix N for me": N is the number of `Does::Keep`. `fix_all` stays as it is.
- Under the list: "N left as they are", the notes done, the count off the feel. "Nothing left to do" with its three lines, Keep a copy here and Export.
- Tests: each row of the table; N; the store asked three at a time (count those under way in `Fake`); a stale answer drops them all; Keep twice; two lines sharing a track.

## Task 3: a place

Files: create `prep/place_sheet.rs`; modify `page.rs`, `editor.rs`, `timeline.rs`, `mod.rs`, `style.css`.

- `pub enum Looked { Place(ToCheck), Between(i64), Track(i64) }`, `pub static LOOKED: GlobalSignal<Option<Looked>>`, taking over from `CHOSEN`, `BLOCK` and `check::LOOKED` where they meant the same.
- `pub fn next_place(left: &[ToCheck], was: &ToCheck, was_at: usize) -> Option<ToCheck>`: after an edit, the one now at that index, or the last, or none.
- `PlaceSheet { doc, night, left }`: sheet on the phone, panel over My tracks on the computer. Keep it, Hear it, Other tracks, Edit by hand (the `Editor`, full height), Leave it as it is, previous, next, close. The night zooms to about 20 min around it on the phone and back on closing.
- Escape and Back close it, as the player's sheets do (`playing.rs`).
- Tests: `next_place` at the start, middle and end; watch-for 1 and 4; a silence has no Leave it as it is.

## Task 4: Plan and My tracks

Files: rename `brief.rs` to `plan.rs`; modify `crate_panel.rs`, `build.rs` (its words move to `plan.rs`), `page.rs`, `style.css`.

- One button, `build_words(doc) -> (&'static str, Option<String>)`: its name, and why it is off. `since_words` says energy, styles and feel. A dot on the tab when it says something.
- "Your 8 tracks stay. Stelly picks the others again, and you can undo it."
- My tracks: cover, time or "anywhere", without a place first with why, "2 not in the night yet" with Rebuild, the empty words.
- On the computer Plan is a panel opened by a button in the head.
- Tests: `build_words` and `since_words`; the order of My tracks; the count not in the night.

## Task 5: what runs

Files: modify `mod.rs`, `page.rs`, `undo.rs`, `style.css`.

- `pub enum Runs { Building(f32), WaitingForServer(String), Built(Changed), Failed(String), Offline { copy: bool } }`, `pub fn runs(...) -> Option<Runs>`: one bar above the tabs.
- A build asked for during a move or a fix waits for `SAVING` instead of being refused as changed elsewhere. A build that fails with its set closed is told by `Prepping::tell`.
- "Changed on another device, so this is the new version." replaces `CHANGED_ELSEWHERE`'s words; code that compares it keeps comparing the constant.
- Undo after a Fix all cut short by another device, as `Made` does for a move.
- Tests: each row of the spec's second table; a build asked during a move runs after it on the moved set; a failed build of a closed set is told; the undo of a fix cut short.

## Task 6: the old steps out

Files: delete `check.rs`, `checks.rs`, `ready.rs`, `build.rs`, and in `style.css` what only they used; modify `PRODUCT.md`, `README.md`, `docs/queue-plan.md`, `tour.rs` where they name the steps.

- Then `grep -rniE "brief|\bstep\b" app/src/ui/prep` shows only what is about something else.
- Pictures of the readme taken again in the lab.

## After

The checks of the repo, a review of the whole branch by someone who did not write it, the spec's checks by hand in the lab on the phone and the computer with pictures, the presses counted against 2.26.0. Then ask before pushing.
