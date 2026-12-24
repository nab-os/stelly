//! Discover: something to put on, and what one never heard to dig through.
//! What it shows is the server's to choose, for this person; see its
//! `discover`. Last time's page stands in while the new one comes.

use super::dig::{may_dig, source_name, used_up};
use super::player::Player;
use super::station::{StationTile, Tuner};
use super::{icons, Cover, Library, View};
use super::working::{AddToWorking, WorkingSet};
use crate::api::{DigRequest, Discover, Source, Station, TrackMeta};
use crate::session::GroupKind;
use crate::backend::{backend, is_no_route};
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

/// The place a source opens on, in the order shown; the one picked if it is
/// still there, else the first with anything in it.
fn opens_on(page: &Discover, picked: Option<&Source>) -> Option<usize> {
    let same = |a: &Source, b: &Source| std::mem::discriminant(a) == std::mem::discriminant(b);
    picked
        .and_then(|picked| page.sources.iter().position(|now| same(&now.source, picked)))
        .or_else(|| page.sources.iter().position(|now| now.first.is_some()))
        .or((!page.sources.is_empty()).then_some(0))
}

#[component]
pub fn DiscoverScreen() -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let mut failed = use_signal(|| None::<String>);
    let mut picked = use_signal(|| None::<Source>);
    // Bumped to read the page again, once a station is made or removed.
    let mut again = use_signal(|| 0u32);
    // Read again as another track plays: "near what plays" is about it.
    let playing = use_memo(move || {
        let index = *player.index.read();
        player.queue.read().get(index).map(|track| track.id).filter(|_| *player.playing.read())
    });
    use_effect(move || {
        let _ = again();
        let playing = playing();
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
    if page.fresh {
        return rsx! { Fresh { page, again: move |_| again += 1 } };
    }

    let here = may_dig(player.room.read().as_ref(), player.me.read().unwrap_or_default());
    let on = opens_on(&page, picked.read().as_ref());
    rsx! {
        div { class: "discover",
            Stations { stations: page.stations.clone(), again: move |_| again += 1 }
            section {
                h3 { "Dig" }
                p { class: "muted", "The best 30 seconds of each, one after the other" }
                if let Some(message) = failed() {
                    p { class: "error", "{message}" }
                }
                div { class: "dig-sources",
                    for (i, now) in page.sources.iter().enumerate() {
                        button {
                            key: "{i}",
                            class: if on == Some(i) { "chip active" } else { "chip" },
                            aria_pressed: on == Some(i),
                            onclick: {
                                let source = now.source.clone();
                                move |_| picked.set(Some(source.clone()))
                            },
                            "{source_name(&now.source)}"
                        }
                    }
                }
                if let Some(now) = on.and_then(|on| page.sources.get(on)).cloned() {
                    div { class: "dig-card",
                        if let Some(first) = now.first.clone() {
                            div { class: "dig-card-top",
                                Cover { key: "{first.track.track_id}", url: first.track.image.clone(), class: "dig-card-cover eager" }
                                div { class: "dig-text",
                                    span { class: "dig-card-title", "{first.track.title}" }
                                    span { class: "muted", "{first.track.artist}" }
                                }
                            }
                            p { class: "muted", "{first.words()}" }
                            if here {
                                button {
                                    class: "primary",
                                    onclick: {
                                        let source = now.source.clone();
                                        move |_| library.go(View::Dig { source: source.clone() })
                                    },
                                    {icons::play()}
                                    "Start digging"
                                }
                            } else {
                                p { "This device is a room's speaker: dig on another one." }
                            }
                        } else {
                            p { "{used_up(&now.source)}" }
                        }
                        if now.source == Source::Out {
                            button { class: "link", onclick: move |_| library.go(View::Releases), "See all the new releases" }
                        }
                    }
                }
            }
            ForSet { here }
        }
    }
}

/// What to put on: a few, and all of them once asked for, with a field to
/// make one from words. The one playing has its sliders under them.
#[component]
fn Stations(stations: Vec<Station>, again: EventHandler<()>) -> Element {
    let player = use_context::<Player>();
    let mut all = use_signal(|| false);
    let mut words = use_signal(String::new);
    let mut making = use_signal(|| false);
    let mut failed = use_signal(|| None::<String>);
    // The station the track playing is of.
    let on = use_memo(move || {
        let index = *player.index.read();
        let id = player.queue.read().get(index).map(|track| track.id)?;
        player.groups.read().iter().find(|group| group.tracks.contains(&id)).and_then(|group| match &group.kind {
            GroupKind::Generated { recipe } if recipe.same_station(recipe) => Some((group.id, recipe.clone())),
            _ => None,
        })
    });
    let playing = on();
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
                }
                Err(err) => failed.set(Some(super::generate::failure(&err))),
            }
            making.set(false);
        });
    };
    rsx! {
        section { class: if all() { "put-on all" } else { "put-on" },
            div { class: "put-on-head",
                h3 { "Put something on" }
                button { class: "link", aria_expanded: all(), onclick: move |_| all.toggle(), if all() { "Fewer" } else { "All stations" } }
            }
            p { class: "muted", "One tap, and it plays until you stop it" }
            if all() {
                form { class: "station-words", onsubmit: make,
                    input {
                        r#type: "text",
                        maxlength: 80,
                        "aria-label": "words for a new station",
                        placeholder: "a station from words, like “rainy Sunday jazz”",
                        value: "{words}",
                        oninput: move |event| words.set(event.value()),
                    }
                    button { r#type: "submit", disabled: making() || words.read().trim().is_empty(), if making() { "Making…" } else { "Make it" } }
                }
                if let Some(message) = failed() { p { class: "error", role: "alert", "{message}" } }
            }
            div { class: "stations",
                for (place, station) in stations.into_iter().enumerate() {
                    {
                        let tuned = playing.clone().filter(|(_, recipe)| recipe.same_station(&station.recipe));
                        rsx! {
                            StationTile { key: "{station.made:?} {station.name}", place, on: tuned.is_some(), removable: all(), station, again }
                            // Right under it, whatever else is in its row.
                            if let Some((group, recipe)) = tuned {
                                Tuner { group, recipe }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// How many tracks for the set are shown.
const FOR_SET: usize = 6;

/// What would go in the set being worked on, each with the track of it that
/// it mixes with. One added stays, said to be in, until the page is read
/// again.
#[component]
fn ForSet(here: bool) -> Element {
    let library = use_context::<Library>();
    let working = use_context::<WorkingSet>();
    let found = use_resource(move || async move {
        let set = (*working.id.read())?;
        let asked = DigRequest { source: Source::Set { set }, count: FOR_SET, before: Vec::new() };
        Some((set, backend().dig(&asked).await.map_err(|err| super::generate::failure(&err))))
    });
    let Some(set) = *working.id.read() else {
        return rsx! {
            section {
                h3 { "For your set" }
                p { class: "muted", "Work on a set to get tracks that mix with it." }
                button { class: "for-set-pick", onclick: move |_| library.go(View::Sets), "Pick a set" }
            }
        };
    };
    let name = working.summary.read().as_ref().map(|set| set.name.clone());
    let empty = working.holds.read().is_empty();
    rsx! {
        section {
            h3 { match name { Some(name) => format!("For the set “{name}”"), None => "For your set".to_string() } }
            p { class: "muted", "Of its styles, and each mixes with one of its tracks" }
            match found.read().as_ref().and_then(|found| found.as_ref()).filter(|(of, _)| *of == set) {
                None => rsx! { p { class: "muted", "Looking for what mixes…" } },
                Some((_, Err(message))) => rsx! { p { class: "error", "{message}" } },
                Some((_, Ok(tracks))) if tracks.is_empty() => rsx! {
                    p { if empty { "Put a first track in it, and what mixes with it shows here." } else { "Nothing else mixes with it for now." } }
                },
                Some((_, Ok(tracks))) => rsx! {
                    ul { class: "for-set",
                        for each in tracks.clone() {
                            li { key: "{each.track.track_id}",
                                Cover { url: each.track.image.clone(), class: "for-set-cover" }
                                div { class: "for-set-text",
                                    span { class: "for-set-title ellipsis", "{each.track.title}" }
                                    span { class: "muted ellipsis", "{each.track.artist}" }
                                    span { "{each.words()}" }
                                }
                                AddToWorking { track: each.track.track_id, title: each.track.title.clone() }
                            }
                        }
                    }
                    if here {
                        button { class: "for-set-pick", onclick: move |_| library.go(View::Dig { source: Source::Set { set } }),
                            {icons::play()}
                            "Hear them"
                        }
                    }
                },
            }
        }
    }
}

/// The first time: nothing known yet but what they say they play.
#[component]
fn Fresh(page: Discover, again: EventHandler<()>) -> Element {
    let library = use_context::<Library>();
    let mut styles = use_signal(|| page.styles.clone());
    let named = styles.read().iter().map(|style| style.label()).collect::<Vec<_>>();
    let label = match named.split_last() {
        None => "Pick a style first".to_string(),
        Some((one, [])) => format!("Dig {one}"),
        Some((last, before)) => format!("Dig {} and {last}", before.join(", ")),
    };
    rsx! {
        div { class: "discover fresh",
            section {
                h2 { "What do you play?" }
                p { class: "muted", "Stelly knows nothing of you yet. Pick a style or two and start digging: every like teaches it." }
                div { class: "dig-sources wrap",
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
                    onclick: move |_| {
                        let picked = styles.peek().clone();
                        library.go(View::Dig { source: Source::Styles { styles: picked.clone() } });
                        spawn_forever(async move {
                            let _ = backend().pick_styles(&picked).await;
                        });
                    },
                    if !styles.read().is_empty() { {icons::play()} }
                    "{label}"
                }
            }
            if !page.stations.is_empty() {
                Stations { stations: page.stations.clone(), again }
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
    use crate::api::{SourceNow, Suggestion, Why};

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

    #[test]
    fn it_opens_on_the_source_picked_or_the_first_with_anything() {
        let page = Discover { sources: vec![now(Source::New, false), now(Source::Out, true), now(Source::Near { track: 4 }, true)], ..Discover::default() };
        assert_eq!(opens_on(&page, None), Some(1));
        assert_eq!(opens_on(&page, Some(&Source::New)), Some(0), "asked for, empty or not");
        assert_eq!(opens_on(&page, Some(&Source::Near { track: 9 })), Some(2), "another track plays now");
        assert_eq!(opens_on(&page, Some(&Source::Forgotten)), Some(1));
        assert_eq!(opens_on(&Discover::default(), None), None);
    }
}
