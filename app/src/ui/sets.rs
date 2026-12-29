//! Library, Sets: the sets kept, the former saved mixes among them, each a
//! line with its slot, size and readiness, opened in Prep, started, renamed,
//! copied, deleted or exported, and *New set*, which asks for a name, a slot
//! and a shape and opens the set it makes in Prep.
//!
//! A saved mix is a set with no slot, so it is listed here too, reading
//! without one; an older app still finds it under its *mixes*. Reached from
//! the top bar, not among the library's filters.

use super::generate::{failure, mix_rows};
use super::library::{Library, View};
use super::mixes::length;
use super::player::Player;
use super::prep::{shape_words, SHAPES};
use crate::backend::backend;
use crate::session::{GroupKind, MixSegment, Playing, Session, SetPiece};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use stelly_core::checklist::{cant_play, live_warnings, ready_to_start};
use stelly_core::api::{MixPlan, NewSet, SetEditRequest, SetSummary, Unavailable};
use stelly_core::sets::{days_of, is_rendered, starting, SetDoc, SetEdit, SetTrack, Shape, Slot};

/// A Sunday to Saturday, by days since 1970-01-01, a Thursday.
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// "HH:MM" of a minute of the day, wrapping past midnight.
fn clock(minute: i64) -> String {
    let minute = minute.rem_euclid(24 * 60);
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// What a slot is called: "Sat 23:00–02:00", with "Tonight" for a day that
/// is on at `now` (unix seconds), and no day for a slot without one.
pub(crate) fn slot_words(slot: &Slot, now: Option<i64>) -> String {
    let hours = format!("{}–{}", clock(i64::from(slot.start)), clock(i64::from(slot.end)));
    let Some(days) = slot.date.as_deref().and_then(days_of) else { return hours };
    let tonight = now.is_some_and(|now| {
        let today = (now + i64::from(slot.utc_offset) * 60).div_euclid(86_400);
        today == days || slot.minute_at(now).is_some()
    });
    if tonight {
        format!("Tonight {hours}")
    } else {
        format!("{} {hours}", WEEKDAYS[(days + 4).rem_euclid(7) as usize])
    }
}

/// A set's size and length, on its steps: "12 tracks · 54 min", or "no tracks yet".
pub fn size_words(s: &SetSummary) -> String {
    let tracks = match s.tracks {
        0 if s.yours > 0 => return format!("{} of yours, not built yet", s.yours),
        0 => return "no tracks yet".to_string(),
        1 => "1 track".to_string(),
        n => format!("{n} tracks"),
    };
    if s.seconds > 0.0 {
        format!("{tracks} · {}", length(s.seconds))
    } else {
        tracks
    }
}

/// What a row of the list says of set `s`, in one line: what is in the way of
/// its night, the worst first, a track that can't play by its title when `named`,
/// or "ready".
pub fn line_words(s: &SetSummary, named: Option<&(String, String)>) -> String {
    if s.tracks == 0 {
        return size_words(s);
    }
    match (cant_play(s), named) {
        (0, _) => {}
        (1, Some((title, _))) if s.unplayable.is_some() => return format!("«{title}» can't play"),
        (1, _) => return "1 track can't play".into(),
        (n, _) => return format!("{n} tracks can't play"),
    }
    if s.render_failed.is_some() {
        return "can't be rendered".into();
    }
    let warnings = live_warnings(s);
    if !warnings.is_empty() {
        return warnings.join(" · ");
    }
    match (s.open_notes, s.render) {
        (_, Some(done)) if done < 1.0 => format!("rendering, {:.0}%", f64::from(done.max(0.0) * 100.0).floor()),
        (1, _) => "1 note to look at".into(),
        (n, _) if n > 1 => format!("{n} notes to look at"),
        _ if s.slot.is_none() => "no slot".into(),
        (_, None) => "not rendered yet".into(),
        _ => "ready".into(),
    }
}

/// How far into the night set `s` is ready, rendered `done` of it, as
/// Prep's header says it: a clock time with a slot, else from 0:00.
pub fn rendered_to(s: &SetSummary, done: f32) -> String {
    let minutes = (f64::from(done) * s.seconds / 60.0).round() as i64;
    match &s.slot {
        Some(slot) => clock(i64::from(slot.start) + minutes),
        None => format!("{}:{:02}", minutes / 60, minutes % 60),
    }
}

/// What Live says of set `s` beside its name, offering to start it:
/// "ready" only when `ready_to_start`, else what is not, in a few words,
/// then its `live_warnings` (risky transitions, how short or over). `named`
/// is the title and artist of its track that can't play, when known.
pub fn start_label(s: &SetSummary, named: Option<&(String, String)>) -> String {
    let mut parts = Vec::new();
    if let Some(unplayable) = s.unplayable.filter(|unplayable| unplayable.why != Unavailable::Unknown) {
        let track = match named {
            Some((title, _)) => format!("«{title}»"),
            None => format!("track {}", unplayable.track),
        };
        parts.push(format!("{track} can't play \u{2014} swap it in the set"));
    } else if s.render_failed.is_some() {
        parts.push("can't render".to_string());
    } else {
        parts.push(match s.render {
            Some(done) if done >= 1.0 && ready_to_start(s) => "ready".to_string(),
            Some(done) if done >= 1.0 => "rendered".to_string(),
            Some(done) if done > 0.0 => format!("rendered to {}", rendered_to(s, done)),
            Some(_) => "waiting to render".to_string(),
            None => "not rendered ahead".to_string(),
        });
    }
    parts.extend(live_warnings(s));
    parts.join(" · ")
}

/// Why the set can't be rendered, in a line of its own: the track that
/// can't be fetched named, by `named` (its title and artist) when known,
/// with why and what to do, "can't render: «Title» by Artist is no longer
/// available — swap it"; else what the server says. None when it renders.
pub fn failure_line(s: &SetSummary, named: Option<&(String, String)>) -> Option<String> {
    if s.tracks == 0 {
        return None;
    }
    if let Some(unplayable) = s.unplayable.filter(|unplayable| unplayable.why != Unavailable::Unknown) {
        let track = match named {
            Some((title, artist)) if !artist.is_empty() => format!("«{title}» by {artist}"),
            Some((title, _)) => format!("«{title}»"),
            None => format!("track {}", unplayable.track),
        };
        return Some(format!("can't render: {track} {} — swap it", unplayable.why.words()));
    }
    s.render_failed.as_ref().map(|why| format!("can't render: {why}"))
}

/// Minutes of the day in "HH:MM", as a time input gives it.
fn minutes_of(text: &str) -> Option<u16> {
    let (hours, minutes) = text.split_once(':')?;
    let (hours, minutes): (u16, u16) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

/// The device's offset from UTC, minutes, at the slot's date and start in
/// its own time zone, read from the system's zone rules; at that time
/// today when the slot has no day. `None` when it can't be read.
fn local_offset(date: Option<&str>, start: u16) -> Option<i32> {
    zone::offset_at(date.and_then(date_parts), start)
}

/// Year, month and day of a `YYYY-MM-DD` date.
fn date_parts(date: &str) -> Option<(i32, u32, u32)> {
    days_of(date)?;
    let mut parts = date.split('-');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg(unix)]
mod zone {
    extern "C" {
        /// Reads `TZ` and the zone files again, POSIX's; not in `libc`.
        fn tzset();
    }

    /// The offset at `start` on `date`, or today when none, as `mktime`
    /// settles it in the local zone, summer time and all.
    pub(super) fn offset_at(date: Option<(i32, u32, u32)>, start: u16) -> Option<i32> {
        // SAFETY: `tzset`, `time`, `localtime_r` and `mktime` are given
        // valid pointers to values on this stack, and `tm` is plain data.
        unsafe {
            tzset();
            let mut tm: libc::tm = std::mem::zeroed();
            let (year, month, day) = match date {
                Some(date) => date,
                None => {
                    let now = libc::time(std::ptr::null_mut());
                    if libc::localtime_r(&now, &mut tm).is_null() {
                        return None;
                    }
                    (tm.tm_year + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32)
                }
            };
            let mut at: libc::tm = std::mem::zeroed();
            at.tm_year = year - 1900;
            at.tm_mon = month as i32 - 1;
            at.tm_mday = day as i32;
            at.tm_hour = i32::from(start / 60);
            at.tm_min = i32::from(start % 60);
            at.tm_isdst = -1;
            if libc::mktime(&mut at) == -1 {
                return None;
            }
            i32::try_from(at.tm_gmtoff / 60).ok()
        }
    }
}

#[cfg(not(unix))]
mod zone {
    pub(super) fn offset_at(_date: Option<(i32, u32, u32)>, _start: u16) -> Option<i32> {
        None
    }
}

/// The slot a form's day, start and end make, its offset read from this
/// device's time zone at that day and start; or why it can't be made.
pub(super) fn slot_from_form(date: &str, start: &str, end: &str) -> Result<Slot, &'static str> {
    let (Some(start), Some(end)) = (minutes_of(start), minutes_of(end)) else { return Err("give a start and an end") };
    if start == end {
        return Err("start and end are the same time");
    }
    let date = Some(date.trim().to_string()).filter(|day| !day.is_empty());
    let utc_offset = local_offset(date.as_deref(), start).ok_or("couldn't read this device's time zone")?;
    Ok(Slot { date, start, end, utc_offset })
}

/// The shape a form's choice names, by its words, the first when it names
/// none.
fn shape_of(words: &str) -> Shape {
    SHAPES.into_iter().find(|&shape| shape_words(shape) == words).unwrap_or_default()
}

/// How long a slot is, from the form's start to its end, from which a new
/// set starts from the whole night's arc.
const FULL_NIGHT_FROM: u16 = 4 * 60;

/// The shape a new set's curve starts from unless one is chosen, by the
/// form's `start` and `end`: the whole night's arc for a slot of four hours
/// or more, else steady, which surprises no slot, a warm-up's least of all.
fn first_shape(start: &str, end: &str) -> Shape {
    match (minutes_of(start), minutes_of(end)) {
        (Some(start), Some(end)) if (end + 24 * 60 - start) % (24 * 60) >= FULL_NIGHT_FROM => Shape::WarmUpPeakClose,
        _ => Shape::Steady,
    }
}

/// The energy select of a slot's form: the shape `chosen`, else the one
/// the slot's `start` and `end` start from, see `first_shape`.
#[component]
fn ShapeField(chosen: Signal<Option<String>>, start: String, end: String) -> Element {
    let mut chosen = chosen;
    let shown = chosen().unwrap_or_else(|| shape_words(first_shape(&start, &end)).to_string());
    rsx! {
        label { class: "muted", 
            "energy"
            select { value: "{shown}", onchange: move |event| chosen.set(Some(event.value())),
                for each in SHAPES {
                    option { value: shape_words(each), selected: shape_words(each) == shown, "{shape_words(each)}" }
                }
            }
        }
    }
}

/// Why a new set can't be made yet, if it can't.
fn refusal(name: &str, start: &str, end: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        return Some("give the set a name");
    }
    let (Some(start), Some(end)) = (minutes_of(start), minutes_of(end)) else { return Some("give a start and an end") };
    (start == end).then_some("start and end are the same time")
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}

