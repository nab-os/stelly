# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

The apps are one Dioxus codebase rendered in a webview: a desktop app (Linux on WebKitGTK, Windows) and an Android app. Both are clients of a self-hosted `stelly-server`; there is no local mode.

## Users

DJs. Stelly started as its author's personal tool and has grown into a tool for DJs: people who dig for music, prepare sets ahead of an event, and play them out. Each runs their own server and pairs their own devices; a server can also have a few invited people and their devices (for example a phone that can only play).

Users are expert listeners who know their music and their craft, but a DJ new to Stelly must still be able to find their way.

## Product Purpose

Stelly is a music player for DJs to discover tracks and to prepare sets that play by themselves at an event. It treats music as a navigable space: every analysed track is a point where distance approximates how alike two tracks sound, so recommendation becomes geometry (nearest neighbours, a path that morphs from one track to another, a drift in a direction described in words).

Three jobs carry equal weight, and no screen may sacrifice one for another:
- **Discover:** the map, radio, paths, search, what to play next, new releases from liked artists.
- **Prepare:** a set in four steps (Brief, Build, Check, Ready): a slot, an energy curve and a vibe, the DJ's own tracks placed, Stelly's picks around them, every transition checked, the whole night rendered and listened to.
- **Run the night:** Live, what plays now and next, steering, starting a prepared set, a queue that mixes itself.

Success: a DJ walks into an event with a set they trust, rendered and checked, and spends the night steering instead of fixing.

## Positioning

The acoustic analysis is computed from the audio itself (tempo, key, energy, phrases, drops, and a CLAP embedding), because catalogue metadata stops at titles, credits and genres. That analysis powers both the map of the space and the transition planning: every transition in a set is rated smooth, ok or risky before the night, and the set is rendered as a continuous mix ahead of time. Discovery, set preparation and playback live in one tool against one analysed library.

## Operating Context

- At home or in the studio: digging through the map, radio and search on the desktop app; preparing sets over several sessions.
- At an event: the laptop by the sound system plays the set and is glanced at, touched rarely; the DJ steers from the Android app on a phone while walking around. Both are used in low light and must be readable at a glance.
- Music comes from a provider service (such as Qobuz) behind the server; audio streams to the device from signed URLs.
- Sets export for DJ software (Rekordbox, Serato, Traktor, Engine DJ) as a fallback.

## Capabilities and Constraints

- Library: favourites, playlists, albums, artists, tracks with credits and mixing analysis, search in the analysed space or the provider's whole catalogue, new releases.
- Generate: radio, path from A to B, waves, drifts, mood from words; a mixed queue.
- Map: a 2D projection of the analysed space coloured by genre.
- Sets: My tracks and Stelly's picks, energy curve, vibe, transitions rated smooth / ok / risky, "fine as is", notes, listen to the rendered night or transitions only, a checklist (fits the slot, risky count, tracks that can't play, rendered, offline copy), Start this set, Live.
- Multi-device: one queue across devices; devices have roles (admin, play).
- Terminology in use: My tracks, Stelly's pick, set, run, transition, smooth / ok / risky, fine as is, Brief / Build / Check / Ready, Live, the space, the map, radio, path.
- Must work at desktop sizes and at phone width (360px and up), with pointer and touch.
- Old apps and servers drift apart; the app says when its server is too old for a feature.
- A set can be kept on a device to play with no network; the copy is optional, so a set is ready without one.

## Brand Commitments

- The name Stelly evokes stars and constellations: tracks as points of light, sets as constellations drawn through them. Formerly called 2kHz.
- Voice: plain, short, lowercase-leaning UI words that say what happens ("plays the set's own mix, from the top", "swap it"), never marketing language.

## Evidence on Hand

- Screenshots in `docs/favourites.png`, `docs/map.png`, `docs/phone.png`.
- The design review of every current screen (December 2026) found the map the strongest screen and inconsistent controls the main weakness.
- No testimonials, user counts or press exist; do not invent any.

## Product Principles

1. **Three jobs, one tool.** Discover, prepare and run the night are equals; moving between them must be one step, not a different app.
2. **Trust before the night.** What Stelly shows about a set (fits, risky, can't play, rendered) is never optimistic; a DJ must be able to rely on it at the event.
3. **The DJ's choices are theirs.** Stelly fills around the DJ's own tracks and never moves, removes or re-times them without asking.
4. **Glanceable in the dark.** At an event, state is read in a second from a laptop across the booth or a phone in hand.
5. **Expert, not cryptic.** Dense information is welcome, unexplained signs are not.

## Accessibility & Inclusion

- Low-light reading at a distance on the laptop and in hand on a phone.
- Touch targets for phone use while moving; pointer precision on desktop.
- Keyboard use on desktop (space to play, N for a note) needs visible focus.
