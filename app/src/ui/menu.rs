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

use super::generate::{Generator, Mode, PathEnd};
use super::mix_edit::{add_to_mix, fill_between, fillable, has_mix, insertable, keep_to, put_next, remove_row, replaceable, Spot};
use super::library::{add_to_space, Library};
use super::player::{
    clear_queue, enqueue, enqueue_album, move_by, play_album, play_album_next, play_at, play_list, to_crate, toggle_pin,
    uncrate, Player,
};
use crate::session::{GroupKind, Session};
use super::{glimpse, open_remote_track, space_track, Blocklist, LocalIds, MapView, Selection};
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

/// Whether the open menu shows its second page, every way to start from a
/// track, in place of the first. Back to the first each time a menu opens.
#[derive(Clone, Copy)]
struct MoreWays(Signal<bool>);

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
            title: "actions",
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
    let mut more = use_context_provider(|| MoreWays(Signal::new(false))).0;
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
    let more_ways = use_context::<MoreWays>().0;
    let library = use_context::<Library>();
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let blocklist = use_context::<Blocklist>();
    let local = use_context::<LocalIds>();
    let selection = use_context::<Selection>().0;
    let menu = use_context::<ContextMenu>().0;
    let map = use_context::<MapView>();

    let track = library
        .shelf
        .read()
        .visible_tracks(&blocklist)
        .get(index)
        .cloned();
    let Some(track) = track else {
        return rsx! {};
    };

    let mut menu = menu;
    let mut selection = selection;
    let in_space = local.0.read().contains(&track.id);
    if in_space {
        // The generation verbs below name it by id alone.
        glimpse(&track);
    }
    let artist = track.artist_id.map(|id| (id, track.artist.clone()));
    if in_space && more_ways() {
        return rsx! { MoreWaysPage { track_id: track.id, title: track.title.clone(), artist: track.artist.clone() } };
    }

    rsx! {
        div { class: "menu-head",
            span { class: "title", "{track.title}" }
            span { class: "muted", "{track.artist}" }
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                let queue = library.shelf.peek().visible_tracks(&blocklist);
                play_list(player, queue, index);
                menu.set(None);
            },
            "Play now"
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                if let Some(track) = library.shelf.peek().visible_tracks(&blocklist).get(index) {
                    put_next(player, generator, track.clone());
                }
                menu.set(None);
            },
            "Play next"
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                if let Some(track) = library.shelf.peek().visible_tracks(&blocklist).get(index) {
                    enqueue(player, vec![track.clone()]);
                }
                menu.set(None);
            },
            "Add to queue"
        }
        CrateItem { track: track.clone() }
        if in_space {
            WorkingItem { track_id: track.id, title: track.title.clone() }
            super::sets::AddToSet { track_id: track.id }
        }
        // A click on the row plays it, so the page is reached from here.
        button {
            class: "menu-item",
            onclick: {
                let track = track.clone();
                move |_| {
                    open_remote_track(library, selection, &local, track.clone());
                    menu.set(None);
                }
            },
            "Details"
        }

        // Only for tracks the space actually holds. The rest of Qobuz has no
        // coordinates, so there is nothing to walk away from.
        if in_space {
            div { class: "menu-rule" }
            button {
                class: "menu-item",
                onclick: move |_| {
                    selection.set(Some(track.id));
                    // Browse, not route: this is one track, so nothing is
                    // dimmed and the rest of the space stays legible.
                    map.browse();
                    menu.set(None);
                },
                "Show on the map"
            }
            GenerationItems { track_id: track.id }
        }

        if let Some((artist_id, name)) = artist.filter(|_| *blocklist.editable.read()) {
            div { class: "menu-rule" }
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
    // group, under its header in the queue.
    let with_tracks = move |then: fn(Player, Vec<RemoteTrack>, GroupKind)| {
        let album = library.shelf.peek().visible_albums(&blocklist).get(index).cloned();
        let Some(album) = album else { return };
        let group = GroupKind::album(&album);
        if let Some(tracks) = library.held_album_tracks(&album.id) {
            then(player, tracks, group);
            return;
        }

        spawn_forever(async move {
            if let Ok(tracks) = backend().album_tracks(&album.id).await {
                then(player, tracks, group);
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
                with_tracks(|player, tracks, group| play_album(player, tracks, 0, group));
                menu.set(None);
            },
            "Play now"
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                with_tracks(play_album_next);
                menu.set(None);
            },
            "Play next"
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                with_tracks(enqueue_album);
                menu.set(None);
            },
            "Add to queue"
        }

        div { class: "menu-rule" }
        button {
            class: "menu-item",
            title: "analyse this album and put it on the map",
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
            "Add to space"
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
            title: "analyse every album of theirs and put them on the map",
            onclick: move |_| {
                if let Some((id, name)) = artist_at() {
                    add_to_space(library, Target::Artist(id), &name);
                }
                menu.set(None);
            },
            "Add to space"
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

#[component]
fn QueueItems(index: usize) -> Element {
    let generator = use_context::<Generator>();
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let local = use_context::<LocalIds>();
    let selection = use_context::<Selection>().0;
    let menu = use_context::<ContextMenu>().0;

    let track = player.queue.read().get(index).cloned();
    let Some(track) = track else {
        return rsx! {};
    };

    let mut menu = menu;
    let total = player.queue.read().len();
    let current = *player.index.read();
    let playing = current == index;
    // Its mix, when it is a track of one, and whether a mix is there to
    // take it when it is not.
    let mix = player
        .groups
        .read()
        .iter()
        .find(|group| group.tracks.contains(&track.id))
        .filter(|group| matches!(group.kind, GroupKind::Mix(_)))
        .map(|group| group.id);
    // Its segment, which a picker for it is opened under; 0 for a row in
    // none, as the queue has it.
    let segment = player.groups.read().iter().find(|group| group.tracks.contains(&track.id)).map_or(0, |group| group.id);
    let can_add = mix.is_none() && index > current && has_mix(player);
    let replaceable = mix.and_then(|_| replaceable(player, index));
    // A pinned row is neither dropped nor replaced, see `Session::pins`.
    let pinned = player.pins.read().contains(&track.id);
    let insertable = mix.and_then(|_| insertable(player, index));
    // From a pinned row, or the track playing, to the next pin.
    let fill_to = fillable(player, index);

    rsx! {
        div { class: "menu-head",
            span { class: "title", "{track.title}" }
            span { class: "muted", "{track.artist}" }
        }
        button {
            class: "menu-item",
            onclick: {
                let track = track.clone();
                move |_| {
                    let mut queue_open = player.queue_open;
                    queue_open.set(false);
                    open_remote_track(library, selection, &local, track.clone());
                    menu.set(None);
                }
            },
            "Details"
        }
        if !playing {
            button {
                class: "menu-item",
                onclick: move |_| {
                    play_at(player, index);
                    menu.set(None);
                },
                "Play now"
            }
        }
        button {
            class: "menu-item",
            disabled: index == 0,
            onclick: move |_| {
                move_by(player, index, -1);
                menu.set(None);
            },
            "Move up"
        }
        button {
            class: "menu-item",
            disabled: index + 1 >= total,
            onclick: move |_| {
                move_by(player, index, 1);
                menu.set(None);
            },
            "Move down"
        }
        if index > current || pinned {
            button {
                class: "menu-item",
                title: if pinned { "let edits drop or replace it again" } else { "keep it where it is: an edit never drops or replaces it, and a replan before it arrives at it" },
                onclick: {
                    let track = track.clone();
                    move |_| {
                        toggle_pin(player, &track);
                        menu.set(None);
                    }
                },
                if pinned { "Unpin" } else { "Pin" }
            }
        }

        if let Some(group) = mix.filter(|_| index >= current) {
            div { class: "menu-rule" }
            if let Some((group, id)) = replaceable {
                button {
                    class: "menu-item",
                    title: "pick a track to mix in here in its place",
                    onclick: move |_| {
                        *super::mix_pick::PICKING.write() = Some((group, Spot::Replace(id)));
                        menu.set(None);
                    },
                    "Replace…"
                }
            }
            if let Some((group, id)) = insertable {
                button {
                    class: "menu-item",
                    title: "pick a track to mix in between this one and the next",
                    onclick: move |_| {
                        *super::mix_pick::PICKING.write() = Some((group, Spot::After(id)));
                        menu.set(None);
                    },
                    "Insert after…"
                }
            }
            button {
                class: "menu-item",
                title: "keep the mix as it is to this track and plan the rest anew from it",
                onclick: {
                    let id = track.id;
                    move |_| {
                        keep_to(player, generator, group, id);
                        menu.set(None);
                    }
                },
                "Replan the rest from here"
            }
            if let Some(to) = fill_to {
                button {
                    class: "menu-item",
                    title: "plan the tracks between this one and the next pin anew, to arrive at the pin",
                    onclick: move |_| {
                        menu.set(None);
                        spawn(async move {
                            if let Err(message) = fill_between(player, index, to).await {
                                super::dj_ways::tell(Some(generator), group, message);
                            }
                        });
                    },
                    "Fill from here to the next pin"
                }
            }
        }
        // Outside a mix, a track picked for this row's place or the gap
        // below it, see `mix_pick`: what hovering the row offers with a
        // pointer.
        if mix.is_none() && index >= current {
            div { class: "menu-rule" }
            if index > current && !pinned {
                button {
                    class: "menu-item",
                    title: "pick a track to put here in its place, the best to mix there first",
                    onclick: {
                        let id = track.id;
                        move |_| {
                            *super::mix_pick::PICKING.write() = Some((segment, Spot::Replace(id)));
                            menu.set(None);
                        }
                    },
                    "Replace…"
                }
            }
            button {
                class: "menu-item",
                title: "pick a track to put in between this one and the next, the best to mix there first",
                onclick: {
                    let id = track.id;
                    move |_| {
                        *super::mix_pick::PICKING.write() = Some((segment, Spot::After(id)));
                        menu.set(None);
                    }
                },
                "Insert after…"
            }
        }
        if can_add {
            div { class: "menu-rule" }
            button {
                class: "menu-item",
                title: "mix it into the mix, right after the track it is on",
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

        // A played row that does not come again, to play again later.
        CrateItem { track: track.clone() }

        div { class: "menu-rule" }
        if !pinned {
            button {
                class: "menu-item danger",
                onclick: move |_| {
                    // Out of its mix, mixed across, when it is one's.
                    remove_row(player, generator, index);
                    menu.set(None);
                },
                if mix.is_some() && index > current { "Drop from the mix" } else { "Remove from queue" }
            }
        }
        button {
            class: "menu-item danger",
            onclick: move |_| {
                clear_queue(player);
                menu.set(None);
            },
            "Clear the queue"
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
            title: if kept { "take it out of Live's crate" } else { "keep it in Live's crate, to play at some point" },
            onclick: move |_| {
                if kept {
                    uncrate(player, id);
                } else {
                    to_crate(player, track.clone());
                }
                menu.set(None);
            },
            if kept { "Out of the crate" } else { "To the crate" }
        }
    }
}

/// The four ways to walk the space from a track, as things you ask for.
///
/// A component rather than a helper because it reads three contexts, and a
/// plain function calling `use_context` inside a conditional branch of another
/// component's render would move that component's hook ordering.
#[component]
fn GenerationItems(track_id: i64) -> Element {
    let generator = use_context::<Generator>();
    let player = use_context::<Player>();
    let mut selection = use_context::<Selection>().0;
    let mut menu = use_context::<ContextMenu>().0;
    let mut more = use_context::<MoreWays>().0;

    rsx! {
        button {
            class: "menu-item",
            onclick: move |_| {
                selection.set(Some(track_id));
                generator.request(Mode::Radio, track_id);
                menu.set(None);
            },
            "Start radio here"
        }
        if has_mix(player) {
            button {
                class: "menu-item",
                title: "mix it into the mix in the queue, right after the track it is on",
                onclick: move |_| {
                    if let Some(track) = super::space_row_or_glimpse(track_id).map(|meta| super::generate::as_remote(&meta)) {
                        add_to_mix(player, generator, track);
                    }
                    menu.set(None);
                },
                "Mix it in next"
            }
        }
        button {
            class: "menu-item menu-more",
            title: "neighbours, other radios, a wave, a mix, a path, a drift",
            onclick: move |_| more.set(true),
            "More ways from here"
            span { class: "menu-arrow", "\u{203a}" }
        }
    }
}

/// The menu's second page: a head to go back by, then every way to start
/// from the track but the radio.
#[component]
fn MoreWaysPage(track_id: i64, title: String, artist: String) -> Element {
    let mut more = use_context::<MoreWays>().0;
    rsx! {
        button { class: "menu-head menu-back", onclick: move |_| more.set(false),
            span { class: "menu-arrow back", "\u{2039}" }
            span { class: "menu-back-text",
                span { class: "title", "{title}" }
                span { class: "muted", "{artist}" }
            }
        }
        MoreWaysItems { track_id }
    }
}

#[component]
fn MoreWaysItems(track_id: i64) -> Element {
    let generator = use_context::<Generator>();
    let library = use_context::<Library>();
    let mut selection = use_context::<Selection>().0;
    let mut menu = use_context::<ContextMenu>().0;

    // Path's second end is only worth offering once a first one exists, and
    // naming A twice is how you get a path from a track to itself.
    let from = *generator.from.read();
    let to = *generator.to.read();
    // Whose catalogue an artist radio from this track keeps to, when the
    // space has told us whose it is.
    let by = super::space_row_or_glimpse(track_id)
        .filter(|track| track.artist_id >= 0 && !track.artist.is_empty())
        .map(|track| (track.artist_id, track.artist));
    let by_name = by.as_ref().map(|(_, name)| name.clone()).unwrap_or_default();

    rsx! {
        div { class: "menu-group", "More like this" }
        button {
            class: "menu-item",
            onclick: move |_| {
                // The seed the panel shows, above the result this makes.
                selection.set(Some(track_id));
                generator.request(Mode::Neighbours, track_id);
                menu.set(None);
            },
            "Find neighbours"
        }
        button {
            class: "menu-item",
            title: "radio that only plays the tracks you like and those of the albums you like",
            onclick: move |_| {
                selection.set(Some(track_id));
                generator.request(Mode::Favourites, track_id);
                menu.set(None);
            },
            "Radio from my favourites"
        }
        if let Some((artist, name)) = by.clone() {
            button {
                class: "menu-item",
                title: "radio that only plays this artist's tracks on the map, from this one",
                onclick: move |_| {
                    selection.set(Some(track_id));
                    generator.artist_radio(artist, name.clone(), Some(track_id));
                    menu.set(None);
                },
                "Radio from {by_name}'s catalogue"
            }
        }
        div { class: "menu-group", "Take me somewhere" }
        if generator.can_steer() {
            button {
                class: "menu-item",
                onclick: move |_| {
                    // Deliberately does not run: drift still needs a phrase,
                    // and inventing one would be inventing the intent. The
                    // track's page has the box to type it in.
                    generator.aim_drift(track_id);
                    super::open_track(library, selection, track_id);
                    menu.set(None);
                },
                "Drift from here…"
            }
        }

        button {
            class: "menu-item",
            onclick: move |_| {
                selection.set(Some(track_id));
                generator.request(Mode::Excursion, track_id);
                menu.set(None);
            },
            "Go somewhere new from here"
        }
        button {
            class: "menu-item",
            disabled: from == Some(track_id),
            onclick: move |_| {
                generator.set_path_end(PathEnd::A, track_id);
                menu.set(None);
            },
            if to.is_some() && from != Some(track_id) {
                "Set as path A, and go"
            } else {
                "Set as path A"
            }
        }
        button {
            class: "menu-item",
            disabled: to == Some(track_id),
            onclick: move |_| {
                generator.set_path_end(PathEnd::B, track_id);
                menu.set(None);
            },
            if from.is_some() && to != Some(track_id) {
                "Set as path B, and go"
            } else {
                "Set as path B"
            }
        }
        div { class: "menu-group", "Make a mix" }
        button {
            class: "menu-item",
            onclick: move |_| {
                selection.set(Some(track_id));
                generator.request(Mode::Mix, track_id);
                menu.set(None);
            },
            "Start a mix here"
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                selection.set(Some(track_id));
                generator.request(Mode::Wave, track_id);
                menu.set(None);
            },
            "Start a wave here"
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
    let more_ways = use_context::<MoreWays>().0;
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let selection = use_context::<Selection>().0;
    let menu = use_context::<ContextMenu>().0;
    let map = use_context::<MapView>();

    // A point on the map is only an id until its row arrives.
    let Some(track) = super::space_row_or_glimpse(track_id).map(|meta| super::generate::as_remote(&meta)) else {
        return rsx! {};
    };

    let mut menu = menu;
    let mut selection = selection;
    if more_ways() {
        return rsx! { MoreWaysPage { track_id, title: track.title.clone(), artist: track.artist.clone() } };
    }

    rsx! {
        div { class: "menu-head",
            span { class: "title", "{track.title}" }
            span { class: "muted", "{track.artist}" }
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                selection.set(Some(track_id));
                map.browse();
                menu.set(None);
            },
            "Show on the map"
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                if let Some(track) = space_track(track_id) {
                    put_next(player, generator, track);
                }
                menu.set(None);
            },
            "Play next"
        }
        button {
            class: "menu-item",
            onclick: move |_| {
                if let Some(track) = space_track(track_id) {
                    enqueue(player, vec![track]);
                }
                menu.set(None);
            },
            "Add to queue"
        }
        CrateItem { track: track.clone() }
        WorkingItem { track_id, title: track.title.clone() }
        super::sets::AddToSet { track_id }

        // The navigation verbs. These used to fire on their own the moment
        // anything was selected, which is why they are spelled out here:
        // asking for a walk through the space should look like asking.
        div { class: "menu-rule" }
        GenerationItems { track_id }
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