/// Open a set, which every + adds to from then on. `library` is taken by the component, as it is not
/// found from a spawned task or a handler outside its subtree.
pub fn open_set(library: Library, id: i64) {
    *super::prep::OPEN_SET.write() = Some(id);
    *super::prep::STEP.write() = None;
    library.go(View::Dj);
}

/// Start a set: the set as saved now becomes the queue, one mix
/// segment for each of its pieces, back to back, see `sets::starting`,
/// played from where the clock says inside its slot, its tracks not marked
/// open locked; then its night is shown. `then` hears why not, when it can't.
pub fn start_set(player: Player, id: i64, then: impl FnOnce(Option<String>) + 'static) {
    spawn_forever(async move {
        match loaded(id).await {
            Ok((playing, pieces, at, locked)) => {
                super::player::start_set(player, playing, pieces, at, locked);
                let (mut full_open, mut queue_open) = (player.full_open, player.queue_open);
                queue_open.set(false);
                full_open.set(true);
                then(None);
            }
            Err(err) => then(Some(failure(&err))),
        }
    });
}

/// What starting set `id` now loads: the set as started, its pieces, each
/// rendered as a mix, see `sets::is_rendered`, which finds the render made
/// ahead of time for the same plan, the row to play from, and the tracks
/// to lock. A piece whose render is refused plays as plain rows rather
/// than the set not starting.
///
/// With no server, or none that answers, from the copy on this device.
async fn loaded(id: i64) -> anyhow::Result<(Playing, Vec<SetPiece>, usize, Vec<i64>)> {
    match backend().set(id).await {
        Ok(doc) => loaded_of(&doc).await,
        Err(err) => Ok(from_copy(crate::offline::of(id).ok_or(err)?, now_unix())),
    }
}

/// `loaded`, of the set as `doc` has it.
async fn loaded_of(doc: &SetDoc) -> anyhow::Result<(Playing, Vec<SetPiece>, usize, Vec<i64>)> {
    if doc.tracks.is_empty() {
        anyhow::bail!("the set has no tracks yet");
    }
    let starting = starting(doc, now_unix());
    Ok((Playing::of(doc), pieces_of(doc, starting.runs, false).await?, starting.at, starting.locked))
}

/// What starting the set `kept` on this device at the unix time `unix`
/// loads: as with the server, from the track the clock is at.
fn from_copy(kept: crate::offline::Kept, unix: i64) -> (Playing, Vec<SetPiece>, usize, Vec<i64>) {
    let starting = starting(&kept.doc, unix);
    let (pieces, at) = copy_from(&kept, starting.from);
    (kept.playing, pieces, at, starting.locked)
}

/// The pieces of the copy `kept` from the one holding the set's row `row`,
/// and which of their rows it is. A copy that is not whole may lack that
/// track, and goes from the next one it has, or its last.
pub(super) fn copy_from(kept: &crate::offline::Kept, row: usize) -> (Vec<SetPiece>, usize) {
    let place = |row: &SetTrack| {
        kept.pieces.iter().enumerate().find_map(|(piece, held)| Some((piece, held.tracks.iter().position(|track| track.id == row.id)?)))
    };
    let (before, after) = kept.doc.tracks.split_at(row.min(kept.doc.tracks.len()));
    let (piece, at) = after.iter().find_map(place).or_else(|| before.iter().rev().find_map(place)).unwrap_or_default();
    (kept.pieces[piece..].to_vec(), at)
}

