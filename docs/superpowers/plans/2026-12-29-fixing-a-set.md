# Fixing a set

From `../specs/2026-12-18-prep-four-steps-design.md`, slice 3, and what a test round found since: one track moved threw out 66 of 84, one artist was 35 of 85, "a few from" an album brought in most of the risk, a swap offered 68 minutes, and most risky places had nothing to be fixed with.

## Decisions

- **The server finds the fixes**, `server/src/fixes.rs`, asked for one place at a time: `POST /api/sets/{id}/fixes` with the revision and a transition or a track. It answers up to four, each a list of `SetEdit`s with every way in them, the transitions it makes and how they rate, and how much longer or shorter the night gets; or why there is none. The app shows and hears exactly what is then saved.
- **In this order**, the first kind that has one being the best: swap either side, one track between, two between, take one or two out. Every transition it makes is at least ok, at the tempo of the run it is in, and what follows still plays at that tempo.
- **What it may touch**: only Stelly's own picks. A track in My tracks, put there or locked stays. What it puts in stays Stelly's.
- **What it may put in** is what a build may: the set's styles, near the curve's energy, no lyrics when asked, no song twice, twelve minutes at most, the limit per artist.
- **A tempo of its own**: a run plays at one tempo, so no track between bridges 124 to 100 BPM. There, taking out what stands alone is the fix, or it says so.
- **Check** shows the best fix of the place chosen, with Keep, Hear it and Other fixes. Fix all I can does them one after the other, each an undo step, then says how many and why the rest need the DJ. Notes are never fixed by it: only the DJ knows what they meant.
- **A track moved** goes to the row nearest its new time. The picks stay. Where it left and where it lands are planned again, and mended by a fix where they would be risky, all one undo step. No build.
- **Three an hour** of an artist, when Stelly picks, the DJ's own counted, unless the artist was asked for.
- **"A few from"** goes in once the night is there: each in the place of a pick, where it mixes both ways at the tempo there, nearest the part of the night it is meant for. What fits nowhere stays out, and the build says of whom.
- An older app builds after a move as it did. On an older server the app does not offer fixes, and moves without mending.

## Order

1. Swaps: twelve minutes at most, lengths shown.
2. The limit per artist.
3. "A few from" that fits.
4. The search, and its route.
5. A move without a build.
6. Check: the best fix, heard and kept.
7. Fix all I can.
8. Measured on the lab's sets, both sizes.

## Tests

The search on made up libraries: each kind of fix, in order; nothing of the DJ's touched; what follows still in tempo; each why. That a fix applied rates as it said. The limit within a stretch and across two. A source at another tempo stays out and is said. A move keeps every other track. The words of a fix, of what is left, and of an older server.
