//! What would fix a place of the set, as the server finds it, see
//! `fixes.rs` there: said under the place chosen in *To check* in a sentence
//! with what it comes to, heard before it is kept, and kept as one undo step.
//! *Fix N for me* keeps the best of each place left, one after the other, and
//! says of the rest why they need the person. And a track moved to another
//! time, which leaves the others where they are.

use super::left::{to_check, ToCheck};
use super::undo::{cut_short, edit_with_undo, moved_by, Made, PrepUndo, HALFWAY};
use super::{failure, keep_undo, pressed, undo_of, OfSet, Prepping, SetStore, CHANGED_ELSEWHERE, OPEN_SET, SAVING};
use crate::api::TrackMeta;
use crate::backend::backend;
use crate::ui::mix_next::level_words;
use crate::ui::player::{clock, Player};
use crate::ui::rehearse;
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use futures_util::StreamExt;
use std::collections::{HashMap, HashSet};
use stelly_core::api::{Fix, FixAt, FixJoin, FixKind, Fixes, SetSummary, Unfixed};
use stelly_core::mixing::{level_of_score, Level};
use stelly_core::sets::{risky_transitions, starts, SetDoc, SetEdit};

/// What the server answers of a place.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Found(Fixes),
    /// The set has changed since: as it is now.
    Stale(Box<SetDoc>),
    /// A server from before fixes.
    Unknown,
}

/// The place `item` of `doc` is at, for a fix; none for what a fix is not for:
/// a time outside the slot, a render that failed of itself, the whole set.
pub fn place_of(item: &ToCheck, doc: &SetDoc) -> Option<FixAt> {
    match item {
        ToCheck::Risky { from, to } | ToCheck::Silence { from, to, .. } => Some(FixAt::Transition { from: *from, to: *to }),
        ToCheck::CantPlay(unplayable) => Some(FixAt::Track { track: unplayable.track }),
        ToCheck::CantRender { track, .. } => Some(FixAt::Track { track: *track }),
        ToCheck::Note { minute, .. } => {
            let row = super::todo::row_at(&starts(doc), f64::from(*minute) * 60.0)?;
            Some(FixAt::Track { track: doc.tracks.get(row)?.id })
        }
        ToCheck::Outside { .. } | ToCheck::RenderFailed { .. } | ToCheck::NoPlace { .. } | ToCheck::Length { .. } => None,
    }
}

/// How a place left may be fixed.
#[derive(Clone, Debug, PartialEq)]
pub enum Suggest {
    /// Not answered yet.
    Looking,
    /// One press keeps it.
    Keep(Fix),
    /// Only the person can, and why; no words from a server that knows no fixes.
    Open(String),
    /// Not known this time, and why: asked again.
    Later(String),
}

pub fn suggest_of(answer: &Answer) -> Suggest {
    match answer {
        Answer::Stale(_) => Suggest::Looking,
        Answer::Unknown => Suggest::Open(String::new()),
        Answer::Found(Fixes { fixes, costly, unfixed }) => match (fixes.first(), costly.first().and_then(|fix| fix.asked.first())) {
            (Some(best), _) => Suggest::Keep(best.clone()),
            (None, Some(asked)) => Suggest::Open(format!("The only fix takes out one asked for from {}", asked.from)),
            (None, None) if *unfixed == Some(Unfixed::Reading) => Suggest::Later(super::todo::capital(&why_words(Unfixed::Reading))),
            (None, None) => Suggest::Open(match unfixed.unwrap_or(Unfixed::Other) {
                Unfixed::Tempo { from, to, .. } => format!("{from:.0} to {to:.0} BPM: no track bridges it"),
                why => {
                    let words = why_words(why);
                    format!("{}{}", words[..1].to_uppercase(), &words[1..])
                }
            }),
        },
    }
}

/// How many places are asked about at once.
const AT_ONCE: usize = 3;

/// Asks what would fix each of `places` of the set `on` (its id and revision),
/// telling `told` of each in their order. False once the set is no longer at
/// that revision: nothing said of it holds.
pub async fn suggestions<S: SetStore>(store: &S, on: (i64, u64), places: Vec<FixAt>, mut told: impl FnMut(FixAt, Suggest)) -> bool {
    let asked = places.into_iter().map(|at| async move { (at, store.fixes(on.0, on.1, at).await) });
    let mut answers = futures_util::stream::iter(asked).buffered(AT_ONCE);
    while let Some((at, answer)) = answers.next().await {
        match answer {
            Ok(Answer::Stale(_)) => return false,
            Ok(answer) => told(at, suggest_of(&answer)),
            Err(err) => told(at, Suggest::Later(failure(&err))),
        }
    }
    true
}

/// How long what was not known is left before it is asked again.
const AGAIN: std::time::Duration = std::time::Duration::from_secs(10);

/// Asks of `places` as `suggestions` does, and again every `again` of those only
/// known `Later`, until all are; `known` is what is known so far.
async fn all_suggestions<S: SetStore>(store: &S, on: (i64, u64), places: Vec<FixAt>, again: std::time::Duration, known: impl Fn(FixAt) -> Option<Suggest>, mut told: impl FnMut(FixAt, Suggest)) -> bool {
    let left = || places.iter().copied().filter(|at| matches!(known(*at), None | Some(Suggest::Later(_)))).collect::<Vec<_>>();
    loop {
        if !suggestions(store, on, left(), &mut told).await {
            return false;
        }
        if left().is_empty() {
            return true;
        }
        tokio::time::sleep(again).await;
    }
}

/// What is known of the places of a set at a revision, kept so that a tab left
/// and opened again asks nothing twice.
#[derive(Default)]
struct Known {
    on: (i64, u64),
    of: HashMap<FixAt, Suggest>,
}

static KNOWN: GlobalSignal<Known> = Signal::global(Known::default);

