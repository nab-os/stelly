//! Tracks gone from one's sets to come: a mark where the app says what goes
//! on, opening a sheet over the page with what would go there instead, to
//! hear and to put in. Finding both is the server's, see its `gone`. Nothing
//! is put in a set from here but by a press.

use super::generate::failure;
use super::player::{stream_of, Player};
use super::{icons, Cover, Library};
use crate::api::{Offer, SetAlert};
use crate::backend::{backend, is_no_route};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::time::Duration;

/// How often the sets are asked about, and how often while what would go in
/// one is still looked for.
const EVERY: Duration = Duration::from_secs(120);
const SOON: Duration = Duration::from_secs(10);

static ALERTS: GlobalSignal<Vec<SetAlert>> = Signal::global(Vec::new);
/// Whether the sheet is open: the phone's Back shuts it too.
pub static OPEN: GlobalSignal<bool> = Signal::global(|| false);
/// Bumped to ask again at once.
static AGAIN: GlobalSignal<u64> = Signal::global(|| 0);

/// Another person's, or another server's, from now on.
pub fn forget() {
    ALERTS.write().clear();
    *OPEN.write() = false;
}

async fn read() -> bool {
    match backend().set_alerts().await {
        Ok(found) => {
            if *ALERTS.peek() != found {
                *ALERTS.write() = found;
            }
            if ALERTS.peek().is_empty() && *OPEN.peek() {
                *OPEN.write() = false;
            }
            true
        }
        // A server from before it has nothing to say, ever.
        Err(err) => !is_no_route(&err),
    }
}

/// Asks for as long as the app runs.
#[component]
pub fn GoneKeeper() -> Element {
    use_effect(move || {
        let _ = AGAIN();
        spawn(async move {
            read().await;
        });
    });
    use_future(move || async move {
        loop {
            let looking = ALERTS.peek().iter().any(|alert| alert.offers.is_none());
            tokio::time::sleep(if looking { SOON } else { EVERY }).await;
            if !read().await {
                return;
            }
        }
    });
    rsx! {}
}

/// What the mark says of `alerts`: how many tracks are gone, or that one was
/// changed for the same song.
fn mark_words(alerts: &[SetAlert]) -> Option<String> {
    let gone = alerts.iter().filter(|alert| alert.swapped.is_none()).count();
    match (gone, alerts.len()) {
        (0, 0) => None,
        (0, 1) => Some("1 track changed".into()),
        (0, n) => Some(format!("{n} tracks changed")),
        (1, _) => Some("1 track gone".into()),
        (n, _) => Some(format!("{n} tracks gone")),
    }
}

/// The mark, in the side bar or, `phone`, in the top bar.
#[component]
pub fn GoneMark(#[props(default)] phone: bool) -> Element {
    let alerts = ALERTS.read();
    let Some(words) = mark_words(&alerts) else { return rsx! {} };
    let gone = alerts.iter().any(|alert| alert.swapped.is_none());
    rsx! {
        button {
            class: match (phone, gone) {
                (true, true) => "gone-mark phone-only gone",
                (true, false) => "gone-mark phone-only",
                (false, true) => "gone-mark side gone",
                (false, false) => "gone-mark side",
            },
            aria_expanded: OPEN(),
            onclick: move |_| {
                let open = *OPEN.peek();
                *OPEN.write() = !open;
            },
            span { class: "check-dot todo check-cant-play" }
            "{words}"
        }
    }
}

/// The sheet, over the page.
#[component]
pub fn GoneSheet() -> Element {
    if !OPEN() {
        return rsx! {};
    }
    rsx! {
        div { class: "menu-backdrop tune-back", onclick: move |_| *OPEN.write() = false }
        div { class: "tune-sheet gone-sheet", role: "dialog", "aria-label": "tracks gone from your sets", tabindex: "-1",
            onmounted: move |sheet| async move {
                let _ = sheet.set_focus(true).await;
            },
            div { class: "tune-head",
                h3 { "Gone from your sets" }
                button { class: "icon-btn", title: "close", "aria-label": "close", onclick: move |_| *OPEN.write() = false, {icons::close()} }
            }
            for alert in ALERTS() {
                Alert { key: "{alert.set} {alert.track.track_id}", alert }
            }
        }
    }
}

