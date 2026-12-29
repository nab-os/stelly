//! Discover: one list of what to put on, and one choice of how to hear it,
//! whole tracks or the best 30 seconds of each.
//! What it shows is the server's to choose, for this person; see its
//! `discover`. Last time's page stands in while the new one comes.

use super::player::{toggle, Player};
use super::station::{self, Start};
use super::working::WorkingSet;
use super::{icons, prefs, Library, View, Weights};
use crate::api::{Discover, Recipe, Source, SourceNow, TrackMeta};
use crate::backend::{backend, is_no_route};
use crate::session::{GroupKind, Kind, What};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use stelly_core::styles::Style;

/// The page as last read; an error only while there is none.
static PAGE: GlobalSignal<Option<Discover>> = Signal::global(|| None);
/// Whether the server has Discover. Taken to, until it says otherwise.
static OFFERED: GlobalSignal<bool> = Signal::global(|| true);

pub fn offered() -> bool {
    OFFERED()
}

/// Which reading of the page is the last asked for.
static ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Another person's, or another server's, from now on.
pub fn forget() {
    ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    *PAGE.write() = None;
    *OFFERED.write() = true;
}

/// Read the page again. `playing` is what plays, for "near what plays".
async fn read(playing: Option<i64>) -> Result<(), String> {
    use std::sync::atomic::Ordering::Relaxed;
    let mine = ASKED.fetch_add(1, Relaxed) + 1;
    let ahead = document::eval("return -new Date().getTimezoneOffset();").join::<i64>().await.unwrap_or_default();
    let page = backend().discover(playing, ahead).await;
    if ASKED.load(Relaxed) != mine {
        return Ok(());
    }
    match page {
        Ok(page) => {
            *OFFERED.write() = true;
            *PAGE.write() = Some(page);
            Ok(())
        }
        Err(err) if is_no_route(&err) => {
            *OFFERED.write() = false;
            Ok(())
        }
        Err(err) => Err(super::generate::failure(&err)),
    }
}

/// Reads the page once as the app starts: whether to show the place at all,
/// and so that it opens on something.
#[component]
pub fn DiscoverKeeper() -> Element {
    let player = use_context::<Player>();
    let me = player.me;
    use_effect(move || {
        if me.read().is_some() && PAGE.peek().is_none() {
            spawn_forever(async move {
                let _ = read(None).await;
            });
        }
    });
    rsx! {}
}

/// One line of the list: what a tap puts on, and what it says of it.
#[derive(Clone, Debug, PartialEq)]
struct Offer {
    start: Start,
    /// Under its name.
    why: String,
    /// It has nothing to give now, and why.
    empty: Option<&'static str>,
    /// One made from words, by the number it is removed by.
    made: Option<i64>,
}

