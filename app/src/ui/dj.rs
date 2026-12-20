//! The Set screen: a page of the main area of its own, reached from the
//! queue head's "Set ▸" chip and a mix card's actions. Across its top, the
//! steps a set is prepared in, Brief, Build, Check and Ready, see
//! `prep::steps`, for planning a set ahead of time in Prep, see `prep`;
//! beside them *Live*, for playing a night, see `live`. While it shows, the queue panel steps aside; the queue
//! stays the calm list of segments, and how the tracks go into each other,
//! and what to put where, is handled here.
//!
//! **Now**: the track playing, its waveform with the transition out of it
//! laid over, where it mixes out, which is where the next track comes in,
//! and where the basses swap, a line that follows it, and how long until
//! it mixes out. That is so whether it plays from a mix segment's stream or
//! a mixed queue's run's, see `Session::streamed`; played plainly, it is
//! how long until it ends. Beside the countdown, *mix now* brings the next
//! track in at the soonest way out that can still be rendered in time, see
//! `soonest`, and says why when it cannot. Under the waveform, the next
//! track's, lined up over the transition.
//!
//! The rest of the view's old Prep, its timeline of the queue, shape strip,
//! way chooser, picker and crate, is gone: Prep is now a set's night, see
//! `prep`, and what is here is what Live is built from.

use crate::ui::backend;
use stelly_core::mixing::Level;
use super::dj_ways::{heard, played_to, tell};
use super::generate::Generator;
use super::library::{Library, View};
use super::mix_edit::{mix_now, mix_now_ways};
use super::player::{toggle_pin, Player};
use super::waveform::{Along, Coming, Incoming, MixWave};
use super::{icons, Cover};
use crate::api::{MixState, MixWay};
use crate::catalogue::RemoteTrack;
use crate::session::{Gap, GroupKind, Session};
use dioxus::prelude::*;
use std::ops::Range;
use stelly_core::mixing::{CutWhy, UNKNOWN_LENGTH};

/// The track before the gap the shelf works for, by id so it stays with it
/// while rows move; the track playing when none is chosen, or when the one
/// chosen has played or left the queue. The way chooser moves it on too,
/// see `dj_ways`.
pub static AIM: GlobalSignal<Option<i64>> = Signal::global(|| None);

/// What the Set screen shows: Live, to play and steer the night, or Prep,
/// to plan it, at the step chosen on the steps bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    Prep,
    #[default]
    Live,
}

/// What the Set screen shows.
pub static TAB: GlobalSignal<Tab> = Signal::global(Tab::default);

/// How long what an undo came to stays in the controls.
const UNDONE_SHOWN: std::time::Duration = std::time::Duration::from_secs(5);

/// Open the DJ view. On a phone the queue is a drawer over the main area,
/// so it is shut to show the view; beside it on a wide screen, it stays.
pub fn open_dj(library: Library, player: Player) {
    *AIM.write() = None;
    // Live, not Prep, whichever the screen showed last: every way here is
    // a way to what plays, the queue's above all.
    *TAB.write() = Tab::Live;
    library.go(View::Dj);
    spawn(async move {
        let narrow = document::eval("return window.matchMedia('(max-width: 900px)').matches;").join::<bool>().await;
        if narrow.unwrap_or(false) {
            let mut queue_open = player.queue_open;
            queue_open.set(false);
        }
    });
}

/// How the row at `row` goes on into the next one.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// Mixed into it, both being one stream's tracks one after the other,
    /// by this way when the stream says.
    Mixed(Option<MixWay>),
    /// Cut into it without a gap: the mixed queue found no way.
    Cut,
    /// The queue is mixed and the server has not said yet.
    Waiting,
    /// Played whole, then the next: the queue is not mixed.
    Whole,
}

/// How the row at `row` goes on into the next, `None` at the queue's end,
/// as `Session::gap` reads it.
pub fn link(session: &Session, row: usize) -> Option<Link> {
    Some(match session.gap(row)? {
        Gap::Mixed(way) => Link::Mixed(way.cloned()),
        Gap::Cut(_) => Link::Cut,
        Gap::Waiting => Link::Waiting,
        Gap::Whole => Link::Whole,
    })
}

/// Whether the transition out of a row is ready to be heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ready {
    /// Mixed, and the stream is rendered past the end of its way.
    Rendered,
    /// Mixed, the stream is being followed, and it has not been rendered
    /// that far yet.
    Rendering,
    /// Mixed, but this device does not know how far the stream is rendered:
    /// it is not the one being followed, or nothing is playing from it here.
    Unknown,
    /// Cut into the next row, for this reason.
    Cut(CutWhy),
    /// Neither: played whole, waiting on the server, or the queue's end.
    Plain,
}

/// Whether the row at `row` goes into the next ready to be heard. `rendered`
/// is how many seconds of the stream it plays from are rendered, when that
/// is the one being followed: a mixed gap is rendered once that reaches the
/// end of its way, the next cue's `transition.1`. `None` otherwise, when a
/// mixed gap is `Unknown`.
pub fn ready(session: &Session, row: usize, rendered: Option<f64>) -> Ready {
    match link(session, row) {
        Some(Link::Mixed(_)) => {
            let end = session
                .streamed(row)
                .and_then(|streamed| streamed.render.cues.get(streamed.cue)?.transition)
                .map(|(_, end)| end);
            match (rendered, end) {
                (Some(rendered), Some(end)) if rendered >= end => Ready::Rendered,
                (Some(_), Some(_)) => Ready::Rendering,
                _ => Ready::Unknown,
            }
        }
        Some(Link::Cut) => match session.gap(row) {
            Some(Gap::Cut(why)) => Ready::Cut(why),
            _ => Ready::Plain,
        },
        _ => Ready::Plain,
    }
}

