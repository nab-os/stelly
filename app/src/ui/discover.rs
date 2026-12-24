//! Discover: something to put on, and what one never heard to dig through.
//! What it shows is the server's to choose, for this person; see its
//! `discover`. Last time's page stands in while the new one comes.

use super::dig::{may_dig, source_name, used_up};
use super::player::{play_station, Player};
use super::{icons, Cover, Library, View};
use crate::api::{Discover, GenerateRequest, Recipe, Source, TrackMeta};
use crate::backend::{backend, is_no_route};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use stelly_core::styles::Style;

/// The page as last read; an error only while there is none.
static PAGE: GlobalSignal<Option<Discover>> = Signal::global(|| None);
/// Whether the server has Discover. Taken to, until it says otherwise.
static OFFERED: GlobalSignal<bool> = Signal::global(|| true);

/// How many tracks a station starts with; it plays on from there.
const STATION: usize = 20;

pub fn offered() -> bool {
    OFFERED()
}

/// Read the page again. `playing` is what plays, for "near what plays".
async fn read(playing: Option<i64>) -> Result<(), String> {
    match backend().discover(playing).await {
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

/// A station, for now the two that need no finding.
fn stations() -> [(&'static str, &'static str, Recipe); 2] {
    [
        ("Your favourites", "only what you like", Recipe::Favourites { seed: None, skip: 0 }),
        ("Somewhere new", "next to what you know, never heard", Recipe::Excursion { seed: None, skip: 0 }),
    ]
}

/// `recipe` started somewhere else each time: the same track first every
/// time is a playlist.
fn opened_anywhere(recipe: Recipe) -> Recipe {
    let any = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.subsec_micros());
    match recipe {
        Recipe::Favourites { seed, .. } => Recipe::Favourites { seed, skip: any },
        // Among the nearest unknown places: further ones are too far.
        Recipe::Excursion { seed, .. } => Recipe::Excursion { seed, skip: any % 6 },
        other => other,
    }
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
    let mut starting = use_signal(|| None::<&'static str>);
    // Read again as another track plays: "near what plays" is about it.
    let playing = use_memo(move || {
        let index = *player.index.read();
        player.queue.read().get(index).map(|track| track.id).filter(|_| *player.playing.read())
    });
    use_effect(move || {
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
        return rsx! { Fresh { page } };
    }

    let here = may_dig(player.room.read().as_ref(), player.me.read().unwrap_or_default());
    let on = opens_on(&page, picked.read().as_ref());
    rsx! {
        div { class: "discover",
            section {
                h3 { "Put something on" }
                p { class: "muted", "One tap, and it plays" }
                div { class: "stations",
                    for (name, why, recipe) in stations() {
                        button {
                            key: "{name}",
                            class: "station",
                            disabled: starting().is_some(),
                            onclick: move |_| {
                                let recipe = opened_anywhere(recipe.clone());
                                starting.set(Some(name));
                                spawn(async move {
                                    let asked = GenerateRequest { recipe: recipe.clone(), count: STATION, penalty: super::generate::ARTIST_PENALTY, weights: Default::default(), exclude: Vec::new() };
                                    match backend().generate(&asked).await {
                                        Ok(steps) if steps.is_empty() => failed.set(Some(format!("“{name}” has nothing to play yet: like a few more tracks."))),
                                        Ok(steps) => play_station(player, steps.iter().map(|step| step.track.as_remote()).collect(), recipe),
                                        Err(err) => failed.set(Some(super::generate::failure(&err))),
                                    }
                                    starting.set(None);
                                });
                            },
                            span { class: "station-mark", if matches!(recipe, Recipe::Excursion { .. }) { {icons::excursion()} } else { {icons::heart(true)} } }
                            span { class: "station-text",
                                span { class: "station-name", "{name}" }
                                span { class: "muted", if starting() == Some(name) { "starting…" } else { "{why}" } }
                            }
                        }
                    }
                }
            }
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
        }
    }
}

/// The first time: nothing known yet but what they say they play.
#[component]
fn Fresh(page: Discover) -> Element {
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
