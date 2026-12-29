//! The play queue, by the name of what plays: over the screen from the right,
//! or on a phone a drawer from the bottom.
//!
//! Anything but a set is what plays, then what was put next by hand, in the
//! order it was put in, then the rest of what was put on, see `Everyday`. A
//! set is the whole night as one list with its times, opened at what plays,
//! see `Night`. A tap plays a row, but not on a night, unless it is only
//! rehearsed: its menu does.
//!
//! Rows reorder by dragging (after a long press, on a touch screen), and leave
//! by a swipe or the cross. The gestures live in `queue-drag.js`. A track
//! dragged from any list over the queue shows at each gap still to come how it
//! would go in there, see `mix_drag`, and a pick for a row or a gap opens under
//! it, see `mix_pick`.

use super::generate::Generator;
use super::night::gap_level;
use super::menu::{menu_button, open_menu, ContextMenu, MenuTarget};
use super::mix_drag::{use_mix_drag, DropGap};
use super::mix_edit::remove_row;
use super::mix_pick::PickUnder;
use super::player::{move_to, play_at, Player};
use super::{icons, row_keys, Cover};
use crate::catalogue::RemoteTrack;
use crate::session::{mixed_at, GroupKind, Kind, May, Session, What};
use dioxus::core::Task;
use dioxus::prelude::*;
use std::ops::Range;
use stelly_core::mixing::Level;

/// How long the drawer takes to slide shut, `.queue-drawer`'s transition on
/// a phone.
const SLIDE: std::time::Duration = std::time::Duration::from_millis(200);

/// How many rows to come are drawn at first, and how many more each time the
/// end of them is near.
const ROWS: usize = 60;

/// How often the clock a night's times are told from is read.
const CLOCK_EVERY: std::time::Duration = std::time::Duration::from_secs(20);

/// The local clock, in seconds since midnight, once it is known.
pub fn use_clock() -> Signal<Option<f64>> {
    let mut now = use_signal(|| None);
    use_future(move || async move {
        loop {
            // Not answered as a screen opens, it is asked again at once.
            match super::dj::local_seconds().await {
                Some(read) => {
                    now.set(Some(read));
                    tokio::time::sleep(CLOCK_EVERY).await;
                }
                None => tokio::time::sleep(std::time::Duration::from_millis(300)).await,
            }
        }
    });
    now
}

#[component]
pub fn QueueView() -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let mut queue_open = player.queue_open;
    use_mix_drag();

    // Long-lived: this component stays mounted whether or not the drawer is
    // open, so the channel outlives any one gesture. The script delegates
    // from the document and the drawer, so it does not care that the rows
    // come and go, nor that they are only up while the drawer is open.
    use_future(move || async move {
        let mut handle = document::eval(include_str!("../../assets/queue-drag.js"));
        while let Ok(message) = handle.recv::<serde_json::Value>().await {
            let at = |key| message.get(key).and_then(|v| v.as_u64()).map(|v| v as usize);
            match message.get("type").and_then(|v| v.as_str()) {
                Some("move") => {
                    if let (Some(from), Some(to)) = (at("from"), at("to")) {
                        move_to(player, from, to);
                    }
                }
                Some("remove") => {
                    if let Some(index) = at("index") {
                        remove_row(player, generator, index);
                    }
                }
                Some("close") => queue_open.set(false),
                _ => {}
            }
        }
    });

    // The rows are up only while the drawer is open, and while it slides
    // shut. Closed, it is hidden, and every row of a 500-track "play all"
    // was being drawn there for nobody. Taken down rather than kept once
    // opened: the queue is mostly replaced from the library, with the drawer
    // shut, and opening it again draws them in the time the first opening
    // did.
    let mut rows_up = use_signal(|| false);
    let mut closing = use_signal(|| None::<Task>);
    use_effect(move || {
        let open = queue_open();
        if let Some(task) = closing.write().take() {
            task.cancel();
        }
        if open {
            if !*rows_up.peek() {
                rows_up.set(true);
            }
        } else if *rows_up.peek() {
            closing.set(Some(spawn(async move {
                tokio::time::sleep(SLIDE).await;
                rows_up.set(false);
            })));
        }
    });

    let what = use_memo(move || {
        let session = player.session();
        session.what_plays().map(|what| (what, session.set.as_ref().map(|set| set.ended)))
    });
    let shown = queue_open() || rows_up();
    let menu = use_context::<ContextMenu>().0;

    rsx! {
        // Always mounted, so opening and closing can slide rather than pop.
        // Over whatever screen shows, which stays as it was beneath: opening
        // the queue never takes anyone anywhere.
        section { class: if queue_open() { "panel queue-drawer open" } else { "panel queue-drawer" },
            "aria-label": "Queue",
            "aria-hidden": "{!queue_open()}",
            // Phone only: pulled down, it closes the drawer.
            div { class: "drawer-handle" }

            div { class: "queue-head",
                match what() {
                    None => rsx! { h2 { "Queue" } },
                    Some((what, night)) => rsx! {
                        div { class: "queue-title",
                            span { class: "muted",
                                match (night, &what.kind) {
                                    (Some(false), _) => "The night",
                                    (Some(true), _) => "This set is over",
                                    (None, Kind::Rehearsal { .. }) => "Rehearsing",
                                    (None, _) => "Playing from",
                                }
                            }
                            h2 { class: "ellipsis", "{what.name}" }
                        }
                        // Nothing here is for a night to be emptied by.
                        if night != Some(false) && *player.may.read() == May::All {
                            {menu_button(menu, MenuTarget::Queue)}
                        }
                    },
                }
            }

            if shown {
                match what() {
                    None => rsx! { p { class: "muted", "Nothing plays. Pick something to hear." } },
                    Some((_, Some(_)) | (What { kind: Kind::Rehearsal { set: Some(_) }, .. }, None)) => rsx! { Night {} },
                    Some((what, None)) => rsx! {
                        if what.kind == Kind::Mix {
                            SaveMix {}
                        }
                        Everyday { name: what.name }
                    },
                }
            }
        }
    }
}

