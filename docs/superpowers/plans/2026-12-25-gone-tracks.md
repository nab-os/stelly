# Gone tracks: plan

Spec: `docs/superpowers/specs/2026-12-25-gone-tracks-design.md`. Built in order, in one session, an independent review at the end.

Global: additive fields only; one-line commits; clippy and tests pass at each; ask before pushing.

1. **Around the hole** (core/src/sets.rs, core/src/checklist.rs). `SetDoc::gone` (`default`, left out when empty, cleared before saving). `render_runs` leaves them out and starts a run after each; `starting` maps rows of the set to rows of the pieces; `starts` gives a gone row no time. Tests: `a_gone_track_splits_its_run`, `starting_past_a_hole_plays_the_right_row`, `the_first_or_the_last_gone`, `all_of_them_gone_is_no_piece`.
2. **Knowing** (server/src/gone.rs, set_renders.rs, mixes.rs). The table; `seen(missing, now, starts_at)` pure for rule 2; the daily check as a task beside the keeper; `hub.set` fills `gone`. Tests on the clock, on a provider that is down, on a rendered run left alone.
3. **Finding** (server/src/gone.rs). `same_song` from the space's twins; `offers` over `bridges::between` with the set's styles, refusals and lyrics; each asked of the provider before it is offered.
4. **Settling** (routes). Alerts, swap, leave, undo; the ntfy address and its two messages. Tests: whose alerts, a stale revision retried once, Undo not redone.
5. **The app** (ui/gone.rs, settings, prep). The line, its four answers, the preview, the mark. Checked at 1600, 390 and 360 px and in the emulator.
6. **Whole.** A set of the trial server with a track made to disappear, from the check to the swap to the render; docs; review.
