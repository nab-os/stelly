//! Row actions, as one context menu instead of a chip per verb.
//!
//! A single menu lives at the shell and every row opens it, rather than each
//! row owning a popup: one thing to dismiss, one place the actions are
//! written, and a row that stays three spans and a button however many verbs
//! it grows.
//!
//! Rows are named by index into the list they are drawn from, not by a
//! captured copy, the same reason the old chips read back out of the shelf.
//! An index is only meaningful against the list it came from, so the menu
//! re-reads that list when the item is chosen, and does nothing if the row has
//! since gone.

use super::generate::{Generator, Mode};
use super::mix_edit::{add_to_mix, fill_between, fillable, has_mix, insertable, keep_to, remove_row, replaceable, Spot};
use super::library::{add_to_space, Library};
use super::player::{
    clear_queue, move_by, play_album, play_album_next, play_at, play_track, to_crate, toggle_pin, uncrate,
    Player,
};
use crate::session::{GroupKind, Session};
use super::{glimpse, open_remote_track, Blocklist, LocalIds, MapView, Selection};
use crate::api::Target;
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use dioxus::core::spawn_forever;
use dioxus::prelude::*;

/// What the menu was opened on.
#[derive(Clone, PartialEq, Debug)]
pub enum MenuTarget {
    /// A track in the Qobuz shelf, by index into the *visible* tracks.
    ShelfTrack(usize),
    ShelfAlbum(usize),
    ShelfArtist { index: usize, similar: bool },
    /// A track in the play queue, by queue position.
    QueueEntry(usize),
    /// What plays, as a whole.
    Queue,
    /// A row of a generated sequence, which exists in the space but was never
    /// browsed, so it is named by track id rather than by position.
    SpaceTrack(i64),
}