/// A mix playing can be kept as a set.
#[component]
fn SaveMix() -> Element {
    let player = use_context::<Player>();
    let session = player.session();
    let mix = session.current().and_then(|track| session.group_of(track.id)).filter(|group| matches!(group.kind, GroupKind::Mix(_))).map(|group| group.id);
    rsx! {
        if let Some(group) = mix {
            div { class: "queue-does", super::mixes::SaveMixAction { group } }
        }
    }
}

/// The track playing, what was put next, and the rest of what was put on,
/// `name`.
#[component]
fn Everyday(name: String) -> Element {
    let player = use_context::<Player>();
    let mut most = use_signal(|| ROWS);
    let session = player.session();
    let Some(playing) = session.current().cloned() else { return rsx! {} };
    let by_hand = session.by_hand();
    let rest = by_hand.end..session.queue.len();
    let shown = rest.start..rest.end.min(rest.start + most());
    let more = shown.end < rest.end;
    let in_room = player.room.read().is_some();

    rsx! {
        div { class: "queue-list",
            ol { class: "queue-rows still", Row { row: session.index, track: playing, side: "now" } }
            if !by_hand.is_empty() {
                h3 { if in_room { "Next, put in by hand" } else { "Next, put in by you" } }
                Rows { rows: by_hand, by_hand: true }
            }
            if !rest.is_empty() {
                h3 { "Then, from {name}" }
                Rows { rows: shown }
                if more {
                    span {
                        key: "{most}",
                        class: "rows-ahead",
                        onvisible: move |event: Event<VisibleData>| {
                            if event.is_intersecting().unwrap_or(false) {
                                most += ROWS;
                            }
                        },
                    }
                }
            }
            if *player.endless.read() && !rest.is_empty() {
                p { class: "muted queue-end", "It goes on by itself." }
            } else if session.what.as_ref().is_some_and(|what| what.kind == Kind::Dig) {
                p { class: "muted queue-end", "Nothing more of it for now." }
            } else if rest.is_empty() {
                p { class: "muted queue-end", "Nothing more. The music stops here." }
            }
        }
    }
}

/// Rows of the queue one drags among, by where they are in it.
#[component]
fn Rows(rows: ReadSignal<Range<usize>>, #[props(default)] by_hand: bool) -> Element {
    let player = use_context::<Player>();
    let queue = player.queue.read();
    let rows = rows();
    // Of a dig's, the part that is heard.
    let parts = player.parts.read();
    let long = |track: &RemoteTrack| parts.iter().find(|part| part.track == track.id).map_or(track.duration_label(), |part| super::player::clock(part.length().round()));
    let tracks = &queue[rows.start.min(queue.len())..rows.end.min(queue.len())];
    let keys = row_keys(tracks.iter().map(|track| track.id));
    rsx! {
        ol { class: if by_hand { "queue-rows by-hand" } else { "queue-rows" },
            for ((row, track), key) in rows.zip(tracks.iter().cloned()).zip(keys) {
                Row { key: "{key}", row, side: long(&track), track, by_hand }
            }
        }
    }
}

