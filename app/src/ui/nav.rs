//! The app's four places, Library, Sets, Live and the Map, by name: down the
//! side on a wide screen, with search, new releases, the set being worked
//! on and settings; along the foot on a phone, where the top bar keeps
//! search and settings.

use super::dj::open_dj;
use super::icons;
use super::library::{Library, View};
use super::player::Player;
use super::working::WorkingCard;
use super::crawler::Crawler;
use super::pipeline::Pipeline;
use super::{MapView, Search};
use crate::api::Scope;
use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Library,
    Discover,
    Sets,
    Live,
    Map,
}

/// Which place the view on screen belongs to. The Set screen is Live, or,
/// with a set open in Prep, part of Sets.
fn place_of(view: &View, map_open: bool, live: bool) -> Option<Place> {
    if map_open {
        return Some(Place::Map);
    }
    match view {
        View::Dj if live => Some(Place::Live),
        View::Dj => Some(Place::Sets),
        View::Sets | View::Mixes | View::SavedMix { .. } => Some(Place::Sets),
        View::Discover | View::Dig { .. } | View::Releases => Some(Place::Discover),
        View::Settings | View::Search { .. } => None,
        _ => Some(Place::Library),
    }
}

/// Go to a place, closing the map unless it is the map.
fn go(place: Place, library: Library, player: Player, map: MapView) {
    match place {
        Place::Map => {
            if !*map.map_open.peek() {
                map.toggle();
            }
        }
        other => {
            map.close();
            match other {
                Place::Library => library.home(),
                Place::Discover => library.go(View::Discover),
                Place::Sets => library.go(View::Sets),
                Place::Live => open_dj(library, player),
                Place::Map => {}
            }
        }
    }
}

/// The places there are to go: Discover only where the server has it.
fn places() -> impl Iterator<Item = (Place, &'static str)> {
    let offered = super::discover::offered();
    PLACES.into_iter().filter(move |(place, _)| offered || *place != Place::Discover)
}

const PLACES: [(Place, &str); 5] = [(Place::Library, "Library"), (Place::Discover, "Discover"), (Place::Sets, "Sets"), (Place::Live, "Live"), (Place::Map, "Map")];

fn icon(place: Place) -> Element {
    match place {
        Place::Library => icons::home(),
        Place::Discover => icons::compass(),
        Place::Sets => icons::record(),
        Place::Live => icons::live(),
        Place::Map => icons::constellation(),
    }
}

/// The sidebar, on a wide screen.
#[component]
pub fn SideNav() -> Element {
    let library = use_context::<Library>();
    let player = use_context::<Player>();
    let map = use_context::<MapView>();
    let search = use_context::<Search>();
    let view = library.view.read().clone();
    let here = place_of(&view, *map.map_open.read(), super::dj::showing_live());
    let playing_set = player.set.read().as_ref().is_some_and(|set| !set.ended);

    rsx! {
        nav { class: "side-nav", "aria-label": "Main",
            div { class: "side-brand", {icons::constellation()} "Stelly" }
            button {
                class: if matches!(view, View::Search { .. }) { "side-search on" } else { "side-search" },
                // Where the others go is where they are: pressed again, the
                // screen stays, and the field is ready to type in.
                onclick: move |_| {
                    map.close();
                    if matches!(&*library.view.peek(), View::Search { .. }) {
                        super::library::focus_search();
                    } else {
                        library.toggle_search(search.text.peek().trim().to_string());
                    }
                },
                {icons::search()}
                "Search"
            }
            for (place, label) in places() {
                button {
                    key: "{label}",
                    class: if here == Some(place) { "side-link on" } else { "side-link" },
                    "aria-current": if here == Some(place) { "page" } else { "false" },
                    onclick: move |_| go(place, library, player, map),
                    {icon(place)}
                    "{label}"
                    if place == Place::Live && playing_set {
                        span { class: "side-live", "playing" }
                    }
                }
            }
            // Discover's now, "just out"; a server without it has them here.
            if !super::discover::offered() {
                button {
                    class: if matches!(view, View::Releases) { "side-link minor on" } else { "side-link minor" },
                    onclick: move |_| {
                        map.close();
                        if !matches!(&*library.view.peek(), View::Releases) {
                            library.toggle_releases();
                        }
                    },
                    {icons::releases()}
                    "New releases"
                }
            }
            // Live has the set that plays; everywhere else, the one being
            // worked on.
            if here != Some(Place::Live) {
                WorkingCard {}
            }
            span { class: "spacer" }
            super::gone::GoneMark {}
            Failures {}
            button {
                class: if matches!(view, View::Settings) { "side-link minor settings on" } else { "side-link minor settings" },
                onclick: move |_| {
                    map.close();
                    if !matches!(&*library.view.peek(), View::Settings) {
                        library.toggle_settings();
                    }
                },
                {icons::settings()}
                "Settings"
            }
        }
    }
}

