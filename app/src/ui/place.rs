//! Where one plays: on one's own devices, or in a room, a speaker's own queue
//! that several people control. The speaker button's menu picks it; the line
//! over the player bar says what a room does not let one do; the settings
//! make and change the rooms.
//!
//! With no room on the server, none of it shows but the menu there always
//! was.

use super::dj::local_seconds;
use super::family::Family;
use super::generate::Generator;
use super::mix_edit::put_next;
use super::player::{go, request, send_output, Player};
use crate::api::{Room, RoomEdit, RoomNow, Scope};
use crate::backend::{backend, Whose};
use crate::catalogue::RemoteTrack;
use crate::session::{InRoom, May, What};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

/// How often the open menu asks what plays in the rooms.
const LOOKS_EVERY: Duration = Duration::from_secs(4);

/// How long a word said stays.
const SAID_FOR: Duration = Duration::from_secs(6);
pub const UNDO_FOR: Duration = Duration::from_secs(10);
/// A choice takes longer to read than an Undo.
const OFFER_FOR: Duration = Duration::from_secs(20);

/// Where what plays is this device's alone, see `player::go_alone`.
pub const ONLY_HERE: &str = if cfg!(target_os = "android") { "On this phone only" } else { "On this computer only" };

pub const ONLY_REQUESTS: &str = "someone else's set is playing: you can request tracks";

/// What takes back what was just done.
type TakeBack = Rc<dyn Fn()>;

/// The last word said over the player bar, which it was, and a way to take
/// back what it says was done.
#[derive(Clone)]
struct Said {
    turn: u64,
    words: String,
    /// What its button is called, and does.
    offer: Option<(String, TakeBack)>,
}

static SAID: GlobalSignal<Option<Said>> = Signal::global(|| None);

/// Say `words` over the player bar, for a few seconds.
pub fn say(_: Player, words: impl Into<String>) {
    said_for(words.into(), None, SAID_FOR);
}

/// `say`, where no player is at hand.
pub fn say_failed(words: String) {
    said_for(words, None, SAID_FOR);
}

#[cfg(test)]
pub fn last_said() -> Option<String> {
    SAID.peek().as_ref().map(|said| said.words.clone())
}

/// `say`, with an Undo that does `undo`.
pub fn say_undo(words: String, undo: TakeBack) {
    said_for(words, Some(("Undo".into(), undo)), UNDO_FOR);
}

/// `say`, with a button called `name` that does `act`.
pub fn say_offer(words: String, name: String, act: TakeBack) {
    said_for(words, Some((name, act)), OFFER_FOR);
}

/// `say` why `track` can't go where it was wanted, then offer the place it
/// would go in at, once that is found.
pub fn say_where(player: Player, why: String, track: RemoteTrack) {
    say(player, why.clone());
    let turn = SAID.peek().as_ref().map(|said| said.turn);
    spawn_forever(async move {
        let (session, position) = (player.peek_session(), player.position.peek().0);
        let Ok(fits) = super::player::weigh(&session, position, track.id).await else { return };
        let spot = super::night::spot(&session, position, local_seconds().await, &fits);
        // Something else was said meanwhile, or this was read long ago.
        if SAID.peek().as_ref().map(|said| said.turn) == turn {
            say_offer(why, super::night::offer_words(&spot), Rc::new(move || ask(player, track.clone())));
        }
    });
}

fn said_for(words: String, offer: Option<(String, TakeBack)>, time: Duration) {
    let turn = SAID.peek().as_ref().map_or(0, |said| said.turn) + 1;
    *SAID.write() = Some(Said { turn, words, offer });
    spawn_forever(async move {
        tokio::time::sleep(time).await;
        if SAID.peek().as_ref().is_some_and(|said| said.turn == turn) {
            *SAID.write() = None;
        }
    });
}

/// How many things slow to come were asked for, to know the last.
static WISHES: AtomicU64 = AtomicU64::new(0);

