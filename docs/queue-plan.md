# Queue plan

The queue is where the next stretches of listening are handled, not a list
of tracks: a run of **segments**, each an album, a generated list, a
jukebox, or what was added by hand, each showing how far along it is. The
tracks are still there, folded inside their segment, for when one needs
moving or dropping. On top of that, an **infinite** queue that never runs
dry, and a **jukebox** that keeps one track going. Each step is one PR,
stacked; the PR that does a step marks it here. Cost: **S** hours, **M** a
day or more, **L** several days or more.

## The shape

- **Everything is a segment.** `Session::groups` already holds albums and
  generated lists, and the queue already draws a header over each. What
  is added by hand, a play next or an add to queue, joins an `Added`
  segment, the one it lands next to when that is one, else a new one. A
  queue loaded from a list of tracks is one too.
- **Progress needs nothing new.** What has played stays in the queue above
  the current track, so a segment's progress is how many of its members
  sit before it: "6 of 20 · 24 min left".
- **Folded by default.** A segment is a card: what made it, its progress,
  what plays next in it, and its actions (reroll, extend, skip to the next
  segment, save, remove). Opened, it shows its tracks with the controls
  they have today. Segments drag whole by their card. What has played
  folds into one line above the current segment. The queue stays where it
  is, a panel beside the main area.
- **Old apps must not break on new kinds.** An app that meets a group
  kind it does not know fails to read the whole session: Excursion did it
  to the apps from before it, and Wave to those before 2.11. `GroupKind` gains a
  catch-all `Other`, and the session rules treat it as a plain segment,
  so from this release on a new kind only shows as "a segment" in an old
  app. Apps from before it still need updating once.
- **Infinite: the server keeps it going.** The session lives on the
  server, which plays on while every app is shut and a phone asleep, so
  that is where it is topped up. With `endless` on, when the last segment
  has three tracks or fewer to go, the server generates the next one from
  the last track, in the same mode: radio walks on, a wave starts another
  wave, an excursion goes one place further, a mood keeps its phrase, a
  drift its phrase from where it got to; after an album, a path or what
  was added by hand, radio. Nothing already in the session is picked
  again. Each such segment says it was continued.
- **Jukebox: rendered on the server.** One track kept going for as long as
  asked by jumps, on the beat, between phrases that sound alike, the
  basses trading places on the jump, as stelly-playground's jukebox does.
  The player is one `<audio>` element following stream URLs, so the jumps
  are not made live: the server renders the extended track with
  stelly-mix, keeps it, and serves it like any other track's stream. The
  track needs its mix analysis, which the server makes first if need be.

## Steps

| # | Step | Cost | PR |
|---|---|---|---|
| 1 | `GroupKind::Other` catch-all; `GroupKind::Added`, every hand-added and loaded track in a segment; progress of a segment from the queue | M | |
| 2 | The queue as segment cards: folded by default, progress, next up, actions, opened to show tracks; played segments folded above | L | |
| 3 | Extend and skip on a segment: more of the same from its last track, or on to the next segment | M | |
| 4 | Infinite: `endless` on the session, the server topping up the last segment's mode, its toggle in the queue | M | |
| 5 | stelly-mix: the jukebox's walk and render in the library (`stelly_mix::jukebox`), out of stelly-playground; a release | M | mix |
| 6 | Server: render a track's jukebox for N minutes, cache it, serve it as a stream; `GroupKind::Jukebox` | L | |
| 7 | App: "keep it going" on a track, a jukebox segment's card with its jumps | M | |

## Open questions

- The jukebox's encoding: an 8 minute render is 85 MB as WAV, too much for
  a phone away from home. Opus or MP3 means an encoder in the server
  image; to be weighed in step 6.
- How long a jukebox plays by default, and whether its card offers "a few
  more minutes" by rendering again from where it is.
