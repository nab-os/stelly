//! A station: its tile in Discover, and the two sliders that tune it, there
//! and on its card in the queue. What it plays is the server's to choose, see
//! `Recipe::Station`.

use super::generate::{failure, Generator, ARTIST_PENALTY};
use super::player::{drop_group, play_station, queue_section, Player};
use super::{icons, sky, Weights};
use crate::api::{GenerateRequest, Recipe, Station};
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use crate::session::{GroupKind, May, Session};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// How many tracks a station has queued at a time; it plays on from there.
const TRACKS: usize = 20;

/// `recipe` opened somewhere else each time: the same track first every time
/// is a playlist.
fn anywhere(mut recipe: Recipe) -> Recipe {
    if let Recipe::Station { skip, .. } = &mut recipe {
        *skip = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.subsec_micros());
    }
    recipe
}

async fn tracks_of(recipe: Recipe, exclude: Vec<i64>, weights: Weights) -> Result<Vec<RemoteTrack>, String> {
    let asked = GenerateRequest { recipe, count: TRACKS, penalty: ARTIST_PENALTY, weights: weights.0.peek().clone(), exclude };
    let steps = backend().generate(&asked).await.map_err(|err| failure(&err))?;
    Ok(steps.iter().map(|step| step.track.as_remote()).collect())
}

/// Which station, or change to one, is the last asked for: one still on its
/// way when another is asked is not wanted any more.
static ASKED: AtomicU64 = AtomicU64::new(0);
/// The name of the station on its way, for its tile to say so.
static STARTING: GlobalSignal<Option<String>> = Signal::global(|| None);
/// How the sliders were left, while what they ask for is on its way: both
/// places they show in, and the next slide, go by it.
static WANTED: GlobalSignal<Option<Recipe>> = Signal::global(|| None);

/// Put a station on. Not tied to its tile: leaving the page loses nothing.
fn start(player: Player, weights: Weights, name: String, recipe: Recipe) {
    let mut status = player.status;
    let mine = ASKED.fetch_add(1, Relaxed) + 1;
    *TUNING.write() = false;
    *STARTING.write() = Some(name.clone());
    *WANTED.write() = None;
    spawn_forever(async move {
        let recipe = anywhere(recipe);
        let found = tracks_of(recipe.clone(), Vec::new(), weights).await;
        if ASKED.load(Relaxed) != mine {
            return;
        }
        *STARTING.write() = None;
        match found {
            Ok(tracks) if tracks.is_empty() => status.set(Some(format!("“{name}” has nothing to play yet"))),
            Ok(tracks) => play_station(player, tracks, recipe),
            Err(message) => status.set(Some(message)),
        }
    });
}

/// Whether the faders of the station playing are open, over the page: the
/// phone's Back shuts them too.
pub static TUNING: GlobalSignal<bool> = Signal::global(|| false);