impl MenuTarget {
    /// The row's address as a string, for `data-menu`.
    ///
    /// A long press is detected in JS and comes back through an eval channel,
    /// and a DOM dataset holds nothing but text, so this is the only route
    /// from a pressed element back to the enum. `parse` is its inverse, and
    /// the round-trip test below is what keeps them that way: a mismatch does
    /// not fail loudly, it just makes long-press quietly do nothing.
    pub fn tag(&self) -> String {
        match self {
            MenuTarget::ShelfTrack(index) => format!("shelf-track:{index}"),
            MenuTarget::ShelfAlbum(index) => format!("shelf-album:{index}"),
            MenuTarget::ShelfArtist { index, similar } => {
                let which = if *similar { "similar" } else { "main" };
                format!("shelf-artist:{index}:{which}")
            }
            MenuTarget::QueueEntry(index) => format!("queue:{index}"),
            MenuTarget::Queue => "queue:all".to_string(),
            MenuTarget::SpaceTrack(track_id) => format!("space-track:{track_id}"),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(':');
        let kind = parts.next()?;
        let value = parts.next()?;

        Some(match kind {
            "shelf-track" => MenuTarget::ShelfTrack(value.parse().ok()?),
            "shelf-album" => MenuTarget::ShelfAlbum(value.parse().ok()?),
            "shelf-artist" => MenuTarget::ShelfArtist {
                index: value.parse().ok()?,
                similar: match parts.next()? {
                    "similar" => true,
                    "main" => false,
                    _ => return None,
                },
            },
            "queue" if value == "all" => MenuTarget::Queue,
            "queue" => MenuTarget::QueueEntry(value.parse().ok()?),
            "space-track" => MenuTarget::SpaceTrack(value.parse().ok()?),
            _ => return None,
        })
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct MenuState {
    /// Viewport coordinates of the click that opened it.
    pub x: f64,
    pub y: f64,
    pub target: MenuTarget,
}

/// The open menu, if any. Provided by the shell.
#[derive(Clone, Copy)]
pub struct ContextMenu(pub Signal<Option<MenuState>>);

/// Whether the open menu shows its second page, what is seldom wanted of a
/// track, in place of the first. Back to the first each time a menu opens.
#[derive(Clone, Copy)]
struct More(Signal<bool>);

/// Open the menu at the pointer. Shared by the `⋯` button and the row's own
/// right-click, which differ only in needing the native menu suppressed.
pub fn open_menu(menu: &mut Signal<Option<MenuState>>, event: &Event<MouseData>, target: MenuTarget) {
    let point = event.client_coordinates();
    menu.set(Some(MenuState {
        x: point.x,
        y: point.y,
        target,
    }));
}

/// The one button a row keeps. Not a component: it takes no hooks, and a
/// component per row would mean a props struct per row as well.
pub fn menu_button(mut menu: Signal<Option<MenuState>>, target: MenuTarget) -> Element {
    rsx! {
        button {
            class: "chip more",
            "aria-label": "More",
            onclick: move |event: Event<MouseData>| {
                event.stop_propagation();
                open_menu(&mut menu, &event, target.clone());
            },
            "⋯"
        }
    }
}

#[component]
pub fn ContextMenuView() -> Element {
    // Only the menu's own state: each item set reads the contexts it needs,
    // so adding a target does not widen this.
    let mut menu = use_context::<ContextMenu>().0;
    let mut more = use_context_provider(|| More(Signal::new(false))).0;
    use_effect(move || {
        menu.read();
        more.set(false);
    });

    // Nudge the menu back inside the window once it has a size. Opened near
    // the right or bottom edge it would otherwise hang off; this is what a
    // native menu does, and if the eval is lost the menu is merely clipped.
    use_effect(move || {
        more.read();
        if menu.read().is_some() {
            document::eval(
                "const el = document.querySelector('.context-menu');
                 if (el) {
                   el.style.transform = 'none';
                   const box = el.getBoundingClientRect();
                   const dx = Math.min(0, window.innerWidth - 8 - box.right);
                   const dy = Math.min(0, window.innerHeight - 8 - box.bottom);
                   el.style.transform = `translate(${dx}px, ${dy}px)`;
                 }",
            );
        }
    });

    let Some(state) = menu.read().clone() else {
        return rsx! {};
    };

    let close = move |_: Event<MouseData>| menu.set(None);

    rsx! {
        div {
            class: "menu-backdrop",
            onclick: close,
            // Right-clicking away from a menu should dismiss it, not stack a
            // second one underneath.
            oncontextmenu: move |event: Event<MouseData>| {
                event.prevent_default();
                menu.set(None);
            },

            div {
                class: "context-menu",
                style: "left: {state.x}px; top: {state.y}px;",
                onclick: move |event: Event<MouseData>| event.stop_propagation(),

                match state.target.clone() {
                    MenuTarget::ShelfTrack(index) => rsx! { ShelfTrackItems { index } },
                    MenuTarget::ShelfAlbum(index) => rsx! { ShelfAlbumItems { index } },
                    MenuTarget::ShelfArtist { index, similar } => rsx! {
                        ShelfArtistItems { index, similar }
                    },
                    MenuTarget::QueueEntry(index) => rsx! { QueueItems { index } },
                    MenuTarget::Queue => rsx! { WholeQueueItems {} },
                    MenuTarget::SpaceTrack(track_id) => rsx! { SpaceTrackItems { track_id } },
                }
            }
        }
    }
}

// ------------------------------------------------------------------- items
//
// One component per target so each can read the list it indexes into at the
// moment the item is chosen, rather than at the moment the menu was opened.

#[component]
fn ShelfTrackItems(index: usize) -> Element {
    let library = use_context::<Library>();
    let player = use_context::<Player>();
    let blocklist = use_context::<Blocklist>();
    let track = library.shelf.read().visible_tracks(&blocklist).get(index).cloned();
    rsx! {
        if let Some(track) = track {
            TrackItems {
                track,
                play: move |_| library.play_from(player, &blocklist, index),
            }
        }
    }
}

/// What every track offers, wherever it is listed: played as a tap on it
/// would, put next, a radio from it, and the rest under *More*.
#[component]
fn TrackItems(track: RemoteTrack, play: EventHandler<()>) -> Element {
    let mut more = use_context::<More>().0;
    let mut menu = use_context::<ContextMenu>().0;
    let in_space = use_context::<LocalIds>().0.read().contains(&track.id);
    if in_space {
        // What is made from it names it by id alone.
        glimpse(&track);
    }
    if more() {
        return rsx! { MoreItems { track } };
    }
    rsx! {
        Head { track: track.clone() }
        button {
            class: "menu-item",
            disabled: !track.streamable,
            onclick: move |_| {
                play.call(());
                menu.set(None);
            },
            "Play"
        }
        PlayNextItem { track: track.clone() }
        if in_space {
            RadioItem { track: track.clone() }
        }
        button { class: "menu-item menu-more", onclick: move |_| more.set(true),
            "More"
            span { class: "menu-arrow", "\u{203a}" }
        }
    }
}

#[component]
fn Head(track: RemoteTrack) -> Element {
    rsx! {
        div { class: "menu-head",
            span { class: "title", "{track.title}" }
            span { class: "muted", "{track.artist}" }
        }
    }
}

#[component]
fn PlayNextItem(track: RemoteTrack) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let mut menu = use_context::<ContextMenu>().0;
    rsx! {
        button {
            class: "menu-item",
            disabled: !track.streamable,
            onclick: move |_| {
                super::place::play_next(player, generator, track.clone());
                menu.set(None);
            },
            "Play next"
        }
    }
}

#[component]
fn RadioItem(track: RemoteTrack) -> Element {
    let generator = use_context::<Generator>();
    let mut selection = use_context::<Selection>().0;
    let mut menu = use_context::<ContextMenu>().0;
    let id = track.id;
    rsx! {
        button {
            class: "menu-item",
            disabled: *generator.busy.read(),
            onclick: move |_| {
                glimpse(&track);
                selection.set(Some(id));
                generator.request(Mode::Radio, id);
                menu.set(None);
            },
            "Radio"
        }
    }
}

/// The menu's second page: a head to go back by, then the rest. `children`
/// first, what only its list has.
#[component]
fn MoreItems(track: RemoteTrack, children: Element) -> Element {
    let mut more = use_context::<More>().0;
    let library = use_context::<Library>();
    let blocklist = use_context::<Blocklist>();
    let local = use_context::<LocalIds>();
    let map = use_context::<MapView>();
    let mut selection = use_context::<Selection>().0;
    let mut menu = use_context::<ContextMenu>().0;
    let in_space = local.0.read().contains(&track.id);
    let artist = track.artist_id.map(|id| (id, track.artist.clone()));
    let id = track.id;
    rsx! {
        button { class: "menu-head menu-back", onclick: move |_| more.set(false),
            span { class: "menu-arrow back", "\u{2039}" }
            span { class: "menu-back-text",
                span { class: "title", "{track.title}" }
                span { class: "muted", "{track.artist}" }
            }
        }
        {children}
        button {
            class: "menu-item",
            onclick: {
                let track = track.clone();
                move |_| {
                    open_remote_track(library, selection, &local, track.clone());
                    menu.set(None);
                }
            },
            "About this track"
        }
        if in_space {
            button {
                class: "menu-item",
                onclick: move |_| {
                    selection.set(Some(id));
                    // Browse, not route: this is one track, so nothing is
                    // dimmed and the rest of the space stays legible.
                    map.browse();
                    menu.set(None);
                },
                "Show on the map"
            }
            WorkingItem { track_id: id, title: track.title.clone() }
            super::sets::AddToSet { track_id: id }
        }
        CrateItem { track: track.clone() }
        if let Some((artist_id, name)) = artist.filter(|_| *blocklist.editable.read()) {
            button {
                class: "menu-item danger",
                onclick: move |_| {
                    blocklist.block.call((artist_id, name.clone()));
                    menu.set(None);
                },
                "Hide {name}"
            }
        }
    }
}

#[component]
fn ShelfAlbumItems(index: usize) -> Element {
    let library = use_context::<Library>();
    let player = use_context::<Player>();
    let blocklist = use_context::<Blocklist>();
    let menu = use_context::<ContextMenu>().0;

    let album = library
        .shelf
        .read()
        .visible_albums(&blocklist)
        .get(index)
        .cloned();
    let Some(album) = album else {
        return rsx! {};
    };

    let mut menu = menu;
    let artist = album.artist_id.map(|id| (id, album.artist.clone()));

    // Every playback item needs the tracklist, which an album row does not
    // carry; one helper rather than the same fetch written three times. An
    // album whose page was open lately already has it.
    //
    // It captures nothing but `Copy` values, the album is re-read from the
    // shelf rather than held, which is what lets the same closure be used
    // from three separate `move` handlers. The tracks go in as the album's
    // group.
    let with_tracks = move |replaces: bool, then: fn(Player, Vec<RemoteTrack>, GroupKind)| {
        let album = library.shelf.peek().visible_albums(&blocklist).get(index).cloned();
        let Some(album) = album else { return };
        let group = GroupKind::album(&album);
        if let Some(tracks) = library.held_album_tracks(&album.id) {
            then(player, tracks, group);
            return;
        }

        let since = replaces.then(|| super::place::Since::now(player));
        spawn_forever(async move {
            match backend().album_tracks(&album.id).await {
                Ok(tracks) if since.is_none_or(|since| since.holds(player)) => then(player, tracks, group),
                _ => {}
            }
        });
    };

    rsx! {
        div { class: "menu-head",
            span { class: "title", "{album.title}" }
            span { class: "muted", "{album.artist}" }
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                with_tracks(true, |player, tracks, group| play_album(player, tracks, 0, group));
                menu.set(None);
            },
            "Play"
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                with_tracks(false, play_album_next);
                menu.set(None);
            },
            "Play next"
        }
        div { class: "menu-rule" }
        button {
            class: "menu-item",
            onclick: move |_| {
                let found = library
                    .shelf
                    .peek()
                    .visible_albums(&blocklist)
                    .get(index)
                    .map(|album| (album.id.clone(), album.title.clone()));
                if let Some((id, title)) = found {
                    add_to_space(library, Target::Album(id), &title);
                }
                menu.set(None);
            },
            "Put it on the map"
        }

        if let Some((artist_id, name)) = artist.filter(|_| *blocklist.editable.read()) {
            button {
                class: "menu-item danger",
                onclick: move |_| {
                    blocklist.block.call((artist_id, name.clone()));
                    menu.set(None);
                },
                "Hide {name}"
            }
        }
    }
}

