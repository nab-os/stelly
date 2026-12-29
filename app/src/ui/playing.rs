//! The player, over whatever page shows: what plays, large, by what it is
//! called and where it came from, and what is done with it. Opened from the
//! bar, shut by its arrow, Back or Escape, and the page under it is as it was.
//! On a computer it leaves the bar and the open queue in view; on a phone it
//! covers everything, and the queue opens over it.
//!
//! It takes the shape of what plays: a station has its two faders, a set says
//! what comes next.

use super::live::{gap_level, trouble_words};
use super::menu::{menu_button, ContextMenu, MenuTarget};
use super::player::{clock, go_back, play_whole, step, toggle, turn_down, use_steps, OutputPicker, Player, SeekLine, Times};
use super::queue::use_clock;
use super::screens::toggle_like;
use super::station::{dig_near, Tuner};
use super::{album_link, artist_link, icons, open_remote_track, Cover, Library, LocalIds, MapView, Selection};
use crate::api::{DigAnswer, Recipe};
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use crate::session::{length_at, GroupKind, Kind, May, Playing, Trouble, What};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use stelly_core::mixing::Level;

/// What `what` is, over its name. `set`, the one playing, says when its slot
/// ends, and `endless` whether the queue goes on by itself, which on an older
/// server a radio may not.
pub fn kind_words(what: &What, set: Option<&Playing>, endless: bool) -> String {
    match &what.kind {
        Kind::Album { .. } => "Album".into(),
        Kind::Playlist { .. } => "Playlist".into(),
        Kind::Likes => "Your library".into(),
        Kind::Track => "One track".into(),
        Kind::Artist { .. } => "Artist".into(),
        Kind::Radio if endless => "Radio, goes on by itself".into(),
        Kind::Radio => "Radio".into(),
        Kind::Dig => "Dig, 30 seconds each".into(),
        Kind::Mix => "Mix".into(),
        Kind::Rehearsal { .. } => "Rehearsing".into(),
        Kind::List => "Playing from".into(),
        Kind::Night { .. } => match set {
            Some(set) if set.ended => "This set is over".into(),
            Some(Playing { slot: Some(slot), .. }) => format!("Live, ends {:02}:{:02}", slot.end / 60, slot.end % 60),
            _ => "Live".into(),
        },
    }
}

/// Over the bar: the way back to what a dig took the place of.
#[component]
pub fn BackTo() -> Element {
    let player = use_context::<Player>();
    let Some(name) = player.back_to.read().clone().filter(|_| *player.may.read() == May::All) else { return rsx! {} };
    rsx! {
        button { class: "back-to", onclick: move |_| go_back(player), {icons::back()} span { class: "ellipsis", "Back to {name}" } }
    }
}

/// The line under the title in the bar: what plays, by name. One track by
/// itself is named already, and says whose it is.
#[component]
pub fn FromLine(artist: String) -> Element {
    let player = use_context::<Player>();
    let session = player.session();
    let Some(what) = session.what_plays() else { return rsx! {} };
    let set = session.set.as_ref();
    match what.kind {
        Kind::Night { .. } if set.is_some_and(|set| set.ended) => rsx! { span { class: "now-from", "{what.name}, over" } },
        Kind::Night { .. } => {
            let length = session.length(session.index);
            let left = length.map(|length| format!(", {} left", clock((length - player.position.read().0).max(0.0))));
            let words = format!("Live, {}{}", what.name, left.unwrap_or_default());
            rsx! { span { class: "now-from on-air", "{words}" } }
        }
        Kind::Track => rsx! { span { class: "now-from", "{artist}" } },
        Kind::Rehearsal { .. } => {
            // What is waited for, over the hour, which stands still then.
            let trouble = player.trouble.read().clone();
            let hour = session.rehearsal.as_ref().zip(session.night_second(player.position.read().0)).map(|(rehearsal, second)| format!(", {}", rehearsal.hour(second))).unwrap_or_default();
            let hour = match trouble {
                Some(Trouble::Rendering) => ", rendering…".to_string(),
                Some(Trouble::Unmixed { .. }) => format!("{hour}, not mixed"),
                _ => hour,
            };
            // Apart, so that a long name never hides the hour.
            rsx! {
                span { class: "now-rehearsed", "Rehearsing {what.name}" }
                span { class: "now-from", "{hour}" }
            }
        }
        Kind::Dig => rsx! {
            span { class: "now-artist", "{artist}" }
            span { class: "now-from", "Dig: {what.name}" }
        },
        _ => rsx! {
            if artist != what.name {
                span { class: "now-artist", "{artist}" }
            }
            span { class: "now-from", "{what.name}" }
        },
    }
}