/// How each of `places` of `doc` may be fixed, asked as needed, but not while
/// the set is being changed or there is no server, `busy`, and at once after.
pub(super) fn use_suggestions(doc: &SetDoc, places: Vec<FixAt>, busy: bool) -> HashMap<FixAt, Suggest> {
    let on = (doc.id, doc.revision);
    // Dropped, and so stopped, when the set changes or is left.
    use_resource(use_reactive!(|on, places, busy| async move {
        if busy {
            return;
        }
        if KNOWN.peek().on != on {
            *KNOWN.write() = Known { on, of: HashMap::new() };
        }
        let known = |at| KNOWN.peek().of.get(&at).cloned();
        if !all_suggestions(backend(), on, places, AGAIN, known, |at, suggest| _ = KNOWN.write().of.insert(at, suggest)).await {
            KNOWN.write().of.clear();
        }
    }));
    let known = KNOWN.read();
    if known.on == on { known.of.clone() } else { HashMap::new() }
}

/// The places *Fix N for me* goes through, in the order they are listed: not
/// a note's, as only who wrote it knows what is wrong there.
pub(super) fn places(doc: &SetDoc, summary: Option<&SetSummary>) -> Vec<FixAt> {
    let mut places = Vec::new();
    for item in to_check(doc, summary).iter().filter(|item| !matches!(item, ToCheck::Note { .. })) {
        if let Some(place) = place_of(item, doc).filter(|place| !places.contains(place)) {
            places.push(place);
        }
    }
    places
}

/// How good a transition a fix makes is.
fn join_level(join: &FixJoin) -> Level {
    join.score.map_or(Level::Risky, level_of_score)
}

/// "A", "A and B", "A, B and C".
fn listed(names: &[String]) -> String {
    match names.split_last() {
        None => String::new(),
        Some((one, [])) => one.clone(),
        Some((last, before)) => format!("{} and {last}", before.join(", ")),
    }
}

/// What `fix` does and what it comes to: "Swap X for Y: smooth in, ok
/// out"; `named` gives a track's title.
pub fn fix_words(fix: &Fix, named: impl Fn(i64) -> String) -> String {
    let whose = |id: i64| fix.asked.iter().find(|asked| asked.track == id).map(|asked| &asked.from);
    let mut out = listed(&fix.out.iter().map(|id| match whose(*id) {
        Some(from) => format!("{}, asked for from {from}", named(*id)),
        None => named(*id),
    }).collect::<Vec<_>>());
    if fix.out.last().is_some_and(|id| whose(*id).is_some()) {
        out.push(',');
    }
    let put = listed(&fix.put.iter().map(|put| put.track.title.clone()).collect::<Vec<_>>());
    let does = match fix.kind {
        FixKind::Swap => format!("Swap {out} for {put}"),
        FixKind::One | FixKind::Two => format!("Put {put} between"),
        FixKind::Remove => format!("Take {out} out"),
    };
    let level = |join: &FixJoin| if join.score.is_none() { "a cut" } else { level_words(join_level(join)) };
    let comes_to = match (&fix.joins[..], fix.put.len()) {
        ([], _) => return does,
        ([into, out], 1) => format!("{} in, {} out", level(into), level(out)),
        (joins, _) => joins.iter().map(level).collect::<Vec<_>>().join(", then "),
    };
    format!("{does}: {comes_to}")
}

/// Who what is put in is by and how long it is, and how much longer or shorter
/// that makes the night, from a minute on.
pub fn fix_details(fix: &Fix) -> String {
    let put = fix.put.iter().map(|put| match put.seconds {
        Some(seconds) => format!("{}, {}", put.track.artist, clock(seconds)),
        None => put.track.artist.clone(),
    });
    put.chain(longer_words(fix)).collect::<Vec<_>>().join(" · ")
}

/// How much longer or shorter `fix` makes the night, from a minute on.
pub fn longer_words(fix: &Fix) -> Option<String> {
    let minutes = (fix.longer.abs() / 60.0).round();
    (minutes >= 1.0).then(|| format!("{minutes:.0} min {}", if fix.longer > 0.0 { "longer" } else { "shorter" }))
}

/// Why nothing fixes a place, in words that go on from it.
pub fn why_words(why: Unfixed) -> String {
    match why {
        Unfixed::Yours => "the tracks here are yours or asked for, and nothing goes between them".into(),
        Unfixed::Tempo { from, to, yours } => {
            let whose = if yours { ", and a track here is yours or asked for" } else { "" };
            format!("the tempo goes from {from:.0} to {to:.0} BPM, which no track bridges{whose}")
        }
        Unfixed::Nothing => "nothing that suits this set mixes here".into(),
        Unfixed::Reading => "the library is still being read: try again in a minute".into(),
        Unfixed::Other => "nothing found".into(),
    }
}

/// How far *Fix N for me* has got in set `id`: which of how many it is at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Under {
    pub id: i64,
    pub at: usize,
    pub of: usize,
    pub stop: bool,
}

/// What *Fix N for me* came to, of set `id`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Came {
    pub id: i64,
    /// The set as it left it: once it is changed, or this undone, what is
    /// said here is no longer so.
    pub revision: u64,
    pub fixed: usize,
    /// How many places need the person, and at how many the tempo jumps.
    pub left: usize,
    pub tempo: usize,
    /// It was stopped, or could not go on, and why.
    pub ended: Option<String>,
}

impl Came {
    /// Whether most of what is left is tempo jumps, which a build goes about.
    fn mostly_tempo(&self) -> bool {
        self.tempo * 2 > self.left
    }
}

/// "Fixed 7. 2 need you."
pub fn came_words(came: &Came) -> String {
    let left = match came.left {
        0 => String::new(),
        1 => " 1 needs you.".into(),
        n => format!(" {n} need you."),
    };
    match (came.fixed, &left[..]) {
        (0, "") if came.ended.is_some() => String::new(),
        (0, "") => "Nothing to fix.".into(),
        (0, _) => format!("Nothing could be fixed by itself.{left}"),
        (n, _) => format!("Fixed {n}.{left}"),
    }
}

