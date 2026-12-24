# Rooms — design

Date: 2026-12-24 · Branch: `rooms` · Mockups: B1 and B2 of https://claude.ai/artifact/F4gD2g6ainxDAcrevNxaVt

## Why
Each person has one queue, and nobody else can see or touch it. At home that is wrong for a shared speaker: when Sam's music plays in the living room, Lou can't skip a track or add one, on the same server and the same network. The user finds today's sessions "not satisfactory", wants playing to stay as simple as it is, and wants other accounts "on the same network or same group" to control the music "when wanted".

## Goals
- A speaker can be a **room**, with a queue of its own that several people control.
- Playing alone is exactly as today. A server with no room looks and works as it does now.
- Who may control a room: the people chosen for it, from anywhere, and anyone on the server who is on the same network as its speaker.

## Non-goals
- Guest codes, and guests without an account (option C, for later: a code would open one room).
- The same music in several rooms at once.
- Speakers that don't run Stelly (Chromecast, Sonos, Bluetooth pairing).

## Anti-goals
- Pressing play and not knowing where the sound will come out.
- Someone else ending a set that plays at an event.
- A room taking someone's own queue away from them.

## Approaches
- **A. Join a person's session.** Smallest change, but the music stays one person's: it leaves the room when they do. Not picked.
- **B. Rooms with a queue of their own. Picked by the user.** Fits a shared speaker best; costs a choice of where you play, which the design below keeps to one menu.
- **C. Invitation codes.** For parties. The user wants to consider it later.

How B is built, my call: a room is one more play session on the server, the same code as a person's under another key, rather than a made-up "Living room" account, whose likes, sets and history would be nobody's.

## What people see

**One menu, not a new screen.** The mockup's Rooms screen becomes part of the speaker button's menu, which is already where one picks where the sound goes. It shows rooms only when there are some the person may control:

```
  PLAY ON
  Just me
   ● Lou's phone            this phone
     Lou's laptop
  Rooms
     Living room            Sam · Harbour lights
     Kitchen                nothing playing
```

**Picking a room**
- Nothing plays there and you are playing: your music moves there and goes on, as when you pick another of your devices today. Your own queue is kept, paused.
- Nothing plays there and you are not playing: you are in the room, with whatever its queue holds.
- Something plays there: you are in the room and nothing changes for those listening. The menu then offers "Play my music here instead", which asks first.

**In a room**, the whole app is about that room's queue: play, skip, add, the queue drawer, Live. The player bar always carries the room's name, on the phone too. Rows say who added them.

**Leaving**: pick one of your own devices in the same menu. The room plays on, and your own queue is back as you left it, paused. "Bring this music with me" moves the room's queue to your device instead, and stops the room.

**Opening the app** puts you back in a room only if you were in it and it is still playing. Otherwise you are on your own queue.

**While a set plays in a room**, only the person who started it, and admin devices, can skip, pause, change the volume, edit or end it. Everyone else can request tracks, which go in where they mix best, as Live's requests do. Buttons they can't use are not shown; a line says "Sam's set is playing: you can request tracks".

**The app says so when a room can't play**: "The living room's speaker is not connected", instead of a play button that does nothing.

**Setting one up**, in Settings, on an admin device: "Make this device a room" with a name, or the same on another device in the people list. A room then has: its name, its speakers (devices), who can control it (chosen people; at first whoever made it), and "Anyone at home too" (on at first). "Remove the room" gives its devices back.

## Rules
1. A device made a room's speaker belongs to the room until it is taken out: what plays on it is the room's queue, whoever is holding it. That is what makes it a shared speaker.
2. Only a room's speakers make its sound. A phone in the room is a remote and never becomes the output by pressing play. With several speakers in one room, one plays at a time, picked in the menu.
3. The server checks every command: may this person control this room now, and, while a set plays, is it one they are allowed.
4. **Same network** is worked out by the server: the person's device and one of the room's connected speakers reach it from the same public address, the same IPv6 /64, or both from the same private network. Behind a reverse proxy it reads `X-Forwarded-For`, and only when the request comes from a private address. With no speaker connected, nobody counts as being at home. A phone on mobile data or a VPN does not count either: that is what choosing people is for. Losing it mid-way (the phone leaves the wifi) puts you back on your own queue, and the app says why.
5. **Whose music it is**: each track of a room's queue carries who added it. A listen counts for that person. What Stelly adds itself (endless, Auto, steering) counts for whoever started the list or the set, whose likes and history it goes by.
6. Undo in a room undoes the last change whoever made it, and says whose it was.
7. Rooms, their speakers and people are kept in the database; a room's queue is held in memory, like a person's, so a server restart empties it. A set in a room comes back after one as a set does today.
8. An app too old for rooms still works: on a room's speaker it plays the room's queue without knowing; elsewhere it shows no rooms.

## The parts
- **server/playback.rs**: `Sessions::of` keyed by a place, `Person(user)` or `Room(room)`. In a room, the output is limited to its speakers, and play with no output picks a connected speaker or refuses.
- **server/routes.rs**: the three session routes take an optional `?room=ID`. Without it, a device goes to its own place: the room it is a speaker of, else its person's. New routes to list, make, change and remove rooms; the list says for each what plays, who is in it, and whether it can be controlled now.
- **server keepers** (`endless`, `mixer`, `auto`, `steer`) take the place, and the person they act for.
- **server/auth.rs**: tables for rooms, their people, and a device's room.
- **core/session.rs**: additive fields for who added each track and who started the list; one function saying which ops a requester may send while a set plays, used by both sides.
- **app/player.rs**: which place is followed, switching the event stream, and the two moves (my music to the room, the room's to me). Each device's own queue mirror is kept apart from the room's.
- **app**: the speaker menu, the player bar's room name, names on queue rows, the requests-only state, Settings.

## Tests that matter
- Someone neither chosen nor at home is refused, on commands and on the event stream.
- Leaving a room, or being put out of it, never changes one's own queue.
- Pressing play on a phone in a room never makes a sound on the phone.
- While a set plays, a requester's skip, pause, volume, clear and new list are refused by the server, and a request goes in.
- `X-Forwarded-For` from a public address is ignored.
- A server with no rooms, and an old app, behave as before.

## Order of work
1. Rooms on the server: places, access, speakers, routes.
2. The app: menu, switching, player bar, settings.
3. Names on tracks, listens, requests only during a set, undo.

Each step can be tried on the trial server; nothing is released before all three.

## Left to the builder
The wording beyond what is quoted here, the shape of the routes and tables, how often the rooms' state is refreshed in the menu, and how a very old server is told apart.
