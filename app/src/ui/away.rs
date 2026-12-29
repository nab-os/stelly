//! The device a night plays on, out of reach: its app closed, its line lost,
//! or the machine asleep. It may well play on, which nobody else can know. So
//! every other screen says so, and whoever presses play is asked rather than
//! left in silence or given a second sound, see `Session::out_of_reach`.

use super::dj::clock_at;
use super::player::{resume_on, Player};
use crate::session::{Away, May, Session, Trouble};
use dioxus::prelude::*;

/// The question, once play was pressed.
pub static ASKED: GlobalSignal<bool> = Signal::global(|| false);

/// What is known of it: "“computer” is not connected".
pub fn words(away: &Away) -> String {
    let name = if away.name.is_empty() { "The device that plays".to_string() } else { format!("“{}”", away.name) };
    if away.quiet {
        format!("{name} does not answer")
    } else {
        format!("{name} is not connected")
    }
}

/// The same, where the end of a long name is cut off.
pub fn short_words(away: &Away) -> String {
    let what = if away.quiet { "No answer" } else { "Not connected" };
    if away.name.is_empty() { what.into() } else { format!("{what}: “{}”", away.name) }
}

/// This device, in a sentence.
const HERE: &str = if cfg!(target_os = "android") { "this phone" } else { "this computer" };

/// Why what was left on does not play, its output, called `name` where it is
/// another device, back after `gone` seconds at `now` since midnight. In the
/// bar it is `short`.
pub fn back_words(name: Option<&str>, gone: f64, now: Option<f64>, short: bool) -> String {
    let days = (gone / 86_400.0) as u64;
    let long = match now {
        _ if days == 1 => " for a day".to_string(),
        _ if days > 1 => format!(" for {days} days"),
        Some(now) => format!(" since {}", clock_at((now - gone).rem_euclid(86_400.0), 0.0)),
        None => String::new(),
    };
    match name {
        _ if short => format!("Paused, away{long}"),
        Some(name) => format!("Paused: “{name}” was away{long}."),
        None => format!("Paused: {HERE} was away{long}."),
    }
}

/// `back_words`, of what plays, when that is why it is paused.
pub fn back_line(player: Player, now: Option<f64>, short: bool) -> Option<String> {
    let slept = match *player.trouble.read() {
        Some(Trouble::Slept { since }) => Some(since),
        _ => None,
    };
    let since = slept.or(*player.away_since.read()).filter(|_| player.away.read().is_none())?;
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    let output = (*player.output.read()).filter(|output| Some(*output) != *player.me.read());
    let devices = player.devices.read();
    let name = output.map(|output| devices.iter().find(|device| device.device_id == output).map_or("the device that plays", |device| device.name.as_str()));
    Some(back_words(name, (unix - since).max(0) as f64, now, short))
}

/// What it does there, as far as is known.
pub fn there(away: &Away) -> &'static str {
    if away.paused { "It was paused." } else { "It may still be playing there." }
}

/// Where the night would go on, pressed on `me`, and what that is called: on
/// `me`, or in a room on another of its speakers. None when there is none
/// left.
fn elsewhere(session: &Session, me: i64) -> Option<(i64, String)> {
    if session.may_sound(me) {
        return Some((me, HERE.into()));
    }
    let speaker = session.devices.iter().find(|device| session.may_sound(device.device_id) && Some(device.device_id) != session.output)?;
    Some((speaker.device_id, format!("“{}”", speaker.name)))
}

/// Whether what was just pressed would be asked of a device out of reach: then
/// nothing is done, and where to play is asked.
pub fn asks(player: Player) -> bool {
    let away = player.away.peek().is_some();
    if away {
        *ASKED.write() = true;
    }
    away
}

/// The way out of it, for who may run the night.
#[component]
pub fn PlayHere(#[props(default)] focus: bool) -> Element {
    let player = use_context::<Player>();
    let session = Session { room: player.room.read().clone(), devices: player.devices.read().clone(), output: *player.output.read(), ..Session::default() };
    let to = player.me.read().and_then(|me| elsewhere(&session, me)).filter(|_| *player.may.read() == May::All);
    let Some((device, name)) = to else { return rsx! {} };
    rsx! {
        button {
            class: "primary",
            onmounted: move |button| async move {
                if focus {
                    let _ = button.set_focus(true).await;
                }
            },
            onclick: move |_| {
                *ASKED.write() = false;
                resume_on(player, device);
            },
            "Play on {name}"
        }
    }
}

/// The question, over the page.
#[component]
pub fn AwayAsk() -> Element {
    let player = use_context::<Player>();
    let away = player.away.read().clone();
    // Back, or played by another meanwhile: there is nothing to ask.
    use_effect(move || {
        if player.away.read().is_none() && *ASKED.peek() {
            *ASKED.write() = false;
        }
    });
    let Some(away) = away.filter(|_| ASKED()) else { return rsx! {} };
    let shut = move |_| *ASKED.write() = false;
    let title = words(&away);
    rsx! {
        div { class: "guard", onclick: shut,
            div {
                class: "guard-card",
                role: "alertdialog",
                "aria-modal": "true",
                "aria-label": "{title}",
                onclick: move |event| event.stop_propagation(),
                h2 { "{title}" }
                p { "{there(&away)}" if !away.paused { " Played from here, it stops there as soon as it is back." } }
                div { class: "guard-actions",
                    PlayHere { focus: true }
                    button { onclick: shut, "Leave it" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{InRoom, Output};

    #[test]
    fn a_device_out_of_reach_is_named_and_what_is_known_said() {
        let away = |name: &str, quiet| Away { name: name.into(), quiet, paused: false };
        assert_eq!(words(&away("computer", false)), "“computer” is not connected");
        assert_eq!(words(&away("computer", true)), "“computer” does not answer");
        assert_eq!(there(&away("", false)), "It may still be playing there.");
        assert_eq!(there(&Away { paused: true, ..Away::default() }), "It was paused.");
        assert_eq!(words(&away("", false)), "The device that plays is not connected");
    }

    #[test]
    fn a_night_left_on_says_since_when() {
        let hour = 3600.0;
        assert_eq!(back_words(None, 10.0 * hour, Some(9.5 * hour), false), format!("Paused: {HERE} was away since 23:30."));
        assert_eq!(back_words(Some("laptop"), 30.0 * hour, Some(0.0), false), "Paused: “laptop” was away for a day.");
        assert_eq!(back_words(None, 10.0 * hour, Some(9.5 * hour), true), "Paused, away since 23:30");
        assert_eq!(back_words(Some("laptop"), hour, None, false), "Paused: “laptop” was away.");
    }

    #[test]
    fn a_night_goes_on_here_or_on_a_speaker_of_its_room() {
        let device = |device_id, name: &str| Output { device_id, name: name.into() };
        let mut session = Session { output: Some(1), devices: vec![device(2, "phone"), device(3, "kitchen")], ..Session::default() };
        assert_eq!(elsewhere(&session, 2).map(|(id, _)| id), Some(2));
        session.room = Some(InRoom { speakers: vec![1, 3], ..InRoom::default() });
        assert_eq!(elsewhere(&session, 2), Some((3, "“kitchen”".into())));
        session.room = Some(InRoom { speakers: vec![1], ..InRoom::default() });
        assert_eq!(elsewhere(&session, 2), None);
    }
}
