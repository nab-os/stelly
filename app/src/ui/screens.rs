//! The detail pages: one track, one album, one artist, each a screen of the
//! main area rather than a sheet over it.
//!
//! What you can do with a thing sits at the top, under its cover: play it,
//! like it, add it to the space. A track's page then starts something from
//! it, a radio, its neighbours, a path to it or a drift away from it, which
//! lands in the queue as a section of its own.

use super::generate::{Generator, Mode, PathEnd};
use super::pipeline::queued_label;
use super::side::title_for;
use super::icons;
use super::library::{ArtistRows, Library, TracksView, View, ViewToggle};
use super::menu::{menu_button, open_menu, ContextMenu, MenuTarget};
use super::player::{enqueue, enqueue_album, play_album, play_list, Player};
use crate::session::GroupKind;
use super::window::{split_window, use_rows, MoreRows};
use super::{
    album_link, artist_link, open_remote_track, row_keys, space_mark, Blocklist, Cover, LocalIds, MapView,
    Pipeline, Selection, SpaceReach,
};
use crate::api::{MixBrief, MixState, MixSummary, PipelineStatus, Progress, Stage, Target, MIN_TRACK_SECONDS};
use crate::backend::backend;
use crate::catalogue::{Credit, ReleaseKind, RemoteAlbum, RemoteArtist, RemoteTrack};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashMap;

/// Add to or remove from this user's likes, which the server keeps and Qobuz
/// never hears of. `kind` is "track", "album" or "artist". The heart flips at
/// once, the server taking its time to look the item up; only a failure is
/// worth a line of text, and puts the heart back.
pub(super) fn toggle_like(
    kind: &'static str,
    id: String,
    currently_liked: bool,
    library: Library,
    mut status: Signal<Option<String>>,
) {
    let want = !currently_liked;
    let ticket = library.flip(kind, &id, want);
    // Not tied to the page: leaving it must not drop the request, nor leave
    // the heart flipped for good.
    spawn_forever(async move {
        let result = if want {
            backend().favorite_add(kind, &id).await
        } else {
            backend().favorite_remove(kind, &id).await
        };
        library.settle(ticket, result.is_ok());
        if let Err(err) = result {
            let undone = if want { "like" } else { "unlike" };
            status.set(Some(format!("could not {undone} it: {err:#}")));
        }
    });
}

/// How much of a page's album or discography the loaded space holds.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    None,
    Some,
    All,
}

impl Held {
    fn of(held: usize, total: usize) -> Self {
        match held {
            0 => Held::None,
            n if n >= total => Held::All,
            _ => Held::Some,
        }
    }
}

/// How far `target` is on its way to the map, and what is happening to it.
/// Its own analyse is most of the bar; the rebuild after is shared with
/// whatever else is being added.
fn on_its_way(status: &PipelineStatus, target: &Target) -> (f64, &'static str) {
    let step = status.progress.as_ref();
    let fraction = step.map_or(0.0, Progress::fraction);
    let doing = |name: &str| step.is_some_and(|p| p.step == name);

    if status.waiting.contains(target) {
        (0.0, "waiting its turn")
    } else if status.target.as_ref() == Some(target) {
        if doing("analyse") {
            (0.1 + 0.6 * fraction, "analysing")
        } else if doing("catalogue") {
            (0.1 * fraction, "cataloguing")
        } else {
            (0.0, "starting")
        }
    } else if status.running == Some(Stage::BuildSpace) {
        (0.7 + 0.1 * fraction, "building the space")
    } else if status.running == Some(Stage::Layout) {
        (0.8 + 0.2 * fraction, "laying out the map")
    } else {
        (0.7, "waiting for the rest to be analysed")
    }
}

/// "In your space" when it already is, "Adding…" while the server works on it,
/// otherwise the button that asks it to: catalogue, analyse, then rebuild the
/// space and the map, ahead of the rest of the backlog.
///
/// Its own component, so the status changing under a running job redraws
/// this button and not the tracklist or discography around it.
#[component]
fn AddOrBadge(
    held: Held,
    target: ReadSignal<Target>,
    title: &'static str,
    status: Signal<Option<String>>,
) -> Element {
    let mut pipeline = use_context::<Pipeline>();
    // Rounded to what the button shows, so a job creeping on does not
    // redraw it with the same number.
    let adding = use_memo(move || {
        let pipeline_status = pipeline.status.read();
        let target = target.read();
        pipeline_status.adding.contains(&target).then(|| {
            let (fraction, doing) = on_its_way(&pipeline_status, &target);
            ((fraction * 100.0).round() as u32, doing)
        })
    });

    if held == Held::All {
        return rsx! { span { class: "badge in-space", "in your space" } };
    }
    if let Some((percent, doing)) = adding() {
        return rsx! {
            button {
                class: "adding",
                style: "--progress: {percent}%",
                title: "{doing}; the pipeline output in settings has the detail",
                disabled: true,
                "Adding… {percent}%"
            }
        };
    }
    rsx! {
        button {
            title: "{title}",
            onclick: move |_| {
                let target = target();
                status.set(None);
                super::pace::kick();
                spawn(async move {
                    match backend().pipeline_add(&target).await {
                        // Ahead of the next poll, so the button does not
                        // offer the same thing twice.
                        Ok(()) => pipeline.status.write().adding.push(target),
                        Err(err) => status.set(Some(format!("{err:#}"))),
                    }
                });
            },
            if held == Held::Some { "Add the rest to space" } else { "Add to space" }
        }
    }
}

/// The two path ends, green for where it starts and red for where it goes.
/// Disabled for a track the space does not hold: it has no coordinates to
/// walk from or to.
#[component]
pub(crate) fn PathButtons(track: RemoteTrack, enabled: bool, compact: bool) -> Element {
    let generator = use_context::<Generator>();
    let track_id = track.id;
    if enabled {
        // So the panel can name the end even with the server out of reach.
        super::glimpse(&track);
    }
    let from = *generator.from.read();
    let to = *generator.to.read();
    let why = if enabled { "" } else { ", only for tracks in your space" };

    rsx! {
        button {
            class: if from == Some(track_id) { "path-end a set" } else { "path-end a" },
            disabled: !enabled,
            title: "start a path here{why}",
            onclick: move |event: Event<MouseData>| {
                event.stop_propagation();
                generator.set_path_end(PathEnd::A, track_id);
            },
            if compact { "A" } else { "Path A" }
        }
        button {
            class: if to == Some(track_id) { "path-end b set" } else { "path-end b" },
            disabled: !enabled,
            title: "end a path here{why}",
            onclick: move |event: Event<MouseData>| {
                event.stop_propagation();
                generator.set_path_end(PathEnd::B, track_id);
            },
            if compact { "B" } else { "Path B" }
        }
    }
}

/// One line of the facts list, skipped when there is nothing to say.
fn fact(label: &str, value: Option<String>) -> Element {
    match value.filter(|v| !v.trim().is_empty()) {
        Some(value) => rsx! {
            div { class: "fact",
                dt { "{label}" }
                dd { "{value}" }
            }
        },
        None => rsx! {},
    }
}