/// A track of the queue; `side` is what is said at its end.
#[component]
fn Row(row: usize, track: RemoteTrack, side: String, #[props(default)] by_hand: bool) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let mut menu = use_context::<ContextMenu>().0;
    let now = use_memo(use_reactive!(|row| *player.index.read() == row));
    let pinned = player.pins.read().contains(&track.id);
    rsx! {
        li {
            class: if now() { "queue-row playing" } else { "queue-row" },
            "data-track": "{track.id}",
            "data-row": "{row}",
            "data-pinned": pinned.then_some("true"),
            onclick: move |_| {
                if !now() {
                    play_at(player, row);
                }
            },
            // From a right-click, or a row held and let go, see queue-drag.js.
            oncontextmenu: move |event: Event<MouseData>| {
                event.prevent_default();
                open_menu(&mut menu, &event, MenuTarget::QueueEntry(row));
            },
            Named { track: track.clone() }
            span { class: "muted duration", "{side}" }
            if !now() && !pinned {
                button {
                    class: if by_hand { "queue-remove always" } else { "queue-remove" },
                    "aria-label": "Take {track.title} out",
                    onclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        remove_row(player, generator, row);
                    },
                    {icons::close()}
                }
            }
            Under { row, track_id: track.id }
        }
    }
}

/// A row's cover, title and artist, and in a room who added it.
#[component]
fn Named(track: RemoteTrack) -> Element {
    let player = use_context::<Player>();
    let pinned = player.pins.read().contains(&track.id);
    let who = player.room.read().as_ref().and_then(|room| room.adder(track.id).map(str::to_string));
    rsx! {
        Cover { url: track.image.clone(), class: "thumb" }
        div { class: "queue-text",
            span { class: "title", "{track.title}" }
            span { class: "muted ellipsis", "{track.artist}" }
            if let Some(who) = who {
                span { class: "muted queue-who", "added by {who}" }
            }
            if pinned {
                span { class: "muted queue-who", "pinned" }
            }
        }
    }
}

/// Under a row still to come: the marker of a track dragged over the gap
/// after it, and the picker for it when one is open.
#[component]
fn Under(row: usize, track_id: i64) -> Element {
    let player = use_context::<Player>();
    if row < *player.index.read() {
        return rsx! {};
    }
    let (to, in_mix) = {
        let (queue, groups) = (player.queue.peek(), player.groups.peek());
        (queue.get(row + 1).map(|track| track.id), mixed_at(&queue, &groups, row).is_some())
    };
    let group = player.groups.read().iter().find(|group| group.tracks.contains(&track_id)).map_or(0, |group| group.id);
    rsx! {
        DropGap { at: row + 1, from: track_id, to, in_mix }
        PickUnder { group, track_id }
    }
}

/// A row of the night, as it is said.
#[derive(Clone, Debug, PartialEq)]
pub struct NightRow {
    pub track: RemoteTrack,
    /// When it comes in, on the clock, once that is known. Not said of those
    /// before the one playing: a night skipped through or begun further on
    /// did not play them when their lengths would say.
    pub at: Option<String>,
    /// The way into it is one to look at. Only said of what is to come.
    pub risky: bool,
    /// Asked for since the set started.
    pub asked: bool,
}

/// The night's rows, `position` seconds into the one playing, at `now`
/// seconds since midnight. Rehearsed, each at its hour of that night, those
/// before too: they can be gone back to.
pub fn night_rows(session: &Session, position: f64, now: Option<f64>) -> Vec<NightRow> {
    let asked = session.set.as_ref().map(|set| set.asked.as_slice()).unwrap_or_default();
    let (starts, _) = session.night_starts(position);
    let rows = session.queue.iter().enumerate();
    rows.map(|(row, track)| {
        let start = row.checked_sub(session.index).and_then(|ahead| starts.get(ahead));
        let at = match &session.rehearsal {
            Some(rehearsal) => rehearsal.starts.iter().find(|(id, _)| *id == track.id).map(|(_, second)| rehearsal.hour(*second)),
            None => now.zip(start).map(|(now, start)| super::dj::clock_at((now + start).rem_euclid(86_400.0), 0.0)),
        };
        let way_in = row.checked_sub(1).filter(|_| row > session.index || session.rehearsal.is_some()).and_then(|before| gap_level(session.gap(before)).0);
        NightRow { track: track.clone(), at, risky: way_in == Some(Level::Risky), asked: asked.contains(&track.id) }
    })
    .collect()
}

