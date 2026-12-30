# A set on one page

Date: 2026-12-29. Mockups: https://claude.ai/artifact/GthqRrf53YkitZMKW6m7AF (private to the user), boards Tabs, Fix, Plan, Ready and Computer. Replaces the four steps of `2026-12-18-prep-four-steps-design.md`.

## Why

Brief, Build, Check and Ready are four screens that each draw the same night. Finishing a set means going back and forth: Check says what is wrong, Build rebuilds, Brief holds what the rebuild follows, Ready repeats Check's list. The person has to know which step holds what.

One page answers three questions: what is left to do, which tracks are mine, what was asked for.

## Goals

- The night stays in view whatever is being done to it.
- What is left is one list, with its fix on each line, done with one press.
- Nothing the four steps can do is lost (see the table at the end).
- Same page on the phone and the computer, laid out for each.

## Not in this

- How Stelly picks, mixes or fixes. No change on the server, no new stored field.
- The night being played (the player's own page) and the list of sets, but for where they lead.
- Downloading the mix as one file, the check of the evening before.

It fails if a fix touches one of the person's tracks unasked, if Start looks ready when the set isn't, or if a rare thing takes more presses than today.

## Approaches

- A, one long page: everything under the night, by scrolling. Simple, but My tracks ends up far down.
- **B, the night on top and three tabs under it. Chosen by the user.**
- C, keeping the steps and only merging Check with Ready. Cheapest, keeps the back and forth.

## The page

**Head.** Back, name, ⋯, Undo, Start. On the phone Undo shows only when there is something to undo. Start is always there and works at any time, as today; it is lit when nothing is left to do, plain otherwise. While this set plays it reads "Open the night".

**Line.** Slot, tracks, then the one thing that matters most: "mixing 40%", "9 risky", "5 min short", "ready". It replaces the row of checks.

**The night.** Today's chart. On the phone the whole night always fits, 200 px high at most; a place that opens zooms in around itself. The computer keeps its zoom buttons. It stays put while the list under it scrolls, and with it the bar that says what goes on and, on the phone, the tabs. The page goes back to its top when a build starts and when the tab changes. On a phone lying on its side it scrolls away with the rest, as there is no room for both.

**Pressing the night.** A red ring or a gap opens that place. A track opens its card. While the set is rehearsed, a press plays from there instead, as today, and the page says so. Dragging a track along the clock moves it, as today.

**Tabs on the phone.** To do (with its count), My tracks (with its count), Plan. **On the computer** To do and My tracks sit side by side and Plan is a panel opened by a button. With no tracks yet, Plan is on the left in place of To do, beside My tracks. Between the two, a narrow window gets the tabs.

**What opens.** Plan for a set with no tracks. To do for any other. A set opened from elsewhere on a place opens that place. The tab is kept while the set stays open.

## To do

Everything `to_check` lists today, in the order of the night, then what has no time. Each line: the time, what it is, and its fix.

| What | Line under it | Button |
|---|---|---|
| Risky mix or silence, a fix exists | "Swap Ethel for Almyra: smooth in, 4 min shorter" | Keep |
| Same, the only fix takes out something asked for | the reason | Open |
| Same, no fix | "160 to 146 BPM: no track bridges it" | Open |
| Track that can't play | its fix, or why it can't | Keep or Open |
| My track without a place, or outside the slot | why | Open: its card, with Take it out and its time |
| Note | its words | Done |
| Set too short or too long | "12 min short" | Plan |
| Mix failed for no known track | what the server said | none |

- A suggestion takes about 0.1 s (measured on 13 sets of 13 to 123 tracks: 0.05 to 0.21 s), so all are asked for when the list shows, three at a time, and again after an edit. Until its answer is in, a line keeps its height and says "Looking for a fix…".
- **Fix N for me**: N counts the lines with a Keep. It takes them one by one, each its own Undo, and says how many it fixed. Two neighbours can share a track, so one may go away with the other: it asks again before each, as today. It becomes Stop while it runs. Hidden at 0.
- After Fix, when most of what is left is tempo jumps, "A rebuild can take these out" with Rebuild, as today.
- Rehearse and Transitions only sit beside Fix. On the phone, Transitions only is offered once a rehearsal is on, next to its own controls.
- Kept or fixed lines leave the list at once. What was called fine leaves it too, and stays one press away under "2 left as they are".

**Nothing left.** "Nothing left to do", then: fits the slot, every track plays, mixed and stored. A line not true yet says so ("mixing, 40%") and has no tick. Under them Keep a copy here and Export. These two are also in ⋯ at any time.

**Ready** keeps today's rule: every check done and nothing left. Start is lit by it, and the list of sets says "ready" by it. An offline copy is not part of it.

## A place

A sheet over the lower half on the phone, a panel in the place of My tracks on the computer, so that the night and the list stay in view.

- "1 of 10 to do", previous, next, close. Escape and the phone's Back close it.
- What is wrong, in words. The best fix, with **Keep it** and **Hear it**.
- **Other tracks**: today's other fixes, then the picker.
- **Edit by hand**: today's editor for the mix points, the blend and the tempo, in the same sheet, grown to full height.
- **Leave it as it is**: today's "Fine as is". Not offered for a silence or a track that can't play.
- After Keep it or Leave it, the next one opens. After the last, the sheet closes on "Nothing left to do".

A mix that is fine opens in the same sheet, without a count or a fix. A track opens its card there: its time, Make it mine or Take it out, Other tracks.

## My tracks

Today's list with its search, in the order of the night. A line: cover, title, artist, its time in amber when asked for, "anywhere" when not, ×. Pressing the time changes it or sets it to anywhere. Tracks without a place come first, with why. Under them, "A few from" the artists and albums added, and how many of each.

Adding or moving a track never rebuilds by itself, except for a drag on the night, as today. A line says "2 not in the night yet" with Rebuild.

## Plan

The night of, from, to. Energy: the shapes and the handles. Feel: the words, your own words, how much it counts. No lyrics, Only my tracks, Styles.

- Everything is saved as it is changed; only the button changes the night.
- One button: **Build the night**, or **Rebuild the night**. Above it, what will happen: "Your 8 tracks stay. Stelly picks the others again, and you can undo it."
- Something changed since the last build puts a dot on the Plan tab and says what under the button: "energy and feel changed since".
- Without a slot, the button is off and says "Give the night a time first".
- While Plan is open the energy handles are on the night on top, the whole of it in view, on the phone and the computer. A press that misses them does nothing, and Plan stays. On touch each answers 22 px around it, the nearest one where two overlap. Outside Plan the night has none.
- A build pressed anywhere first saves the times typed in Plan, then builds on them.
- The button and the sentence over it stay in view at the bottom while the rest scrolls.

## While something runs

| State | Night | Under it |
|---|---|---|
| Loading | grey, its size kept | three grey lines |
| Being built | dimmed | "Building, 40%", Cancel, above the tabs. Lines, Keep and Fix are off; My tracks and Plan can be read |
| Waiting for the server to start | same | "The server is starting: the build runs after" |
| Built | new night | "101 kept, 14 new, 9 taken out", Undo; goes at the next edit. On to To do |
| Build failed | as before | why, Try again. Also said when its set is closed |
| Being mixed | as it is | the line under the name counts; nothing is off |
| Changed on another device | reloaded | "Changed on another device, so this is the new version." Undo starts afresh |
| Offline, copy kept here | shown | To do says "Fixes need the server". Edits off, Start works |
| Offline, no copy | last known | why, Try again |
| Playing now | line at the clock | Start reads "Open the night". Edits as today |
| Rehearsing | playhead | the rehearsal's controls take the place of Fix and Rehearse |
| Empty | the energy asked for, as a line | Plan open, in place of To do on the computer. On the phone To do says "Build the night first" |
| Nothing in My tracks | as it is | "Stelly picks everything. Add what you want to hear for sure." |

A build, a fix or a move never runs over another: the second waits for the first rather than being refused. That mends two known faults, Rebuild pressed during a move and a build failing unseen.

## Where the old steps went

| Today | Then |
|---|---|
| Brief: slot, energy, style, vibe, lyrics | Plan |
| Brief and Build: My tracks | My tracks |
| Build: Rebuild, Cancel, what changed | Plan; the line above the tabs |
| Check: list, Fix all, notes, off-vibe count | To do; the count goes at its end |
| Check: editor, risky stepper | A place, with previous and next |
| Ready: checks, Start, copy, export | Nothing left; head; ⋯ |
| Row of checks | the line under the name |

The words Brief, Build, Check and Ready are not used any more, nor "vibe" and "curve": Plan says Feel and Energy.

## Checks

- Each row of the two tables above is a test on the words and the button shown, without a server.
- "Ready", the count of To do and the list of sets agree for the same set, tested together.
- By hand in the lab on the phone and the computer, with pictures: an empty set to a ready one; ten places kept one by one, then undone back to the same set; Fix N stopped halfway; a build cancelled; the server stopped during a build.
- Presses counted against 2.26.0, for a set of 115 tracks with 10 places: never more than today for anything in the table, and at least halved for finishing the set.

## Order of the work

1. The page, its tabs and the head, with today's parts moved in. Usable on its own.
2. To do with its fixes on each line, and the sheet for a place.
3. Plan, My tracks and the states above.
4. The old steps removed, the readme's pictures, the phone.

One release at the end, not four: half of it would be worse than either.

## Mine to correct

Decided without asking, as each follows from the mockups or from today: To do opens first rather than the last tab used; a press on the night plays only while rehearsing; the sheet moves on to the next place by itself; Undo is hidden on the phone when there is nothing to undo; "vibe" becomes "Feel" and "curve" becomes "Energy".