/// Why a track is cut into the next, in words.
pub fn cut_words(why: CutWhy) -> &'static str {
    why.words()
}

/// The transition out of the track playing, as the Now deck draws it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outgoing {
    /// Laid over its waveform, in its own seconds.
    pub coming: Coming,
    /// How its line follows the stream it plays from, when it does.
    pub along: Option<Along>,
    /// Where it starts to mix out, and where the basses swap and the queue
    /// moves on, in the session's seconds of the row: into its part of the
    /// stream.
    pub mixes_at: Option<f64>,
    pub swaps_at: Option<f64>,
    /// Where its part of the stream ends, in the same seconds, when it plays
    /// from one: a track played whole ends with itself.
    pub ends_at: Option<f64>,
}

/// The transition out of the track playing, when it plays from a stream:
/// where in the stream it mixes out and the basses swap, which is the end of
/// its part, and where those lie in its own seconds. Nothing of the kind when
/// it plays plainly, or when the stream goes on into anything but the next
/// row.
pub fn outgoing(session: &Session) -> Outgoing {
    let Some(streamed) = session.streamed(session.index) else {
        return Outgoing::default();
    };
    let Some(cue) = streamed.render.cues.get(streamed.cue) else {
        return Outgoing::default();
    };
    let along = Along { start: streamed.start, own: cue.own };
    let ends_at = Some(streamed.length());
    // The track before it in the stream mixed into it there: where it came in.
    let came = streamed
        .cue
        .checked_sub(1)
        .and_then(|before| streamed.render.cues.get(before)?.transition)
        .and_then(|(from, to)| Some((along.own_of(from)?, along.own_of(to)?)));
    if !matches!(link(session, session.index), Some(Link::Mixed(_))) {
        return Outgoing { coming: Coming { came, ..Coming::default() }, along: Some(along), ends_at, ..Outgoing::default() };
    }
    let window = cue
        .transition
        .and_then(|(from, to)| Some((along.own_of(from)?, along.own_of(to)?)))
        .or_else(|| streamed.render.ways.get(streamed.cue).map(|way| way.out_at));
    let swap = cue.swap.and_then(|at| along.own_of(at));
    Outgoing {
        coming: Coming { window, swap, came },
        along: Some(along),
        mixes_at: cue.transition.map(|(from, _)| from - streamed.start),
        swaps_at: ends_at,
        ends_at,
    }
}

/// How long until the transition, from `position` into the row: before it
/// mixes out, then while it does until the swap. A row that does not mix
/// into the next says how long until it ends instead, its part of a stream
/// or the track itself, `length`; `last` when nothing follows it.
pub fn countdown(out: &Outgoing, position: f64, length: Option<f64>, last: bool) -> Option<String> {
    let clock = |seconds: f64| {
        let seconds = seconds.max(0.0).ceil() as u64;
        format!("{}:{:02}", seconds / 60, seconds % 60)
    };
    match (out.mixes_at, out.swaps_at) {
        (Some(mixes), _) if position < mixes => return Some(format!("mixes out in {}", clock(mixes - position))),
        (_, Some(swaps)) if position < swaps => return Some(format!("mixing · bass swap in {}", clock(swaps - position))),
        (_, Some(_)) => return None,
        _ => {}
    }
    let end = out.ends_at.or(length).filter(|end| position < *end)?;
    let what = if last { "the queue ends" } else { "ends" };
    Some(format!("{what} in {}", clock(end - position)))
}

/// For each row from the one playing up to the row `end`: seconds from now
/// until its gap mixes and until it ends, where its part ends and the next
/// row's begins. A row mixed into the next starts to mix out where its way's
/// transition starts in the stream; a row cut or played whole into it mixes
/// at its end. Rows follow one another by their lengths, the one playing
/// having `position` seconds of its own behind it. Ends at the first row
/// whose length is not known, unless `unknown` says what one counts for.
fn row_times(session: &Session, position: f64, end: usize, unknown: Option<f64>) -> Vec<(f64, f64)> {
    let mut start = -position;
    let mut times = Vec::new();
    for row in session.index..end.min(session.queue.len()) {
        let Some(length) = session.length(row).or(unknown) else { break };
        let mixes = match (link(session, row), session.streamed(row)) {
            (Some(Link::Mixed(_)), Some(streamed)) => streamed
                .render
                .cues
                .get(streamed.cue)
                .and_then(|cue| cue.transition)
                .map_or(length, |(from, _)| (from - streamed.start).max(0.0)),
            _ => length,
        };
        times.push((start + mixes, start + length));
        start += length;
    }
    times
}

/// Seconds from now at which the gap after each row in `rows` mixes, one
/// entry a row: `None` for a row with nothing after it, one not still to
/// come or playing, or whose length, or one before it, is not known. One
/// already mixing, or past its time, is now.
pub fn mix_times(session: &Session, position: f64, rows: Range<usize>) -> Vec<Option<f64>> {
    mix_times_counting(session, position, rows, None)
}

