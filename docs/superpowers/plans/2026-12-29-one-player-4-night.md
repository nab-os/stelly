# One player, step 4: the night

Spec: `../specs/2026-12-28-one-player-design.md`. The last step.

## Decisions

- **A far jump** in a render that is there whole: a computer is given the stream from that place, `?at=`, as a rehearsal is. Only past ten minutes, only whole, never of a file held here. A hand-over away from it reads its time from where it begins. What is not rendered whole goes on as 2.24.0 does it.
- **The night is a shape of the player**, `ui/night.rs`: the strip, what plays, the countdown, what comes next, the steering, Mix now, Request, and one line that says when it ends. It fits the screen without scrolling at 390x844 and 1600x1000. Behind its ⋯: End the night, undo, the waveform and cut points. A set that starts opens it.
- **`live.rs` goes** with the tab, the steps' Live button and its place in the bar on a phone. What the rest used of it (levels, troubles, times) moves to `night.rs`.
- **Late or on time** is told from when the last track will end, against the slot's end. A night begun hours away from its slot only says when it ends.
- **Request** is a sheet over the player. The server weighs a track's places in one question for the whole list, so each says when it would play and how it mixes before it is put in.
- **Ending**: `Op::EndNight { after }`. Now, the music stops. After this track, `Playing::last` names it, nothing follows it, and it plays out by itself. The server keeps what played as a set, once, and says which in `Playing::kept`, for it to be thrown away. `Op::EndSet` stays for older apps.
- **On this phone only**: `Place::Device`, a session of the device's own, asked for with `alone`. The app follows it instead of the person's, as it does a room, so nothing done there reaches the night, and the night cannot send its sound there. Leaving it, or the app closing, stops it. Never kept for the next start.
- `Update::nights`: the server knows of these. Without it the app ends a set as before and does not offer the rest.
- **Everyday music is not mixed**: the app no longer offers it. The session, the server and their tests keep it, for older apps and for steering a set.
- An open step follows its set: asked again when the server's copy has moved on, unless something is being changed there.

## Order

1. The far jump, alone.
2. Core and server: ending, keeping, the device's own session, the places of a request.
3. App: the night, its line, ending it, Request.
4. App: the Live tab out, starting opens the night.
5. App: on this phone only.
6. App: everyday mixing out.
7. The Map on a phone, a set edited elsewhere.
8. The night in the lab, sound measured.

## Tests

Every scene of the player as it is. New ones: a far jump each way, an edit after one, its end; ending now and after this track, by the output and by another device; nothing of the device's own session reaches the person's; what played is kept once, also when the night runs out; late, early, on time, over midnight; JSON both ways with 2.24.0.
