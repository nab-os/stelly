# Tracks that disappear from a set

Date: 2026-12-25 · Branch: `gone-tracks`

## Why
Providers take tracks down. A set planned days ahead can lose one, and today nobody is told: the server logs it, and Prep says so to whoever opens it. Worse, a set is rendered in stretches from one cut to the next, and a stretch with one track that can't be fetched is not rendered at all. One song gone can cost an hour of mixing.

## Goals
- A set that lost a track still plays, mixed on both sides of the hole.
- The person knows days before, and settles it in one tap.
- **Stelly never puts another song in by itself** (the user's choice). It may put in the same song from another release, says so, and can be told to put the old one back.

Not goals: the normal queue and stations, which skip; a provider down for a while.

## Rules
1. **Checking.** Every track of a set still to come, in a stretch not rendered yet, is asked of the provider once a day, one at a time and slowly. A stretch already rendered is left alone: it plays whatever happens. A render that fails on a track counts as a check.
2. **Gone.** A track is gone once it has been missing for 3 hours over two checks, or 10 minutes when the set starts within 12 hours. A check in which nothing at all plays says nothing of any track: the provider is down.
3. **Around the hole.** A gone track is left out of the stretches: the one before it ends there, a new one starts after it. The set keeps the row, marked as gone, until it is swapped, removed, or plays again.
4. **The same song.** Another release of the same recording (as alike as two masters, and as long within 2 seconds: one title by one artist is often two songs) that plays takes its row, with its flags. The person is told, with Undo. Undone, it is not done again for that track.
5. **Another song.** Up to three offers: of the set's styles, mixing ok or better with the tracks on both sides, not refused, not sung when the set skips lyrics, and playing now. The best first.
6. **Told.** A mark in the side bar, or a phone's top bar, on every device of theirs, that opens a sheet over the page: each hole, the soonest set first, its offers to hear and to swap in, *Choose in Prep* and *Leave the hole*. Never a line that moves the page. Left, the mark goes and Prep still marks the row.
7. **ntfy, if wanted.** A topic's address in Settings, set from an admin device, one per person: a message when a track is gone, and again on the morning of the set when it is still open. Nothing is sent without one. The message has the set's and the tracks' names, nothing else.
8. Older apps: they read a set as before and render their own stretches; the hole costs them what it does today.

## Approaches
- **Suggest, never act** (picked). A hole is left when nobody answers.
- Put the best one in an hour before: no hole, but a track nobody chose.
- Only tell: cheapest, and leaves the searching to the person.

## Parts
- **core**: `SetDoc::gone: Vec<i64>`, filled by the server on reading, never part of an edit; `render_runs`, `starting` and `starts` leave those rows out; `SetAlert`, `Offer`.
- **server**: `gone.rs` checks, confirms, finds offers; table `set_gone(set_id, track_id, first, last, why, state, swapped_to)`; `GET /api/sets/alerts`, `POST /api/sets/{id}/gone/{track}`.
- **app**: `ui/gone.rs`, the line; Prep's rows and checklist read `gone`; the ntfy field in Settings.

## Tests that matter
- A run of five that loses its third is two runs of two, and starting the set from any minute lands on the right row.
- A rendered stretch keeps its render when a track of it goes.
- One check is not enough, and a provider that is down makes nothing gone.
- The same song is swapped in with its row's flags and not again after Undo; another song never is.
- Every offer mixes on both sides, plays, and is nothing refused.
- One person's alerts never show to another.