/// What was on when something slow to come was asked for, to take its place:
/// here, it is played only if nothing else was put on since, here or in the
/// room gone to, nor asked for.
#[derive(Clone, Debug)]
pub struct Since {
    wish: u64,
    on: PutOn,
    /// The tracks put next by hand.
    next: Vec<i64>,
}

/// What was put on, and in which room. Not the queue as it is: the server adds
/// to one that goes on by itself.
#[derive(Clone, Debug, PartialEq)]
struct PutOn {
    room: Option<i64>,
    set: Option<i64>,
    what: Option<What>,
    /// The first of its tracks: the same radio put on again is another.
    first: Option<i64>,
}

/// Something was asked for: whatever slow was, before, is not wanted any more.
pub fn wish() -> u64 {
    WISHES.fetch_add(1, Relaxed) + 1
}

impl PutOn {
    fn now(player: Player) -> Self {
        PutOn {
            room: player.room.peek().as_ref().map(|room| room.id),
            set: player.set.peek().as_ref().map(|set| set.id),
            what: player.what.peek().clone(),
            first: player.queue.peek().first().map(|track| track.id),
        }
    }
}

impl Since {
    pub fn now(player: Player) -> Self {
        Since { wish: wish(), on: PutOn::now(player), next: player.next.peek().clone() }
    }

    /// Whether it is the last thing asked for.
    pub fn wanted(&self) -> bool {
        self.wish == WISHES.load(Relaxed)
    }

    /// Whether it may be played. Says so when something else is on, but not
    /// when something else was asked for, which will be seen to come.
    pub fn holds(&self, player: Player) -> bool {
        if !self.wanted() {
            return false;
        }
        // One put next since would be lost; one played since is only gone by.
        let holds = self.on == PutOn::now(player) && player.next.peek().iter().all(|id| self.next.contains(id));
        if !holds {
            say(player, "The queue changed meanwhile, so it was left as it is");
        }
        holds
    }
}

/// Take `words` down, if they are what is said.
pub fn unsay(words: &str) {
    if SAID.peek().as_ref().is_some_and(|said| said.words == words) {
        *SAID.write() = None;
    }
}

#[cfg(test)]
pub fn said() -> Option<String> {
    SAID.peek().as_ref().map(|said| said.words.clone())
}

/// Say that only requests are taken here now.
pub fn only_requests(player: Player) {
    let set = player.set.peek().as_ref().map(|set| set.name.clone());
    say(player, set.map_or(ONLY_REQUESTS.to_string(), |set| format!("“{set}” is playing: you can request tracks, one at a time")));
}

/// Ask for `track` where someone else runs the set, and say where it went.
pub fn ask(player: Player, track: RemoteTrack) {
    spawn_forever(async move {
        let title = track.title.clone();
        say(player, format!("Finding a place for “{title}”…"));
        let now = local_seconds().await;
        match request(player, track, now).await {
            Ok(went) => say(player, format!("“{title}” {went}")),
            Err(why) => say(player, format!("“{title}” could not be requested: {why}")),
        }
    });
}

/// *Play next* of one track, saying where it comes: nothing on the page shows
/// it.
pub fn play_next(player: Player, generator: Generator, track: RemoteTrack) {
    if *player.may.peek() == May::Request {
        return ask(player, track);
    }
    let session = player.peek_session();
    // The queue may hold it under another release's id, which is the one its
    // row and the mixes know it by.
    let row = session.row_of(&track);
    let track = row.map_or(track, |row| session.queue[row].clone());
    let title = track.title.clone();
    if let Some(why) = session.stays(&track, true) {
        return say(player, format!("“{title}” {why}"));
    }
    // A mix playing takes it in by its own edit, and says how that went.
    if session.mixed(session.index).is_some() {
        if row.is_some_and(|row| row < session.index) {
            say(player, format!("“{title}” has played already, and the mix playing can't take it in again"));
        } else {
            put_next(player, generator, track);
        }
        return;
    }
    put_next(player, generator, track);
    say(player, match session.by_hand().len() {
        _ if session.queue.is_empty() => format!("“{title}” plays"),
        0 => format!("“{title}” plays next"),
        before => format!("“{title}” plays next, after the {before} you put before"),
    });
}