/// Escape shuts one thing, the topmost of those over the page: the question
/// before a set is ended, the queue where it is a drawer over the player, the
/// player, the queue beside it, and the map under them all. Menus shut
/// themselves, see keys.js.
fn use_escape(player: Player) {
    let (mut queue_open, mut full_open) = (player.queue_open, player.full_open);
    let mut map_open = use_context::<MapView>().map_open;
    use_future(move || async move {
        let mut handle = document::eval(
            r#"document.addEventListener('keydown', (event) => {
                if (event.key !== 'Escape' || event.defaultPrevented) return;
                const at = event.target;
                if (at && (at.isContentEditable || ['TEXTAREA', 'SELECT'].includes(at.tagName) || (at.tagName === 'INPUT' && at.type !== 'range'))) return;
                const asks = document.querySelector('.guard');
                if (asks) return asks.click();
                if (document.querySelector('.context-menu, .tour, .mix-drag-ghost')) return;
                dioxus.send(window.matchMedia('(max-width: 900px)').matches);
            });"#,
        );
        while let Ok(narrow) = handle.recv::<bool>().await {
            if *full_open.peek() && !(narrow && *queue_open.peek()) {
                full_open.set(false);
            } else if *queue_open.peek() {
                queue_open.set(false);
            } else if *map_open.peek() {
                map_open.set(false);
            }
        }
    });
}

#[component]
pub fn PlayingNow() -> Element {
    let player = use_context::<Player>();
    let mut open = player.full_open;
    let library = use_context::<Library>();
    use_escape(player);
    let map_open = use_context::<MapView>().map_open;
    // Gone to a page or the map from it: that is what is wanted, the page
    // already behind it too, which is written again when it is gone to.
    use_effect(move || {
        library.view.read();
        open.set(false);
    });
    use_effect(move || {
        if map_open() {
            open.set(false);
        }
    });
    // Emptied, it has nothing to show, nor when something else is put on.
    let playing = use_memo(move || !player.queue.read().is_empty());
    use_effect(move || {
        if !playing() {
            open.set(false);
        }
    });
    if !open() || !playing() {
        return rsx! {};
    }
    rsx! {
        section {
            class: if *player.queue_open.read() { "playing-now beside-queue" } else { "playing-now" },
            role: "dialog",
            "aria-label": "Now playing",
            tabindex: "-1",
            onmounted: move |panel| async move {
                let _ = panel.set_focus(true).await;
            },
            Shape {}
        }
    }
}

