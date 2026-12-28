# One player

## Why

Stelly has three players and one bar. The bar and the queue follow the session; Dig, transitions heard on their own and listening in Prep each play in an element of their own (`preview.js`, `set-player.js`) and hold the session meanwhile. So the bar names a song that is not the one heard, two play buttons on one screen say opposite things, and the lock screen and the other devices know nothing of it. The queue piles things up: a live set shows as "Mix" cards named after render files, with liked tracks behind it, and what was told to Live went on acting on everyday music.

A DJ uses Stelly at home, to dig, to prepare and at the event. Each should feel like the same player doing another thing.

## The rules

1. **What is heard is what the bar shows**, whatever started it. Pause, next, seek, volume, the lock screen, the speaker choice and remotes work on it.
2. **One thing plays at a time**, and has a name: an album, liked tracks, a radio, a dig, a rehearsal, the night. The queue is that thing, plus what was put next by hand.
3. **The player takes the shape of what plays.** The bar opens it. Live is that shape for a set, not a place.
4. **The night is protected.** While a set is live, anything else asks, and offers to put the track in the night.

## Decided by the owner (2026-12-28)

- The clickable prototype is approved as it is, with all ten extras below.
- After a dig or a rehearsal, a "Back to …" button brings back the music that was on. It never comes back by itself.
- While another device plays the night, a phone can play something else for its own listener, marked "on this phone only".
- Everyday music is not mixed. Only sets are.
- Earlier answers: the wave and the drift go; no tempo or key on Live; the music stops at the end of an album.

## What plays

| Kind | Name | Shape | Next | At the end |
|---|---|---|---|---|
| album, playlist, likes, one track | its title | cover, seek, Like, Keep | next track | stops |
| radio | "Dance radio" | the same, two faders | next track | goes on |
| dig | "New to you" | the same, why it is suggested, Not for me, Like, Keep, Play it whole | next suggestion | goes on |
| rehearsal | the set's name | the night with its playhead, whole night or transitions only, Note, Fix this transition | next track, or next transition | stops |
| night | the set's name | the night, countdown, what is next, calmer / hold / more, Mix now, Request | next track | offers to keep what played |

- **Radio and dig are one list of sources**, heard whole or by their best 30 seconds. Discover is that list and the choice.
- **A single transition** heard from a track's page or in Check is a rehearsal of two tracks.

## The queue

Title: what plays, by name. Then the track playing, then **Next, put in by you** (in the order put in, each can be taken out), then **Then, from …**. For a set: the whole night as a list with times, risky and request marks, what has played greyed, opened at what plays. No cards, no segments, no Keep going, no Smoothest order, no Clear on a set.

"Play next" puts a track after those already put next. "Add to queue" goes: with one thing playing, the end of it is not a place anyone means.

## What goes

- The Live tab and the steps in it; the players in Dig and Prep; the queue's segment cards.
- Mixing for a queue that is not a set: Mix this queue, Make a mix, Mix it in next, saved mixes made that way, Auto, and steering outside a set. A saved mix already is a set and stays one.
- Wave, drift, "Somewhere new" and "Favourites radio" in the Library, "More ways from here". One Radio from a track, artist or words stays.
- "Keep for later" as a hidden list. Requests in a room use the same list on the server: that part stays.

What is lost: a DJ who plays without a prepared set no longer has the queue mixed for them. A set can be made and built from a few tracks in seconds; if that turns out too slow at an event, "Mix from here" can come back as a set made on the spot.

## The ten extras

1. A now playing screen, on every device. From the Map too, over it.
2. Play on an artist.
3. The + in lists only while a set is open. Elsewhere a tap plays, and the menu has Play next and Keep.
4. A set opens by tapping it, and the open set is the one worked on. No "Work on this", no "Open in Prep".
5. A set in the list has one line of words ("2 risky", "ready") and no row of buttons or dots.
6. The server's chores live in Settings; elsewhere only when something fails.
7. No tooltip on a button that has words, and none that covers what it explains.
8. A track's menu: Play, Play next, Keep, Radio, and the rest under More.
9. No "risky" or "not mixed" outside a set.
10. The night is drawn once, the same in the set and in the player.

Keep needs a place: **Kept**, a list on top of Sets, as drawn on the first page the owner saw. It is part of this work because the player's Keep button has nowhere to put a track without it.

## How

- **The session stays the one truth.** It gains: what plays (kind, name, where it came from), for a dig the part and the reason of each track, for a set whether it is a rehearsal, and what "Back to" would bring back (queue, place, name). All optional to read, so an older app keeps playing and shows less.
- **Dig** loads as a radio whose tracks have a part: the element starts and ends there, as it already does for a track with silences at a cut. The server adds more as it does for a radio. Heard, Never and the reasons stay as they are.
- **A rehearsal** starts the set's pieces as the night does, without the clock, the guard, the record of what played, or listens counted. "Transitions only" is a way for the output to skip between stretches, so that next, the lock screen and remotes go transition to transition.
- **The queue is flat already.** "Put in by you" are the rows right after the one playing that a device put there.
- **On this phone only** is a session of the device's own on the server, beside the person's and the rooms'. The bar says it, with one button to go back to steering the night.
- **Rooms** keep their rules. On a room's speaker, a dig or a rehearsal asks first, as everyone hears it.
- `preview.js` and `set-player.js` are deleted at the end. Nothing else may make sound.

## Order, each step usable and released on the owner's yes

1. **The player and the queue.** The now playing screen, the queue by name, Play next in order, extras 1, 2, 3, 6, 7, 8, 9. The session's "what plays".
2. **Dig in the player**, Discover as one list of sources, Back to, Kept.
3. **Rehearsing in the player**, a single transition too, the set page and list (extras 4, 5, 10).
4. **The night.** Live as the player's shape, no Live tab, the guard's words, late or on time, on this phone only. Everyday mixing goes here, last, once nothing leans on it.

## Not in this work

The four steps of a set becoming one page. Suggested fixes and Fix all, still owed since 18 December: next after this. Guest codes for rooms.

## Done when

- On a phone and a computer, for each kind: the bar, the lock screen and a second device name what is heard, and pause and next work from each of the three.
- No `<audio>` outside the player.
- Starting any thing after any other leaves nothing of the first, except "Back to".
- An app at 2.21.0 on the new server plays an album, a radio and a set.
- The night's trials of 2.21.0 (server gone, dead line, stalled line, missing track) still pass.