/// What the menu says of a room.
pub fn room_words(room: &RoomNow) -> String {
    let title = room.title.as_deref().unwrap_or_default();
    match (&room.host, room.busy) {
        _ if !room.ready => "its speaker is not connected".into(),
        (_, false) => "nothing playing".into(),
        (Some(host), _) => format!("{host} · {title}{}", if room.playing { "" } else { " · paused" }),
        (None, _) => format!("{title}{}", if room.playing { "" } else { " · paused" }),
    }
}

/// What picking a room does with the music playing here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// One's own music moves there.
    Bring,
    /// The room is followed as it is.
    Join,
}

/// One's music goes along only into a room with nothing left to play, and
/// only when it is playing.
pub fn picked(room: &RoomNow, own_playing: bool) -> Pick {
    if own_playing && !room.busy && room.ready {
        Pick::Bring
    } else {
        Pick::Join
    }
}

/// What the menu asks before doing it.
#[derive(Clone, PartialEq)]
enum Asks {
    /// Play one's own music over what is queued in the room.
    Over(i64, String),
    /// Take the room's music along, for the people left there, and over
    /// one's own queue.
    Take(i64, String),
}

/// Move one's own music to the room and follow it there.
async fn bring(player: Player, id: i64, name: String, over: bool) {
    match backend().bring_to_room(id, over).await {
        // Already there, it has only changed what plays.
        Ok(()) => go(player, Some((id, name))),
        Err(err) => say(player, format!("Your music stayed here: {}", super::generate::failure(&err))),
    }
}

async fn take(player: Player, id: i64) {
    match backend().take_from_room(id).await {
        Ok(()) => go(player, None),
        Err(err) => say(player, format!("The music stayed there: {}", super::generate::failure(&err))),
    }
}