#[component]
fn Shape() -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let local = use_context::<LocalIds>();
    let selection = use_context::<Selection>().0;
    let menu = use_context::<ContextMenu>().0;
    let (mut open, mut queue_open) = (player.full_open, player.queue_open);
    let seeking = use_signal(|| None::<f64>);
    let steps = use_steps(player);
    library.ensure_liked_loaded();

    let session = player.session();
    let index = session.index;
    let Some((track, what)) = session.current().cloned().zip(session.what_plays()) else { return rsx! {} };
    let playing = *player.playing.read();
    let liked = library.is_liked("track", &track.id.to_string());
    let listed = length_at(&session.queue, &session.groups, &session.mixing, index).unwrap_or(0.0);
    let digging = what.kind == Kind::Dig;
    let part = session.part_at(index).cloned();
    let (rehearsing, rehearsed) = match what.kind {
        Kind::Rehearsal { set } => (true, set),
        _ => (false, None),
    };
    // Gone through fast, by the arrows.
    let fast = digging || rehearsing;
    let station = session.group_of(track.id).and_then(|group| match &group.kind {
        GroupKind::Generated { recipe: recipe @ Recipe::Station { .. } } if !digging => Some((group.id, recipe.clone())),
        _ => None,
    });
    let live = session.set.as_ref().is_some_and(|set| !set.ended);
    let here = player.output.read().zip(*player.me.read()).is_none_or(|(output, me)| output == me);
    let cut_off = use_context::<super::Space>().offline.read().is_some();
    // Said over its night, when it has one.
    let said = player.trouble.read().clone().filter(|trouble| rehearsed.is_none() || !super::rehearse::waits(trouble));
    let trouble = match said.as_ref().and_then(|trouble| trouble_words(trouble, here)) {
        _ if cut_off && !here => Some((false, "The server doesn't answer".to_string(), "This device can't tell if it still plays.")),
        None if cut_off => Some((false, "The server doesn't answer".to_string(), "The music goes on for as long as this device holds it.")),
        said => said,
    };
    let words = match &part {
        None if digging => "Dig, this one whole".to_string(),
        _ => kind_words(&what, session.set.as_ref(), *player.endless.read()),
    };
    let guest = *player.may.read() == May::Request;

    rsx! {
        header { class: "playing-head",
            button { class: "icon-btn", "aria-label": "Close", onclick: move |_| open.set(false), {icons::chevron()} }
            div { class: "playing-from",
                span { class: if live { "muted on-air" } else { "muted" }, "{words}" }
                b { class: "ellipsis", "{what.name}" }
            }
            button {
                class: if queue_open() { "icon-btn active" } else { "icon-btn" },
                "aria-label": "Queue",
                "aria-expanded": "{queue_open()}",
                onclick: move |_| queue_open.toggle(),
                {icons::queue()}
            }
        }
        div { class: "playing-body",
            // In a list of one, so that another track's is another element.
            for url in std::iter::once(track.image.clone()) {
                Cover { key: "{track.id}", url, class: "hero-art playing-art eager" }
            }
            div { class: "playing-side",
                if let Some((silent, words, more)) = trouble {
                    p { class: if silent { "playing-trouble silent" } else { "playing-trouble" }, role: "alert", "{words}. {more}" }
                }
                div { class: "playing-names",
                    div { class: "playing-title",
                        button {
                            class: "playing-name",
                            onclick: {
                                let track = track.clone();
                                move |_| open_remote_track(library, selection, &local, track.clone())
                            },
                            "{track.title}"
                        }
                        div { class: "playing-by",
                            {artist_link(library, track.artist_id, track.artist.clone(), "")}
                            // An album names itself above.
                            if !track.album.is_empty() && track.album != what.name {
                                {album_link(library, &track, "muted")}
                            }
                        }
                    }
                    {menu_button(menu, MenuTarget::QueueEntry(index))}
                }
                if let Some(why) = part.as_ref().map(|part| part.why.clone()).filter(|why| !why.is_empty()) {
                    p { class: "playing-why", "{why}" }
                }
                if let Some(set) = rehearsed {
                    super::rehearse::Rehearsed { set }
                }
                div { class: "playing-seek",
                    SeekLine { seeking, listed, class: "seek-wide" }
                    Times { seeking, listed }
                }
                if !guest {
                    div { class: "playing-ctl",
                        button { class: "icon-btn", "aria-label": "Previous", "data-key": fast.then_some("ArrowLeft"), disabled: !steps().0, onclick: move |_| step(player, -1), {icons::previous()} }
                        button {
                            class: "icon-btn play",
                            "aria-label": if playing { "Pause" } else { "Play" },
                            onclick: move |_| toggle(player),
                            if playing { {icons::pause()} } else { {icons::play()} }
                        }
                        button { class: "icon-btn", "aria-label": "Next", "data-key": fast.then_some("ArrowRight"), disabled: !steps().1, onclick: move |_| step(player, 1), {icons::next()} }
                    }
                }
                if let Some((group, recipe)) = station {
                    Tuner { group, recipe }
                }
                if live {
                    NextIn {}
                }
                if let Some(set) = rehearsed {
                    super::rehearse::Does { set }
                }
                div { class: if digging { "playing-does playing-answers" } else { "playing-does" },
                    if digging && !guest {
                        NotForMe { track: track.clone() }
                    }
                    button {
                        "data-key": digging.then_some("l"),
                        class: if liked { "liked" } else { "" },
                        "aria-pressed": "{liked}",
                        onclick: {
                            let id = track.id.to_string();
                            move |_| toggle_like("track", id.clone(), liked, library, player.status)
                        },
                        {icons::heart(liked)}
                        if liked { "Liked" } else { "Like" }
                        if digging { KeyName { name: "L" } }
                    }
                    // Of a set, it is kept already.
                    if rehearsed.is_none() {
                        super::kept::KeepButton { track: track.clone(), key_shown: digging }
                    }
                    if live {
                        button { onclick: move |_| { open.set(false); super::dj::open_dj(library, player) }, {icons::live()} "Steer in Live" }
                    }
                    if !fast {
                        OutputPicker { words: true }
                    }
                }
                if digging {
                    DigDoes { track: track.clone(), whole: part.is_none() }
                }
                if fast {
                    // The bar and what is over it are out of sight there.
                    div { class: "playing-foot phone-only", OutputPicker { words: true } BackTo {} }
                }
            }
        }
    }
}

