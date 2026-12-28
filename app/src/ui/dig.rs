//! Dig: the best thirty seconds of a track, then the next, to go through
//! what one never heard by ear rather than by reading a list.
//!
//! It plays in the preview's own element, `assets/preview.js`, on this device
//! alone. Music playing here is held meanwhile, from one track to the next,
//! and given back on leaving; in a room or on another device it goes on. Not
//! on a device that is a room's speaker: holding the music there would stop
//! it for everyone.

use super::player::{play_next, sign_ahead, step, stream_of, Player};
use super::screens::toggle_like;
use super::sky::Sky;
use super::working::WorkingSet;
use super::{icons, Cover, Library, MapView};
use crate::api::{DigAnswer, DigRequest, MixSpot, Source, Suggestion, Why};
use crate::backend::backend;
use crate::session::{InRoom, May};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::VecDeque;
use stelly_core::mixing::level_of_score;

/// How many are asked for at once, and how few are left when more are.
const BATCH: usize = 8;
const FEW: usize = 3;
/// How many "more like this" puts ahead.
const LIKE_IT: usize = 5;
/// How many tracks in a row may fail before Dig stops trying.
const FAILS: usize = 5;

/// What Dig has waiting, plays, and has been through.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deck {
    waiting: VecDeque<Suggestion>,
    pub now: Option<Suggestion>,
    /// Every track shown, the latest last.
    shown: Vec<i64>,
    pub heard: usize,
    pub liked: Vec<i64>,
    /// The last one refused, for a way back.
    pub refused: Option<Suggestion>,
    failed: usize,
}

impl Deck {
    /// More from the source, after what waits.
    pub fn add(&mut self, found: Vec<Suggestion>) {
        for one in found {
            if !self.holds(one.track.track_id) {
                self.waiting.push_back(one);
            }
        }
        if self.now.is_none() {
            self.advance();
        }
    }

    /// What is like the one playing, ahead of what waits.
    pub fn more(&mut self, found: Vec<Suggestion>) {
        let new: Vec<Suggestion> = found.into_iter().filter(|one| !self.holds(one.track.track_id)).take(LIKE_IT).collect();
        for one in new.into_iter().rev() {
            self.waiting.push_front(one);
        }
    }

    fn holds(&self, id: i64) -> bool {
        self.shown.contains(&id) || self.waiting.iter().any(|one| one.track.track_id == id)
    }

    fn advance(&mut self) {
        self.now = self.waiting.pop_front();
        self.shown.extend(self.now.as_ref().map(|now| now.track.track_id));
    }

    /// On to the next, the one playing heard.
    pub fn next(&mut self) {
        if self.now.is_some() {
            self.heard += 1;
            self.failed = 0;
            self.advance();
        }
    }

    /// On to the next, the one playing never to come back.
    pub fn never(&mut self) {
        self.refused = self.now.clone().or(self.refused.take());
        self.next();
    }

    /// Back to the last one refused, the one playing after it.
    pub fn undo(&mut self) {
        if let Some(back) = self.refused.take() {
            if let Some(now) = self.now.take() {
                self.waiting.push_front(now);
            }
            self.now = Some(back);
            self.heard -= 1;
        }
    }

    /// The one playing could not be: passed over, and not counted. Whether
    /// to go on: after a few in a row, it is not the tracks, and nothing is
    /// up until `retry`.
    pub fn fail(&mut self) -> bool {
        self.failed += 1;
        if self.failed >= FAILS {
            self.now = None;
            return false;
        }
        self.advance();
        true
    }

    /// On again after too many failed.
    pub fn retry(&mut self) {
        self.failed = 0;
        if self.now.is_none() {
            self.advance();
        }
    }

    /// The one playing liked here, or no longer.
    pub fn like(&mut self, on: bool) {
        let Some(id) = self.now.as_ref().map(|now| now.track.track_id) else { return };
        self.liked.retain(|liked| *liked != id);
        if on {
            self.liked.push(id);
        }
    }