/// A set, whole, opened at what plays.
#[component]
fn Night() -> Element {
    let player = use_context::<Player>();
    let mut menu = use_context::<ContextMenu>().0;
    let now = use_clock();
    let session = player.session();
    let index = session.index;
    let rehearsed = session.rehearsal.is_some();
    let rows = night_rows(&session, player.position.peek().0, now());
    let keys = row_keys(rows.iter().map(|row| row.track.id));
    rsx! {
        div { class: "queue-list night",
            onmounted: move |_| {
                document::eval("const row = document.querySelector('.queue-list.night .playing'); if (row) row.scrollIntoView({ block: 'center' });");
            },
            ol { class: "queue-rows still",
                for ((row, NightRow { track, at, risky, asked }), key) in rows.into_iter().enumerate().zip(keys) {
                    li {
                        key: "{key}",
                        class: if row == index { "queue-row playing" } else if row < index { "queue-row past" } else { "queue-row" },
                        "data-track": "{track.id}",
                        "data-row": "{row}",
                        "data-menu": MenuTarget::QueueEntry(row).tag(),
                        // Not played out of turn by a tap: the menu says so.
                        onclick: move |event: Event<MouseData>| {
                            if rehearsed {
                                play_at(player, row);
                            } else {
                                open_menu(&mut menu, &event, MenuTarget::QueueEntry(row));
                            }
                        },
                        oncontextmenu: move |event: Event<MouseData>| {
                            event.prevent_default();
                            open_menu(&mut menu, &event, MenuTarget::QueueEntry(row));
                        },
                        Named { track: track.clone() }
                        if asked { span { class: "mark-asked", "request" } }
                        if risky { span { class: "mark-risky-word", "risky" } }
                        span { class: "muted duration", {at.unwrap_or_default()} }
                        Under { row, track_id: track.id }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Playing;

    #[test]
    fn a_night_says_when_each_comes_in_and_what_was_asked_for() {
        let track = |id| RemoteTrack { id, duration: Some(600), ..Default::default() };
        let set = Playing { asked: vec![4], ..Playing::default() };
        let session = Session { queue: (1..=4).map(track).collect(), index: 1, set: Some(set), ..Session::default() };
        // Five minutes past midnight, five into the second.
        let rows = night_rows(&session, 300.0, Some(300.0));
        let at: Vec<_> = rows.iter().map(|row| row.at.as_deref()).collect();
        assert_eq!(at, [None, Some("00:00"), Some("00:10"), Some("00:20")]);
        assert_eq!(rows.iter().map(|row| row.asked).collect::<Vec<_>>(), [false, false, false, true]);
        assert!(!rows[1].risky, "it is playing");
        assert!(night_rows(&session, 0.0, None).iter().all(|row| row.at.is_none()));
    }

    // Rows taken down before the drawer is out of sight would vanish
    // mid-slide; long after, and a closed drawer keeps them for nothing.
    // Only the phone's queue slides; the docked column just goes.
    #[test]
    fn the_rows_wait_for_the_drawer_to_slide_shut() {
        let css = include_str!("../../assets/style.css");
        let phone = css.find("@media (max-width: 900px)").expect("the phone's block");
        let at = phone + css[phone..].find(".queue-drawer {").expect("the drawer's rule");
        let rule = &css[at..at + css[at..].find('}').unwrap()];
        let slide = format!("transform {}ms", SLIDE.as_millis());
        assert!(rule.contains(&slide), "{rule}");
    }

    /// A block left open swallows every rule after it: a computer then loses
    /// them all. What is in a block is indented, so none starts a line there.
    #[test]
    fn every_block_of_the_stylesheet_is_closed() {
        let mut css = include_str!("../../assets/style.css").to_string();
        while let Some(at) = css.find("/*") {
            let end = at + css[at..].find("*/").expect("a comment closed") + 2;
            // Its lines stay counted.
            let lines = "\n".repeat(css[at..end].matches('\n').count());
            css.replace_range(at..end, &lines);
        }
        let mut open: Vec<usize> = Vec::new();
        for (at, line) in css.lines().enumerate() {
            let starts = line.starts_with(|c: char| !c.is_whitespace() && c != '}');
            if let (true, Some(from)) = (starts && line.contains('{'), open.last()) {
                panic!("line {}, \"{line}\", is in the block of line {from}", at + 1);
            }
            for c in line.chars() {
                match c {
                    '{' => open.push(at + 1),
                    '}' => _ = open.pop().unwrap_or_else(|| panic!("line {} closes nothing", at + 1)),
                    _ => {}
                }
            }
        }
        assert!(open.is_empty(), "never closed: {open:?}");
    }
}
