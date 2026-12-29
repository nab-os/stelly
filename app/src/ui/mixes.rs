//! A mix playing kept as a set, by its plan: one an older app made, as this one
//! makes none, see `queue`.

use super::dj_export::DjExports;
use super::generate::failure;
use super::player::Player;
use crate::api::{MixPlan, SaveMix};
use crate::backend::backend;
use crate::session::GroupKind;
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashMap;

/// What became of the last thing done to or with a mix: what to say, and
/// whether it failed.
type Note = (String, bool);

/// What is asked of the server for a mix or a set, kept for the life of the
/// window, so that it lands somewhere still there whatever was opened
/// meanwhile.
#[derive(Clone, Copy)]
pub struct Mixes {
    /// The last word on saving each mix in the queue, by its group.
    saving: Signal<HashMap<u64, Note>>,
    /// The exports for DJ software, going or done.
    pub(super) dj: DjExports,
}

impl Mixes {
    pub fn new() -> Self {
        Self {
            saving: Signal::new(HashMap::new()),
            dj: DjExports::new(),
        }
    }

    /// Keep the mix queued as `group` under `name`.
    fn save(self, group: u64, name: String, mix: SaveMix) {
        let mut saving = self.saving;
        saving.write().insert(group, ("saving…".into(), false));
        spawn_forever(async move {
            let note = match backend().save_mix(&SaveMix { name, ..mix }).await {
                Ok(saved) => {
                    (format!("saved as “{}”, under your sets", saved.name), false)
                }
                Err(err) => (failure(&err), true),
            };
            saving.write().insert(group, note);
        });
    }
}

impl Default for Mixes {
    fn default() -> Self {
        Self::new()
    }
}

/// "Mix from X", what a mix is saved as unless it is named otherwise.
fn default_name(from: &str) -> String {
    format!("Mix from {from}")
}

/// A mix's length, "54 min", or "1 h 12 min" past the hour.
pub(super) fn length(seconds: f64) -> String {
    let minutes = if seconds.is_finite() { (seconds.max(0.0) / 60.0).round() as u64 } else { 0 };
    match minutes {
        0..=59 => format!("{minutes} min"),
        _ => format!("{} h {:02} min", minutes / 60, minutes % 60),
    }
}

/// "save" in a mix card's actions: asks for a name, "Mix from X" unless
/// another is typed, and keeps the mix's plan under it. Draws nothing for a
/// group that is not a mix.
#[component]
pub fn SaveMixAction(group: u64) -> Element {
    let player = use_context::<Player>();
    let mixes = use_context::<Mixes>();
    let mut naming = use_signal(|| None::<String>);

    let mix = player.groups.read().iter().find(|g| g.id == group).and_then(|g| match &g.kind {
        GroupKind::Mix(mix) => Some(mix.clone()),
        _ => None,
    });
    let Some(mix) = mix else { return rsx! {} };
    let note = mixes.saving.read().get(&group).cloned();
    let from = mix.from.clone();
    let mut save = move |name: String| {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let plan = MixPlan { tracks: mix.tracks(), ways: mix.ways.clone(), ..Default::default() };
        mixes.save(group, name.clone(), SaveMix { name, like: mix.like.clone(), plan, seconds: mix.seconds });
        naming.set(None);
    };

    rsx! {
        match naming() {
            None => rsx! {
                button {
                    onclick: move |_| naming.set(Some(default_name(&from))),
                    "Save as a set"
                }
                if let Some((message, failed)) = note {
                    span { class: if failed { "error" } else { "muted" }, "{message}" }
                }
            },
            Some(name) => rsx! {
                span { class: "save-mix",
                    input {
                        class: "search",
                        value: "{name}",
                        autofocus: true,
                        placeholder: "its name",
                        oninput: move |event| naming.set(Some(event.value())),
                        onkeydown: {
                            let mut save = save.clone();
                            move |event: KeyboardEvent| {
                                if event.key() == Key::Enter {
                                    save(naming.peek().clone().unwrap_or_default());
                                } else if event.key() == Key::Escape {
                                    naming.set(None);
                                }
                            }
                        },
                    }
                    button {
                        class: "primary",
                        disabled: name.trim().is_empty(),
                        onclick: move |_| save(naming.peek().clone().unwrap_or_default()),
                        "Save"
                    }
                    button { onclick: move |_| naming.set(None), "Cancel" }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_reads_in_minutes_then_hours() {
        assert_eq!(length(0.0), "0 min");
        assert_eq!(length(54.0 * 60.0 + 20.0), "54 min");
        assert_eq!(length(72.0 * 60.0), "1 h 12 min");
        assert_eq!(length(f64::NAN), "0 min");
    }

    #[test]
    fn a_mix_is_named_for_where_it_starts() {
        assert_eq!(default_name("Lune"), "Mix from Lune");
    }
}
