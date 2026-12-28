# One player, step 2: dig in the player

Spec: `../specs/2026-12-28-one-player-design.md`. Rehearsing, the set page and Live stay as they are.

## Decisions

- `Session::parts: Vec<Part>`, `Part { track, from, until, why }`, seconds of the track itself, by track as `picks` and `pins` are: the track type is the provider's. An older server knows none, an older app plays the track whole.
- `Op::Dig { tracks, parts, what, recipe }` starts one, `Op::Carry` brings more with their parts. `Op::Load` stays as it is.
- `Session::position` stays seconds into the track. Only what is shown counts from the start of the part: the seek line, the times, the lock screen.
- `Kind::Dig`, which goes on like a radio. An older app reads it as a list.
- `Recipe::Source { source, name }`: what Discover's sources find, heard whole or in part. `GenerateRequest::best` asks for the parts, `Step::part` brings them, from the same `/api/space/generate`. The endless keeper asks for parts while `what` is a dig.
- Any station can be dug too: its reason is worked out by the server from what the person likes.
- `Op::Whole`: the track playing loses its part and starts again. Next goes on digging.
- `Session::back`, the server's own, never sent: queue, groups, place, name and whether it played. `Session::back_to` is its name, sent. Set when a dig takes the place of something else with anything left to play. `Op::Back` brings it back. Any other `Load`, `StartSet` or `Clear` forgets it. Lost when the server starts again, and the button with it.
- `Update::digs`: the server knows parts. Without it, Discover shows only its stations, heard whole, and a star only its card.
- The server notes a part heard as Dig did (`heard`, never over a `never`), whoever pressed next. It is no listen and no skip.
- A star starts a dig of `Source::Near` it, the star first: "Near Lone". *More like this* does the same. Not while a set is live, where a star shows its card.
- A dig in a room is held by the same question as a set, once per dig.
- Discover is one list. The faders are in the player only. A row that plays shows pause, and pauses.
- `kept` on the server, a row for each person and track with when and from what. `GET`, `POST /api/kept`, `DELETE /api/kept/{track}`. *Keep* puts a track in the open set when the space holds it, else in Kept, and says which. A track put in a set leaves Kept.
- *Hear them* plays Kept whole, as a list. *Make a set of them* empties it into the set.
- Gone from the app: `ui/dig.rs`, `ui/sky.rs`'s sky, `View::Dig`, the stations' tiles and their faders, "For your set", Neighbours, Favourites radio from a track, Drift, Somewhere new, Wave, Keep for later. The server keeps answering for them. `preview.js` stays for hearing a transition.
- From the last review: `Session::chosen`, who last put a queue on since the server started; `place::wish()` counted by every start; a last wish that fails says why.

## Order

1. Core: part, dig, back, whole, chosen. Tests in `session.rs`.
2. Server: parts from generate, the keeper, dug, `digs`, kept. Tests in `listens.rs`, `playback.rs`, `endless.rs`, `kept.rs`.
3. App: the element plays parts (`player.rs`, `player.js`), shown times, Back to, the question in a room. Scenes and `player.test.mjs`.
4. App: the player's shape, Discover, the Map, Dig's page out.
5. App: Kept, Keep, menus and a track's page.
6. The lab: each at both sizes, a second device, a room, 2.22.0 each way.

## Tests

A part starts and ends the row, whole and part of the same track, a part leaves with its track; back once, after two digs, forgotten by each start, not over a live set; a dig neither a listen nor a skip, `never` not undone by next; kept twice, taken out, somebody else's; JSON both ways with 2.22.0.