/// A station to put on, the `place`th: the first few show, and the others
/// when all are asked for. `on`, its group and how it is tuned, while it
/// plays: it has a button then for its faders, which open over the page, so
/// that a tap never moves what is under it.
#[component]
pub fn StationTile(station: Station, place: usize, on: Option<(u64, Recipe)>, removable: bool, again: EventHandler<()>) -> Element {
    let player = use_context::<Player>();
    let weights = use_context::<Weights>();
    let starting = STARTING.read().as_ref() == Some(&station.name);
    let name = station.name.clone();
    let recipe = station.recipe.clone();
    let mark = match &station.recipe {
        _ if station.marks.len() > 1 => rsx! { Mark { marks: station.marks.clone() } },
        Recipe::Station { new, .. } if *new >= 1.0 => icons::excursion(),
        Recipe::Station { new, .. } if *new <= 0.0 => icons::heart(true),
        _ => icons::constellation(),
    };
    rsx! {
        div {
            class: match (on.is_some(), place) {
                (true, _) => "station on",
                (_, 0..2) => "station",
                (_, 2..4) => "station third",
                _ => "station third fifth",
            },
            button {
                class: "station-play",
                "aria-current": on.is_some().then_some("true"),
                title: "{station.name}: {station.why}",
                onclick: move |_| {
                    if !starting {
                        start(player, weights, name.clone(), recipe.clone());
                    }
                },
                span { class: "station-mark", {mark} }
                span { class: "station-text",
                    span { class: "station-name", "{station.name}" }
                    span { class: "muted", if starting { "starting…" } else if on.is_some() { "playing" } else { "{station.why}" } }
                }
            }
            if let Some((group, recipe)) = on.clone().filter(|_| *player.may.read() != May::Request) {
                button {
                    class: "station-tune",
                    title: "tune {station.name}",
                    "aria-label": "tune {station.name}",
                    aria_expanded: TUNING(),
                    onclick: move |_| {
                        let open = *TUNING.peek();
                        *TUNING.write() = !open;
                    },
                    {icons::faders()}
                    span { "Tune" }
                }
                if TUNING() {
                    div { class: "menu-backdrop tune-back", onclick: move |_| *TUNING.write() = false }
                    // From the side with room for it.
                    div { class: if place % 2 == 1 { "tune-sheet right" } else { "tune-sheet" }, role: "dialog", "aria-label": "tune {station.name}", tabindex: "-1",
                        onmounted: move |sheet| async move {
                            let _ = sheet.set_focus(true).await;
                        },
                        div { class: "tune-head",
                            h3 { class: "ellipsis", "{station.name}" }
                            button { class: "icon-btn", title: "close", "aria-label": "close", onclick: move |_| *TUNING.write() = false, {icons::close()} }
                        }
                        Tuner { group, recipe, says: true }
                    }
                }
            }
            if let Some(id) = station.made.filter(|_| removable) {
                button {
                    class: "icon-btn station-remove",
                    title: "remove this station",
                    onclick: move |_| {
                        spawn(async move {
                            if backend().drop_station(id).await.is_ok() {
                                again.call(());
                            }
                        });
                    },
                    {icons::close()}
                }
            }
        }
    }
}

/// A few of a station's tracks as they are on the map, joined up.
#[component]
fn Mark(marks: Vec<(f32, f32)>) -> Element {
    let place = sky::fit(&marks);
    let at: Vec<(f64, f64)> = marks.iter().map(|&mark| place(mark)).collect();
    let line = at.iter().map(|(x, y)| format!("{x:.1},{y:.1}")).collect::<Vec<_>>().join(" ");
    rsx! {
        svg { class: "icon", view_box: "0 0 100 100", "aria-hidden": "true",
            polyline { points: "{line}", fill: "none", stroke: "currentColor", stroke_width: "3", stroke_opacity: "0.6" }
            for (i, (x, y)) in at.iter().enumerate() {
                circle { key: "{i}", cx: "{x:.1}", cy: "{y:.1}", r: "8", fill: "currentColor" }
            }
        }
    }
}

/// The steps of a fader, and what each is called: enough to hear one from the
/// next, and few enough to hit with a thumb.
const NEW: [&str; 5] = ["only what I know", "mostly what I know", "half and half", "mostly new to me", "only new to me"];
const ENERGY: [&str; 5] = ["calmest", "calmer", "as it is", "more energy", "most energy"];

/// A station's two faders. Sent on letting go; what is playing plays on, and
/// what the station has still to come is chosen again. With `says`, what
/// comes next is named under them, which is what they change.
#[component]
pub fn Tuner(group: u64, recipe: Recipe, #[props(default)] says: bool) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let recipe = WANTED.read().clone().filter(|wanted| wanted.same_station(&recipe)).unwrap_or(recipe);
    let Recipe::Station { new, energy, .. } = recipe.clone() else { return rsx! {} };
    if *player.may.read() == May::Request {
        return rsx! {};
    }
    let of = recipe.clone();
    let more_new = move |step: usize| {
        let mut recipe = of.clone();
        if let Recipe::Station { new, .. } = &mut recipe {
            *new = step as f32 / 4.0;
        }
        replace(generator, group, recipe, false);
    };
    let more_energy = move |step: usize| {
        let mut recipe = recipe.clone();
        if let Recipe::Station { energy, .. } = &mut recipe {
            *energy = step as f32 / 2.0 - 1.0;
        }
        replace(generator, group, recipe, false);
    };
    let about = *generator.about.read() == Some(group);
    let choosing = about && *generator.busy.read();
    let status = generator.status.read().clone().filter(|_| about);
    let index = *player.index.read();
    let after = player.queue.read().get(index + 1).map(|track| format!("“{}” by {}", track.title, track.artist));
    rsx! {
        div { class: "tuner",
            Fader { name: "what I know or new to me", ends: ("what I know", "new to me"), steps: NEW, at: step_of(new), onset: more_new }
            Fader { name: "energy", ends: ("calmer", "more energy"), steps: ENERGY, at: step_of((energy + 1.0) / 2.0), onset: more_energy }
            if says {
                p { class: if about && *generator.failed.read() { "tuner-next error" } else { "tuner-next" }, role: "status",
                    if choosing {
                        span { class: "muted", "choosing what comes next…" }
                    } else if let Some(status) = status {
                        "{status}"
                    } else if let Some(next) = after {
                        span { class: "muted", "next " }
                        "{next}"
                    }
                }
            }
        }
    }
}