#[component]
fn ShelfArtistItems(index: usize, similar: bool) -> Element {
    let library = use_context::<Library>();
    let player = use_context::<Player>();
    let blocklist = use_context::<Blocklist>();
    let menu = use_context::<ContextMenu>().0;

    let artist = library
        .shelf
        .read()
        .visible_artists(&blocklist, similar)
        .get(index)
        .cloned();
    let Some(artist) = artist else {
        return rsx! {};
    };

    let mut menu = menu;

    // As in the album menu: only `Copy` captures, so every handler can use it.
    let artist_at = move || {
        library
            .shelf
            .peek()
            .visible_artists(&blocklist, similar)
            .get(index)
            .map(|artist| (artist.id, artist.name.clone()))
    };

    rsx! {
        div { class: "menu-head",
            span { class: "title", "{artist.name}" }
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                if let Some((id, name)) = artist_at() {
                    super::screens::play_artist(player, id, name);
                }
                menu.set(None);
            },
            "Play"
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                if let Some((id, name)) = artist_at() {
                    add_to_space(library, Target::Artist(id), &name);
                }
                menu.set(None);
            },
            "Put them on the map"
        }

        if *blocklist.editable.read() {
            div { class: "menu-rule" }
            button {
                class: "menu-item danger",
                onclick: move |_| {
                    if let Some(entry) = artist_at() {
                        blocklist.block.call(entry);
                    }
                    menu.set(None);
                },
                "Hide everywhere"
            }
        }
    }
}