/// `runs` of the set `doc` as pieces, each rendered as a mix but a track that
/// plays alone as it is. Their renders are started, unless they are to be
/// `rehearsed`: each is then once it is come to, so that the one waited for
/// has the server to itself. An error when one of those can't be asked about:
/// its transitions would be heard as the cuts they are not. For the night it
/// plays as plain rows, rather than not at all.
pub(super) async fn pieces_of(doc: &SetDoc, runs: Vec<MixPlan>, rehearsed: bool) -> anyhow::Result<Vec<SetPiece>> {
    let ids: Vec<i64> = runs.iter().flat_map(|run| run.tracks.iter().copied()).collect();
    let renders = futures_util::future::join_all(runs.iter().map(|run| async move {
        Ok::<_, anyhow::Error>(match (is_rendered(doc, run), rehearsed) {
            (false, _) => None,
            (true, true) => Some(backend().mix_render_look(run).await?),
            (true, false) => backend().mix_render(run).await.ok(),
        })
    }));
    let (rows, renders) = futures_util::future::join(mix_rows(&ids, &[]), renders).await;
    let mut rows = with_lengths(rows, doc).into_iter();
    let mut pieces = Vec::with_capacity(runs.len());
    for (run, render) in runs.into_iter().zip(renders) {
        let render = render?;
        let tracks: Vec<_> = rows.by_ref().take(run.tracks.len()).collect();
        let kind = render.map(|render| {
            GroupKind::Mix(MixSegment {
                from: tracks.first().map(|track| track.title.clone()).unwrap_or_default(),
                like: None,
                key: render.key,
                stream: render.stream,
                seconds: render.seconds,
                cues: render.tracks,
                ways: run.ways,
            })
        });
        pieces.push(SetPiece { tracks, kind });
    }
    Ok(pieces)
}

/// `rows` with the length `doc` knows of each, where the row has none: a
/// track from the space comes without one, and the player then could not
/// say how long it is.
fn with_lengths(rows: Vec<crate::catalogue::RemoteTrack>, doc: &SetDoc) -> Vec<crate::catalogue::RemoteTrack> {
    let known = |id: i64| doc.tracks.iter().position(|row| row.id == id).and_then(|at| doc.lengths.get(at).copied().flatten());
    rows.into_iter()
        .map(|row| match (row.duration, known(row.id)) {
            (None, Some(seconds)) => crate::catalogue::RemoteTrack { duration: Some(seconds.round() as _), ..row },
            _ => row,
        })
        .collect()
}

/// The set kept of what played: `made`, the new set as the server made it,
/// holding `plan`'s tracks in order and the ways they were mixed by, with
/// no slot and no curve.
fn as_played_doc(made: SetDoc, plan: MixPlan) -> SetDoc {
    let tracks = plan.tracks.iter().map(|&id| SetTrack { id, ..SetTrack::default() }).collect();
    SetDoc { slot: None, curve: None, tracks, plan, ..made }
}

/// Keep what played of a set as a new set called `name`, with no slot.
/// Says what it was called.
pub async fn keep_as_played(name: String, plan: MixPlan) -> anyhow::Result<String> {
    let made = backend().new_set(&NewSet { name, slot: None, ..NewSet::default() }).await?;
    let (id, revision) = (made.id, made.revision);
    let doc = as_played_doc(made, plan);
    let kept = backend().edit_set(id, &SetEditRequest { revision, edit: SetEdit::Replace { doc: Box::new(doc), whole: true } }).await?.done()?;
    Ok(kept.name)
}

/// What became of the last thing done with a set: what to say, and whether
/// it failed.
pub type Note = (String, bool);

/// The sets in the order the server lists them, those still to come
/// soonest first, then those with no day, then those played, with "New
/// set" above.
#[component]
pub fn SetsScreen() -> Element {
    let list = use_resource(move || async move { backend().sets().await.map_err(|err| failure(&err)) });
    let mut creating = use_signal(|| false);
    let now = now_unix();

    rsx! {
        super::kept::KeptList {}
        div { class: "actions",
            button { class: if creating() { "on" } else { "" }, onclick: move |_| creating.toggle(), "New set" }
        }
        if creating() {
            NewSetForm { done: move |_| creating.set(false) }
        }
        match &*list.read() {
            None => rsx! { p { class: "muted", "loading…" } },
            Some(Err(message)) => rsx! {
                p { class: "muted error", "{message}" }
                super::offline_copy::KeptSets {}
            },
            Some(Ok(sets)) if sets.is_empty() => rsx! {
                p { class: "muted", "No sets yet. Make one with New set, from a slot and a shape." }
            },
            Some(Ok(sets)) => rsx! {
                div { class: "shelf",
                    ul { class: "list",
                        for set in sets.clone() {
                            SetRow { key: "{set.id}", set, now }
                        }
                    }
                }
            },
        }
    }
}

/// What a set's ⋯ is asking before it does it.
#[derive(Clone, PartialEq)]
enum Asking {
    Rename(String),
    Delete,
}

/// Whether *Start set* asks first: `queued` tracks are in the queue, playing
/// or paused, which the set would replace.
fn asks_before_starting(queued: usize) -> bool {
    queued > 0
}

/// What starting a set takes the place of in `session`, where it is started.
fn replace_words(session: &Session) -> String {
    match (session.set.as_ref().filter(|set| !set.ended), session.what_plays()) {
        (Some(set), _) if set.is_kept() => format!("“{}” is on: it would end, and what played of it is kept.", set.name),
        (Some(set), _) => format!("“{}” is on: it would end.", set.name),
        (None, Some(what)) => format!("It takes the place of “{}”.", what.name),
        (None, None) => "Nothing else plays.".into(),
    }
}

/// A set asked to be started, until it is answered.
#[derive(Clone, PartialEq)]
pub struct Starting {
    id: i64,
    name: String,
    /// What plays is this device's alone, see `player::go_alone`: the set is
    /// started where the others hear it.
    alone: bool,
    note: Signal<Option<(i64, Note)>>,
}

/// The one asked about.
pub static STARTING: GlobalSignal<Option<Starting>> = Signal::global(|| None);

/// What a set asked about would take the place of, as far as is known.
#[derive(Clone, PartialEq)]
enum Over {
    Finding,
    /// The server does not say.
    Unknown,
    Nobody(String),
    /// This set is on, which it would end.
    Night(i64, String),
}

/// The set that is on in `session`.
fn night_on(session: &Session) -> Option<i64> {
    session.set.as_ref().filter(|set| !set.ended).map(|set| set.id)
}

/// Whether what was `asked` said nothing of the set that is on by now: the
/// question may have been left open for long.
fn asks_again(session: &Session, asked: Option<i64>) -> bool {
    night_on(session).is_some_and(|night| Some(night) != asked)
}

/// Starts set `id` as *Start set* does, see `start_set`, saying on `note`
/// "starting…", then why not when it can't.
pub fn start_noted(player: Player, id: i64, mut note: Signal<Option<(i64, Note)>>) {
    note.set(Some((id, ("starting…".into(), false))));
    start_set(player, id, move |failed| note.set(failed.map(|why| (id, (why, true)))));
}