/// The step nearest `share`, 0 to 1.
fn step_of(share: f32) -> usize {
    (share.clamp(0.0, 1.0) * 4.0).round() as usize
}

/// One fader, five steps from one of its `ends` to the other: slid, or either
/// end pressed to go all the way there.
#[component]
fn Fader(name: &'static str, ends: (&'static str, &'static str), steps: [&'static str; 5], at: usize, onset: EventHandler<usize>) -> Element {
    // Where it is while slid, before it is let go of.
    let mut sliding = use_signal(|| None::<usize>);
    let shown = sliding().unwrap_or(at);
    let step = |event: &Event<FormData>| event.value().parse::<usize>().ok().filter(|step| *step < 5);
    let mut set = move |step: usize| {
        sliding.set(None);
        if step != at {
            onset.call(step);
        }
    };
    rsx! {
        div { class: "fader", role: "group", "aria-label": "{name}",
            button { class: if shown < 2 { "fader-end lit" } else { "fader-end" }, title: "{steps[0]}", onclick: move |_| set(0), "{ends.0}" }
            div { class: "fader-track",
                for mark in 0..5 {
                    span { key: "{mark}", class: "fader-mark" }
                }
                input {
                    r#type: "range",
                    min: "0",
                    max: "4",
                    step: "1",
                    value: "{shown}",
                    "aria-label": "{name}",
                    "aria-valuetext": "{steps[shown]}",
                    oninput: move |event| sliding.set(step(&event)),
                    // The phone took the slide for its own, a Back from the
                    // edge: it was not let go of here.
                    ontouchcancel: move |_| sliding.set(None),
                    onchange: move |event| {
                        if let Some(step) = step(&event) {
                            set(step);
                        }
                    },
                }
            }
            button { class: if shown > 2 { "fader-end lit" } else { "fader-end" }, title: "{steps[4]}", onclick: move |_| set(4), "{ends.1}" }
        }
    }
}

/// What a station's change comes to: what to leave out, where it goes on
/// from, the group its new tracks go in, and the ones it had queued besides.
#[derive(Debug, PartialEq)]
struct Change {
    into: u64,
    others: Vec<u64>,
    seed: Option<i64>,
    exclude: Vec<i64>,
}

/// How `recipe`'s station, in `group` or carried on in others, is chosen
/// again: from the last track before its first to come. `None` when it has
/// none to come, nor is playing. `afresh`, it is not to be the same tracks.
fn change(session: &Session, group: u64, recipe: &Recipe, afresh: bool) -> Option<Change> {
    let its = |id: i64| {
        session.groups.iter().find(|group| group.tracks.contains(&id)).filter(|each| match &each.kind {
            GroupKind::Generated { recipe: of } => each.id == group || of.same_station(recipe),
            _ => false,
        })
    };
    let index = session.index.min(session.queue.len().checked_sub(1)?);
    let first = (index..session.queue.len()).find(|&row| its(session.queue[row].id).is_some())?;
    let into = its(session.queue[first].id)?.id;
    let mut others: Vec<u64> = session.queue[index + 1..].iter().filter_map(|track| its(track.id)).map(|group| group.id).filter(|&id| id != into).collect();
    others.dedup();
    let before = if first == index { index } else { first - 1 };
    let leaves = |row: usize, id: i64| !afresh && row > index && its(id).is_some_and(|group| group.id == into);
    Some(Change {
        into,
        others,
        seed: session.queue.get(before).map(|track| track.id),
        // The other groups' too: the new tracks go in before those leave.
        exclude: session.queue.iter().enumerate().filter(|(row, track)| !leaves(*row, track.id)).map(|(_, track)| track.id).collect(),
    })
}