/// Seconds to a tenth, "1:04.9": where a downbeat or a section falls.
fn clock_tenths(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as i64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

fn clock(seconds: i64) -> String {
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

// -------------------------------------------------------------------- track

/// Everything known about one track, on one screen, so it can be shared as a
/// single screenshot: cover and names up top, then every fact the catalogue
/// and the space have about it.
#[component]
pub fn TrackScreen(track: RemoteTrack) -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let local = use_context::<LocalIds>();
    let blocklist = use_context::<Blocklist>();
    let map = use_context::<MapView>();
    let mut selection = use_context::<Selection>().0;
    let generator = use_context::<Generator>();
    let status = use_signal(|| None::<String>);

    library.ensure_liked_loaded();
    let liked = library.is_liked("track", &track.id.to_string());
    let in_space = local.0.read().contains(&track.id);

    // The space's own row: genre, tempo, where the crawl found it, where it
    // sits on the map. None of it travels on a Qobuz track.
    let meta = if in_space { super::space_row(track.id) } else { None };
    // The whole track analysed for mixing, once it has been: its tempo and
    // key over the space's, which are of a 90s excerpt.
    let mix = use_mix_state(track.id);
    let mixed = match &*mix.read() {
        Some(Ok(MixState::Analysed { summary })) => Some((**summary).clone()),
        _ => None,
    };

    // Looking at a track the space holds makes it the one in hand, for the
    // map, however the page was reached.
    let seed = track.id;
    if in_space {
        super::glimpse(&track);
    }
    super::mix_drag::offer(&track);
    use_effect(move || {
        if in_space {
            selection.set(Some(seed));
        }
    });

    let credits = by_role(track.performers.as_deref().unwrap_or_default());

    // The few numbers a DJ decides on, as chips over the rest: the whole
    // track's tempo and key once analysed, the space's tempo before.
    let tempo = mixed
        .as_ref()
        .and_then(|m| m.bpm)
        .or_else(|| meta.as_ref().and_then(|m| m.bpm).map(f64::from))
        .map(|bpm| format!("{bpm:.0} BPM"));
    let key = mixed.as_ref().and_then(|m| match (&m.camelot, &m.key) {
        (Some(camelot), Some(key)) => Some(format!("{camelot} · {key}")),
        (Some(camelot), None) => Some(camelot.clone()),
        (None, key) => key.clone(),
    });
    let length = track.duration.filter(|d| *d > 0).map(clock);
    // Its energy among the space's tracks, once analysed for mixing.
    let energy_id = track.id;
    let energy = use_resource(move || async move {
        backend().mix_briefs(vec![energy_id]).await.ok()?.into_iter().find_map(|brief| brief.energy)
    });
    let energy = energy.read().flatten();
    let chips: Vec<String> = [tempo, key, length, Some(if track.hires { "hi-res" } else { "CD quality" }.to_string())]
        .into_iter()
        .flatten()
        .collect();

    rsx! {
        div { class: "page page-split",
            // Cover, names and what to do with it, kept in view while the
            // rest scrolls past.
            aside { class: "page-side",
                // Dragged by its cover onto the queue, see `mix_drag`.
                div {
                    class: "hero-drag",
                    "data-mix-drag": "",
                    "data-track": "{track.id}",
                    title: "drag it into the queue",
                    Cover { url: track.image.clone(), class: "hero-art split-art eager" }
                }
                div { class: "hero-meta",
                    h1 { class: "hero-title", "{track.title}" }
                    {artist_link(library, track.artist_id, track.artist.clone(), "hero-line")}
                    {album_link(library, &track, "hero-line muted")}

                    div { class: "hero-actions",
                        button {
                            class: "primary",
                            disabled: !track.streamable,
                            onclick: {
                                let track = track.clone();
                                move |_| play_list(player, vec![track.clone()], 0)
                            },
                            {icons::play()}
                            "Play"
                        }
                        button {
                            disabled: !track.streamable,
                            onclick: {
                                let track = track.clone();
                                move |_| enqueue(player, vec![track.clone()])
                            },
                            "Queue"
                        }
                        button {
                            class: if liked { "icon-btn liked" } else { "icon-btn" },
                            title: if liked { "unlike" } else { "like" },
                            onclick: {
                                let id = track.id.to_string();
                                move |_| toggle_like("track", id.clone(), liked, library, status)
                            },
                            {icons::heart(liked)}
                        }
                        if in_space {
                            button {
                                class: "icon-btn",
                                title: "show where it sits on the map",
                                onclick: move |_| map.browse(),
                                {icons::constellation()}
                            }
                        }
                    }
                    // Into the set being worked on, in one click.
                    if in_space {
                        div { class: "working-add-row",
                            super::working::AddToWorking { track: track.id, title: track.title.clone(), named: true }
                        }
                    }
                    StartBox { track: track.clone(), in_space, status }
                    if let Some(message) = status() {
                        p { class: "muted", "{message}" }
                    }
                }
            }

            div { class: "page-main",
                div { class: "track-chips",
                    for chip in chips {
                        span { key: "{chip}", class: "track-chip", "{chip}" }
                    }
                    if let Some(energy) = energy {
                        span {
                            class: "track-chip",
                            title: "more energy than {(energy * 100.0).round()}% of your space",
                            "{energy_words(energy)} energy"
                        }
                    }
                    if !in_space {
                        span { class: "track-chip off", "not in your space" }
                    }
                    if !track.streamable {
                        span { class: "track-chip off", "not streamable here" }
                    }
                }

                ForMixing { track_id: track.id, mix }

                if in_space && generator.can_steer() {
                    Described { key: "{track.id}", track_id: track.id }
                }

                // Who made it and the catalogue's facts: looked up now and
                // then, so folded away.
                details { class: "folded",
                    summary { "Credits and facts" }
                    div { class: "details",
                        dl { class: "facts",
                            {fact("Released", track.released.clone())}
                            {fact("Genre", meta.as_ref().map(|m| m.genre.clone()))}
                            {fact("Crawl distance", meta.as_ref().map(|m| format!("{} hops from a like", m.seed_distance)))}
                            {fact("On the map", meta.as_ref().and_then(|m| Some(format!("{:.2}, {:.2}", m.x?, m.y?))))}
                            {fact("ISRC", track.isrc.clone().or_else(|| meta.as_ref().and_then(|m| m.isrc.clone())))}
                            {fact("Track id", Some(track.id.to_string()))}
                            {fact("Album id", track.album_id.clone())}
                        }
                        div { class: "credits-col",
                            if !credits.is_empty() {
                                dl { class: "credits",
                                    for (role, who) in credits {
                                        div { key: "{role}", class: "fact",
                                            dt { "{role}" }
                                            dd { "{who}" }
                                        }
                                    }
                                }
                            }
                            if let Some(artist_id) = track.artist_id.filter(|_| *blocklist.editable.read()) {
                                button {
                                    class: "danger page-foot",
                                    onclick: {
                                        let name = track.artist.clone();
                                        move |_| {
                                            blocklist.block.call((artist_id, name.clone()));
                                            library.back();
                                        }
                                    },
                                    "Hide {track.artist}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Where a track's energy sits among the space's, 0 to 1, in a word.
fn energy_words(energy: f32) -> &'static str {
    if energy < 0.34 {
        "Low"
    } else if energy < 0.67 {
        "Medium"
    } else {
        "High"
    }
}

/// What is wanted from a track, each a button with its ways under it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Intent {
    /// The radios and the neighbours.
    Like,
    /// A drift towards words, somewhere new, a path.
    Somewhere,
    /// A mix, or a wave.
    Mix,
}

impl Intent {
    fn title(self) -> &'static str {
        match self {
            Intent::Like => "More like this",
            Intent::Somewhere => "Take me somewhere",
            Intent::Mix => "Make a mix",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Intent::Like => "radios and neighbours from this track",
            Intent::Somewhere => "away from this track: towards words, somewhere new, or to another track",
            Intent::Mix => "a mix or a wave from this track, played as one stream",
        }
    }

    fn icon(self) -> Element {
        match self {
            Intent::Like => icons::radio(),
            Intent::Somewhere => icons::path(),
            Intent::Mix => icons::mix(),
        }
    }

    /// Its ways, the one most often wanted first.
    fn modes(self) -> &'static [Mode] {
        match self {
            Intent::Like => &[Mode::Radio, Mode::Favourites, Mode::Neighbours],
            Intent::Somewhere => &[Mode::Drift, Mode::Excursion],
            Intent::Mix => &[Mode::Mix, Mode::Wave],
        }
    }
}

/// What to start from a track, its own row under play and queue: a radio,
/// split from the other walks behind its arrow, and the path button, which
/// says what it would do with a path's start already set or not. A track the
/// space does not hold has nowhere to walk from, so both stay locked, say
/// why, and adding it to the space is the way in.
#[component]
fn StartBox(track: RemoteTrack, in_space: bool, status: Signal<Option<String>>) -> Element {
    let generator = use_context::<Generator>();
    let mut selection = use_context::<Selection>().0;
    let offline = use_context::<super::Space>().offline.read().is_some();
    let mut open_intent = use_signal(|| None::<Intent>);
    let mut phrase = use_signal(String::new);
    let mut sounds_like = use_signal(String::new);

    let id = track.id;
    let from = *generator.from.read();
    let busy = *generator.busy.read();
    let steer = generator.can_steer();
    let drifting = *generator.drift_for.read() == Some(id);
    let mixing = *generator.mix_for.read() == Some(id);
    let locked = !in_space;
    let why = if locked { " (add it to your space first)" } else { "" };
    // Whose catalogue an artist radio from here keeps to, when it has one.
    let by = track.artist_id.filter(|_| !track.artist.is_empty()).map(|artist| (artist, track.artist.clone()));
    let by_name = track.artist.clone();

    // From this track: it is the one in hand, for the map, and the seed.
    let mut start = move |mode: Mode| {
        selection.set(Some(id));
        generator.request(mode, id);
    };

    rsx! {
        div { class: if locked { "start-box locked" } else { "start-box" },
            div { class: "start-row",
                // Three things to want from a track, each opening its
                // ways: more like it, somewhere else, or a mix.
                for intent in [Intent::Like, Intent::Somewhere, Intent::Mix] {
                    div { key: "{intent.title()}", class: "intent",
                        button {
                            class: if open_intent() == Some(intent) { "intent-btn on" } else { "intent-btn" },
                            disabled: locked || busy,
                            "aria-expanded": "{open_intent() == Some(intent)}",
                            title: "{intent.hint()}{why}",
                            onclick: move |_| open_intent.set(if open_intent() == Some(intent) { None } else { Some(intent) }),
                            {intent.icon()}
                            if busy && intent == Intent::Like { "working…" } else { "{intent.title()}" }
                            span { class: "intent-caret", {icons::chevron()} }
                        }
                        if open_intent() == Some(intent) {
                            // Under the menu, over everything else: a click
                            // anywhere outside it closes it.
                            div { class: "split-scrim", onclick: move |_| open_intent.set(None) }
                            div { class: "split-menu",
                                for mode in intent.modes().iter().copied() {
                                    button {
                                        key: "{mode.label()}",
                                        class: "split-item",
                                        disabled: mode.steered() && !steer,
                                        title: if mode.steered() && !steer { "needs the CLAP text tower on the server: stelly-server models" } else { "" },
                                        onclick: move |_| {
                                            open_intent.set(None);
                                            match mode {
                                                Mode::Drift => generator.aim_drift(id),
                                                Mode::Mix => generator.aim_mix(id),
                                                _ => start(mode),
                                            }
                                        },
                                        {mode.icon()}
                                        span { class: "split-text",
                                            span { class: "title",
                                                match mode {
                                                    Mode::Drift => "Drift towards words…".to_string(),
                                                    Mode::Mix => "A mix, sounding like…".to_string(),
                                                    _ => mode.title().to_string(),
                                                }
                                            }
                                            span { class: "muted", "{mode.blurb()}" }
                                        }
                                    }
                                }
                                // Its artist's catalogue, from here: named,
                                // since whose radio it is is the point of it.
                                if intent == Intent::Like {
                                    if let Some((artist, name)) = by.clone() {
                                        button {
                                            class: "split-item",
                                            onclick: move |_| {
                                                open_intent.set(None);
                                                selection.set(Some(id));
                                                generator.artist_radio(artist, name.clone(), Some(id));
                                            },
                                            {Mode::Artist.icon()}
                                            span { class: "split-text",
                                                span { class: "title", "{by_name} radio" }
                                                span { class: "muted", "Radio through their tracks on the map, from this one" }
                                            }
                                        }
                                    }
                                }
                                // A path is two tracks apart: started here,
                                // walked to from another track's page.
                                if intent == Intent::Somewhere && from.is_none() {
                                    button {
                                        class: "split-item",
                                        onclick: move |_| {
                                            open_intent.set(None);
                                            generator.start_path(id);
                                        },
                                        {icons::path()}
                                        span { class: "split-text",
                                            span { class: "title", "A path from here…" }
                                            span { class: "muted", "Then open another track and pick “Path to here”" }
                                        }
                                    }
                                }
                                div { class: "split-foot muted",
                                    "{generator.count} tracks, after what is playing · change in settings"
                                }
                            }
                        }
                    }
                }

                // A path is two tracks apart: its start set on one page, then
                // walked to from another.
                match from {
                    Some(a) if a != id => rsx! {
                        button {
                            class: "path-to",
                            disabled: locked || busy,
                            title: "walk from {title_for(a)} to this track{why}",
                            onclick: move |_| {
                                selection.set(Some(id));
                                generator.set_path_end(PathEnd::B, id);
                            },
                            {icons::path()}
                            "Path to here"
                        }
                    },
                    Some(_) => rsx! {
                        button {
                            class: "path-to set",
                            title: "this track starts the path; open another and pick “Path to here”. Click to cancel.",
                            onclick: move |_| generator.cancel_path(),
                            {icons::path()}
                            "Path starts here ×"
                        }
                    },
                    // Started from Take me somewhere.
                    None => rsx! {},
                }

                span { class: "spacer" }
                AddOrBadge {
                    held: if in_space { Held::All } else { Held::None },
                    target: Target::Track(id),
                    title: "analyse this track and put it on the map",
                    status,
                }
            }

            if drifting && !locked {
                div { class: "start-row drift-row",
                    {icons::drift()}
                    input {
                        class: "search",
                        placeholder: "drift towards… darker and slower",
                        value: "{phrase}",
                        oninput: move |event| phrase.set(event.value()),
                        onkeydown: move |event| {
                            if event.key() == Key::Enter && !phrase.peek().trim().is_empty() && !*generator.busy.peek() {
                                selection.set(Some(id));
                                generator.drift(id, phrase.peek().trim());
                            }
                        },
                    }
                    button {
                        class: "primary",
                        disabled: phrase().trim().is_empty() || busy || !steer,
                        onclick: move |_| {
                            selection.set(Some(id));
                            generator.drift(id, phrase.peek().trim());
                        },
                        "Drift"
                    }
                    button {
                        class: "chip",
                        title: "never mind",
                        onclick: move |_| { let mut drift_for = generator.drift_for; drift_for.set(None); },
                        "×"
                    }
                }
            }

            // The mix's box: what it should sound like, which can be left
            // empty, said before it is planned.
            if mixing && !locked {
                div { class: "start-row drift-row",
                    {icons::mix()}
                    input {
                        class: "search",
                        disabled: !steer,
                        placeholder: if steer { "sounds like… (optional) deep rolling techno" } else { "sounds like… needs the CLAP text tower on the server" },
                        value: "{sounds_like}",
                        oninput: move |event| sounds_like.set(event.value()),
                        onkeydown: move |event| {
                            if event.key() == Key::Enter && !*generator.busy.peek() {
                                selection.set(Some(id));
                                generator.mix(id, Some(sounds_like.peek().clone()));
                            }
                        },
                    }
                    button {
                        class: "primary",
                        disabled: busy,
                        title: "{generator.count} tracks planned to mix from this one, rendered by the server as one stream",
                        onclick: move |_| {
                            selection.set(Some(id));
                            generator.mix(id, Some(sounds_like.peek().clone()));
                        },
                        "Mix"
                    }
                    button {
                        class: "chip",
                        title: "never mind",
                        onclick: move |_| { let mut mix_for = generator.mix_for; mix_for.set(None); },
                        "×"
                    }
                }
            }

            if locked {
                span { class: "start-why muted",
                    "{track.title} isn't in your space yet. Add it to start a radio, path or drift from here."
                }
            } else if offline {
                span { class: "start-why error", "The server is unreachable, generating needs it." }
            } else if let Some(message) = generator.status.read().clone() {
                if *generator.failed.read() {
                    span { class: "start-why error", title: "{message}", "{message}" }
                } else {
                    span { class: "start-why muted", "{message}" }
                }
            }
        }
    }
}

/// Credits as the provider reports them, "name, role, role" each, grouped
/// the other way round: each role once, with everyone who had it. Roles
/// that came out with the same people are one line ("Composer, lyricist").
fn by_role(performers: &str) -> Vec<(String, String)> {
    let mut roles: Vec<(String, Vec<String>)> = Vec::new();
    // People are split by ";" or, as Qobuz also runs them, by " - "; a
    // hyphen inside a name has no spaces round it and stays.
    for credit in performers.split(';').flat_map(|part| part.split(" - ")).map(str::trim).filter(|c| !c.is_empty()) {
        let mut parts = credit.split(',').map(str::trim).filter(|p| !p.is_empty());
        let Some(name) = parts.next() else { continue };
        let mut any = false;
        for role in parts {
            any = true;
            let role = spaced(role);
            match roles.iter_mut().find(|(known, _)| *known == role) {
                Some((_, names)) if names.iter().any(|n| n == name) => {}
                Some((_, names)) => names.push(name.to_string()),
                None => roles.push((role, vec![name.to_string()])),
            }
        }
        if !any {
            match roles.iter_mut().find(|(known, _)| known == "Credited") {
                Some((_, names)) => names.push(name.to_string()),
                None => roles.push(("Credited".into(), vec![name.to_string()])),
            }
        }
    }

    let mut lines: Vec<(String, Vec<String>)> = Vec::new();
    for (role, names) in roles {
        match lines.iter_mut().find(|(_, known)| *known == names) {
            Some((line, _)) => {
                line.push_str(", ");
                line.push_str(&role.to_lowercase());
            }
            None => lines.push((role, names)),
        }
    }
    lines.into_iter().map(|(role, names)| (role, names.join(", "))).collect()
}

/// "MainArtist" as "Main artist": Qobuz runs its role names together.
fn spaced(role: &str) -> String {
    let mut out = String::with_capacity(role.len() + 4);
    for (i, c) in role.chars().enumerate() {
        if i > 0 && c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// How many analysed tracks' summaries are kept, see `MIX_STATES`.
const MIX_STATES_KEPT: usize = 32;

/// The analyses of the last tracks asked about, newest last: an analysis
/// does not change, so the next track's is kept from before it starts and
/// its waveform is drawn at once.
static MIX_STATES: std::sync::Mutex<std::collections::VecDeque<(i64, MixState)>> = std::sync::Mutex::new(std::collections::VecDeque::new());

fn known_mix_state(track_id: i64) -> Option<MixState> {
    MIX_STATES.lock().ok()?.iter().find(|(id, _)| *id == track_id).map(|(_, state)| state.clone())
}

fn keep_mix_state(track_id: i64, state: MixState) {
    let Ok(mut kept) = MIX_STATES.lock() else { return };
    kept.retain(|(id, _)| *id != track_id);
    kept.push_back((track_id, state));
    while kept.len() > MIX_STATES_KEPT {
        kept.pop_front();
    }
}

/// Ask for a track's analysis now and keep it if it is done, for its
/// waveform to show at once later.
pub(super) async fn prefetch_mix_state(track_id: i64) {
    if known_mix_state(track_id).is_some() {
        return;
    }
    if let Ok(analysed @ MixState::Analysed { .. }) = backend().mix_state(track_id).await {
        keep_mix_state(track_id, analysed);
    }
}

/// Where a track stands for mixing, asked again every few seconds while it
/// waits its turn or is being analysed. The screen is keyed by the track, so
/// another track starts afresh.
pub(super) fn use_mix_state(track_id: i64) -> Signal<Option<Result<MixState, String>>> {
    let mut state = use_signal(|| known_mix_state(track_id).map(Ok));
    use_future(move || async move {
        if state.peek().is_some() {
            return;
        }
        loop {
            let fetched = backend().mix_state(track_id).await.map_err(|err| format!("{err:#}"));
            if let Ok(analysed @ MixState::Analysed { .. }) = &fetched {
                keep_mix_state(track_id, analysed.clone());
            }
            let waiting = matches!(fetched, Ok(MixState::Queued { .. } | MixState::Analysing));
            state.set(Some(fetched));
            if !waiting {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    });
    state
}

/// The whole track as stelly-mix hears it: its waveform with its bars,
/// phrases, sections and drops, then tempo and grid, key, loudness and
/// structure, then where to go next from it. A track not analysed yet says where it stands, with a button
/// to have it done now.
#[component]
fn ForMixing(track_id: i64, mix: Signal<Option<Result<MixState, String>>>) -> Element {
    let analyse_now = move |_| {
        mix.set(Some(Ok(MixState::Analysing)));
        spawn(async move {
            let done = match backend().mix_analyse(track_id).await {
                Ok(()) => backend().mix_state(track_id).await,
                Err(err) => Err(err),
            };
            mix.set(Some(done.map_err(|err| format!("{err:#}"))));
        });
    };
    rsx! {
        h3 { class: "shelf-head", "For mixing" }
        match &*mix.read() {
            None => rsx! { p { class: "muted", "…" } },
            Some(Err(err)) => rsx! { p { class: "muted", "{err}" } },
            Some(Ok(MixState::Analysed { summary })) => rsx! {
                super::waveform::MixWave { track_id, summary: (**summary).clone() }
                {mix_facts(summary)}
                super::mix_next::MixNext { track_id, camelot: summary.camelot.clone() }
            },
            Some(Ok(MixState::Analysing)) => rsx! { p { class: "muted", "analysing the whole track…" } },
            Some(Ok(MixState::Queued { reason, ahead })) => rsx! {
                div { class: "mix-wait",
                    p { class: "muted",
                        "queued, {queued_label(reason)}"
                        if *ahead > 0 { ", {ahead} before it" }
                    }
                    button { onclick: analyse_now, "Analyse now" }
                }
            },
            Some(Ok(MixState::Failed { reason })) => rsx! {
                div { class: "mix-wait",
                    p { class: "muted", "could not be analysed: {reason}" }
                    button { onclick: analyse_now, "Try again" }
                }
            },
            Some(Ok(MixState::Unasked)) => rsx! {
                div { class: "mix-wait",
                    p { class: "muted", "not analysed yet: liking it or playing it through queues it" }
                    button { onclick: analyse_now, "Analyse now" }
                }
            },
        }
    }
}

fn mix_facts(summary: &MixSummary) -> Element {
    let tempo = summary.bpm.map(|bpm| match (summary.steady, summary.on_grid) {
        (true, _) => format!("{bpm:.1} bpm, on a grid"),
        (false, Some(on)) => format!("{bpm:.1} bpm, drifting ({:.0}% of beats on the grid)", on * 100.0),
        (false, None) => format!("{bpm:.1} bpm, drifting"),
    });
    let key = summary.key.as_ref().map(|key| match (&summary.camelot, summary.key_strength) {
        (Some(camelot), Some(strength)) => format!("{camelot} · {key}, strength {strength:.2}"),
        (Some(camelot), None) => format!("{camelot} · {key}"),
        _ => key.clone(),
    });
    let downbeat = summary.first_downbeat.map(|at| match summary.downbeat_confidence < 0.2 {
        true => format!("{}, unsure", clock_tenths(at)),
        false => clock_tenths(at),
    });
    let shape = (summary.bars > 0).then(|| format!("{} bars, {} phrases of eight", summary.bars, summary.phrases));
    let sections = summary.sections.iter().map(|&at| clock_tenths(at)).collect::<Vec<_>>().join(", ");
    rsx! {
        dl { class: "facts",
            {fact("Tempo", tempo)}
            {fact("Key", key)}
            {fact("Loudness", summary.loudness.map(|lufs| format!("{lufs:.1} LUFS")))}
            {fact("First downbeat", downbeat)}
            {fact("Structure", shape)}
            {fact("Sections", Some(sections))}
        }
    }
}

/// The words a track sounds like, as CLAP hears it: its audio scored against
/// a vocabulary, next to how the rest of the space scores. Experimental: the
/// words are only as good as CLAP's sense of them.
///
/// Under them, the language it is sung in, from its lyrics: nothing while
/// they have not been looked up, or from a server that does not.
#[component]
fn Described(track_id: i64) -> Element {
    let mut words = use_signal(|| None::<Result<Vec<crate::api::Word>, String>>);
    use_future(move || async move {
        words.set(Some(backend().describe(track_id).await.map_err(|err| format!("{err:#}"))));
    });
    let mut sung = use_signal(|| None::<String>);
    use_future(move || async move {
        use crate::api::Lyrics;
        sung.set(match backend().lyrics(track_id).await {
            Ok(Lyrics::Sung { name, reliable: true, .. }) => Some(format!("Sung in {name}")),
            Ok(Lyrics::Sung { name, reliable: false, .. }) => Some(format!("Sung in {name}, probably")),
            Ok(Lyrics::Instrumental) => Some("Instrumental".into()),
            _ => None,
        });
    });

    rsx! {
        h3 { class: "shelf-head",
            "In words"
            span { class: "chip", title: "zero-shot, from the CLAP model: a guess, not a tag", "experimental" }
        }
        match &*words.read() {
            None => rsx! { p { class: "muted", "listening…" } },
            Some(Err(err)) => rsx! { p { class: "muted", "{err}" } },
            Some(Ok(found)) if found.is_empty() => rsx! {
                p { class: "muted", "nothing to go on: this track has no CLAP embedding" }
            },
            Some(Ok(found)) => rsx! {
                div { class: "moods",
                    for word in found.iter() {
                        span {
                            key: "{word.word}",
                            class: "chip",
                            title: "{word.score:+.1} spreads above the average track",
                            "{word.word}"
                        }
                    }
                }
            },
        }
        if let Some(sung) = sung() {
            p { class: "muted", title: "from its lyrics, as LRCLIB has them", "{sung}" }
        }
    }
}

// -------------------------------------------------------------------- album

/// An album: cover and details, then its tracklist, each row playable and
/// ready to be either end of a path.
#[component]
pub fn AlbumScreen(album: RemoteAlbum) -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let local = use_context::<LocalIds>();
    let reach = use_context::<SpaceReach>().0;
    let blocklist = use_context::<Blocklist>();
    let selection = use_context::<Selection>().0;
    let mut menu = use_context::<ContextMenu>().0;
    let status = use_signal(|| None::<String>);
    // A box set runs to hundreds of tracks.
    let window = use_rows();
    // Running order, or by tempo, key or length to find what mixes.
    let mut order = use_signal(|| AlbumOrder::Running);

    library.ensure_liked_loaded();
    let liked = library.is_liked("album", &album.id);
    // What its tracks are queued as, under the album's header.
    let group = GroupKind::album(&album);

    // The tempo and key of the tracks analysed for mixing, asked once the
    // tracklist is in. A server from before them answers nothing.
    let briefs = use_resource(move || async move {
        let ids: Vec<i64> = library.shelf.read().tracks.iter().map(|t| t.id).collect();
        if ids.is_empty() {
            return HashMap::new();
        }
        let briefs = backend().mix_briefs(ids).await.unwrap_or_default();
        briefs.into_iter().map(|brief| (brief.track_id, brief)).collect::<HashMap<i64, MixBrief>>()
    });
    let briefs = briefs.read().clone().unwrap_or_default();

    // `LibraryPanel`'s drive fetched these for this view; the menu's
    // `ShelfTrack` indices address the same list. Read where they are, as
    // every render would otherwise copy the whole tracklist.
    let shelf = library.shelf.read().clone();
    let tracks: Vec<&RemoteTrack> = shelf.visible_tracks_iter(&blocklist).collect();
    let no_tracks = tracks.is_empty();
    let visible = window.shown().min(tracks.len());
    let more = visible < tracks.len();
    // Each keeps its place in the album, which is what play and the menu
    // address, however the rows are sorted.
    let mut rows: Vec<(usize, &RemoteTrack)> = tracks.iter().copied().enumerate().collect();
    sort_rows(&mut rows, order(), &briefs);
    let keys = row_keys(rows.iter().take(visible).map(|(_, track)| track.id));
    let loading = *library.loading.read();
    let now_playing = player.current().map(|t| t.id);
    let local_ids = local.0.read().clone();
    // Counted over the tracklist rather than asked of the album: one track
    // added on its own puts the album in the space, but not the rest of it.
    // Interludes too short to analyse never will be, so they do not count.
    let analysable: Vec<i64> = tracks
        .iter()
        .filter(|t| t.duration.is_none_or(|d| d >= MIN_TRACK_SECONDS))
        .map(|t| t.id)
        .collect();
    let held = if loading || analysable.is_empty() {
        if reach.read().0.contains(&album.id) { Held::All } else { Held::None }
    } else {
        Held::of(analysable.iter().filter(|id| local_ids.contains(id)).count(), analysable.len())
    };

    // An album reached from a track only knows what the track did; the
    // tracklist fills in the rest once it lands.
    let released = album
        .released
        .clone()
        .or_else(|| tracks.iter().find_map(|t| t.released.clone()));
    let total: i64 = tracks.iter().filter_map(|t| t.duration).sum();
    let count = album.tracks_count.unwrap_or(tracks.len() as i64);
    let details: Vec<String> = [
        released,
        album.genre.clone(),
        album.label.clone(),
        (count > 0).then(|| format!("{count} tracks")),
        (total > 0).then(|| clock(total)),
    ]
    .into_iter()
    .flatten()
    .collect();

    rsx! {
        div { class: "page page-split",
            aside { class: "page-side",
                Cover { url: album.image.clone(), class: "hero-art split-art eager" }
                div { class: "hero-meta",
                    h1 { class: "hero-title", "{album.title}" }
                    {artist_link(library, album.artist_id, album.artist.clone(), "hero-line")}
                    if !details.is_empty() {
                        span { class: "hero-line muted", {details.join(" · ")} }
                    }
                    div { class: "hero-actions",
                        button {
                            class: "primary",
                            disabled: no_tracks,
                            onclick: {
                                let group = group.clone();
                                move |_| {
                                    let queue = library.shelf.peek().visible_tracks(&blocklist);
                                    play_album(player, queue, 0, group.clone());
                                }
                            },
                            {icons::play()}
                            "Play"
                        }
                        button {
                            disabled: no_tracks,
                            onclick: {
                                let group = group.clone();
                                move |_| {
                                    let queue = library.shelf.peek().visible_tracks(&blocklist);
                                    enqueue_album(player, queue, group.clone());
                                }
                            },
                            "Queue"
                        }
                        button {
                            class: if liked { "icon-btn liked" } else { "icon-btn" },
                            title: if liked { "unlike" } else { "like" },
                            onclick: {
                                let id = album.id.clone();
                                move |_| toggle_like("album", id.clone(), liked, library, status)
                            },
                            {icons::heart(liked)}
                        }
                        AddOrBadge {
                            held,
                            target: Target::Album(album.id.clone()),
                            title: "analyse this album and put it on the map",
                            status,
                        }
                    }
                    if let Some(message) = status() {
                        p { class: "muted", "{message}" }
                    }
                }
            }

            div { class: "page-main",
            if loading {
                p { class: "muted", "loading…" }
            } else if let Some(message) = library.error.read().clone() {
                p { class: "muted error", "{message}" }
            } else {
                div { class: "album-cols", role: "group", "aria-label": "sort the tracks",
                    for (choice, label, class) in AlbumOrder::COLUMNS {
                        button {
                            key: "{label}",
                            class: if order() == choice { "col {class} on" } else { "col {class}" },
                            "aria-pressed": "{order() == choice}",
                            title: if choice == AlbumOrder::Running { "in the album's order" } else { "sort by this, again for the album's order" },
                            onclick: move |_| {
                                let now = order();
                                order.set(if now == choice { AlbumOrder::Running } else { choice });
                            },
                            "{label}"
                        }
                    }
                }
                ol { class: "list album-tracks",
                    for ((index, track), key) in rows.iter().copied().take(visible).zip(keys) {
                        li {
                            key: "{key}",
                            class: if now_playing == Some(track.id) { "row playing" } else { "row" },
                            "data-track": "{track.id}",
                            onclick: {
                                let track = track.clone();
                                move |_| open_remote_track(library, selection, &local, track.clone())
                            },
                            "data-menu": MenuTarget::ShelfTrack(index).tag(),
                            oncontextmenu: move |event: Event<MouseData>| {
                                event.prevent_default();
                                open_menu(&mut menu, &event, MenuTarget::ShelfTrack(index));
                            },
                            span { class: "num muted", "{index + 1}" }
                            span { class: "title",
                                "{track.title}"
                                if track.artist != album.artist {
                                    span { class: "muted", " · {track.artist}" }
                                }
                            }
                            // Always there, empty when not, so the columns stay put.
                            if local_ids.contains(&track.id) {
                                span { class: "in-space-dot", title: "in your space", "•" }
                            } else {
                                span { class: "in-space-dot" }
                            }
                            // Empty for a track not analysed, so the columns stay put.
                            span { class: "bpm", title: "tempo of the whole track",
                                {briefs.get(&track.id).and_then(|b| b.bpm).map(|bpm| format!("{bpm:.0}")).unwrap_or_default()}
                            }
                            span { class: "key", title: "key, Camelot",
                                {briefs.get(&track.id).and_then(|b| b.camelot.clone()).unwrap_or_default()}
                            }
                            span { class: "time muted", "{track.duration_label()}" }
                            div { class: "row-actions",
                                button {
                                    class: "icon-btn",
                                    title: "play from here",
                                    disabled: !track.streamable,
                                    onclick: {
                                        let group = group.clone();
                                        move |event: Event<MouseData>| {
                                            event.stop_propagation();
                                            let queue = library.shelf.peek().visible_tracks(&blocklist);
                                            play_album(player, queue, index, group.clone());
                                        }
                                    },
                                    {icons::play()}
                                }
                                super::working::AddToWorking { track: track.id, title: track.title.clone(), enabled: local_ids.contains(&track.id) }
                                PathButtons {
                                    track: track.clone(),
                                    enabled: local_ids.contains(&track.id),
                                    compact: true,
                                }
                            }
                            {menu_button(menu, MenuTarget::ShelfTrack(index))}
                        }
                    }
                }
                if more {
                    MoreRows { key: "{visible}", rows: window }
                }
            }
            }
        }
    }
}

/// How an album's tracks are listed.
#[derive(Clone, Copy, PartialEq, Debug)]
enum AlbumOrder {
    Running,
    Title,
    Tempo,
    Key,
    Length,
}

impl AlbumOrder {
    /// The column heads, each the order it sorts by, and its class.
    const COLUMNS: [(AlbumOrder, &'static str, &'static str); 5] = [
        (AlbumOrder::Running, "#", "num"),
        (AlbumOrder::Title, "Title", "title"),
        (AlbumOrder::Tempo, "BPM", "bpm"),
        (AlbumOrder::Key, "Key", "key"),
        (AlbumOrder::Length, "Time", "time"),
    ];
}

/// "8A" to (8, 'A'), so 2A comes before 10A; anything else is no key.
fn camelot_rank(camelot: &str) -> Option<(u8, char)> {
    let letter = camelot.chars().last()?.to_ascii_uppercase();
    let number = camelot.strip_suffix(|c: char| c.is_ascii_alphabetic())?.parse().ok()?;
    matches!(letter, 'A' | 'B').then_some((number, letter))
}

/// Sorts the rows in place, keeping album order among equals; a track not
/// analysed yet has no tempo or key and goes last.
fn sort_rows(rows: &mut [(usize, &RemoteTrack)], order: AlbumOrder, briefs: &HashMap<i64, MixBrief>) {
    let brief = |track: &RemoteTrack| briefs.get(&track.id);
    match order {
        AlbumOrder::Running => {}
        AlbumOrder::Title => rows.sort_by_key(|(_, t)| t.title.to_lowercase()),
        AlbumOrder::Tempo => rows.sort_by(|(_, a), (_, b)| {
            let bpm = |t| brief(t).and_then(|b| b.bpm).unwrap_or(f64::INFINITY);
            bpm(a).total_cmp(&bpm(b))
        }),
        AlbumOrder::Key => rows.sort_by_key(|(_, t)| {
            let rank = brief(t).and_then(|b| b.camelot.as_deref()).and_then(camelot_rank);
            (rank.is_none(), rank)
        }),
        AlbumOrder::Length => rows.sort_by_key(|(_, t)| t.duration.unwrap_or(i64::MAX)),
    }
}

// ------------------------------------------------------------------- artist

/// The headings an artist's discography is split under, in page order.
const SECTIONS: [&str; 7] =
    ["Albums", "EPs", "Singles", "Live", "Compilations", "Featured on", "Appears on"];

/// Which of `SECTIONS` an album goes under. Their own releases by format,
/// anyone else's by how they are on it. An album of theirs whose format the
/// server did not say, an older server's, counts as an album.
fn section(album: &RemoteAlbum, artist_id: i64) -> usize {
    match album.credit_on(artist_id) {
        Credit::Featured => 5,
        Credit::Appears => 6,
        Credit::Main => match album.kind {
            Some(ReleaseKind::Album) | None => 0,
            Some(ReleaseKind::Ep) => 1,
            Some(ReleaseKind::Single) => 2,
            Some(ReleaseKind::Live) => 3,
            Some(ReleaseKind::Compilation) => 4,
        },
    }
}

/// A heading, its albums with their index into `visible_albums`, and their
/// row keys.
type Section = (&'static str, Vec<(usize, RemoteAlbum)>, Vec<String>);

/// The discography sorted under `SECTIONS`, empty ones dropped. Each album
/// keeps its index into `visible_albums`, which is how its menu finds it.
fn sections(albums: Vec<RemoteAlbum>, artist_id: i64) -> Vec<Section> {
    let mut grouped: [Vec<(usize, RemoteAlbum)>; 7] = Default::default();
    for (index, album) in albums.into_iter().enumerate() {
        grouped[section(&album, artist_id)].push((index, album));
    }
    SECTIONS
        .into_iter()
        .zip(grouped)
        .filter(|(_, albums)| !albums.is_empty())
        .map(|(heading, albums)| {
            let keys = row_keys(albums.iter().map(|(_, album)| &album.id));
            (heading, albums, keys)
        })
        .collect()
}

/// An artist: portrait, a biography folded to a few lines, then the
/// discography as a grid or a list, split into albums, EPs, singles and the
/// rest, then who Qobuz thinks is close.
#[component]
pub fn ArtistScreen(artist: RemoteArtist) -> Element {
    let library = use_context::<Library>();
    let reach = use_context::<SpaceReach>().0;
    let blocklist = use_context::<Blocklist>();
    let generator = use_context::<Generator>();
    let mut menu = use_context::<ContextMenu>().0;
    let status = use_signal(|| None::<String>);
    let mut expanded = use_signal(|| false);
    let window = use_rows();

    library.ensure_liked_loaded();
    let followed = library.is_liked("artist", &artist.id.to_string());

    // Sorted and keyed once per shelf, not on every render: the follow
    // button, the bio folding out and each step of the window render again.
    let id = artist.id;
    let grouped = use_memo(move || sections(library.shelf.read().visible_albums(&blocklist), id));
    let grouped = grouped.read();
    let shelf = library.shelf.read().clone();
    // The portrait and biography, fetched with the discography and kept
    // with it. Until then, whatever the link here carried.
    let about = shelf.about.as_ref().filter(|about| about.id == artist.id);
    let image = about.and_then(|a| a.image.clone()).or_else(|| artist.image.clone());
    let biography = about.and_then(|a| a.biography.clone());
    let albums_count = about.and_then(|a| a.albums_count).or(artist.albums_count);
    // One window over the whole discography, in page order: a section
    // further down starts only once those above it are drawn in full.
    let lengths: Vec<usize> = grouped.iter().map(|(_, albums, _)| albums.len()).collect();
    let count: usize = lengths.iter().sum();
    let keys = grouped.iter().flat_map(|(_, _, keys)| keys.iter().map(String::as_str));
    let drawn = split_window(&lengths, window.shown_keeping(keys));
    let visible: usize = drawn.iter().sum();
    let sections: Vec<(&str, &[(usize, RemoteAlbum)], &[String])> = grouped
        .iter()
        .zip(drawn)
        .filter(|(_, drawn)| *drawn > 0)
        .map(|((heading, albums, keys), drawn)| (*heading, &albums[..drawn], &keys[..drawn]))
        .collect();
    let has_similar = !shelf.visible_artists(&blocklist, true).is_empty();
    let loading = *library.loading.read();
    let grid = library.layout() == TracksView::Grid;
    // Over their own releases, which is what adding them takes; the albums
    // they are only featured or credited on are other artists' to add.
    let on_map = reach.read().1.contains(&artist.id);
    let held = {
        let reach = reach.read();
        let own: Vec<&RemoteAlbum> = shelf
            .albums
            .iter()
            .filter(|album| album.credit_on(artist.id) == Credit::Main)
            .collect();
        if loading || own.is_empty() {
            if reach.1.contains(&artist.id) { Held::Some } else { Held::None }
        } else {
            let count = own.iter().filter(|album| reach.0.contains(&album.id)).count();
            Held::of(count, own.len())
        }
    };

    rsx! {
        div { class: "page",
            div { class: "hero",
                Cover { url: image, class: "hero-art round eager" }
                div { class: "hero-meta",
                    h1 { class: "hero-title", "{artist.name}" }
                    if let Some(count) = albums_count {
                        // The catalogue's count, compilations and all; the
                        // grid below keeps to their own.
                        span { class: "hero-line muted", "{count} releases in the catalogue" }
                    }
                    div { class: "hero-actions",
                        button {
                            class: if followed { "icon-btn liked" } else { "icon-btn" },
                            title: if followed { "unfollow" } else { "follow" },
                            onclick: {
                                let id = artist.id.to_string();
                                move |_| toggle_like("artist", id.clone(), followed, library, status)
                            },
                            {icons::heart(followed)}
                        }
                        AddOrBadge {
                            held,
                            target: Target::Artist(artist.id),
                            title: "analyse every album of theirs and put them on the map",
                            status,
                        }
                        // Only once some of theirs is on the map, which is
                        // all the radio can play.
                        if on_map {
                            button {
                                class: "primary",
                                title: "a radio that keeps to their tracks on the map, from one near the middle of them",
                                disabled: *generator.busy.read(),
                                onclick: {
                                    let (id, name) = (artist.id, artist.name.clone());
                                    move |_| generator.artist_radio(id, name.clone(), None)
                                },
                                "Artist radio"
                            }
                        }
                        if *blocklist.editable.read() {
                            button {
                                class: "danger hero-hide",
                                onclick: {
                                    let (id, name) = (artist.id, artist.name.clone());
                                    move |_| {
                                        blocklist.block.call((id, name.clone()));
                                        library.back();
                                    }
                                },
                                "Hide"
                            }
                        }
                    }
                    if let Some(message) = status() {
                        p { class: "muted", "{message}" }
                    }
                }
            }

            // Folded by default: a biography can run to pages, and the
            // discography under it is what most visits are for.
            if let Some(biography) = biography {
                div { class: if expanded() { "bio open" } else { "bio" },
                    for (i, paragraph) in biography.lines().enumerate() {
                        p { key: "{i}", "{paragraph}" }
                    }
                }
                button {
                    class: "link bio-toggle",
                    onclick: move |_| {
                        let now = expanded();
                        expanded.set(!now);
                    },
                    if expanded() { "less" } else { "more" }
                }
            }

            div { class: "rule" }

            // Theirs already in the space beside the discography: what a set
            // can use today, next to what there is to add.
            div { class: if on_map { "artist-split" } else { "artist-split solo" },
            if on_map {
                TheirsInSpace { key: "{artist.id}", artist_id: artist.id }
            }
            div { class: "artist-wall",
            // The view toggle rides on the first heading, whichever that is.
            if loading || library.error.read().is_some() || sections.is_empty() {
                div { class: "shelf-head",
                    "Albums"
                    span { class: "spacer" }
                    ViewToggle {}
                }
            }

            if loading {
                p { class: "muted", "loading…" }
            } else if let Some(message) = library.error.read().clone() {
                p { class: "muted error", "{message}" }
            } else if sections.is_empty() {
                p { class: "muted", "nothing here" }
            } else {
                for (position, (heading, albums, keys)) in sections.into_iter().enumerate() {
                    div { class: "shelf-head", key: "{heading}",
                        "{heading}"
                        if position == 0 {
                            span { class: "spacer" }
                            ViewToggle {}
                        }
                    }
                    ul { class: if grid { "tiles" } else { "list" },
                        for ((index, album), key) in albums.iter().map(|(index, album)| (*index, album)).zip(keys) {
                            li {
                                key: "{key}",
                                // What a row looked at is kept in place by
                                // when the whole discography comes in.
                                "data-key": "{key}",
                                class: if grid { "tile" } else { "row" },
                                onclick: {
                                    let album = album.clone();
                                    move |_| library.go(View::Album(album.clone()))
                                },
                                "data-menu": MenuTarget::ShelfAlbum(index).tag(),
                                oncontextmenu: move |event: Event<MouseData>| {
                                    event.prevent_default();
                                    open_menu(&mut menu, &event, MenuTarget::ShelfAlbum(index));
                                },
                                Cover {
                                    url: album.image.clone(),
                                    class: if grid { String::new() } else { "thumb".to_string() },
                                }
                                if grid {
                                    {space_mark(reach.read().0.contains(&album.id))}
                                    span { class: "title", "{album.title}" }
                                    span { class: "artist", "{album.year()}" }
                                } else {
                                    span { class: "title", "{album.title}" }
                                    if reach.read().0.contains(&album.id) {
                                        span { class: "in-space-dot", title: "in your space", "•" }
                                    }
                                    if let Some(count) = album.tracks_count {
                                        span { class: "muted", "{count} tracks" }
                                    }
                                    span { class: "muted", "{album.year()}" }
                                }
                                {menu_button(menu, MenuTarget::ShelfAlbum(index))}
                            }
                        }
                    }
                }
                if visible < count {
                    MoreRows { key: "{visible}", rows: window }
                }
            }
            }
            }

            if has_similar {
                ArtistRows { heading: "Similar artists".to_string(), similar: true }
            }
        }
    }
}

/// How a track of theirs stands with this listener.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Yours {
    Liked,
    Played,
    Neither,
}

/// Their tracks among the space's, liked first, then played, then the rest,
/// each group in the order the server sent them.
fn theirs_ranked(
    ids: &[i64],
    liked: &std::collections::HashSet<i64>,
    heard: &std::collections::HashSet<i64>,
) -> Vec<(i64, Yours)> {
    let mut theirs: Vec<(i64, Yours)> = ids
        .iter()
        .map(|&id| {
            let yours = if liked.contains(&id) {
                Yours::Liked
            } else if heard.contains(&id) {
                Yours::Played
            } else {
                Yours::Neither
            };
            (id, yours)
        })
        .collect();
    theirs.sort_by_key(|(_, yours)| *yours);
    theirs
}

/// How many of their space tracks the artist page lists.
const THEIRS_SHOWN: usize = 8;

/// An artist's tracks already in the space, the ones you like or have played
/// first: what a set can use today, beside the discography.
#[component]
fn TheirsInSpace(artist_id: i64) -> Element {
    let library = use_context::<Library>();
    let selection = use_context::<Selection>().0;
    let found = use_resource(move || async move {
        // A server from before this answers nothing, and the list is not
        // shown.
        let rows = backend().space_artist(artist_id).await.unwrap_or_default();
        super::remember(&rows);
        let mine = backend().space_mine().await.unwrap_or_default();
        let liked = mine.liked.into_iter().collect();
        let heard = mine.heard.into_iter().collect();
        let ids: Vec<i64> = rows.iter().map(|row| row.track_id).collect();
        let ranked = theirs_ranked(&ids, &liked, &heard);
        let total = ranked.len();
        let head: Vec<(i64, Yours)> = ranked.into_iter().take(THEIRS_SHOWN).collect();
        let by_id: HashMap<i64, crate::api::TrackMeta> = rows.into_iter().map(|row| (row.track_id, row)).collect();
        let shown: Vec<(crate::api::TrackMeta, Yours)> =
            head.into_iter().filter_map(|(id, yours)| Some((by_id.get(&id)?.clone(), yours))).collect();
        (total, shown)
    });

    let Some((total, shown)) = found.read().clone() else {
        return rsx! {
            section { class: "theirs",
                h3 { class: "shelf-head", "In your space" }
                p { class: "muted", "…" }
            }
        };
    };
    if shown.is_empty() {
        return rsx! {};
    }
    rsx! {
        section { class: "theirs",
            h3 { class: "shelf-head",
                "In your space"
                span { class: "muted", "{total}" }
            }
            p { class: "muted theirs-note", "liked and played first" }
            ol { class: "list theirs-list",
                for (row, yours) in shown {
                    li {
                        key: "{row.track_id}",
                        class: "row",
                        onclick: move |_| super::open_track(library, selection, row.track_id),
                        Cover { url: row.image.clone(), class: "thumb" }
                        span { class: "title", "{row.title}" }
                        span { class: "muted theirs-bpm",
                            {row.bpm.map(|bpm| format!("{bpm:.0} BPM")).unwrap_or_default()}
                        }
                        super::working::AddToWorking { track: row.track_id, title: row.title.clone() }
                        match yours {
                            Yours::Liked => rsx! { span { class: "theirs-mark liked", title: "you like it", {icons::heart(true)} } },
                            Yours::Played => rsx! { span { class: "theirs-mark", title: "you have played it", "played" } },
                            Yours::Neither => rsx! {},
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{by_role, camelot_rank, energy_words, theirs_ranked, Yours};

    #[test]
    fn energy_reads_as_a_word() {
        assert_eq!(energy_words(0.0), "Low");
        assert_eq!(energy_words(0.5), "Medium");
        assert_eq!(energy_words(0.67), "High");
        assert_eq!(energy_words(1.0), "High");
    }

    #[test]
    fn theirs_are_liked_then_played_then_the_rest() {
        let ids = [1, 3, 4, 5];
        let liked = [5].into_iter().collect();
        let heard = [4, 2].into_iter().collect();
        assert_eq!(
            theirs_ranked(&ids, &liked, &heard),
            vec![(5, Yours::Liked), (4, Yours::Played), (1, Yours::Neither), (3, Yours::Neither)]
        );
        assert!(theirs_ranked(&[], &liked, &heard).is_empty());
    }

    #[test]
    fn camelot_keys_sort_by_number_then_letter() {
        assert_eq!(camelot_rank("8A"), Some((8, 'A')));
        assert_eq!(camelot_rank("11b"), Some((11, 'B')));
        assert!(camelot_rank("2A") < camelot_rank("10A"));
        assert_eq!(camelot_rank("C minor"), None);
        assert_eq!(camelot_rank(""), None);
        assert_eq!(camelot_rank("8é"), None);
    }

    #[test]
    /// Qobuz also runs its credits together with " - " between people,
    /// the way Random Access Memories comes: each person is still their
    /// own credit, and a hyphen inside a name is not a split.
    #[test]
    fn credits_split_on_a_spaced_dash_too() {
        let got = by_role("Daft Punk, Performer - Thomas Bangalter, Composer, Producer - Guy-Manuel de Homem-Christo, Composer");
        assert_eq!(
            got,
            vec![
                ("Performer".to_string(), "Daft Punk".to_string()),
                ("Composer".to_string(), "Thomas Bangalter, Guy-Manuel de Homem-Christo".to_string()),
                ("Producer".to_string(), "Thomas Bangalter".to_string()),
            ]
        );
    }

    #[test]
    fn credits_are_grouped_by_role() {
        let got = by_role("Aurora, MainArtist, Vocals; Tom Rowlands, MainArtist, Producer; Mike Marsh, Mastering");
        assert_eq!(
            got,
            vec![
                ("Main artist".to_string(), "Aurora, Tom Rowlands".to_string()),
                ("Vocals".to_string(), "Aurora".to_string()),
                ("Producer".to_string(), "Tom Rowlands".to_string()),
                ("Mastering".to_string(), "Mike Marsh".to_string()),
            ]
        );
    }

    #[test]
    fn roles_with_the_same_people_share_a_line() {
        let got = by_role("Aurora Aksnes, Composer, Lyricist; Tom Rowlands, Composer, Lyricist");
        assert_eq!(got, vec![("Composer, lyricist".to_string(), "Aurora Aksnes, Tom Rowlands".to_string())]);
    }

    #[test]
    fn a_name_without_a_role_is_still_credited() {
        assert_eq!(by_role("Someone"), vec![("Credited".to_string(), "Someone".to_string())]);
        assert!(by_role("").is_empty());
    }
}