/// `mix_times`, a row of unknown length counted as `UNKNOWN_LENGTH`, as the
/// keepers count it: for Live, which says roughly when a gap comes rather
/// than nothing, the tracks the server puts in carrying no length.
pub fn mix_times_guessed(session: &Session, position: f64, rows: Range<usize>) -> Vec<Option<f64>> {
    mix_times_counting(session, position, rows, Some(UNKNOWN_LENGTH))
}

fn mix_times_counting(session: &Session, position: f64, rows: Range<usize>, unknown: Option<f64>) -> Vec<Option<f64>> {
    let times = row_times(session, position, rows.end, unknown);
    rows.map(|row| {
        let (mixes, _) = *times.get(row.checked_sub(session.index)?)?;
        (row + 1 < session.queue.len()).then(|| mixes.max(0.0))
    })
    .collect()
}

/// Seconds from now until the plan ends: the last of the rows up to `end`
/// has played out. `None` when a length on the way is not known.
pub fn plan_ends(session: &Session, position: f64, end: usize) -> Option<f64> {
    let times = row_times(session, position, end, None);
    let wanted = end.min(session.queue.len()).saturating_sub(session.index);
    (wanted > 0 && times.len() == wanted).then(|| times[wanted - 1].1.max(0.0))
}

const DAY: f64 = 86400.0;

/// The clock at `seconds` from `now`, given in seconds since local midnight:
/// "23:41", on to the next day past midnight.
pub fn clock_at(now: f64, seconds: f64) -> String {
    let minutes = (((now + seconds) % DAY) / 60.0).round() as u64 % 1440;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Seconds since local midnight, from the browser.
pub(super) async fn local_seconds() -> Option<f64> {
    document::eval("const d = new Date(); return d.getHours() * 3600 + d.getMinutes() * 60 + d.getSeconds();")
        .join::<f64>()
        .await
        .ok()
}

/// How far ahead of the playing track's position, in its own seconds, a way
/// out must start for Mix now: time to render the edit and land it before
/// the stream gets there.
///
/// Measured on 2026-12-14 against the trial server: ten two-track plans, each
/// a best way from `/api/mix/next`, asked of `/api/mix/render` and polled
/// until the render covered the end of the transition's window. Asking to
/// covered took a median of 9.8 s and a 90th percentile of 12.0 s (n = 10,
/// 7.3 to 14.8 s; done, 11.3 s and 14.1 s). Those renders start at the top of
/// the first track, so they are an upper bound for one that starts at the
/// position. The lead is the 90th percentile plus 5 s.
pub const MIX_NOW_LEAD: f64 = 17.0;

/// Why Mix now cannot bring the next track in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotNow {
    /// The track playing has started mixing out.
    Mixing,
    /// No way out starts far enough ahead to be rendered in time.
    NothingSoon,
    /// Nothing follows the track playing.
    NoNext,
    /// The way it mixes by now goes out sooner than any Mix now could.
    Earlier,
    /// The stream it plays from does not say where in it it has got to.
    Unplaced,
    /// It plays on its own in a mixed queue, which lays out its runs from
    /// the next track: no way out of it would be heard.
    Plain,
}

impl std::fmt::Display for NotNow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            NotNow::Mixing => "already mixing",
            NotNow::NothingSoon => "nothing to mix into soon enough",
            NotNow::NoNext => "nothing after this track",
            NotNow::Earlier => "it mixes out sooner already",
            NotNow::Unplaced => "the stream does not say where in this track it is",
            NotNow::Plain => "playing on its own: mixing starts from the next track",
        })
    }
}

/// The way Mix now takes out of the track playing, at `position` of its
/// own seconds: the one whose way out starts soonest at least `lead` ahead,
/// the better scored of two starting together. Refused while `current`, the
/// way it mixes by now, has started, and when that goes out no later.
pub fn soonest(ways: &[MixWay], position: f64, lead: f64, current: Option<&MixWay>) -> Result<MixWay, NotNow> {
    if current.is_some_and(|current| current.out_at.0 <= position) {
        return Err(NotNow::Mixing);
    }
    let found = ways
        .iter()
        .filter(|way| way.out_at.0 >= position + lead)
        .min_by(|a, b| a.out_at.0.total_cmp(&b.out_at.0).then(b.score.total_cmp(&a.score)));
    match (found, current) {
        (Some(way), Some(current)) if way.out_at.0 >= current.out_at.0 => Err(NotNow::Earlier),
        (Some(way), _) => Ok(way.clone()),
        (None, Some(current)) if current.out_at.0 < position + lead => Err(NotNow::Earlier),
        (None, _) => Err(NotNow::NothingSoon),
    }
}

/// Where Mix now goes from: the row playing and its track, the next track,
/// how far the one playing has got in its own seconds, and the way it mixes
/// into the next by now, when it does.
#[derive(Clone, Debug, PartialEq)]
pub struct MixNowFrom {
    pub row: usize,
    pub from: i64,
    pub to: i64,
    pub position: f64,
    pub current: Option<MixWay>,
}