/// Choose again what a station has still to come, as `recipe` tunes it.
pub fn replace(generator: Generator, group: u64, recipe: Recipe, afresh: bool) {
    let mut generator = generator;
    let player = generator.player;
    let Some(asked) = change(&player.peek_session(), group, &recipe, afresh) else { return };
    let mut recipe = recipe;
    if let Recipe::Station { seed, .. } = &mut recipe {
        *seed = asked.seed;
    }
    let weights = Weights(generator.weights);
    let mine = ASKED.fetch_add(1, Relaxed) + 1;
    *STARTING.write() = None;
    *WANTED.write() = Some(recipe.clone());
    generator.about.set(Some(asked.into));
    generator.status.set(None);
    generator.failed.set(false);
    generator.busy.set(true);
    spawn_forever(async move {
        let found = tracks_of(recipe.clone(), asked.exclude, weights).await;
        if ASKED.load(Relaxed) != mine {
            return;
        }
        generator.busy.set(false);
        match found {
            Ok(tracks) if tracks.is_empty() => generator.status.set(Some("nothing more fits that, so what was coming stays".into())),
            // Into the queue as it is by now: more of the station may have
            // come meanwhile, or something else be playing.
            Ok(tracks) => {
                if let Some(now) = change(&player.peek_session(), asked.into, &recipe, afresh) {
                    queue_section(player, tracks, GroupKind::Generated { recipe }, Some(now.into));
                    now.others.iter().for_each(|&other| drop_group(player, other));
                }
            }
            Err(message) => {
                generator.status.set(Some(message));
                generator.failed.set(true);
            }
        }
        *WANTED.write() = None;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Group;
    use stelly_core::styles::Style;

    fn station(new: f32) -> Recipe {
        Recipe::Station { name: "Trance".into(), styles: vec![Style::Trance], phrase: None, new, energy: 0.0, seed: None, skip: 0 }
    }

    /// 1 to 4 of the station, 5 and 6 of it carried on, then 7 of nothing.
    fn session(index: usize) -> Session {
        let track = |id| RemoteTrack { id, ..Default::default() };
        let group = |id, new, tracks: &[i64]| Group { id, kind: GroupKind::Generated { recipe: station(new) }, tracks: tracks.to_vec(), continued: false };
        Session {
            queue: (1..=7).map(track).collect(),
            groups: vec![group(10, 0.5, &[1, 2, 3, 4]), group(11, 0.7, &[5, 6]), Group { kind: GroupKind::Added, ..group(12, 0.0, &[7]) }],
            index,
            ..Session::default()
        }
    }

    #[test]
    fn a_fader_has_five_steps_and_sits_at_the_nearest() {
        assert_eq!([0.0, 0.1, 0.2, 0.5, 0.8, 1.0, 7.0].map(step_of), [0, 0, 1, 2, 3, 4, 4]);
    }

    #[test]
    fn tuning_leaves_what_plays_and_replaces_every_part_to_come() {
        let tuned = station(1.0);
        assert_eq!(change(&session(1), 10, &tuned, false), Some(Change { into: 10, others: vec![11], seed: Some(2), exclude: vec![1, 2, 5, 6, 7] }));
        assert_eq!(change(&session(1), 10, &tuned, true).unwrap().exclude, [1, 2, 3, 4, 5, 6, 7], "again, and not the same");
        // Past its first part, into the one playing.
        assert_eq!(change(&session(4), 10, &tuned, false), Some(Change { into: 11, others: vec![], seed: Some(5), exclude: vec![1, 2, 3, 4, 5, 7] }));
        assert_eq!(change(&session(6), 10, &tuned, false), None, "played out");
    }
}
