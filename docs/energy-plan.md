# Energy plan

A sixth way to make a list: **wave**, whose energy rises and falls along it,
calm at the start and at its highest at the end. Radio and neighbours keep
a list where it starts; a wave takes it somewhere, and back, and higher.
Each step is one PR; the PR that does a step marks it here.

## The shape

- **Energy is a blend, ranked.** CLAP's `mood.energy` axis ("energetic,
  intense" against "calm, gentle") 0.40, integrated loudness 0.25, tempo
  0.20, `mood.danceability` 0.15. Tempo is the stelly-mix beat grid's, read
  from `mix.bpm` through its own index, never the entries: the excerpt's
  detected tempo agrees with the grid on only 61% of tracks (half time on
  17%, 3:2 on 15%), gives ambient a median of 118 BPM and drum and bass 115,
  where the grid gives 173. On the 228k track space the grid covers 98.5%
  since 2026-12-06 (64% before the backfill of what failed on 2026-10-26,
  when no provider answered); the rest count as the mean tempo. Against a
  calm to intense ordering of 18 genres, the energy's genre medians agree
  at 0.975 with the grid's tempo, 0.967 with the excerpt's.
- **Raw measures, not the space's columns.** build-space scales each
  track's block to unit length after z-scoring it, so `mood.energy` there
  is energy against the track's seven other moods. The CLAP axes are
  scored again from each track's own embedding with the text tower's
  directions, and loudness read in LUFS; the space's columns stand in only
  without a tower. Whole-track measures from stelly-mix were tried in their
  place and lost: its phrases' onset rate runs against energy (-0.13 over
  genres), a blend of its loudness, onset rate, brightness and tempo orders
  genres at 0.928 against 0.971, and its whole-track loudness in place of
  the excerpt's changes nothing (0.971 both).
- Each measure is z-scored over the space, an unknown one counting as the
  mean, then the blend ranked into a percentile: 0 the calmest track, 1 the
  most intense. Worked out the first time a wave asks, in about 0.6 s on
  228k tracks. On the production
  space the calmest are spa and meditation music, the middle house, the top
  170 BPM trance, metal and fast rap.
- **Two shapes, the listener's pick.**
  - *sine*: up to 0.75 a third of the way, eased down to 0.35 at two
    thirds, up to 0.95 at the end, a wave and a half.
  - *saw*: a straight climb to 0.75 at half way, a drop to 0.30, a straight
    climb to 0.95.

  Both start at 0.10 and stay off the very ends, mostly oddities. The second
  climb goes higher than the first and the cool-down only part of the way
  back, so the list ends on its peak and its middle is a breather.
- **Reach, from near to everywhere.** At 0 a track's energy is its rank
  among the 500 tracks nearest the start, so a calm corner of the space has
  peaks of its own and a jazz list climbs within jazz; at 1, its rank in the
  whole space, for the full arc wherever it leads. In between, a blend.
  0.3 unless moved.
- **The walk is radio's, aimed.** Each step takes the best track not yet
  used, its similarity less the crowding, heard and artist pulls as radio
  does, and less `WAVE_PULL` = 0.75 per unit of percentile between its energy
  and the one aimed at there. Over 60 seeds of 20 steps the energy follows
  the shape at a correlation of 0.90 to 0.94, against radio's -0.03, at 0.78
  from one step to the next, against radio's 0.82.
- **Where it starts.** From a seed, or else from a track the listener
  knows, liked or heard, the one nearest their median energy first, a
  reroll passing to the next. Not their calmest: measured near it, even the
  peak of a wave is quiet (0.10 to 0.30 of the whole space, on the owner's
  history), where from the median one it ran 0.54 to 0.96.
  The list opens on the seed when it is calm enough where it is, otherwise
  on the calmest of its 64 nearest. The seed then comes in where the wave
  first reaches its energy, the way there kept among its 500 nearest so it
  does not come out of nowhere. With a seed, a reroll opens one further down.

## Steps

| # | Step | Cost | PR |
|---|---|---|---|
| 1 | Core: `energy` (the blend, the shapes), `Navigator::wave`, `Engine::energy` | M | this one |
| 2 | `Recipe::Wave { seed, shape, reach, skip }`, served by `/api/space/generate`; the app's wave mode: sine or saw, the reach slider, rerolls | M | |
| 3 | Tempo from the stelly-mix grid: `mix.bpm`, its index, filled on store and once from the entries; CLAP axes and loudness raw, not the space's normalised columns | S | |

## Later

- Under a wave's queue header, the energy it aimed at and the energy it got.
- Energy re-read when new mix analyses land, not at the next load of the
  space.
