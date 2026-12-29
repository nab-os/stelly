//! The Set screen's Live tab: what the person at the event looks at and
//! touches, on a phone held as a remote or on the desktop.
//!
//! - **Now** and **Next**: the track playing, as the DJ view's deck draws
//!   it, and the one coming in, with whether its way in is ready to be
//!   heard, see `next_state`.
//! - **Coming up**: the next three transitions after Next's way in, each
//!   with its clock time and a level, *smooth*, *ok* or *risky*, and why
//!   when it is not smooth, see `coming_up`. A tap opens Prep at Check.
//! - **Controls**: Auto, the three steer buttons, *mix now*, *request…*,
//!   which puts a track where it mixes best after the lock row, see
//!   `request_spot`, and *undo*.
//!
//! - **The set**: while a saved set started here plays, its name and *Stop
//!   set*, with a line when the saved set has been edited since it started,
//!   which changes nothing heard; once it ends, *Keep as played*, see
//!   `SetBar`.
//!
//! A queue that nothing mixes shows only the decks and *Mix this queue*,
//! see `needs_mixing`, with Auto or a steer still lit beside it, to put out,
//! see `lit`. Lighting either, or requesting, turns mixing on first, see
//! `mixed_first`.

use super::dj::{clock_at, local_seconds, mix_times, mix_times_guessed, plan_ends, ready, use_undone, MixNow, NowDeck, Ready, AIM};
use super::player::{end_set, request, set_auto, set_mixed, set_steer, undo_edit, Player};
use super::{icons, Cover};
use crate::api::SpaceSort;
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use crate::session::{request_spot, Command, Gap, Op, Playing, Session, Steer, Trouble};
use dioxus::prelude::*;
use super::mix_next::level_words;
use stelly_core::mixing::{level, level_why, Level};

/// How many transitions *Coming up* shows.
const COMING: usize = 3;

/// How many tracks a request's search lists.
const FOUND: usize = 8;

/// How often the saved set is looked at for edits while it plays.
const SET_LOOKED_AT: std::time::Duration = std::time::Duration::from_secs(30);

/// The line Live shows when the saved set, at revision `saved` when last
/// looked at, was edited since `set` started from it.
pub fn edited_line(set: &Playing, saved: Option<u64>) -> Option<&'static str> {
    saved.filter(|&saved| set.edited_since(saved)).map(|_| "this set was edited since it started")
}

/// One transition still to come: from a track into the next, at row `row`.
#[derive(Clone, Debug, PartialEq)]
pub struct ComingUp {
    pub from: RemoteTrack,
    pub to: RemoteTrack,
    /// The row of `to`.
    pub row: usize,
    /// Seconds from now until it mixes, when the lengths on the way are known.
    pub at: Option<f64>,
    /// How sure it is to sound right, `None` while that is not known: the
    /// mixer has not laid the queue out as it is, or the stream does not
    /// say its way.
    pub level: Option<Level>,
    /// Why it is only ok or risky, when something says; with no level, what
    /// is known instead.
    pub why: Option<String>,
}

/// A gap's level and why, as Live says it, see `ComingUp`. A gap the mixer
/// has not got to reads "mixing…", one played whole is risky, the queue
/// not being mixed there.
pub fn gap_level(gap: Option<Gap>) -> (Option<Level>, Option<String>) {
    match gap {
        Some(Gap::Mixed(Some(way))) => (Some(level(Some(way), None)), level_why(Some(way), None)),
        Some(Gap::Mixed(None)) => (None, Some("mixed".into())),
        Some(Gap::Cut(why)) => (Some(Level::Risky), level_why(None, Some(why))),
        Some(Gap::Whole) => (Some(Level::Risky), Some("not mixed".into())),
        Some(Gap::Waiting) | None => (None, Some("mixing\u{2026}".into())),
    }
}

/// The `n` transitions after Next's way in.
pub fn coming_up(session: &Session, position: f64, n: usize) -> Vec<ComingUp> {
    let first = session.index + 2;
    let rows = first..(first + n).min(session.queue.len()).max(first);
    // Each comes in as the gap after the row before it mixes, a length not
    // known counted as the keepers count it.
    let times = mix_times_guessed(session, position, first - 1..rows.end - 1);
    rows.enumerate()
        .map(|(at, row)| {
            let (level, why) = gap_level(session.gap(row - 1));
            ComingUp {
                from: session.queue[row - 1].clone(),
                to: session.queue[row].clone(),
                row,
                at: times.get(at).copied().flatten(),
                level,
                why,
            }
        })
        .collect()
}

/// A *Coming up* line's words: "Silence → Spirit Estuary", " · 23:13" when
/// the clock `now` and its time are known, and " · risky: key clash", or
/// what is known instead of a level.
pub fn coming_words(up: &ComingUp, now: Option<f64>) -> (String, Option<String>, String) {
    let tracks = format!("{} \u{2192} {}", up.from.title, up.to.title);
    let at = now.zip(up.at).map(|(now, at)| format!(" \u{b7} {}", clock_at(now, at)));
    let level = match (up.level, &up.why) {
        (Some(level), Some(why)) => format!(" \u{b7} {}: {why}", level_words(level)),
        (Some(level), None) => format!(" \u{b7} {}", level_words(level)),
        (None, why) => format!(" \u{b7} {}", why.as_deref().unwrap_or_default()),
    };
    (tracks, at, level)
}

/// What Live says large when the output says something keeps it from playing,
/// and what is done about it: whether it is a silence, and the words.
/// `here` on the output itself.
pub fn trouble_words(trouble: &Trouble, here: bool) -> Option<(bool, String, &'static str)> {
    Some(match trouble {
        Trouble::Silent if here => (true, "No sound".into(), "Still trying: it starts again by itself."),
        Trouble::Silent => (true, "No sound".into(), "The device that plays is still trying: it starts again by itself."),
        Trouble::NothingPlays => (true, "Nothing in the queue can play".into(), "Queue something else, or press play to try again."),
        Trouble::Skipped { titles } => (false, skipped_words(titles)?, ""),
        Trouble::Rendering => (false, "This transition is being rendered".into(), "It starts by itself as soon as it is."),
        Trouble::Unmixed { failed: false } => (false, "Not mixed yet".into(), "The track plays as it is until its mix is rendered."),
        Trouble::Unmixed { failed: true } => (false, "This mix could not be rendered".into(), "The track plays as it is."),
        Trouble::Other => return None,
    })
}

