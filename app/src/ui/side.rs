//! What is left of the generate panel once generating moved to the track
//! page and its results into the queue: the knobs that shape every result,
//! kept in settings.

use super::generate::{failure, Generator};
use super::player::{set_cut, Player};
use super::{space_row_or_glimpse, Space, Weights};
use crate::session::Cut;
use crate::backend::backend;
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashMap;

/// Save tracks as a playlist called `name` with the provider, and say how it
/// went.
pub(crate) fn export_queue(player: Player, name: String, ids: Vec<i64>) {
    super::place::say(player, format!("Saving \u{201c}{name}\u{201d}\u{2026}"));
    spawn_forever(async move {
        let words = match backend().export_playlist(&name, &ids).await {
            Ok(_) => format!("\u{201c}{name}\u{201d} is in your playlists"),
            Err(err) => format!("Not saved: {}", failure(&err)),
        };
        super::place::say(player, words);
    });
}

/// The title alone, for a header with little room.
pub(crate) fn title_for(id: i64) -> String {
    space_row_or_glimpse(id).map(|track| track.title).unwrap_or_else(|| id.to_string())
}

/// A track's cover, when the space or a glimpse of it knows one.
pub(crate) fn cover_for(id: i64) -> Option<String> {
    space_row_or_glimpse(id).and_then(|track| track.image)
}

/// Keep the weights for this account, so its other devices, and this one
/// next time, start from them. Only what differs from the defaults goes.
fn save_tuning(
    weights: HashMap<String, f32>,
    defaults: HashMap<String, f32>,
    mut failure: Signal<Option<String>>,
) {
    let tuning = super::tuning_of(&weights, &defaults);
    spawn(async move {
        match backend().set_tuning(&tuning).await {
            Ok(()) => failure.set(None),
            Err(err) => failure.set(Some(format!("Not saved for your other devices: {}", super::generate::failure(&err)))),
        }
    });
}

/// How results are shaped, in settings: how many tracks, how hard radio
/// pushes away from artists it has used, and the weights the
/// distances are measured with, collapsed since most sessions never touch
/// them. The weights are the account's, kept on the server.
#[component]
pub fn GenerateRow() -> Element {
    let generator = use_context::<Generator>();
    let mut weights = use_context::<Weights>().0;
    let mut expanded = use_signal(|| false);
    let save_failed = use_signal(|| None::<String>);

    let blocks = use_context::<Space>().info.read().blocks.clone();
    let defaults: HashMap<String, f32> =
        blocks.iter().map(|block| (block.name.clone(), block.default_weight)).collect();
    let block_names: Vec<String> = blocks.into_iter().map(|block| block.name).collect();

    let weights_changed = {
        let current = weights();
        defaults.iter().any(|(name, default)| {
            current
                .get(name)
                .is_some_and(|value| (value - default).abs() > 1e-6)
        })
    };
    let player = use_context::<Player>();
    let cut = *player.cut.read();

    rsx! {
        section { class: "panel setting generate-setting",
            h2 { "Generate" }
            p { class: "muted", "How a radio comes out, from the next one on, and how a mixed queue is mixed." }

            div { class: "slider",
                label { "tracks" }
                input {
                    r#type: "range",
                    min: "5",
                    max: "60",
                    step: "1",
                    value: "{generator.count}",
                    oninput: move |event| {
                        if let Ok(value) = event.value().parse::<usize>() {
                            let mut count = generator.count;
                            count.set(value);
                        }
                    },
                }
                span { class: "muted", "{generator.count}" }
            }
            div { class: "slider",
                label { title: "how strongly radio avoids artists it has already played", "artist pull" }
                input {
                    r#type: "range",
                    min: "0",
                    max: "0.3",
                    step: "0.01",
                    value: "{generator.artist_penalty}",
                    oninput: move |event| {
                        if let Ok(value) = event.value().parse::<f32>() {
                            let mut penalty = generator.artist_penalty;
                            penalty.set(value);
                        }
                    },
                }
                span { class: "muted", {format!("{:.2}", generator.artist_penalty)} }
            }
            // The session's, so every device hears the same mix: the server
            // renders it.
            div { class: "field",
                span { class: "muted", title: "how the queue's tracks go into each other while it is mixed", "mixed queue" }
                for (option, word) in [(Cut::Dj, "like a DJ"), (Cut::Whole, "mostly whole")] {
                    button {
                        key: "{word}",
                        class: if cut == option { "chip active" } else { "chip" },
                        onclick: move |_| set_cut(player, option),
                        "{word}"
                    }
                }
            }
            p { class: "muted",
                match cut {
                    Cut::Dj => "From the best way out of a track to the best way into the next: tracks play in part.",
                    Cut::Whole => "From a track's last phrases into the next one's first: each plays nearly all through.",
                }
            }

            div { class: "weights-disclosure",
                button {
                    class: "weights-toggle",
                    onclick: move |_| { let open = expanded(); expanded.set(!open); },
                    span { "Tune the space" }
                    if weights_changed {
                        span { class: "status-badge", "changed" }
                    }
                    span { class: "spacer" }
                    span { class: "muted", if expanded() { "▲" } else { "▼" } }
                }

                if expanded() {
                    p { class: "muted",
                        "Reshapes distances from the next result on, on all your devices. Map positions are fixed until the layout step is re-run."
                    }
                    div { class: "actions",
                        span { class: "spacer" }
                        button {
                            class: "chip",
                            disabled: !weights_changed,
                            onclick: {
                                let defaults = defaults.clone();
                                move |_| {
                                    weights.set(defaults.clone());
                                    save_tuning(defaults.clone(), defaults.clone(), save_failed);
                                }
                            },
                            "reset"
                        }
                    }
                    if let Some(message) = save_failed() {
                        p { class: "error", "{message}" }
                    }
                    for name in block_names {
                        div { class: "slider", key: "{name}",
                            label { "{name}" }
                            input {
                                r#type: "range",
                                min: "0",
                                max: "3",
                                step: "0.1",
                                value: "{weights().get(&name).copied().unwrap_or(1.0)}",
                                oninput: {
                                    let name = name.clone();
                                    move |e: FormEvent| {
                                        if let Ok(v) = e.value().parse::<f32>() {
                                            let mut w: HashMap<String, f32> = weights();
                                            w.insert(name.clone(), v);
                                            weights.set(w);
                                                }
                                    }
                                },
                                // Once let go, not on every step of the drag.
                                onchange: {
                                    let defaults = defaults.clone();
                                    move |_| save_tuning(weights.peek().clone(), defaults.clone(), save_failed)
                                },
                            }
                            span { class: "muted",
                                {format!("{:.1}", weights().get(&name).copied().unwrap_or(1.0))}
                            }
                        }
                    }
                }
            }
        }
    }
}

