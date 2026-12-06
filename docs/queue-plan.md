# Queue and mix plan

Two things that need each other. The queue becomes where the next
stretches of listening are handled, a run of **segments** rather than a
list of tracks, and it can keep itself going forever. And stelly-mix comes
into Stelly: a **mix segment** plays as a DJ mix, each track handed to the
next at their best phrases with a bass swap, rendered by the server, and
the rest of stelly-mix's app moves over too, so the app can be retired.
Each step is one PR, stacked; the PR that does a step marks it here. Cost:
**S** hours, **M** a day or more, **L** several days or more. Paths are
`stelly` unless the row names `mix` (stelly-mix).

## The queue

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
  to the apps from before it, and Wave to those before 2.11. `GroupKind`
  gains a catch-all `Other`, which the session rules treat as a plain
  segment, so from this release on a new kind only shows as "a segment"
  in an old app. Apps from before it still need updating once.
- **Infinite: the server keeps it going.** The session lives on the
  server, which plays on while every app is shut and a phone asleep, so
  that is where it is topped up. With `endless` on, when the last segment
  has three tracks or fewer to go, the server generates the next one from
  the last track, in the same mode: radio walks on, a wave starts another
  wave, an excursion goes one place further, a mood keeps its phrase, a
  drift its phrase from where it got to; after an album, a path, a mix or
  what was added by hand, radio. Nothing already in the session is picked
  again. Each such segment says it was continued. A mix does not plan
  another mix yet: one planned from its last track would be a second
  stream starting on the track the first one ends with, heard twice where
  the two meet, and joining them is replanning a mix's rest, step 8's.

## Mixing in Stelly

What is already there: the server holds every track's mix analysis, ranks
the best ways into a track (`/api/mix/next`) and plans sets
(`/api/mix/set`, from a track, optionally towards a description). The
stelly-mix library renders a chain of tracks (`render::render_chain`):
each tempo-matched to the next with keylock, the incoming phrase on the
outgoing one's first beat, the basses trading places mid-transition, and
says where in the render each track enters, transitions and swaps. What is
missing is an app that shows any of it, and a way to play it.

- **A mix is a segment.** Planned by stelly-mix's set planner, which puts
  the tracks in an order that mixes: tempo within reach, keys that agree,
  phrases that sound alike. Only mix segments are mixed; everything else
  plays whole tracks as today.
- **A mix plays tracks partly**, as a DJ set does: each from its best way
  in to its best way out, not from the top to the end.
- **The server renders it as one stream.** The player is one `<audio>`
  element following stream URLs, so a mix is not made live in the app:
  that would be a new playback engine on desktop and Android, and the CDN
  may not let the webview at the audio. The server renders the mix with
  `render_chain` ahead of where it is played, a track or two at a time,
  encodes it, keeps it, and serves it like a track's stream. The render's
  cues map the stream's time to the track playing, which is how the queue
  shows it, how a mix segment's progress is counted, and how skipping a
  track becomes a seek.
- **A track in a mix is its part of the stream**, from the bass swap into
  it to the swap out of it: that is where the queue moves on to it, and
  its position and length are counted in that part, for the seek bar,
  the card's progress and the time left. The output moves the session on
  at each swap as at the end of a track, and finds the next one where the
  stream already is, so nothing reloads. A row moved out of the plan's
  order, or next to one moved or removed, plays as a plain track.
- **Edited in the queue.** A mix segment, opened, shows its tracks and the
  transitions between them; keep the mix to here and replan the rest, add
  a track, drop one. What is already rendered and still wanted stays.
- **Kept and handed over.** A mix can be saved, listed under Library,
  played again, exported to the provider as a playlist, or exported for DJ
  software as stelly-mix does today: Rekordbox and Engine XML, Traktor
  NML, Serato and Mixxx cues in the files, or a plain playlist and cue
  sheet, written into a folder by the desktop app.
- **The track page shows the mix's view of a track.** Its waveform with
  bars, phrases, sections and drops, and where to go next, each transition
  one click from being heard. The waveform needs peaks, which the server
  works out when it analyses a track for mixing and keeps beside it;
  tracks analysed before that get them the first time they are shown.
- **stelly-mix's app is retired.** Local folders come through
  stelly-local, the provider for a folder of files; describing a sound is
  Stelly's mood; the rest is above. The stelly-mix library stays, as the
  server's, with its command line for analysis and evaluation.

## Steps

| # | Step | Cost | PR |
|---|---|---|---|
| 1 | `GroupKind::Other` catch-all; `GroupKind::Added`, every hand-added and loaded track in a segment; progress of a segment from the queue | M | |
| 2 | The queue as segment cards: folded by default, progress, next up, actions, opened to show tracks; played segments folded above | L | |
| 3 | Extend and skip on a segment: more of the same from its last track, or on to the next segment | M | |
| 4 | Infinite: `endless` on the session, the server topping up in the last segment's mode, its toggle in the queue | M | |
| 5 | Server: render a planned mix as a stream ahead of playback, encoded and kept, with its cues; serve it with ranges | L | |
| 6 | `GroupKind::Mix`: a mix segment plays its stream, its time mapped to tracks for the queue, progress and skip | L | |
| 7 | A mix mode in the generate panel: a set from a track, optionally towards a description, landing as a mix segment | M | |
| 8 | Editing a mix segment: its transitions shown, keep to here and replan the rest, add and drop tracks | M | |
| 9 | Track page: where to go next from `/api/mix/next`, each transition rendered on asking and played | M | |
| 10 | Track page: the waveform with bars, phrases, sections and drops; peaks kept by the server | M | |
| 11 | Saved mixes under Library: play again, export to the provider as a playlist | M | |
| 12 | DJ exports from the desktop app: the server hands over the files and stelly-mix's export writes the folder | L | |
| 13 | Retire stelly-mix's app: README pointing to Stelly, `app/` removed, library and command line kept | S | mix |

## Open questions

- A mix stream's encoding: decided in step 5, MP3 at a constant 192 kbps
  and 48 kHz, LAME built from source with the server, nothing new in the
  image. Every frame is the same length, so the stream's length is known
  from the plan before it is rendered and a seek is a byte range, into the
  part not yet rendered too, which waits for the render. Opus would be half
  the size, but an Ogg stream's length and where a moment of it lies are
  only known once it is written. 86 MB an hour.
- How far ahead of playback a mix is rendered, against what a skip or an
  edit throws away: for now ten minutes past the furthest a listener has
  fetched or reported (`?at=` on the render's status), a track at a time,
  going on again at seven; nobody listening for half an hour throws the
  render away. Step 6 kept it there: the output says where it is every
  half minute, every few seconds while it waits for the render.
- DJ exports want the tracks as files: the server fetches them as it does
  to analyse them, and hands them to the desktop app, which is the only
  one that writes a folder.
