# Using the app

The first launch opens a short tour. The places are down the left side, along the
bottom on a phone:

| place | what it is for |
|---|---|
| Library | what you have liked: tracks with their tempo and key, albums, artists, playlists |
| Discover | something to put on, tracks you have not heard, and what mixes with your set |
| Sets | the sets you prepare, rehearse and start; the one open is where every **+** in the app adds to |
| Map | the whole space; **Liked** and **Played** light up yours |

![The map: every analysed track, coloured by genre](map.png)

The app is the same on a phone, where it is also a remote for whichever of your
devices plays.

<img src="phone.png" alt="The library on a phone" width="300">

## Discover

**Put something on** has stations: one for each style you like enough of, your
favourites, somewhere new, and any you make from words, like "rainy Sunday jazz"
(under *All stations*). A station plays until you stop it. **Tune** on
its tile, or its card in the queue, has two faders: from what you know to what is
new to you, and from calmer to more energy. They change what comes next, not what plays.

**Dig** plays about 30 seconds of each track, near its drop when it has one, then
the next. Pick what to go through: new to you, just out, liked but forgotten, or
near what plays.

| key | |
|---|---|
| L | like it |
| → | next |
| X | not for me: Stelly never picks it for you again (*Settings → Not for me* undoes it) |
| M | more like this |
| A | add it to the set you work on |
| space | pause |

Your music pauses while you dig, and goes on when you leave. A room's music does
not stop, and a room's speaker cannot dig.

**For the set** shows tracks of its styles that mix with one it holds, and says
which.

## Rooms

A room is a speaker with a queue of its own that several people control: skip,
add, pause. Make one in *Settings → Rooms* on an admin device: a name, the device
that is its speaker, and who controls it. That device then plays only the room's
queue.

Pick the room from the speaker button in the player bar:

- if it is silent, your music moves there and goes on;
- if something is queued, you join it and nothing changes for those listening.

Your own queue stays as it was, and is there when you pick *Back to my own queue*.

While someone's set plays in a room, the others can only request tracks. One that
mixes goes in by itself; one that mixes with nothing waits under *Request*, in the
night, for whoever runs the set.

"Anyone at home" is whoever is on the same network as the speaker. A phone on
mobile data is not: choose the person by name instead.

## From a track

A track's page, or a right click on any row (a long press on a phone), starts
something from it:

| | |
|---|---|
| **More like this** | a radio: a walk to the nearest track not played yet |
| **Take me somewhere** | away from it, towards words you give or somewhere new |

## Fixing a set

*To do*, under the night, lists what is left to look at, each line with its best fix:
another track in the place of one of the two, one or two in between, or one taken out.
*Keep* takes it. Press the line, or its red ring on the night, to *Hear it* first, to
see other tracks, to edit the mix by hand or to leave it as it is; the next one opens
after. *Fix* does all those with a fix, each one step to undo, and says which need you.
Your own tracks are never touched.

A track dragged to another time moves alone: the others stay, and only the two places
around it are planned again. *Rebuild*, in *Plan*, is for a whole new night. Stelly picks at most
three tracks an hour of one artist, unless you ask for that artist.

## While a set plays

While a set plays, anything that would replace it asks first, and offers to take
the track as a request instead. Space plays and pauses; Escape shuts what is open.

The player shows the night: what plays, how long until it mixes out, what comes
next, and how late the end is. *Calmer*, *As now* and *More energy* change what
comes in ten minutes or more; with none lit, the night follows the set's own
curve. *Request* finds a track, and says when it would play and how it mixes
before you put it in. Behind ⋯ are the skip to the next track and the step back,
which cut at once instead of mixing, and *End the night*, which stops the music
now or after the track playing. What played is kept as a set, which you can
throw away.

While another device plays the night, a phone can play something of its own: press a
track and choose *Play it on this phone only*. Nothing done there reaches the night,
and *Back to* its name brings it back.

When the device that plays the night is closed, asleep or off the network, the others
say so and offer *Play on this phone*: the night goes on from there, and the first one
stops as soon as it is back. Nobody pressing it, that device plays on when it is back
within ten minutes, and stays paused after. The same goes for a computer that slept.

## When a track disappears

Music providers take tracks down. Stelly asks about the tracks of your coming sets
once a day, and a red mark in the bar says when one is gone. Press it for up to
three that mix with the tracks on either side, to hear and to swap in. Nothing is
put in without you, but the very same recording from another release, which it says.

Until you choose, the set plays around the hole, mixed on both sides of it. To be
told with the app closed, give an ntfy topic in *Settings → Messages*.

## Without a network

A set can be kept on the device (*Keep a copy here*, behind ⋯, a few hundred
megabytes for a night): it then plays, and can be started, with no network at all,
and is brought up to date by itself when the set changes. With or without a copy,
a connection lost while a set plays does not stop it: the device that plays holds
about the next hour, whatever you steered or put in, and once back, the server is
told where the set has got to, not the other way round. Lost for longer, the set
goes on from its copy at the next track not played yet; without one, the player says
*No sound*, and it starts again by itself when the server is back.

A track that can't play is skipped, and the player says which.

## Settings

**Settings** has the server, the stream quality (lossy, CD or hi-res, as far as the
provider has them), how radios and mixes come out, the people and devices, and
the pipeline, whose stages run on the server and **outlive the client** that
started them: start `analyse` from a phone and walk away.