/// What is asked before a set replaces what plays, over the page. Where the
/// others hear it is not known to a device playing alone: found out first, and
/// nothing is started until it is.
#[component]
pub fn StartAsk() -> Element {
    let player = use_context::<Player>();
    let there = use_resource(move || async move {
        if !STARTING.read().as_ref().is_some_and(|asked| asked.alone) {
            return None;
        }
        Some(super::player::left_to_others(player).await)
    });
    let Some(asked) = STARTING() else { return rsx! {} };
    let known = |session: &Session| match night_on(session) {
        Some(night) => Over::Night(night, replace_words(session)),
        None => Over::Nobody(replace_words(session)),
    };
    let over = if !asked.alone {
        known(&player.session())
    } else {
        match there.read().as_ref().filter(|_| there.finished()) {
            Some(Some(Ok(session))) => known(session),
            Some(Some(Err(()))) => Over::Unknown,
            _ => Over::Finding,
        }
    };
    let shut = move |_| *STARTING.write() = None;
    rsx! {
        div { class: "guard", onclick: shut,
            div {
                class: "guard-card",
                role: "alertdialog",
                "aria-modal": "true",
                "aria-label": "Start {asked.name}",
                onclick: move |event| event.stop_propagation(),
                h2 { "Start “{asked.name}”?" }
                match &over {
                    Over::Finding => rsx! { p { "Finding out what plays…" } },
                    Over::Unknown => rsx! { p { "The server does not say what plays for everyone: nothing can be started now." } },
                    Over::Nobody(words) | Over::Night(_, words) => rsx! { p { "{words}" } },
                }
                if asked.alone {
                    p { "A night is everyone's: starting it brings you back from playing {super::place::ONLY_HERE.to_lowercase()}." }
                }
                // Another for each, so that the focus goes where it is to be.
                for over in std::iter::once(over) {
                    StartAnswers { key: "{matches!(over, Over::Nobody(_))}", asked: asked.clone(), over }
                }
            }
        }
    }
}

/// The answers to `StartAsk`. Enter starts it only where that ends no night.
#[component]
fn StartAnswers(asked: Starting, over: Over) -> Element {
    let player = use_context::<Player>();
    let free = matches!(over, Over::Nobody(_));
    let named = if let Over::Night(night, _) = over { Some(night) } else { None };
    let focus = move |button: Event<MountedData>, first: bool| async move {
        if first {
            let _ = button.set_focus(true).await;
        }
    };
    rsx! {
        div { class: "guard-actions",
            button {
                class: "primary",
                disabled: matches!(over, Over::Finding | Over::Unknown),
                onmounted: move |button| focus(button, free),
                onclick: move |_| {
                    *STARTING.write() = None;
                    let Starting { id, name, alone, mut note } = asked.clone();
                    if !alone {
                        return start_noted(player, id, note);
                    }
                    super::player::rejoin(player);
                    note.set(Some((id, ("starting…".into(), false))));
                    spawn_forever(async move {
                        if !super::player::joined().await {
                            note.set(Some((id, ("the server does not answer: nothing was started".into(), true))));
                        } else if asks_again(&player.peek_session(), named) {
                            note.set(None);
                            *STARTING.write() = Some(Starting { id, name, alone: false, note });
                        } else {
                            start_noted(player, id, note);
                        }
                    });
                },
                "Start it"
            }
            button { onmounted: move |button| focus(button, !free), onclick: move |_| *STARTING.write() = None, "Not yet" }
        }
    }
}

/// *Start this set*, for set `id` named `name`, as Ready offers it, see
/// `start_noted`: asking first when it would replace a queue, see `StartAsk`,
/// then saying how starting went. Drawn as the one thing to do when `primary`.
#[component]
pub fn StartButton(id: i64, name: String, primary: bool) -> Element {
    let player = use_context::<Player>();
    let note = use_signal(|| None::<(i64, Note)>);
    let said = note.read().clone().filter(|(of, _)| *of == id).map(|(_, said)| said);
    let starting = said.as_ref().is_some_and(|(_, failed)| !failed);
    let start = move || start_noted(player, id, note);
    let mut full_open = player.full_open;
    // It is on: there is nothing to start.
    if player.set.read().as_ref().is_some_and(|set| set.id == id && !set.ended) {
        return rsx! {
            button { class: if primary { "live-btn primary" } else { "live-btn" }, onclick: move |_| full_open.set(true), "Open the night" }
        };
    }
    rsx! {
        button {
            class: if primary { "live-btn primary" } else { "live-btn" },
            disabled: starting,
            onclick: move |_| {
                // It is started where the others hear it, over what plays there.
                let alone = player.alone.peek().is_some();
                if alone || asks_before_starting(player.queue.peek().len()) {
                    *STARTING.write() = Some(Starting { id, name: name.clone(), alone, note });
                } else {
                    start();
                }
            },
            "Start this set"
        }
        match said {
            Some((words, true)) => rsx! { p { class: "live-said error", "{words}" } },
            Some((words, false)) => rsx! { p { class: "muted live-said", "{words}" } },
            None => rsx! {},
        }
    }
}

/// A set of the list: its name, when it is, and one line of words. Pressed,
/// it opens; everything else that is done with it is in it.
#[component]
fn SetRow(set: SetSummary, now: i64) -> Element {
    let library = use_context::<Library>();
    let open = super::prep::OPEN_SET() == Some(set.id);
    // The track that can't be fetched, by its title and artist once known.
    let unplayable = set.unplayable.map(|unplayable| unplayable.track);
    let named = use_resource(use_reactive!(|unplayable| async move {
        let track = unplayable?;
        let meta = backend().space_tracks(vec![track]).await.ok()?.into_iter().find(|meta| meta.track_id == track)?;
        Some((meta.title, meta.artist))
    }));
    let words = line_words(&set, named.read().clone().flatten().as_ref());
    rsx! {
        li { class: "set-item",
            button {
                class: if open { "set-open on" } else { "set-open" },
                "aria-current": open.then_some("true"),
                onclick: move |_| open_set(library, set.id),
                span { class: "set-text",
                    span { class: "title ellipsis", "{set.name}" }
                    span { class: if words == "ready" { "set-words is-ready" } else { "set-words" }, "{words}" }
                }
                if let Some(slot) = &set.slot {
                    span { class: "muted set-slot", "{slot_words(slot, Some(now))}" }
                }
            }
        }
    }
}