/// Keeps the best fix of each place left in `doc`, each its own step of `undo`,
/// telling `shown` of the set after each and `under` how far it is; ends when
/// `under` says to stop, or the set was changed elsewhere, all of them then one
/// step.
pub async fn fix_all<S: SetStore>(store: &S, undo: &mut PrepUndo, mut doc: SetDoc, summary: Option<SetSummary>, mut shown: impl FnMut(&SetDoc, &PrepUndo), mut under: impl FnMut(usize, usize) -> bool) -> (SetDoc, Came) {
    let mut came = Came { id: doc.id, ..Came::default() };
    let mut tried: HashSet<FixAt> = HashSet::new();
    let start = doc.clone();
    let mut moved: Vec<i64> = Vec::new();
    let of = places(&doc, summary.as_ref()).len();
    // What is mended is no longer listed, but for a track that can't play,
    // which the summary of before still has.
    while let Some(place) = places(&doc, summary.as_ref()).into_iter().find(|place| !tried.contains(place)) {
        tried.insert(place);
        if !under(tried.len().min(of), of) {
            came.ended = Some("Stopped.".into());
            break;
        }
        let fixes = match store.fixes(doc.id, doc.revision, place).await {
            Ok(Answer::Found(fixes)) => fixes,
            Ok(Answer::Stale(now)) => {
                undo.forget();
                cut_short(undo, &start, &doc, &now, &moved, CHANGED_ELSEWHERE);
                doc = *now;
                came.ended = Some(CHANGED_ELSEWHERE.into());
                break;
            }
            Ok(Answer::Unknown) => {
                came.ended = Some("The server is older than this app: update it to have places fixed.".into());
                break;
            }
            Err(err) => {
                came.ended = Some(failure(&err));
                break;
            }
        };
        let Some(best) = fixes.fixes.first().cloned() else {
            came.left += 1;
            came.tempo += usize::from(matches!(fixes.unfixed, Some(Unfixed::Tempo { .. })));
            continue;
        };
        let before = places(&doc, summary.as_ref()).len();
        let puts = moved_by(&best.edits);
        let (now, said) = edit_with_undo(store, undo, &doc, best.edits).await;
        if let Some(said) = &said {
            cut_short(undo, &start, &doc, &now, &moved, said);
        }
        moved.extend(puts);
        doc = now;
        shown(&doc, undo);
        if let Some(said) = said {
            came.ended = Some(said);
            break;
        }
        // A track swapped can mend the places on both its sides.
        came.fixed += before.saturating_sub(places(&doc, summary.as_ref()).len()).max(1);
    }
    came.revision = doc.revision;
    (doc, came)
}

/// The row at which `track` of `doc` plays nearest `minute`, the others as they
/// are; `None` when it is not in the set.
fn row_near(doc: &SetDoc, track: i64, minute: u32) -> Option<usize> {
    let mut others = doc.clone();
    others.apply(SetEdit::Remove { track }).ok()?;
    let wanted = f64::from(minute) * 60.0;
    let mut gaps = starts(&others);
    gaps.push(stelly_core::sets::played_seconds(&others));
    (0..gaps.len()).min_by(|&a, &b| (gaps[a] - wanted).abs().total_cmp(&(gaps[b] - wanted).abs()))
}

/// The edits that move `track` of `doc` to where it plays nearest `minute`,
/// the others as they are, asked for there as its own from now on: none when it
/// is not in the set. At the row it is at already, how it is mixed stays.
pub fn move_edits(doc: &SetDoc, track: i64, minute: u32) -> Vec<SetEdit> {
    let Some((row, at)) = doc.row_of(track).zip(row_near(doc, track, minute)) else { return Vec::new() };
    let asked = SetEdit::Move { track, to_minute: minute };
    if at != row {
        return vec![asked, SetEdit::Place { track, at, stellys: false }];
    }
    // Asked for at another time, a track loses its ways: put back.
    let way = |from: Option<usize>, to: Option<&stelly_core::sets::SetTrack>| {
        let (from, to) = (doc.tracks.get(from?)?.id, to?.id);
        let way = doc.plan.ways.iter().find(|way| way.to == to)?.clone();
        Some(SetEdit::Way { from, to, way })
    };
    std::iter::once(asked).chain(way(row.checked_sub(1), doc.tracks.get(row))).chain(way(Some(row), doc.tracks.get(row + 1))).collect()
}

/// A move under way.
struct Moving {
    made: Made,
    /// The risky places that are none of the move's, or were tried.
    left: HashSet<(i64, i64)>,
}

impl Moving {
    /// Mends the risky places the move made, those beside `track` when `beside`,
    /// else the others.
    async fn mends<S: SetStore>(&mut self, store: &S, track: i64, beside: bool) {
        while self.made.said.is_none() {
            let new = |pair: &(i64, i64)| !self.left.contains(pair) && (pair.0 == track || pair.1 == track) == beside;
            let Some((from, to)) = risky_transitions(&self.made.now).into_iter().find(new) else { return };
            self.left.insert((from, to));
            // Whatever comes of it, the track is moved.
            let fixes = match store.fixes(self.made.now.id, self.made.now.revision, FixAt::Transition { from, to }).await {
                Ok(Answer::Found(fixes)) => fixes,
                Ok(Answer::Stale(now)) => return self.made.changed_elsewhere(*now),
                _ => return,
            };
            // Nothing is taken out for a move.
            if let Some(fix) = fixes.fixes.into_iter().find(|fix| fix.kind != FixKind::Remove) {
                self.made.makes(store, fix.edits).await;
            }
        }
    }
}

/// How often a track is moved on when mending made the night before it longer
/// or shorter.
const MOVED_ON: usize = 3;