/// A row of the queue. How it is placed and mixed is under *More*, the
/// mixing only where rows are mixed: in a mix, a set or a mixed queue.
#[component]
fn QueueItems(index: usize) -> Element {
    let mut more = use_context::<More>().0;
    let generator = use_context::<Generator>();
    let player = use_context::<Player>();
    let mut menu = use_context::<ContextMenu>().0;

    let Some(track) = player.queue.read().get(index).cloned() else {
        return rsx! {};
    };
    let current = *player.index.read();
    let playing = current == index;
    let in_space = use_context::<LocalIds>().0.read().contains(&track.id);
    let night = player.set.read().as_ref().is_some_and(|set| !set.ended);
    // A pinned row is neither dropped nor replaced, see `Session::pins`.
    let pinned = player.pins.read().contains(&track.id);
    if more() {
        return rsx! { MoreItems { track, PlaceItems { index } } };
    }

    rsx! {
        Head { track: track.clone() }
        if !playing {
            button {
                class: "menu-item",
                onclick: move |_| {
                    play_at(player, index);
                    menu.set(None);
                },
                if night { "Play now, out of turn" } else { "Play" }
            }
            PlayNextItem { track: track.clone() }
        }
        if in_space && !night {
            RadioItem { track: track.clone() }
        }
        if index > current && !pinned {
            button {
                class: "menu-item",
                onclick: move |_| {
                    // Out of its mix, mixed across, when it is one's.
                    remove_row(player, generator, index);
                    menu.set(None);
                },
                "Take it out"
            }
        }
        button { class: "menu-item menu-more", onclick: move |_| more.set(true),
            "More"
            span { class: "menu-arrow", "\u{203a}" }
        }
    }
}