/// The key that presses a button, shown on a wide screen; `assets/keys.js`
/// presses what carries it.
#[component]
pub fn KeyName(name: &'static str) -> Element {
    rsx! { kbd { class: "key-name", "aria-hidden": "true", "{name}" } }
}

/// The track playing never picked for them again, and on to the next.
#[component]
fn NotForMe(track: RemoteTrack) -> Element {
    let player = use_context::<Player>();
    rsx! {
        button {
            "data-key": "x",
            onclick: move |_| {
                let id = track.id;
                answer(id, Some(DigAnswer::Never));
                super::place::say_undo(format!("“{}” won't be suggested again", track.title), std::rc::Rc::new(move || answer(id, None)));
                turn_down(player);
            },
            {icons::close()}
            "Not for me"
            KeyName { name: "X" }
        }
    }
}

/// Say what one thinks of `track`; none takes it back.
fn answer(track: i64, said: Option<DigAnswer>) {
    spawn_forever(async move {
        if let Err(err) = backend().dig_answer(track, said).await {
            super::place::say_failed(super::generate::failure(&err));
        }
    });
}

/// What a dig offers of the track playing, besides what any track does.
#[component]
fn DigDoes(track: RemoteTrack, whole: bool) -> Element {
    let player = use_context::<Player>();
    let weights = use_context::<super::Weights>();
    if *player.may.read() == May::Request {
        return rsx! {};
    }
    rsx! {
        div { class: "playing-does playing-dig",
            // Said done rather than gone, so that nothing moves under a finger.
            button {
                class: if whole { "on" } else { "" },
                disabled: whole,
                onclick: move |_| play_whole(player),
                if whole { {icons::check()} "Playing whole" } else { {icons::play()} "Play it whole" }
            }
            button {
                "data-key": "m",
                onclick: move |_| dig_near(player, weights, track.id, &track.title),
                "More like this"
                KeyName { name: "M" }
            }
        }
    }
}

/// What the night goes on to: the next track, when it comes in, and whether
/// that is risky.
#[component]
fn NextIn() -> Element {
    let player = use_context::<Player>();
    let now = use_clock();
    let session = player.session();
    let Some(next) = session.queue.get(session.index + 1).cloned() else {
        return rsx! { p { class: "muted playing-last", "This is the last track." } };
    };
    let at = super::queue::night_rows(&session, player.position.peek().0, now()).into_iter().nth(session.index + 1).and_then(|row| row.at);
    let risky = gap_level(session.gap(session.index)).0 == Some(Level::Risky);
    rsx! {
        div { class: "playing-next",
            Cover { url: next.image.clone(), class: "thumb" }
            div { class: "queue-text",
                span { class: "muted", "Then" }
                span { class: "title ellipsis", "{next.title}" }
                span { class: "muted ellipsis", "{next.artist}" }
            }
            if risky { span { class: "mark-risky-word", "risky" } }
            if let Some(at) = at { span { class: "muted duration", "{at}" } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::sets::Slot;

    #[test]
    fn what_plays_is_said_by_what_it_is() {
        let words = |kind, set: Option<&Playing>| kind_words(&What::new(kind, "it"), set, true);
        assert_eq!(words(Kind::Radio, None), "Radio, goes on by itself");
        assert_eq!(kind_words(&What::new(Kind::Radio, "it"), None, false), "Radio");
        let set = Playing { slot: Some(Slot { start: 22 * 60, end: 2 * 60, ..Slot::default() }), ..Playing::default() };
        assert_eq!(words(Kind::Night { set: 1 }, Some(&set)), "Live, ends 02:00");
        assert_eq!(words(Kind::Night { set: 1 }, Some(&Playing { ended: true, ..set })), "This set is over");
        assert_eq!(words(Kind::Night { set: 1 }, Some(&Playing::default())), "Live");
    }
}