/// "“Gone Song” can't play, skipped", the first named when there are more.
fn skipped_words(titles: &[String]) -> Option<String> {
    let first = titles.first()?;
    Some(match titles.len() - 1 {
        0 => format!("\u{201c}{first}\u{201d} can't play, skipped"),
        more => format!("\u{201c}{first}\u{201d} and {more} more can't play, skipped"),
    })
}

/// Whether the way from Now into Next is ready to be heard.
#[derive(Clone, Debug, PartialEq)]
pub enum NextState {
    Ready,
    Rendering,
    /// Mixed into it on a stream this device does not follow: whether it
    /// is ready only the device playing it knows.
    Mixed,
    /// Cut into it, for this reason.
    Cuts(String),
}

/// How Next stands, `rendered` being how far the stream Now plays from is
/// rendered when this device follows it, see `dj::ready`. Played whole into
/// it, the queue not mixed, it cuts; the mixer not having said yet, it is
/// as good as rendering.
pub fn next_state(session: &Session, rendered: Option<f64>) -> NextState {
    match session.gap(session.index) {
        Some(Gap::Whole) => NextState::Cuts("not mixed".into()),
        Some(Gap::Waiting) => NextState::Rendering,
        Some(Gap::Cut(why)) => NextState::Cuts(why.words().to_string()),
        Some(Gap::Mixed(_)) => match ready(session, session.index, rendered) {
            Ready::Rendered => NextState::Ready,
            Ready::Rendering => NextState::Rendering,
            _ => NextState::Mixed,
        },
        // Nothing comes after it.
        None => NextState::Ready,
    }
}

/// Whether nothing mixes the queue where it plays: it is not mixed, the
/// row playing is not in a mix segment, and no set started here is playing,
/// whose rows are as it was prepared, a cut included.
pub fn needs_mixing(session: &Session) -> bool {
    let set_on = session.set.as_ref().is_some_and(|set| !set.ended);
    !session.mixed && !set_on && session.mixed(session.index).is_none()
}

/// What a control of Live sends for `op`: lighting Auto or a steer, or
/// putting a request in, on a queue that is not mixed turns mixing on
/// first. Live assumes mixing: the mixer then lays runs over a mix
/// segment's rows, carrying its plan on, where a keeper's edit or the
/// request would otherwise break the segment into whole plays.
pub fn mixed_first(session: &Session, op: Op) -> Vec<Op> {
    let lights = matches!(op, Op::Auto { on: true } | Op::Steer { steer: Some(_) } | Op::Place { .. });
    if lights && !session.mixed {
        vec![Op::Mixed { on: true }, op]
    } else {
        vec![op]
    }
}

/// A steer button's words.
fn steer_name(steer: Steer) -> &'static str {
    match steer {
        Steer::Calmer => "calmer",
        Steer::Hold => "hold",
        Steer::More => "more energy",
    }
}

/// What is lit, Auto and a steer, as its button's words and the op that
/// puts it out: shown beside *Mix this queue* when mixing stopped mid-night,
/// so that it can still be seen and put out.
pub fn lit(auto: bool, steer: Option<Steer>) -> Vec<(&'static str, Op)> {
    let auto = auto.then_some(("Auto", Op::Auto { on: false }));
    let steer = steer.map(|steer| (steer_name(steer), Op::Steer { steer: None }));
    auto.into_iter().chain(steer).collect()
}

/// The place to send for a request of `track`, weighed by `fits` on
/// `scored`, the session as the gaps were asked of, and whether it mixes
/// there. Stamped with that session's queue version, so that a queue
/// changed since, by Auto, Steer or another device, refuses it as stale.
pub fn request_command(scored: &Session, position: f64, track: RemoteTrack, fits: &[(usize, f64)]) -> (Command, bool) {
    let (at, mixes) = request_spot(scored, position, fits);
    (Command { queue_version: scored.queue_version, op: Op::Place { track, at, replace: false }, stamp: None }, mixes)
}

/// Where a request went, put in at row `at` of `session` as it was just
/// before: "plays at 23:42, after Silence", the clock left out when `now`
/// or a length on the way is not known, and " — cut in, nothing mixes
/// there" when it does not mix.
pub fn request_words(session: &Session, position: f64, now: Option<f64>, at: usize, mixes: bool) -> String {
    let before = at.checked_sub(1).and_then(|row| Some((row, session.queue.get(row)?)));
    let mut words = match before {
        Some((row, before)) => {
            let starts = if row + 1 < session.queue.len() {
                mix_times(session, position, row..row + 1).into_iter().next().flatten()
            } else {
                plan_ends(session, position, row + 1)
            };
            match now.zip(starts) {
                Some((now, starts)) => format!("plays at {}, after {}", clock_at(now, starts), before.title),
                None => format!("plays after {}", before.title),
            }
        }
        None => "plays next".to_string(),
    };
    if !mixes {
        words.push_str(" \u{2014} cut in, nothing mixes there");
    }
    words
}

/// The set Live offers to start: the one `open` in Prep, unless it is the
/// set `playing` here and has not ended.
pub fn offers_start(open: Option<i64>, playing: Option<&Playing>) -> Option<i64> {
    open.filter(|id| !playing.is_some_and(|set| set.id == *id && !set.ended))
}