/// Where a row of the queue still to come goes, and what goes around it.
#[component]
fn PlaceItems(index: usize) -> Element {
    let generator = use_context::<Generator>();
    let player = use_context::<Player>();
    let mut menu = use_context::<ContextMenu>().0;

    let session = player.session();
    let Some(track) = session.queue.get(index).cloned() else {
        return rsx! {};
    };
    let current = session.index;
    let group = session.group_of(track.id);
    // Its mix, when it is a track of one, and whether a mix is there to
    // take it when it is not.
    let mix = group.filter(|group| matches!(group.kind, GroupKind::Mix(_))).map(|group| group.id);
    // Its segment, which a picker for it is opened under; 0 for a row in
    // none, as the queue has it.
    let segment = group.map_or(0, |group| group.id);
    let mixes = mix.is_some() || session.mixed || session.set.is_some();
    let can_add = mix.is_none() && index > current && has_mix(player);
    let pinned = session.pins.contains(&track.id);
    let id = track.id;
    let mut pick = move |group: u64, spot: Spot| {
        *super::mix_pick::PICKING.write() = Some((group, spot));
        let mut queue_open = player.queue_open;
        queue_open.set(true);
        menu.set(None);
    };
    let replace = if mix.is_some() { replaceable(player, index) } else { (index > current && !pinned).then_some((segment, id)) };
    let insert = if mix.is_some() { insertable(player, index) } else { (index >= current).then_some((segment, id)) };
    // From a pinned row, or the track playing, to the next pin.
    let fill_to = fillable(player, index);

    rsx! {
        if index > current + 1 {
            button {
                class: "menu-item",
                onclick: move |_| {
                    move_by(player, index, -1);
                    menu.set(None);
                },
                "Move up"
            }
        }
        if index > current && index + 1 < session.queue.len() {
            button {
                class: "menu-item",
                onclick: move |_| {
                    move_by(player, index, 1);
                    menu.set(None);
                },
                "Move down"
            }
        }
        if mixes {
            if index > current || pinned {
                button {
                    class: "menu-item",
                    onclick: {
                        let track = track.clone();
                        move |_| {
                            toggle_pin(player, &track);
                            menu.set(None);
                        }
                    },
                    if pinned { "Unpin" } else { "Pin where it is" }
                }
            }
            if let Some((group, id)) = replace {
                button { class: "menu-item", onclick: move |_| pick(group, Spot::Replace(id)), "Replace…" }
            }
            if let Some((group, id)) = insert {
                button { class: "menu-item", onclick: move |_| pick(group, Spot::After(id)), "Insert after…" }
            }
            if let Some(group) = mix.filter(|_| index >= current) {
                button {
                    class: "menu-item",
                    onclick: move |_| {
                        keep_to(player, generator, group, id);
                        menu.set(None);
                    },
                    "Replan the rest from here"
                }
                if let Some(to) = fill_to {
                    button {
                        class: "menu-item",
                        onclick: move |_| {
                            menu.set(None);
                            spawn_forever(async move {
                                if let Err(message) = fill_between(player, index, to).await {
                                    super::place::say(player, message);
                                }
                            });
                        },
                        "Fill from here to the next pin"
                    }
                }
            }
            if can_add {
                button {
                    class: "menu-item",
                    onclick: {
                        let track = track.clone();
                        move |_| {
                            add_to_mix(player, generator, track.clone());
                            menu.set(None);
                        }
                    },
                    "Mix it in next"
                }
            }
        }
        if index > current || mixes {
            div { class: "menu-rule" }
        }
    }
}