/// `words` with a capital.
fn titled(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// What a station with no style and no words, of only what they never heard,
/// is: `Source::New` by another name.
fn is_all_new(recipe: &Recipe) -> bool {
    matches!(recipe, Recipe::Station { styles, phrase: None, new, .. } if styles.is_empty() && *new >= 1.0)
}

/// The list: Discover's sources, the set being worked on, then the stations.
/// `best` as they are to be heard, `playing` the track that plays by id and
/// title, `set` the one worked on. A server older than digs has only its
/// stations.
fn offers(page: &Discover, best: bool, digs: bool, playing: Option<(i64, &str)>, set: Option<(i64, &str)>) -> Vec<Offer> {
    let title = |id: i64| playing.filter(|(playing, _)| *playing == id).map(|(_, title)| title.to_string());
    let of = |source: &Source, name: &str| {
        let recipe = match source {
            // Heard whole, it is that track's radio.
            Source::Near { track } if !best => Recipe::Radio { seed: *track },
            _ => Recipe::Source { source: source.clone(), name: name.to_string() },
        };
        let without = if let Source::Near { track } = source { vec![*track] } else { Vec::new() };
        Start { name: recipe.name(title), recipe, best, without }
    };
    let mut offers = Vec::new();
    // Its place is kept while nothing plays, so that no line moves as
    // something does.
    let near = page.sources.iter().any(|now| matches!(now.source, Source::Near { .. }));
    let nothing = SourceNow { source: Source::Near { track: 0 }, first: None };
    for now in page.sources.iter().chain((!near && !page.sources.is_empty()).then_some(&nothing)).filter(|_| digs) {
        let why = match &now.source {
            Source::New => "Nothing you have heard".to_string(),
            Source::Out => "This month, by artists you like".to_string(),
            Source::Forgotten => "Not played for a month or more".to_string(),
            Source::Near { .. } => "What sounds like the track playing".to_string(),
            _ => String::new(),
        };
        let empty = now.first.is_none().then(|| used_up(&now.source));
        let start = match &now.source {
            Source::Near { track: 0 } => Start { name: "Near what plays".into(), ..of(&now.source, "") },
            source => of(source, ""),
        };
        offers.push(Offer { start, why, empty, made: None });
    }
    if let Some((id, name)) = set.filter(|_| digs) {
        let why = "Each mixes with one of its tracks".to_string();
        offers.push(Offer { start: of(&Source::Set { set: id }, name), why, empty: None, made: None });
    }
    for station in page.stations.iter().filter(|station| !(digs && is_all_new(&station.recipe))) {
        // Dug, it is not a radio.
        let name = if best { station.name.clone() } else { station.recipe.name(|_| None) };
        let start = Start { name, recipe: station.recipe.clone(), best, without: Vec::new() };
        offers.push(Offer { start, why: titled(&station.why), empty: None, made: station.made });
    }
    offers
}

/// What is said once a source has nothing left.
pub fn used_up(source: &Source) -> &'static str {
    match source {
        Source::New => "You have been through everything new for now. There is more tomorrow.",
        Source::Out => "Nothing else has come out this month by the artists you like.",
        Source::Forgotten => "You have been through all of them for now.",
        Source::Set { .. } => "Nothing else mixes with the set for now.",
        Source::Near { track: 0 } => "Play something, and what sounds like it is here.",
        _ => "That is all there is here for now.",
    }
}

/// Whether what plays, `what` found by `recipe`, is `start`: a station made
/// from words may be called as another is.
fn plays(what: Option<&What>, recipe: Option<&Recipe>, start: &Start) -> bool {
    let kind = if start.best { Kind::Dig } else { Kind::Radio };
    let station = |recipe: &Recipe| matches!(recipe, Recipe::Station { .. });
    let same = recipe.is_none_or(|recipe| recipe.same_station(&start.recipe) || (!station(recipe) && !station(&start.recipe)));
    same && what.is_some_and(|what| what.kind == kind && what.name == start.name)
}