/// The Live tab.
#[component]
pub fn Live() -> Element {
    let player = use_context::<Player>();
    // The open set, whose night the strip on top draws.
    let prepping = try_use_context::<super::prep::Prepping>();
    let night = prepping.and_then(|prepping| prepping.doc.read().clone());
    let session = player.session();
    let open = offers_start(super::prep::OPEN_SET(), player.set.read().as_ref());
    let Some(playing) = session.current().cloned() else {
        return rsx! {
            div { class: "live",
                if let Some(id) = open {
                    StartHere { key: "{id}", id, idle: true }
                } else {
                    NothingPlaying {}
                }
            }
        };
    };
    let next = session.queue.get(session.index + 1).cloned();
    let unmixed = needs_mixing(&session);

    rsx! {
        div { class: "live",
            TroubleNote {}
            if let Some(doc) = night {
                super::prep::NightStrip { doc }
            }
            if player.set.read().is_some() {
                SetBar {}
            }
            if let Some(id) = open {
                StartHere { key: "{id}", id, idle: false }
            }
            // What plays owns the screen, the next track just under it.
            div { class: "live-decks live-focus",
                // In lists of one: a deck's hooks are its track's.
                for track in std::iter::once(playing) {
                    NowDeck { key: "{track.id}", track, mix_now: false }
                }
                for track in next.into_iter() {
                    NextDeck { key: "{track.id}", track }
                }
            }
            AskedFor {}
            if unmixed {
                div { class: "live-unmixed",
                    p { class: "muted", "Nothing mixes this queue yet: it plays each track whole, then the next." }
                    button { class: "live-btn primary", onclick: move |_| set_mixed(player, true), "Mix this queue" }
                    for (name, off) in lit(*player.auto.read(), *player.steer.read()) {
                        button {
                            key: "{name}",
                            class: "live-btn on",
                            aria_pressed: true,
                            onclick: move |_| match off {
                                Op::Auto { on } => set_auto(player, on),
                                Op::Steer { steer } => set_steer(player, steer),
                                _ => {}
                            },
                            "{name}"
                        }
                    }
                }
            } else {
                LiveControls {}
                ComingUpList {}
            }
        }
    }
}

/// What keeps the queue from playing, over everything else, see
/// `trouble_words`.
#[component]
fn TroubleNote() -> Element {
    let player = use_context::<Player>();
    // Not joined to a session yet, there is no other device.
    let here = player.output.read().zip(*player.me.read()).is_none_or(|(output, me)| output == me);
    let cut_off = use_context::<super::Space>().offline.read().is_some();
    let said = if !here && cut_off && *player.playing.read() {
        // What the output last said may have changed since.
        Some((false, "Can't tell if it plays".to_string(), "The server doesn't answer this device."))
    } else {
        player.trouble.read().as_ref().and_then(|trouble| trouble_words(trouble, here))
    };
    let Some((silent, words, more)) = said else { return rsx! {} };
    rsx! {
        div { class: if silent { "live-trouble silent" } else { "live-trouble" }, role: "alert",
            p { class: "live-trouble-words", "{words}" }
            if !more.is_empty() {
                p { class: "live-trouble-more", "{more}" }
            }
        }
    }
}

/// What the idle Live tab says with no set to offer.
#[component]
fn NothingPlaying() -> Element {
    rsx! {
        p { class: "muted dj-empty", "Nothing is playing. Queue something, then come back here to play and steer it." }
    }
}

/// How often what Live says of the set it offers is asked again, as its
/// render goes on.
const START_LABEL_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// *Start this set*, for set `id`, the one open in Prep, see
/// `sets::StartButton`: asking first when it would replace a queue, and
/// showing it here once started. `idle` when nothing
/// plays, where it is the one thing to do and drawn so. Beside its name,
/// how ready it is, see `sets::start_label`, by the summary Prep holds
/// once it holds the set, else asked here every `START_LABEL_EVERY`. A set
/// that is gone, or not to be had, is not offered.
#[component]
fn StartHere(id: i64, idle: bool) -> Element {
    let prepping = try_use_context::<super::prep::Prepping>();
    let held = use_memo(move || prepping.and_then(|prepping| prepping.held(id)));
    let mut tick = use_signal(|| 0u64);
    use_future(move || async move {
        loop {
            tokio::time::sleep(START_LABEL_EVERY).await;
            tick += 1;
        }
    });
    // Asked here only while Prep does not hold the set.
    let prep_holds = use_memo(move || held().is_some());
    let listed = use_resource(move || async move {
        let _ = tick();
        if prep_holds() {
            return None;
        }
        Some(super::prep::summary_of(id).await)
    });
    let summary = match held() {
        Some(held) => Some(held),
        None => listed.read().clone().flatten(),
    };
    // The track that can't play, by its title once known.
    let unplayable = summary.clone().flatten().and_then(|set| set.unplayable).map(|unplayable| unplayable.track);
    let named = use_resource(use_reactive!(|unplayable| async move {
        let track = unplayable?;
        let meta = backend().space_tracks(vec![track]).await.ok()?.into_iter().find(|meta| meta.track_id == track)?;
        Some((meta.title, meta.artist))
    }));
    let set = match (held().is_some(), summary) {
        // Not in yet, or Prep's being checked.
        (_, None) | (true, Some(None)) => return rsx! {},
        (_, Some(Some(set))) => set,
        // Gone, or the list not to be had: not offered.
        (false, Some(None)) => return if idle { rsx! { NothingPlaying {} } } else { rsx! {} },
    };
    let name = set.name.clone();
    let state = super::sets::start_label(&set, named.read().clone().flatten().as_ref());
    let label = if idle { state } else { format!("the open set · {state}") };
    let ready = stelly_core::checklist::ready_to_start(&set);

    rsx! {
        section { class: if idle { "live-start idle" } else { "live-start" },
            if idle {
                p { class: "muted", "Nothing is playing." }
            }
            if set.tracks == 0 {
                p { class: "muted", "\u{201c}{name}\u{201d} has no tracks yet: build it, then start it here." }
            } else {
                div { class: "live-start-row",
                    span { class: if ready { "card-label" } else { "card-label muted" }, "{label}" }
                    span { class: "title ellipsis", "{name}" }
                    super::sets::StartButton { id, name: name.clone(), primary: idle }
                }
            }
        }
    }
}

/// Whether *Take a request…*'s search is open: the button is in the next
/// track's tray, the search under it with the other controls.
static REQUESTING: GlobalSignal<bool> = Signal::global(|| false);

/// How long *Stop set* waits for its second press.
const STOP_ARMED: std::time::Duration = std::time::Duration::from_secs(4);