/// What stops a part being heard, and gives the music back.
const HUSH: &str = "window.stellyPreview && window.stellyPreview.stop('left');";

/// Play `track` from second `from` of it to `until`, beside the player and on
/// this device alone, until it is over or something else takes its place.
async fn hear(player: Player, track: i64, from: f64, until: f64) {
    let Ok(url) = stream_of(player, track).await else { return };
    let url = serde_json::to_string(&url).unwrap_or_else(|_| "''".into());
    let mut eval = document::eval(&format!("{}({url}, {from}, {until}, 'gone-{track}', false);", include_str!("../../assets/preview.js").trim_end()));
    while let Ok(message) = eval.recv::<serde_json::Value>().await {
        if message["type"] == "over" {
            return;
        }
    }
}

#[component]
fn Alert(alert: SetAlert) -> Element {
    let library = use_context::<Library>();
    let player = use_context::<Player>();
    let mut busy = use_signal(|| false);
    let mut failed = use_signal(|| None::<String>);
    // The offer heard now, and its playing.
    let mut heard = use_signal(|| None::<i64>);
    let mut playing = use_signal(|| None::<dioxus::core::Task>);
    use_drop(|| {
        document::eval(HUSH);
    });
    let (set, track) = (alert.set, alert.track.track_id);
    let mut answer = move |said: serde_json::Value| {
        if busy() {
            return;
        }
        busy.set(true);
        failed.set(None);
        document::eval(HUSH);
        // Not tied to the sheet: shut meanwhile, the answer still stands.
        spawn_forever(async move {
            match backend().answer_gone(set, track, &said).await {
                Ok(()) => {
                    super::prep::reload_if_open(set);
                    *AGAIN.write() += 1;
                }
                Err(err) => failed.set(Some(failure(&err))),
            }
            busy.set(false);
        });
    };
    let mut listen = move |offer: Offer| {
        let id = offer.track.track_id;
        // Whichever was, still on its way or not.
        if let Some(before) = playing.take() {
            before.cancel();
            document::eval(HUSH);
        }
        if heard() == Some(id) {
            heard.set(None);
            return;
        }
        heard.set(Some(id));
        let task = spawn(async move {
            hear(player, id, offer.from, offer.until).await;
            if heard() == Some(id) {
                heard.set(None);
            }
        });
        playing.set(Some(task));
    };
    // Its offers are listed: the line says what happened, not the best one.
    let words = match (&alert.swapped, alert.offers.as_deref()) {
        (None, Some([_, ..])) => format!("{}: “{}” is gone. These fit there:", alert.name, alert.track.title),
        _ => alert.words(),
    };
    rsx! {
        section { class: "gone-one",
            p { "{words}" }
            for offer in alert.offers.clone().unwrap_or_default() {
                div { key: "{offer.track.track_id}", class: "gone-offer",
                    Cover { url: offer.track.image.clone(), class: "for-set-cover" }
                    div { class: "for-set-text",
                        span { class: "for-set-title ellipsis", "{offer.track.title}" }
                        span { class: "muted ellipsis", "{offer.track.artist}" }
                        span { "{offer.words()}" }
                    }
                    button {
                        class: "icon-btn",
                        title: if heard() == Some(offer.track.track_id) { "stop" } else { "hear 30 seconds of it" },
                        "aria-label": "hear {offer.track.title}",
                        onclick: {
                            let offer = offer.clone();
                            move |_| listen(offer.clone())
                        },
                        if heard() == Some(offer.track.track_id) { {icons::pause()} } else { {icons::play()} }
                    }
                    button {
                        class: "gone-swap",
                        disabled: busy(),
                        onclick: move |_| answer(serde_json::json!({ "do": "swap", "with": offer.track.track_id })),
                        "Swap"
                    }
                }
            }
            if let Some(message) = failed() {
                p { class: "error", role: "alert", "{message}" }
            }
            div { class: "gone-answers",
                if alert.swapped.is_some() {
                    button { disabled: busy(), onclick: move |_| answer(serde_json::json!({ "do": "leave" })), "Good" }
                    button { class: "link", disabled: busy(), onclick: move |_| answer(serde_json::json!({ "do": "undo" })), "Put the old one back" }
                } else {
                    button {
                        class: "link",
                        onclick: move |_| {
                            *OPEN.write() = false;
                            super::sets::open_in_prep(library, set);
                        },
                        "Choose in Prep"
                    }
                    button { class: "link", disabled: busy(), onclick: move |_| answer(serde_json::json!({ "do": "leave" })), "Leave the hole" }
                }
            }
        }
    }
}

