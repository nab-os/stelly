# Discover — design

Date: 2026-12-24 · Branch: `discover`, on top of `rooms` · Mockups: the page "After the design review" of https://claude.ai/artifact/UAFRpU9RhD5XJtcvS9MEC5

## Why
Stelly has analysed 233,347 tracks and its user heard 2,267 different ones between 25 October, when it began recording listens, and 21 December: under 1%. 37,517 tracks by artists they like were neither heard nor liked. Everything that finds music starts from a track or a word one already has in mind; nothing opens with "here is something". The user wants one place for three needs: music on while doing something else, hearing what they never heard, and finding tracks for a set.

## Goals
- One place, **Discover**, whose three sections are the three needs.
- Going through unheard tracks fast: seconds each, by ear, not by reading a list.
- Every suggestion says why, in words and on the sky.

## Non-goals
- Suggestions from other people's listening, or from outside the analysed library.
- A model that learns tastes. Likes, listens and "not for me" are used as they are.
- Changing what the Library, the Map or Prep do.

## Anti-goals
- A wall of shelves of equal weight, as streaming apps have.
- A made-up reason. No station name or "because" that the data does not carry.
- Dig touching the music that plays in a room or on another device.

## Approaches
- A. Shelves that say why. B. Dig, one track at a time. C. Stations to tune. **The user picked A with B and C inside it.**
- The design review then put the three needs in place of the shelves, and turned the shelves into Dig's sources.

## What people see

**Discover** is the second place, after Library, in the side bar and the tab bar. The app still opens on Library.

### Put something on
Stations, each one tap from playing, and each playing on by itself until stopped. A tile says the station's name and why it is there: "trance · 55 of your likes". Four show on a laptop and two on a phone; "All" opens the rest, with a field to make one from words: "rainy Sunday jazz".

Playing one replaces the queue, as playing an album does, and asks first while a set plays. It is a list in the queue like the others; its card there has two sliders:
- **what I know ↔ new to me**
- **calmer ↔ more energy**

Moving one changes what comes next, never what plays.

### Dig
The best 30 seconds of a track, then the next one. The section shows the first track waiting, why, and *Start digging*. Four sources, one picked at a time:

| source | what is in it |
|---|---|
| new to you | never heard nor liked: half by artists you like, half by others that sound close to what you like |
| just out | released in the last 30 days by artists you like, and in the library already. "See all" opens today's New releases page |
| liked, forgotten | tracks you like and have not played for 30 days |
| near what plays | the nearest you have not heard to the track playing; only shown while one plays |

Dig itself fills the screen on a phone, and the page on a laptop:
- **the sky**: the track on the map, with lines to up to three tracks you like, or play most, that it sounds close to. It is the reason, drawn.
- the cover, title, artist, tempo and key, and the reason in words;
- the waveform, with the part that plays;
- **like**, **next**, **not for me**; **more like this**; and, with a set being worked on, **+ its name** with how the track would mix there;
- *play it whole* plays it in the queue, next, and leaves Dig.

It goes on by itself at the end of the 30 seconds, which counts as *next*. On a laptop: L, →, X, M, A, and space to pause.

### For the set «Friday»
Only with a set being worked on. Tracks not in it that fit its styles and mix, smooth or ok, with one that is: "smooth after Night ferry". **+** adds as every + in the app does. With no set, the section is one line: "Work on a set to get tracks that mix with it".

### The first time
With fewer than 20 likes and no listens to go by: "What do you play?", the 14 styles as chips, and *Dig techno and trance*. Stations are then the picked styles, from the whole library.

### When there is nothing
- The space is not built yet: "Stelly is still listening to your library", with how far it is.
- A source is used up: "You have been through everything new for now", and another source offered. Never an empty card.