/// The speaker button's menu: one's own devices, then the rooms.
#[component]
pub fn PlaceMenu(close: EventHandler<()>) -> Element {
    let player = use_context::<Player>();
    let mut rooms = use_signal(Vec::<RoomNow>::new);
    let mut asks = use_signal(|| None::<Asks>);
    // How much one's own queue holds, once the server has said.
    let mut own = use_signal(|| None::<usize>);
    use_future(move || async move {
        loop {
            if let Ok(found) = backend().rooms().await {
                if *rooms.peek() != found {
                    rooms.set(found);
                }
            }
            tokio::time::sleep(LOOKS_EVERY).await;
        }
    });

    let me = player.me.read().unwrap_or_default();
    let output = *player.output.read();
    let devices = player.devices.read().clone();
    let room = player.room.read().clone();
    let playing = *player.playing.read();
    let guest = *player.may.read() == May::Request;
    let queued = !player.queue.read().is_empty();
    // This device is the room's speaker: its place is there.
    let speaks = room.as_ref().is_some_and(|room| room.speakers.contains(&me));
    let speakers: Vec<_> = room
        .as_ref()
        .map(|room| devices.iter().filter(|device| room.speakers.contains(&device.device_id)).cloned().collect())
        .unwrap_or_default();

    // How much of one's own queue taking the music along would replace.
    let here = room.as_ref().map(|room| room.id);
    use_effect(use_reactive!(|here| {
        if here.is_some() {
            spawn(async move {
                if let Ok(session) = backend().session(Whose::Ours).await {
                    own.set(Some(session.queue.len()));
                }
            });
        }
    }));

    if let Some(asked) = asks() {
        let (question, yes) = match &asked {
            Asks::Over(_, name) => (format!("Play your music in {name} instead of what is queued there?"), "Play mine"),
            Asks::Take(_, name) => {
                let theirs = format!("{name} will stop.");
                let mine = if own() == Some(0) { "" } else { " It replaces your own queue." };
                (format!("Bring this music with you? {theirs}{mine}"), "Bring it")
            }
        };
        return rsx! {
            div { class: "place-ask", role: "alertdialog", "aria-label": "{question}",
                p { "{question}" }
                div { class: "place-ask-actions",
                    button { onclick: move |_| asks.set(None), "Never mind" }
                    button {
                        class: "primary",
                        onclick: move |_| {
                            let asked = asked.clone();
                            // Goes on after the menu is closed.
                            spawn_forever(async move {
                                match asked {
                                    Asks::Over(id, name) => bring(player, id, name, true).await,
                                    Asks::Take(id, _) => take(player, id).await,
                                }
                            });
                            close.call(());
                        },
                        "{yes}"
                    }
                }
            }
        };
    }

    // The rooms and the other devices are the night's.
    if let Some(alone) = player.alone.read().clone() {
        return rsx! {
            div { class: "menu-head", span { class: "title", "{ONLY_HERE}" } }
            button {
                class: "menu-item",
                onclick: move |_| {
                    super::player::rejoin(player);
                    close.call(());
                },
                span { class: "output-device ellipsis", "Back to {alone.night}" }
            }
        };
    }

    rsx! {
        if let Some(room) = room.clone().filter(|_| speaks) {
            div { class: "menu-head", span { class: "title", "This device is {room.name}" } }
            p { class: "place-note muted", "It plays the room's queue. Settings can give it back to you." }
        } else if let Some(room) = room.clone() {
            div { class: "menu-head", span { class: "title", "Just me" } }
            button {
                class: "menu-item",
                onclick: move |_| {
                    go(player, None);
                    close.call(());
                },
                span { class: "output-device ellipsis", "Back to my own queue" }
            }
            if queued && !guest {
                button {
                    class: "menu-item",
                    onclick: move |_| {
                        // Asked unless it is known to disturb nothing.
                        let alone = rooms.peek().iter().find(|now| now.room.id == room.id).is_some_and(|now| now.with.len() <= 1);
                        if !alone || *own.peek() != Some(0) {
                            asks.set(Some(Asks::Take(room.id, room.name.clone())));
                        } else {
                            let id = room.id;
                            spawn_forever(async move { take(player, id).await });
                            close.call(());
                        }
                    },
                    span { class: "output-device ellipsis", "Bring this music with me" }
                }
            }
        } else {
            div { class: "menu-head", span { class: "title", "Play on" } }
            for device in devices {
                button {
                    key: "{device.device_id}",
                    class: if output == Some(device.device_id) { "menu-item checked" } else { "menu-item" },
                    onclick: move |_| {
                        send_output(player, Some(device.device_id));
                        close.call(());
                    },
                    span { class: "output-device ellipsis", "{device.name}" }
                    if device.device_id == me {
                        span { class: "muted output-here", "this device" }
                    }
                }
            }
        }
        if !rooms.read().is_empty() && !speaks {
            div { class: "menu-rule" }
            div { class: "menu-head", span { class: "title", "Rooms" } }
            for now in rooms() {
                {
                    let current = here == Some(now.room.id);
                    let words = room_words(&now);
                    let (id, name) = (now.room.id, now.room.name.clone());
                    // One's own music: playing here, or left when coming in.
                    let has = if here.is_none() { playing } else { own().is_some_and(|tracks| tracks > 0) };
                    let mine = now.busy && now.guarded.is_none() && now.ready && has;
                    let over = name.clone();
                    let picks = picked(&now, playing && here.is_none());
                    rsx! {
                        button {
                            key: "{id}",
                            class: if current { "menu-item place-room checked" } else { "menu-item place-room" },
                            onclick: move |_| {
                                if !current {
                                    match picks {
                                        Pick::Join => go(player, Some((id, name.clone()))),
                                        Pick::Bring => {
                                            let name = name.clone();
                                            spawn_forever(async move { bring(player, id, name, false).await });
                                        }
                                    }
                                }
                                close.call(());
                            },
                            span { class: "output-device ellipsis", "{now.room.name}" }
                            span { class: "muted place-words ellipsis", "{words}" }
                        }
                        if mine {
                            button {
                                class: "menu-item place-over",
                                onclick: move |_| asks.set(Some(Asks::Over(id, over.clone()))),
                                "Play my music here instead"
                            }
                        }
                    }
                }
            }
        }
        // More than one speaker in the room: which one sounds.
        if speakers.len() > 1 && !guest {
            div { class: "menu-rule" }
            div { class: "menu-head", span { class: "title", "Speaker" } }
            for device in speakers {
                button {
                    key: "{device.device_id}",
                    class: if output == Some(device.device_id) { "menu-item checked" } else { "menu-item" },
                    onclick: move |_| {
                        send_output(player, Some(device.device_id));
                        close.call(());
                    },
                    span { class: "output-device ellipsis", "{device.name}" }
                }
            }
        }
        // Stops the sound everywhere; the queue and the position stay for
        // whichever device plays next.
        if output.is_some() && !guest {
            div { class: "menu-rule" }
            button {
                class: "menu-item danger",
                onclick: move |_| {
                    send_output(player, None);
                    close.call(());
                },
                if let Some(room) = &room { "Stop {room.name}" } else { "Stop playing everywhere" }
            }
        }
    }
}