/// Where Mix now goes from in `session`, its position that of the row
/// playing. Refused when nothing follows the track playing, it plays on its
/// own in the mixed queue, whose mixer lays out from the next track, its way
/// out is being heard, or the stream it plays from does not place it in its
/// own seconds; `None` when it plays whole into the next, the queue not
/// mixed, where there is no way to choose.
pub fn mix_now_from(session: &Session) -> Result<Option<MixNowFrom>, NotNow> {
    let row = session.index;
    let current = match link(session, row) {
        None => return Err(NotNow::NoNext),
        Some(Link::Whole) => return Ok(None),
        Some(Link::Mixed(way)) => way,
        Some(Link::Cut | Link::Waiting) => None,
    };
    if session.streamed(row).is_none() {
        return Err(NotNow::Plain);
    }
    if heard(session, row) {
        return Err(NotNow::Mixing);
    }
    let position = played_to(session, row).ok_or(NotNow::Unplaced)?;
    Ok(Some(MixNowFrom { row, from: session.queue[row].id, to: session.queue[row + 1].id, position, current }))
}

/// Whether the Set screen shows Live rather than Prep.
pub fn showing_live() -> bool {
    TAB() != Tab::Prep || super::prep::OPEN_SET().is_none()
}

/// The Set screen: the steps bar, and Prep at the step chosen, or Live,
/// which it falls back to with no set open.
#[component]
pub fn DjScreen() -> Element {
    super::prep::use_prepping();
    let prep = TAB() == Tab::Prep && super::prep::OPEN_SET().is_some();
    rsx! {
        div { class: "set",
            super::prep::StepsBar {}
            if prep {
                super::prep::Prep {}
            } else {
                super::live::Live {}
            }
        }
    }
}

/// What the last undo came to, see `Session::undone`, for `UNDONE_SHOWN`
/// after each undo, the same word twice included; what it was when the view
/// opened is not shown.
pub(super) fn use_undone(player: Player) -> Signal<Option<(u64, String)>> {
    let mut shown = use_signal(|| None::<(u64, String)>);
    let mut seen = use_signal(|| player.undone.peek().clone());
    use_effect(move || {
        let now = player.undone.read().clone();
        if now == *seen.peek() {
            return;
        }
        seen.set(now.clone());
        let Some(said) = now else { return };
        shown.set(Some(said.clone()));
        spawn(async move {
            tokio::time::sleep(UNDONE_SHOWN).await;
            if shown.peek().as_ref() == Some(&said) {
                shown.set(None);
            }
        });
    });
    shown
}

/// The track the playing one mixes into, for its lane under the waveform:
/// when the way out is known and the track's length is.
fn incoming_of(session: &Session) -> Option<Incoming> {
    let Some(Link::Mixed(Some(way))) = link(session, session.index) else {
        return None;
    };
    let next = session.queue.get(session.index + 1).filter(|next| next.id == way.to)?;
    Some(Incoming {
        track_id: way.to,
        into_at: way.into_at,
        ratio: way.ratio,
        out_at: way.out_at,
        seconds: next.duration? as f64,
    })
}

