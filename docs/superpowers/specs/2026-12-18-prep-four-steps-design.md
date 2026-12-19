# Set prep in four steps — design

Date: 2026-12-18 · Branch base: `set-live` · Mockups: https://claude.ai/artifact/8AhNJwsFqiMvs4GaidykNT (private to the user)

## Why

Prep works but is hard to read and slow to finish. Click-throughs (2026-12-15/17) showed:

- Eight words for one idea (crate, pin, lock, open, anchor, seam, "drawn by hand", "crate only"). They all answer *which tracks are mine and which can Stelly change*.
- No single place says when a set is done; readiness is spread over the header, the sets list and Live, worded differently.
- Fixing is hunting: find a risky spot, open it, judge, swap by hand, one at a time. Some spots can't be fixed by one swap at all (e.g. a 5% tempo gap to the next track).
- You can't listen through a set without taking over the live queue ("Start set" replaces it and starts "where the clock says").

Goal: a DJ goes from an empty set to a gig-ready one with few decisions, always knowing what's left, and can listen to it before the night.

## Goals

1. One set screen with four steps across the top — **Brief · Build · Check · Ready** — and **Live** beside them.
2. A **checklist row** on every step: fits the slot · risky count · tracks that can't play · rendered · offline copy. Each item links to where it's fixed.
3. **My tracks**: one list replaces crate/pin/lock/anchor in the UI. Each track is *anywhere* or *at HH:MM* (approximate, as anchors are today). Everything else is *Stelly's pick*.
4. **Build**: one button (Build the night / Rebuild); timeline shows mine (accent) vs Stelly's picks (neutral) vs needs a look (red); a summary of what the last build changed, with undo.
5. **Check**: a **To check** list (risky transitions, unplayable tracks, the user's listening notes). The selected item shows a **suggested fix with its result** (keep / hear it / other fixes / edit by hand). **Fix all I can** applies every fix that doesn't touch the user's tracks, straight away, each one undo step, then says "fixed N · M need you".
6. **Listen**: play the rendered night in a player of its own that never touches the session queue: from the top, from any spot, or **transitions only** (≈20 s per transition). Playhead on the timeline. **Note here** (key N) drops a note at the playhead; notes join the To check list.
7. **Ready**: all checks, big **Start this set**, export / download the mix / listen again; Stelly re-checks the evening before and says if a track disappeared.

## Non-goals

- Changing how drafting chooses tracks, beyond what suggested fixes need.
- The gig view redesign of Live (separate piece; Ready just links to it).
- Making the offline copy itself (part 3 of the plan). Until it exists the checklist shows that item as not available rather than failing.
- Multi-user / sharing.

## Anti-goals (would make this a failure even if it works)

- A fix or Fix all that moves, removes or re-times one of the user's tracks without asking.
- Listening that changes or pauses-and-forgets the live session queue, or plays at the gig by accident.
- The checklist saying ready when it isn't (render, playability and risk must be real, same rules as Live's readiness label).
- More concepts on screen than today.

## Constraints

