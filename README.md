# Stelly

A music player for DJs. Find tracks that go together, prepare a set that mixes
itself, and steer it on the night.

Stelly listens to your music to learn what sounds alike and what mixes well.

![The night: what plays now, when it mixes out, and what comes next](docs/live.png)

## What it does

- **Sets.** Say when you play, how the energy should go and which tracks must be
  in. Stelly fills the rest and mixes it all together.
- **The night.** Start a set and see what plays, what comes next and how good the transition is. Take
  a request, and it goes in where it mixes best.
- **Discover.** Hear the best 30 seconds of tracks you don't know, one after the
  other, or put on a station that fits your taste.
- **Map.** See your whole library, with similar tracks close to each other.
- **Radio.** Start from any track and keep going with what sounds like it.
- **Rooms.** Make a speaker a room, and everyone at home can change its queue.

It runs on Linux, Windows and Android. Your devices share one queue, so your
phone can be the remote for your computer.

## Preparing a set

![A set: its night, what is left to do and its tracks](docs/prep.png)

A set is one page: the night on top, what is left to do under it.

1. **Plan**: choose the hours, the energy, the feel and the styles, add your
   tracks, and Stelly picks the others around them.
2. **To do**: what is left to look at, each with a fix to hear and keep. Every
   transition is rated smooth, ok or risky.
3. **Start** it, or keep a copy on your device to play without a network.

You can leave the styles to Stelly: it works them out from the feel and your
tracks. If you choose several, those that don't go together each get their own
part of the night.

## Getting started

Stelly is an app and a server. The server gets the music from a *provider*: a
Qobuz account, a YouTube Music account, or a
[folder of music files](https://github.com/nab-os/stelly-local).

1. **Start the server.** Copy [`compose.yaml`](compose.yaml) and follow the few
   steps at its top. They end with a token: keep it.
2. **Install the app** from the
   [latest release](https://github.com/nab-os/stelly/releases/latest).
3. **Connect.** Open the app and enter the server's address and the token.
4. **Let it listen.** Like some music, then open *Settings → Pipeline* and run the
   stages in order. A big library takes hours, and you can close the app meanwhile.

The server is made for one person or a family, not for the open internet. To
reach it from outside, use a VPN such as Tailscale, or a proxy with TLS.

## More

- [Using the app](docs/using.md): what is where, offline copies, settings
- [Running the server](docs/server.md): providers, analysis, people and devices,
  updates and backups
- [Building it](docs/building.md): from source, for Android, and the packages
- [Design notes](docs/design.md): how it works and why