/// What the server is working on now, in a line each: tracks going into the
/// space, a pipeline step, the crawl, a mix's render; and what failed, marked.
/// Nothing while nothing is.
fn activity_lines(
    starting: Option<String>,
    building: Option<(String, f32)>,
    stage: Option<(String, Option<f64>)>,
    adding: usize,
    crawling: bool,
    render: Option<(bool, Option<String>)>,
    failed: Option<String>,
) -> Vec<(String, bool)> {
    let mut lines = Vec::new();
    if let Some(failed) = failed {
        lines.push((format!("{} failed on the server", capitalised(&failed)), true));
    }
    if let Some(starting) = starting {
        lines.push((format!("Server starting: {starting}"), false));
    }
    if let Some((set, done)) = building {
        lines.push((format!("Building {set} {:.0}%", done * 100.0), false));
    }
    if adding > 0 {
        lines.push((if adding == 1 { "1 going into your space".to_string() } else { format!("{adding} going into your space") }, false));
    }
    if let Some((stage, fraction)) = stage {
        lines.push((
            match fraction {
                Some(f) => format!("{} {:.0}%", capitalised(&stage), f * 100.0),
                None => capitalised(&stage),
            },
            false,
        ));
    }
    if crawling {
        lines.push(("Crawling for new music".to_string(), false));
    }
    match render {
        Some((_, Some(why))) => lines.push((format!("The mix render stopped: {why}"), true)),
        Some((true, None)) => lines.push(("Rendering the mix".to_string(), false)),
        _ => {}
    }
    lines
}