/// The set started here: its name and *Stop set* while it plays, which asks
/// for a second press, with a line when the saved set was edited since,
/// looked at every half minute; once it has ended, *Keep as played*, which
/// saves what played as a new set with no slot.
#[component]
fn SetBar() -> Element {
    let player = use_context::<Player>();
    // The saved set's revision when last looked at, by set.
    let mut saved = use_signal(|| None::<(i64, u64)>);
    // What keeping what played came to, by set.
    let mut kept = use_signal(|| None::<(i64, Result<String, String>)>);
    let mut keeping = use_signal(|| false);
    // Stopping the set asks for a second press, and forgets the first after
    // a few seconds.
    let mut arming = use_signal(|| false);
    use_future(move || async move {
        loop {
            let playing = player.set.peek().clone().filter(|set| !set.ended);
            if let Some(set) = playing {
                if let Ok(doc) = backend().set(set.id).await {
                    saved.set(Some((set.id, doc.revision)));
                }
            }
            tokio::time::sleep(SET_LOOKED_AT).await;
        }
    });
    let Some(set) = player.set.read().clone() else { return rsx! {} };
    let revision = saved().filter(|(id, _)| *id == set.id).map(|(_, revision)| revision);
    let edited = edited_line(&set, revision);
    let said = kept().filter(|(id, _)| *id == set.id).map(|(_, said)| said);
    let keep = move |_| {
        let Some((name, plan)) = player.peek_session().as_played() else { return };
        let id = player.set.peek().as_ref().map_or(0, |set| set.id);
        keeping.set(true);
        spawn(async move {
            let said = super::sets::keep_as_played(name, plan).await.map_err(|err| super::generate::failure(&err));
            kept.set(Some((id, said)));
            keeping.set(false);
        });
    };

    rsx! {
        section { class: "live-set",
            span { class: "card-label", if set.ended { "set ended" } else { "set" } }
            span { class: "title ellipsis", "{set.name}" }
            if !set.ended {
                button {
                    class: if arming() { "live-btn danger armed" } else { "live-btn" },
                    onclick: move |_| {
                        if arming() {
                            arming.set(false);
                            end_set(player);
                        } else {
                            arming.set(true);
                            spawn(async move {
                                tokio::time::sleep(STOP_ARMED).await;
                                arming.set(false);
                            });
                        }
                    },
                    if arming() { "Press again to stop" } else { "Stop set" }
                }
            } else if said.is_none() {
                button {
                    class: "live-btn primary",
                    disabled: keeping(),
                    onclick: keep,
                    if keeping() { "keeping\u{2026}" } else { "Keep as played" }
                }
            }
            if let Some(edited) = edited {
                p { class: "muted live-said", "{edited}" }
            }
            match said {
                Some(Ok(name)) => rsx! { p { class: "live-said notice", "kept as \u{201c}{name}\u{201d}" } },
                Some(Err(err)) => rsx! { p { class: "live-said error", "{err}" } },
                None => rsx! {},
            }
        }
    }
}

/// The track coming in: its title, artist, tempo and key, and whether its
/// way in is ready. Keyed by the track where it is drawn.
#[component]
fn NextDeck(track: RemoteTrack) -> Element {
    let player = use_context::<Player>();
    let id = track.id;
    let brief = use_resource(move || async move {
        backend().mix_briefs(vec![id]).await.ok().and_then(|briefs| briefs.into_iter().find(|brief| brief.track_id == id))
    });
    let session = player.session();
    let seen = player.render.read().clone();
    let rendered = seen
        .filter(|seen| session.streamed(session.index).is_some_and(|streamed| streamed.render.key == seen.key))
        .map(|seen| seen.rendered);
    // What nothing mixes plays whole, one after the other: nothing to say.
    let plain = needs_mixing(&session);
    let (state, class) = match next_state(&session, rendered) {
        _ if plain => (String::new(), ""),
        NextState::Ready => ("ready".to_string(), "ready"),
        NextState::Rendering => ("rendering\u{2026}".to_string(), "rendering"),
        NextState::Mixed => ("mixed".to_string(), "mixed"),
        NextState::Cuts(why) => (format!("cuts: {why}"), "cuts"),
    };
    // Its way in and its way out, as the night marks them.
    let way_in = gap_level(session.gap(session.index)).0;
    let way_out = gap_level(session.gap(session.index + 1)).0;
    let shape = brief.read().clone().flatten().map(|brief| {
        [brief.bpm.map(|bpm| format!("{} BPM", bpm.round())), brief.camelot].into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ")
    });

    rsx! {
        section { class: "dj-now live-next",
            div { class: "dj-now-head",
                Cover { url: track.image.clone(), class: "dj-now-cover" }
                div { class: "dj-now-text",
                    span { class: "card-label", "next" }
                    span { class: "title ellipsis", "{track.title}" }
                    span { class: "muted ellipsis", "{track.artist}" }
                    if let Some(shape) = shape.filter(|shape| !shape.is_empty()) {
                        span { class: "muted", "{shape}" }
                    }
                }
                if !plain {
                    span { class: "live-state {class}",
                        if class == "ready" {
                            {super::icons::check()}
                        }
                        "{state}"
                    }
                }
            }
            div { class: "live-ways",
                for (side, level) in [("in", way_in), ("out", way_out)].into_iter().filter(|_| !plain) {
                    span { key: "{side}", class: format!("live-way {}", level.map_or("unknown", level_words)),
                        span { class: "live-way-mark" }
                        {match level {
                            Some(level) => format!("{} {side}", level_words(level)),
                            None => format!("{side}: not known yet"),
                        }}
                    }
                }
            }
            // The one filled action, where the eye already is.
            button {
                class: if REQUESTING() { "live-btn on live-request" } else { "live-btn primary live-request" },
                onclick: move |_| *REQUESTING.write() = !REQUESTING(),
                "Take a request\u{2026}"
            }
        }
    }
}