/// Where to be told outside the app, in the settings of an admin device.
#[component]
pub fn Notices() -> Element {
    let me = use_context::<super::Me>().0;
    let mut url = use_signal(|| None::<String>);
    let mut kept = use_signal(String::new);
    let mut said = use_signal(|| None::<Result<&'static str, String>>);
    use_future(move || async move {
        if let Ok(found) = backend().notices().await {
            kept.set(found.clone());
            url.set(Some(found));
        }
    });
    let admin = me.read().as_ref().is_some_and(|device| device.scope == crate::api::Scope::Admin);
    let Some(typed) = url().filter(|_| admin) else { return rsx! {} };
    let changed = typed.trim() != kept();
    rsx! {
        section { class: "panel setting",
            h2 { "Messages" }
            p { class: "muted", "An ntfy topic to be told when a track disappears from one of your sets, with Stelly closed too. Empty, nothing is sent." }
            form { class: "station-words",
                onsubmit: move |event: Event<FormData>| {
                    event.prevent_default();
                    let to = url.peek().clone().unwrap_or_default().trim().to_string();
                    spawn(async move {
                        said.set(Some(match backend().set_notices(&to).await {
                            Ok(()) => {
                                kept.set(to.clone());
                                Ok(if to.is_empty() { "Nothing is sent." } else { "Kept." })
                            }
                            Err(err) => Err(failure(&err)),
                        }));
                    });
                },
                input {
                    r#type: "url",
                    "aria-label": "ntfy topic address",
                    placeholder: "https://ntfy.sh/your-topic",
                    value: "{typed}",
                    oninput: move |event| {
                        said.set(None);
                        url.set(Some(event.value()));
                    },
                }
                button { r#type: "submit", disabled: !changed, "Keep" }
            }
            match said() {
                Some(Ok(words)) => rsx! { p { class: "muted", role: "status", "{words}" } },
                Some(Err(why)) => rsx! { p { class: "error", role: "alert", "{why}" } },
                None => rsx! {},
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::TrackMeta;

    fn alert(swapped: bool, offers: Option<Vec<Offer>>) -> SetAlert {
        let track = |title: &str, album: &str| TrackMeta { title: title.into(), artist: "Lou".into(), album: album.into(), ..TrackMeta::default() };
        SetAlert { set: 1, name: "Friday".into(), starts_at: None, track: track("Mirage", "One"), swapped: swapped.then(|| track("Mirage", "Two")), offers }
    }

    #[test]
    fn the_mark_counts_what_is_gone_before_what_was_changed() {
        assert_eq!(mark_words(&[]), None);
        assert_eq!(mark_words(&[alert(true, None)]).as_deref(), Some("1 track changed"));
        assert_eq!(mark_words(&[alert(true, None), alert(false, None)]).as_deref(), Some("1 track gone"));
        assert_eq!(mark_words(&[alert(false, None), alert(false, None)]).as_deref(), Some("2 tracks gone"));
    }

    #[test]
    fn an_alert_says_what_happened_and_what_fits() {
        let offer = Offer { track: TrackMeta { title: "Harbour".into(), artist: "Sam".into(), ..TrackMeta::default() }, into: Some(0.6), out: Some(0.4), from: 0.0, until: 30.0 };
        assert_eq!(alert(false, Some(vec![offer])).words(), "Friday: “Mirage” is gone. “Harbour” by Sam fits, smooth in, ok out.");
        assert_eq!(alert(false, Some(vec![])).words(), "Friday: “Mirage” is gone, and nothing fits there. The set plays around it.");
        assert_eq!(alert(true, None).words(), "Friday: “Mirage” is gone, so the same song plays from “Two”.");
    }
}