    /// How many more to ask for.
    pub fn wants(&self) -> usize {
        if self.waiting.len() <= FEW { BATCH } else { 0 }
    }

    /// What it has shown or has waiting, the latest last.
    pub fn before(&self) -> Vec<i64> {
        self.shown.iter().copied().chain(self.waiting.iter().map(|one| one.track.track_id)).collect()
    }

    fn ahead(&self) -> Vec<i64> {
        self.waiting.iter().take(2).map(|one| one.track.track_id).collect()
    }

    pub fn words(&self) -> String {
        match (self.heard, self.liked.len()) {
            (0, 0) => String::new(),
            (0, liked) => format!("{liked} liked"),
            (heard, 0) => format!("{heard} heard"),
            (heard, liked) => format!("{heard} heard, {liked} liked"),
        }
    }
}

/// What the preview is at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Sound {
    Starting,
    /// 0 to 1 through the part.
    Playing(f64),
    Paused(f64),
    /// Not playing: the music was taken up again, or nothing plays any more.
    Stopped,
}

/// Whether device `me` may dig: not where it is a room's sound.
pub fn may_dig(room: Option<&InRoom>, me: i64) -> bool {
    !room.is_some_and(|room| room.speakers.contains(&me))
}

/// What a source is called.
pub fn source_name(source: &Source) -> String {
    match source {
        Source::New => "new to you".into(),
        Source::Out => "just out".into(),
        Source::Forgotten => "liked, forgotten".into(),
        Source::Near { .. } => "near what plays".into(),
        Source::Styles { styles } => styles.iter().map(|style| style.label()).collect::<Vec<_>>().join(", "),
        Source::Set { .. } => "mixes with the set".into(),
        Source::Like { .. } | Source::Other => "more".into(),
    }
}

/// What is said once a source has nothing left.
pub fn used_up(source: &Source) -> &'static str {
    match source {
        Source::New => "You have been through everything new for now. There is more tomorrow.",
        Source::Out => "Nothing else has come out this month by the artists you like.",
        Source::Forgotten => "You have been through all of them for now.",
        Source::Set { .. } => "Nothing else mixes with the set for now.",
        _ => "That is all there is here.",
    }
}

/// `61.0` as "1:01".
fn clock(seconds: f64) -> String {
    format!("{}:{:02}", seconds as i64 / 60, seconds as i64 % 60)
}

const LEAVE: &str = "window.stellyPreview && window.stellyPreview.stop('left'); window.stellyHeld && window.stellyHeld.resume();";

/// The keys' names, shown on a wide screen; `assets/keys.js` presses what
/// carries them.
#[component]
fn KeyName(name: &'static str) -> Element {
    rsx! { kbd { class: "dig-key", "aria-hidden": "true", "{name}" } }
}