/// What a room does not let one do now, if anything: its speaker is away, or
/// someone else's set plays.
pub fn line_words(room: &InRoom, connected: &[i64], may: May, set: Option<&str>) -> Option<String> {
    if room.speakers.is_empty() {
        return Some(format!("{} has no speaker yet: choose one in Settings", room.name));
    }
    if !connected.iter().any(|id| room.speakers.contains(id)) {
        return Some(format!("{}'s speaker is not connected: nothing can play there", room.name));
    }
    if may == May::All {
        return None;
    }
    let set = set.unwrap_or("A set");
    Some(match room.host.and_then(|host| room.name_of(host)) {
        Some(host) => format!("{} · “{set}” is {host}'s to run: you can request tracks", room.name),
        None => format!("{} · “{set}” is playing: you can request tracks", room.name),
    })
}

/// The people who put `tracks` in a room by hand, as a card's title.
pub fn added_words(room: &InRoom, tracks: &[i64]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for name in tracks.iter().filter_map(|&track| room.adder(track)) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    match names.split_last() {
        None => "Added by hand".into(),
        Some((one, [])) => format!("Added by {one}"),
        Some((last, before)) => format!("Added by {} and {last}", before.join(", ")),
    }
}

/// Whether the edit an undo would undo is a request of `me`: all a guest may
/// undo.
fn my_request(undo: Option<&str>, me: &str) -> bool {
    undo.is_some_and(|label| label.starts_with("request ") && label.ends_with(&format!(" ({me})")))
}

/// That what plays is this device's alone, and the way back to the night.
#[component]
pub fn AloneLine() -> Element {
    let player = use_context::<Player>();
    let Some(alone) = player.alone.read().clone() else { return rsx! {} };
    rsx! {
        div { class: "room-line alone", role: "status",
            span { "{ONLY_HERE}" }
            button { onclick: move |_| super::player::rejoin(player), {super::icons::back()} span { class: "ellipsis", "Back to {alone.night}" } }
        }
    }
}