/// The open set's ⋯, on the head of its steps: starting it, and what is done
/// with it as a whole.
#[component]
pub fn SetMenu(id: i64, name: String, empty: bool) -> Element {
    let library = use_context::<Library>();
    let player = use_context::<Player>();
    let prepping = use_context::<super::prep::Prepping>();
    let provider_title = use_context::<super::Provider>().title();
    let mut more = use_signal(|| false);
    let mut asking = use_signal(|| None::<Asking>);
    let mut busy = use_signal(|| false);
    // What came of it is said over the bar: the menu may be gone by then.
    let say = move |words: String| super::place::say(player, words);
    let mut do_rename = move |to: String| {
        let to = to.trim().to_string();
        if !to.is_empty() {
            asking.set(None);
            prepping.edit(SetEdit::Rename { name: to });
        }
    };

    rsx! {
        button {
            class: "icon-btn set-more-btn",
            "aria-label": "More to do with this set",
            "aria-expanded": more(),
            onclick: move |_| {
                asking.set(None);
                more.toggle();
            },
            "\u{22ef}"
        }
        if more() {
            div { class: "set-more",
                if !empty {
                    StartButton { id, name: name.clone(), primary: false }
                }
                button { onclick: { let name = name.clone(); move |_| asking.set(Some(Asking::Rename(name.clone()))) }, "Rename" }
                button {
                    disabled: busy(),
                    onclick: move |_| {
                        busy.set(true);
                        spawn_forever(async move {
                            say(match backend().duplicate_set(id).await {
                                Ok(made) => format!("Copied as “{}”, in your sets", made.name),
                                Err(err) => failure(&err),
                            });
                            let _ = busy.try_write().map(|mut busy| *busy = false);
                        });
                    },
                    "Duplicate"
                }
                button {
                    disabled: busy() || empty,
                    onclick: {
                        let (name, title) = (name.clone(), provider_title.clone());
                        move |_| {
                            let (name, title) = (name.clone(), title.clone());
                            busy.set(true);
                            say(format!("Saving “{name}” to {title}…"));
                            spawn_forever(async move {
                                let done = async {
                                    let tracks: Vec<i64> = backend().set(id).await?.tracks.iter().map(|track| track.id).collect();
                                    backend().export_playlist(&name, &tracks).await
                                };
                                say(match done.await {
                                    Ok(playlist) => format!("Saved to {title} as playlist {playlist}"),
                                    Err(err) => failure(&err),
                                });
                                let _ = busy.try_write().map(|mut busy| *busy = false);
                            });
                        }
                    },
                    "Save to {provider_title}"
                }
                button { class: "danger", onclick: move |_| asking.set(Some(Asking::Delete)), "Delete" }
                match asking() {
                    Some(Asking::Rename(to)) => rsx! {
                        div { class: "set-asks",
                            input {
                                class: "rename-input",
                                r#type: "text",
                                "aria-label": "Its name",
                                value: "{to}",
                                // Selected, so typing replaces it rather than
                                // going in front of it.
                                onmounted: move |_| {
                                    document::eval("const input = document.querySelector('.rename-input'); if (input) { input.focus(); input.select(); }");
                                },
                                oninput: move |event| asking.set(Some(Asking::Rename(event.value()))),
                                onkeydown: move |event: KeyboardEvent| match event.key() {
                                    Key::Enter => {
                                        // Taken before, so the read has ended when renaming clears it.
                                        let asked = asking.peek().clone();
                                        if let Some(Asking::Rename(name)) = asked {
                                            do_rename(name);
                                        }
                                    }
                                    Key::Escape => asking.set(None),
                                    _ => {}
                                },
                            }
                            button { class: "primary", disabled: to.trim().is_empty(), onclick: move |_| do_rename(to.clone()), "Rename it" }
                            button { onclick: move |_| asking.set(None), "Never mind" }
                        }
                    },
                    Some(Asking::Delete) => rsx! {
                        div { class: "set-asks",
                            span { "Delete “{name}”? It can't be brought back." }
                            button {
                                class: "danger",
                                disabled: busy(),
                                onclick: {
                                    let name = name.clone();
                                    move |_| {
                                    let name = name.clone();
                                    busy.set(true);
                                    spawn_forever(async move {
                                        match backend().delete_set(id).await {
                                            Ok(()) => {
                                                say(format!("“{name}” is deleted"));
                                                if *super::prep::OPEN_SET.peek() == Some(id) {
                                                    *super::prep::OPEN_SET.write() = None;
                                                    library.go(View::Sets);
                                                }
                                            }
                                            Err(err) => say(failure(&err)),
                                        }
                                        let _ = busy.try_write().map(|mut busy| *busy = false);
                                    });
                                    }
                                },
                                "Delete it"
                            }
                            button { onclick: move |_| asking.set(None), "Never mind" }
                        }
                    },
                    None => rsx! {},
                }
            }
        }
    }
}

/// Whether a new set is on its way to the server: one at a time, whichever
/// form asked, and still so when the form that asked has been left.
static MAKING: GlobalSignal<bool> = Signal::global(|| false);

/// Claims the making of a new set: false while one is on its way already.
fn claim_making() -> bool {
    if *MAKING.peek() {
        return false;
    }
    *MAKING.write() = true;
    true
}

/// The new set asked for has been made, or refused.
fn done_making() {
    *MAKING.write() = false;
}