#[component]
pub fn DigScreen(source: Source) -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let working = use_context::<WorkingSet>();
    let source = use_signal(|| source);
    let mut deck = use_signal(Deck::default);
    let mut sound = use_signal(|| Sound::Starting);
    // Which playing it is: what an earlier one still says is not this one's.
    let mut turn = use_signal(|| 0u64);
    let mut asking = use_signal(|| false);
    let mut failed = use_signal(|| None::<String>);
    // Bumped to play the same part again, once the music was taken up.
    let mut again = use_signal(|| 0u32);
    let map = use_context::<MapView>().map_open;
    // This device may become a room's speaker, or no longer be one, meanwhile.
    let here = use_memo(move || may_dig(player.room.read().as_ref(), player.me.read().unwrap_or_default()));

    use_drop(|| {
        document::eval(LEAVE);
    });
    // The map goes over the page rather than in its place.
    use_effect(move || {
        if map() {
            document::eval(LEAVE);
        }
    });
    use_effect(move || library.ensure_liked_loaded());

    // More of the source, once few are left.
    let mut fill = move || {
        let count = deck.peek().wants();
        if count == 0 || *asking.peek() {
            return;
        }
        asking.set(true);
        let (asked, before) = (source.peek().clone(), deck.peek().before());
        spawn(async move {
            let found = backend().dig(&DigRequest { source: asked, count, before }).await;
            asking.set(false);
            match found {
                Ok(found) => {
                    failed.set(None);
                    if !found.is_empty() {
                        deck.write().add(found);
                    }
                    sign_ahead(player, &deck.peek().ahead());
                }
                Err(err) => failed.set(Some(super::generate::failure(&err))),
            }
        });
    };
    use_effect(move || {
        let _ = source.read();
        if here() {
            fill();
        }
    });

    // Play whatever is up, as soon as it is.
    let up = use_memo(move || deck.read().now.as_ref().map(|now| now.track.track_id));
    use_effect(move || {
        let _ = again();
        turn += 1;
        let stays = here() && !*map.peek();
        let Some(now) = up().and_then(|_| deck.peek().now.clone()).filter(|_| stays) else {
            document::eval(LEAVE);
            sound.set(Sound::Stopped);
            return;
        };
        let mine = *turn.peek();
        sound.set(Sound::Starting);
        spawn(async move {
            let mut heard = false;
            let went = play(player, &now, mine, |said| {
                if *turn.peek() == mine {
                    heard = true;
                    sound.set(said);
                }
            })
            .await;
            if *turn.peek() != mine {
                return;
            }
            match went {
                Went::Ended => {
                    say(now.track.track_id, Some(DigAnswer::Heard));
                    deck.write().next();
                    fill();
                }
                Went::Failed => {
                    if deck.write().fail() {
                        fill();
                    } else {
                        failed.set(Some("Several tracks could not be played: the music provider may be unreachable.".into()));
                    }
                }
                Went::Taken => sound.set(Sound::Stopped),
            }
        });
    });

    // The set being worked on, and how well what plays would mix there.
    let set = working.summary.read().as_ref().map(|set| (set.id, set.name.clone()));
    let set_id = set.as_ref().map(|(id, _)| *id);
    let fits = use_resource(move || async move {
        let (track, _) = (up()?, ());
        let id = (*working.id.read())?;
        let doc = backend().set(id).await.ok()?;
        let rows: Vec<i64> = doc.tracks.iter().map(|row| row.id).collect();
        let spots: Vec<MixSpot> = rows.windows(2).map(|pair| MixSpot { from: Some(pair[0]), to: Some(pair[1]) }).take(200).collect();
        let fits = backend().mix_fits(track, spots).await.ok()??;
        let best = fits.iter().filter(|fit| fit.fits(true, true)).map(|fit| fit.score).fold(None, |best: Option<f64>, score| Some(best.map_or(score, |best| best.max(score))));
        Some((track, best.map(level_of_score)))
    });

    if !here() {
        let room = player.room.read().as_ref().map(|room| room.name.clone()).unwrap_or_default();
        return rsx! {
            div { class: "dig-empty", p { "This device is {room}'s speaker: dig on another one." } }
        };
    }

    let mut next = move |_: ()| {
        if let Some(now) = &deck.peek().now {
            say(now.track.track_id, Some(DigAnswer::Heard));
        }
        deck.write().next();
        fill();
    };
    let mut never = move |_: ()| {
        if let Some(now) = &deck.peek().now {
            say(now.track.track_id, Some(DigAnswer::Never));
        }
        deck.write().never();
        fill();
    };
    let shown = deck.read().clone();
    let undo = shown.refused.clone().map(|refused| {
        rsx! {
            p { class: "dig-undo", role: "status",
                "“{refused.track.title}” won't be suggested again."
                button {
                    class: "link",
                    onclick: move |_| {
                        say(refused.track.track_id, None);
                        deck.write().undo();
                    },
                    "Undo"
                }
            }
        }
    });
    let Some(now) = shown.now.clone() else {
        return rsx! {
            div { class: "dig-empty",
                if let Some(message) = failed() {
                    p { class: "error", "{message}" }
                    button { class: "primary", onclick: move |_| {
                        failed.set(None);
                        deck.write().retry();
                        fill();
                    }, "Try again" }
                } else if asking() {
                    p { class: "muted", "Looking for what to play you…" }
                } else {
                    p { "{used_up(&source.read())}" }
                    button { class: "primary", onclick: move |_| library.go(super::View::Discover), "Back to Discover" }
                }
                {undo}
            }
        };
    };

    let track = now.track.clone();
    let id = track.track_id;
    let liked = library.is_liked("track", &id.to_string());
    let held = working.holds_track(id);
    // Suggested for the set, why it is says how it mixes there.
    let mixes = matches!(now.why, Why::Mixes { .. });
    let level = (*fits.read()).flatten().filter(|(of, _)| *of == id && !mixes).and_then(|(_, level)| level);
    let facts: Vec<String> = [now.bpm.map(|bpm| format!("{} BPM", bpm.round())), now.camelot.clone()].into_iter().flatten().collect();
    let (progress, paused) = match sound() {
        Sound::Playing(at) => (at, false),
        Sound::Paused(at) => (at, true),
        Sound::Starting => (0.0, false),
        Sound::Stopped => (0.0, true),
    };
    let left = ((now.until - now.from) * (1.0 - progress)).ceil().max(0.0);

    rsx! {
        div { class: "dig",
            div { class: "dig-top",
                span { class: "muted", "{source_name(&source.read())}" }
                span { class: "spacer" }
                span { class: "muted", "{shown.words()}" }
            }
            Sky { key: "{id}", suggestion: now.clone() }
            div { class: "dig-now",
                Cover { key: "{id}", url: track.image.clone(), class: "dig-cover eager" }
                div { class: "dig-text",
                    h2 { "{track.title}" }
                    p { class: "muted",
                        "{track.artist}"
                        for fact in facts { " · {fact}" }
                    }
                    p { class: "dig-why", "{now.words()}" }
                }
            }
            div { class: "dig-part",
                button {
                    class: "icon-btn dig-play",
                    title: if paused { "play" } else { "pause" },
                    "data-key": " ",
                    onclick: move |_| {
                        if sound() == Sound::Stopped {
                            again += 1;
                        } else {
                            document::eval("window.stellyPreview && window.stellyPreview.toggle && window.stellyPreview.toggle();");
                        }
                    },
                    if paused { {icons::play()} } else { {icons::pause()} }
                }
                div { class: "dig-line", div { style: "transform: scaleX({progress:.3});" } }
                span { class: "muted dig-left",
                    match (sound(), now.drop) {
                        (Sound::Starting, _) => "starting…".to_string(),
                        (_, true) => format!("by its drop, {left:.0} s left"),
                        (_, false) => format!("from {}, {left:.0} s left", clock(now.from)),
                    }
                }
                button {
                    class: "link",
                    title: "play all of it, and leave Dig",
                    onclick: {
                        let track = track.as_remote();
                        move |_| {
                            let set_on = player.set.peek().as_ref().is_some_and(|set| !set.ended);
                            let queued = !player.queue.peek().is_empty();
                            say(id, Some(DigAnswer::Heard));
                            let stays = player.peek_session().stays(&track, true);
                            play_next(player, vec![track.clone()]);
                            let session = player.peek_session();
                            let next = session.row_of(&track) == Some(session.index + 1);
                            // Not over a set, nor someone else's music: there it
                            // is only next. Left where it was, what is next is
                            // another track.
                            if queued && next && !set_on && *player.may.peek() != May::Request {
                                step(player, 1);
                            } else if let Some(why) = stays {
                                super::place::say(player, format!("“{}” {why}", track.title));
                            }
                            library.back();
                        }
                    },
                    "Play it whole"
                }
            }
            div { class: "dig-answers",
                button { class: "dig-answer", "data-key": "x", title: "never suggest it again", onclick: move |_| never(()),
                    span { class: "dig-round", {icons::close()} }
                    span { class: "dig-word", "Not for me" KeyName { name: "X" } }
                }
                button {
                    class: if liked { "dig-answer like on" } else { "dig-answer like" },
                    "data-key": "l",
                    aria_pressed: liked,
                    onclick: move |_| {
                        deck.write().like(!liked);
                        toggle_like("track", id.to_string(), liked, library, player.status);
                    },
                    span { class: "dig-round", {icons::heart(liked)} }
                    span { class: "dig-word", if liked { "Liked" } else { "Like" } KeyName { name: "L" } }
                }
                button { class: "dig-answer", "data-key": "ArrowRight", onclick: move |_| next(()),
                    span { class: "dig-round", {icons::next()} }
                    span { class: "dig-word", "Next" KeyName { name: "→" } }
                }
            }
            div { class: "dig-more",
                button {
                    "data-key": "m",
                    onclick: move |_| {
                        let before = deck.peek().before();
                        spawn(async move {
                            if let Ok(found) = backend().dig(&DigRequest { source: Source::Like { track: id }, count: LIKE_IT, before }).await {
                                deck.write().more(found);
                            }
                            if deck.peek().now.as_ref().is_some_and(|now| now.track.track_id == id) {
                                next(());
                            }
                        });
                    },
                    "More like this"
                    KeyName { name: "M" }
                }
                if let Some((_, name)) = set {
                    button {
                        "data-key": "a",
                        disabled: held || set_id.is_none(),
                        title: if held { "it is in {name}" } else { "add it to {name}" },
                        onclick: {
                            let title = track.title.clone();
                            move |_| working.add(id, title.clone())
                        },
                        if held { {icons::check()} "In {name}" } else {
                            "Add to {name}"
                            if let Some(level) = level { span { class: "muted", " · {super::mix_next::level_words(level)}" } }
                        }
                        KeyName { name: "A" }
                    }
                }
            }
            {undo}
        }
    }
}