fn capitalised(words: &str) -> String {
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The lines of `activity_lines`, from what the app knows now.
fn use_activity() -> Vec<(String, bool)> {
    let pipeline = use_context::<Pipeline>();
    let crawler = use_context::<Crawler>();
    let player = use_context::<Player>();
    let me = use_context::<super::Me>().0;
    let status = pipeline.status.read();
    let stage = status.running.map(|stage| (stage.label().to_string(), status.progress.as_ref().map(|p| p.fraction())));
    let adding = status.adding.len();
    let render = player.render.read().as_ref().map(|seen| (seen.behind, seen.failed.clone()));
    let building = super::prep::BUILDING.read().clone();
    let starting = status.starting.clone();
    // Only who can run it again is told.
    let runs = me.read().as_ref().is_none_or(|device| device.scope == Scope::Admin);
    let failed = status.failed.filter(|_| runs).map(|stage| stage.label().to_string());
    activity_lines(starting, building, stage, adding, crawler.running(), render, failed)
}

#[component]
fn Lines(lines: Vec<(String, bool)>) -> Element {
    rsx! {
        for (line, failed) in lines {
            div { key: "{line}", class: if failed { "activity-line failed" } else { "activity-line" },
                span { class: "activity-dot" }
                span { "{line}" }
            }
        }
    }
}

/// What the server is doing, in settings, where its work is said.
#[component]
pub fn ServerWork() -> Element {
    let lines = use_activity();
    rsx! {
        section { class: "panel setting", role: "status",
            h2 { "The server now" }
            if lines.is_empty() {
                p { class: "muted", "Nothing is running." }
            } else {
                div { class: "activity-lines", Lines { lines } }
            }
        }
    }
}

/// In the sidebar, above settings: what failed, which is all of the server's
/// work that is said outside the settings.
#[component]
fn Failures() -> Element {
    let failed: Vec<(String, bool)> = use_activity().into_iter().filter(|(_, failed)| *failed).collect();
    if failed.is_empty() {
        return rsx! {};
    }
    rsx! {
        section { class: "activity", "aria-label": "Failed", role: "status", Lines { lines: failed } }
    }
}

/// On a phone, in the top bar: that something failed, opening what.
#[component]
pub fn FailuresButton() -> Element {
    let failed: Vec<(String, bool)> = use_activity().into_iter().filter(|(_, failed)| *failed).collect();
    let mut open = use_signal(|| false);
    if failed.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "activity-picker phone-only",
            button {
                class: "activity-btn failed",
                onclick: move |_| open.set(!open()),
                span { class: "activity-dot" }
                "{failed.len()} failed"
            }
            if open() {
                div { class: "menu-backdrop", onclick: move |_| open.set(false) }
                div { class: "context-menu activity-menu", Lines { lines: failed } }
            }
        }
    }
}

/// The tab bar, on a phone.
#[component]
pub fn TabBar() -> Element {
    let library = use_context::<Library>();
    let player = use_context::<Player>();
    let map = use_context::<MapView>();
    let view = library.view.read().clone();
    let here = place_of(&view, *map.map_open.read(), super::dj::showing_live());

    rsx! {
        nav { class: "tab-bar", "aria-label": "Main",
            for (place, label) in places() {
                button {
                    key: "{label}",
                    class: if here == Some(place) { "tab on" } else { "tab" },
                    "aria-current": if here == Some(place) { "page" } else { "false" },
                    onclick: move |_| go(place, library, player, map),
                    {icon(place)}
                    span { "{label}" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{activity_lines, place_of, Place};

    #[test]
    fn activity_says_each_thing_going_once() {
        assert!(activity_lines(None, None, None, 0, false, None, None).is_empty());
        let lines = activity_lines(
            Some("reading the mix library".into()),
            Some(("Saturday".into(), 0.5)),
            Some(("analyse".into(), Some(0.42))),
            2,
            true,
            Some((true, None)),
            None,
        );
        let words: Vec<&str> = lines.iter().map(|(line, _)| line.as_str()).collect();
        assert_eq!(words, ["Server starting: reading the mix library", "Building Saturday 50%", "2 going into your space", "Analyse 42%", "Crawling for new music", "Rendering the mix"]);
        let failed = activity_lines(None, None, None, 0, false, Some((false, Some("no audio".into()))), Some("layout".into()));
        assert_eq!(failed, vec![("Layout failed on the server".to_string(), true), ("The mix render stopped: no audio".to_string(), true)]);
    }
    use crate::ui::library::View;

    #[test]
    fn each_view_lights_its_place() {
        for view in [View::Discover, View::Dig { source: crate::api::Source::New }, View::Releases] {
            assert!(place_of(&view, false, false) == Some(Place::Discover));
        }
        assert!(place_of(&View::Dj, false, true) == Some(Place::Live));
        assert!(place_of(&View::Dj, false, false) == Some(Place::Sets), "Prep is part of Sets");
        assert!(place_of(&View::Sets, false, true) == Some(Place::Sets));
        assert!(place_of(&View::Settings, false, true).is_none());
        assert!(place_of(&View::Dj, true, true) == Some(Place::Map), "the map is over whatever is under it");
    }
}
