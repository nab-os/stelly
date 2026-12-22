# Building Stelly

From source, and how it is packaged. To only use it, see the
[README](../README.md).

## What it needs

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

## Running it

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

### Without a provider

To try the app without a provider, build a synthetic corpus, eight fake albums run
through the real pipeline, and serve that:

```sh
cd server
cargo run --release -- demo /tmp/stelly-demo
STELLY_DATA_DIR=/tmp/stelly-demo/data cargo run --release -- pair --name demo --scope admin
STELLY_DATA_DIR=/tmp/stelly-demo/data cargo run --release -- serve
```

## The style model

Which styles a track is comes from a small model over its CLAP embedding,
`server/src/pipeline/styles.bin`. To teach it again from a library of your own:

```sh
python3 bench/train_styles.py data/stelly.db server/src/pipeline/styles.bin
```

It needs numpy. It prints what each style lets in of the others: read that
before keeping the file.

## Dev builds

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
packages are separate, see [docs/design.md](design.md#packaging).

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