/// Moves `track` of `doc` to about `minute` as one step of `undo`: Stelly's
/// picks stay, and only where it left and where it lands are planned again,
/// mended by a fix where they would be risky and were not. What is mended may
/// be longer or shorter than it was, so where it left comes first, and where it
/// goes is then looked for again.
pub async fn move_to<S: SetStore>(store: &S, undo: &mut PrepUndo, doc: &SetDoc, track: i64, minute: u32) -> (SetDoc, Option<String>) {
    let mut moving = Moving { made: Made::from(doc), left: risky_transitions(doc).into_iter().collect() };
    moving.made.makes(store, move_edits(doc, track, minute)).await;
    for _ in 0..MOVED_ON {
        if moving.made.said.is_some() || !moving.made.any(doc) {
            break;
        }
        moving.mends(store, track, false).await;
        if let Some(at) = row_near(&moving.made.now, track, minute).filter(|_| moving.made.said.is_none()) {
            if moving.made.now.row_of(track) != Some(at) {
                moving.made.makes(store, vec![SetEdit::Place { track, at, stellys: false }]).await;
                // The gap it was in for a moment is as it was, or to mend.
                moving.mends(store, track, false).await;
            }
        }
        moving.mends(store, track, true).await;
        if row_near(&moving.made.now, track, minute) == moving.made.now.row_of(track) {
            break;
        }
    }
    moving.made.kept(undo, doc, &[track], "The move")
}

impl Prepping {
    /// See `move_to`; what it changed is said as a build's is.
    pub fn move_to(self, track: i64, minute: u32) {
        let Some(of) = self.shown() else { return };
        spawn_forever(self.moved(backend(), of, track, minute));
    }

    pub(super) async fn moved<S: SetStore>(mut self, store: &S, of: OfSet, track: i64, minute: u32) {
        let _saving = SAVING.lock().await;
        let Some(doc) = self.at_its_turn(store, &of).await else { return };
        let mut undo = undo_of(doc.id);
        self.moving.set(true);
        let (now, said) = move_to(store, &mut undo, &doc, track, minute).await;
        keep_undo(doc.id, undo);
        if said.is_none() {
            self.built.set(Some(super::running::Built { id: now.id, revision: now.revision, changed: super::running::what_changed(&doc, &now) }));
        }
        self.settle(now, said);
        self.moving.set(false);
    }

    /// See `fix_all`. Edits made meanwhile wait for it.
    pub fn fix_all(self) {
        let Some(of) = self.shown() else { return };
        spawn_forever(self.fixed_all(backend(), of));
    }

    pub(super) async fn fixed_all<S: SetStore>(mut self, store: &S, of: OfSet) {
        let _saving = SAVING.lock().await;
        let id = of.id;
        // It stops once its set is left, so it does not start there either.
        if *OPEN_SET.peek() != Some(id) {
            return self.tell(&of, "Nothing was fixed, as the set was closed.");
        }
        let Some(doc) = self.at_its_turn(store, &of).await else { return };
        let (mut fixing, mut came) = (self.fixing, self.came);
        came.set(None);
        fixing.set(Some(Under { id, at: 1, of: 1, stop: false }));
        // The same as its button counted by.
        let summary = self.last_summary(&doc);
        let mut undo = undo_of(id);
        let shown = |doc: &SetDoc, undo: &PrepUndo| {
            keep_undo(id, undo.clone());
            self.settle(doc.clone(), None);
        };
        let under = |at: usize, of: usize| {
            let stopped = fixing.peek().is_some_and(|under| under.stop) || *OPEN_SET.peek() != Some(id);
            fixing.set(Some(Under { id, at, of, stop: stopped }));
            !stopped
        };
        let (now, ended) = fix_all(store, &mut undo, doc, summary, shown, under).await;
        keep_undo(id, undo);
        fixing.set(None);
        let said = ended.ended.clone().filter(|said| said == CHANGED_ELSEWHERE || said.contains(HALFWAY));
        if *OPEN_SET.peek() == Some(id) {
            self.settle(now, said);
        } else {
            self.settle(now, None);
            if said.is_some() {
                self.tell(&of, "Fixing it stopped: the set was changed on another device.");
            }
        }
        came.set(Some(ended));
    }
}

impl Prepping {
    /// What *Fix N for me* came to, while `doc` is as it left it.
    pub(super) fn came_of(self, doc: &SetDoc) -> Option<Came> {
        (self.came)().filter(|came| (came.id, came.revision) == (doc.id, doc.revision))
    }
}

/// *Fix N for me*, `keeps` being how many places have a fix one press keeps; how
/// far it is and *Stop* while it runs.
#[component]
pub(super) fn FixButton(id: i64, keeps: usize, off: bool) -> Element {
    let prepping = use_context::<Prepping>();
    let mut fixing = prepping.fixing;
    rsx! {
        if let Some(under) = fixing().filter(|under| under.id == id) {
            span { class: "muted fix-under", role: "status", "Fixing {under.at} of {under.of}…" }
            button {
                disabled: under.stop,
                onclick: move |_| fixing.set(Some(Under { stop: true, ..under })),
                if under.stop { "Stopping…" } else { "Stop" }
            }
        } else if keeps > 0 {
            button { class: "primary", disabled: off, onclick: move |_| prepping.fix_all(), "Fix {keeps} for me" }
        }
    }
}

/// What *Fix N for me* came to, until the set changes.
#[component]
pub(super) fn FixCame(doc: SetDoc, off: bool) -> Element {
    let prepping = use_context::<Prepping>();
    let mut came = prepping.came;
    let Some(ended) = prepping.came_of(&doc) else { return rsx! {} };
    rsx! {
        div { class: "fix-came", role: "status",
            div { class: "fix-came-head",
                p { "{came_words(&ended)}" if let Some(why) = &ended.ended { " {why}" } }
                button { class: "icon-btn", "aria-label": "Close", onclick: move |_| came.set(None), {crate::ui::icons::close()} }
            }
            if ended.mostly_tempo() && super::draftable(&doc) {
                p { class: "muted", "Most are tempo jumps. A rebuild can take these out." }
                button { disabled: off, onclick: move |_| prepping.draft(), "Rebuild" }
            }
        }
    }
}

