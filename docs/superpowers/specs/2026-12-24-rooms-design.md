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

**Picking a room** is a choice of this device alone: your laptop can go on playing your own queue while your phone is in the kitchen. If the sound was coming out of this device, it stops, since you now follow the room; your own queue stays where it was.
- The room's queue is empty or has ended, and your music is playing: it moves there and goes on, as when you pick another of your devices today. Your own queue is kept, paused.
- The room's queue is empty or has ended, and you are not playing: you are in the room, with nothing queued.
- The room has a queue, playing or paused: you are in the room and nothing changes for those listening. The menu then offers "Play my music here instead", which asks first. During someone else's set it is not offered.

**In a room**, the whole app is about that room's queue: play, skip, add, the queue drawer, Live. The player bar always carries the room's name, on the phone too. Rows say who added them.

**Leaving**: pick "Just me" or one of your own devices in the same menu. The room plays on, and your own queue is back as it was. "Bring this music with me" moves the room's queue to your device instead, and stops the room. It asks first when others are in the room or your own queue is not empty, as it replaces it, and is not offered during someone else's set.

**Opening the app** puts you back in a room only if you were in it and it is still playing. Otherwise you are on your own queue.

**While a set plays in a room**, only the person who started it, admin devices and the room's own speaker can skip, pause, change the volume, edit or end it. Everyone else can request tracks, which go in where they mix best. Buttons they can't use are not shown; a line says "Sam's set is playing: you can request tracks". A paused set is still protected. One paused for an hour, or ended, no longer is: whoever controls the room may then play something else.

**The app says so when a room can't play**: "The living room's speaker is not connected", instead of a play button that does nothing.

**Setting one up**, in Settings, on an admin device: "Make this device a room" with a name, or the same on another device in the people list. A room then has: its name, its speakers (devices), who can control it (chosen people; at first whoever made it), and "Anyone at home too" (on at first). "Remove the room" gives its devices back. Only admin devices change a room; they can also control every room.

## Rules
1. A device made a room's speaker belongs to the room until it is taken out: what plays on it is the room's queue, whoever is holding it. That is what makes it a shared speaker.
2. Only a room's speakers make its sound. A phone in the room is a remote and never becomes the output by pressing play. With several speakers in one room, one plays at a time, picked in the menu.
3. The server checks every command: may this person control this room now, and, while a set plays, is it one they are allowed.
4. **Same network** is worked out by the server from addresses: the person's device and one of the room's speakers reach it from the same address, the same private IPv4 /24 or the same IPv6 /64. Behind a proxy it reads `X-Forwarded-For`, only when the request itself comes from a private address. An address that says nothing, loopback, a container's own gateway or Tailscale's range, never counts as home: in doubt, the answer is no. `STELLY_HOME_NETWORKS` can list ranges that always count, for setups where the speaker and the phones reach the server differently. A phone on mobile data does not count: that is what choosing people is for.
   The last address of a speaker is remembered while it is away, so its wifi dropping puts nobody out. A person who leaves the network keeps the room for ten minutes, then is back on their own queue, and the app says why.
   On the user's server (checked on 2026-12-24) this works without the setting: from home the proxy sees 192.168.1.x, from outside a public address.
5. **The room's speaker** can always follow the room, report what it plays, and control it, set or no set, whoever its owner is: it is in the room, and anyone at it could pull the plug. It leaves the room only from Settings.
6. **Requests** are an op of their own, `Request { track }`, and the server finds the place, as the app does today: it is how the server can allow them and nothing else. In a set that is not a mixed queue, a request never turns mixing on: it goes to the tracks set aside, where the person running the set can place it.
7. **Whose music it is**: each track of a room's queue carries who added it. A listen counts for that person. What Stelly adds itself (endless, Auto, steering) counts for whoever started the list or the set, whose likes and history it goes by.
8. **Undo** covers the edits it covers today, whoever made them, and says whose it undoes. During a set, someone who can only request can undo only their own request, while it is the last change.
9. Rooms, their speakers and people, and who started the set a room is playing, are kept in the database. A room's queue is held in memory and comes back after a restart as a person's does today, from the speaker's own copy. When a speaker's app is too old to say who added what, those tracks are nobody's, and who started the set is still known from the database.
10. An app too old for rooms still works: on a room's speaker it plays the room's queue without knowing; elsewhere it shows no rooms.

## The parts
- **server/playback.rs**: `Sessions::of` keyed by a place, `Person(user)` or `Room(room)`. In a room, the output is limited to its speakers, and play with no output picks a connected speaker or refuses.
- **server/routes.rs**: the three session routes take an optional `?room=ID`. Without it, a device goes to its own place: the room it is a speaker of, else its person's. New routes to list, make, change and remove rooms; the list says for each what plays, who is in it, and whether it can be controlled now.
- **server keepers** (`endless`, `mixer`, `auto`, `steer`) take the place, and the person they act for.
- **server/auth.rs**: tables for rooms, their people, and a device's room.
- **core/session.rs**: additive fields for who added each track and who started the list; the `Request` op; one function saying which ops a person may send while a set plays, used by both sides.
- **app/player.rs**: which place is followed, switching the event stream, and the two moves (my music to the room, the room's to me). Each device's own queue mirror is kept apart from the room's.
- **app**: the speaker menu, the player bar's room name, names on queue rows, the requests-only state, Settings.

## Tests that matter
- Someone neither chosen nor at home is refused, on commands and on the event stream.
- Leaving a room, or being put out of it, never changes one's own queue.
- Pressing play on a phone in a room never makes a sound on the phone.
- While a set plays, a requester's skip, pause, volume, clear and new list are refused by the server, and a request goes in.
- `X-Forwarded-For` from a public address is ignored, and an address that says nothing is not home.
- Picking a room with a paused queue or a paused set never replaces it without asking, and never at all for a set someone else started.
- A speaker is never refused its own room.
- A server with no rooms, and an old app, behave as before.

## Order of work
1. Rooms on the server: places, access, speakers, routes.
2. The app: menu, switching, player bar, settings.
3. Names on tracks, listens, requests only during a set, undo.

Each step can be tried on the trial server; nothing is released before all three.

## Left to the builder
The wording beyond what is quoted here, the shape of the routes and tables, how often the rooms' state is refreshed in the menu, and how a very old server is told apart.