/// The next three transitions after Next's way in, each, while a set plays,
/// a tap away from Check with its gap chosen.
#[component]
fn ComingUpList() -> Element {
    let player = use_context::<Player>();
    // The clock, read now and every half minute after.
    let mut now = use_signal(|| None::<f64>);
    use_future(move || async move {
        loop {
            now.set(local_seconds().await);
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
    let now = now();
    let session = player.session();
    let lines = coming_up(&session, session.position, COMING);
    if lines.is_empty() {
        return rsx! {};
    }
    // The set playing, whose transitions a tap checks in Prep: none when
    // the queue does not play one, and then no tap.
    let playing = player.set.read().as_ref().filter(|set| !set.ended).map(|set| set.id);
    rsx! {
        section { class: "live-coming",
            span { class: "card-label", "coming up" }
            ul {
                for (up, (tracks, at, level)) in lines.iter().map(|up| (up, coming_words(up, now))) {
                    li { key: "{up.row}-{up.to.id}",
                        button {
                            class: "live-coming-line",
                            disabled: playing.is_none(),
                            onclick: {
                                let (from, to) = (up.from.id, up.to.id);
                                move |_| {
                                    if let Some(set) = playing {
                                        *AIM.write() = Some(from);
                                        super::prep::check_transition(set, to);
                                    }
                                }
                            },
                            span { class: "ellipsis", "{tracks}" }
                            if let Some(at) = at {
                                span { class: "muted live-at", "{at}" }
                            }
                            span { class: if let Some(level) = up.level { "live-level {level_words(level)}" } else { "live-level muted" }, "{level}" }
                        }
                    }
                }
            }
        }
    }
}

/// In a room, the tracks asked for and set aside, as the queue is not mixed:
/// whoever runs it puts each in, or not. Everyone sees that they are there.
#[component]
fn AskedFor() -> Element {
    let player = use_context::<Player>();
    let mut said = use_signal(|| None::<Result<String, String>>);
    let mut asking = use_signal(|| None::<i64>);
    let Some(room) = player.room.read().clone() else {
        return rsx! {};
    };
    let asked = player.crate_tracks.read().clone();
    let runs = *player.may.read() == crate::session::May::All;
    rsx! {
        if !asked.is_empty() {
            section { class: "live-coming live-asked",
                span { class: "card-label", "requests" }
                ul {
                    for track in asked {
                        li { key: "{track.id}", class: "live-asked-line",
                            Cover { url: track.image.clone(), class: "thumb" }
                            div { class: "live-asked-text",
                                span { class: "title ellipsis", "{track.title}" }
                                span { class: "muted ellipsis",
                                    "{track.artist}"
                                    if let Some(who) = room.adder(track.id) { " · asked by {who}" }
                                }
                            }
                            if runs {
                                button {
                                    class: "live-btn",
                                    disabled: asking().is_some(),
                                    onclick: {
                                        let track = track.clone();
                                        move |_| {
                                            let track = track.clone();
                                            asking.set(Some(track.id));
                                            spawn(async move {
                                                let now = local_seconds().await;
                                                said.set(Some(request(player, track, now).await));
                                                asking.set(None);
                                            });
                                        }
                                    },
                                    if asking() == Some(track.id) { "Finding its place…" } else { "Put it in" }
                                }
                                button {
                                    class: "live-btn",
                                    onclick: move |_| super::player::uncrate(player, track.id),
                                    "No"
                                }
                            }
                        }
                    }
                }
            }
        }
        match said() {
            Some(Ok(words)) => rsx! { p { class: "live-said notice", "{words}" } },
            Some(Err(err)) => rsx! { p { class: "live-said error", "{err}" } },
            None => rsx! {},
        }
    }
}

/// Auto, the steer buttons, *mix now*, *request…* and *undo*.
#[component]
fn LiveControls() -> Element {
    let player = use_context::<Player>();
    let auto = *player.auto.read();
    let steer = *player.steer.read();
    let undo = player.undo.read().clone();
    let undone = use_undone(player);
    let mut said = use_signal(|| None::<Result<String, String>>);
    let mut asking = use_signal(|| false);
    // Sent from here, not from the search: closed while it is asked, the
    // request still lands and where it went is still said.
    let ask = move |track: RemoteTrack| {
        asking.set(true);
        spawn(async move {
            let now = local_seconds().await;
            said.set(Some(request(player, track, now).await));
            asking.set(false);
            *REQUESTING.write() = false;
        });
    };
    let session = player.session();
    let from = session.current().map_or(0, |track| track.id);
    let next_id = session.queue.get(session.index + 1).map_or(0, |next| next.id);
    let toggle = move |which: Steer| set_steer(player, if steer == Some(which) { None } else { Some(which) });

    rsx! {
        section { class: "live-controls",
            button {
                class: if auto { "live-btn on" } else { "live-btn" },
                aria_pressed: auto,
                onclick: move |_| set_auto(player, !auto),
                "Auto"
            }
            for (which, name) in [Steer::Calmer, Steer::Hold, Steer::More].map(|which| (which, steer_name(which))) {
                button {
                    class: if steer == Some(which) { "live-btn on" } else { "live-btn" },
                    aria_pressed: steer == Some(which),
                    onclick: move |_| toggle(which),
                    "{name}"
                }
            }
            div { class: "live-mix-now",
                for next_id in std::iter::once(next_id) {
                    MixNow { key: "{next_id}", from, said: true }
                }
            }
            if let Some(label) = undo {
                button {
                    class: "live-btn",
                    onclick: move |_| undo_edit(player),
                    "undo"
                    span { class: "live-undo-label", " {label}" }
                }
            }
        }
        if let Some((_, words)) = undone() {
            p { class: "muted live-said", "{words}" }
        }
        if REQUESTING() {
            Request { asking, ask }
        }
        match said() {
            Some(Ok(words)) => rsx! { p { class: "live-said notice", "{words}" } },
            Some(Err(err)) => rsx! { p { class: "live-said error", "{err}" } },
            None => rsx! {},
        }
    }
}

/// *Request…*'s search: tracks of the space by title, one chosen handed to
/// `ask`, which puts it where it mixes best, see `player::request`, and
/// says where it went; `asking` while it does.
#[component]
fn Request(asking: ReadSignal<bool>, ask: EventHandler<RemoteTrack>) -> Element {
    let player = use_context::<Player>();
    let mut query = use_signal(String::new);
    let found = use_resource(move || {
        let text = query.read().trim().to_string();
        async move {
            if text.chars().count() < 2 {
                return Ok(Vec::new());
            }
            tokio::time::sleep(super::DEBOUNCE).await;
            let found = backend().space_search(&text, SpaceSort::Rank, false, FOUND).await.map_err(|err| crate::ui::generate::failure(&err))?;
            super::remember(&found.tracks);
            Ok::<_, String>(found.tracks)
        }
    });
    let queued: Vec<i64> = player.queue.read().iter().map(|track| track.id).collect();

    rsx! {
        div { class: "mix-pick live-request",
            div { class: "mix-pick-search",
                span { class: "mix-pick-search-icon", {icons::search()} }
                input {
                    r#type: "search",
                    placeholder: "request a track by title",
                    value: "{query}",
                    autofocus: true,
                    oninput: move |event: Event<FormData>| query.set(event.value()),
                }
            }
            match &*found.read() {
                None => rsx! {},
                Some(Err(err)) => rsx! { p { class: "muted mix-pick-note", "{err}" } },
                Some(Ok(list)) if list.is_empty() && query.read().trim().chars().count() >= 2 => rsx! {
                    p { class: "muted mix-pick-note", "no title in the space has that" }
                },
                Some(Ok(list)) => rsx! {
                    ul { class: "mix-pick-list",
                        for meta in list.iter().cloned() {
                            li {
                                key: "{meta.track_id}",
                                class: if queued.contains(&meta.track_id) { "mix-pick-row refused" } else { "mix-pick-row" },
                                Cover { url: meta.image.clone(), class: "thumb" }
                                div { class: "mix-pick-main",
                                    span { class: "title ellipsis",
                                        "{meta.title}"
                                        span { class: "muted", " \u{2014} {meta.artist}" }
                                    }
                                    if queued.contains(&meta.track_id) {
                                        span { class: "mix-pick-detail muted", "in the queue already" }
                                    }
                                }
                                button {
                                    class: "chip",
                                    disabled: asking() || queued.contains(&meta.track_id),
                                    onclick: {
                                        let track = meta.as_remote();
                                        move |_| ask.call(track.clone())
                                    },
                                    if asking() { "asking\u{2026}" } else { "request" }
                                }
                            }
                        }
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::request_rows;

    #[test]
    fn a_silence_and_a_skipped_track_are_said() {
        let words = |trouble: Trouble| trouble_words(&trouble, true).map(|(silent, words, _)| (silent, words));
        assert_eq!(words(Trouble::Silent), Some((true, "No sound".into())));
        let skipped = |titles: &[&str]| Trouble::Skipped { titles: titles.iter().map(|title| title.to_string()).collect() };
        assert_eq!(words(skipped(&["Gone Song"])), Some((false, "\u{201c}Gone Song\u{201d} can't play, skipped".into())));
        assert_eq!(words(skipped(&["A", "B", "C"])), Some((false, "\u{201c}A\u{201d} and 2 more can't play, skipped".into())));
        assert_eq!(words(Trouble::Other), None, "a word from a newer output");
    }

    /// Live offers to start the set open in Prep unless it is the one
    /// started and still playing; an ended one can be started again.
    #[test]
    fn the_open_set_is_offered_unless_it_plays() {
        let playing = |id, ended| Playing { id, ended, ..Playing::default() };
        assert_eq!(offers_start(None, None), None, "no set open");
        assert_eq!(offers_start(Some(3), None), Some(3));
        assert_eq!(offers_start(Some(3), Some(&playing(3, false))), None, "it is playing");
        assert_eq!(offers_start(Some(3), Some(&playing(3, true))), Some(3), "it ended");
        assert_eq!(offers_start(Some(3), Some(&playing(5, false))), Some(3), "another set plays");
    }

    #[test]
    fn editing_the_saved_set_changes_nothing_heard() {
        // Live says so, and only of a newer revision than the one started.
        let set = Playing { id: 3, name: "Friday".into(), revision: 4, ..Playing::default() };
        assert_eq!(edited_line(&set, None), None, "not looked at yet");
        assert_eq!(edited_line(&set, Some(4)), None);
        assert_eq!(edited_line(&set, Some(5)), Some("this set was edited since it started"));
    }
    use crate::api::{MixCue, MixWay};
    use crate::session::{Group, GroupKind, MixSegment};
    use stelly_core::mixing::CutWhy;

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, title: format!("t{id}"), duration: Some(300), ..RemoteTrack::default() }
    }

    /// A stream over `ids`, each part 100 seconds from the swap into it,
    /// mixing into the next by a way of the score given, one fewer than ids.
    fn stream(ids: &[i64], ways: &[MixWay]) -> MixSegment {
        let cues = ids
            .iter()
            .enumerate()
            .map(|(at, &track_id)| {
                let enters = at as f64 * 100.0;
                let last = at + 1 == ids.len();
                MixCue {
                    track_id,
                    enters,
                    leaves: enters + 130.0,
                    transition: (!last).then_some((enters + 100.0, enters + 130.0)),
                    swap: (!last).then_some(enters + 115.0),
                    own: Some((enters - 20.0, 1.0)),
                }
            })
            .collect();
        MixSegment { key: "run".into(), seconds: ids.len() as f64 * 100.0 + 30.0, cues, ways: ways.to_vec(), ..MixSegment::default() }
    }

    fn way(to: i64, score: f64) -> MixWay {
        MixWay { to, score, ratio: 1.0, key_steps: Some(1), out_at: (120.0, 150.0), ..MixWay::default() }
    }

    fn queue(ids: impl IntoIterator<Item = i64>) -> Vec<RemoteTrack> {
        ids.into_iter().map(track).collect()
    }

    #[test]
    fn coming_up_lists_the_three_after_next_with_their_levels() {
        let clash = MixWay { key_steps: Some(4), ..way(4, 0.4) };
        let ways = [way(2, 0.7), way(3, 0.6), clash, way(5, 0.2), way(6, 0.9)];
        let session = Session {
            queue: queue(1..=6),
            mixing: vec![stream(&[1, 2, 3, 4, 5, 6], &ways)],
            mixed: true,
            ..Session::default()
        };
        let got = coming_up(&session, 10.0, 3);
        type Line<'a> = (i64, i64, usize, Option<Level>, Option<&'a str>);
        let rows: Vec<Line> = got.iter().map(|up| (up.from.id, up.to.id, up.row, up.level, up.why.as_deref())).collect();
        assert_eq!(
            rows,
            vec![
                (2, 3, 2, Some(Level::Smooth), None),
                (3, 4, 3, Some(Level::Ok), Some("key clash")),
                (4, 5, 4, Some(Level::Risky), Some("weak blend"))
            ],
            "Next's own way in, 1 into 2, is not among them"
        );
        // Each at the time its gap mixes: 2 mixes out 190 seconds from now.
        assert_eq!(got[0].at, Some(190.0));
        assert_eq!(got.iter().map(|up| up.at).collect::<Vec<_>>(), crate::ui::dj::mix_times(&session, 10.0, 1..4));
        // Fewer near the queue's end.
        assert_eq!(coming_up(&Session { index: 3, ..session.clone() }, 10.0, 3).len(), 1);
        assert!(coming_up(&Session { index: 5, ..session }, 10.0, 3).is_empty());
    }

    #[test]
    fn coming_up_has_a_time_even_when_lengths_are_not_known() {
        // Tracks from the space carry no length: each counts four minutes.
        let mut session = Session { queue: queue(1..=6), mixed: true, position: 3.0, ..Session::default() };
        for track in &mut session.queue {
            track.duration = None;
        }
        let at: Vec<Option<f64>> = coming_up(&session, 3.0, 3).iter().map(|up| up.at).collect();
        assert_eq!(at, vec![Some(477.0), Some(717.0), Some(957.0)]);
    }

    #[test]
    fn a_coming_up_line_reads_its_tracks_its_time_and_its_level() {
        let line = ComingUp {
            from: RemoteTrack { title: "Silence".into(), ..track(1) },
            to: RemoteTrack { title: "Spirit Estuary".into(), ..track(2) },
            row: 2,
            at: Some(600.0),
            level: Some(Level::Risky),
            why: Some("key clash".into()),
        };
        let now = 23.0 * 3600.0 + 3.0 * 60.0;
        assert_eq!(coming_words(&line, Some(now)), ("Silence \u{2192} Spirit Estuary".to_string(), Some(" \u{b7} 23:13".to_string()), " \u{b7} risky: key clash".to_string()));
        let waiting = ComingUp { at: None, level: None, why: Some("mixing\u{2026}".into()), ..line };
        assert_eq!(coming_words(&waiting, Some(now)).1, None);
        assert_eq!(coming_words(&waiting, Some(now)).2, " \u{b7} mixing\u{2026}");
    }

    #[test]
    fn a_cut_reads_as_risky_with_its_reason() {
        let session = Session {
            queue: queue(1..=6),
            mixed: true,
            cuts: vec![3],
            cut_why: vec![(3, CutWhy::Tempo)],
            ..Session::default()
        };
        let got = coming_up(&session, 0.0, 3);
        assert_eq!(got.len(), 3);
        assert_eq!((got[0].level, got[0].why.as_deref()), (None, Some("mixing\u{2026}")), "nothing said of 2 into 3 yet");
        assert_eq!((got[1].from.id, got[1].level, got[1].why.as_deref()), (3, Some(Level::Risky), Some("tempo too far")));
    }

    #[test]
    fn a_gap_from_an_old_layout_waits_and_one_played_whole_is_risky() {
        // Laid out for the queue before an edit: its cut no longer says.
        let session = Session {
            queue: queue(1..=6),
            mixed: true,
            cuts: vec![3],
            cut_why: vec![(3, CutWhy::Tempo)],
            queue_version: 4,
            laid_for: 3,
            ..Session::default()
        };
        let got = coming_up(&session, 0.0, 3);
        assert_eq!((got[1].level, got[1].why.as_deref()), (None, Some("mixing\u{2026}")));
        // Not mixed, playing a mix segment: past it each plays whole.
        let mix = stream(&[1, 2], &[way(2, 0.7)]);
        let session = Session {
            queue: queue(1..=5),
            groups: vec![Group { id: 2, kind: GroupKind::Mix(mix), tracks: vec![1, 2], continued: false }],
            ..Session::default()
        };
        let got = coming_up(&session, 0.0, 3);
        assert_eq!((got[0].level, got[0].why.as_deref()), (Some(Level::Risky), Some("not mixed")));
        assert_eq!(next_state(&session, None), NextState::Mixed, "Now into Next is the segment's");
        assert_eq!(next_state(&Session { index: 1, ..session }, None), NextState::Cuts("not mixed".into()));
    }

    #[test]
    fn next_state_says_why_it_cuts() {
        let mut session = Session { queue: queue(1..=3), mixed: true, cuts: vec![1], ..Session::default() };
        session.cut_why = vec![(1, CutWhy::NotAnalysed(2))];
        assert_eq!(next_state(&session, None), NextState::Cuts("not analysed for mixing".into()));

        // Mixed into it: ready once rendered past the way, 130 of the stream.
        let session = Session {
            queue: queue(1..=3),
            mixing: vec![stream(&[1, 2, 3], &[way(2, 0.7), way(3, 0.7)])],
            mixed: true,
            ..Session::default()
        };
        assert_eq!(next_state(&session, Some(130.0)), NextState::Ready);
        assert_eq!(next_state(&session, Some(40.0)), NextState::Rendering);
    }

    #[test]
    fn next_state_says_rendering_or_mixed_when_it_does_not_know() {
        // A mixed queue the server has not said of yet.
        let session = Session { queue: queue(1..=3), mixed: true, ..Session::default() };
        assert_eq!(next_state(&session, None), NextState::Rendering);
        // Mixed on a stream this device does not follow: it mixes, but
        // whether it is ready only the device playing knows.
        let session = Session {
            queue: queue(1..=3),
            mixing: vec![stream(&[1, 2, 3], &[way(2, 0.7), way(3, 0.7)])],
            mixed: true,
            ..Session::default()
        };
        assert_eq!(next_state(&session, None), NextState::Mixed);
        // Played whole into it, the queue not mixed: a cut, not ready.
        let session = Session { queue: queue(1..=3), ..Session::default() };
        assert_eq!(next_state(&session, None), NextState::Cuts("not mixed".into()));
    }

    #[test]
    fn lighting_auto_or_a_steer_or_requesting_mixes_the_queue_first() {
        let unmixed = Session { queue: queue(1..=3), ..Session::default() };
        let place = Op::Place { track: track(9), at: 2, replace: false };
        let mixed_on = Op::Mixed { on: true };
        for op in [Op::Auto { on: true }, Op::Steer { steer: Some(Steer::Calmer) }, place.clone()] {
            assert_eq!(mixed_first(&unmixed, op.clone()), vec![mixed_on.clone(), op]);
        }
        // Putting one out, or a queue mixed already, sends it alone.
        for op in [Op::Auto { on: false }, Op::Steer { steer: None }] {
            assert_eq!(mixed_first(&unmixed, op.clone()), vec![op]);
        }
        let mixed = Session { mixed: true, ..unmixed };
        assert_eq!(mixed_first(&mixed, place.clone()), vec![place]);
    }

    #[test]
    fn a_queue_needing_mixing_still_shows_what_is_lit_to_put_it_out() {
        assert!(lit(false, None).is_empty());
        assert_eq!(lit(true, Some(Steer::Hold)), vec![("Auto", Op::Auto { on: false }), ("hold", Op::Steer { steer: None })]);
    }

    #[test]
    fn a_request_is_sent_against_the_queue_it_was_weighed_on() {
        let mut session = six();
        session.queue_version = 7;
        let (command, mixes) = request_command(&session, 0.0, track(9), &[(4, 0.6)]);
        assert_eq!(command.queue_version, 7, "the version scored, not the one current when it is sent");
        assert_eq!(command.op, Op::Place { track: track(9), at: 4, replace: false });
        assert!(mixes);
        let (command, mixes) = request_command(&session, 0.0, track(9), &[]);
        assert_eq!((command.queue_version, mixes), (7, false));
        assert_eq!(command.op, Op::Place { track: track(9), at: 3, replace: false });
    }

    #[test]
    fn a_queue_in_a_mix_segment_needs_no_mixing_even_unmixed() {
        let mix = stream(&[11, 12, 13], &[way(12, 0.7), way(13, 0.7)]);
        let mut session = Session {
            queue: queue([1, 11, 12, 13, 5]),
            groups: vec![
                Group { id: 1, kind: GroupKind::Added, tracks: vec![1, 5], continued: false },
                Group { id: 2, kind: GroupKind::Mix(mix), tracks: vec![11, 12, 13], continued: false },
            ],
            index: 2,
            ..Session::default()
        };
        assert!(!needs_mixing(&session), "playing from the mix");
        session.index = 0;
        assert!(needs_mixing(&session), "a plain track of a queue not mixed");
        session.mixed = true;
        assert!(!needs_mixing(&session));
    }

    #[test]
    fn a_started_sets_cut_row_does_not_turn_live_to_mix_this_queue() {
        // A set's one-track piece, 5 cut into: a plain row of a queue not
        // mixed, playing while the set is.
        let mix = stream(&[11, 12], &[way(12, 0.7)]);
        let mut session = Session {
            queue: queue([11, 12, 5]),
            groups: vec![
                Group { id: 1, kind: GroupKind::Mix(mix), tracks: vec![11, 12], continued: false },
                Group { id: 2, kind: GroupKind::Added, tracks: vec![5], continued: false },
            ],
            index: 2,
            set: Some(Playing { id: 3, name: "Friday".into(), ..Playing::default() }),
            ..Session::default()
        };
        assert!(!needs_mixing(&session));
        // Once it has ended, the queue is as any other.
        session.set.as_mut().unwrap().ended = true;
        assert!(needs_mixing(&session));
    }

    /// Six tracks of 300 seconds from the start of the first: rows up to 2
    /// start within ten minutes and are locked.
    fn six() -> Session {
        Session { queue: queue(1..=6), mixed: true, ..Session::default() }
    }

    #[test]
    fn a_request_goes_where_it_mixes_best_after_the_lock_row() {
        let session = six();
        assert_eq!(session.lock_row(0.0), 2);
        assert_eq!(request_spot(&session, 0.0, &[(3, 0.4), (4, 0.6), (5, 0.2)]), (4, true));
        // A row up to the lock row is not taken, however well it fits.
        assert_eq!(request_spot(&session, 0.0, &[(2, 0.9), (3, 0.36)]), (3, true));
        // The first of equals.
        assert_eq!(request_spot(&session, 0.0, &[(3, 0.5), (4, 0.5)]), (3, true));
        // The gaps asked of are after the lock row and mix within twenty
        // minutes: after row 2 at 900 seconds and row 3 at 1200.
        assert_eq!(request_rows(&session, 0.0), vec![3, 4]);
    }

    #[test]
    fn a_row_of_unknown_length_counts_four_minutes_for_a_request() {
        let mut session = six();
        session.queue[3].duration = None;
        // Row 3 counts 240 seconds: the gap after it mixes at 1140, within
        // twenty minutes, the one after at 1440.
        assert_eq!(request_rows(&session, 0.0), vec![3, 4]);
    }

    #[test]
    fn a_request_says_when_it_plays_and_after_what() {
        let session = six();
        // Row 3 comes in as row 2, t3, ends 900 seconds from now.
        assert_eq!(request_words(&session, 0.0, Some(22.0 * 3600.0), 3, true), "plays at 22:15, after t3");
        assert_eq!(request_words(&session, 0.0, None, 3, false), "plays after t3 \u{2014} cut in, nothing mixes there");
        // At the queue's end, once it has played out.
        assert_eq!(request_words(&session, 0.0, Some(0.0), 6, true), "plays at 00:30, after t6");
    }

    #[test]
    fn a_request_that_fits_nowhere_goes_after_the_lock_row_as_a_cut() {
        let session = six();
        assert_eq!(request_spot(&session, 0.0, &[(3, 0.2), (4, 0.34)]), (3, false));
        assert_eq!(request_spot(&session, 0.0, &[]), (3, false));
    }
}