/// What is said with no fix to show of `was`: nothing of a note, which asked for
/// none.
fn said_of(was: Option<&ToCheck>, words: String) -> Option<String> {
    (!matches!(was, Some(ToCheck::Note { .. }))).then_some(words)
}

/// The best fix of `place` of `doc`, to hear and to keep, with the others when
/// `more`; or why there is none. Nothing against a server that knows none. Kept,
/// it goes on from `was`, the thing left to do and where it was listed.
#[component]
pub(super) fn Suggested(place: FixAt, doc: SetDoc, titles: HashMap<i64, TrackMeta>, off: bool, more: bool, was: Option<(ToCheck, usize)>) -> Element {
    let (id, revision) = (doc.id, doc.revision);
    let found = use_resource(use_reactive!(|(id, revision, place)| async move { SetStore::fixes(backend(), id, revision, place).await.map_err(|err| crate::ui::generate::failure(&err)) }));
    // Read first, or it is not drawn again once it is in.
    let answer = found.read().clone().filter(|_| found.finished());
    let item = was.as_ref().map(|(item, _)| item);
    let said = |words: String| rsx! { if let Some(words) = said_of(item, words) { p { class: "muted fix-said", role: "status", "{words}" } } };
    let fixes = match answer {
        None => return said("Looking for a fix…".into()),
        Some(Ok(Answer::Found(fixes))) => fixes,
        Some(Err(why)) => return said(why),
        // Changed meanwhile, it is read again; an older server has none.
        _ => return rsx! {},
    };
    let mut fixes_left = fixes.fixes.into_iter().chain(fixes.costly);
    let Some(best) = fixes_left.next() else {
        let why = why_words(fixes.unfixed.unwrap_or(Unfixed::Other));
        return said(format!("No fix: {why}."));
    };
    let others: Vec<Fix> = fixes_left.collect();
    rsx! {
        div { class: "fixes",
            Suggestion { fix: best, doc: doc.clone(), titles: titles.clone(), first: true, off, was: was.clone() }
            if more {
                for fix in others {
                    Suggestion { fix, doc: doc.clone(), titles: titles.clone(), first: false, off, was: was.clone() }
                }
            }
        }
    }
}

