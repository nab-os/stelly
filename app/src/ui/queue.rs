//! The play queue: the right-hand column beside the main area, or on a phone
//! a drawer over it.
//!
//! Opened and closed by the player's queue button; on a phone it also has a
//! handle to drag it back down by.
//!
//! The queue is a run of segments, each drawn as a card: an album, what
//! generating produced, what was added by hand. A card says what made it,
//! how far along it is and what plays next in it, and is folded by default;
//! opened, it shows its actions and its tracks. Dragged by its head, a card
//! moves its segment whole. Its rows reorder by dragging (after a long press,
//! on a touch screen), and leave by a swipe or the red cross that shows on
//! hover. The gestures live in `queue-drag.js`. What has played folds into
//! one line above the playing segment. Segments are the session's, see
//! `Session::groups` and `Session::segments`, so they outlive a reload.
//!
//! How the tracks mix into each other, and what to mix where, is the Set
//! screen's, see `dj` and `live`, which the head's "Set ▸" chip and a mix
//! card open, and beside which the queue steps aside: the queue stays a list
//! of segments. A mix card, opened, still says under each
//! row how it goes into the next, in a short line. Any row still to come can
//! have a track picked for its place, and any gap after the track playing
//! one put in it, from the row's menu, see `mix_pick`; a track dragged from
//! any list over the queue shows at each of those gaps how well it would mix
//! in there, see `mix_drag`, its markers there only while it is dragged.

use super::dj::open_dj;
use super::generate::{describe, Generator, Pending, Recipe};
use super::mix_drag::{use_mix_drag, DropGap};
use super::dj::PinButton;
use super::dj::cut_words;
use super::mix_edit::{picks_under, pins_kept, remove_row, ways_under, WayLine};
use super::mix_pick::PickUnder;
use super::menu::{open_menu, ContextMenu, MenuTarget};
use super::player::{clear_queue, drop_group, move_group, move_to, play_at, set_endless, set_upcoming, skip_group, Player};
use super::side::{export_group, title_for};
use super::station::Tuner;
use super::{album_link, artist_link, icons, Cover, Library, MapView};
use crate::api::OrderRequest;
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use crate::session::{join_at, length_at, Group, GroupKind, Join, Segment, Session};
use std::collections::{HashMap, HashSet};
use stelly_core::mixing::CutWhy;
use std::ops::Range;
use dioxus::core::Task;
use dioxus::prelude::*;

/// What a mixed queue's join mark under a row says: mixed into the next, or
/// cut into it and why, see `dj::cut_words`, and when the way the listener
/// picked there was set aside, that it does not fit.
fn join_title(join: Join, why: Option<CutWhy>, unfit: bool) -> String {
    let mut title = match join {
        Join::Mixed => "mixed into the next".to_string(),
        Join::Cut => format!("cut into the next without a gap: {}", cut_words(why.unwrap_or(CutWhy::Unknown))),
    };
    if unfit && why != Some(CutWhy::PickDoesNotFit) {
        title.push_str(" · your pick does not fit here");
    }
    title
}

/// Reorder what follows the current track so each step through the space is as
/// short as possible, the most gradual way through what is already queued.
///
/// What has played and what is playing stay put: this reshapes the future of
/// the queue, not its past. Tracks the space has never analysed keep their
/// order among themselves and follow the sorted ones, since there is no
/// distance by which to place them. Pinned rows stay where they are, the
/// others sorted around them.
fn sort_queue(player: Player) {
    let weights = try_consume_context::<super::Weights>()
        .map(|weights| weights.0.peek().clone())
        .unwrap_or_default();
    spawn(async move {
        let mut player = player;
        if let Err(err) = sort_upcoming(player, weights).await {
            player.status.set(Some(format!("could not sort the queue: {err:#}")));
        }
    });
}

async fn sort_upcoming(mut player: Player, weights: std::collections::HashMap<String, f32>) -> anyhow::Result<()> {
    let queue = player.queue.peek().clone();
    if queue.is_empty() {
        return Ok(());
    }

    let index = (*player.index.peek()).min(queue.len() - 1);
    let upcoming = &queue[index + 1..];
    if upcoming.len() < 2 {
        return Ok(());
    }

    let ids: Vec<i64> = upcoming.iter().map(|track| track.id).collect();
    let request = OrderRequest {
        ids,
        from: Some(queue[index].id),
        weights,
    };
    let ordered = backend().order(&request).await?;

    if ordered.is_empty() {
        player.status.set(Some(
            "none of the queued tracks have been analysed, so there is no distance to sort by"
                .into(),
        ));
        return Ok(());
    }

    // The queue moved while the server was thinking: sorting the old one
    // would undo whatever was just done to it.
    if *player.queue.peek() != queue || (*player.index.peek()).min(queue.len() - 1) != index {
        return Ok(());
    }

    // Consume by id rather than index: `ordered` drops what the space does not
    // hold. `position` takes one entry at a time, so this stays correct even
    // though the queue's own dedupe means there should be nothing to repeat.
    let mut remaining: Vec<RemoteTrack> = upcoming.to_vec();
    let mut sorted: Vec<RemoteTrack> = Vec::with_capacity(remaining.len());
    for id in ordered {
        if let Some(at) = remaining.iter().position(|track| track.id == id) {
            sorted.push(remaining.remove(at));
        }
    }
    let unplaced = remaining.len();
    sorted.extend(remaining);
    let sorted = pins_kept(upcoming, sorted, &player.pins.peek());

    set_upcoming(player, sorted);

    player.status.set(Some(match unplaced {
        0 => "queue sorted by distance".into(),
        n => format!("queue sorted; {n} not in the space, left at the end"),
    }));
    Ok(())
}

