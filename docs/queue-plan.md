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
  is added by hand, an add to queue, joins an `Added` segment, the one it
  lands next to when that is one, else a new one. A queue loaded from a
  list of tracks is one too. A track put next joins the segment it lands
  in, the track playing's, whatever made it, so a play next never cuts an
  album, a list or a mix in two; into a mix it goes through the mix's own
  edit, *mix it in next*, so the mix stays one stream (`Op::PlayNext`
  without a kind; servers before this made it an `Added` segment of its
  own there, which split the segment).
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
  in an old app. Apps from before it still need updating once. A
  generated list's recipe has its own catch-all, `Recipe::Other`, so a
  mode an app does not know reads as a list it cannot make again rather
  than failing the session: it shows, plays and can be dropped, and an
  endless queue carries it on as radio.
- **Infinite: the server keeps it going.** The session lives on the
  server, which plays on while every app is shut and a phone asleep, so
  that is where it is topped up. With `endless` on, when the last segment
  has three tracks or fewer to go, the server carries it on from the last
  track in the mode of the last list generated or mix made, in queue
  order: an album or tracks added by hand after it change nothing
  (`Session::onward`). Radio walks on, neighbours go on as the last
  track's neighbours, a wave starts another wave, an excursion goes one
  place further, a favourites radio walks on inside the favourites, an
  artist radio inside that artist's catalogue, a mood
  keeps its phrase, a drift its phrase from where it got to; a path, whose
  destination is behind it, goes on as radio, and so does a queue that has
  neither. Nothing already in the session is picked again. Each such
  segment says it was continued. A segment's extend goes on the same way
  from its own last track.
  - *Favourites radio, for comfort.* Radio that only steps onto the
    listener's favourites, the tracks they like and every track of an
    album they like, not a liked artist's whole catalogue
    (`Recipe::Favourites { seed, skip }`, `Navigator::favourites_radio`).
    From a track, which need not be a favourite itself, on its page's start
    menu and a row's menu; or with none, from the chip on Favourites beside
    *somewhere new*, opening on their newest like, one
    per artist, each reroll on the next. Radio's artist penalty and pulls
    hold, the most played favourites pulled back a little, so a session
    goes round more of them; where radio's cooldown and album rule leave
    nothing but favourites remain, it plays on without them. It never goes
    past the favourites: carried on, endless or extended, it goes on from
    the last track as favourites, and when the queue holds them all it
    ends there. Fewer than eight favourites is no radio, and the app asks
    for a few more likes.
  - *Artist radio, through one catalogue.* Radio that only steps onto one
    artist's tracks in the space, hidden ones left out
    (`Recipe::Artist { artist, name, seed, skip }`, `"mode":"artist"`,
    `Navigator::artist_radio`); `name` is kept in the recipe so its card is
    headed *<Artist> radio* without a lookup. With no track, from the
    *radio* chip on an artist's page, shown once some of theirs is on the
    map, it opens on the track nearest the middle of their catalogue, the
    mean of their rows, which leaves the walk the most of it to go through;
    each reroll opens on the nearest track of another of their albums, the
    nearest albums first. From a track, which need not be theirs, from the
    start menu on its page and a row's menu, *Radio from <artist>'s
    catalogue*. Every track is theirs, so radio's artist penalty and
    cooldown are off; the no-same-album-twice rule holds, so it moves
    between their records, and where it leaves nothing it takes one step
    without it and keeps to it again. Radio's pulls hold, and what is queued
    is never picked. Carried on, endless or extended, it goes on from the
    last track as the same artist's radio, and when the queue holds all of
    their tracks it ends there and the endless queue stops topping up, as
    the favourites radio does. Fewer than three of their tracks is no
    radio, and the app says to add more of their albums.
  - *A mix keeps mixing.* When it ends the queue, a set is planned on from
    its last track, as `like` as the mix and as long as a segment, and
    joined onto its plan (`mix_edit::extended`), so its last track now
    mixes into the first new one; the joined plan is rendered, the render
    told where the listener is in it, and landed as the same segment, its
    rest replaced by the old rest and the new tracks. Its old and new
    renders sound alike up to where that last track starts mixing out, so
    the player hands over from one to the other as for an edit. A mix
    followed by something else, an album say, cannot be joined onto, its
    last track playing before the end of the queue: a new mix starts after
    the queue's last track, planned on from it and starting with the track
    after it (`started_after`). Either takes tracks queued still to come
    into itself, never what has played or any mix's own. Should the set or
    the render fail, the last track not analysed for mixing say, radio.
  - *Its time.* The joined mix renders from its first track, so it has to
    catch up with the old one before it can take over: a mix asks for more
    with five tracks to go rather than three, a quarter of an hour or so,
    and one of 60 tracks or more is no longer joined onto, a new mix
    following it instead with a cut where the streams meet, so that
    catching up stays well inside that. Too late all the same, the player
    moves to the new stream itself, a short gap rather than a cut. Since a
    render takes the old one's stream where the two agree (see the mixed
    queue), catching up is rendering the old last track and the new ones,
    not the whole mix again; the margins are left as they were.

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
- **Edited in the queue.** A mix segment, opened, shows its tracks and,
  under each that goes on into the next, a thin line with the way it does:
  out at, in at, the tempo change, the key steps and the score. Every edit
  is a new plan, the old one's start and something new, rendered as a new
  stream and put in place of the mix's rows still to come, the segment
  keeping its id; what has played and what is playing stay.
  - *Replace…*, on a row still to come whose way in is not yet heard, and
    *Insert after…*, on a row whose way out is not, the last's included,
    both in the row's menu or on the DJ view's timeline (see below): a
    picker opens under the row, or under the timeline (`ui/mix_pick.rs`), with
    the tracks that go best between the spot's neighbours, each with its
    cover, title and artist, the tempo change and key move of its way in
    and of its way out, each way's score and the two as one, and its way
    in to hear; then a search of the space by title, each track found
    weighed there too, or said to be in the mix already, not analysed for
    mixing, or not to mix in or out there. Chosen, it goes in by those two
    ways, the rest of the mix as it was, rendered and landed as every edit
    is. The ranking is the server's, `/api/mix/between?from=A&to=B`, A or B
    left out at the start or the end of the mix: A's best 300 ways out, as
    `/api/mix/next` ranks them, each weighed against B alone, which is a
    few phrase pairs, ranked by the geometric mean of the two ways'
    scores, held back by the weaker join as the ear is and still on one
    way's scale; at the start every track is weighed against B. With
    `only=` it weighs the tracks a search found instead. Weighing a pair
    wants the library's sound scale, which stelly-mix keeps to itself, so
    the server measures it the same way once and keeps it while the
    library grows by under 2%. On a synthetic 20,000-track library on 32
    cores: 23 ms between two tracks, 57 ms at a mix's start, 1 ms for a
    search's eight, 0.3 s to measure the scale the first time.
    This replaced replanning as the way to change a track: a replan was
    too automatic, the rest of the mix chosen for the listener.
  - *Replan the rest from here*, in a row's menu only: the mix kept to
    that track, and a set planned on from it, as `like` as the mix, as many
    tracks as followed it, cut before anything the queue has played or the
    kept part holds, since the set planner takes no list of tracks to
    leave out. Being the same planner from the same track, it can come out
    as it was, which is said rather than rendered again.
  - *Mix it in next*, from a track's menu: into the mix playing, or the
    next one to come, right after the track it is on, by the best way the
    server ranks from that track into it and from it into the track that
    followed, the rest as it was; with no way out into that track, the rest
    is planned on from it. As a DJ takes a request: anywhere further on the
    listener waits for it, and finding the best place among all the
    neighbours would rank every track's ways out per track of the mix.
  - *Drop*, the cross on a row still to come, its swipe or its menu: the
    track before it mixed straight into the one after, or, when those two
    do not mix, the rest planned on from the one before. Should the edit
    fail the row goes all the same, as a plain removal.
  - An edit never changes a way out already being heard: from the moment
    a track starts mixing out, the edits begin at the next one.
  - **What plays meanwhile.** A render is laid out from its first track
    on, so two plans that start alike sound alike, to the moment, up to
    where the last track they share starts mixing out. Until then the old
    stream is as good as the new one, and the session's place means the
    same in both. The output plays on in the old stream while the new one
    renders from the top, the server told where the listener is; once it
    is twenty seconds past them, a second audio element starts the new
    stream a few seconds ahead and takes over when the first gets there,
    without a gap. When that cannot be done in time, or the shared part
    runs out first, or the mix is paused, the element is sent to the new
    stream itself at the same moment, a load's short gap, and a wait for
    the render if it is not there yet. Nothing playing is cut. The new
    render takes the old one's stream up to a little before where they part
    rather than rendering the kept part again, see "A render takes over
    from another" under the mixed queue.