#[component]
fn Suggestion(fix: Fix, doc: SetDoc, titles: HashMap<i64, TrackMeta>, first: bool, off: bool, was: Option<(ToCheck, usize)>) -> Element {
    let prepping = use_context::<Prepping>();
    let player = use_context::<Player>();
    let named = |id: i64| titles.get(&id).map(|meta| meta.title.clone()).unwrap_or_else(|| format!("track {id}"));
    let details = fix_details(&fix);
    let edits = fix.edits.clone();
    let on = doc.clone();
    rsx! {
        div { class: "fix",
            p { class: "fix-words", "{fix_words(&fix, named)}" }
            if !details.is_empty() { p { class: "muted fix-details", "{details}" } }
            div { class: "fix-does",
                button {
                    class: if first { "primary" } else { "" },
                    disabled: off,
                    onclick: move |_| {
                        let was = was.clone();
                        pressed(|| prepping.edits_on(&on, edits.clone(), move |now| if let Some((was, at)) = &was { super::place_sheet::go_on(prepping, now, was, *at) }));
                    },
                    "Keep it"
                }
                if !fix.joins.is_empty() && *player.rehearses.read() {
                    rehearse::HearFix { fix: fix.clone(), doc: doc.clone() }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{in_app, set, Fake};
    use super::super::undo::undo_last;
    use super::*;
    use stelly_core::api::{AskedOut, FixTrack, MixWay};
    use stelly_core::sets::{CrateEntry, SetTrack};

    fn meta(id: i64, title: &str) -> TrackMeta {
        TrackMeta { track_id: id, title: title.into(), artist: "Someone".into(), ..TrackMeta::default() }
    }

    /// A night of six tracks of four minutes, each mixed into the next.
    fn night() -> SetDoc {
        let mut doc = SetDoc { tracks: (1..=6).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect(), lengths: vec![Some(240.0); 6], ..set() };
        for id in 2..=6 {
            doc.set_way(way(id, 0.6));
        }
        doc
    }

    fn way(to: i64, score: f64) -> MixWay {
        MixWay { to, score, ratio: 1.0, out_at: (200.0, 220.0), into_at: (0.0, 20.0), ..MixWay::default() }
    }

    /// `put` in the place of `out`, mixed in from `from` and out into `to`.
    fn swap(out: i64, put: i64, from: i64, to: i64, at: usize) -> Fix {
        let edits = vec![
            SetEdit::Remove { track: out },
            SetEdit::Place { track: put, at, stellys: true },
            SetEdit::Way { from, to: put, way: way(put, 0.6) },
            SetEdit::Way { from: put, to, way: way(to, 0.4) },
        ];
        let joins = vec![FixJoin { from, to: put, score: Some(0.6) }, FixJoin { from: put, to, score: Some(0.4) }];
        Fix { asked: vec![], kind: FixKind::Swap, out: vec![out], put: vec![FixTrack { track: meta(put, "New"), seconds: Some(252.0) }], joins, longer: 12.0, edits }
    }

    #[test]
    fn a_fix_says_what_it_does_and_what_it_comes_to() {
        let named = |id: i64| id.to_string();
        let fix = swap(3, 9, 2, 4, 2);
        assert_eq!(fix_words(&fix, named), "Swap 3 for New: smooth in, ok out");
        assert_eq!(fix_details(&fix), "Someone, 4:12");
        // Whose it is that goes, when it was asked for.
        let asked = Fix { asked: vec![AskedOut { track: 3, from: "Gesaffelstein".into() }], ..fix.clone() };
        assert_eq!(fix_words(&asked, named), "Swap 3, asked for from Gesaffelstein, for New: smooth in, ok out");
        assert_eq!(fix_words(&Fix { out: vec![2, 3], ..asked.clone() }, named), "Swap 2 and 3, asked for from Gesaffelstein, for New: smooth in, ok out");
        assert_eq!(fix_words(&Fix { kind: FixKind::Remove, put: vec![], joins: vec![], ..asked }, named), "Take 3, asked for from Gesaffelstein, out");
        let gone = Fix { asked: vec![], kind: FixKind::Remove, out: vec![3, 4], put: vec![], joins: vec![FixJoin { from: 2, to: 5, score: Some(0.4) }], longer: -400.0, edits: vec![] };
        assert_eq!((fix_words(&gone, named), fix_details(&gone)), ("Take 3 and 4 out: ok".into(), "7 min shorter".into()));
        let two = Fix { kind: FixKind::Two, put: vec![fix.put[0].clone(), fix.put[0].clone()], out: vec![], joins: [Some(0.6), Some(0.4), None].map(|score| FixJoin { from: 1, to: 2, score }).to_vec(), ..gone };
        assert_eq!(fix_words(&two, named), "Put New and New between: smooth, then ok, then a cut");
        assert_eq!(why_words(Unfixed::Tempo { from: 124.4, to: 97.0, yours: true }), "the tempo goes from 124 to 97 BPM, which no track bridges, and a track here is yours or asked for");
    }

    #[tokio::test]
    async fn fixing_all_keeps_the_best_of_each_and_says_who_the_rest_need() {
        let mut doc = night();
        doc.plan.ways.retain(|way| way.to != 3 && way.to != 6);
        let store = Fake::new(doc.clone());
        store.fixes.borrow_mut().insert(FixAt::Transition { from: 2, to: 3 }, Fixes { fixes: vec![swap(3, 9, 2, 4, 2)], unfixed: None, ..Fixes::default() });
        store.fixes.borrow_mut().insert(FixAt::Transition { from: 5, to: 6 }, Fixes { unfixed: Some(Unfixed::Yours), ..Fixes::default() });
        let mut undo = PrepUndo::default();
        let mut heard = Vec::new();
        let (now, came) = fix_all(&store, &mut undo, doc.clone(), None, |_, _| {}, |at, of| { heard.push((at, of)); true }).await;
        assert_eq!(heard, [(1, 2), (2, 2)]);
        assert_eq!(now.tracks.iter().map(|row| row.id).collect::<Vec<_>>(), [1, 2, 9, 4, 5, 6]);
        assert_eq!((came.fixed, came.left, came_words(&came).as_str()), (1, 1, "Fixed 1. 1 needs you."));
        assert_eq!(undo.len(), 1, "a step each");
        // One that takes out what was asked for is the person's to choose.
        let costly = Fix { asked: vec![AskedOut { track: 3, from: "Mirage".into() }], ..swap(3, 9, 2, 4, 2) };
        store.fixes.borrow_mut().insert(FixAt::Transition { from: 2, to: 3 }, Fixes { costly: vec![costly], unfixed: Some(Unfixed::Tempo { from: 124.0, to: 97.0, yours: false }), ..Fixes::default() });
        *store.doc.borrow_mut() = doc.clone();
        let (now, came) = fix_all(&store, &mut PrepUndo::default(), doc.clone(), None, |_, _| {}, |_, _| true).await;
        assert_eq!((now.tracks.len(), now.row_of(3), came.fixed), (6, Some(2), 0));
        assert!((came.left, came.tempo) == (2, 1) && !came.mostly_tempo(), "one of two");
        assert!(Came { left: 1, ..came }.mostly_tempo() && !Came::default().mostly_tempo());
        // Stopped, it stays where it is.
        let store = Fake::new(doc.clone());
        let (now, came) = fix_all(&store, &mut PrepUndo::default(), doc.clone(), None, |_, _| {}, |_, _| false).await;
        assert_eq!((now, came.fixed, came.ended.as_deref()), (doc, 0, Some("Stopped.")));
    }

    #[test]
    fn a_place_says_how_it_may_be_fixed() {
        let found = |fixes: Fixes| suggest_of(&Answer::Found(fixes));
        let fix = swap(3, 9, 2, 4, 2);
        let costly = Fix { asked: vec![AskedOut { track: 3, from: "Mirage".into() }], ..fix.clone() };
        assert_eq!(found(Fixes { fixes: vec![fix.clone()], costly: vec![costly.clone()], ..Fixes::default() }), Suggest::Keep(fix));
        assert_eq!(found(Fixes { costly: vec![costly], unfixed: Some(Unfixed::Nothing), ..Fixes::default() }), Suggest::Open("The only fix takes out one asked for from Mirage".into()));
        assert_eq!(found(Fixes { unfixed: Some(Unfixed::Tempo { from: 160.2, to: 146.0, yours: false }), ..Fixes::default() }), Suggest::Open("160 to 146 BPM: no track bridges it".into()));
        assert_eq!(found(Fixes { unfixed: Some(Unfixed::Nothing), ..Fixes::default() }), Suggest::Open("Nothing that suits this set mixes here".into()));
        assert_eq!(suggest_of(&Answer::Unknown), Suggest::Open(String::new()));
        assert_eq!(suggest_of(&Answer::Stale(Box::new(set()))), Suggest::Looking);
    }

    /// Sixty places are asked about in order and three at a time; the set
    /// changed meanwhile, the rest are not asked about.
    #[tokio::test]
    async fn places_are_asked_about_three_at_a_time() {
        let store = Fake::new(night());
        let places: Vec<FixAt> = (1..=60).map(|track| FixAt::Track { track }).collect();
        let mut told = Vec::new();
        assert!(suggestions(&store, (3, 5), places.clone(), |at, _| told.push(at)).await);
        assert_eq!((told, store.most_at_once.get()), (places.clone(), 3));
        let store = Fake::new(night());
        let asked = std::cell::Cell::new(0);
        let kept = suggestions(&store, (3, 5), places, |_, _| {
            asked.set(asked.get() + 1);
            if asked.get() == 10 {
                store.doc.borrow_mut().revision += 1;
            }
        });
        assert!(!kept.await);
        assert_eq!(asked.get(), 10);
        assert!(store.asked.borrow().len() <= 10 + AT_ONCE, "none after the ones under way");
    }

    /// Kept twice, or on two lines that share a track, a fix is made once.
    #[tokio::test]
    async fn a_fix_pressed_twice_is_kept_once() {
        in_app(async {
            let doc = night();
            let store = Fake::new(doc.clone());
            let mut prepping = Prepping::of_app();
            *OPEN_SET.write() = Some(3);
            prepping.doc.set(Some(doc.clone()));
            let keep = |fix: Fix| prepping.saved(&store, OfSet::of(&doc), prepping.worked_out_on(&doc, fix.edits), |_| {});
            futures_util::future::join(keep(swap(3, 9, 2, 4, 2)), keep(swap(3, 9, 2, 4, 2))).await;
            let order = || store.doc.borrow().tracks.iter().map(|row| row.id).collect::<Vec<_>>();
            assert_eq!((order(), store.edits.borrow().len()), (vec![1, 2, 9, 4, 5, 6], 4));
            assert_eq!(*prepping.said.peek(), None, "it is there already");
            // The next line's takes out the same track.
            keep(swap(3, 8, 2, 4, 2)).await;
            assert_eq!((order(), store.edits.borrow().len()), (vec![1, 2, 9, 4, 5, 6], 4));
            assert_eq!(prepping.said.peek().as_deref(), Some("The set has changed since. Look again and choose."));
        })
        .await;
    }

    #[tokio::test]
    async fn a_track_moved_leaves_every_other_where_it_is() {
        let doc = night();
        let store = Fake::new(doc.clone());
        // Where it left mixes with nothing, and is mended.
        store.fixes.borrow_mut().insert(FixAt::Transition { from: 1, to: 3 }, Fixes { fixes: vec![swap(3, 9, 1, 4, 1)], unfixed: None, ..Fixes::default() });
        let mut undo = PrepUndo::default();
        let (now, said) = move_to(&store, &mut undo, &doc, 2, 15).await;
        assert_eq!(said, None);
        let order: Vec<i64> = now.tracks.iter().map(|row| row.id).collect();
        assert_eq!(order, [1, 9, 4, 5, 2, 6]);
        assert!(now.is_mine(2) && !now.is_mine(9));
        assert_eq!(undo.len(), 1, "one step, mending and all");
        assert!(!store.asked.borrow().iter().any(|asked| asked.starts_with("draft")), "and nothing is built again");
        // At the row it is at, how it is mixed stays.
        let store = Fake::new(doc.clone());
        let (now, _) = move_to(&store, &mut PrepUndo::default(), &doc, 3, 7).await;
        assert_eq!((now.plan.ways.len(), now.tracks[2].asked_at), (5, Some(7)));
    }

    /// Cut short by an edit from elsewhere, a move says it stopped halfway, and
    /// Undo takes back all of it and nothing of the other's.
    #[tokio::test]
    async fn a_move_cut_short_from_elsewhere_can_be_undone() {
        let mut doc = night();
        doc.crate_tracks = vec![CrateEntry { track: 2, anchor: None }];
        let others = [SetEdit::Rename { name: "Late".into() }, SetEdit::Remove { track: 6 }, SetEdit::Place { track: 8, at: 0, stellys: false }];
        // Its time asked for, then moved, then each edit of the mending.
        for (after, other) in (1..=5).flat_map(|after| others.iter().map(move |other| (after, other.clone()))) {
            let store = Fake::new(doc.clone());
            store.fixes.borrow_mut().insert(FixAt::Transition { from: 1, to: 3 }, Fixes { fixes: vec![swap(3, 9, 1, 4, 1)], unfixed: None, ..Fixes::default() });
            *store.elsewhere.borrow_mut() = Some((after, other.clone()));
            let mut undo = PrepUndo::default();
            let (now, said) = move_to(&store, &mut undo, &doc, 2, 15).await;
            assert!(said.as_deref().is_some_and(|said| said.contains("stopped halfway")), "{after} {other:?}: {said:?}");
            let (back, said) = undo_last(&store, &mut undo, &now).await.expect("a step to undo");
            assert_eq!(said, None);
            let mut wanted = doc.clone();
            wanted.apply(other).unwrap();
            wanted.revision = back.revision;
            assert_eq!(back, wanted, "after {after}");
        }
    }

    /// A request that failed, or a library still being read, is asked about
    /// again, but not what is known, nor in a tight loop.
    #[tokio::test]
    async fn what_was_not_known_is_asked_again() {
        let place = |from| FixAt::Transition { from, to: from + 1 };
        let store = Fake::new(set());
        store.failing.set(1);
        store.fixes.borrow_mut().insert(place(2), Fixes { unfixed: Some(Unfixed::Reading), ..Fixes::default() });
        let known = std::cell::RefCell::new(HashMap::new());
        let again = std::time::Duration::from_millis(60);
        let asks = all_suggestions(&store, (3, 5), vec![place(1), place(2), place(3)], again, |at| known.borrow().get(&at).cloned(), |at, suggest| _ = known.borrow_mut().insert(at, suggest));
        let meanwhile = async {
            tokio::time::sleep(again / 2).await;
            assert_eq!(store.asked.borrow().len(), 3, "not at once");
            store.fixes.borrow_mut().remove(&place(2));
        };
        let (whole, ()) = futures_util::future::join(asks, meanwhile).await;
        assert!(whole);
        let of = |from| store.asked.borrow().iter().filter(|asked| **asked == format!("fixes of {:?}", place(from))).count();
        assert_eq!((of(1), of(2), of(3)), (2, 2, 1));
        assert!(known.borrow().values().all(|suggest| *suggest == Suggest::Open("Nothing found".into())));
    }

    /// Pressed right after an edit, whose summary is not in yet, *Fix N for me*
    /// goes through the N it counted, a track that can't play among them.
    #[tokio::test]
    async fn fixing_all_does_what_it_counted() {
        in_app(async {
            let mut doc = night();
            doc.plan.ways.retain(|way| way.to != 6);
            let store = Fake::new(doc.clone());
            let mut prepping = Prepping::of_app();
            *OPEN_SET.write() = Some(3);
            let gone = stelly_core::api::Unplayable { track: 2, why: stelly_core::api::Unavailable::Gone };
            prepping.summary.set(Some((doc.revision - 1, SetSummary { id: 3, unplayables: vec![gone], ..SetSummary::default() })));
            prepping.doc.set(Some(doc.clone()));
            let counted = places(&doc, prepping.last_summary(&doc).as_ref());
            prepping.fixed_all(&store, OfSet::of(&doc)).await;
            let asked: Vec<String> = counted.iter().map(|at| format!("fixes of {at:?}")).collect();
            assert_eq!(asked.len(), 2);
            assert_eq!(*store.asked.borrow(), asked);
        })
        .await;
    }

    /// Cut short by an edit from elsewhere, before a fix or in the middle of one,
    /// Undo takes back all the fixes made and nothing of the other's.
    #[tokio::test]
    async fn fixing_all_cut_short_from_elsewhere_can_be_undone() {
        let mut doc = night();
        doc.plan.ways.retain(|way| way.to != 3 && way.to != 6);
        let fixes = || HashMap::from([
            (FixAt::Transition { from: 2, to: 3 }, Fixes { fixes: vec![swap(3, 9, 2, 4, 2)], ..Fixes::default() }),
            (FixAt::Transition { from: 5, to: 6 }, Fixes { fixes: vec![swap(5, 10, 4, 6, 4)], ..Fixes::default() }),
        ]);
        for after in 4..8 {
            let store = Fake::new(doc.clone());
            *store.fixes.borrow_mut() = fixes();
            let other = SetEdit::Rename { name: "Late".into() };
            *store.elsewhere.borrow_mut() = Some((after, other.clone()));
            let mut undo = PrepUndo::default();
            let (now, came) = fix_all(&store, &mut undo, doc.clone(), None, |_, _| {}, |_, _| true).await;
            assert!(came.ended.is_some() && came.fixed == 1, "{after}: {came:?}");
            assert_eq!((undo.len(), now.name.as_str()), (1, "Late"));
            let (back, _) = undo_last(&store, &mut undo, &now).await.expect("a step to undo");
            let mut wanted = doc.clone();
            wanted.apply(other).unwrap();
            wanted.revision = back.revision;
            assert_eq!(back, wanted, "after {after}");
        }
        // Nothing made yet, there is nothing to take back.
        let store = Fake::new(SetDoc { revision: 9, ..doc.clone() });
        let mut undo = PrepUndo::default();
        fix_all(&store, &mut undo, doc, None, |_, _| {}, |_, _| true).await;
        assert!(undo.is_empty());
    }

    #[tokio::test]
    async fn a_track_moved_plays_about_when_asked_though_the_night_got_shorter() {
        let mut doc = SetDoc { tracks: (1..=12).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect(), lengths: vec![Some(240.0); 12], ..set() };
        for id in 2..=12 {
            doc.set_way(way(id, 0.6));
        }
        let store = Fake::new(doc.clone());
        // What takes the place of a track there is out of again after ten seconds.
        let mut short = swap(3, 90, 1, 4, 1);
        let Some(SetEdit::Way { way, .. }) = short.edits.last_mut() else { panic!() };
        (way.out_at, way.into_at) = ((10.0, 12.0), (0.0, 2.0));
        store.fixes.borrow_mut().insert(FixAt::Transition { from: 1, to: 3 }, Fixes { fixes: vec![short], unfixed: None, ..Fixes::default() });
        let (now, said) = move_to(&store, &mut PrepUndo::default(), &doc, 2, 25).await;
        assert_eq!(said, None);
        let plays = starts(&now)[now.row_of(2).unwrap()] / 60.0;
        assert!((plays - 25.0).abs() <= 2.0, "plays {plays}");
    }

    #[test]
    fn a_note_with_no_fix_says_nothing_of_it() {
        let none = || "No fix: nothing found.".to_string();
        assert_eq!(said_of(Some(&ToCheck::Note { id: 1, minute: 5, text: None }), none()), None);
        assert_eq!(said_of(Some(&ToCheck::Risky { from: 1, to: 2 }), none()), Some(none()));
        assert_eq!(said_of(None, none()), Some(none()));
    }

    #[test]
    fn a_note_is_fixed_by_hand_and_a_time_outside_is_no_place() {
        let mut doc = night();
        doc.notes = vec![stelly_core::sets::Note { id: 1, minute: 5, ..Default::default() }];
        doc.crate_tracks = vec![CrateEntry { track: 2, anchor: None }];
        assert_eq!(places(&doc, None), []);
        assert_eq!(place_of(&ToCheck::Note { id: 1, minute: 5, text: None }, &doc), Some(FixAt::Track { track: 2 }));
        assert_eq!(place_of(&ToCheck::Outside { track: 2, minute: 900 }, &doc), None);
    }
}