/// The line over the player bar, and the last word said.
#[component]
pub fn RoomLine() -> Element {
    let player = use_context::<Player>();
    let mut full_open = player.full_open;
    let alone = player.alone.read().is_some();
    let me = use_context::<super::Me>().0;
    // What an undo came to, once it is known, whoever pressed it.
    let mut seen = use_signal(|| player.undone.peek().clone());
    use_effect(move || {
        let now = player.undone.read().clone();
        if now != *seen.peek() {
            seen.set(now.clone());
            if let Some((_, words)) = now {
                let mut letters = words.chars();
                let first = letters.next().map(|first| first.to_uppercase().to_string()).unwrap_or_default();
                say(player, format!("{first}{}", letters.as_str()));
            }
        }
    });
    // It is the night's own that is gone, which the bar and the night say.
    let away = player.away.read().is_some();
    let line = player.room.read().as_ref().filter(|_| !away).and_then(|room| {
        let connected: Vec<i64> = player.devices.read().iter().map(|device| device.device_id).collect();
        let set = player.set.read().as_ref().map(|set| set.name.clone());
        line_words(room, &connected, *player.may.read(), set.as_deref())
    });
    // What a guest cannot use is taken off the screen by it, see `.guest` in
    // the stylesheet.
    let guest = *player.may.read() == May::Request;
    // They are for a set, whose night has them.
    let night = player.set.read().as_ref().is_some_and(|set| !set.ended);
    let waiting = player.room.read().as_ref().map(|room| (room.name.clone(), player.crate_tracks.read().len())).filter(|(_, waiting)| night && *waiting > 0);
    rsx! {
        if alone {
            AloneLine {}
        } else if let Some(line) = line {
            div { class: if guest { "room-line guest" } else { "room-line" }, role: "status",
                "{line}"
                if guest && my_request(player.undo.read().as_deref(), me.read().as_ref().map_or("", |device| device.user.as_str())) {
                    button { class: "link", onclick: move |_| super::player::undo_edit(player), "Undo my request" }
                }
            }
        } else if let Some((name, waiting)) = waiting {
            div { class: "room-line", role: "status",
                if waiting == 1 { "{name} · 1 request to look at" } else { "{name} · {waiting} requests to look at" }
                button {
                    class: "link",
                    onclick: move |_| {
                        *super::night::SHEET.write() = Some(super::night::Sheet::Request);
                        full_open.set(true);
                    },
                    "Look at them"
                }
            }
        } else if let Some(room) = player.room.read().as_ref() {
            // On a phone alone: the speaker button has room for the name on
            // a wide screen.
            div { class: "room-line here", "{room.name}" }
        }
        if let Some(Said { words, offer, .. }) = SAID() {
            div { class: "added-line", role: "status",
                span { "{words}" }
                if let Some((name, act)) = offer {
                    button {
                        class: "link",
                        onclick: move |_| {
                            *SAID.write() = None;
                            act();
                        },
                        "{name}"
                    }
                }
            }
        }
    }
}

