# Stelly

A music player for DJs: dig for tracks, prepare a set that plays by itself, and
steer it on the night.

Every track becomes a point in ~80 dimensions where distance approximates how
alike two tracks sound. A catalogue's metadata stops at titles, credits and
genres (no BPM, no key, no energy), so all of that is computed from the audio
itself: what sounds alike, what mixes into what, and how well.

![Live: what plays now, when it mixes out, and what comes next](docs/live.png)

**Live** is the night: what plays, how long until it mixes out, how good the
next transition is. Take a request and it goes in where it mixes best.

![Prep: a set's slot, energy curve, vibe and tracks](docs/prep.png)

**Sets** are prepared in four steps. *Brief* says when, how the energy goes, the
style, vibe, and the tracks that must be in it; *Build* fills the rest around them;
*Check* rates every transition smooth, ok or risky; *Ready* says whether it can
be trusted, and starts it.

![The map: every analysed track, coloured by genre](docs/map.png)

The **Map** is every analysed track, near what it sounds like.

<img src="docs/phone.png" alt="The library on a phone" width="300">

The same app on a phone, for walking around with: every device of yours is a
remote for the one that plays.

## Shape of the system

Two programs, one of each side of a socket, and the music behind a third: a
**provider**, a small service in front of a catalogue that answers the
[provider protocol](https://github.com/nab-os/stelly-provider): search, a
track, an album, an artist and their discography, and where a track's audio
is. Stelly asks those and never learns what is behind them. A provider holds
whatever account its catalogue needs, and rations requests to it for
everything on the machine.

```
  stelly-server                                stelly (desktop, Android)
  ─────────────                                ─────────────────────────────
  the music through a provider                 neighbours · radio · path · drift
  crawl       likes → similar artists            → asked of the server
  analyse     middle 90s of each track         map, library, playback
                → CLAP (ONNX) + descriptors    caches the index, the map and
  build-space features → space.bin/json          the likes, opens on them
  layout      UMAP → map coordinates                     │
  space       loaded once, navigated per request         │
  embed       CLAP text tower                  plays the signed stream URL
         │                                               ▲
         └── /api/… + SSE for stage output ──────────────┘
                     audio never proxies
```

The server is one Rust binary: the API, the crawl and the whole analysis
pipeline, with CLAP running in ONNX Runtime. The apps are clients of it and
nothing else, there is no local mode, so a desktop on its own runs the server
beside it and pairs with it like any other device.

The part of the analysis that needs neither the network nor the database,
decoding, the descriptors and CLAP's audio tower, is a crate of its own,
[`stelly-audio`](https://github.com/nab-os/stelly-audio), open source and
shared with stelly-mix.

The space is queried, not synced: the server loads it once and answers every
walk, so a phone downloads nothing before it can generate, and opens straight
onto the app. A walk is a few milliseconds on the server, one round trip for
the client, with the weight sliders sent along with it. What a client keeps is
small and only a head start: the space's index, the map's points and the
likes, shown from the disk while the server is asked again.

Design notes, measurements and the space layout are in
[docs/design.md](docs/design.md).

## Setup

A Rust toolchain. The server needs nothing else; it fetches the CLAP weights
(~620MB, into `data/models/`) the first time a stage needs them, or up front:

```sh
cd server
cargo run --release -- models
```

The desktop app draws into a system webview, so on Linux it also wants GTK and
webkit headers at build time, without them the build stops at `glib-sys` with
`glib-2.0 was not found in the pkg-config search path`. `libwebkit2gtk-4.1` is
what wry links against; `libxdo` and the appindicator arrive via tao and
tray-icon:

```sh
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev \
  libgtk-3-dev libsoup-3.0-dev libxdo-dev libayatana-appindicator3-dev \
  librsvg2-dev libssl-dev
```

The server needs none of it: it depends on `stelly-core`, the half the two
share, not on the app, which keeps dioxus, wry and GTK out.

### Providers

The server asks a catalogue for nothing itself: its providers do, for every
program on the machine. `STELLY_PROVIDERS` lists them, most preferred
first, a token where one is wanted as the URL's user:

```sh
STELLY_PROVIDERS=http://127.0.0.1:7711,http://secret@127.0.0.1:7710
```

or `STELLY_PROVIDER_URL` (default `http://127.0.0.1:7710`) and
`STELLY_PROVIDER_TOKEN` for just one, from the environment or `.env`.
`stelly-server whoami` says what it found. `compose.yaml` runs one beside
the server.

Three exist: [stelly-qobuz](https://hub.docker.com/r/stellymusic/stelly-qobuz),
in front of a Qobuz account, stelly-ytmusic, in front of a YouTube Music
one, and [stelly-local](https://github.com/nab-os/stelly-local), in front of
a folder of music files:

```sh
stelly-local serve ~/Music          # http://127.0.0.1:7710
```

Stelly speaks in ids of its own, and keeps which providers' items each
stands for. One recording on two providers is one track, analysed once and
one point on the map, when their ISRCs agree; albums are matched by artist
and title, artists by name. What else is one recording, the dedupe stage
hears.
It plays and analyses from the first provider in the list that has it, the
next if that fails. Search, artist pages and playlists gather from all of
them; a search can be narrowed to one, from the list beside the search box
("in your space", "in all providers", "in Qobuz"...) or with
`/api/search?providers=local`. A provider that does not answer is
left out, asked again half a minute later, so one down holds nothing up: a
search waits six seconds for each at most.

A provider says what it can do: similar artists, which the crawl expands
through, the account's own likes and playlists, writing a playlist back,
following new releases. What none can, Stelly does without, and the app
does not offer.

An account's own likes on a provider become someone's in Stelly with:

```sh
stelly-server import --provider qobuz --user sasha            # tracks, albums, artists
stelly-server import --provider ytmusic --user lou --kinds tracks --dry-run
```

A database from before providers kept items in Qobuz's own shapes, keyed by
Qobuz's ids: the server has the provider that can convert them, the Qobuz
gateway, do so at start, once (`stelly-server convert-legacy` by hand), and
credits those ids to it. Keep it among the providers: without it, that
catalogue is nobody's, and only plays again once it is back.

## Running the pipeline

Every stage is a subcommand of the server, and also a button in the app's
**Pipeline** view, which runs the same code in the server's process.

```sh
cd server
cargo run --release -- whoami                   # each provider, and who it is signed in as
cargo run --release -- crawl --max-tracks 2000  # likes, then similar artists
cargo run --release -- analyse                  # fetch excerpts, extract features
cargo run --release -- dedupe                   # merge tracks that sound the same
cargo run --release -- build-space              # assemble vectors
cargo run --release -- layout                   # UMAP projection for the map
cargo run --release -- evaluate                 # space sanity check
cargo run --release -- status                   # what is done, what is due
```

Every stage is resumable: the crawl frontier lives in SQLite and analysis skips
what it has already done, so Ctrl-C and rerun is always safe.

To skip the queue for one thing, `analyse --track ID`, `--album ID` or
`--artist ID` catalogues it first if need be and analyses only that. In the
app, **Add to space** on a track, album or artist page does the same, then
rebuilds the space and the map. A backlog `analyse` already running pauses
for it and picks up where it was afterwards.

`analyse` stores the CLAP embedding and the descriptors and nothing derived, so
the mood and style scores, the weights and the PCA are all rebuilt by
`build-space` in seconds, change a label in `server/src/pipeline/labels.rs`
and rebuild, no re-analysis.

### Crawling

Seeds from everyone's likes, then expands outward through the provider's
similar artists. The likes keep the items they were made from, so seeding costs no requests; the app's crawl button seeds too, so a
like made since the last crawl is in it.

```sh
stelly-server crawl --max-tracks 5000   # likes, then similar
stelly-server crawl --no-seed           # resume the frontier only
stelly-server crawl --artist 43840      # one discography, queued
stelly-server crawl --album 0634904077969
```

Requests are limited to 2/s with retry-and-backoff on 429s, at the gateway:
one account pays for every call, and the crawl, `analyse`, every client's
browsing and whatever else uses the gateway share that one budget. The crawl
and `analyse` queue as bulk, so browsing goes ahead of them rather than
waiting its turn behind a backlog.

### Mixing

Beside the space's 90s excerpts, the server holds what
[stelly-mix](https://github.com/nab-os/stelly-mix) makes of whole tracks:
their beats, bars, eight-bar phrases, drops and each phrase's CLAP
embedding, which is what mixing from one track into another is chosen and
rendered from. A
whole track is ten times an excerpt's download and CPU, so it is analysed on
what is asked, never the whole catalogue:

```sh
stelly-server mix-analyse --album <id>                   # catalogued first if need be
stelly-server mix-analyse --artist <id>                  # or --track <id>
stelly-server mix-analyse --playlist <id>                # a provider playlist's tracks
stelly-server mix-analyse --favourites                   # the family's liked tracks and albums
stelly-server mix-analyse --mood "dark rolling techno" --count 200
stelly-server mix-analyse --around <track id> --count 50 # a track and its nearest in the space
stelly-server mix-analyse --artist-name "Lun"            # an artist's tracks in the space, and theirs
stelly-server mix-analyse --genre techno,house --limit 5000
```

An admin device can start the same with `POST /api/mix/analyse`
(`{"pick": "artist-name", "name": "Lun", "count": 20}`, `stelly_mix::api::Selection`;
`stelly-mix server-analyse "artist-name/Lun"` sends it), follow it with
`GET /api/mix/analyse` and stop it with `POST /api/mix/analyse/stop`. The
whole track comes as MP3 320 through the gateway and is dropped once
analysed; the analysis goes in the `mix` table. A track analysed before
drops, or by an older way of finding them, counts as not done: selected,
liked or played through, it is queued again, and only its drops are found,
from the audio and the beats it has. A download each, no CLAP.

Clients read it with `play` devices: `/api/mix/library`, `/api/mix/tracks`
(several at once, for a client mirroring the library), `/api/mix/next/<id>`,
`POST /api/mix/set` and `/api/mix/find?q=`, in `stelly_mix::api`'s shapes.
`stelly-mix sync` mirrors the library into stelly-mix's own, and its app does
at start, given `STELLY_SERVER` and `STELLY_TOKEN`.

The server builds stelly-mix's renderer, Signalsmith Stretch, from C++: the
build wants `clang` and `libclang-dev` besides the rest.

### Languages

While it runs, `serve` asks [LRCLIB](https://lrclib.net), an open lyrics
database, for each analysed track's lyrics by its title and artist, and its
album and duration where it has them, the user's own library first, and
keeps the language they are in, as `whatlang` tells it, never the lyrics:
one request at a time, about 80 a minute, and as long a pause as LRCLIB asks
for while it is busy, so a big library takes days. LRCLIB also says when a
track is instrumental. A track it has nothing for is asked again after 90
days. `serve --no-lyrics` turns it off, and sends nothing to lrclib.net.

A key registered as a server-side application in LRCLIB's
[developer portal](https://lrclib.net/developers), set as `STELLY_LRCLIB_KEY`
in the environment or the `.env` beside the provider settings, raises that to
a few a second, hours for a big library. A key LRCLIB refuses is dropped, with
a line in the log, and the lookups go on without it.

A whole library is quicker from a dump of LRCLIB's database, from
[lrclib.net/db-dumps](https://lrclib.net/db-dumps): about 48 GB gzipped, and
several times that unpacked, which `lyrics-import` does next to the download
first. It then matches every analysed track without a language the way the
API would, in minutes, and the requests are left to what is analysed after:

```sh
curl -C - -O https://db-dumps.lrclib.net/lrclib-db-dump-20261012T090639Z.sqlite3.gz
stelly-server lyrics-import lrclib-db-dump-20261012T090639Z.sqlite3.gz
stelly-server build-space
```

Run again, it uses what it unpacked and only tries the tracks that found
nothing. With Docker, the dump goes in a directory of its own, mounted:
`docker compose run --rm -v /big/disk:/dump server lyrics-import /dump/lrclib-db-dump-….sqlite3.gz`.

`build-space` makes a `language` block of it: a column for each language at
least 20 tracks are sung in, so two tracks in one language are closer than
two in different ones, while an instrumental, a track without lyrics or one
in a rarer language is no nearer or further from any. Its slider starts at
0.6. The app's track page says the language, and `/api/lyrics/<id>` does for
any client.

### Deduplicating

Catalogues file one recording under several entries, a single and its
album, compilations, reissues, clean and explicit editions, and providers
give it different ids and sometimes no ISRC. `dedupe` merges the tracks
that are one by their CLAP embeddings: cosine similarity 0.995 or more and
lengths within two seconds, or 0.999 between tracks whose ISRCs differ,
which only the same master reaches. A track merges with the one it is kept
as, never through a chain of others, so an audiobook's chapters in one voice
stay chapters. The one kept is the closest to a like; the others' providers'
items and likes become its, and `track_merges` remembers each merge, so an
id a device still holds keeps playing. Each run compares only what was
analysed since the last; on the production catalogue, the first merged
52,887 tracks of 192,410 in under a minute. `--dry-run` says what it would
merge.

## Running the app

Start the server, pair a device, and point the app at it:

```sh
cd server
cargo run --release -- pair --name desktop --scope admin   # prints a token, once
cargo run --release -- serve                                  # 127.0.0.1:7700

cd app
STELLY_SERVER=http://127.0.0.1:7700 STELLY_TOKEN=<token> cargo run --release
```

Without those two variables the app opens on a setup screen that asks for the
address and token once and remembers them.

The first launch opens a short tour. The places are down the left side, along the
bottom on a phone:

| place | what it is for |
|---|---|
| Library | what you have liked: tracks with their tempo and key, albums, artists, playlists |
| Sets | the sets you prepare; **Work on this** makes one the set every **+** in the app adds to |
| Live | what plays now and next, the set's steering, requests |
| Map | the whole space; **Liked** and **Played** light up yours |
| New releases | from the artists you like |

A track's page, or a right click on any row (a long press on a phone), starts
something from it:

| | |
|---|---|
| **More like this** | a radio: a walk to the nearest track not played yet |
| **Take me somewhere** | away from it, towards words you give or somewhere new |
| **Make a mix** | tracks mixed into each other as one continuous stream |

While a set plays, anything that would replace it asks first, and offers to take
the track as a request instead. Space plays and pauses; Escape shuts what is open.

A set in *Ready* can be kept on the device ("keep a copy here", a few hundred
megabytes for a night): it then plays, and can be started, with no network at all,
and is brought up to date by itself when the set changes. With or without a copy,
a connection lost while a set plays never stops it: once back, the server is told
where the set has got to, not the other way round.

**Settings** has the server, the stream quality (lossy, CD or hi-res, as far as the
provider has them), how radios and mixes come out, the people and devices, and
the pipeline, whose stages run on the server and **outlive the client** that
started them: start `analyse` from a phone and walk away.

To try the app without a provider, build a synthetic corpus, eight fake albums run
through the real pipeline, and serve that:

```sh
cd server
cargo run --release -- demo /tmp/stelly-demo
STELLY_DATA_DIR=/tmp/stelly-demo/data cargo run --release -- pair --name demo --scope admin
STELLY_DATA_DIR=/tmp/stelly-demo/data cargo run --release -- serve
```

## Hiding an artist

`blocked_artists` is a table everything honours: the pipeline will not crawl
them, follow them to their similar artists, analyse their tracks or place them
in the space, and the app hides what is already stored and refuses to play it.

```sh
stelly-server block "artist name"       # or an artist id
stelly-server block 224109 --reason "why"
stelly-server blocked                   # list
stelly-server unblock 224109
```

Or click **hide** on any artist or track in the app, from an `admin` device:
the space is the whole family's, so a `play` device sees the list but cannot
change it. The **Hidden artists** row in settings lists them with a way back.

Hiding filters rather than deletes, which is what lets a block take effect
immediately and be undone. `block --purge` deletes the tracks, features and
albums instead; re-run `build-space` and `layout` afterwards.

The match is on `artists.id`, so a featured credit that the provider files under a
different artist id can still surface, block those ids too. An ambiguous name
refuses to act rather than guessing.

## Devices and the network

Two scopes, both authenticated: `play` is browsing, navigating and minting a stream
URL, and **Add to space**, which is bounded; `admin` is crawling and
analysing the whole backlog, hiding artists, and pairing devices and adding people. A
`play` device can still pair more `play` devices for its own person, and revoke them. Each device gets its own token, stored
only as a SHA-256 hash, so one phone can be revoked without re-pairing the rest.

A person's devices share one queue. The speaker button in the player bar lists
the ones connected, under the name they were paired with, and picks which one
plays; the others become remotes for it.

```sh
stelly-server pair --name phone --scope play
stelly-server devices
stelly-server revoke 3
```

### A family

One server is sized for a family: a few people who trust each other, sharing
the one music account. It is not meant to be a public server, and nothing in
it tries to be.

Each person has their own devices, their own queue and their own likes. The
speaker in the living room only answers to the queue it was picked from, and
nobody sees anyone else's likes. What is shared is the music account and its
2 requests a second, though browsing goes ahead of a crawl in its queue,
its playlists, and the space, which the crawl grows from the whole
family's likes. Playlists exported from the app are named after whoever
exported them.

Likes are kept by Stelly and never written to the provider, and start empty: the
account's own favourites are not brought in.

```sh
stelly-server user add sam
stelly-server pair --name phone --user sam
stelly-server user list
stelly-server user rename sam samuel
stelly-server user remove samuel              # once their devices are revoked
```

An `admin` device can do the same from the app's settings: add someone
under **People**, then pair them a device. A `play` device sees and can revoke
only its own person's devices. A server from before users puts the devices it
already has under `owner`; rename that to whoever it is.

This speaks plain HTTP and binds to loopback. Anything beyond loopback belongs
behind WireGuard/Tailscale or a TLS proxy.

## Docker

The server ships as one image, so the machine that hosts it needs no Rust
toolchain.

```sh
docker run -d --init --name stelly -p 127.0.0.1:7700:7700 \
  -v stelly-data:/data --env-file .env stellymusic/stelly:<version>

docker exec stelly stelly-server pair --name phone --scope play
```

[`compose.yaml`](compose.yaml) is the worked version, pairing, the volumes and
the loopback-only port mapping.

The image carries the API and the whole pipeline; the CLAP weights are fetched
into the `/data` volume on first use (`docker exec stelly stelly-server
models` to do it up front). It is published to Docker Hub and GHCR with a
version tag and `:latest`, but everything here pins a version, so that pulling
never silently changes the server underneath a corpus that took hours to build.
`docker build .` reproduces it when you need to run uncommitted changes.

### Updating, and going back

The database is brought up to a new version when the server starts, and an older
server is not promised to read it after. So before moving to a new version, stop
the server and copy the database, both files of it:

```sh
docker compose stop server
docker compose run --rm --entrypoint sh server -c \
  'mkdir -p /data/before && cp /data/stelly.db* /data/before/'
# the new version in compose.yaml, then:
docker compose pull server && docker compose up -d server
curl -s http://127.0.0.1:7700/api/health      # {"ok":true,"ready":false,…}
```

`ok` is the server answering, which is what the container's health check goes by;
`ready` is the mix library read, before which music plays but nothing builds or
mixes. The first start on a new version can take minutes longer than later ones.

`stelly.db` cannot be made again without weeks of analysis, and `stelly.mix.bin`
beside it can, from the database: leave that one out of a backup. Keep a copy
somewhere other than the disks it lives on, with the providers' own sign-ins.

### Dev builds

Every push to `main`, and every pull request from a branch of this
repository, also publishes its image to GHCR alone, as
`ghcr.io/nab-os/stelly-server:main`, `:pr-<number>`, and `:sha-<commit>` for
one build exactly, never to Docker Hub. To run one, an override beside
`compose.yaml` keeps the pinned release the default:

```yaml
# compose.dev.yaml
services:
  server:
    image: ghcr.io/nab-os/stelly-server:pr-206
```

```sh
docker compose stop server     # a copy of the database first: a dev build may change it
docker compose run --rm --entrypoint sh server -c 'cp /data/stelly.db /data/stelly.db.before-dev'
docker compose -f compose.yaml -f compose.dev.yaml pull server
docker compose -f compose.yaml -f compose.dev.yaml up -d server
```

`docker compose up -d server` goes back to the release. A build the release
cannot read, after a schema change, wants the copy put back first.

The container binds `0.0.0.0` and publishes to `127.0.0.1`, which keeps the
loopback property above: the bind has to be `0.0.0.0` to be reachable across
the container boundary at all, so it is the *published* port that is
restricted.

Catalogue credentials are not this image's at all: the provider holds them,
in an image of its own, and [`compose.yaml`](compose.yaml) runs the two side by
side. The corpus, the space, the device tokens and the model weights all live
in the `/data` volume, which is the only thing here worth a backup, with the
provider's own.

## Android

A client like the desktop app, built for a phone.

```sh
cd app
. ./android-env.sh                 # ANDROID_HOME / NDK / per-API clang wrappers
dx build --release --platform android --target aarch64-linux-android \
   --no-default-features --features mobile

adb install -r ../target/dx/stelly/release/android/app/app/build/outputs/apk/debug/app-debug.apk
```

`--target` matters: without it `dx` builds x86_64 for an emulator, which will
not install on a phone. **arm64 only**, `manganis`, the asset crate dioxus
pulls in, refuses to build for 32-bit Android.

Pairing happens on a setup screen rather than through environment variables, and
is stored in `server.json` in the app's own data directory.

Use `dx`, not `cargo android build`, the two generate conflicting JNI
trampolines. `gen/`, `mobile.toml` and the `[package.metadata.cargo-android]`
block are leftovers from `cargo mobile init` and are unused.

## Packages

`.github/workflows/build.yml` tests and builds on every pull request, every push to
`main`, on `v*` tags, and on demand. A tag, which has to match the version in
`Cargo.toml`, additionally opens a GitHub release with everything attached, once
every package and the Docker image are built. `audit.yml` checks the dependencies
against known advisories, weekly.

| target | artifacts |
|---|---|
| Ubuntu 24.04 | `.deb`, `.AppImage`, `.tar.gz`, desktop and server separately |
| Ubuntu 26.04 | the same, built on 26.04 |
| Windows | x64 `-setup.exe` (per-user, no admin) and `.msi`, desktop only |
| Android | one signed arm64 `.apk` |
| Docker | `stellymusic/stelly` and `ghcr.io/…/stelly-server` |

Each Ubuntu release builds on its own runner, and the desktop and server
packages are separate, see [docs/design.md](docs/design.md#packaging).

The image is built and started on every push, so one that does not run fails next to
the `.deb`s, but only pushed to Docker Hub from a tag. It needs `DOCKERHUB_USERNAME` and
`DOCKERHUB_TOKEN` as repository secrets; the GHCR half uses `GITHUB_TOKEN` and
needs nothing.

To try a branch on a real host before a release, `docker-dev.yml` publishes
just the server image as `:dev` or `:nightly`: push to a branch or move a tag
with that name (`git push -f origin HEAD:dev`), or run it by hand on any branch
with `gh workflow run docker-dev.yml --ref <branch> -f tag=nightly`. It never
moves `:latest` or a version tag.

The Android job signs when it can read the keystore secrets and falls back to
an unsigned `…_arm64-unsigned.apk` when it cannot, rather than being skipped.
That fallback is there for pull requests from forks, which structurally cannot
read a secret: arm64 still gets compiled, it just produces a file `adb install`
will refuse. A **tag fails instead** of falling back, so a release can never
carry an APK nobody can install.
