//! The app's four places, Library, Sets, Live and the Map, by name: down the
//! side on a wide screen, with search, new releases, the set being worked
//! on and settings; along the foot on a phone, where the top bar keeps
//! search and settings.

use super::dj::open_dj;
use super::icons;
use super::library::{Library, View};
use super::player::Player;
use super::working::WorkingCard;
use super::{MapView, Search};
use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Library,
    Sets,
    Live,
    Map,
}

/// Which place the view on screen belongs to.
fn place_of(view: &View, map_open: bool) -> Option<Place> {
    if map_open {
        return Some(Place::Map);
    }
    match view {
        View::Dj => Some(Place::Live),
        View::Sets | View::Mixes | View::SavedMix { .. } => Some(Place::Sets),
        View::Settings | View::Releases | View::Search { .. } => None,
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
                Place::Sets => library.go(View::Sets),
                Place::Live => open_dj(library, player),
                Place::Map => {}
            }
        }
    }
}

const PLACES: [(Place, &str); 4] = [(Place::Library, "Library"), (Place::Sets, "Sets"), (Place::Live, "Live"), (Place::Map, "Map")];

fn icon(place: Place) -> Element {
    match place {
        Place::Library => icons::home(),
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
    let here = place_of(&view, *map.map_open.read());
    let playing_set = player.set.read().as_ref().is_some_and(|set| !set.ended);

    rsx! {
        nav { class: "side-nav", "aria-label": "Main",
            div { class: "side-brand", {icons::constellation()} "Stelly" }
            button {
                class: if matches!(view, View::Search { .. }) { "side-search on" } else { "side-search" },
                onclick: move |_| {
                    map.close();
                    library.toggle_search(search.text.peek().trim().to_string());
                },
                {icons::search()}
                "Search"
            }
            for (place, label) in PLACES {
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
            button {
                class: if matches!(view, View::Releases) { "side-link minor on" } else { "side-link minor" },
                onclick: move |_| {
                    map.close();
                    library.toggle_releases();
                },
                {icons::releases()}
                "New releases"
            }
            // Live has the set that plays; everywhere else, the one being
            // worked on.
            if here != Some(Place::Live) {
                WorkingCard {}
            }
            span { class: "spacer" }
            button {
                class: if matches!(view, View::Settings) { "side-link minor on" } else { "side-link minor" },
                onclick: move |_| {
                    map.close();
                    library.toggle_settings();
                },
                {icons::settings()}
                "Settings"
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
    let here = place_of(&view, *map.map_open.read());

    rsx! {
        nav { class: "tab-bar", "aria-label": "Main",
            for (place, label) in PLACES {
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
    use super::{place_of, Place};
    use crate::ui::library::View;

    #[test]
    fn each_view_lights_its_place() {
        assert!(place_of(&View::Dj, false) == Some(Place::Live));
        assert!(place_of(&View::Sets, false) == Some(Place::Sets));
        assert!(place_of(&View::Settings, false).is_none());
        assert!(place_of(&View::Dj, true) == Some(Place::Map), "the map is over whatever is under it");
    }
}