/// What can be done with the whole of what plays, a set aside.
#[component]
fn WholeQueueItems() -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let provider = use_context::<super::Provider>();
    let map = use_context::<MapView>();
    let mut menu = use_context::<ContextMenu>().0;
    let session = player.session();
    let ids = move || player.queue.peek().iter().map(|track| track.id).collect::<Vec<_>>();
    let made = session.current().and_then(|track| session.group_of(track.id)).is_some_and(|group| matches!(group.kind, GroupKind::Generated { .. } | GroupKind::Mix(_)));
    let name = session.what_plays().map(|what| what.name).unwrap_or_default();
    rsx! {
        div { class: "menu-head", span { class: "title", "{name}" } }
        if made {
            button {
                class: "menu-item",
                onclick: move |_| {
                    let mut route = generator.route;
                    route.set(ids());
                    map.show_route();
                    menu.set(None);
                },
                "Show on the map"
            }
            if provider.exports() {
                button {
                    class: "menu-item",
                    onclick: move |_| {
                        super::side::export_queue(player, name.clone(), ids());
                        menu.set(None);
                    },
                    "Save as a playlist"
                }
            }
        }
        button {
            class: "menu-item danger",
            onclick: move |_| {
                clear_queue(player);
                menu.set(None);
            },
            "Stop and empty the queue"
        }
    }
}

/// What the crate item offers for track `id` in `session`: `Some(true)` to
/// take it out when it is kept, `Some(false)` to put it in, `None` when the
/// queue holds it, played, playing or to come, which the crate refuses, see
/// `Session::crate_tracks`.
fn crate_offer(session: &Session, id: i64) -> Option<bool> {
    if session.crate_tracks.iter().any(|kept| kept.id == id) {
        return Some(true);
    }
    (!session.holds(id)).then_some(false)
}