/// The rooms, in the settings of an admin device.
#[component]
pub fn RoomsPanel() -> Element {
    let family = use_context::<Family>();
    let me = use_context::<super::Me>().0;
    let mut rooms = use_signal(|| None::<Vec<RoomNow>>);
    let mut name = use_signal(String::new);
    let mut made = use_signal(|| 0);
    let mut failed = use_signal(|| None::<String>);
    let refresh = move || {
        spawn(async move {
            if let Ok(found) = backend().rooms().await {
                rooms.set(Some(found));
            }
        });
    };
    use_future(move || async move { refresh() });

    let Some(device) = me.read().clone().filter(|device| device.scope == Scope::Admin) else {
        return rsx! {};
    };
    let keep = move |id: Option<i64>, edit: RoomEdit| {
        spawn(async move {
            match backend().keep_room(id, &edit).await {
                Ok(_) => {
                    failed.set(None);
                    if id.is_none() {
                        name.set(String::new());
                        made += 1;
                    }
                }
                Err(err) => failed.set(Some(super::generate::failure(&err))),
            }
            refresh();
        });
    };
    let make = move || {
        let wanted = name.peek().trim().to_string();
        if !wanted.is_empty() {
            keep(None, RoomEdit { name: Some(wanted), ..RoomEdit::default() });
        }
    };

    rsx! {
        section { class: "panel setting rooms",
            h2 { "Rooms" }
            p { class: "muted",
                "A room is a speaker with a queue of its own that several people control. Pick it from the speaker button in the player bar."
            }
            for now in rooms().unwrap_or_default() {
                RoomCard {
                    key: "{now.room.id}",
                    room: now.room.clone(),
                    this_device: device.id,
                    family,
                    keep: move |(id, edit)| keep(Some(id), edit),
                    remove: move |id| {
                        spawn(async move {
                            match backend().remove_room(id).await {
                                Ok(()) => failed.set(None),
                                Err(err) => failed.set(Some(super::generate::failure(&err))),
                            }
                            refresh();
                        });
                    },
                }
            }
            div { class: "family-add",
                input {
                    class: "search",
                    placeholder: "a new room, e.g. Living room",
                    "aria-label": "the new room's name",
                    // Remade once a room is made rather than drawn from `name`,
                    // which a quick typist would be ahead of.
                    key: "{made}",
                    oninput: move |event| name.set(event.value()),
                    onkeydown: move |event| {
                        if event.key() == Key::Enter {
                            make();
                        }
                    },
                }
                button { class: "primary", disabled: name.read().trim().is_empty(), onclick: move |_| make(), "Make a room" }
            }
            if let Some(message) = failed() {
                p { class: "error", "{message}" }
            }
        }
    }
}

/// `ids` with `id` put in or taken out.
fn toggled(ids: &[i64], id: i64) -> Vec<i64> {
    if ids.contains(&id) {
        ids.iter().copied().filter(|each| *each != id).collect()
    } else {
        ids.iter().copied().chain([id]).collect()
    }
}