#[component]
pub fn DiscoverScreen() -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let working = use_context::<WorkingSet>();
    let mut failed = use_signal(|| None::<String>);
    let mut best = use_signal(|| prefs::Prefs::load().best_parts);
    // Bumped to read the page again, once a station is made or removed.
    let mut again = use_signal(|| 0u32);
    // Read again as another track plays: "near what plays" is about it.
    let playing = use_memo(move || {
        let index = *player.index.read();
        player.queue.read().get(index).map(|track| (track.id, track.title.clone()))
    });
    use_effect(move || {
        let _ = again();
        let playing = playing().map(|(id, _)| id);
        spawn(async move { failed.set(read(playing).await.err()) });
    });

    let Some(page) = PAGE() else {
        return rsx! {
            div { class: "discover",
                if let Some(message) = failed() { p { class: "error", "{message}" } } else { p { class: "muted", "Looking through your library…" } }
            }
        };
    };
    if !page.ready {
        let done = page.analysed;
        let all = done + page.to_analyse;
        return rsx! {
            div { class: "discover",
                h2 { "Stelly is still listening to your library" }
                p { class: "muted",
                    if all > 0 { "{done} of {all} tracks so far. Discover opens once their space is built, in Settings, Pipeline." } else { "Like some music, then crawl and analyse it in Settings, Pipeline." }
                }
            }
        };
    }
    let digs = *player.digs.read();
    let parts = best() && digs;
    let set = working.id.read().and(working.summary.read().as_ref().map(|set| (set.id, set.name.clone())));
    let now = playing();
    let offers = offers(&page, parts, digs, now.as_ref().map(|(id, title)| (*id, title.as_str())), set.as_ref().map(|(id, name)| (*id, name.as_str())));
    let mut choose = move |parts: bool| {
        best.set(parts);
        prefs::update(|prefs| prefs.best_parts = parts);
    };
    rsx! {
        div { class: "discover",
            if let Some(message) = failed() {
                p { class: "error", "{message}" }
            }
            if digs {
                div { class: "discover-choice", role: "group", "aria-label": "How to hear them",
                    button { class: if parts { "" } else { "on" }, "aria-pressed": "{!parts}", onclick: move |_| choose(false), "Whole tracks" }
                    button { class: if parts { "on" } else { "" }, "aria-pressed": "{parts}", onclick: move |_| choose(true), "Best 30 seconds" }
                }
                p { class: "muted discover-says",
                    if parts { "The best 30 seconds of each, to dig fast. Your music waits, with a way back to it." } else { "One track after the other, for as long as you like." }
                }
            }
            if page.fresh {
                Fresh { styles: page.styles.clone(), parts }
            }
            ul { class: "offers",
                for offer in offers {
                    OfferRow { key: "{offer.start.name} {offer.made:?}", offer, again: move |_| again += 1 }
                }
                if !page.fresh {
                    li { class: "offer",
                        button { class: "offer-play", onclick: move |_| library.go(View::Releases),
                            span { class: "offer-text",
                                span { class: "offer-name", "New releases" }
                                span { class: "muted", "The albums out lately, to look through" }
                            }
                            span { class: "offer-go to", {icons::chevron()} }
                        }
                    }
                }
            }
            Words { parts, again: move |_| again += 1 }
        }
    }
}

/// A line of the list. Pressed, it plays; the one that plays pauses, and
/// plays on.
#[component]
fn OfferRow(offer: Offer, again: EventHandler<()>) -> Element {
    let player = use_context::<Player>();
    let weights = use_context::<Weights>();
    let Offer { start, why, empty, made } = offer;
    let name = start.name.clone();
    let recipe = player.queue.read().get(*player.index.read()).and_then(|track| {
        player.groups.read().iter().find(|group| group.tracks.contains(&track.id)).and_then(|group| match &group.kind {
            GroupKind::Generated { recipe } => Some(recipe.clone()),
            _ => None,
        })
    });
    let on = plays(player.what.read().as_ref(), recipe.as_ref(), &start) && player.set.read().is_none();
    let sounds = on && *player.playing.read();
    let coming = station::starting().as_ref() == Some(&start);
    if let Some(empty) = empty.filter(|_| !on) {
        return rsx! {
            li { class: "offer empty",
                div { class: "offer-text",
                    span { class: "offer-name", "{name}" }
                    span { class: "muted", "{empty}" }
                }
            }
        };
    }
    rsx! {
        li { class: if on { "offer on" } else { "offer" },
            button {
                class: "offer-play",
                "aria-label": if sounds { "Pause {name}" } else { "Play {name}" },
                "aria-current": on.then_some("true"),
                onclick: move |_| {
                    if on {
                        toggle(player);
                    } else if !coming {
                        station::start(player, weights, start.clone());
                    }
                },
                span { class: "offer-text",
                    span { class: "offer-name", "{name}" }
                    span { class: "muted",
                        if coming { "Finding its tracks…" } else if sounds { "Playing" } else if on { "Paused" } else { "{why}" }
                    }
                }
                span { class: "offer-go", if sounds { {icons::pause()} } else { {icons::play()} } }
            }
            if let Some(id) = made {
                button {
                    class: "icon-btn",
                    "aria-label": "Take {name} off the list",
                    onclick: move |_| {
                        spawn(async move {
                            match backend().drop_station(id).await {
                                Ok(()) => again.call(()),
                                Err(err) => super::place::say(player, super::generate::failure(&err)),
                            }
                        });
                    },
                    {icons::close()}
                }
            }
        }
    }
}