/// *New set*: a name, an optional day, a start and an end, and a shape.
/// Makes the set and opens it in Prep. *Create* is off while one is being
/// made, so a second click makes no second set.
#[component]
pub(super) fn NewSetForm(done: EventHandler<()>) -> Element {
    let library = use_context::<Library>();
    let mut name = use_signal(String::new);
    let date = use_signal(String::new);
    let mut start = use_signal(|| "22:00".to_string());
    let mut end = use_signal(|| "02:00".to_string());
    let shape = use_signal(|| None::<String>);
    let mut failed = use_signal(|| None::<String>);

    let reason = refusal(&name.read(), &start.read(), &end.read());
    let make = move |_| {
        if let Some(reason) = refusal(&name.peek(), &start.peek(), &end.peek()) {
            failed.set(Some(reason.into()));
            return;
        }
        let slot = match slot_from_form(&date.peek(), &start.peek(), &end.peek()) {
            Ok(slot) => slot,
            Err(why) => {
                failed.set(Some(why.into()));
                return;
            }
        };
        if !claim_making() {
            return;
        }
        failed.set(None);
        let shape = shape.peek().as_deref().map_or_else(|| first_shape(&start.peek(), &end.peek()), shape_of);
        let ask = NewSet { name: name.peek().trim().to_string(), slot: Some(slot), shape };
        spawn_forever(async move {
            let made = backend().new_set(&ask).await;
            done_making();
            // The form may have been left meanwhile, and its signals with it.
            match made {
                Ok(doc) => {
                    open_set(library, doc.id);
                    done.call(());
                }
                Err(err) => {
                    let _ = failed.try_write().map(|mut failed| *failed = Some(failure(&err)));
                }
            }
        });
    };

    rsx! {
        div { class: "new-set",
            input {
                class: "search",
                value: "{name}",
                autofocus: true,
                placeholder: "its name",
                oninput: move |event| name.set(event.value()),
            }
            DayField { date }
            label { class: "muted", "start" input { r#type: "time", value: "{start}", oninput: move |event| start.set(event.value()) } }
            label { class: "muted", "end" input { r#type: "time", value: "{end}", oninput: move |event| end.set(event.value()) } }
            ShapeField { chosen: shape, start: start(), end: end() }
            button { class: "chip active", disabled: MAKING(), onclick: make, if MAKING() { "Creating…" } else { "Create" } }
            button { class: "chip", onclick: move |_| done.call(()), "never mind" }
            if let Some(message) = failed().or(reason.filter(|_| !name.read().is_empty()).map(String::from)) {
                span { class: "error", "{message}" }
            }
        }
    }
}

/// A slot's optional day: "any day" until one is picked, so that an empty
/// date field, which shows a grey date of its own, does not read as one;
/// once picked, the date, and "any day" to take it off again.
#[component]
pub(super) fn DayField(date: Signal<String>) -> Element {
    let mut date = date;
    let mut picking = use_signal(|| false);
    if date.read().is_empty() && !picking() {
        return rsx! {
            span { class: "muted new-set-day", "day"
                button { class: "chip", onclick: move |_| picking.set(true), "any day" }
            }
        };
    }
    rsx! {
        span { class: "muted new-set-day", "day"
            input { r#type: "date", value: "{date}", autofocus: true, oninput: move |event| date.set(event.value()) }
            button {
                class: "chip",
                onclick: move |_| {
                    date.set(String::new());
                    picking.set(false);
                },
                "any day"
            }
        }
    }
}

/// *Give it a slot*, for a set with none, a former mix's: an optional day,
/// a start and an end, and a shape, handed to `chosen` as a slot and the
/// shape its curve starts from.
#[component]
pub(super) fn SlotForm(chosen: EventHandler<(Slot, Shape)>, close: EventHandler<()>) -> Element {
    let date = use_signal(String::new);
    let mut start = use_signal(|| "22:00".to_string());
    let mut end = use_signal(|| "02:00".to_string());
    let shape = use_signal(|| None::<String>);
    let mut failed = use_signal(|| None::<&'static str>);
    let give = move |_| match slot_from_form(&date.peek(), &start.peek(), &end.peek()) {
        Ok(slot) => {
            failed.set(None);
            let shape = shape.peek().as_deref().map_or_else(|| first_shape(&start.peek(), &end.peek()), shape_of);
            chosen.call((slot, shape));
        }
        Err(why) => failed.set(Some(why)),
    };
    rsx! {
        div { class: "new-set",
            DayField { date }
            label { class: "muted", "start" input { r#type: "time", value: "{start}", oninput: move |event| start.set(event.value()) } }
            label { class: "muted", "end" input { r#type: "time", value: "{end}", oninput: move |event| end.set(event.value()) } }
            ShapeField { chosen: shape, start: start(), end: end() }
            button { class: "chip active", onclick: give, "Give it this slot" }
            button { class: "chip", onclick: move |_| close.call(()), "never mind" }
            if let Some(message) = failed() {
                span { class: "error", "{message}" }
            }
        }
    }
}

/// Take `track` out of the person's own of set `id`.
async fn take_out_of(id: i64, track: i64) -> anyhow::Result<()> {
    let doc = backend().set(id).await?;
    backend().edit_set(id, &SetEditRequest { revision: doc.revision, edit: SetEdit::CrateRemove { track } }).await?.done()?;
    Ok(())
}

/// "Add to a set…" in a track's menu: opens to the sets, and puts the track
/// in the one picked as a crate track with no anchor.
#[component]
pub fn AddToSet(track_id: i64, #[props(default)] opened: bool) -> Element {
    let mut open = use_signal(|| opened);
    let mut said = use_signal(|| None::<Note>);
    let sets = use_resource(move || async move {
        if open() {
            Some(backend().sets().await.map_err(|err| failure(&err)))
        } else {
            None
        }
    });
    let add = move |id: i64, name: String| {
        spawn_forever(async move {
            let result = async {
                let doc = backend().set(id).await?;
                backend().edit_set(id, &SetEditRequest { revision: doc.revision, edit: SetEdit::CrateAdd { track: track_id, anchor: None } }).await?.done()
            }
            .await;
            let note = match result {
                Ok(_) => {
                    super::prep::reload_if_open(id);
                    super::kept::placed_in_a_set(track_id);
                    // Over the bar, as what was open to add it may be gone.
                    let title = super::side::title_for(track_id);
                    let take_out = move || {
                        spawn_forever(async move {
                            if take_out_of(id, track_id).await.is_ok() {
                                super::prep::reload_if_open(id);
                                super::kept::out_of_the_set(track_id);
                            }
                        });
                    };
                    super::place::say_undo(format!("“{title}” is in {name}"), std::rc::Rc::new(take_out));
                    return;
                }
                Err(err) => (failure(&err), true),
            };
            let _ = said.try_write().map(|mut said| *said = Some(note));
        });
    };

    rsx! {
        button { class: "menu-item", onclick: move |_| open.toggle(), "Add to a set…" }
        if open() {
            match &*sets.read() {
                Some(Some(Ok(sets))) => rsx! {
                    if sets.is_empty() {
                        span { class: "muted", "no sets yet" }
                    }
                    for set in sets.clone() {
                        button {
                            key: "{set.id}",
                            class: "menu-item",
                            onclick: { let name = set.name.clone(); move |_| add(set.id, name.clone()) },
                            span { class: "ellipsis", "{set.name}" }
                        }
                    }
                },
                Some(Some(Err(message))) => rsx! { span { class: "error", "{message}" } },
                _ => rsx! { span { class: "muted", "loading…" } },
            }
            if let Some((message, failed)) = said() {
                span { class: if failed { "error" } else { "muted" }, "{message}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::sets::Slot;

    /// A set's tracks are queued with the lengths the set knows of them,
    /// which the space does not give, so the player can say how long each
    /// is; a length the track has already stays.
    #[test]
    fn a_started_sets_rows_know_their_lengths() {
        use crate::catalogue::RemoteTrack;
        let doc = SetDoc {
            tracks: vec![SetTrack { id: 1, ..SetTrack::default() }, SetTrack { id: 2, ..SetTrack::default() }, SetTrack { id: 3, ..SetTrack::default() }],
            lengths: vec![Some(307.4), None, Some(200.0)],
            ..SetDoc::default()
        };
        let rows = vec![
            RemoteTrack { id: 1, ..RemoteTrack::default() },
            RemoteTrack { id: 2, ..RemoteTrack::default() },
            RemoteTrack { id: 3, duration: Some(199), ..RemoteTrack::default() },
        ];
        let rows = with_lengths(rows, &doc);
        assert_eq!(rows.iter().map(|row| row.duration).collect::<Vec<_>>(), vec![Some(307), None, Some(199)]);
    }

    /// Started from the copy on this device, a set begins where it would
    /// with the server: at the track the clock is at, whenever the copy was
    /// made.
    #[test]
    fn a_copy_starts_where_the_clock_says() {
        use crate::catalogue::RemoteTrack;
        // Five tracks of 200 s from midnight UTC, cut between 2 and 3.
        let way = |to| stelly_core::api::MixWay { to, out_at: (195.0, 205.0), into_at: (0.0, 10.0), ..Default::default() };
        let doc = SetDoc {
            tracks: (1..=5).map(|id| SetTrack { id, ..SetTrack::default() }).collect(),
            lengths: vec![Some(200.0); 5],
            plan: MixPlan { tracks: (1..=5).collect(), ways: vec![way(2), way(4), way(5)], ..MixPlan::default() },
            slot: Some(Slot { start: 0, end: 60, ..Slot::default() }),
            ..SetDoc::default()
        };
        let pieces = |all: &[&[i64]]| -> Vec<SetPiece> {
            all.iter().map(|ids| SetPiece { tracks: ids.iter().map(|&id| RemoteTrack { id, ..RemoteTrack::default() }).collect(), kind: None }).collect()
        };
        let kept = |all| crate::offline::Kept { doc: doc.clone(), playing: Playing::of(&doc), pieces: pieces(all), files: Vec::new() };
        let started = |all, unix| {
            let (_, pieces, at, _) = from_copy(kept(all), unix);
            let rows: Vec<i64> = pieces.iter().flat_map(|piece| &piece.tracks).map(|track| track.id).collect();
            (rows[at], rows)
        };
        let whole: &[&[i64]] = &[&[1, 2], &[3, 4, 5]];
        assert_eq!(started(whole, 0), (1, vec![1, 2, 3, 4, 5]));
        assert_eq!(started(whole, 11 * 60), (4, vec![3, 4, 5]), "as the server loads it");
        // One an older app made late, without what the clock had passed.
        assert_eq!(started(&[&[3, 4, 5]], 11 * 60).0, 4);
        assert_eq!(started(&[&[3, 4, 5]], 0).0, 3, "the first it has");
    }

    /// One new set at a time, whichever form asks and however often: a
    /// second Create while the first is on its way makes nothing.
    #[test]
    fn a_new_set_is_made_once_while_one_is_on_its_way() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CLAIMED: AtomicUsize = AtomicUsize::new(0);
        fn app() -> Element {
            use_hook(|| {
                let claims = [claim_making(), claim_making()];
                done_making();
                let again = claim_making();
                done_making();
                CLAIMED.store(usize::from(claims[0]) * 100 + usize::from(claims[1]) * 10 + usize::from(again), Ordering::SeqCst);
            });
            rsx! {}
        }
        let mut dom = VirtualDom::new(app);
        dom.rebuild_in_place();
        assert_eq!(CLAIMED.load(Ordering::SeqCst), 101, "the first, not the second, then once it is done");
    }

    /// Held by the tests that set `TZ`, one at a time.
    static ZONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The offset is read from the zone's rules for the slot's own day,
    /// summer time included, with no webview to ask.
    #[cfg(unix)]
    #[test]
    fn the_offset_is_the_zones_on_the_slots_day() {
        let _zone = ZONE.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("TZ", "Europe/Paris");
        assert_eq!(local_offset(Some("2027-01-16"), 22 * 60), Some(60));
        assert_eq!(local_offset(Some("2027-07-16"), 22 * 60), Some(120));
        assert!(matches!(local_offset(None, 22 * 60), Some(60 | 120)));
        assert!(matches!(local_offset(Some("not a day"), 22 * 60), Some(60 | 120)), "today's, then");
        std::env::set_var("TZ", "America/New_York");
        assert_eq!(local_offset(Some("2027-01-16"), 22 * 60), Some(-300));
        std::env::remove_var("TZ");
    }

    fn slot(date: Option<&str>, start: &str, end: &str) -> Slot {
        let minutes = |text: &str| {
            let (h, m) = text.split_once(':').unwrap();
            h.parse::<u16>().unwrap() * 60 + m.parse::<u16>().unwrap()
        };
        Slot { date: date.map(str::to_string), start: minutes(start), end: minutes(end), utc_offset: 0 }
    }

    #[test]
    fn as_played_saves_what_played() {
        use stelly_core::api::MixWay;
        // The new set as the server made it, from a shape.
        let made = SetDoc {
            id: 12,
            name: "Friday as played".into(),
            revision: 0,
            curve: Some(stelly_core::sets::Curve::preset(Shape::default())),
            created_at: 7,
            ..SetDoc::default()
        };
        let way = MixWay { to: 2, score: 0.8, ..MixWay::default() };
        let plan = MixPlan { tracks: vec![1, 2, 4], ways: vec![way], ..MixPlan::default() };
        let doc = as_played_doc(made, plan.clone());
        assert_eq!((doc.id, doc.name.as_str(), doc.created_at), (12, "Friday as played", 7));
        assert!(doc.slot.is_none() && doc.curve.is_none(), "no slot: a record of the night");
        assert_eq!(doc.tracks.iter().map(|row| row.id).collect::<Vec<_>>(), vec![1, 2, 4]);
        assert_eq!(doc.plan, plan);
        // The edit that writes it keeps the plan as it is.
        let mut saved = SetDoc { id: 12, ..SetDoc::default() };
        saved.apply(SetEdit::Replace { doc: Box::new(doc), whole: true }).unwrap();
        assert_eq!(saved.plan, plan);
        assert_eq!(stelly_core::sets::render_runs(&saved).iter().map(|run| run.tracks.clone()).collect::<Vec<_>>(), vec![vec![1, 2], vec![4]]);
    }

    /// A track that can't be fetched is named, with why in a few words and
    /// what to do, not the provider's whole answer; by its id while its
    /// title is not known.
    #[test]
    fn a_set_names_the_track_it_cant_fetch() {
        use stelly_core::api::{Unavailable, Unplayable};
        let set = SetSummary {
            tracks: 20,
            render: Some(0.3),
            render_failed: Some("track 2369922 is no longer available".into()),
            unplayable: Some(Unplayable { track: 2369922, why: Unavailable::Gone }),
            ..Default::default()
        };
        let named = ("Truthline, Pt. 3".to_string(), "Mappa".to_string());
        assert_eq!(failure_line(&set, Some(&named)).as_deref(), Some("can't render: «Truthline, Pt. 3» by Mappa is no longer available — swap it"));
        assert_eq!(failure_line(&set, None).as_deref(), Some("can't render: track 2369922 is no longer available — swap it"));
        let nowhere = SetSummary { unplayable: Some(Unplayable { track: 5, why: Unavailable::NoProvider }), ..set.clone() };
        let untitled = ("Song".to_string(), String::new());
        assert_eq!(failure_line(&nowhere, Some(&untitled)).as_deref(), Some("can't render: «Song» isn't on any music provider right now — swap it"));
        // Failing otherwise, a timeout say, it may fetch next time: no
        // swap asked for, from a server that still said it.
        let failed = SetSummary {
            render_failed: Some("track 5 can't be fetched".into()),
            unplayable: Some(Unplayable { track: 5, why: Unavailable::Unknown }),
            ..set.clone()
        };
        assert_eq!(failure_line(&failed, Some(&untitled)).as_deref(), Some("can't render: track 5 can't be fetched"));
        assert_eq!(failure_line(&SetSummary { tracks: 0, ..set.clone() }, None), None);
        assert_eq!(failure_line(&SetSummary { unplayable: None, render_failed: None, ..set }, None), None);
    }

    /// Live calls a set ready to start only when it is rendered whole with
    /// nothing in it that can't play; else it says what is not so.
    #[test]
    fn live_says_how_ready_a_set_is() {
        use stelly_core::api::{Unavailable, Unplayable};
        use stelly_core::sets::Slot;
        let slot = Slot { start: 23 * 60, end: 4 * 60, ..Slot::default() };
        let set = SetSummary { tracks: 20, seconds: 5.0 * 3600.0, slot: Some(slot), render: Some(1.0), ..Default::default() };
        assert_eq!(start_label(&set, None), "ready");
        assert_eq!(start_label(&SetSummary { risky: 2, ..set.clone() }, None), "ready · 2 risky");
        let partly = SetSummary { render: Some(0.25), ..set.clone() };
        assert_eq!(start_label(&partly, None), "rendered to 00:15");
        assert_eq!(start_label(&SetSummary { render: Some(0.0), ..set.clone() }, None), "waiting to render");
        assert_eq!(start_label(&SetSummary { render: None, ..set.clone() }, None), "not rendered ahead");
        assert_eq!(start_label(&SetSummary { short_by: Some(12), risky: 2, ..set.clone() }, None), "ready · 2 risky · 12 min short");
        assert_eq!(start_label(&SetSummary { over_by: Some(40), ..set.clone() }, None), "ready · 40 min over");
        assert_eq!(start_label(&SetSummary { render: None, short_by: Some(12), ..set.clone() }, None), "not rendered ahead · 12 min short");
        assert_eq!(start_label(&SetSummary { accepted: 3, ..set.clone() }, None), "ready", "fine as is is no warning");
        let gone = SetSummary {
            render_failed: Some("track 7 is no longer available".into()),
            unplayable: Some(Unplayable { track: 7, why: Unavailable::Gone }),
            ..partly.clone()
        };
        let named = ("Fascinating".to_string(), "Someone".to_string());
        assert_eq!(start_label(&gone, Some(&named)), "«Fascinating» can't play \u{2014} swap it in the set");
        assert_eq!(start_label(&SetSummary { risky: 1, ..gone.clone() }, None), "track 7 can't play \u{2014} swap it in the set · 1 risky");
        let failed = SetSummary { render_failed: Some("track 7 can't be fetched".into()), unplayable: None, ..partly };
        assert_eq!(start_label(&failed, None), "can't render");
    }

    #[test]
    fn a_set_with_a_day_that_is_on_says_tonight() {
        // Sat 12 Dec 2026, 23:30 UTC, and half past midnight on the Sunday.
        let slot = slot(Some("2026-12-12"), "23:00", "02:00");
        let at = |unix| slot_words(&slot, Some(unix));
        let saturday_2330 = 1_797_118_200;
        assert_eq!(at(saturday_2330), "Tonight 23:00–02:00");
        assert_eq!(at(saturday_2330 + 3600), "Tonight 23:00–02:00");
        assert_eq!(at(saturday_2330 - 86_400), "Sat 23:00–02:00");
    }

    #[test]
    fn starting_over_a_queue_asks_first() {
        assert!(!asks_before_starting(0));
        assert!(asks_before_starting(3));
        // And again over a night the question did not name.
        let on = |id, ended| Session { set: Some(Playing { id, ended, ..Playing::default() }), ..Session::default() };
        assert!(asks_again(&on(5, false), None) && asks_again(&on(5, false), Some(4)));
        assert!(!asks_again(&on(5, false), Some(5)) && !asks_again(&on(5, true), None) && !asks_again(&Session::default(), Some(5)));
    }

    #[cfg(unix)]
    #[test]
    fn a_slot_is_read_from_the_form() {
        let _zone = ZONE.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("TZ", "Europe/Paris");
        let slot = slot_from_form("2027-01-16", "23:00", "03:30").unwrap();
        assert_eq!(slot, Slot { date: Some("2027-01-16".into()), start: 23 * 60, end: 3 * 60 + 30, utc_offset: 60 });
        assert_eq!(slot_from_form(" ", "22:00", "02:00").unwrap().date, None);
        assert_eq!(slot_from_form("", "22:00", "22:00"), Err("start and end are the same time"));
        assert_eq!(slot_from_form("", "", "22:00"), Err("give a start and an end"));
        assert_eq!(shape_of("two peaks"), Shape::TwoPeaks);
        assert_eq!(shape_of("nonsense"), Shape::WarmUpPeakClose);
        std::env::remove_var("TZ");
    }

    /// The curve a new set starts from is the whole night's arc only for a
    /// slot of four hours or more; a shorter one, a warm-up, a peak-time or
    /// a closing slot, starts steady unless a shape is chosen. Every shape
    /// reads back from its words, a warm-up among them.
    #[test]
    fn a_short_slot_does_not_start_with_a_peak() {
        assert_eq!(first_shape("22:00", "02:00"), Shape::WarmUpPeakClose);
        assert_eq!(first_shape("21:00", "23:00"), Shape::Steady);
        assert_eq!(first_shape("23:30", "03:00"), Shape::Steady);
        assert_eq!(first_shape("", "02:00"), Shape::Steady);
        for shape in SHAPES {
            assert_eq!(shape_of(shape_words(shape)), shape);
        }
        assert!(SHAPES.contains(&Shape::WarmUp));
        assert_eq!(shape_words(Shape::WarmUp), "warm-up: low, slowly rising");
        assert_eq!(shape_words(Shape::WarmUpPeakClose), "full night: warm-up → peak → close");
    }

    #[test]
    fn a_new_set_says_why_it_cannot_be_made() {
        assert_eq!(refusal("", "22:00", "02:00"), Some("give the set a name"));
        assert_eq!(refusal("Fri", "22:00", "22:00"), Some("start and end are the same time"));
        assert_eq!(refusal("Fri", "", "02:00"), Some("give a start and an end"));
        assert_eq!(refusal("Fri", "22:00", "02:00"), None);
    }

    /// Under a set's name, its size and length, as a phone shows it.
    #[test]
    fn a_rows_size_reads_under_its_name() {
        let set = SetSummary { slot: Some(slot(None, "23:00", "02:00")), tracks: 12, seconds: 54.0 * 60.0, ..Default::default() };
        assert_eq!(size_words(&set), "12 tracks · 54 min");
        assert_eq!(size_words(&SetSummary { tracks: 1, seconds: 0.0, ..set.clone() }), "1 track");
        assert_eq!(size_words(&SetSummary { tracks: 0, seconds: 0.0, ..set.clone() }), "no tracks yet");
        assert_eq!(size_words(&SetSummary { tracks: 0, yours: 4, ..set }), "4 of yours, not built yet");
    }

    #[test]
    fn a_row_says_the_first_thing_in_the_way_of_its_night() {
        use stelly_core::api::Unplayable;
        let ready = SetSummary { slot: Some(slot(None, "23:00", "02:00")), tracks: 40, seconds: 3.0 * 3600.0, render: Some(1.0), ..Default::default() };
        let words = |set: SetSummary| line_words(&set, None);
        assert_eq!(words(ready.clone()), "ready");
        assert_eq!(words(SetSummary { risky: 2, over_by: Some(3), open_notes: 1, ..ready.clone() }), "2 risky · 3 min over");
        assert_eq!(words(SetSummary { over_by: Some(3), ..ready.clone() }), "3 min over");
        assert_eq!(words(SetSummary { short_by: Some(40), ..ready.clone() }), "40 min short");
        assert_eq!(words(SetSummary { render: Some(0.4), open_notes: 1, ..ready.clone() }), "rendering, 40%");
        assert_eq!(words(SetSummary { render: Some(0.999), ..ready.clone() }), "rendering, 99%", "never 100% before it is");
        assert_eq!(words(SetSummary { open_notes: 1, ..ready.clone() }), "1 note to look at");
        assert_eq!(words(SetSummary { open_notes: 3, ..ready.clone() }), "3 notes to look at");
        assert_eq!(words(SetSummary { render: None, ..ready.clone() }), "not rendered yet");
        assert_eq!(words(SetSummary { slot: None, render: None, ..ready.clone() }), "no slot");
        assert_eq!(words(SetSummary { tracks: 0, yours: 4, ..ready.clone() }), "4 of yours, not built yet");
        assert_eq!(words(SetSummary { tracks: 0, ..ready.clone() }), "no tracks yet");
        assert_eq!(words(SetSummary { render_failed: Some("the disk is full".into()), ..ready.clone() }), "can't be rendered");
        let gone = SetSummary { unplayable: Some(Unplayable { track: 7, why: Unavailable::Gone }), risky: 1, ..ready };
        assert_eq!(line_words(&gone, Some(&("Fascinating".into(), "Someone".into()))), "«Fascinating» can't play");
        assert_eq!(words(gone), "1 track can't play");
    }
}