/// The track playing: its waveform with the transition out of it, its line,
/// and the countdown, and *mix now* beside it unless `mix_now` is false,
/// where the page shows it elsewhere. Keyed by the track where it is drawn.
#[component]
pub(super) fn NowDeck(track: RemoteTrack, #[props(default = true)] mix_now: bool) -> Element {
    let player = use_context::<Player>();
    let state = super::screens::use_mix_state(track.id);
    let session = player.session();
    let out = outgoing(&session);
    let next = session.queue.get(session.index + 1).cloned();
    // The next track's waveform is made ready now, to show at once when it
    // starts; again whenever the track after this one changes.
    let next_id = next.as_ref().map(|next| next.id);
    use_effect(use_reactive!(|next_id| {
        if let Some(id) = next_id {
            spawn(super::waveform::prefetch(id));
        }
    }));
    let incoming = incoming_of(&session);
    // On Live, the deck says its tempo and key where the DJ view says how
    // it plays; and the countdown wears the way in's mark.
    let id = track.id;
    let brief = use_resource(move || async move { backend().mix_briefs(vec![id]).await.ok().and_then(|briefs| briefs.into_iter().find(|brief| brief.track_id == id)) });
    let shape = brief.read().clone().flatten().map(|brief| [brief.bpm.map(|bpm| format!("{} BPM", bpm.round())), brief.camelot].into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ")).filter(|shape| !shape.is_empty());
    let way = super::live::gap_level(session.gap(session.index)).0;
    let how = match session.streamed(session.index) {
        Some(_) if session.mixed(session.index).is_some() => {
            let group = session.mixed(session.index).map(|mixed| mixed.group);
            let name = group
                .and_then(|id| session.groups.iter().find(|group| group.id == id))
                .and_then(|group| match &group.kind {
                    GroupKind::Mix(mix) => Some(format!("in the mix from {}", mix.from)),
                    _ => None,
                });
            name.unwrap_or_else(|| "in a mix".into())
        }
        Some(_) => "in the mixed queue".to_string(),
        None if session.mixed => "played whole".to_string(),
        None => "played whole: the queue is not mixed".to_string(),
    };

    rsx! {
        section { class: "dj-now",
            div { class: "dj-now-head",
                Cover { url: track.image.clone(), class: "dj-now-cover" }
                div { class: "dj-now-text",
                    span { class: "card-label", "now" }
                    span { class: "title ellipsis", "{track.title}" }
                    if mix_now {
                        span { class: "muted ellipsis", "{track.artist} · {how}" }
                    } else {
                        span { class: "muted ellipsis", {match &shape { Some(shape) => format!("{} · {shape}", track.artist), None => track.artist.clone() }} }
                    }
                }
                Countdown { out, length: track.duration.map(|seconds| seconds as f64), next: next.clone().map(|next| next.title), way }
                if mix_now {
                    for next_id in std::iter::once(next.as_ref().map_or(0, |next| next.id)) {
                        MixNow { key: "{next_id}", from: track.id }
                    }
                }
            }
            match &*state.read() {
                Some(Ok(MixState::Analysed { summary })) => rsx! {
                    MixWave { track_id: track.id, summary: (**summary).clone(), coming: out.coming, along: out.along, incoming }
                },
                Some(Ok(MixState::Queued { .. } | MixState::Analysing)) => rsx! {
                    p { class: "muted dj-now-note", "being analysed for mixing: its waveform comes once it is" }
                },
                Some(Ok(_)) => rsx! {
                    p { class: "muted dj-now-note", "not analysed for mixing: analyse it under “For mixing” on its page to see its waveform" }
                },
                Some(Err(err)) => rsx! { p { class: "muted dj-now-note", "{err}" } },
                None => rsx! {},
            }
        }
    }
}

/// How long until the transition, or until the end of a track played whole,
/// its own component so that the position, which moves twice a second,
/// redraws this and not the deck.
#[component]
fn Countdown(out: Outgoing, length: Option<f64>, next: Option<String>, #[props(default)] way: Option<Level>) -> Element {
    let player = use_context::<Player>();
    let position = player.position.read().0;
    let line = countdown(&out, position, length, next.is_none());
    rsx! {
        div { class: "dj-countdown",
            if let Some(line) = line {
                {
                    // The words small, the time itself at the deck's size.
                    let (words, time) = line.rsplit_once(' ').unwrap_or(("", line.as_str()));
                    rsx! {
                        span { class: "dj-countdown-time",
                            if !words.is_empty() {
                                span { class: "dj-countdown-words", "{words} " }
                            }
                            "{time}"
                        }
                    }
                }
            }
            if let Some(next) = next {
                span { class: format!("muted ellipsis live-way {}", way.map_or("unknown", super::mix_next::level_words)),
                    span { class: "live-way-mark" }
                    {match way { Some(level) => format!("then {}, {}", next.trim(), super::mix_next::level_words(level)), None => format!("then {}", next.trim()) }}
                }
            }
        }
    }
}

/// Mix now, beside the countdown: the next track brought in at the soonest
/// way out of the track playing that can still be rendered in time, see
/// `mix_edit::mix_now`. Greyed out, saying why, when it cannot, reckoned as
/// the position moves against the ways out weighed when it was drawn; not
/// shown when the track plays whole into the next. With `said`, why it
/// cannot, or that an edit is under way, is written beside it too, not only
/// in its tooltip. Keyed by the
/// next track.
#[component]
pub(super) fn MixNow(from: i64, #[props(default)] said: bool) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let mut pressing = use_signal(|| false);
    let ways = use_resource(move || async move {
        let session = player.session();
        let Ok(Some(at)) = mix_now_from(&session) else { return None };
        Some(mix_now_ways(&session, &at).await)
    });
    let session = Session { position: player.position.read().0, ..player.session() };
    let at = match mix_now_from(&session) {
        Ok(None) => return rsx! {},
        Ok(Some(at)) => Ok(at),
        Err(not) => Err(not.to_string()),
    };
    let verdict = at.and_then(|at| match &*ways.read() {
        Some(Some(Ok(ways))) => soonest(ways, at.position, MIX_NOW_LEAD, at.current.as_ref()).map(|_| ()).map_err(|not| not.to_string()),
        Some(Some(Err(err))) => Err(err.clone()),
        _ => Ok(()),
    });
    let busy = *generator.busy.read() || pressing();
    let why_not = mix_now_why(&verdict, busy);
    let title = why_not.clone().unwrap_or_else(|| "bring the next track in at the soonest way out that can still be rendered in time".into());
    let near = session.group_of(from).map_or(0, |group| group.id);
    let why = why_not.filter(|_| said);
    rsx! {
        button {
            class: if said { "live-btn dj-mix-now" } else { "chip dj-mix-now" },
            title: "{title}",
            disabled: verdict.is_err() || busy,
            onclick: move |_| {
                pressing.set(true);
                spawn(async move {
                    if let Err(message) = mix_now(player).await {
                        tell(Some(generator), near, message);
                    }
                    pressing.set(false);
                });
            },
            "mix now"
        }
        if let Some(why) = why {
            span { class: "live-why muted", "{why}" }
        }
    }
}

/// Why *mix now* is greyed out, when it is: why it cannot, or an edit
/// being under way.
fn mix_now_why(verdict: &Result<(), String>, busy: bool) -> Option<String> {
    match verdict {
        Err(why) => Some(why.clone()),
        Ok(()) if busy => Some("an edit is under way".into()),
        Ok(()) => None,
    }
}

/// A track's pin, filled when it is pinned: pins it where it is, or unpins
/// it. A click on it is not a click on what it is on.
#[component]
pub fn PinButton(track: RemoteTrack, pinned: bool) -> Element {
    let player = use_context::<Player>();
    rsx! {
        button {
            class: if pinned { "icon-btn pin-btn pinned" } else { "icon-btn pin-btn" },
            title: if pinned { "pinned: an edit never drops or replaces it, and a replan before it arrives at it; click to unpin" } else { "pin it where it is: an edit never drops or replaces it, and a replan before it arrives at it" },
            onclick: move |event: Event<MouseData>| {
                event.stop_propagation();
                toggle_pin(player, &track);
            },
            {icons::pin()}
        }
    }
}

#[cfg(test)]
mod tests {

    /// Dioxus starts a keyed component afresh only among a list's children,
    /// which is why the deck, the shelf and the others that hold one
    /// track's hooks are each put in a list of one.
    #[test]
    fn mix_now_says_why_it_cannot_or_that_an_edit_is_under_way() {
        assert_eq!(mix_now_why(&Err("too late".into()), true).as_deref(), Some("too late"));
        assert_eq!(mix_now_why(&Ok(()), true).as_deref(), Some("an edit is under way"));
        assert_eq!(mix_now_why(&Ok(()), false), None);
    }

    #[test]
    fn a_keyed_component_starts_afresh_only_in_a_list() {
        use std::sync::atomic::{AtomicI64, Ordering};
        static SHOWN: AtomicI64 = AtomicI64::new(0);
        static ID: GlobalSignal<i64> = Signal::global(|| 1);
        static LISTED: GlobalSignal<bool> = Signal::global(|| false);
        #[component]
        fn Held(id: i64) -> Element {
            let first = use_hook(|| id);
            SHOWN.store(first, Ordering::SeqCst);
            rsx! { "{first}" }
        }
        fn app() -> Element {
            let id = ID();
            if LISTED() {
                rsx! { for id in std::iter::once(id) { Held { key: "{id}", id } } }
            } else {
                rsx! { Held { key: "{id}", id } }
            }
        }
        for listed in [false, true] {
            let mut dom = VirtualDom::new(app);
            dom.in_runtime(|| {
                *ID.write() = 1;
                *LISTED.write() = listed;
            });
            dom.rebuild_in_place();
            dom.in_runtime(|| *ID.write() = 2);
            dom.render_immediate(&mut dioxus::dioxus_core::NoOpMutations);
            let shown = SHOWN.load(Ordering::SeqCst);
            assert_eq!(shown, if listed { 2 } else { 1 }, "listed: {listed}");
        }
    }
    use super::*;
    use crate::api::MixCue;
    use crate::session::{Group, MixSegment};

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, duration: Some(300), ..RemoteTrack::default() }
    }

    /// A mix of 11, 12 and 13, each part 100 seconds long from the swap
    /// into it, its own seconds at the stream's tempo from where it enters.
    fn mix() -> MixSegment {
        let cue = |track_id, enters: f64| MixCue {
            track_id,
            enters,
            leaves: enters + 130.0,
            transition: Some((enters + 100.0, enters + 130.0)),
            swap: Some(enters + 115.0),
            own: Some((enters - 20.0, 1.0)),
        };
        let mut cues = vec![cue(11, 0.0), cue(12, 100.0), cue(13, 200.0)];
        cues[2].transition = None;
        cues[2].swap = None;
        let way = |to| MixWay { to, score: 0.7, ratio: 1.0, key_steps: Some(1), out_at: (120.0, 150.0), ..MixWay::default() };
        MixSegment { key: "k".into(), seconds: 330.0, cues, ways: vec![way(12), way(13)], ..MixSegment::default() }
    }

    fn session() -> Session {
        Session {
            queue: [1, 11, 12, 13, 5].into_iter().map(track).collect(),
            groups: vec![
                Group { id: 1, kind: GroupKind::Added, tracks: vec![1, 5], continued: false },
                Group { id: 2, kind: GroupKind::Mix(mix()), tracks: vec![11, 12, 13], continued: false },
            ],
            index: 1,
            ..Session::default()
        }
    }

    #[test]
    fn each_gap_says_how_the_track_goes_on() {
        let mut session = session();
        let links: Vec<Option<Link>> = (0..5).map(|row| link(&session, row)).collect();
        assert_eq!(links[0], Some(Link::Whole), "into the mix from a plain track");
        assert!(matches!(&links[1], Some(Link::Mixed(Some(way))) if way.to == 12));
        assert!(matches!(&links[2], Some(Link::Mixed(Some(way))) if way.to == 13));
        assert_eq!(links[3], Some(Link::Whole), "out of the mix's last");
        assert_eq!(links[4], None, "the end of the queue");

        // Mixed, a track the server cuts out of, and one it has not got to.
        session.mixed = true;
        session.cuts = vec![13];
        assert_eq!(link(&session, 3), Some(Link::Cut));
        assert_eq!(link(&session, 0), Some(Link::Waiting));
    }

    #[test]
    fn the_transition_in_is_placed_in_the_tracks_own_seconds() {
        let mut session = session();
        // 11 is the stream's first: nothing mixed into it there.
        assert_eq!(outgoing(&session).coming.came, None);
        // 11 mixes into 12 from 100 to 130 of the stream; 12's own second x
        // is the stream's 80 + x, so it came in over its own 20 to 50.
        session.index = 2;
        assert_eq!(outgoing(&session).coming.came, Some((20.0, 50.0)));
        // And 12 into 13 over 13's own 20 to 50 likewise.
        session.index = 3;
        assert_eq!(outgoing(&session).coming.came, Some((20.0, 50.0)));
    }

    #[test]
    fn the_transition_out_is_placed_in_the_tracks_own_seconds() {
        let mut session = session();
        // 11 plays its part from 0 to its swap at 115; it mixes out from
        // 100, which is its own 120, as it entered the stream at its own 20.
        let out = outgoing(&session);
        assert_eq!(out.coming.window, Some((120.0, 150.0)));
        assert_eq!(out.coming.swap, Some(135.0));
        assert_eq!(out.mixes_at, Some(100.0));
        assert_eq!(out.swaps_at, Some(115.0));
        assert_eq!(out.along.and_then(|along| along.own_at(10.0)), Some(30.0));

        // The track's own length is not what ends it: its part does.
        let length = Some(300.0);
        assert_eq!(countdown(&out, 58.2, length, false).as_deref(), Some("mixes out in 0:42"));
        assert_eq!(countdown(&out, 103.0, length, false).as_deref(), Some("mixing · bass swap in 0:12"));
        assert_eq!(countdown(&out, 115.0, length, false), None);

        // The mix's last track goes on into nothing of its stream: its part
        // runs from the swap into it, 215, to the stream's end, 330.
        session.index = 3;
        let out = outgoing(&session);
        assert_eq!((out.coming.window, out.coming.swap), (None, None));
        assert!(out.along.is_some(), "still on the stream");
        assert_eq!(countdown(&out, 10.0, length, false).as_deref(), Some("ends in 1:45"));

        // A plain track has no stream, and ends with itself.
        session.index = 0;
        let out = outgoing(&session);
        assert_eq!(out, Outgoing::default());
        assert_eq!(countdown(&out, 100.0, length, false).as_deref(), Some("ends in 3:20"));
        assert_eq!(countdown(&out, 100.0, length, true).as_deref(), Some("the queue ends in 3:20"));
        assert_eq!(countdown(&out, 100.0, None, false), None, "its length unknown");
    }

    #[test]
    fn a_stream_that_does_not_place_its_tracks_falls_back_on_the_way() {
        let mut session = session();
        if let GroupKind::Mix(mix) = &mut session.groups[1].kind {
            for cue in &mut mix.cues {
                cue.own = None;
            }
        }
        let out = outgoing(&session);
        assert_eq!(out.coming.window, Some((120.0, 150.0)), "the way's own out_at");
        assert_eq!(out.coming.swap, None);
        assert_eq!(out.along.and_then(|along| along.own_at(10.0)), None, "no line");
    }

    #[test]
    fn gaps_mix_at_their_ways_out() {
        // 11 plays 0 to 115 of the stream and is 10 seconds in: it mixes out
        // from 100, in 90. 12 plays 115 to 215, from 105 seconds on, and
        // mixes out from 200, which is 85 into it.
        let session = session();
        assert_eq!(mix_times(&session, 10.0, 1..3), vec![Some(90.0), Some(190.0)]);
        // Only the gaps of the rows asked for.
        assert_eq!(mix_times(&session, 10.0, 2..3), vec![Some(190.0)]);
        assert_eq!(mix_times(&session, 10.0, 0..2), vec![None, Some(90.0)], "a row before the one playing has none");
        // Already mixing out is now.
        assert_eq!(mix_times(&session, 110.0, 1..2), vec![Some(0.0)]);
    }

    #[test]
    fn a_cut_gap_mixes_at_the_tracks_end() {
        let mut session = session();
        session.mixed = true;
        session.cuts = vec![13];
        // 13 plays 215 to 330 of the stream, 115 seconds, starting 205 from
        // now; the last track has no gap after it.
        assert_eq!(mix_times(&session, 10.0, 3..5), vec![Some(320.0), None]);
        // A plain track played whole.
        session.index = 0;
        assert_eq!(mix_times(&session, 50.0, 0..1), vec![Some(250.0)]);
        // A length not known ends the times.
        session.queue[0].duration = None;
        assert_eq!(mix_times(&session, 50.0, 0..2), vec![None, None]);
    }

    /// A way out at `out` seconds of the playing track's own, scored `score`.
    fn out_at(out: f64, score: f64) -> MixWay {
        MixWay { to: 2, score, out: out as usize, out_at: (out, out + 32.0), ..MixWay::default() }
    }

    #[test]
    fn soonest_takes_the_first_way_out_after_the_lead() {
        let ways = [out_at(200.0, 0.9), out_at(120.0, 0.5), out_at(90.0, 0.95), out_at(120.0, 0.7), out_at(160.0, 0.8)];
        // At 80 with a 20 s lead, 90 is too close: the first at 100 or after,
        // the better of the two at 120.
        assert_eq!(soonest(&ways, 80.0, 20.0, None), Ok(out_at(120.0, 0.7)));
        assert_eq!(soonest(&ways, 70.0, 20.0, None), Ok(out_at(90.0, 0.95)), "exactly the lead away");
        // Sooner than the way the gap mixes by now.
        assert_eq!(soonest(&ways, 80.0, 20.0, Some(&out_at(200.0, 0.9))), Ok(out_at(120.0, 0.7)));
    }

    #[test]
    fn soonest_refuses_when_nothing_is_far_enough() {
        let ways = [out_at(90.0, 0.9), out_at(110.0, 0.8)];
        assert_eq!(soonest(&ways, 100.0, 20.0, None), Err(NotNow::NothingSoon));
        assert_eq!(soonest(&[], 0.0, 20.0, None), Err(NotNow::NothingSoon));
        // The way it mixes by now comes before anything that could render.
        assert_eq!(soonest(&ways, 100.0, 20.0, Some(&out_at(115.0, 0.5))), Err(NotNow::Earlier));
    }

    #[test]
    fn soonest_refuses_while_mixing() {
        let ways = [out_at(200.0, 0.9)];
        assert_eq!(soonest(&ways, 130.0, 20.0, Some(&out_at(120.0, 0.5))), Err(NotNow::Mixing));
        assert_eq!(soonest(&ways, 120.0, 20.0, Some(&out_at(120.0, 0.5))), Err(NotNow::Mixing), "just started");
    }

    #[test]
    fn soonest_refuses_a_way_later_than_the_current() {
        let ways = [out_at(150.0, 0.9), out_at(200.0, 0.8)];
        assert_eq!(soonest(&ways, 100.0, 20.0, Some(&out_at(140.0, 0.5))), Err(NotNow::Earlier));
        assert_eq!(soonest(&ways, 100.0, 20.0, Some(&out_at(150.0, 0.5))), Err(NotNow::Earlier), "no sooner than it");
    }

    #[test]
    fn each_refusal_says_why() {
        assert_eq!(NotNow::Mixing.to_string(), "already mixing");
        assert_eq!(NotNow::NothingSoon.to_string(), "nothing to mix into soon enough");
        assert_eq!(NotNow::NoNext.to_string(), "nothing after this track");
        assert_eq!(NotNow::Earlier.to_string(), "it mixes out sooner already");
        assert_eq!(NotNow::Unplaced.to_string(), "the stream does not say where in this track it is");
        assert_eq!(NotNow::Plain.to_string(), "playing on its own: mixing starts from the next track");
    }

    #[test]
    fn mix_now_goes_from_where_the_track_playing_has_got_to() {
        let mut session = session();
        session.position = 50.0;
        let from = mix_now_from(&session).unwrap().unwrap();
        assert_eq!((from.row, from.from, from.to), (1, 11, 12));
        assert_eq!(from.position, 70.0, "in 11's own seconds, not the stream's");
        assert_eq!(from.current.map(|way| way.to), Some(12));

        session.position = 105.0;
        assert_eq!(mix_now_from(&session), Err(NotNow::Mixing), "its way out is being heard");

        // A stream that does not place its tracks: the stream's seconds are
        // not the track's, so nothing is chosen by them.
        session.position = 50.0;
        if let GroupKind::Mix(mix) = &mut session.groups[1].kind {
            mix.cues[0].own = None;
        }
        assert_eq!(mix_now_from(&session), Err(NotNow::Unplaced));

        session.index = 4;
        session.position = 10.0;
        assert_eq!(mix_now_from(&session), Err(NotNow::NoNext));

        // Played whole, the queue not mixed, there is nothing to choose;
        // played plainly in a mixed queue, mixing starts from the next track,
        // which the mixer lays out from, so nothing is chosen here either.
        session.index = 0;
        assert_eq!(mix_now_from(&session), Ok(None));
        session.mixed = true;
        assert_eq!(mix_now_from(&session), Err(NotNow::Plain));
        session.cuts = vec![1];
        assert_eq!(mix_now_from(&session), Err(NotNow::Plain), "cut into the next");
    }

    #[test]
    fn a_gap_is_rendered_once_the_stream_passes_its_way() {
        let session = session();
        // 11's way into 12 ends at 130 of the stream.
        assert_eq!(ready(&session, 1, Some(130.0)), Ready::Rendered);
        assert_eq!(ready(&session, 1, Some(500.0)), Ready::Rendered);
    }

    #[test]
    fn a_gap_short_of_it_is_rendering() {
        let session = session();
        assert_eq!(ready(&session, 1, Some(129.0)), Ready::Rendering);
        assert_eq!(ready(&session, 0, Some(500.0)), Ready::Plain, "played whole");
        assert_eq!(ready(&session, 4, None), Ready::Plain, "the end of the queue");
    }

    #[test]
    fn a_gap_on_a_stream_not_followed_is_not_known() {
        // Viewed from a device that is not following the stream: no render
        // status is held, so neither rendered nor rendering is claimed.
        let session = session();
        assert_eq!(ready(&session, 1, None), Ready::Unknown);
        assert_eq!(ready(&session, 2, None), Ready::Unknown);
    }

    #[test]
    fn a_cut_gap_says_why() {
        let mut session = session();
        session.mixed = true;
        session.cuts = vec![13];
        assert_eq!(ready(&session, 3, None), Ready::Cut(CutWhy::Unknown), "the server did not say");
        session.cut_why = vec![(13, CutWhy::NotAnalysed(5))];
        assert_eq!(ready(&session, 3, None), Ready::Cut(CutWhy::NotAnalysed(5)));
        for (why, words) in [
            (CutWhy::NotAnalysed(5), "not analysed for mixing"),
            (CutWhy::Tempo, "tempo too far"),
            (CutWhy::NoPhrases, "no phrases go together"),
            (CutWhy::RunFull, "run too long"),
            (CutWhy::Picked, "cut here by you"),
            (CutWhy::PickDoesNotFit, "your pick does not fit here"),
        ] {
            assert_eq!(cut_words(why), words);
        }
    }
}