/// A line of one's own words, played as it is made, and kept on the list.
#[component]
fn Words(parts: bool, again: EventHandler<()>) -> Element {
    let player = use_context::<Player>();
    let weights = use_context::<Weights>();
    let mut words = use_signal(String::new);
    let mut making = use_signal(|| false);
    let mut failed = use_signal(|| None::<String>);
    let make = move |event: Event<FormData>| {
        event.prevent_default();
        let phrase = words.peek().trim().to_string();
        if phrase.is_empty() || *making.peek() {
            return;
        }
        making.set(true);
        failed.set(None);
        spawn(async move {
            match backend().make_station(&phrase).await {
                Ok(()) => {
                    words.set(String::new());
                    again.call(());
                    let name = titled(&phrase);
                    let recipe = Recipe::Station { name: name.clone(), styles: vec![], phrase: Some(phrase.clone()), new: 0.5, energy: 0.0, seed: None, skip: 0 };
                    let name = if parts { name } else { recipe.name(|_| None) };
                    station::start(player, weights, Start { name, recipe, best: parts, without: vec![] });
                }
                Err(err) => failed.set(Some(super::generate::failure(&err))),
            }
            making.set(false);
        });
    };
    rsx! {
        form { class: "station-words", onsubmit: make,
            input {
                r#type: "text",
                maxlength: 80,
                "aria-label": "What to hear, in words",
                placeholder: "in words, like “rainy Sunday jazz”",
                value: "{words}",
                oninput: move |event| words.set(event.value()),
            }
            button { r#type: "submit", disabled: making() || words.read().trim().is_empty(), if making() { "Finding it…" } else { "Play it" } }
        }
        if let Some(message) = failed() { p { class: "error", role: "alert", "{message}" } }
    }
}

/// The first time: nothing known yet but what they say they play.
#[component]
fn Fresh(styles: Vec<Style>, parts: bool) -> Element {
    let player = use_context::<Player>();
    let weights = use_context::<Weights>();
    let mut styles = use_signal(|| styles);
    let source = Source::Styles { styles: styles.read().clone() };
    let name = source.name("", |_| None);
    rsx! {
        section { class: "fresh",
            h2 { "What do you play?" }
            p { class: "muted", "Stelly knows nothing of you yet. Pick a style or two and listen: every like teaches it." }
            div { class: "fresh-styles",
                for style in Style::ALL {
                    {
                        let on = styles.read().contains(&style);
                        rsx! {
                            button {
                                key: "{style.label()}",
                                class: if on { "chip active" } else { "chip" },
                                aria_pressed: on,
                                onclick: move |_| {
                                    let mut styles = styles.write();
                                    if on { styles.retain(|each| *each != style) } else { styles.push(style) }
                                },
                                "{style.label()}"
                            }
                        }
                    }
                }
            }
            button {
                class: "primary",
                disabled: styles.read().is_empty(),
                onclick: {
                    let name = name.clone();
                    move |_| {
                        let picked = styles.peek().clone();
                        let recipe = Recipe::Source { source: Source::Styles { styles: picked.clone() }, name: String::new() };
                        station::start(player, weights, Start { name: name.clone(), recipe, best: parts, without: vec![] });
                        spawn_forever(async move {
                            let _ = backend().pick_styles(&picked).await;
                        });
                    }
                },
                if styles.read().is_empty() { "Pick a style first" } else { {icons::play()} "Play {name}" }
            }
        }
    }
}

/// What one said is not for them, in the settings, each with a way back.
#[component]
pub fn NotForMe() -> Element {
    let mut refused = use_signal(Vec::<TrackMeta>::new);
    let mut open = use_signal(|| false);
    use_future(move || async move {
        if let Ok(found) = backend().dig_never().await {
            refused.set(found);
        }
    });
    if refused.read().is_empty() {
        return rsx! {};
    }
    rsx! {
        section { class: "panel setting",
            h2 {
                "Not for me"
                span { class: "muted", "{refused.read().len()}" }
                span { class: "spacer" }
                button { class: "chip", onclick: move |_| open.toggle(), if open() { "hide list" } else { "show" } }
            }
            p { class: "muted", "Tracks you turned down in Dig. Stelly never picks them for you; you can still find and play them." }
            if open() {
                ul { class: "list hidden-artists",
                    for track in refused() {
                        li { key: "{track.track_id}", class: "row",
                            span { class: "title", "{track.title}" }
                            span { class: "muted", "{track.artist}" }
                            button {
                                onclick: move |_| {
                                    let id = track.track_id;
                                    spawn(async move {
                                        if backend().dig_answer(id, None).await.is_ok() {
                                            refused.write().retain(|track| track.track_id != id);
                                        }
                                    });
                                },
                                "Suggest again"
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Station, Suggestion, Why};

    fn now(source: Source, full: bool) -> SourceNow {
        let first = full.then(|| Suggestion {
            track: TrackMeta::default(),
            why: Why::Sounds,
            from: 0.0,
            until: 30.0,
            seconds: None,
            bpm: None,
            camelot: None,
            drop: false,
            near: vec![],
            around: vec![],
        });
        SourceNow { source, first }
    }

    fn station(name: &str, styles: Vec<Style>, new: f32) -> Station {
        let recipe = Recipe::Station { name: name.into(), styles, phrase: None, new, energy: 0.0, seed: None, skip: 0 };
        Station { name: name.into(), why: String::new(), recipe, marks: vec![], made: None }
    }

    #[test]
    fn it_is_one_list_each_line_called_what_the_player_will_call_it() {
        let page = Discover {
            sources: vec![now(Source::New, true), now(Source::Out, false), now(Source::Near { track: 4 }, true)],
            stations: vec![station("Techno", vec![Style::Techno], 0.5), station("Somewhere new", vec![], 1.0)],
            ..Discover::default()
        };
        let names = |best, digs| offers(&page, best, digs, Some((4, "Lone")), Some((9, "Friday"))).into_iter().map(|offer| offer.start.name).collect::<Vec<_>>();
        assert_eq!(names(true, true), ["New to you", "Just out", "Near Lone", "For Friday", "Techno"]);
        assert_eq!(names(false, true), ["New to you", "Just out", "Lone radio", "For Friday", "Techno radio"]);
        assert_eq!(names(false, false), ["Techno radio", "Somewhere new radio"], "a server from before digs");
        let quiet = Discover { sources: vec![now(Source::New, true)], ..Discover::default() };
        let waits = super::offers(&quiet, true, true, None, None).pop().unwrap();
        assert_eq!((waits.start.name.as_str(), waits.empty.is_some()), ("Near what plays", true), "in its place");
        let offers = offers(&page, true, true, Some((4, "Lone")), None);
        assert_eq!((offers[0].empty, offers[1].empty.is_some()), (None, true));
        assert!(plays(Some(&What::new(Kind::Dig, "Near Lone")), None, &offers[2].start) && !plays(Some(&What::new(Kind::Radio, "Near Lone")), None, &offers[2].start));
        // Two of one name, a style and the word for it: only the one playing.
        let style = Start { name: "Techno".into(), recipe: station("Techno", vec![Style::Techno], 0.5).recipe, best: true, without: vec![] };
        let word = Start { recipe: Recipe::Station { name: "Techno".into(), styles: vec![], phrase: Some("techno".into()), new: 0.5, energy: 0.0, seed: Some(4), skip: 0 }, ..style.clone() };
        let what = What::new(Kind::Dig, "Techno");
        assert_eq!([&style, &word].map(|start| plays(Some(&what), Some(&word.recipe), start)), [false, true]);
    }
}