/// How long the drawer takes to slide shut, `.queue-drawer`'s transition on
/// a phone.
const SLIDE: std::time::Duration = std::time::Duration::from_millis(200);

/// How long *Clear* waits for its second press.
const CLEAR_ARMED: std::time::Duration = std::time::Duration::from_secs(4);

#[component]
pub fn QueueView() -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let mut queue_open = player.queue_open;
    use_context_provider(|| Folds { open: Signal::new(HashSet::new()), played: Signal::new(false) });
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
                Some("move-group") => {
                    let group = message.get("group").and_then(|v| v.as_u64());
                    if let (Some(group), Some(to)) = (group, at("to")) {
                        move_group(player, group, to);
                    }
                }
                Some("close") => queue_open.set(false),
                _ => {}
            }
        }
    });

    // Escape shuts it, unless something it would rather close has it: a
    // field being typed in, or a menu.
    use_future(move || async move {
        let mut handle = document::eval(
            r#"document.addEventListener('keydown', (event) => {
                if (event.key !== 'Escape' || event.defaultPrevented) return;
                const at = event.target;
                if (at && (at.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(at.tagName))) return;
                if (document.querySelector('.context-menu')) return;
                dioxus.send(true);
            });"#,
        );
        while handle.recv::<bool>().await.is_ok() {
            if *queue_open.peek() {
                queue_open.set(false);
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

    let total = player.queue.read().len();
    let endless = *player.endless.read();
    let mixed = *player.mixed.read();
    let current = *player.index.read();
    let library = use_context::<Library>();
    let on_live = *library.view.read() == super::library::View::Dj && super::dj::showing_live();
    let shown = queue_open() || rows_up();
    let mut clear_armed = use_signal(|| false);

    rsx! {
        // Always mounted, so opening and closing can slide rather than pop.
        // Over whatever screen shows, which stays as it was beneath: opening
        // the queue never takes anyone anywhere.
        section { class: if queue_open() { "panel queue-drawer open" } else { "panel queue-drawer" },
            "aria-label": "Queue",
            "aria-hidden": "{!queue_open()}",
            // Phone only: pulled down, it closes the drawer.
            div { class: "drawer-handle", title: "pull down to close" }

            div { class: "queue-head",
                h2 { "Queue" }
                if total > 0 {
                    span { class: "muted queue-where", "{(current + 1).min(total)} of {total}" }
                }
                span { class: "spacer" }
                // How the tracks mix, and the mixed queue's switch, are
                // Live's; lit while the queue is mixed. Not on Live itself.
                if !on_live {
                button {
                    class: if mixed { "queue-live lit" } else { "queue-live" },
                    title: if mixed {
                        "the queue is mixed: open Live to see how it mixes and what comes next"
                    } else {
                        "open Live: how the tracks go into each other, what to mix next, and mixing the whole queue"
                    },
                    onclick: move |_| {
                        queue_open.set(false);
                        open_dj(library, player);
                    },
                    "Live"
                    {icons::chevron()}
                }
                }
            }
            div { class: "queue-tools",
                // The queue keeping itself going: the session's, so every
                // device shows it, and the server does the keeping.
                button {
                    class: if endless { "on" } else { "" },
                    "aria-pressed": "{endless}",
                    title: if endless {
                        "the queue keeps going in its last segment's mode; press to let it end"
                    } else {
                        "keep the queue going: near its end, more in its last segment's mode"
                    },
                    onclick: move |_| set_endless(player, !endless),
                    if endless { "Keeps going" } else { "Keep going" }
                }
                button {
                    title: "reorder what follows by the shortest route through the space, each track nearest the last",
                    disabled: total < current + 3,
                    onclick: move |_| sort_queue(player),
                    "Smoothest order"
                }
                span { class: "spacer" }
                // Emptying asks for a second press, and forgets the first
                // after a few seconds: there is no undo.
                button {
                    class: if clear_armed() { "danger armed" } else { "danger quiet" },
                    title: "empty the queue and stop",
                    disabled: total == 0,
                    onclick: move |_| {
                        if clear_armed() {
                            clear_armed.set(false);
                            clear_queue(player);
                        } else {
                            clear_armed.set(true);
                            spawn(async move {
                                tokio::time::sleep(CLEAR_ARMED).await;
                                clear_armed.set(false);
                            });
                        }
                    },
                    if clear_armed() { "Press again" } else { "Clear" }
                }
            }

            if let Some(pending) = generator.pending.read().clone() {
                PendingCard { pending }
            }
            if total == 0 && generator.pending.read().is_none() {
                p { class: "muted",
                    "Nothing queued. Open a track from your space and start a radio from it, or describe a mood in the search box."
                }
            } else if shown {
                QueueRows {}
            }
        }
    }
}

/// A list or mix being made, before it lands: what it will be, what it is
/// doing, and a bar that moves while it waits. Above the cards, not among
/// them, so it is nothing queue-drag.js counts or drags past.
#[component]
fn PendingCard(pending: Pending) -> Element {
    let generator = use_context::<Generator>();
    let class = if pending.failed { "queue-card pending-card failed" } else { "queue-card pending-card" };
    rsx! {
        // A card's head as the others have it, so it sits where they do,
        // and becomes one in place when the list lands; or, when it could
        // not be made, stays saying why until dismissed.
        div { class: "{class}",
            div { class: "card-head",
                div { class: "card-top",
                    match pending.image.clone() {
                        Some(url) => rsx! { Cover { url: Some(url), class: "section-cover" } },
                        None => rsx! { span { class: "section-icon", {pending.mode.icon()} } },
                    }
                    div { class: "section-text",
                        span { class: "title ellipsis", "{pending.what}" }
                        if pending.failed {
                            span { class: "section-status error", title: "{pending.doing}", "{pending.doing}" }
                        } else {
                            span { class: "muted ellipsis", "{pending.doing}" }
                        }
                    }
                    if pending.failed {
                        button {
                            class: "link",
                            title: "put this away",
                            onclick: move |_| {
                                let mut pending = generator.pending;
                                pending.set(None);
                            },
                            "dismiss"
                        }
                    }
                }
                if !pending.failed {
                    div { class: "bar waiting", div {} }
                }
            }
        }
    }
}

/// Which cards are open. Kept by the drawer, which stays mounted, so a card
/// stays open across the redraws a change of track or a reorder brings; and
/// not in the session, since what one device has opened is nothing to
/// another's.
#[derive(Clone, Copy)]
struct Folds {
    /// Groups opened to show their tracks, by id. Every run of a group opens
    /// with it.
    open: Signal<HashSet<u64>>,
    /// Whether what has played is shown as its cards rather than one line.
    played: Signal<bool>,
}

/// One run of rows, drawn as one card: a segment, or rows in no group at
/// all, which a session saved before every track had one can still hold.
#[derive(Clone, Debug, PartialEq)]
struct Run {
    rows: Range<usize>,
    /// Its group, and how far along that is. `None` for rows in no group.
    segment: Option<(Group, Segment)>,
    /// Which of its group's runs this is, counted from the top, so a card
    /// keeps its key while the cards around it come and go.
    nth: usize,
}

/// The queue cut into runs, in its order: the session's segments, with
/// whatever rows fall between them as runs of their own.
fn runs(length: usize, segments: Vec<Segment>, groups: &[Group]) -> Vec<Run> {
    let mut out = Vec::new();
    let mut seen: HashMap<u64, usize> = HashMap::new();
    let mut at = 0;
    for segment in segments {
        if segment.rows.start > at {
            out.push(Run { rows: at..segment.rows.start, segment: None, nth: 0 });
        }
        at = segment.rows.end;
        let Some(group) = groups.iter().find(|group| group.id == segment.group) else {
            out.push(Run { rows: segment.rows, segment: None, nth: 0 });
            continue;
        };
        let nth = seen.entry(group.id).or_insert(0);
        *nth += 1;
        out.push(Run { rows: segment.rows.clone(), segment: Some((group.clone(), segment)), nth: *nth });
    }
    if at < length {
        out.push(Run { rows: at..length, segment: None, nth: 0 });
    }
    out
}

/// Time left, as a card has room for: whole minutes, rounded up, so the last
/// seconds of a segment still read as a minute rather than as none.
fn minutes(seconds: f64) -> String {
    let minutes = (seconds.max(0.0) / 60.0).ceil() as u64;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// How far along a segment is, in words: which of its tracks is playing, or
/// how many have played, and what is left of it when every duration still
/// to play is known.
fn progress_line(segment: &Segment, seconds_left: f64) -> String {
    let Segment { total, played, playing, timed, .. } = *segment;
    let tracks = if total == 1 { "1 track".to_string() } else { format!("{total} tracks") };
    let counted = if playing {
        format!("{} of {total}", played + 1)
    } else if played == 0 {
        tracks
    } else if played >= total {
        format!("{tracks}, played")
    } else {
        format!("{played} of {total} played")
    };
    if !timed || played >= total {
        counted
    } else if playing || played > 0 {
        format!("{counted} · {} left", minutes(seconds_left))
    } else {
        format!("{counted} · {}", minutes(seconds_left))
    }
}

/// The queue as cards. Apart from the drawer, and propless, so the drawer
/// following the track to keep its head right does not draw it again for
/// nothing. It does follow the track itself, since which segments have
/// played and which one is playing depend on it; folded, that is a few
/// cards, not every row of a 500-track "play all".
///
/// What has played folds into one line at the top, which opens to show it as
/// cards. Below it come the playing segment and those still to come.
#[component]
fn QueueRows() -> Element {
    let player = use_context::<Player>();
    let mut played_open = use_context::<Folds>().played;

    let queue = player.queue.read().clone();
    let groups = player.groups.read().clone();
    let mixing = player.mixing.read().clone();
    let cuts = player.cuts.read().clone();
    let cut_why = player.cut_why.read().clone();
    let unfit = player.unfit.read().clone();
    let mixed = *player.mixed.read();
    let index = *player.index.read();
    // The session's own account of its segments, from this device's copy of
    // it, as of the top of the current track: the playing card adds how far
    // into it the track is, see `Progress`.
    let segments = Session { queue: queue.clone(), groups: groups.clone(), mixing: mixing.clone(), index, ..Session::default() }.segments();
    let (played, ahead): (Vec<Run>, Vec<Run>) =
        runs(queue.len(), segments, &groups).into_iter().partition(|run| run.rows.end <= index);
    let played_rows: usize = played.iter().map(|run| run.rows.len()).sum();
    let card = |run: Run| {
        let tracks = queue[run.rows.clone()].to_vec();
        let key = match &run.segment {
            Some((group, _)) => format!("{}:{}", group.id, run.nth),
            None => format!("loose:{}", run.rows.start),
        };
        // How each row goes on into the next while the queue is mixed, and
        // what its mark says of it. A prop, so a new layout from the server
        // draws the card again.
        let joins: Vec<Option<(Join, String)>> = run
            .rows
            .clone()
            .map(|row| {
                let join = join_at(&queue, &mixing, &cuts, row).filter(|_| mixed)?;
                let id = queue[row].id;
                let why = cut_why.iter().find(|(track, _)| *track == id).map(|(_, why)| *why);
                Some((join, join_title(join, why, unfit.contains(&id))))
            })
            .collect();
        rsx! { SegmentCard { key: "{key}", run, tracks, index, joins } }
    };

    rsx! {
        // `data-rows` is the queue's length, where a card dragged past the
        // last one lands; see queue-drag.js.
        div { class: "queue-list", "data-rows": "{queue.len()}",
            if !played.is_empty() {
                // Not a card, so not among what a card is dragged past:
                // nothing is moved in among what has already played.
                div { class: "queue-played",
                    div {
                        class: if played_open() { "played-fold open" } else { "played-fold" },
                        title: if played_open() { "fold what has played" } else { "show what has played" },
                        onclick: move |_| played_open.toggle(),
                        span { class: "section-icon", {icons::history()} }
                        span { class: "ellipsis",
                            "Played · "
                            if played.len() == 1 { "1 segment" } else { "{played.len()} segments" }
                            if played_rows == 1 { ", 1 track" } else { ", {played_rows} tracks" }
                        }
                        span { class: "spacer" }
                        span { class: "chevron", {icons::chevron()} }
                    }
                    if played_open() {
                        for run in played {
                            {card(run)}
                        }
                    }
                }
            }
            for run in ahead {
                {card(run)}
            }
        }
    }
}

/// A segment as a card: its head, which says what made it, how far along it
/// is and what plays next in it, and, opened, its actions and its rows.
///
/// Its rows are in the page only while it is open, so a row's place among
/// the `li`s there is not its place in the queue. Each row carries its queue
/// index as `data-row`, and the card the row a card dropped onto it lands
/// before as `data-first`; queue-drag.js reads those instead of counting
/// what is in the page. A row is dragged among the other rows of its card,
/// a card among the other cards, and either way what reaches Rust is a
/// queue index. Dragged by its head, a card moves its whole group, any other
/// run of it included, as `Op::MoveGroup` does.
#[component]
fn SegmentCard(run: Run, tracks: Vec<RemoteTrack>, index: usize, joins: Vec<Option<(Join, String)>>) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let library = use_context::<Library>();
    let mut menu = use_context::<ContextMenu>().0;
    let open = use_context::<Folds>().open;

    let rows = run.rows.clone();
    let playing = rows.contains(&index);
    let done = rows.end <= index;
    let group = run.segment.as_ref().map(|(group, _)| group.id);
    // Rows in no group have nothing to fold them under.
    let opened = group.is_none_or(|id| open.read().contains(&id));
    // Where a card dropped onto this one lands. Onto the playing one, it
    // lands after the current track: nothing goes in before what is playing,
    // and a segment dropped there plays next.
    let first = if playing { index + 1 } else { rows.start };
    let at = |row: usize| tracks[row - rows.start].clone();
    let current = playing.then(|| at(index));
    let next = rows.clone().find(|row| *row > index).map(at);

    let class = match (playing, done, opened) {
        (true, _, true) => "queue-card playing open",
        (true, _, false) => "queue-card playing",
        (_, true, true) => "queue-card played open",
        (_, true, false) => "queue-card played",
        (_, _, true) => "queue-card open",
        _ => "queue-card",
    };
    let keys = super::row_keys(tracks.iter().map(|track| track.id));
    // A row of a mix lasts as long as its part of the stream, not the whole
    // track. Peeked: what changes it, the queue's order or its groups,
    // changes this card's props too.
    let lengths: Vec<String> = {
        let (queue, groups, mixing) = (player.queue.peek(), player.groups.peek(), player.mixing.peek());
        rows.clone()
            .zip(&tracks)
            .map(|(row, track)| match length_at(&queue, &groups, &mixing, row) {
                Some(seconds) if seconds > 0.0 => format!("{}:{:02}", seconds as i64 / 60, seconds as i64 % 60),
                _ => track.duration_label(),
            })
            .collect()
    };
    // In a mix, how each row goes on into the next, drawn under it, and
    // what can be picked for it, see `mix_pick`. Peeked as the lengths are,
    // and only for an opened mix.
    let mixing = run.segment.as_ref().is_some_and(|(group, _)| matches!(group.kind, GroupKind::Mix(_)));
    // Outside a mix a pick is a plain row, under the card's segment, or
    // under none for rows in no group.
    let picked = group.unwrap_or(0);
    // The row after each, for the gap below it that a dragged track is
    // dropped in, see `mix_drag`; and whether the row is a track of a mix
    // still following its plan, where only a track that mixes goes in.
    // Which rows are pinned: a pinned row shows its pin and has no cross,
    // nor a swipe, see queue-drag.js.
    let pinned: Vec<bool> = {
        let pins = player.pins.read();
        tracks.iter().map(|track| pins.contains(&track.id)).collect()
    };
    let (after, in_mix): (Vec<Option<i64>>, Vec<bool>) = {
        let queue = player.queue.peek();
        let groups = player.groups.peek();
        rows.clone()
            .map(|row| (queue.get(row + 1).map(|track| track.id), crate::session::mixed_at(&queue, &groups, row).is_some()))
            .unzip()
    };
    // A folded card that is playing or to come takes a dropped track too:
    // the playing one right after the track playing, any other at its end.
    let folded_gap = (!opened && !done).then(|| {
        let queue = player.queue.peek();
        let at = if playing { index + 1 } else { rows.end };
        let from = queue.get(at - 1).map(|track| track.id).unwrap_or_default();
        let to = queue.get(at).map(|track| track.id);
        let groups = player.groups.peek();
        (at, from, to, crate::session::mixed_at(&queue, &groups, at - 1).is_some())
    });
    let (ways, picks) = if opened && mixing {
        let session = Session { index, ..player.peek_session() };
        (ways_under(&session, rows.clone()), picks_under(&session, rows.clone()))
    } else {
        (vec![None; rows.len()], vec![None; rows.len()])
    };

    rsx! {
        div {
            class,
            "data-group": group.map(|id| id.to_string()),
            "data-first": "{first}",
            if let Some((at, from, to, in_mix)) = folded_gap {
                DropGap { at, from, to, in_mix }
            }
            match run.segment.clone() {
                Some((group, segment)) => rsx! {
                    CardHead { group, segment, current, next, opened, done }
                },
                None => rsx! {
                    div { class: "card-head loose",
                        span { class: "section-icon", {icons::queue()} }
                        div { class: "section-text",
                            span { class: "title", "In no segment" }
                        }
                    }
                },
            }
            if opened {
                ol { class: "card-rows",
                    for (((((((((row, track), key), length), way), pick), join), after), in_mix), pinned) in rows.clone().zip(tracks).zip(keys).zip(lengths).zip(ways).zip(picks).zip(joins).zip(after).zip(in_mix).zip(pinned) {
                        li {
                            key: "{key}",
                            class: match (row == index, pinned) {
                                (true, true) => "queue-row playing pinned",
                                (true, false) => "queue-row playing",
                                (false, true) => "queue-row pinned",
                                (false, false) => "queue-row",
                            },
                            "data-track": "{track.id}",
                            "data-row": "{row}",
                            "data-pinned": pinned.then_some("true"),
                            onclick: move |_| play_at(player, row),
                            // Right-click only: a long press here starts a
                            // drag, see queue-drag.js.
                            oncontextmenu: move |event: Event<MouseData>| {
                                event.prevent_default();
                                open_menu(&mut menu, &event, MenuTarget::QueueEntry(row));
                            },
                            Cover { url: track.image.clone(), class: "thumb" }
                            div { class: "queue-text",
                                span { class: "title", "{track.title}" }
                                div { class: "queue-sub",
                                    {artist_link(library, track.artist_id, track.artist.clone(), "muted")}
                                    if !track.album.is_empty() {
                                        span { class: "muted", "·" }
                                        {album_link(library, &track, "muted")}
                                    }
                                }
                                // In a room, whose it is.
                                if let Some(who) = player.room.read().as_ref().and_then(|room| room.adder(track.id).map(str::to_string)) {
                                    span { class: "muted queue-who", "added by {who}" }
                                }
                            }
                            span { class: "muted duration", "{length}" }
                            if row > index || pinned {
                                PinButton { track: track.clone(), pinned }
                            }
                            if !pinned {
                                button {
                                    class: "queue-remove",
                                    title: if mixing && row > index { "drop from the mix, mixing across where it was" } else { "remove from the queue" },
                                    onclick: move |event: Event<MouseData>| {
                                        event.stop_propagation();
                                        remove_row(player, generator, row);
                                    },
                                    {icons::close()}
                                }
                            }
                            // A mixed queue's join into the next row, unless
                            // the mix's own line says it already.
                            match join.filter(|_| way.is_none()) {
                                Some((Join::Mixed, title)) => rsx! { span { class: "join-mark mixed", title: "{title}" } },
                                Some((Join::Cut, title)) => rsx! { span { class: "join-mark cut", title: "{title}" } },
                                None => rsx! {},
                            }
                            if let Some((_, way, _)) = way {
                                WayLine { way }
                            }
                            if row >= index {
                                DropGap { at: row + 1, from: track.id, to: after, in_mix }
                            }
                            if let Some((group, _, _)) = pick {
                                PickUnder { group, track_id: track.id }
                            } else if !mixing {
                                PickUnder { group: picked, track_id: track.id }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A card's head: what made the segment, how far along it is, the track
/// playing in it and the one it plays next. Clicked, it opens or folds the
/// card; dragged, it moves the segment. Opened, the card's actions follow
/// it, out of the head so a click on one is not a click on the head.
#[component]
fn CardHead(
    group: Group,
    segment: Segment,
    current: Option<RemoteTrack>,
    next: Option<RemoteTrack>,
    opened: bool,
    done: bool,
) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let provider = use_context::<super::Provider>();
    let library = use_context::<Library>();
    let map = use_context::<MapView>();
    let mut open = use_context::<Folds>().open;

    let id = group.id;
    let playing = segment.playing;
    // In queue order, for the map and the save.
    let tracks: Vec<i64> = player
        .queue
        .read()
        .iter()
        .map(|track| track.id)
        .filter(|track| group.tracks.contains(track))
        .collect();
    let about = *generator.about.read() == Some(id);
    let busy = about && *generator.busy.read();
    let status = if about { generator.status.read().clone() } else { None };
    let stale = generator.stale.read().contains(&id);

    let (art, title, hint, about_it) = match &group.kind {
        GroupKind::Album { title, artist, image, .. } => (
            rsx! { Cover { url: image.clone(), class: "section-cover" } },
            title.clone(),
            title.clone(),
            Some(artist.clone()),
        ),
        GroupKind::Generated { recipe } => {
            let (icon, heading) = heading(recipe);
            (rsx! { span { class: "section-icon", {icon} } }, heading, describe(recipe, label), None)
        }
        // What was queued by hand.
        GroupKind::Added => (
            rsx! { span { class: "section-icon", {icons::added()} } },
            player.room.read().as_ref().map_or_else(|| "Added by you".to_string(), |room| super::place::added_words(room, &group.tracks)),
            "queued by hand, a play next or an add to queue".to_string(),
            None,
        ),
        GroupKind::Mix(mix) => (
            rsx! { span { class: "section-icon", {icons::mix()} } },
            match &mix.like {
                Some(like) => format!("Mix · {} → “{like}”", mix.from),
                None => format!("Mix · {}", mix.from),
            },
            match &mix.like {
                Some(like) => format!("Mix from {} sounding like “{like}”, played as one stream", mix.from),
                None => format!("Mix from {}, played as one stream", mix.from),
            },
            None,
        ),
        // What a newer build made that this one cannot name.
        GroupKind::Other => (
            rsx! { span { class: "section-icon", {icons::list()} } },
            "A segment".to_string(),
            "made by a newer version of Stelly".to_string(),
            None,
        ),
    };
    // Its picture is its first song's cover, whatever made it: what it
    // starts with is what it looks like. The mode's icon only when that
    // song has none.
    let first_cover = player
        .queue
        .read()
        .iter()
        .find(|track| group.tracks.contains(&track.id))
        .and_then(|track| track.image.clone());
    let art = match first_cover {
        Some(url) => rsx! { Cover { url: Some(url), class: "section-cover" } },
        None => art,
    };
    // How the server's render of a mix is getting on, as the player last
    // asked: only the mix the session is in is asked about.
    let rendering = match &group.kind {
        GroupKind::Mix(mix) => player.render.read().as_ref().filter(|seen| seen.key == mix.key).cloned(),
        _ => None,
    };
    let note = if busy {
        Some("working…".to_string())
    } else if stale && !done {
        Some("the space changed, reroll for a fresh one".to_string())
    } else if let Some(failed) = rendering.as_ref().and_then(|seen| seen.failed.clone()) {
        Some(format!("the render stopped: {failed}"))
    } else if rendering.is_some_and(|seen| seen.behind) {
        Some("rendering…".to_string())
    } else {
        None
    };
    // In a mix, the track's part of the stream.
    let seconds = segment.length;

    let generated = matches!(group.kind, GroupKind::Generated { .. });
    let recipe = match &group.kind {
        GroupKind::Generated { recipe } => Some(recipe.clone()),
        _ => None,
    };
    let route = tracks.clone();
    let mut shown = generator.route;

    rsx! {
        div {
            class: "card-head",
            title: if opened { "click to fold it, drag to move it all" } else { "click to open it, drag to move it all" },
            onclick: move |_| {
                let mut open = open.write();
                if !open.remove(&id) {
                    open.insert(id);
                }
            },
            div { class: "card-top",
                {art}
                div { class: "section-text",
                    span { class: "title ellipsis", title: "{hint}",
                        "{title}"
                        // Put there by the server keeping the queue going.
                        if group.continued {
                            span { class: "muted", " · continued" }
                        }
                    }
                    Progress { segment, before: about_it, after: note, seconds }
                }
                span { class: "chevron", {icons::chevron()} }
            }
            if let Some(track) = current {
                div { class: "card-track now",
                    span { class: "card-label", "now" }
                    span { class: "ellipsis", "{track.title} — {track.artist}" }
                }
            }
            if let Some(track) = next {
                div { class: "card-track",
                    span { class: "card-label muted", "next" }
                    span { class: "ellipsis muted", "{track.title} — {track.artist}" }
                }
            }
        }
        if let Some(recipe) = recipe.clone().filter(|recipe| !done && (playing || opened) && matches!(recipe, Recipe::Station { .. })) {
            Tuner { group: id, recipe }
        }
        if opened {
            div { class: "section-actions card-actions",
                // More of the same from its last track, and on to the
                // next segment: the two a segment is most often wanted for.
                // A mix is planned on from its last track and mixes on into
                // what is joined onto it.
                if !done {
                    button {
                        title: "more, carried on from its last track in the mode of the last list or mix up to it",
                        disabled: *generator.busy.read(),
                        onclick: move |_| generator.extend(id),
                        "Extend"
                    }
                }
                if playing {
                    button {
                        title: "on to what follows it",
                        onclick: move |_| skip_group(player, id),
                        "Skip"
                    }
                }
                if let Some(recipe) = recipe.filter(|_| !done) {
                    button {
                        title: "make it again, in place of what is left of it",
                        disabled: *generator.busy.read(),
                        onclick: move |_| generator.reroll(id, &recipe),
                        "Reroll"
                    }
                }
                if generated {
                    button {
                        title: "trace it on the map",
                        onclick: move |_| {
                            shown.set(route.clone());
                            map.show_route();
                        },
                        "Show on map"
                    }
                    if provider.exports() {
                        button {
                                title: "save it as a playlist in your account",
                            onclick: move |_| export_group(generator, id, tracks.clone()),
                            "Save as playlist"
                        }
                    }
                }
                // A mix is kept by its plan, as a set with no slot, and
                // followed and edited in Live.
                if matches!(group.kind, GroupKind::Mix(_)) {
                    if !done {
                        button {
                                title: "follow it in Live: how each track goes into the next, and what to mix in",
                            onclick: move |_| open_dj(library, player),
                            "Open in Live"
                        }
                    }
                    super::mixes::SaveMixAction { group: id }
                }
                // Played through, there is nothing left of it to take out.
                if !done {
                    button {
                        class: "danger quiet",
                        title: if playing { "take it out of the queue and go on to what follows" } else { "take it out of the queue" },
                        onclick: move |_| {
                            if generated { generator.stop(id) } else { drop_group(player, id) }
                            // Playing, the track it is on would keep its card
                            // up: on to the next segment, so none of it is
                            // left to come.
                            if playing {
                                skip_group(player, id);
                            }
                        },
                        if generated { "Stop" } else { "Remove" }
                    }
                }
            }
        }
        if let Some(message) = status {
            p { class: if *generator.failed.read() { "section-status error" } else { "section-status muted" }, "{message}" }
        }
    }
}

/// A card's line of progress, and its bar. Apart from the head, since the
/// playing segment's follows the track's position, which moves several
/// times a second: only this is drawn again for it. `seconds` is the playing
/// track's length, `None` for a segment that is not playing or a track whose
/// length is not known.
#[component]
fn Progress(segment: Segment, before: Option<String>, after: Option<String>, seconds: Option<f64>) -> Element {
    let player = use_context::<Player>();

    // Into the playing track, as a share of it and in seconds.
    let (share, into) = match (segment.playing, seconds) {
        (true, Some(length)) if length > 0.0 => {
            let position = player.position.read().0.clamp(0.0, length);
            (position / length, position)
        }
        _ => (0.0, 0.0),
    };
    let line = [before, Some(progress_line(&segment, segment.seconds_left - into)), after]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let fill = if segment.total == 0 { 0.0 } else { ((segment.played as f64 + share) / segment.total as f64).min(1.0) };

    rsx! {
        span { class: "muted ellipsis", "{line}" }
        div { class: "bar", div { style: "transform: scaleX({fill:.4})" } }
    }
}

/// The mode, and what it started from, as short as a header has room for.
fn heading(recipe: &Recipe) -> (Element, String) {
    use super::generate::Mode;
    let (mode, from) = match recipe {
        Recipe::Neighbours { seed } => (Mode::Neighbours, title_for(*seed)),
        Recipe::Radio { seed } => (Mode::Radio, title_for(*seed)),
        Recipe::Favourites { seed, .. } => (Mode::Favourites, seed.map_or_else(|| "your likes".into(), title_for)),
        // Headed by whose radio it is rather than by the mode's name.
        Recipe::Artist { name, seed, .. } => {
            let from = seed.map_or_else(|| "their catalogue".into(), title_for);
            return (Mode::Artist.icon(), format!("{} radio · {from}", super::generate::artist_name(name)));
        }
        Recipe::Station { name, .. } => return (icons::constellation(), format!("{name} · station")),
        Recipe::Other => (Mode::Radio, "a newer Stelly's".into()),
        Recipe::Steer { seed, .. } => (Mode::Radio, title_for(*seed)),
        Recipe::Path { a, b, .. } => (Mode::Path, format!("{} → {}", title_for(*a), title_for(*b))),
        Recipe::Drift { seed, phrase } => (Mode::Drift, format!("{} → “{phrase}”", title_for(*seed))),
        Recipe::Mood { phrase } => (Mode::Mood, format!("“{phrase}”")),
        Recipe::Excursion { seed, .. } => (Mode::Excursion, seed.map_or_else(|| "somewhere new".into(), title_for)),
        Recipe::Wave { seed, shape, .. } => (
            Mode::Wave,
            format!("{} · {}", super::generate::shape_label(*shape), seed.map_or_else(|| "what you know".into(), title_for)),
        ),
    };
    (mode.icon(), format!("{} · {from}", mode.title()))
}

fn label(id: Option<i64>) -> String {
    super::side::label_for(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_mark_says_why_two_tracks_are_cut() {
        assert_eq!(join_title(Join::Mixed, None, false), "mixed into the next");
        assert_eq!(join_title(Join::Cut, Some(CutWhy::Tempo), false), "cut into the next without a gap: tempo too far");
        assert_eq!(join_title(Join::Cut, Some(CutWhy::Picked), false), "cut into the next without a gap: cut here by you");
        assert_eq!(join_title(Join::Cut, Some(CutWhy::RunFull), false), "cut into the next without a gap: run too long");
        assert_eq!(join_title(Join::Cut, None, false), "cut into the next without a gap: no way to mix");
        // A pick set aside says so, once.
        assert_eq!(join_title(Join::Mixed, None, true), "mixed into the next · your pick does not fit here");
        assert_eq!(join_title(Join::Cut, Some(CutWhy::Tempo), true), "cut into the next without a gap: tempo too far · your pick does not fit here");
        assert_eq!(join_title(Join::Cut, Some(CutWhy::PickDoesNotFit), true), "cut into the next without a gap: your pick does not fit here");
    }

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, duration: Some(120), ..Default::default() }
    }

    fn group(id: u64, tracks: &[i64]) -> Group {
        Group { id, kind: GroupKind::Added, tracks: tracks.to_vec(), continued: false }
    }

    // A session saved before every track had a group can still hold rows in
    // none; they get cards of their own rather than vanishing, and a group
    // pulled apart gets a card per run, each keyed apart.
    #[test]
    fn the_queue_is_cut_into_runs_with_loose_rows_kept() {
        let groups = vec![group(1, &[2, 3, 6]), group(2, &[4])];
        let session = Session {
            queue: (1..=7).map(track).collect(),
            groups: groups.clone(),
            index: 2,
            ..Session::default()
        };
        let runs = runs(session.queue.len(), session.segments(), &groups);
        let rows: Vec<_> = runs.iter().map(|run| run.rows.clone()).collect();
        assert_eq!(rows, [0..1, 1..3, 3..4, 4..5, 5..6, 6..7]);
        let ids: Vec<_> = runs.iter().map(|run| run.segment.as_ref().map(|(group, _)| (group.id, run.nth))).collect();
        assert_eq!(ids, [None, Some((1, 1)), Some((2, 1)), None, Some((1, 2)), None]);
        let (_, first) = runs[1].segment.as_ref().unwrap();
        assert!(first.playing);
        assert_eq!((first.played, first.total), (1, 3));
    }

    #[test]
    fn time_left_reads_in_whole_minutes_rounded_up() {
        assert_eq!(minutes(0.0), "0 min");
        assert_eq!(minutes(1.0), "1 min");
        assert_eq!(minutes(24.0 * 60.0), "24 min");
        assert_eq!(minutes(3600.0), "1 h");
        assert_eq!(minutes(3600.0 + 5.0 * 60.0 - 30.0), "1 h 5 min");
    }

    #[test]
    fn progress_says_where_a_segment_is() {
        let segment = Segment { total: 20, played: 6, playing: true, timed: true, ..Segment::default() };
        assert_eq!(progress_line(&segment, 24.0 * 60.0), "7 of 20 · 24 min left");
        let ahead = Segment { total: 20, timed: true, ..Segment::default() };
        assert_eq!(progress_line(&ahead, 70.0 * 60.0), "20 tracks · 1 h 10 min");
        let untimed = Segment { total: 1, ..Segment::default() };
        assert_eq!(progress_line(&untimed, 0.0), "1 track");
        let apart = Segment { total: 5, played: 2, timed: true, ..Segment::default() };
        assert_eq!(progress_line(&apart, 180.0), "2 of 5 played · 3 min left");
        let done = Segment { total: 3, played: 3, timed: true, ..Segment::default() };
        assert_eq!(progress_line(&done, 0.0), "3 tracks, played");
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
}