/// Send an answer; kept trying is not worth it, a track heard comes back at
/// worst.
fn say(track: i64, answer: Option<DigAnswer>) {
    spawn_forever(async move {
        if let Err(err) = backend().dig_answer(track, answer).await {
            eprintln!("dig: answer for track {track} not kept: {err:#}");
        }
    });
}

/// How a part ended.
#[derive(Debug, PartialEq)]
pub(super) enum Went {
    Ended,
    Failed,
    /// Something else took over: the music played again, another preview,
    /// or Dig left.
    Taken,
}

/// Play the part of `now` to hear, saying how it goes, until it is over. The
/// session is held on to the next one, see `more` in `preview.js`.
async fn play(player: Player, now: &Suggestion, turn: u64, said: impl FnMut(Sound)) -> Went {
    hear(player, now.track.track_id, now.from, now.until, &format!("dig-{turn}"), true, said).await
}

/// Play `track` from second `from` of it to `until` on this device, called
/// `name`; with `more`, the session is held on after it, for another.
pub(super) async fn hear(player: Player, track: i64, from: f64, until: f64, name: &str, more: bool, mut said: impl FnMut(Sound)) -> Went {
    let Ok(url) = stream_of(player, track).await else { return Went::Failed };
    let script = format!(
        "{}({}, {from}, {until}, '{name}', {more});",
        include_str!("../../assets/preview.js").trim_end(),
        serde_json::to_string(&url).unwrap_or_else(|_| "''".into()),
    );
    let mut eval = document::eval(&script);
    let mut at = 0.0;
    while let Ok(message) = eval.recv::<serde_json::Value>().await {
        match message["type"].as_str() {
            Some("started") => said(Sound::Playing(at)),
            Some("at") => {
                at = message["progress"].as_f64().unwrap_or(at);
                said(Sound::Playing(at));
            }
            Some("paused") => said(Sound::Paused(at)),
            Some("over") => {
                return match message["reason"].as_str() {
                    Some("ended") => Went::Ended,
                    Some("failed") => Went::Failed,
                    _ => Went::Taken,
                }
            }
            _ => {}
        }
    }
    Went::Taken
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{TrackMeta, Why};

    fn one(id: i64) -> Suggestion {
        Suggestion {
            track: TrackMeta { track_id: id, ..TrackMeta::default() },
            why: Why::Sounds,
            from: 0.0,
            until: 30.0,
            seconds: None,
            bpm: None,
            camelot: None,
            drop: false,
            near: vec![],
            around: vec![],
        }
    }

    fn deck(ids: std::ops::Range<i64>) -> Deck {
        let mut deck = Deck::default();
        deck.add(ids.map(one).collect());
        deck
    }

    fn now(deck: &Deck) -> Option<i64> {
        deck.now.as_ref().map(|now| now.track.track_id)
    }

    #[test]
    fn it_goes_on_and_asks_for_more_before_it_runs_out() {
        let mut deck = deck(1..7);
        assert_eq!((now(&deck), deck.wants()), (Some(1), 0));
        deck.next();
        assert_eq!((now(&deck), deck.wants()), (Some(2), 0));
        deck.next();
        assert_eq!((deck.wants(), deck.before()), (BATCH, vec![1, 2, 3, 4, 5, 6]));
        // One it had already is not shown twice.
        deck.add(vec![one(2), one(6), one(8)]);
        assert_eq!(deck.before(), [1, 2, 3, 4, 5, 6, 8]);
        assert_eq!((deck.heard, deck.words().as_str()), (2, "2 heard"));
    }

    #[test]
    fn more_like_this_comes_first_and_the_source_goes_on_after() {
        let mut deck = deck(1..4);
        deck.more((10..20).map(one).collect());
        let mut order = Vec::new();
        while let Some(id) = now(&deck) {
            order.push(id);
            deck.next();
        }
        assert_eq!(order, [1, 10, 11, 12, 13, 14, 2, 3]);
    }

    #[test]
    fn a_track_refused_comes_back_when_undone_and_what_played_after_it() {
        let mut deck = deck(1..4);
        deck.never();
        assert_eq!((now(&deck), deck.refused.as_ref().map(|one| one.track.track_id)), (Some(2), Some(1)));
        deck.undo();
        assert_eq!((now(&deck), deck.refused.clone()), (Some(1), None));
        deck.next();
        assert_eq!(now(&deck), Some(2));
        deck.never();
        deck.next();
        assert_eq!(deck.refused.as_ref().map(|one| one.track.track_id), Some(2), "for as long as Dig is open");
        assert_eq!(now(&deck), None);
        deck.undo();
        assert_eq!(now(&deck), Some(2), "with nothing left either");
    }

    #[test]
    fn a_track_that_fails_is_passed_and_not_counted_until_too_many_do() {
        let mut deck = deck(1..20);
        assert!(deck.fail());
        assert_eq!((now(&deck), deck.heard), (Some(2), 0));
        deck.next();
        for _ in 1..FAILS {
            assert!(deck.fail());
        }
        assert!(!deck.fail(), "five in a row is not the tracks");
        assert_eq!(now(&deck), None);
        deck.retry();
        assert_eq!(now(&deck), Some(8));
    }

    #[test]
    fn a_like_is_counted_once_and_taken_back() {
        let mut deck = deck(1..4);
        deck.like(true);
        deck.next();
        assert_eq!(deck.words(), "1 heard, 1 liked");
        deck.like(true);
        deck.like(false);
        assert_eq!(deck.liked, [1]);
        // One liked long before, no longer: nothing to take from the count.
        deck.like(false);
        assert_eq!(deck.liked, [1]);
    }

    #[test]
    fn a_rooms_speaker_does_not_dig() {
        let room = InRoom { speakers: vec![9], ..InRoom::default() };
        assert!(may_dig(None, 9) && may_dig(Some(&room), 2) && !may_dig(Some(&room), 9));
    }
}