#[component]
fn RoomCard(room: Room, this_device: i64, family: Family, keep: EventHandler<(i64, RoomEdit)>, remove: EventHandler<i64>) -> Element {
    let mut arming = use_signal(|| false);
    let id = room.id;
    let people = family.people.read().clone();
    // This one first: a room is mostly made on the device that will be it.
    let mut devices = family.devices.read().clone();
    devices.sort_by_key(|device| device.id != this_device);
    rsx! {
        div { class: "room-card",
            div { class: "room-head",
                input {
                    key: "{room.name}",
                    class: "room-name",
                    "aria-label": "the room's name",
                    value: "{room.name}",
                    onchange: move |event: Event<FormData>| keep.call((id, RoomEdit { name: Some(event.value()), ..RoomEdit::default() })),
                }
                button {
                    class: if arming() { "chip danger armed" } else { "chip danger" },
                    onclick: move |_| {
                        if arming() {
                            remove.call(id);
                        } else {
                            arming.set(true);
                        }
                    },
                    if arming() { "confirm: remove it" } else { "remove" }
                }
            }
            div { class: "room-part",
                h3 { class: "muted", "Its speaker" }
                div { class: "room-chips",
                    for device in devices {
                        {
                            let on = room.speakers.contains(&device.id);
                            let speakers = toggled(&room.speakers, device.id);
                            rsx! {
                                button {
                                    key: "{device.id}",
                                    class: if on { "chip active" } else { "chip" },
                                    aria_pressed: on,
                                    onclick: move |_| keep.call((id, RoomEdit { speakers: Some(speakers.clone()), ..RoomEdit::default() })),
                                    "{device.name}"
                                    if device.id == this_device { " (this device)" }
                                }
                            }
                        }
                    }
                }
                p { class: "muted room-hint", "A speaker plays only the room's queue, whoever holds it, until it is taken out here." }
            }
            div { class: "room-part",
                h3 { class: "muted", "Who controls it" }
                div { class: "room-chips",
                    for person in people {
                        {
                            let on = room.people.contains(&person.id);
                            let chosen = toggled(&room.people, person.id);
                            rsx! {
                                button {
                                    key: "{person.id}",
                                    class: if on { "chip active" } else { "chip" },
                                    aria_pressed: on,
                                    onclick: move |_| keep.call((id, RoomEdit { people: Some(chosen.clone()), ..RoomEdit::default() })),
                                    "{person.name}"
                                }
                            }
                        }
                    }
                }
                label { class: "room-home",
                    input {
                        r#type: "checkbox",
                        checked: room.home,
                        onchange: move |event: Event<FormData>| keep.call((id, RoomEdit { home: Some(event.checked()), ..RoomEdit::default() })),
                    }
                    "Anyone at home too"
                }
                p { class: "muted room-hint", "People chosen here control it from anywhere. At home is the same network as its speaker." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now(busy: bool, playing: bool, ready: bool) -> RoomNow {
        RoomNow { busy, playing, ready, title: Some("Harbour".into()), host: Some("Sam".into()), ..RoomNow::default() }
    }

    #[test]
    fn music_goes_along_only_into_a_silent_room() {
        assert_eq!(picked(&now(false, false, true), true), Pick::Bring);
        assert_eq!(picked(&now(false, false, true), false), Pick::Join);
        assert_eq!(picked(&now(true, true, true), true), Pick::Join);
        assert_eq!(picked(&now(true, false, true), true), Pick::Join, "paused is not silent");
        assert_eq!(picked(&now(false, false, false), true), Pick::Join, "no speaker to play it");
    }

    #[test]
    fn a_room_says_what_it_plays() {
        assert_eq!(room_words(&now(true, true, true)), "Sam · Harbour");
        assert_eq!(room_words(&now(true, false, true)), "Sam · Harbour · paused");
        assert_eq!(room_words(&now(false, false, true)), "nothing playing");
        assert_eq!(room_words(&now(true, true, false)), "its speaker is not connected");
    }

    #[test]
    fn the_line_says_why_something_cannot_be_done() {
        let room = InRoom { name: "Living room".into(), speakers: vec![9], host: Some(1), people: vec![(1, "Sam".into())], ..InRoom::default() };
        assert_eq!(line_words(&room, &[9, 2], May::All, None), None);
        assert_eq!(line_words(&room, &[2], May::All, None).as_deref(), Some("Living room's speaker is not connected: nothing can play there"));
        assert_eq!(line_words(&room, &[9], May::Request, Some("Friday")).as_deref(), Some("Living room · “Friday” is Sam's to run: you can request tracks"));
        let new = InRoom { speakers: vec![], ..room };
        assert_eq!(line_words(&new, &[2], May::All, None).as_deref(), Some("Living room has no speaker yet: choose one in Settings"));
    }

    #[test]
    fn a_card_added_by_several_names_each_once() {
        let room = InRoom { added: vec![(1, 1), (2, 2), (3, 1)], people: vec![(1, "Sam".into()), (2, "Lou".into())], ..InRoom::default() };
        assert_eq!(added_words(&room, &[1, 3]), "Added by Sam");
        assert_eq!(added_words(&room, &[1, 2, 3]), "Added by Sam and Lou");
        assert_eq!(added_words(&room, &[9]), "Added by hand");
    }

    #[test]
    fn only_ones_own_request_is_ones_to_undo() {
        assert!(my_request(Some("request Night ferry (Lou)"), "Lou"));
        assert!(!my_request(Some("request Night ferry (Sam)"), "Lou"));
        assert!(!my_request(Some("drop Night ferry (Lou)"), "Lou"));
        assert!(!my_request(None, "Lou"));
    }

    #[test]
    fn a_choice_is_put_in_or_taken_out() {
        assert_eq!((toggled(&[1, 2], 2), toggled(&[1], 2)), (vec![1], vec![1, 2]));
    }
}