/// Put a track in the crate, to play at some point, or take it out when it
/// is in it, see `Session::crate_tracks`. Nothing for a track the queue
/// holds.
#[component]
fn CrateItem(track: RemoteTrack) -> Element {
    let player = use_context::<Player>();
    let mut menu = use_context::<ContextMenu>().0;
    let id = track.id;
    let session = Session { queue: player.queue.read().clone(), crate_tracks: player.crate_tracks.read().clone(), ..Session::default() };
    let Some(kept) = crate_offer(&session, id) else {
        return rsx! {};
    };
    rsx! {
        button {
            class: "menu-item",
            onclick: move |_| {
                if kept {
                    uncrate(player, id);
                } else {
                    to_crate(player, track.clone());
                }
                menu.set(None);
            },
            if kept { "Not for later" } else { "Keep for later" }
        }
    }
}

/// "Add to <the set being worked on>", in one click; said done for a track
/// it holds already. Nothing with no set picked: "Add to set …" is there.
#[component]
fn WorkingItem(track_id: i64, title: String) -> Element {
    let working = use_context::<super::working::WorkingSet>();
    let mut menu = use_context::<ContextMenu>().0;
    let Some(name) = working.id.read().and(working.summary.read().as_ref().map(|set| set.name.clone())) else {
        return rsx! {};
    };
    if working.holds_track(track_id) {
        return rsx! { button { class: "menu-item", disabled: true, "In {name}" } };
    }
    rsx! {
        button {
            class: "menu-item",
            onclick: move |_| {
                working.add(track_id, title.clone());
                menu.set(None);
            },
            "Add to {name}"
        }
    }
}

#[component]
fn SpaceTrackItems(track_id: i64) -> Element {
    let player = use_context::<Player>();
    // A point on the map is only an id until its row arrives.
    let track = super::space_row_or_glimpse(track_id).map(|meta| super::generate::as_remote(&meta));
    rsx! {
        if let Some(track) = track {
            TrackItems {
                track: track.clone(),
                play: move |_| play_track(player, track.clone()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{crate_offer, MenuTarget};
    use crate::catalogue::RemoteTrack;
    use crate::session::Session;

    #[test]
    fn the_crate_is_offered_for_a_track_the_queue_does_not_hold() {
        let track = |id| RemoteTrack { id, ..RemoteTrack::default() };
        let session = Session { queue: vec![track(1), track(2), track(3)], index: 1, crate_tracks: vec![track(5)], ..Session::default() };
        // Played, playing or to come: nothing, as the queue holds each track
        // once and a crated one could never be placed.
        for id in [1, 2, 3] {
            assert_eq!(crate_offer(&session, id), None, "{id}");
        }
        // Kept already: out of it.
        assert_eq!(crate_offer(&session, 5), Some(true));
        // Not in the queue at all: to the crate.
        assert_eq!(crate_offer(&session, 9), Some(false));
    }

    /// Every variant, because the pair is only useful if it is total: a
    /// variant that fails to parse is a row whose long press does nothing,
    /// and nothing is exactly what that failure looks like from outside.
    #[test]
    fn every_target_survives_the_round_trip() {
        let cases = [
            MenuTarget::ShelfTrack(0),
            MenuTarget::ShelfTrack(12),
            MenuTarget::ShelfAlbum(3),
            MenuTarget::ShelfArtist { index: 4, similar: true },
            MenuTarget::ShelfArtist { index: 0, similar: false },
            MenuTarget::QueueEntry(7),
            MenuTarget::Queue,
            MenuTarget::SpaceTrack(8_841_102),
            MenuTarget::SpaceTrack(-1),
        ];

        for target in cases {
            let tag = target.tag();
            assert_eq!(
                MenuTarget::parse(&tag),
                Some(target.clone()),
                "{tag} did not round-trip"
            );
        }
    }

    #[test]
    fn rubbish_parses_to_nothing_rather_than_a_wrong_row() {
        for text in ["", "shelf-track", "shelf-track:x", "nope:1", "shelf-artist:1:sideways"] {
            assert_eq!(MenuTarget::parse(text), None, "{text:?} should not parse");
        }
    }
}