- Builds on what exists: `SetDoc` (crate_tracks with anchors, tracks with `open`, curve, plan, seams), `SetEdit` ops, the drafter (`server/src/draft.rs`, jobs in `drafts.rs`), bridges/swap rating (`bridges.rs`, `mixing::bridge_level`), render-ahead keeper (`set_renders.rs`) and stream endpoints, `mix_preview.rs` (incl. the unused rehearse code), Prep (`app/src/ui/prep/*`), Live (`live.rs`).
- Old apps keep working against the new server (add JSON fields, don't rename); stored sets keep loading.
- Desktop (WebKitGTK) and Android; phone width must work (steps become a compact bar; panels stack).
- Every edit is undoable through the existing per-set undo.

## Approaches

- **A. Rebuild Prep around the four steps, reusing its parts (chosen).** Same screen, same state; parts rearranged into steps; new pieces added. Ships in four usable slices. Trade-off: old and new layout coexist briefly.
- B. New set screen from scratch, swapped in at the end. Cleaner code, nothing usable until done, duplicates working parts. Rejected.
- C. Add only the new pieces (checklist, fixes, player) to today's Prep. Fastest, but keeps the crowding and vocabulary that caused half the problem. Rejected.

The user chose A.

## Decisions taken with the user

- Four steps + Live; checklist always visible; vocabulary "My tracks" / "Stelly's pick".
- "At a time" is approximate (existing anchor behaviour), not exact.
- Fix all applies at once, one undo step per fix, with a summary; fixes never touch the user's tracks; spots needing that say "needs you".
- Order of delivery: (1) steps + checklist + My tracks, (2) listen + notes, (3) suggested fixes + Fix all, (4) Ready + evening-before check.

## The design, by slice

### Slice 1 — steps, checklist, My tracks

- Step bar replaces today's Prep/Live tabs: `1 Brief · 2 Build · 3 Check · 4 Ready | Live`. A done step shows ✓ (Brief: has a slot; Build: has tracks; Check: nothing left to check; Ready: all checks green). Any step can be opened any time.
- Opening a set lands on: Brief if it has no tracks, else Check if anything is left, else Ready.
- **Checklist row** (shared component, also used on the sets list as dots): fits (`short_by`, `doesnt_fit`), risky count (layout levels), can't play (`SetSummary.unplayable`), render fraction, offline (placeholder until part 3). One function computes it from `SetDoc` + `SetSummary` so Live's readiness label and the sets list read the same thing.
- **Brief**: slot form, energy presets + draggable curve (existing), **My tracks** list with search (existing crate search) and the anywhere / at-a-time switch per track (maps to `CrateAdd`/`CratePin` with `anchor`). "crate only" becomes a plain option under My tracks: "Only my tracks (no Stelly's picks)".
- **Build**: Build/Rebuild (existing draft + cancel + progress); timeline colours: user's tracks (crate tracks and locked rows) accent, open rows neutral, unplayable hatched red, risky ticks red; dragging a block onto the night makes it the user's (existing Move/Place). "What changed" card from comparing the doc before/after the draft (counts of kept/redrawn), with undo. The "drawn by hand / build all night" dropdown goes; the curve itself is the plan.
- Sets list: rows show name, slot, checklist dots, **Open** and **Start**; rename/duplicate/delete/export under ⋯.

### Slice 2 — listen and notes

- A set player separate from the session (own audio element, like `mix_preview`), streaming the set's render runs in order; where a run isn't rendered yet it waits with "rendering…" (or skips, user's choice per play), unplayable tracks are skipped with a mark.
- Modes: whole night from a point; transitions only (each transition from ~8 s before to ~8 s after, back to back — the existing rehearse code).
- Playhead on the Build/Check timeline; click on the timeline seeks while playing.
- Notes: `N` or the button stores `{minute, text?}` on the set (new `SetDoc.notes`, new `SetEdit::Note{add/remove}`); they appear on the timeline and in To check; a note can be marked done.
- If the session is playing on this device, listening pauses it and resumes after, as previews do today; it never edits the queue.

### Slice 3 — suggested fixes and Fix all

- Server endpoint `POST /api/sets/{id}/fixes` for one issue (a transition `from→to`, or an unplayable track): tries, in order, (a) swap the open track on either side, (b) insert one track, (c) insert two tracks, using the drafter's bridge search at the run's tempo and `bridge_level`; never changes a track that is the user's (crate track or locked); returns up to 4 candidate fixes, each as a list of `SetEdit`s plus the predicted levels of every transition it creates and the length change.
- Check shows the best fix as a sentence and a strip (`A → smooth → +X → ok → B`), with Keep (apply its edits as one undo step), Hear it (transitions-only preview of the fixed spot), Other fixes, Edit by hand (today's editor).
- Fix all: runs the best fix for each open issue in order, applying each as its own undo step; skips issues whose only fixes touch the user's tracks and lists them as "needs you".
- After any fix, levels shown must equal what the timeline then shows (same rule as the swap picker today).

### Slice 4 — Ready and the evening-before check

- Ready screen: the checklist expanded with details and links, big Start this set (existing start path with its confirmation), export, download the mix as one file (concatenate rendered runs), listen again.
- Server re-checks playability of every track of sets whose slot starts within 24 h (once, the evening before, and on open); a track that went missing flips the checklist and surfaces in To check, with a notification in the app if one is open.

## Calls made after the builder check (mine unless marked)

1. **My tracks** = crate entries ∪ placed rows that are locked (`!open`) or `mine`, excluding the loose crate tracks a draft placed itself. A row not in the crate shows as "at ~HH:MM" (its current start); switching it to *anywhere* = `CrateAdd` + `Lock{open:true}`. On a Stelly pick, "Make it mine" = `Move` to its current minute (replaces the Lock button). Timeline accent follows this same rule.
2. **Fixes keep Stelly's picks as Stelly's**: `Place` gains an additive optional field (e.g. `#[serde(default)] stellys: bool`) so a fix's inserted/swapped track stays open and not `mine`; old apps unaffected. Hand swaps from the swap list keep today's behaviour: the chosen track becomes the user's (decided by the user).
3. **"Fine as is"** per transition, stored on the set keyed by `(from, to)`, undoable; accepted transitions don't count as risky in the checklist, To check or Ready. (Confirmed by the user.)
4. **Offline copy** shows as "not available yet" and is left out of "all green" until part 3 exists.
5. **Live's "ready"** stays playable + fully rendered (never lies); risky / fit show as warnings beside it, so a slightly imperfect set can still start. Ready ✓ in Prep needs every available check.
6. **Checklist is computed from `SetSummary` alone**, in core, so the sets list, Prep and Live share it. `SetSummary` gains additive fields as needed (fit, unplayable list, accepted count); add `GET /api/sets/{id}/summary` so Prep stops fetching the whole list.
7. **All unplayable tracks**: `SetSummary.unplayables: Vec<Unplayable>` (additive; `unplayable` kept = first, for old apps), collected from every failed run. "Not rendered ahead" counts as not rendered.
8. **Fit is computed** from `starts()` + `lengths` against the slot (short by / over by N min), in core, after every edit; `doesnt_fit` remains only "my tracks that found no place" and is refreshed when the crate changes.
9. **Changing the curve on Brief only saves it**; Build then reads "Rebuild" with "curve changed since the last build". Dragging a block on the Build timeline keeps redrafting around it, as today.
10. **Brief has a full slot editor**; shortening a slot warns about "at" tracks that fall outside and lists them in To check (no silent clamping).
11. **Undo**: raise the per-set limit to 100, and group a Fix all run so one "undo all fixes" restores the doc from before it, on top of the per-fix steps.
12. **Listening plays the set's own renders**: new `GET /api/sets/{id}/renders` returning each run's key, stream URL and time offsets; transitions-only seeks ±8 s around run-internal boundaries; `rehearse` is the fallback only for runs not rendered yet.
13. Small: with no set open the step bar falls back to Live only; the sets-list ⋯ menu hosts the export panel inline.

## Left to the builder

- Exact component split, file layout and names in `app/src/ui/prep/`.
- How "what changed" is computed (doc diff is fine).
- Fix search limits/timeouts (must stay interactive: a few seconds per issue; Fix all may show progress).
- Visual details beyond the mockups, following the app's existing style.