- **Kept and handed over.** A mix can be saved, listed under Library,
  played again, exported to the provider as a playlist, or exported for DJ
  software as stelly-mix does today: Rekordbox and Engine XML, Traktor
  NML, Serato and Mixxx cues in the files, or a plain playlist and cue
  sheet, written into a folder by the desktop app.
  Step 11 keeps a mix by its plan, its tracks in order and the way from
  each into the next, never its render: a render is thrown away once
  nobody listens, and the same plan is rendered again the same. Each
  person's are in the server's `mixes` table, with a name, what it was to
  sound like, its length and the day, behind `/api/mixes` (list, save,
  and by id get, rename, delete). Saved from a mix card's actions, under a
  name that is "Mix from X" unless another is typed; listed under Library
  as "mixes", beside the playlists; opened, a saved mix shows its tracks
  with the transition into each, and plays again through
  `/api/mix/render`, as a mix made now does, its card pending in the queue
  meanwhile. A plan names phrases by their place in each track's analysis,
  so one whose tracks were analysed again since is refused by the render
  ("plan the mix again"): the page says so and offers a mix of as many
  tracks planned again from its first. The provider's playlist is the
  tracks alone. The DJ exports take a saved mix's plan.
  Step 12 runs stelly-mix's `export::write` on the server, which has the
  analyses, the provider and stelly-mix: `POST /api/mixes/{id}/export`
  with a target and a quality starts a job, one at a time across the
  server, that fetches each track whole through the provider's bulk lane,
  streamed to disk under `Paths::export_dir` (apart from the excerpt cache
  and the renders, whose eviction would delete it), then writes the folder
  and throws the fetched copies away. The app follows it at
  `/api/mix/exports/{job}`, then fetches the folder a file at a time from
  `/api/mix/exports/{job}/files/{n}` rather than as one archive: no zip on
  either side, each file streamed to disk as it comes, and the bar counts
  bytes. Rekordbox's XML and Traktor's collection name the tracks by the
  server's path, so the app moves those paths to where the folder lands
  (`stelly_core::export::relocate`, which a server test holds to
  stelly-mix's spelling), then forgets the job; one never fetched goes
  after an hour. Desktop only, the folder asked for in the system's dialog
  (`rfd`, already in the build through dioxus-desktop). The tracks come in
  CD quality unless another is chosen: Serato's and Mixxx's cues go into
  FLAC files only. stelly-mix's reference render and the cue sheet over it
  are left out, the whole set in memory being more than the server has to
  spare; a saved mix plays again as a stream instead.
- **The track page shows the mix's view of a track.** Its waveform with
  bars, phrases, sections and drops, and where to go next, each transition
  one click from being heard. The waveform needs peaks, which the server
  works out when it analyses a track for mixing and keeps beside it;
  tracks analysed before that get them the first time they are shown.
- **stelly-mix's app is retired.** Local folders come through
  stelly-local, the provider for a folder of files; describing a sound is
  Stelly's mood; the rest is above. The stelly-mix library stays, as the
  server's, with its command line for analysis and evaluation.

## The mixed queue

Mix segments mix their own tracks; the rest of the queue plays tracks
whole, one after the other. With *mixed* on, the whole queue is mixed:
every two neighbours that mix are mixed into each other, the rest cut.

- **On for every device.** `Session::mixed`, a chip in the DJ view's
  controls (beside *endless* in the queue's head until the DJ view), and
  `Session::cut`, the style, there too and in Settings beside the
  generate knobs: *like a DJ*, from the best way out of a track to the best
  way into the next wherever they are, so tracks play in part as in a mix
  segment, or *mostly whole*, only from one of a track's last two phrases
  into one of the next one's first two. In the session rather than a
  device's settings because the server renders the mix, so every device
  hears the same one. Both after the queue in the session's JSON, the cut
  style a kebab-case word that a build not knowing it reads as *like a DJ*.
- **The server keeps it mixed** (`server/src/mixer.rs`), one mixer per
  session as there is one endless keeper, started by the op that turns it
  on, ending when it is turned off. It lays the next ten minutes of the
  queue out (`stelly_core::mixing::lay_out`) whenever the queue, the track
  playing, the segments or the style change, never on a report of the
  position: from row to row, whether each track mixes into the next, by the
  server's own ranking of ways (`bridges::way`) at the run's tempo, a run
  playing at its first track's as every render does. Those that mix are
  chained into a run, rendered as a mix segment's plan is; where two do not,
  the tempo out of reach, no pair of phrases going, a track not analysed for
  mixing, or a run grown to 60 tracks, the first is cut into the next. The
  runs and the tracks cut out of are laid over the rows,
  `Session::mixing` and `Session::cuts`, rather than changing the segments:
  a row that still follows a run's order plays from its stream, see
  `Session::streamed`, and a row moved out of it plays as it would without
  it. A track already playing plainly when the queue is mixed stays so, and
  is cut out of: the first run starts with the next row.
- **Mix segments keep their ways.** A segment's rows that still follow its
  plan go into a run with the ways they were planned with, its stretch
  carried on past the ten minutes, so a run over a whole segment is the
  segment's plan and its render the segment's own; joins between it and
  its neighbours are mixed as any other.
- **What is heard is never changed.** A run, or a segment, being heard is
  carried on rather than laid anew: kept as it is up to the first track
  whose way out can still change (`MixSegment::open_from`), as an edit of a
  segment is, and the session refuses one that would change more. Being the
  same first track, it is the same stream to the player, which hands over
  from the old render to the new one as it does for an edit; a render that
  starts as another does takes that one's stream rather than rendering it
  again, see below, so carrying a run on costs a track or two.
- **Gapless cuts.** Where the queue goes from one source to another, a
  run's end into a plain track, a plain track into the next, a plain track
  into a run, the player sets the next source up in a second element as
  soon as it knows it, which fetches it from half a minute before the end
  and plays it the moment the first one ends; the session moves on to the
  next row, found there rather than loaded. Only while the queue is mixed.
- **The queue says how its rows join**: under a row, a short line where it
  is mixed into the next, a dashed one where it is cut, nothing where the
  server has not got there yet; the DJ view's chip says "mixing…" until
  it has said how the track playing goes on.

What renders need, which the mixed queue leans on most, the endless keeper's
joins and the edits of a mix too:

- **A render takes over from another.** Two plans that share their first
  tracks and the ways between them are laid out alike up to where the last
  of those starts mixing out, so their sums are the same there. A new
  render looks among the renders going on and kept for the one it shares
  most with (each render's meta keeps its plan's marks, track by track),
  copies its stream up to a little before where they part, and renders on
  from the track there, alone. Its sum is short of the tracks before until
  the last of them has faded out, and the limiter, which starts afresh at
  each track's part, is right a second after: the new stream takes over at
  the first frame after that, its encoder fed sixteen frames early on the
  same audio, which are dropped, so that it is in the old one's state where
  it takes over. Splicing at a frame is safe because every frame is encoded
  without LAME's bit reservoir, which costs about 1.5 dB of signal to noise
  on a beat with noise hats at 192 kbps, nothing on tones, and no time.
  Measured on 32 cores with tracks of four minutes: nine tracks from the top
  47 s, the same carried on by one from a render of eight 13 s. Spliced, a
  stream is byte for byte the old one's up to the splice, as long as a
  render from the top, and decodes as one does: in the tests, the same to
  within a hundredth of a percent, the warmed encoder having caught up.
- **A skip far ahead waits for a track, not for every one before it.** A
  stream is rendered in stretches: the one from the top, and one from any
  track a listener waits for beyond what is rendered, which starts as a
  render taking over does, after the tracks before it have faded out, and
  ends where the next stretch starts. The file is as long as the stream
  from the start, each stretch's frames written where they fall; readers
  are served what is written from where they are, and the render's status
  says how far that goes from where the listener is. A listener waiting
  half a second somewhere a new stretch would start, a reader stuck there
  or the app saying it is there, has the render go there next; once it is
  ahead of them by ten minutes, it fills the gaps, then rests. A skip into
  a track's own part waits for that track's render, into its way in for
  that and the one before. Measured as above: a skip to the last of nine
  tracks as the render starts is heard after 8 s, against 47 s for the
  render from the top to get there, and the whole stream decodes as the
  render from the top does, joins and all.
- **Nothing waits on the client.** When the output is to play a row of a
  stream not rendered where the session is, it plays the track itself from
  the provider at the matching moment (each cue says where the track's own
  seconds lie along the stream, `MixCue::own`), says "mixing in…", and asks
  every few seconds how the render is getting on, the server rendering
  there first; once it is twenty seconds past, a second element starts the
  stream a little ahead, at the moment the track will be at, and takes over
  when the track gets there, as for an edit. The track itself is at its own
  tempo and level, the stream at the mix's, so the hand-over is a step in
  tempo and level rather than a gap.

## Mixing seen from the queue

Where a track mixes was shown on its page, and a track picked by how it
mixes only inside a mix segment: going to a track's page to see where it
can go was not practical. The queue shows it where the listening is
handled.

- **What mixes next** was a strip at the top of the queue, of the tracks
  that mix best out of the one playing. Tried, it took a lot of the queue's
  room for something looked at now and then, and with the links on every
  row's hover the queue read busy; it is the DJ view's shelf now, see
  below, and the queue is a calm list of segments again.
- **The picker on every row and gap.** *Replace…* on any row still to
  come and *Insert after…* on any row from the track playing on, in its
  menu, in every kind of segment, not only mix segments, and the same on
  the DJ view's timeline: the same picker under the row, the
  tracks the server ranks between the rows either side, `/api/mix/between`,
  and a search. Outside a mix only the sides analysed for mixing are
  weighed, both left out saying so, and any track not queued can be chosen,
  mixing there or not: it goes in with `Op::Place`, in place of the row or
  before the next one, and joins the segment where it lands, the replaced
  row's or the row's before it, as a hand-picked track should. `Op::Place`
  names a row, so it carries the queue's version and is refused once the
  queue has moved; it never touches the track playing or one played, and
  puts in no track the queue holds. Inside a mix segment the picker and its
  edits are as before. The menu is the queue's only way in, so its rows
  carry no links; a mix card, opened, keeps under each row a short faint
  line of how it goes into the next.
- **Drag to mix** (`ui/mix_drag.rs`, `assets/mix-drag.js`). A track dragged
  with a mouse from any list, search results, album and playlist pages,
  favourites, the DJ view's shelf or the track page's cover, opens the
  queue if it was shut, unless the DJ view is showing, and shows a marker
  at every gap still to come, in the queue and on the DJ view's timeline,
  only while it is dragged: green, amber or
  red with the combined score of its way in from the row before and its way
  out into the row after, "cut" where it does not mix but would go in
  plainly, "no mix" where the row before is a mix's and it does not mix in.
  A folded card has one marker, after the track playing for the playing
  card, at its end for the others. Let go on a gap, the track goes in
  there: by those two ways into the mix when the row before is a track of
  one (`mix_edit::drop_at`, the mix's own edit path), refused where it does
  not mix or the mix can no longer change; elsewhere with `Op::Place`. The
  server is asked once per drag for every gap at once,
  `POST /api/mix/fits` with the track and the list of neighbour pairs, each
  answered as `/api/mix/between` with `only=` weighs a track there
  (`bridges::fits`, by `bridges::way`), so moving the pointer asks nothing;
  up to 200 gaps, the same pair weighed once. A gap is named by the tracks
  either side, so a marker keeps its answer while rows move.
  The script follows mouse pointer events only, a touch screen keeping the
  row menu's and the timeline's pickers. It leaves the queue's own rows and
  cards to `queue-drag.js`: it never picks up a press inside the queue's
  list, nor on the timeline's tracks. Nothing in the page moves while a
  track is dragged: the markers are drawn by Rust, the script only follows
  the pointer, says which marker is nearest in the queue or the timeline,
  whichever it is over, and scrolls either near its edges, the timeline
  sideways on a wide screen. A track is named to Rust by its `data-track`
  and its menu tag, from which the shelf's row or the space's track is
  found, and the track page offers its own track for a track the space does
  not hold.

## The DJ view

The queue reads as segments, which is what most listening wants of it; how
the tracks go into each other is wanted while mixing, and wants room. So
it is a page of its own in the main area (`ui/dj.rs`, `View::Dj`), with
back navigation like the others, reached from the queue head's "DJ ▸" chip,
outlined while the queue is mixed, and a mix card's *open in DJ view*. On a
phone, where the queue is a drawer over the main area, opening it shuts the
drawer; beside it on a wide screen, the queue stays.

- **Now.** The track playing, its cover, title and how it plays: in a mix
  from X, in the mixed queue, or whole. Its waveform (`MixWave`, the track
  page's, with its peaks) with the transition out of it over it: the
  stretch where it mixes out, which is where the next track comes in,
  shaded, and the bass swap a dashed line, in the track's own seconds from
  the cue's `own` (the way's `out_at` when the server does not say); a line
  that follows it, placed by the stream's seconds; and a countdown, "mixes
  out in 0:42", then "mixing · bass swap in 0:12", or for a track that
  does not mix into the next, "ends in". Whether it plays from a mix
  segment's stream or a mixed queue's run's is one question,
  `Session::streamed`. A track not analysed for mixing has no waveform, and
  says so.
- **Timeline.** The track playing and the next twelve in queue order,
  which fold to three, and between each two how the one goes
  into the next: mixed, with the tempo change, the key steps, the score
  and the way to hear (`mix_preview`); cut
  where the mixed queue found no way; "mixing…" where it has not said; or
  played whole while the queue is not mixed. Each track still to come has
  *replace…* and a cross to drop it, each gap *insert…*, opening the picker
  under the timeline: through the mix's own edits in a mix segment, with
  `Op::Place` elsewhere, as in the queue (`mix_pick::DJ_PICKING` is the
  view's own, so the queue beside it does not open the same one again).
  Across the page on a wide screen, scrolled sideways; down it on a phone,
  each gap an indented line with the join's line beside it. What an edit
  says, refused or failed, shows under it as on the segment's card.
- **Candidates** (`ui/dj_shelf.rs`, the strip's content, larger). The best
  ways out of the track before a gap, as `/api/mix/next` ranks them, each a
  tile with its cover, title and artist, the tempo and key move, the score,
  the way to hear and one click to put it in that gap. The gap is the one
  after the track playing unless another is clicked in the timeline, so
  "put" is "put next" by default: into its mix by *mix it in next* when the
  playing row follows a mix's plan, else a plain play next, which joins the
  segment playing. Further on it goes in as a track dropped there, weighed
  there first with `/api/mix/fits`. Ways out of one track rather than
  between two: that is how a DJ looks for the next record, one request kept
  per track for the last eight; the ranking between two is the gap's
  picker, a click away. Tiles drag onto any gap of the timeline or the
  queue, with the green, amber and red markers of drag to mix. What the
  queue holds is left out, by id or as another release of the recording.
- **Controls.** *mixed*, with "mixing…" until the server has said how the
  track playing goes on, and the cut style, *like a DJ* or *mostly whole*,
  which Settings keeps too.

## DJ controls

The DJ view first showed a set; these controls let the listener steer it.
Every choice lives in the session (`picks`, `pins`, `undo_top`,
`undo_len`, after `queue`, each with a serde default), so every device
hears the same set and an older build reads the session as before. The
undo entries themselves stay on the server: the devices hear only what an
undo would undo and how many there are.

- **Ways per gap, and blends.** A mixed gap's score, or a cut gap's *mix…*,
  opens the best five ways between its two tracks (`/api/mix/ways`, every
  phrase pair within the stretch limit), each with where it mixes out and
  in, its length, the tempo and key move, the score and the way to hear.
  A way is blended as a *bass swap*, an equal-power *crossfade* or a *cut*,
  the next track coming in hard with a ramp of a few milliseconds; the blend
  belongs to the way (stelly-mix's `Blend`), and is part of the render's
  key, so a re-blended plan is a new render that takes over from the old.
  A cut gap also offers *cut here*, and a chosen way *back to the server's
  choice*. In a mix segment a choice is a mix edit, a new plan with that
  way; in a mixed queue it is a pick for (from, to) that `lay_out` uses
  before asking the server's ranking. A pick is honoured where the two
  tracks' phrases still mix at the run's tempo, which `/api/mix/ways` ranks
  at (`tempo=`); where they do not it is set aside, kept but not used, and
  the gap says "your pick does not fit here". It is never a render failure.
- **Mix now.** On the track playing, it brings the next track in at the
  soonest of the ways out of it that is still `MIX_NOW_LEAD` away, 17
  seconds, ahead of the playhead so there is time to render, measured
  against how fast the server renders. It is
  refused, with the reason and nothing changed, when the track is already
  mixing out or no way is soon enough.
- **The incoming lane.** Under the waveform of the track playing, the next
  track's waveform, lined up over the transition at the run's tempo.
- **The shape strip and drift.** Under the timeline, each track's tempo as
  it plays, key and energy, and how far the run has pulled the track
  playing off its own tempo. *Back to native* cannot glide, since one
  render plays at one tempo: in a mixed queue it ends the run at the next
  gap with a cut, and the next track starts a run at its own tempo; in a
  mix it splits the mix there. The readout says what it costs ("cuts into
  X").
- **Gap status.** Each gap says whether its transition is rendered,
  rendering, or not known from here (the status is held by whoever is
  playing), or a cut with its reason: not analysed, with a way to analyse
  the track, tempo out of reach, no phrases go, run too long, or the pick
  not fitting.
- **Twelve ahead.** The timeline looks twelve tracks ahead and folds to
  three.
- **Undo.** An edit and its undo travel together as `Op::Edit`, and the
  server keeps the entry only when it made the edit, so a refused edit
  leaves nothing to undo. An entry holds the rows (and the mix segment, or
  the pick) it replaced and the ones that replaced them. Undoing is
  refused, and the entry dropped with a line saying why, when those rows
  have changed since (another device, the endless keeper) or when undoing
  would change what is heard, the track playing or the one the stream is
  mixing into. The last ten are kept, last first; entries below a refused
  one stay. An edit sent to a server older than undo goes again bare, and
  the edits after it too.
- **Pins and fill between.** A pinned track is kept from drop and replace,
  and a replan from before it fills up to it. Plain moves, a group's drop,
  clearing and endless top-ups ignore pins. *Fill between*, from a pinned
  track or the one playing to the next pin, plans the tracks between anew so
  the set arrives at the second, as a mix segment, across segments and in a
  mixed queue too (see Planning ahead).

## Planning ahead

Steering a set gap by gap is slow when the next half hour is wanted, or a
way to a track at a given time. These additions make planning further on
quick, and say what is locked and what the server may still change. They
change nothing that is heard, and the rules of the DJ controls hold: the
choices live in the session, every queue edit is undoable as an
`Op::Edit` (not the crate's own edits, render ahead's reach, nor the picks
a fill makes at its two ends), and an older build reads the session as before (`crate` and `plan_until` come
after `queue`, each with a serde default and left out when empty).

- **Auto-advance.** Choosing a way in *Ways to mix* moves the chooser, and
  the selection, on to the next gap that is not planned yet, and closes it
  at the end of the timeline. When every gap after it is planned it closes
  rather than looping back to the start.
- **Mine or the server's.** Each gap says whose plan it is: *yours* (a pick
  only), *mix* (a mix segment's planned way, a way changed inside it too),
  *pinned* or *server* (the mixer's own, which may still change). *Pinned*
  marks only the gap arriving at a pin, the mixed queue's own way into it,
  which may still change, so keep-as-planned and auto-advance treat it as
  the server's. *Keep the next N as planned* (N is how many gaps it will
  keep) picks the way each such gap mixes by now, in one edit. A mix segment's
  ways are already its plan, so only gaps that mix now are frozen, and the
  edit says how many.
- **One step further.** Each candidate shown (the shelf, *Ways to mix*'s
  targets, the insert picker) says how many good ways lead out of it at the
  run's tempo, "3 ways on" or "dead end". The server counts them
  (`/api/mix/onward`): ways scoring at least `MIN_TRANSITION` (0.35) within
  the stretch limit. The counts are asked for the candidates shown, and
  cached.
- **Time axis.** Each gap shows the clock time it mixes, and the timeline's
  head where the shown stretch ends and how long it is. An *end at* time,
  kept in the device's preferences and not shared, says how far over or
  under the plan is. Once it has passed it still reads as over for six
  hours, then it is taken as the next day's.
- **Rehearse.** *Rehearse* plays the previews of the next N transitions
  back to back, each the usual *Hear* preview of about 30 seconds, with the
  gap being heard highlighted. It moves on when a preview plays out or
  fails, keeping the session held between the two, and stops on anything
  else: *stop rehearsing*, another *Hear*, play pressed on the session, or
  leaving the view. A click on a gap does not stop it.
- **Fill between pins anywhere.** `Op::Fill { from, to, tracks, kind }`
  puts a planned mix in place of the rows strictly between two rows, both
  kept, `from` the playing row or one still to come, as one mix segment, so it works across
  segments and in a mixed queue. It is refused, with nothing changed, when
  the rows between are not the ones the plan was made for ("the queue has
  changed since"), and for a Mix fill when one of its tracks is queued
  elsewhere. A fill across segments takes the old rows out; its undo
  brings them back as plain rows joining the segment before, ungrouped, and
  says so in its label. The ways into and out of the fill that were
  planned stay, as picks. An undo is refused once the first new track is
  playing, since that would change what is heard.
- **Crate.** A shared list of tracks to play at some point, in the session,
  at most 50 (`CRATE_KEPT`, the oldest dropped). A track is not added
  twice, nor while the queue holds it on any row, played or to come: the
  queue holds each track once, so it could never be placed. It leaves once
  it is queued to come or playing, and undoing that puts it back. Each shows the gap among those the timeline
  shows it fits best, by `/api/mix/fits`, and its score there, to put in
  that gap or drag onto any.
- **Render ahead.** `Session::plan_until`, a track id, has the mixer lay
  out and render the mixed queue up to the furthest planned gap, a pick,
  a mix segment's way or a pin, instead of ten minutes ahead, so the status
  dots turn ready before playback gets there. When the plan reaches beyond
  what is laid out it offers to extend it. It is cleared once played past,
  or when its track leaves the queue, and the mixer falls back to ten
  minutes.

## Set screen: Live

The DJ view is now the Set screen (`View::Dj`, reached from the queue head's
*Set ▸* chip), with two tabs, *Prep* and *Live*. Prep plans a set, see
*Sets and Prep*; Live is for playing a night without looking at it much
(`ui/live.rs`). While the Set screen shows, the queue panel steps aside. A
queue that is not mixed offers one button, *Mix this queue*, with Auto or a
steer still lit beside it to put out. Live assumes mixing: lighting Auto or a
steer, or sending a request, on a queue that is not mixed turns mixing on
first (`live::mixed_first`), and the mixer then lays runs over a mix
segment's rows, carrying its plan on. Other devices aside, the keepers
leave a mix segment's rows alone while the queue is not mixed
(`Session::holds_mix`): a swap inside it would break it into whole plays
with nothing to lay them out again.

- **Now and Next.** The track playing with its waveform and how long until it
  mixes out, and the track after it with how it comes in: *✓ ready* once
  rendered, *rendering…* while it is or while the mixer has not laid the
  queue out, *mixed* on a remote, which does not know whether the render is
  done, and *cuts:* with the reason, *not mixed* when it plays whole. This
  narrows the spec's first goal, acknowledged: Next has no waveform lined up
  under Now, and Now's tempo and key are as the DJ view's deck shows them.
- **Three transitions.** The next three gaps, each *smooth* (0.5 or better),
  *ok* (0.35, `MIN_TRANSITION`, or better) or *risky* (below that, a cut, or
  a failed render, or played whole, *not mixed*), with a reason in words
  for ok and risky: key clash, tempo, not analysed, no phrases fit, or
  *weak blend* when the way's score alone is to blame. Each line reads
  "Silence → Spirit Estuary · 23:13 · risky: key clash", a track of unknown
  length counting four minutes towards the time. A gap the mixer has not
  laid out for the queue as it is reads *mixing…*, with no level. One core
  reader, `Session::gap`, says how every gap goes (mixed by a way, cut and
  why, waiting, or whole) for the timeline, Live and Auto alike, and takes
  the mixer's runs and cuts only from a layout made for the queue as it is
  (`laid_for`), but for the way out of the track playing, which the player
  goes on with meanwhile. Scores read as these three words everywhere now (the
  ways, the picker, saved mixes, the track page), through one helper in
  core; a zero onward count shows only as a *dead end* warning.
- **Locks.** Nobody presses lock. A track put in by hand (request, picker,
  drag, play next, add to queue), a transition picked, and a pinned track are
  locked (`locked`, `picks`, `pins`), and so is everything up to
  `LOCK_AHEAD`, 600 seconds of play, from the one playing: the track playing,
  the next, and what is already rendered. While a track mixes out, the row
  after it counts as playing too. A track of unknown length counts as four
  minutes, here, in the keepers' window and in a request's
  (`Session::row_starts`). Albums, generated lists and mixes are not locked as a whole.
  Auto and steer never touch a locked row.
- **Auto.** One switch in the session, shared by every device. On, the
  endless keeper carries the night on, and the `auto` keeper replaces an
  unlocked track whose way in is risky with the best track that bridges, via
  `Playback::edit` under a label, so the undo button names it. It judges only
  a gap of a layout made for the queue as it is (`Session::gap`), so it waits
  for a fresh layout after each edit; a way the stream does not say counts as
  ok there, and nowhere else. It leaves cuts no swap can fix: picked, out of
  a track playing whole, a run full, or for another track's analysis. It
  swaps a gap at most once for each track played, leaving a gap it swapped
  into and a track it put in until the row playing moves, and never offers
  back a track it took out, so it does not swap one gap back and forth while
  the mixer keeps cutting into its picks. When nothing better is found it
  leaves the cut standing and does not ask again until the queue or the row
  playing moves. A queue that is not mixed is left alone. Stopping the
  endless queue stops Auto too. An edit that lands after
  the listener's own edit of the same rows is refused as stale and tried
  again on the next change.
- **Steer.** *calmer*, *hold*, *more energy*, one lit or none, in the session
  (`steer`). The `steer` keeper reshapes the unlocked stretch within
  `STEER_AHEAD`, 1200 seconds, by a walk of the energy percentile, 0.1 a
  track down or up (kept within 0.02 to 0.98), or within 0.05 of the start's
  energy for hold, swapping tracks for ones from the library of about the
  same length. Each run starts from its seed track's own energy. What the
  endless keeper adds follows the steer too. Steer works with Auto off, and
  then never adds tracks past the queue's end. Progress (`steered_to`)
  follows a steered track that is swapped or dropped, so a stretch is not
  walked twice; a track a lit steer replaced is not steered out again when an
  undo brings it back, and `Op::Steered` is the server's own, refused from a
  device.
- **Mix now** brings Next in at the soonest way out `MIX_NOW_LEAD` ahead,
  17 seconds, measured against the server's renders (see the constant); when
  it cannot, or an edit is under way, it says why beside the button.
- **Request…** Searches for a track and puts it in the best gap after the
  lock horizon within about twenty minutes, by `/api/mix/fits`, and locks it;
  Live says where it landed. When nothing fits it goes in at the first gap
  after the horizon with a cut, and says so. The `Place` carries the queue
  version it was scored against, and is refused with "the queue changed while
  asking, try again" if the queue moved. It is sent from the controls, not
  the search, so closing the search while it is asked (*asking…*) never
  drops it, and where it went is always said.
- **Undo** is the server's stack in one button, with the label of what it
  undoes. A keeper's edit is undone first, labelled; the listener's earlier
  edit is then undone or refused with its reason.

Sessions with `auto`, `steer`, `locked` and `steered_to` (each with a serde
default, skipped when empty) and `Recipe::Steer` groups read on older builds,
the recipe as `Other`.

What the DJ view had, and where it went:

| Control | Now |
|---|---|
| The `mixed` chip | gone; *Mix this queue* when the queue is not mixed |
| The cut style chips | gone from the screen; Settings keeps it for the plain queue, Live cuts *like a DJ* |
| Mix now | moved to Live |
| Candidates shelf (*Out of X*) | gone; the picker and *Request…* find the next track |
| Yours / mix / pinned / server marks, *keep N as planned*, *rehearse* | gone |
| Render ahead | gone as a control; always on, up to the furthest locked track |
| *Back to native* | gone |
| *End at* | gone; belongs to sets |
| Raw scores | gone; smooth / ok / risky |
| Timeline, ways and blends, picker, pins, fill between, crate, undo | stayed in Prep, which is now a set's timeline of the night, see *Sets and Prep* (undo also in Live) |

## Sets and Prep

A night prepared ahead: a **set** is a document with a slot, an energy curve,
a crate and its tracks and transitions, drafted by the server, planned on
Prep's timeline of the night, rendered in the background and started in
Live (`docs/superpowers/specs/2026-12-14-sets-and-prep-design.md`). It
replaces the Set screen's old Prep, the timeline of the queue with its
shape strip, way chooser, picker and crate, which edited the playing
session; Prep now edits the saved document and never what is playing. Live
keeps its meaning.

- **The document.** `stelly_core::sets::SetDoc`: a name, a revision, the
  slot (`Slot`: an optional day, start and end as minutes after local
  midnight, and the UTC offset of the device that made it; an end at or
  before the start is the next day, and *New set* refuses equal times), the
  curve, the
  crate, `crate_only`, the tracks and the plan, `doesnt_fit`, `short_by`,
  `seams` and `lengths`. A **curve** is 3 to 7 handles, a place in the slot
  and an energy, both 0 to 1, joined by a cubic that passes through every
  handle and never overshoots (`Curve::at`); four shapes start one:
  *warm-up → peak → close* (the default), *steady*, *build all night*, *two
  peaks*. A **crate** is tracks, each loose or pinned to a minute of the
  slot, an anchor. Each track is *mine* (put there by hand, moved, or
  anchored) or Stelly's, and *open* or *locked*; the plan holds the way into
  each track after the first, and a track with no way into it is a cut.
  `seams` are the rows where a new run starts, `lengths` each track's
  seconds where the server knows them.
- **Times.** `starts` gives each track's start in seconds from the slot's
  start on the clock of a mix segment (`MixSegment::spans`): a track mixed
  into starts in the middle of the transition into it, a cut at the end of
  the track before. The slot's time zone is the device's offset at the slot's
  own day and start, today's when it has none, read from the system's zone
  rules (`mktime`), not the webview. `Slot::minute_now` says where in the slot
  a unix time is, for a slot with no day on today or yesterday's, so 00:30
  is minute 90 of a 23:00 to 02:00 slot.
- **Stored in `mixes`.** A set is a row of the `mixes` table with four
  nullable columns, `set_json` (the whole document), `revision`,
  `opened_at` and `set_date` (`db.rs` `migrate()`). The mix's own columns
  are kept in step on every save, so `/api/mixes` lists, plays and renames a
  set as a saved mix as before, and a mix saved before sets reads as a set
  with no slot and no curve, every track its own and locked. The mix's plan
  has a way into every track: at a cut, where the set has none, a way that
  cuts from the last phrase into the next track's first, so an old app and
  a DJ export render the set whole. `/api/sets` lists them, those still to
  come or on soonest first, then those with no day newest first, then
  those played, the latest first, each as a `SetSummary` (slot, track
  count, seconds, risky count, how much is ready, why a piece can't be
  rendered, `short_by`).
- **Edits.** `POST /api/sets/{id}/edit` takes a revision and one `SetEdit`:
  rename, slot, curve, crate add, remove and pin, crate only, move (which
  makes the track an anchor), place, remove, lock, a way, and `Replace`,
  which restores a whole document and is what undo sends. An anchor, by a
  pin, a crate add or a move, past the slot's end (with five minutes'
  slack) is refused. A place or a remove plans, in the same edit, the best
  way between each pair of neighbours it left without one, at the run's
  tempo, as the editor ranks them; a pair with none stays a cut. An edit made
  against an older revision is answered 409 with the set as it is, and
  nothing is merged; one the document refuses is 422 with the reason. An
  edit, a delete of the set, and the old `DELETE /api/mixes/{id}` all stop a
  draft running for it.

### Drafting

*Draft the set* (*Draft again* once it has tracks) is a job on the server:
`POST /api/sets/{id}/draft` with the revision answers 202 with the job's
number, `GET` says how far it has got, `DELETE` stops it. A set at another
revision is 409 with the set; one with no slot or no curve is 422, "give the
set a slot to draft". It runs from the set as it was, on the blocking pool,
and keeps its result only if the set is still at that revision: a newer
draft or any edit cancels it, and one that finishes on a set that moved is
discarded. A finished draft is one revision, so one undo step.

- **What stays.** Every track the person put there or locked, every anchor,
  and a run of kept tracks beside each other keeps its ways. Only open
  tracks Stelly drafted are replaced. Drafting again draws again: the tracks
  the last draft chose and nobody kept are used only where nothing else
  mixes.
- **Anchors.** An anchor lands as near its time as whole tracks and a way in
  allow, usually within a minute or two. From 25 minutes before it the
  draft tries a few counts of tracks that bridge to it and takes the bridge
  when it lands within two minutes of the time; else a bridge into one of
  the two band tracks that mix best into the anchor (ok or better), landing
  it as near; else the nearer of the bridge and a run on from the last
  track with a cut into the anchor, a way winning a near thing, unless a run
  on with a cut into one of those two tracks lands it on time instead, so
  the cut falls on a drafted track and the anchor is mixed into. A loose
  crate track's place is arrived at the same way. A cut does not come more than two minutes early: a stretch that
  cannot land in time is walked on from a fresh track first. A stretch
  nothing mixes across ends in a cut, which the timeline shows as risky: the
  draft as a whole never fails.
- **The curve.** A drafted track's energy sits within 0.08 of the curve's
  at that minute, the band widening by 0.04, to 0.2 at most, while fewer
  than 20 tracks qualify. Every stretch is planned at its first track's
  tempo, as stelly-mix plans a run, ten minutes at a time so a long one
  follows the curve, so the night moves tempo at the tracks the draft keeps
  or by a cut. No song is played twice, nor another edit of it.
- **The crate.** Unless *crate only* is on, loose crate tracks are placed
  first, by energy so the crate's order makes no difference: each at the
  minute where the curve is nearest its own energy, at least 8 minutes from
  the others where the slot has room; the stretches between are then filled
  as usual. A loose track with no good way in from or out to the pool is
  listed as *doesn't fit* and never forced in. *Crate only* fills every
  stretch from the loose crate tracks alone.
- **The end.** The slot's end is a target: the draft stops at the first
  transition after it, so a set may run up to a track over. With *crate only*
  and too few tracks it stops where the crate runs out and says how short
  ("ends 01:20 · 40 min short", `short_by`); it never pads with cuts. When
  the crate runs out before an anchor, the anchor plays early after one cut,
  and the short-by says so.
- **Long sets.** A set over 60 tracks (`RUN_UP_TO`) is split into as few
  runs as hold it, each seam near where the rows left split evenly among
  the runs left, at the calmest *smooth* transition within a quarter run of
  there, by the curve's energy. A draft also plans a way between kept
  tracks beside each other that have none. The split is a seam. The way into a seam's track
  stays, which keeps the clock right, but `render_runs` starts a run there.
  A cut starts one too, so a set is rendered and started in the pieces
  `render_runs` gives, each a chain of tracks joined by their ways; a piece
  of one track plays whole.

### The timeline

Prep (`ui/prep/`) shows the open set; Library → Sets (`ui/sets.rs`, the
*Sets* chip) opens one, and *Add to set …* in a track's menu puts the track
in a set's crate. A set with no slot, a former saved mix, counts from 0:00
and has no curve to draft to; the header's *Give it a slot* asks for an
optional day, a start, an end and a shape, and sends the slot and then the
shape's curve. Opening a set tells the server (`POST /api/sets/{id}/opened`).

- **Library → Sets.** A line a set: name, then "Sat 23:00–02:00 · 41 tracks
  · 2 risky · rendered to 00:04", "Tonight" for a slot that is on, "ends 01:20 ·
  40 min short" when it falls short. Actions: *Start set*, open, rename,
  duplicate (a copy named "<name> copy", starting again at revision 0),
  delete, and the DJ export. *New set* asks for a name, an optional day,
  start and end, and a shape, and opens the set it makes in Prep (*Create*
  is off while one is on its way, whichever form asked). Former
  saved mixes are listed too and stay under *mixes*.
- **Blocks.** Along the clock, a block a track: as wide as it plays, as
  tall as its energy, coloured by its key; the person's solid, Stelly's
  lighter. The energy and key come from `/api/mix/briefs`. An anchor shows
  the time asked for beside where the track starts.
- **Transitions.** A thin bar between two blocks, coloured by level, *smooth*,
  *ok* or *risky* as in Live, a cut being risky, with the reason the
  transition carries on hover or tap ("key clash", "no way to mix"). A dashed line marks a seam. While the set plays, a line at the clock
  time.
- **The curve.** Drawn over the blocks with its handles; releasing one saves
  the curve and drafts the set again as one undo step. The shape select in
  the header does the same with a preset.
- **The header.** "23:00–02:00 · 41 tracks · 2 risky · rendered to 23:48",
  the shape, *Draft the set* or *Draft again* (showing the draft's progress,
  how much of the slot is planned, chunk by chunk, with *cancel* beside it
  while it runs), *crate only*, undo, and the zoom: the whole night, an
  hour, about 20 minutes. The night fits the width without scrolling
  sideways; the others scroll. On a phone, a night whose transition bars
  would be closer than 8 px opens on the hour until a zoom is chosen.
- **Undo.** The last 20 edits to the set, kept in the app per open set. A
  swapped track's place and remove, and a draft, are one step. Undoing sends
  the document as it was as a `Replace` against the revision now, so it is
  one more edit; a set changed elsewhere forgets what could be undone, since
  restoring it would throw that change away.
- **Two devices.** Edits go one at a time, each against the set as the one
  before left it. One refused as stale reloads the set, says "changed
  elsewhere — reloaded" and is not retried.
- **The editor.** A click on a bar opens the transition under the timeline:
  the two waveforms lined up at the run's tempo, mix points marked on both
  and drawn bolder for the chosen way, the best few other ways as mix points
  to click, the blend (*bass swap*, *crossfade*, *cut*), *hear 30 s*,
  *swap the track…* for another that goes between its neighbours, and *open*
  or *locked*. A click on a block shows its card: cover, title and artist,
  tempo, key and energy, when it plays, remove, *open* or *locked*.
- **Editing tracks.** A block dragged along the clock asks its track to play
  where it is let go, which makes it an anchor, and drafts the set again
  around it. A swapped track goes in with the ways the picker weighed it
  by. A track dragged from the
  crate or search over the timeline makes each gap glow by how well it goes
  in (`/api/mix/fits`), and goes in where it is let go.
- **The crate.** Beside the timeline, each crate track says where it is:
  "pinned 23:40", "pinned 23:40 · not in the set" when the draft could not
  use it, "plays 00:10" when the draft put it in, "not in the set · fits
  ~00:30" for a loose one (weighed against the set's gaps for the first few
  only), *doesn't fit*. Pin a time (any form a time input gives; one outside
  the slot is said as "22:50 is outside 23:00–02:00"), unpin, take out, or
  search above it to add more, each song once with its tempo, key and
  energy. Swapping out one of the person's picks says so in the picker,
  which lists each candidate's energy against the curve there, those near
  it first. Beside the
  timeline on a wide window, below it on a narrow one.

### Readiness

The server renders sets in the background (`set_renders.rs`) so they are
ready for the gig: one set at a time, the soonest first, those still to
come by their day and start in the slot's own time, undated ones after, the
one opened last first; a set whose slot is over is not rendered. A set is
rendered piece by piece, the pieces of `render_runs` as *Start set* loads
them, so what was rendered is what streams; everything renders, open
tracks included, but a piece of one track plays as a plain row and is not
rendered. A set's render goes to its end with nobody listening
(`RenderService::start_whole`), a track at a time when no render a
listener waits on wants the turn, and does not count against the renders
kept going for listeners. The keeper looks every
minute, every few seconds while a render goes, renders a set again when its
pieces are no longer the ones it asked for (a render takes over from the old
one what agrees with it), and checks that a render it counted done is still
there. A piece that fails, or that the render refuses (a track not
analysed, or analysed again since), is tried again after 10 minutes, then
20, doubling to two hours, and the set's line says "can't render: …". The
set list and Prep's header say how far it is ready: the stretch from its
start that is rendered or plays as plain rows, in seconds, over its length,
both as "rendered to 23:48", "waiting to render" before any of it is or
when the set changed since the keeper looked, nothing for a set with no
tracks. What the keeper saw is said only of the set as it is now.

Only sets that have been opened as one are rendered: one made or copied, or
opened in Prep, which stamps it with `POST /api/sets/{id}/opened`; a former
saved mix is rendered ahead once it has been opened. The render cache is 5 GB, as
`STELLY_MIX_CACHE_GB` says. When it is over, the renders of sets dated over
7 days ago, or undated and not opened for 7 days, are evicted first, oldest
first, and those of sets starting within the last day or still to come last;
sets that are stale are not rendered at all.

### Start set

*Start set*, on a set's line in Library → Sets, loads the set as it is saved
now into the play session and shows Live (`Op::StartSet`, `ui/sets.rs`).
With something queued, it first asks "Replace what's playing with
“<set>”?". A started set plays mixed, whatever the queue before it did. It
loads one segment for each piece of `render_runs`, back to back: a piece of
more than one track is a mix segment with the render made ahead for its
plan, which is found by the plan; a piece of one track, or one whose render
is refused, is plain rows, so the set still starts. Every track not marked
open is locked as a device's own are, so the keepers never touch it. The
session keeps its own copy of the set (`Session::set`: its id, slot, curve
and the revision it was at), so editing the set in Prep changes the saved
document and nothing heard; Live looks at the saved revision every half
minute and says "this set was edited since it started". Starting clears a
lit steer.

- **Starting late.** Inside the slot, `starting` begins at the last track
  whose start (`starts`) is not after `Slot::minute_now`, 02:00 being the
  next day on a 23:00 slot, and the pieces before the one holding it are left
  out. That piece is loaded whole and the session jumps to the track in it,
  at its beginning, not mid-track. Outside the slot, or with none, it starts
  at the first track.
- **The curve in Live.** While a set plays with a slot and a curve and no
  steer is lit, `Session::curve_energy` says the energy the curve asks for
  where a row will play. The endless keeper still carries a mix on first,
  by joining or making one, and the curve shapes only the list it falls back
  to when that cannot be done, a `Recipe::Steer` held at that energy: mix
  planning cannot take an energy yet (`MixSetRequest` has only `like`). Auto
  looks for the track that replaces a risky one among those near the curve's
  energy where the row plays, and only when none bridges its neighbours
  among all tracks. A lit steer leads over the curve for as long as it is
  lit.
- **Ending.** *Stop set* (`Op::EndSet`) ends the set and the queue plays on;
  a set also ends when its last row has played. Once it has ended, *Keep as
  played* saves the tracks that played, in the order they did, with the ways
  they were mixed by where the queue says them, as a new set "<set name> as
  played" with no slot and no curve.

## Steps

| # | Step | Cost | PR |
|---|---|---|---|
| 1 | `GroupKind::Other` catch-all; `GroupKind::Added`, every hand-added and loaded track in a segment; progress of a segment from the queue | M | #231 |
| 2 | The queue as segment cards: folded by default, progress, next up, actions, opened to show tracks; played segments folded above | L | #231 |
| 3 | Extend and skip on a segment: more of the same from its last track, or on to the next segment | M | #231 |
| 4 | Infinite: `endless` on the session, the server topping up in the last segment's mode, its toggle in the queue | M | #231 |
| 5 | Server: render a planned mix as a stream ahead of playback, encoded and kept, with its cues; serve it with ranges | L | #231 |
| 6 | `GroupKind::Mix`: a mix segment plays its stream, its time mapped to tracks for the queue, progress and skip | L | #231 |
| 7 | A mix mode in the generate panel: a set from a track, optionally towards a description, landing as a mix segment | M | #231 |
| 8 | Editing a mix segment: its transitions shown, keep to here and replan the rest, add and drop tracks; a track picked to replace one or go between two, from the server's ranking of what bridges them or a search | M | #231 |
| 9 | Track page: where to go next from `/api/mix/next`, each transition rendered on asking and played | M | #231 |
| 10 | Track page: the waveform with bars, phrases, sections and drops; peaks kept by the server | M | #231 |
| 11 | Saved mixes under Library: play again, export to the provider as a playlist | M | #231 |
| 12 | DJ exports from the desktop app: the server fetches the tracks and writes the folder with stelly-mix's export, the app saves it where it is asked, its library paths moved there | L | #231 |
| 13 | Retire stelly-mix's app: README pointing to Stelly, `app/` removed, library and command line kept | S | mix |
| 14 | The mixed queue: `mixed` and the cut style on the session, the server's mixer laying runs over the queue, runs played as mix segments are, gapless cuts between sources, the chip, the setting and the row marks | L | mixed-queue |
| 15 | Renders take over another's stream where their plans agree, frames without the bit reservoir; stretches rendered out of order for a far skip; the track itself played until its stream is there | L | mixed-queue |
| 16 | Mixing seen from the queue: the strip of what mixes next from the track playing, the picker on every row and gap with `Op::Place`, a track dragged over the queue showing how it mixes at each gap from `/api/mix/fits` | L | mix-in-queue |
| 17 | The DJ view: the track playing's waveform with its transition and a countdown, a timeline of the next tracks and how each goes into the next with replace, drop and insert, the shelf of candidates out of a chosen gap's track, the mixed and cut controls; the queue calm again, a track put next joining the segment playing | L | dj-view |
| 18 | Favourites radio: `Recipe::Favourites`, radio kept to liked tracks and liked albums' tracks, from a track or from the newest likes, carried on as itself; the chip on Favourites and the start and row menus | M | favourites-radio |
| 19 | Artist radio: `Recipe::Artist`, radio kept to one artist's tracks in the space, albums alternating, from a track or from the middle of their catalogue, carried on as itself; the chip on an artist's page and the start and row menus | M | artist-radio |
| 20 | The Set screen's Live tab: Now and Next, the next three transitions as smooth, ok or risky, locks, the Auto and Steer keepers, request and undo; the DJ view's controls moved to Live, kept in Prep or gone; Mix now's lead measured | L | set-live |
| 21 | Sets and Prep: the set document in the `mixes` table, drafted by the server as a cancellable job from a slot, a curve and a crate, Library → Sets, Prep's timeline of the night with its editor, crate and undo, sets rendered ahead in the background | L | set-live |
| 22 | *Start set*: a set loaded into Live piece by piece, the curve leading what Auto and endless add, stop set and kept as played | M | set-live |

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
- DJ exports want the tracks as files: decided in step 12, the server
  fetches them whole, in the quality asked for, and writes the folder with
  stelly-mix; the desktop app, the only one that writes a folder, fetches
  it file by file and moves the paths in its library files to where it
  lands. No reference render or cue sheet: a whole set rendered at once
  is more memory than the server has.