## Rules
1. **Where the 30 seconds start.** Four bars before the first drop that has 26 seconds left after it. With no drop known, the loudest stretch by its peaks; with none, from a third in.
2. **Dig plays on this device only.** Music playing on this device is paused, and goes on when Dig is left, as for transition previews today. Music in a room or on another device is not touched. On a device that is itself a room's speaker, Dig does not play: "This device is Living room's speaker: dig on another one".
3. **Hearing in Dig is not listening**: it does not count as a play. It is remembered, and Dig does not bring the track back for 90 days.
4. **Not for me**: Stelly never picks the track again for that person: not in Dig, stations, radios, endless queues, nor new builds of their sets, whether Stelly picks it from the space or from the mix library, and also out of an artist or album a set takes a few tracks from. It stays in search and albums, and playing it is still possible. Undo is offered for as long as Dig is open, and Settings lists them beside Hidden artists.
5. **More like this**: the next five come from the nearest to that track not heard yet, then the source goes on.
6. **Variety**: in any ten tracks of Dig, no artist twice, but for *just out* and *near what plays* when there is nothing else. The order is the same all day for one source and person, and new the next day.
7. **Stations come from what is there**:
   - a style makes a station from 20 likes in it (measured on 21 December: dance 198, rock 133, electro 106, hip-hop 100, pop 87, techno 70, trance 55, metal 50, house 35, soul 23, reggae 22). Ordered by how much it was played in the last 30 days, at most eight;
   - a time of day only names a station when the style is played at least 1.5 times as often then as overall, on ten different days or more. The times are morning 5 to 12, afternoon 12 to 18, evening 18 to 22 and night 22 to 5, where the listener is. It renames the style's station, all day long, and never adds a second one. On the real data that is morning hip-hop (1.7) and nothing else, not "late techno" (1.13);
   - *your favourites* (only what one knows) and *somewhere new* (only what one does not) are stations like the others, with no style of their own. They show once they can play: from 8 likes, and from one like or listen;
   - one made from words is kept until removed.
8. **What a station plays**: tracks of its style, or close to its words, chosen by how they mix with the last as radio does. *What I know* at one end is only likes and what was played; *new to me* at the other, only what was not. Energy: a station aims at the middle energy of its own tracks, and the slider moves that aim by at most a quarter of the scale either way. The aim holds for as long as the station plays: "more energy" does not climb without end.
   Tuning replaces everything the station still has queued. Starting a station puts out a steer lit in Live, which would otherwise take over from it. Where someone else's set plays in a room, a station cannot be started, and is not turned into a request.
9. Everything is one person's: their likes, listens, answers and stations.
10. An app without Discover keeps working, and shows a station in the queue as a list it cannot make again. A server without it: the app does not show the place.

## Look
Stelly's own system, `DESIGN.md`. The sky is Dig's one framed plate. A station's mark is a small constellation drawn from the real places of its tracks on the map. Star Blue only for what is selected or the main action; reasons in Haze; the mixing marks as in Prep. No new colours or type.

## The parts
- **core**: `Recipe::Station`; the shapes of a suggestion, a station and Dig's answers.
- **server**: `discover.rs` picks and explains suggestions; `stations.rs` finds stations and walks them; tables for Dig's answers and stations from words; a route for each.
- **app**: `ui/discover.rs` the page, `ui/dig.rs` Dig, `ui/sky.rs` the drawing; sliders on a station's card in `ui/queue.rs`; the place in `ui/nav.rs`; New releases leaves the side bar.

## Tests that matter
- A track answered "not for me" is in no pick of any kind afterwards, and is again once undone.
- Each source holds only what it says, for the person asking and not another.
- The reason given is true: the tracks named are liked or played by that person, and are among the nearest.
- On the measured data, stations are named for styles, and no time of day but the morning one is.
- Dig leaves a room's music, and another device's, playing.
- Sliders never change the track playing.

## Left to the builder
Exact weights within a source, the look of loading, how many suggestions are fetched ahead (enough for *next* to be instant), and the wording beyond what is quoted.
