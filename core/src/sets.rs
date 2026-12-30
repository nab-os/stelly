//! A set as a document: when and how long it is played (its slot), the
//! energy it should follow (its curve), the crate it is drafted from with
//! the tracks pinned to a time of night, the tracks it ended up with and
//! the transitions between them, and the edits that change any of it. The
//! server stores and drafts these; the apps show and edit them.

use serde::{Deserialize, Serialize};

use crate::api::{MixPlan, MixWay};
use crate::mixing::{self, CutWhy, Level, UNKNOWN_LENGTH};

const DAY_MINUTES: u32 = 24 * 60;
/// Minutes past a slot's end an anchor may still be asked for: a track
/// that starts as the slot ends.
const ANCHOR_SLACK: u32 = 5;
/// Why an anchor is refused when it is past the slot.
pub const OUTSIDE_THE_SLOT: &str = "that time is outside the slot";

/// The part of a night a set is played in. Times are minutes after local
/// midnight on `date`, so an `end` at or before `start` is the next day.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slot {
    /// The day the slot starts, `YYYY-MM-DD`; absent for a set with no day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub start: u16,
    pub end: u16,
    /// Local time minus UTC, in minutes, where the set is played.
    pub utc_offset: i32,
}

impl Slot {
    /// Minutes the slot lasts; an `end` at or before the `start` is the
    /// next day's, and equal times are a whole day.
    pub fn length(&self) -> u32 {
        let (start, end) = (u32::from(self.start), u32::from(self.end));
        if end > start {
            end - start
        } else {
            end + DAY_MINUTES - start
        }
    }

    /// When the slot starts, unix seconds, in its own offset; `None`
    /// without a day.
    pub fn starts_at(&self) -> Option<i64> {
        Some(days_of(self.date.as_deref()?)? * 86_400 + i64::from(self.start) * 60 - i64::from(self.utc_offset) * 60)
    }

    /// When the slot ends, unix seconds; `None` without a day.
    pub fn ends_at(&self) -> Option<i64> {
        Some(self.starts_at()? + i64::from(self.length()) * 60)
    }

    /// Minutes into the slot at the unix time `unix` (seconds), or `None`
    /// before it starts, after it ends, or when the slot has no valid day
    /// to count from.
    pub fn minute_at(&self, unix: i64) -> Option<u32> {
        let days = days_of(self.date.as_deref()?)?;
        self.minute_from(days, unix)
    }

    /// Minutes into the slot at `unix` for a slot starting on day `days`.
    fn minute_from(&self, days: i64, unix: i64) -> Option<u32> {
        let start = days * 86_400 + i64::from(self.start) * 60 - i64::from(self.utc_offset) * 60;
        let minute = (unix - start).div_euclid(60);
        (minute >= 0 && minute < i64::from(self.length())).then_some(minute as u32)
    }

    /// Where `unix` is in the slot when the slot may have no day: with one
    /// it is `minute_at`; without, the slot is taken to start on the local
    /// day of `unix` or the one before, whichever holds it. So a slot of
    /// 23:00 to 02:00 is at minute 90 at 00:30, and `None` at 22:00.
    pub fn minute_now(&self, unix: i64) -> Option<u32> {
        if self.date.is_some() {
            return self.minute_at(unix);
        }
        let today = (unix + i64::from(self.utc_offset) * 60).div_euclid(86_400);
        [today - 1, today].into_iter().find_map(|days| self.minute_from(days, unix))
    }

    /// How far into the slot `unix` is, 0..1: 0 before it starts, 1 after
    /// it ends. A slot without a day is the night's nearest `unix`, last
    /// night's or tonight's, so a set running on past 02:00 is at its end
    /// and one started at 22:00 at its start. `None` when the day can't be
    /// read.
    pub fn fraction_at(&self, unix: i64) -> Option<f32> {
        let starts_of = |days: i64| days * 86_400 + i64::from(self.start) * 60 - i64::from(self.utc_offset) * 60;
        let length = i64::from(self.length()) * 60;
        let start = match self.date.as_deref() {
            Some(date) => starts_of(days_of(date)?),
            None => {
                let today = (unix + i64::from(self.utc_offset) * 60).div_euclid(86_400);
                let away = |start: i64| (start - unix).max(unix - start - length).max(0);
                [today - 1, today].into_iter().map(starts_of).min_by_key(|&start| away(start))?
            }
        };
        Some(((unix - start) as f32 / length as f32).clamp(0.0, 1.0))
    }
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date, `None` when it is not one.
pub fn days_of(date: &str) -> Option<i64> {
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted = (month + 9) % 12;
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

/// The shape of the night's energy a curve starts from. The default, what
/// an app that sends none asks for, is the whole night's arc.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shape {
    /// The whole night: a warm-up, a peak past the middle, a close.
    #[default]
    WarmUpPeakClose,
    Steady,
    BuildAllNight,
    TwoPeaks,
    /// A warm-up slot: low, rising slowly, never peaking.
    WarmUp,
    /// A peak-time slot: high all through.
    PeakTime,
    /// A closing slot: winding down.
    Closing,
}

impl Shape {
    /// Every shape.
    pub const ALL: [Shape; 7] =
        [Shape::WarmUpPeakClose, Shape::Steady, Shape::BuildAllNight, Shape::TwoPeaks, Shape::WarmUp, Shape::PeakTime, Shape::Closing];
}

/// How many handles a curve has, at least and at most.
pub const CURVE_POINTS: std::ops::RangeInclusive<usize> = 3..=7;
/// The least the neighbouring handles of a curve are apart, of the slot.
const POINT_GAP: f32 = 0.01;

/// The energy a set follows over its slot: handles at a place in the slot
/// (0..1) and an energy (0..1), joined by a smooth line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Curve {
    pub points: Vec<(f32, f32)>,
}

impl Curve {
    /// The curve of a shape: three to seven handles.
    pub fn preset(shape: Shape) -> Curve {
        let points: &[(f32, f32)] = match shape {
            Shape::WarmUpPeakClose => &[(0.0, 0.3), (0.2, 0.45), (0.55, 0.9), (0.8, 0.75), (1.0, 0.35)],
            Shape::Steady => &[(0.0, 0.6), (0.5, 0.6), (1.0, 0.6)],
            Shape::BuildAllNight => &[(0.0, 0.25), (0.35, 0.45), (0.7, 0.75), (1.0, 0.95)],
            Shape::TwoPeaks => &[(0.0, 0.3), (0.2, 0.85), (0.45, 0.5), (0.75, 0.9), (1.0, 0.4)],
            Shape::WarmUp => &[(0.0, 0.2), (0.5, 0.3), (1.0, 0.45)],
            Shape::PeakTime => &[(0.0, 0.7), (0.3, 0.85), (0.7, 0.9), (1.0, 0.8)],
            Shape::Closing => &[(0.0, 0.75), (0.5, 0.55), (1.0, 0.3)],
        };
        Curve { points: points.to_vec() }
    }

    /// Whether it can be a set's curve: three to seven handles, in range
    /// and in order.
    pub fn is_valid(&self) -> bool {
        CURVE_POINTS.contains(&self.points.len())
            && self.points.iter().all(|&(x, e)| (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&e))
            && self.points.windows(2).all(|pair| pair[0].0 < pair[1].0)
    }

    /// The energy at `x` (0..1 of the slot): a cubic that passes through
    /// every handle and never overshoots between two, so a peak is a
    /// handle and not a bulge. Clamped to 0..1; flat beyond the ends.
    pub fn at(&self, x: f32) -> f32 {
        let points = &self.points;
        let (first, last) = match (points.first(), points.last()) {
            (Some(first), Some(last)) => (*first, *last),
            _ => return 0.0,
        };
        if points.len() == 1 || x <= first.0 {
            return first.1.clamp(0.0, 1.0);
        }
        if x >= last.0 {
            return last.1.clamp(0.0, 1.0);
        }
        let i = points.windows(2).position(|pair| x < pair[1].0).unwrap_or(points.len() - 2);
        let (x0, y0) = points[i];
        let (x1, y1) = points[i + 1];
        let width = x1 - x0;
        let t = (x - x0) / width;
        let (m0, m1) = (self.slope(i) * width, self.slope(i + 1) * width);
        let (t2, t3) = (t * t, t * t * t);
        let y = (2.0 * t3 - 3.0 * t2 + 1.0) * y0
            + (t3 - 2.0 * t2 + t) * m0
            + (-2.0 * t3 + 3.0 * t2) * y1
            + (t3 - t2) * m1;
        y.clamp(0.0, 1.0)
    }

    /// The slope at handle `i`, Fritsch-Carlson: zero at a peak or a dip,
    /// else the harmonic mean of the two sides, which keeps it monotone.
    fn slope(&self, i: usize) -> f32 {
        let p = &self.points;
        let secant = |a: usize| (p[a + 1].1 - p[a].1) / (p[a + 1].0 - p[a].0);
        if i == 0 {
            return secant(0);
        }
        if i == p.len() - 1 {
            return secant(i - 1);
        }
        let (before, after) = (secant(i - 1), secant(i));
        if before * after <= 0.0 {
            0.0
        } else {
            let (w0, w1) = (p[i + 1].0 - p[i].0, p[i].0 - p[i - 1].0);
            let (a, b) = (2.0 * w0 + w1, w0 + 2.0 * w1);
            (a + b) / (a / before + b / after)
        }
    }

    /// Moves handle `i` to `x` and `e`, both kept in 0..1 and `x` between
    /// its neighbours so the handles stay in order. An `i` past the last
    /// handle changes nothing.
    pub fn set_point(&mut self, i: usize, x: f32, e: f32) {
        if i >= self.points.len() {
            return;
        }
        let lowest = if i == 0 { 0.0 } else { self.points[i - 1].0 + POINT_GAP };
        let highest = if i + 1 == self.points.len() { 1.0 } else { self.points[i + 1].0 - POINT_GAP };
        let x = x.clamp(0.0, 1.0).clamp(lowest, highest.max(lowest));
        self.points[i] = (x, e.clamp(0.0, 1.0));
    }
}

/// A track in a set's crate, the tracks it is drafted from, optionally
/// pinned to a time of the night.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CrateEntry {
    pub track: i64,
    /// The minute into the slot the track is asked to be playing at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<u32>,
}

/// A track of the set as drafted or edited.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetTrack {
    pub id: i64,
    /// Put there by hand, so a new draft keeps it.
    pub mine: bool,
    /// A new draft may swap it; the opposite of locked.
    pub open: bool,
    /// For an anchor, the minute into the slot it is asked to play at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked_at: Option<u32>,
}

/// How much a vibe counts when none is said.
pub const VIBE_STRENGTH: f32 = 0.5;
/// The most words a vibe is made of.
pub const VIBE_WORDS_MOST: usize = 8;
/// The most characters in one of a vibe's words.
pub const VIBE_WORD_LONGEST: usize = 60;
/// A track whose closeness to the vibe is under this is far from it: one
/// spread or more less like it than the space's average.
pub const OFF_VIBE_BELOW: f32 = 0.25;

/// The mood of a set: words, and how much they count.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vibe {
    pub words: Vec<String>,
    /// 0 to 1; 0 drafts as no vibe does.
    pub strength: f32,
}

impl Default for Vibe {
    fn default() -> Self {
        Vibe { words: Vec::new(), strength: VIBE_STRENGTH }
    }
}

/// How close a track is to a vibe, 0 to 1, from its spreads above the
/// space's mean: 0.5 is the average, 1 is two spreads above.
pub fn closeness_of(spreads: f32) -> f32 {
    ((spreads + 2.0) / 4.0).clamp(0.0, 1.0)
}

/// The most characters a note's words take.
pub const NOTE_LONGEST: usize = 200;
/// The most notes a set keeps.
pub const NOTES_MOST: usize = 200;
/// Why a note is refused at a minute the set no longer plays at.
pub const PAST_THE_END: &str = "that time is past the end of the set";

/// A note the DJ dropped at a minute of the set, to see to later.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    pub id: u32,
    /// The minute of the set it was dropped at.
    pub minute: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

/// What a source of tracks for a set is: an artist or an album.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    #[default]
    Artist,
    Album,
}

/// How many tracks a source brings, unless asked otherwise.
pub const SOURCE_COUNT: u8 = 3;
/// The most a source may bring.
pub const SOURCE_MOST: u8 = 10;
/// The most sources a set keeps.
pub const SOURCES_MOST: usize = 30;

fn source_count() -> u8 {
    SOURCE_COUNT
}

/// An artist or album the set should take a few tracks from: the build picks
/// that many of theirs that fit the curve and mix, spread over the night.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub kind: SourceKind,
    /// The artist's id, or the album's.
    pub id: String,
    /// Its name, to show without asking for it.
    pub name: String,
    #[serde(default = "source_count")]
    pub count: u8,
}

/// A set: what is stored, listed, planned on Prep and started in Live.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetDoc {
    pub id: i64,
    pub name: String,
    /// Counts the edits made; an edit made against an older one is refused.
    pub revision: u64,
    pub slot: Option<Slot>,
    pub curve: Option<Curve>,
    pub crate_tracks: Vec<CrateEntry>,
    /// Draft from the crate alone, not from the whole library.
    pub crate_only: bool,
    pub tracks: Vec<SetTrack>,
    /// The transitions: `plan.tracks` mirrors `tracks`, and each way is
    /// the one into its `to`, in the order of the tracks. A way is missing
    /// where an edit dropped it, to be planned again.
    pub plan: MixPlan,
    /// Crate tracks that mix with nothing in the set.
    pub doesnt_fit: Vec<i64>,
    /// Minutes the set falls short of its slot, when it does.
    pub short_by: Option<u32>,
    /// Rows where a new run starts; empty for a set of one run.
    pub seams: Vec<usize>,
    /// Seconds each track plays for, as `tracks`, where the server knows.
    pub lengths: Vec<Option<f64>>,
    /// The `(from, to)` transitions the user called fine as is. Kept only
    /// while the two are still neighbours.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fine: Vec<(i64, i64)>,
    /// The curve the last build followed, to tell when the curve has
    /// changed since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub built_curve: Option<Curve>,
    /// The mood the set is asked to have.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vibe: Option<Vibe>,
    /// The vibe the last build followed (or ignored), to tell when it has
    /// changed since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub built_vibe: Option<Vibe>,
    /// Notes dropped while listening, by `(minute, id)`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
    /// Stelly picks no track known to have lyrics; the person's own stay.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_lyrics: bool,
    /// The styles Stelly's picks keep to, the person's own staying whatever
    /// they are. Left to Stelly when none, which goes by the rest of the set;
    /// anything goes with an empty list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub styles: Option<Vec<crate::styles::Style>>,
    /// `styles` as they were at the last draft.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub built_styles: Option<Vec<crate::styles::Style>>,
    /// Artists and albums to take a few tracks from.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
    /// Its tracks no provider plays any more, as the server finds them, see
    /// its `gone`: the set plays around them. The server's own, never part
    /// of an edit nor of what is saved.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<i64>,
    /// Where the music of its tracks starts and ends, those the server has
    /// measured: what lies outside is left out at a cut, see `part`. The
    /// server's own as `gone` is.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub music: Vec<Music>,
    pub opened_at: i64,
    pub created_at: i64,
}

/// Where a track's music starts and ends in it, in its own seconds: before
/// and after, there is silence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Music {
    pub track: i64,
    pub starts: f64,
    pub ends: f64,
    /// The server can't render it, so it plays whole, its silences too.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
}

/// How much is left after the music at a cut, seconds, before the next track
/// comes in; and before it, so that no attack is clipped.
const BREATH: f64 = 0.3;
const LEAD_IN: f64 = 0.05;
/// Less silence than this is left as it is: not worth another render.
const WORTH: f64 = 0.25;

/// The part of a track of `seconds` heard when it comes in at a cut and goes
/// out at one, by where its music `starts` and `ends`: from just before the
/// one to a breath after the other. All of it when there is no silence to
/// speak of.
pub fn heard(seconds: f64, starts: f64, ends: f64) -> (f64, f64) {
    let from = if starts > WORTH { starts - LEAD_IN } else { 0.0 };
    let to = if seconds - ends > BREATH + WORTH { ends + BREATH } else { seconds };
    (from, to)
}

/// One change to a set, applied to the document only: planning what the
/// change leaves open is the server's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "kebab-case")]
pub enum SetEdit {
    Rename { name: String },
    Slot { slot: Option<Slot> },
    Curve { curve: Option<Curve> },
    CrateAdd { track: i64, anchor: Option<u32> },
    CrateRemove { track: i64 },
    CratePin { track: i64, anchor: Option<u32> },
    CrateOnly { on: bool },
    /// Stelly's picks keep to tracks not known to have lyrics, or not.
    NoLyrics { on: bool },
    /// The styles to keep to, none to leave them to Stelly, see
    /// `SetDoc::styles`.
    Styles { styles: Option<Vec<crate::styles::Style>> },
    /// Takes a few tracks from an artist or album, or changes how many.
    SourceAdd { source: Source },
    SourceRemove { kind: SourceKind, id: String },
    /// Asks the track to play at a minute of the slot, which makes it an
    /// anchor of its own.
    Move { track: i64, to_minute: u32 },
    /// Puts the track at row `at`, from wherever it is or from outside. By
    /// default it becomes the person's; with `stellys` it is Stelly's pick
    /// (a new row comes in open) and a row already in the set keeps its flags.
    Place {
        track: i64,
        at: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stellys: bool,
    },
    Remove { track: i64 },
    Lock { track: i64, open: bool },
    /// Chooses the way from one track into the next by hand.
    Way { from: i64, to: i64, way: MixWay },
    /// Calls the transition between two neighbours fine as is, or not.
    Fine { from: i64, to: i64, fine: bool },
    /// Asks for a vibe, or for none.
    Vibe { vibe: Option<Vibe> },
    /// Drops a note at a minute of the set.
    NoteAdd {
        minute: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// Marks a note done, or open again.
    NoteDone { id: u32, done: bool },
    NoteRemove { id: u32 },
    /// Restores a document, which is what undo does. Unless `whole`, the
    /// set keeps its own vibe, built vibe and notes: an app that knows none
    /// of them sends a document without them.
    Replace {
        doc: Box<SetDoc>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        whole: bool,
    },
}

impl SetDoc {
    /// Makes the edit, or says why it can't be made and leaves the document
    /// as it was. A successful edit bumps `revision`.
    pub fn apply(&mut self, edit: SetEdit) -> Result<(), &'static str> {
        let anchor = match &edit {
            SetEdit::CrateAdd { anchor, .. } | SetEdit::CratePin { anchor, .. } => *anchor,
            SetEdit::Move { to_minute, .. } => Some(*to_minute),
            _ => None,
        };
        if anchor.is_some_and(|minute| !self.holds(minute)) {
            return Err(OUTSIDE_THE_SLOT);
        }
        match edit {
            SetEdit::Rename { name } => {
                let name = name.trim();
                if name.is_empty() {
                    return Err("a set needs a name");
                }
                self.name = name.to_string();
            }
            SetEdit::Slot { slot } => {
                if let Some(slot) = &slot {
                    if u32::from(slot.start) >= DAY_MINUTES || u32::from(slot.end) >= DAY_MINUTES {
                        return Err("a slot's times are within a day");
                    }
                    if slot.date.as_deref().is_some_and(|date| days_of(date).is_none()) {
                        return Err("a slot's date is YYYY-MM-DD");
                    }
                }
                self.slot = slot;
            }
            SetEdit::Curve { curve } => {
                if curve.as_ref().is_some_and(|curve| !curve.is_valid()) {
                    return Err("a curve has three to seven handles in order");
                }
                self.curve = curve;
            }
            SetEdit::CrateAdd { track, anchor } => {
                if self.crate_tracks.iter().any(|entry| entry.track == track) {
                    return Err("already in My tracks");
                }
                self.crate_tracks.push(CrateEntry { track, anchor });
            }
            SetEdit::CrateRemove { track } => {
                let before = self.crate_tracks.len();
                self.crate_tracks.retain(|entry| entry.track != track);
                if self.crate_tracks.len() == before {
                    return Err("not in My tracks");
                }
            }
            SetEdit::CratePin { track, anchor } => {
                let entry = self.crate_tracks.iter_mut().find(|entry| entry.track == track).ok_or("not in My tracks")?;
                entry.anchor = anchor;
                if let Some(row) = self.tracks.iter_mut().find(|row| row.id == track) {
                    row.asked_at = anchor;
                }
            }
            SetEdit::CrateOnly { on } => self.crate_only = on,
            SetEdit::NoLyrics { on } => self.no_lyrics = on,
            SetEdit::Styles { styles } => {
                self.styles = styles.map(|styles| crate::styles::of_mask(crate::styles::mask(&styles)));
            }
            SetEdit::SourceAdd { mut source } => {
                source.count = source.count.clamp(1, SOURCE_MOST);
                let full = self.sources.len() >= SOURCES_MOST;
                match self.sources.iter_mut().find(|held| held.kind == source.kind && held.id == source.id) {
                    Some(held) => *held = source,
                    None if full => return Err("a set takes from at most 30 artists and albums"),
                    None => self.sources.push(source),
                }
            }
            SetEdit::SourceRemove { kind, id } => {
                let before = self.sources.len();
                self.sources.retain(|held| !(held.kind == kind && held.id == id));
                if self.sources.len() == before {
                    return Err("not among the set's artists and albums");
                }
            }
            SetEdit::Move { track, to_minute } => {
                let row = self.tracks.iter_mut().find(|row| row.id == track).ok_or("not in the set")?;
                row.asked_at = Some(to_minute);
                row.mine = true;
                match self.crate_tracks.iter_mut().find(|entry| entry.track == track) {
                    Some(entry) => entry.anchor = Some(to_minute),
                    None => self.crate_tracks.push(CrateEntry { track, anchor: Some(to_minute) }),
                }
                self.drop_ways_of(&[track]);
            }
            SetEdit::Place { track, at, stellys } => {
                let mut row = match self.row_of(track) {
                    Some(from) => self.take_row(from),
                    None => SetTrack { id: track, open: true, ..SetTrack::default() },
                };
                if !stellys {
                    row.mine = true;
                }
                let at = at.min(self.tracks.len());
                self.drop_ways_of(&[track]);
                self.insert_row(at, row);
            }
            SetEdit::Remove { track } => {
                let from = self.row_of(track).ok_or("not in the set")?;
                self.take_row(from);
                self.drop_ways_of(&[track]);
            }
            SetEdit::Lock { track, open } => {
                self.tracks.iter_mut().find(|row| row.id == track).ok_or("not in the set")?.open = open;
            }
            SetEdit::Way { from, to, mut way } => {
                let at = self.row_of(from).ok_or("not in the set")?;
                if self.tracks.get(at + 1).map(|row| row.id) != Some(to) {
                    return Err("those two are not next to each other");
                }
                way.to = to;
                self.plan.ways.retain(|existing| existing.to != to);
                self.plan.ways.push(way);
            }
            SetEdit::Fine { from, to, fine } => {
                if fine {
                    let at = self.row_of(from).ok_or("not in the set")?;
                    if self.tracks.get(at + 1).map(|row| row.id) != Some(to) {
                        return Err("those two are not next to each other");
                    }
                    if !self.is_fine(from, to) {
                        self.fine.push((from, to));
                    }
                } else {
                    self.fine.retain(|&pair| pair != (from, to));
                }
            }
            SetEdit::Vibe { vibe } => {
                self.vibe = match vibe {
                    None => None,
                    Some(mut vibe) => {
                        let mut words: Vec<String> = Vec::new();
                        for word in vibe.words.iter().map(|word| word.trim()).filter(|word| !word.is_empty()) {
                            if !words.iter().any(|kept| kept.to_lowercase() == word.to_lowercase()) {
                                words.push(word.to_string());
                            }
                        }
                        if words.len() > VIBE_WORDS_MOST {
                            return Err("a vibe is at most 8 words");
                        }
                        if words.iter().any(|word| word.chars().count() > VIBE_WORD_LONGEST) {
                            return Err("a vibe's words are at most 60 characters");
                        }
                        if !(0.0..=1.0).contains(&vibe.strength) {
                            return Err("a vibe's strength is 0 to 1");
                        }
                        vibe.words = words;
                        (!vibe.words.is_empty()).then_some(vibe)
                    }
                };
            }
            SetEdit::NoteAdd { minute, text } => {
                let text = text.map(|text| text.trim().to_string()).filter(|text| !text.is_empty());
                if text.as_ref().is_some_and(|text| text.chars().count() > NOTE_LONGEST) {
                    return Err("a note is at most 200 characters");
                }
                if self.notes.len() >= NOTES_MOST {
                    return Err("a set keeps at most 200 notes");
                }
                if minute > self.notes_reach() {
                    return Err(PAST_THE_END);
                }
                let id = self.notes.iter().map(|note| note.id).max().map_or(1, |id| id + 1);
                self.notes.push(Note { id, minute, text, done: false });
                self.notes.sort_by_key(|note| (note.minute, note.id));
            }
            SetEdit::NoteDone { id, done } => {
                self.notes.iter_mut().find(|note| note.id == id).ok_or("no such note")?.done = done;
            }
            SetEdit::NoteRemove { id } => {
                let at = self.notes.iter().position(|note| note.id == id).ok_or("no such note")?;
                self.notes.remove(at);
            }
            SetEdit::Replace { doc, whole } => {
                let (revision, vibe, built_vibe, notes) =
                    (self.revision, self.vibe.take(), self.built_vibe.take(), std::mem::take(&mut self.notes));
                let (no_lyrics, sources) = (self.no_lyrics, std::mem::take(&mut self.sources));
                let (styles, built_styles) = (self.styles.take(), self.built_styles.take());
                *self = *doc;
                self.revision = revision;
                if !whole {
                    self.vibe = vibe;
                    self.built_vibe = built_vibe;
                    self.notes = notes;
                    self.no_lyrics = no_lyrics;
                    self.styles = styles;
                    self.built_styles = built_styles;
                    self.sources = sources;
                }
            }
        }
        self.sync_plan();
        self.tidy();
        self.revision += 1;
        Ok(())
    }

    /// Whether the user called the transition from one track into the next
    /// fine as is.
    pub fn is_fine(&self, from: i64, to: i64) -> bool {
        self.fine.contains(&(from, to))
    }

    /// Forgets the fine pairs whose two tracks are no longer neighbours.
    pub fn tidy(&mut self) {
        let tracks = &self.tracks;
        self.fine.retain(|&(from, to)| tracks.windows(2).any(|pair| pair[0].id == from && pair[1].id == to));
        // Only a track left loose in the crate can still be said not to fit.
        let (crate_tracks, tracks) = (&self.crate_tracks, &self.tracks);
        self.doesnt_fit.retain(|&id| {
            crate_tracks.iter().any(|entry| entry.track == id && entry.anchor.is_none()) && !tracks.iter().any(|row| row.id == id)
        });
    }

    /// Whether the track is the user's: in the crate, or a row they placed
    /// or locked.
    pub fn is_mine(&self, track: i64) -> bool {
        self.crate_tracks.iter().any(|entry| entry.track == track)
            || self.tracks.iter().any(|row| row.id == track && (!row.open || row.mine))
    }

    /// Puts `way` in as the way into its `to`, in place of any there, with
    /// no new revision: what the server plans into an edit it makes.
    pub fn set_way(&mut self, way: MixWay) {
        self.plan.ways.retain(|existing| existing.to != way.to);
        self.plan.ways.push(way);
        self.sync_plan();
    }

    /// The set with `with` in the place of its track `track`, everything else
    /// as it was: the row's flags, its seam, its place aside and the pairs
    /// called fine. `ways`, into it and out of it, are how it mixes there;
    /// left out, the server plans them. With `mine`, it is the person's now.
    /// None when `track` is not in the set, or `with` is already.
    pub fn replaced(&self, track: i64, with: i64, mine: bool, ways: (Option<MixWay>, Option<MixWay>), seconds: Option<f64>) -> Option<SetDoc> {
        let mut doc = self.clone();
        let at = doc.tracks.iter().position(|row| row.id == track)?;
        if doc.tracks.iter().any(|row| row.id == with) {
            return None;
        }
        doc.tracks[at].id = with;
        doc.tracks[at].mine |= mine;
        let aside = doc.crate_tracks.iter().any(|entry| entry.track == with);
        if aside {
            doc.crate_tracks.retain(|entry| entry.track != track);
        }
        for entry in doc.crate_tracks.iter_mut().filter(|entry| entry.track == track) {
            entry.track = with;
        }
        for pair in &mut doc.fine {
            *pair = (if pair.0 == track { with } else { pair.0 }, if pair.1 == track { with } else { pair.1 });
        }
        if doc.lengths.len() == doc.tracks.len() {
            doc.lengths[at] = seconds;
        }
        let after = doc.tracks.get(at + 1).map(|row| row.id);
        // The ways as they were are the old track's own seconds.
        doc.plan.ways.retain(|way| way.to != track && Some(way.to) != after);
        if let Some(way) = ways.0.filter(|_| at > 0) {
            doc.plan.ways.push(MixWay { to: with, ..way });
        }
        if let Some((way, to)) = ways.1.zip(after) {
            doc.plan.ways.push(MixWay { to, ..way });
        }
        doc.sync_plan();
        Some(doc)
    }

    /// The first track of the run row `row` is in, whose tempo the run
    /// plays at: back from the row while a way leads into it and no seam
    /// splits the set there.
    pub fn run_first(&self, row: usize) -> Option<i64> {
        let mut at = row.min(self.tracks.len().checked_sub(1)?);
        while at > 0 && !self.seams.contains(&at) && self.plan.ways.iter().any(|way| way.to == self.tracks[at].id) {
            at -= 1;
        }
        Some(self.tracks[at].id)
    }

    /// The pairs of neighbouring rows, as track ids, with no way between
    /// them now that were not such a pair in `before`: the ways an edit
    /// dropped, or new neighbours it made, for the server to plan again.
    /// A cut `before` already had stays one.
    pub fn dropped_since(&self, before: &SetDoc) -> Vec<(i64, i64)> {
        let has_way = |doc: &SetDoc, to: i64| doc.plan.ways.iter().any(|way| way.to == to);
        let was_cut = |a: i64, b: i64| before.tracks.windows(2).any(|pair| pair[0].id == a && pair[1].id == b) && !has_way(before, b);
        self.tracks
            .windows(2)
            .map(|pair| (pair[0].id, pair[1].id))
            .filter(|&(a, b)| !has_way(self, b) && !was_cut(a, b))
            .collect()
    }

    /// Whether the set has a vibe that counts: words, at a strength above 0,
    /// on a set drafted from the whole library, which the vibe leans; one
    /// built from My tracks only has nothing for it to lean.
    pub fn vibe_counts(&self) -> bool {
        !self.crate_only && self.vibe.as_ref().is_some_and(|vibe| vibe.strength > 0.0 && !vibe.words.is_empty())
    }

    /// Whether an anchor may be asked for at `minute` into the slot: within
    /// it, or a few minutes past its end; any minute without a slot.
    pub fn holds(&self, minute: u32) -> bool {
        self.slot.as_ref().is_none_or(|slot| minute <= slot.length() + ANCHOR_SLACK)
    }

    /// The last minute a note may be at: where the set stops playing, or
    /// the slot's end and its slack, whichever is later.
    pub fn notes_reach(&self) -> u32 {
        let played = (played_seconds(self) / 60.0).ceil() as u32;
        self.slot.as_ref().map_or(played, |slot| played.max(slot.length() + ANCHOR_SLACK))
    }

    pub fn row_of(&self, track: i64) -> Option<usize> {
        self.tracks.iter().position(|row| row.id == track)
    }

    /// Drops the ways into and out of a track, wherever it is: its own and
    /// the ones into the rows around it, which the server plans again.
    fn drop_ways_of(&mut self, touched: &[i64]) {
        // A way into a track is out of the one before it, so the track
        // after each touched row loses its way too.
        let mut dropped: Vec<i64> = touched.to_vec();
        for &track in touched {
            if let Some(at) = self.row_of(track) {
                dropped.extend(self.tracks.get(at + 1).map(|row| row.id));
            }
        }
        self.plan.ways.retain(|way| !dropped.contains(&way.to));
    }

    /// Takes row `at` out, with the length and seam bookkeeping.
    fn take_row(&mut self, at: usize) -> SetTrack {
        // The track after it loses the way out of it.
        if let Some(next) = self.tracks.get(at + 1).map(|row| row.id) {
            self.plan.ways.retain(|way| way.to != next);
        }
        if self.lengths.len() == self.tracks.len() {
            self.lengths.remove(at);
        }
        let row = self.tracks.remove(at);
        let rows = self.tracks.len();
        for seam in &mut self.seams {
            if *seam > at {
                *seam -= 1;
            }
        }
        self.seams.retain(|&seam| seam > 0 && seam < rows);
        self.seams.sort_unstable();
        self.seams.dedup();
        row
    }

    fn insert_row(&mut self, at: usize, row: SetTrack) {
        if self.lengths.len() == self.tracks.len() {
            self.lengths.insert(at, None);
        }
        self.tracks.insert(at, row);
        for seam in &mut self.seams {
            if *seam >= at {
                *seam += 1;
            }
        }
        // The track now after it lost its way from the old neighbour.
        if let Some(next) = self.tracks.get(at + 1).map(|row| row.id) {
            self.plan.ways.retain(|way| way.to != next);
        }
    }

    /// Makes the plan's tracks the document's, and its ways follow them in
    /// order, those that no longer lead into a track of the set gone.
    fn sync_plan(&mut self) {
        self.plan.tracks = self.tracks.iter().map(|row| row.id).collect();
        let order = |way: &MixWay| self.tracks.iter().position(|row| row.id == way.to);
        let mut ways: Vec<(usize, MixWay)> =
            self.plan.ways.drain(..).filter_map(|way| order(&way).filter(|&at| at > 0).map(|at| (at, way))).collect();
        ways.sort_by_key(|(at, _)| *at);
        self.plan.ways = ways.into_iter().map(|(_, way)| way).collect();
    }
}

/// Every neighbouring pair whose transition is risky, fine as is or not, in
/// row order: a cut (no way into `to`), or a way the layout bars call risky.
pub fn risky_transitions(doc: &SetDoc) -> Vec<(i64, i64)> {
    doc.tracks
        .windows(2)
        .filter(|pair| {
            let way = doc.plan.ways.iter().find(|way| way.to == pair[1].id);
            let cut = way.is_none().then_some(CutWhy::Unknown);
            mixing::level(way, cut) == Level::Risky
        })
        .map(|pair| (pair[0].id, pair[1].id))
        .collect()
}

/// The places where a set mixes badly that are left to look at, and the risky
/// transitions called fine as is. A silence is left to look at even where the
/// cut was called fine: that was not said of it.
pub fn risky_and_fine(doc: &SetDoc) -> [Vec<(i64, i64)>; 2] {
    let silent: Vec<(i64, i64)> = silences(doc).into_iter().map(|(from, to, _)| (from, to)).collect();
    let (fine, mut left): (Vec<_>, Vec<_>) = risky_transitions(doc).into_iter().partition(|pair| doc.is_fine(pair.0, pair.1) && !silent.contains(pair));
    left.extend(silent.into_iter().filter(|pair| !left.contains(pair)).collect::<Vec<_>>());
    [left, fine]
}

/// The pieces a set is rendered and started in, a plan each: the rows are
/// split at every seam and at every cut, a track with no way into it, so
/// each piece is a chain of tracks joined by their ways. A piece may be one
/// track, which plays whole. Rendering ahead and *Start set* both take the
/// pieces from here, so what is rendered is what streams. A track gone is in
/// none, and a new one starts after it: a render with it would come to
/// nothing, for all the others of its piece.
pub fn render_runs(doc: &SetDoc) -> Vec<MixPlan> {
    rows_in_runs(doc).into_iter().map(|(_, run)| run).collect()
}

/// `render_runs`, each with the row of the set it starts at.
pub fn rows_in_runs(doc: &SetDoc) -> Vec<(usize, MixPlan)> {
    let mut runs: Vec<(usize, MixPlan)> = Vec::new();
    for (row, track) in doc.tracks.iter().enumerate().filter(|(_, track)| !doc.gone.contains(&track.id)) {
        match (runs.last_mut(), way_into(doc, row)) {
            (Some((_, run)), Some(way)) => {
                run.tracks.push(track.id);
                run.ways.push(way.clone());
            }
            _ => runs.push((row, MixPlan { tracks: vec![track.id], ..MixPlan::default() })),
        }
    }
    runs
}

/// Whether the run `run` of `doc` is rendered as a stream: a track alone is
/// only when it has silences to leave out, else it plays as it is.
pub fn is_rendered(doc: &SetDoc, run: &MixPlan) -> bool {
    match run.tracks[..] {
        [alone] => doc.row_of(alone).is_some_and(|row| part(doc, row) != (0.0, length(doc, row))),
        _ => true,
    }
}

/// How long the track of row `row` is, or `UNKNOWN_LENGTH`.
fn length(doc: &SetDoc, row: usize) -> f64 {
    let known = if doc.lengths.len() == doc.tracks.len() { doc.lengths[row] } else { None };
    known.unwrap_or(UNKNOWN_LENGTH)
}

/// The part of row `row`'s track the set plays, in the track's own seconds:
/// all of it but the silence before its music when it is cut into, and after
/// it when it is cut out of. Never short of a way it is mixed by.
fn part(doc: &SetDoc, row: usize) -> (f64, f64) {
    let seconds = length(doc, row);
    let id = doc.tracks[row].id;
    let Some(music) = doc.music.iter().find(|music| music.track == id && !music.whole) else { return (0.0, seconds) };
    let (from, to) = heard(seconds, music.starts, music.ends);
    let (into, out) = (way_into(doc, row), way_into(doc, row + 1));
    match (into, out) {
        (None, None) => (from, to),
        (None, Some(out)) => (from.min(out.out_at.0), seconds),
        (Some(into), None) => (0.0, to.max(into.into_at.1)),
        (Some(_), Some(_)) => (0.0, seconds),
    }
}

/// The rows of `doc` that play and are cut into or out of, whose silences
/// `part` leaves out: the first and the last of each run.
pub fn at_cuts(doc: &SetDoc) -> Vec<usize> {
    let mut rows: Vec<usize> = rows_in_runs(doc).iter().flat_map(|(first, run)| [*first, first + run.tracks.len() - 1]).collect();
    rows.dedup();
    rows
}

/// How long the last row plays past where it `starts`.
pub fn last_plays_for(doc: &SetDoc) -> f64 {
    let Some(row) = doc.tracks.len().checked_sub(1) else { return 0.0 };
    let (from, to) = part(doc, row);
    to - from
}

/// The silences of a second or more still heard at the set's cuts, each
/// between the two tracks and in seconds: a track that can't be rendered
/// plays with its own.
pub fn silences(doc: &SetDoc) -> Vec<(i64, i64, f64)> {
    let quiet = |row: usize, after: bool| {
        let music = doc.music.iter().find(|music| music.track == doc.tracks[row].id)?;
        let (from, to) = part(doc, row);
        Some(if after { to - music.ends } else { music.starts - from })
    };
    let playing: Vec<usize> = (0..doc.tracks.len()).filter(|&row| !doc.gone.contains(&doc.tracks[row].id)).collect();
    playing
        .windows(2)
        .filter(|pair| way_into(doc, pair[1]).is_none())
        .filter_map(|pair| {
            let seconds = quiet(pair[0], true).unwrap_or(0.0).max(0.0) + quiet(pair[1], false).unwrap_or(0.0).max(0.0);
            (seconds > 1.0).then_some((doc.tracks[pair[0]].id, doc.tracks[pair[1]].id, seconds))
        })
        .collect()
}

/// The way into row `row` from the one before, when both play and no new run
/// starts there.
fn way_into(doc: &SetDoc, row: usize) -> Option<&MixWay> {
    let (before, track) = (doc.tracks.get(row.checked_sub(1)?)?, doc.tracks.get(row)?);
    if doc.seams.contains(&row) || doc.gone.contains(&before.id) || doc.gone.contains(&track.id) {
        return None;
    }
    doc.plan.ways.iter().find(|way| way.to == track.id)
}

/// What *Start set* loads: the row of the set it starts at, the pieces
/// from the one holding it on, each whole as `render_runs` gives it, so the
/// render made ahead is what streams, the row of those pieces to play
/// from, and the tracks from there on that are not open, which are locked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Starting {
    pub from: usize,
    pub runs: Vec<MixPlan>,
    /// The row of the pieces' rows that `from` is: the rows of its piece
    /// before it are loaded, behind the one playing.
    pub at: usize,
    pub locked: Vec<i64>,
}

/// What starting `doc` at the unix time `unix` loads. Inside its slot it
/// starts at the track that should be playing by then, see `starts`, from
/// that track's beginning; the pieces before the one holding it are left
/// out. Outside the slot, or without one, it starts at its first track.
pub fn starting(doc: &SetDoc, unix: i64) -> Starting {
    let from = doc.slot.as_ref().and_then(|slot| slot.minute_now(unix)).map_or(0, |minute| {
        let now = f64::from(minute) * 60.0;
        plays_at(doc).iter().rposition(|&start| start <= now).unwrap_or(0)
    });
    // Not on a track gone: on the next that plays, or the last that does.
    let plays = |row: &usize| !doc.gone.contains(&doc.tracks[*row].id);
    let from = (from..doc.tracks.len()).find(plays).or_else(|| (0..from).rev().find(plays)).unwrap_or(from);
    let mut runs = Vec::new();
    let mut at = 0;
    for (first, run) in rows_in_runs(doc) {
        if first + run.tracks.len() <= from {
            continue;
        }
        if runs.is_empty() {
            at = from - first;
        }
        runs.push(run);
    }
    let locked = doc.tracks.iter().skip(from).filter(|row| !row.open && !doc.gone.contains(&row.id)).map(|row| row.id).collect();
    Starting { from, runs, at, locked }
}

/// Each track's start in seconds from the slot's start, on the DJ view's
/// clock (`MixSegment::spans`): a track mixed into starts where it takes
/// over, the middle of the transition into it, and a cut starts at the end
/// of what is heard of the track before, see `part`. The first is at 0, slot or none. The way's own
/// seconds place the transition: the track before is mixed out at
/// `out_at`, and the way comes in at the new track's `into_at`, so the new
/// track's own second 0 lies at `out_at.0 - into_at.0` from the old's. A
/// track without a way into it follows the previous for its length in the
/// document, or `UNKNOWN_LENGTH`.
///
/// As the set was planned: a track gone still has its time here, which is
/// what Prep draws. What the night plays is `plays_at`'s.
pub fn starts(doc: &SetDoc) -> Vec<f64> {
    if doc.gone.is_empty() {
        return plays_at(doc);
    }
    plays_at(&SetDoc { gone: Vec::new(), ..doc.clone() })
}

/// `starts`, with a track gone taking no time: what follows it comes sooner,
/// when the one before has played to its end.
pub fn plays_at(doc: &SetDoc) -> Vec<f64> {
    let mut starts = Vec::with_capacity(doc.tracks.len());
    // Where each track's own second 0 lies, which the way is read against.
    let mut zero = 0.0;
    let mut start = 0.0;
    for i in 0..doc.tracks.len() {
        starts.push(start);
        if doc.gone.contains(&doc.tracks[i].id) {
            continue;
        }
        let (from, to) = part(doc, i);
        if way_into(doc, i).is_none() {
            zero = start - from;
        }
        match way_into(doc, i + 1) {
            Some(way) => {
                start = zero + (way.out_at.0 + way.out_at.1) / 2.0;
                zero += way.out_at.0 - way.into_at.0;
            }
            None => start = zero + to,
        }
    }
    starts
}

/// The notes not yet done, by minute.
pub fn open_notes(doc: &SetDoc) -> Vec<&Note> {
    let mut open: Vec<&Note> = doc.notes.iter().filter(|note| !note.done).collect();
    open.sort_by_key(|note| (note.minute, note.id));
    open
}

/// How long the set plays, in seconds: to the last track's start, and the
/// last track's own length, or the unknown one.
pub fn played_seconds(doc: &SetDoc) -> f64 {
    let Some(&start) = starts(doc).last() else { return 0.0 };
    start + last_plays_for(doc)
}

/// Seconds past the slot's end the second-to-last track may start before
/// the set is over: a night may run one track over, as a build ends it.
const OVER_AFTER: f64 = 60.0;

/// How a set sits in its slot, in whole minutes: what it plays less, or more,
/// than the slot, over only past `OVER_AFTER`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fit {
    pub short_by: Option<u32>,
    pub over_by: Option<u32>,
}

/// How short of or over its slot the set plays; neither without a slot or
/// tracks.
pub fn fit(doc: &SetDoc) -> Fit {
    let Some(slot) = &doc.slot else { return Fit::default() };
    if doc.tracks.is_empty() {
        return Fit::default();
    }
    let slot_seconds = f64::from(slot.length()) * 60.0;
    let short = ((slot_seconds - played_seconds(doc)) / 60.0).round();
    let starts = starts(doc);
    let over = starts.len().checked_sub(2).is_some_and(|before_last| starts[before_last] >= slot_seconds + OVER_AFTER);
    Fit { short_by: (short >= 1.0).then_some(short as u32), over_by: over.then_some(-short as u32) }
}

/// The user's anchors the slot no longer holds, as `(track, minute)` by
/// minute: crate entries asked at a minute past its end.
pub fn outside_the_slot(doc: &SetDoc) -> Vec<(i64, u32)> {
    let mut outside: Vec<(i64, u32)> = doc
        .crate_tracks
        .iter()
        .filter_map(|entry| Some((entry.track, entry.anchor?)))
        .filter(|&(_, minute)| !doc.holds(minute))
        .collect();
    outside.sort_by_key(|&(_, minute)| minute);
    outside
}

/// The person's tracks the last build found no place for.
pub fn without_a_place(doc: &SetDoc) -> Vec<i64> {
    doc.doesnt_fit.iter().copied().filter(|&track| doc.row_of(track).is_none()).collect()
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_source_is_added_once_and_taken_back() {
        let mut set = SetDoc::default();
        let daft = Source { kind: SourceKind::Artist, id: "36".into(), name: "Daft Punk".into(), count: 3 };
        set.apply(SetEdit::SourceAdd { source: daft.clone() }).unwrap();
        set.apply(SetEdit::SourceAdd { source: Source { count: 50, ..daft.clone() } }).unwrap();
        assert_eq!(set.sources.len(), 1, "the same artist again changes its count");
        assert_eq!(set.sources[0].count, SOURCE_MOST);
        let album = Source { kind: SourceKind::Album, id: "36".into(), name: "Same id, an album".into(), count: 0 };
        set.apply(SetEdit::SourceAdd { source: album }).unwrap();
        assert_eq!((set.sources.len(), set.sources[1].count), (2, 1), "an album is its own, and brings at least one");
        set.apply(SetEdit::SourceRemove { kind: SourceKind::Artist, id: "36".into() }).unwrap();
        assert_eq!(set.sources.len(), 1);
        assert!(set.apply(SetEdit::SourceRemove { kind: SourceKind::Artist, id: "36".into() }).is_err());
    }

    #[test]
    fn an_undo_from_an_older_app_keeps_sources_and_the_lyrics_filter() {
        let mut set = SetDoc::default();
        set.apply(SetEdit::NoLyrics { on: true }).unwrap();
        set.apply(SetEdit::SourceAdd { source: Source { kind: SourceKind::Album, id: "a".into(), name: "A".into(), count: 2 } }).unwrap();
        set.apply(SetEdit::Replace { doc: Box::new(SetDoc::default()), whole: false }).unwrap();
        assert!(set.no_lyrics);
        assert_eq!(set.sources.len(), 1);
        set.apply(SetEdit::Replace { doc: Box::new(SetDoc::default()), whole: true }).unwrap();
        assert!(!set.no_lyrics && set.sources.is_empty(), "a whole undo takes them back too");
    }
    use super::*;

    #[test]
    fn a_set_is_rendered_in_pieces_split_at_seams_and_cuts() {
        let mut set = doc(&[1, 2, 3, 4, 5, 6]);
        set.seams = vec![3];
        // A cut into 5: no way into it.
        set.plan.ways.retain(|way| way.to != 5);
        let runs = render_runs(&set);
        let tracks: Vec<&[i64]> = runs.iter().map(|run| run.tracks.as_slice()).collect();
        assert_eq!(tracks, vec![&[1, 2, 3][..], &[4][..], &[5, 6][..]]);
        let ways: Vec<Vec<i64>> = runs.iter().map(|run| run.ways.iter().map(|way| way.to).collect()).collect();
        assert_eq!(ways, vec![vec![2, 3], vec![], vec![6]]);
        assert!(render_runs(&SetDoc::default()).is_empty());
    }

    #[test]
    fn an_anchor_past_the_slot_is_refused() {
        let mut set = doc(&[1, 2]);
        set.slot = Some(Slot { date: None, start: 22 * 60, end: 2 * 60, utc_offset: 0 });
        set.crate_tracks = vec![CrateEntry { track: 1, anchor: None }];
        // 21:50 read as a minute of the night is nearly a day in.
        let before = set.clone();
        assert_eq!(set.apply(SetEdit::CratePin { track: 1, anchor: Some(23 * 60 + 50) }), Err(OUTSIDE_THE_SLOT));
        assert_eq!(set.apply(SetEdit::Move { track: 2, to_minute: 300 }), Err(OUTSIDE_THE_SLOT));
        assert_eq!(set.apply(SetEdit::CrateAdd { track: 3, anchor: Some(246) }), Err(OUTSIDE_THE_SLOT));
        assert_eq!(set, before, "nothing changed");
        set.apply(SetEdit::CratePin { track: 1, anchor: Some(245) }).unwrap();
        set.apply(SetEdit::Move { track: 2, to_minute: 0 }).unwrap();
        set.apply(SetEdit::CratePin { track: 1, anchor: None }).unwrap();
        // Without a slot, any time.
        set.slot = None;
        set.apply(SetEdit::Move { track: 2, to_minute: 600 }).unwrap();
    }

    #[test]
    fn an_edit_says_which_pairs_it_left_without_a_way() {
        let mut before = doc(&[1, 2, 3, 4, 5]);
        // A cut into 5 the set already had.
        before.plan.ways.retain(|way| way.to != 5);
        let mut after = before.clone();
        after.apply(SetEdit::Remove { track: 2 }).unwrap();
        assert_eq!(after.dropped_since(&before), vec![(1, 3)], "the cut into 5 stays one");
        let mut placed = before.clone();
        placed.apply(SetEdit::Place { track: 9, at: 2, stellys: false }).unwrap();
        assert_eq!(placed.dropped_since(&before), vec![(2, 9), (9, 3)]);
        placed.set_way(way(9, 100.0, 0.0));
        assert_eq!(placed.plan.ways.iter().map(|way| way.to).collect::<Vec<_>>(), vec![2, 9, 4], "in the order of the rows");
        assert_eq!(placed.revision, before.revision + 1, "set_way is no edit of its own");
        assert_eq!(placed.run_first(2), Some(1));
        assert_eq!(placed.run_first(4), Some(3), "after the way dropped into 3");
        assert_eq!(placed.run_first(5), Some(5), "after the cut");
    }

    #[test]
    fn a_transition_marked_fine_is_not_counted_risky() {
        let mut set = doc(&[1, 2, 3, 4]);
        for way in &mut set.plan.ways {
            way.score = 0.8;
        }
        set.plan.ways[1].score = 0.2; // 2 -> 3 weak
        set.plan.ways.retain(|way| way.to != 4); // 3 -> 4 a cut
        assert_eq!(risky_transitions(&set), vec![(2, 3), (3, 4)]);
        set.apply(SetEdit::Fine { from: 2, to: 3, fine: true }).unwrap();
        assert!(set.is_fine(2, 3));
        assert_eq!(set.fine, vec![(2, 3)]);
        assert_eq!(risky_transitions(&set), vec![(2, 3), (3, 4)], "still risky; fine is said apart");
        assert_eq!(set.apply(SetEdit::Fine { from: 1, to: 3, fine: true }), Err("those two are not next to each other"));
        set.apply(SetEdit::Fine { from: 2, to: 3, fine: false }).unwrap();
        assert!(!set.is_fine(2, 3));
        assert!(serde_json::to_value(&set).unwrap().get("fine").is_none(), "absent when empty");
        let old: SetDoc = serde_json::from_str(r#"{"id":4,"name":"Old"}"#).unwrap();
        assert!(old.fine.is_empty());
        let edit: SetEdit = serde_json::from_str(r#"{"edit":"fine","from":2,"to":3,"fine":true}"#).unwrap();
        assert_eq!(edit, SetEdit::Fine { from: 2, to: 3, fine: true });
    }

    #[test]
    fn a_track_placed_as_stellys_stays_stellys() {
        let mut set = doc(&[1, 2, 3]);
        set.apply(SetEdit::Place { track: 9, at: 1, stellys: true }).unwrap();
        assert_eq!((set.tracks[1].id, set.tracks[1].mine, set.tracks[1].open), (9, false, true));
        set.apply(SetEdit::Place { track: 2, at: 0, stellys: true }).unwrap();
        assert_eq!((set.tracks[0].id, set.tracks[0].mine, set.tracks[0].open), (2, false, true), "moved as it was");
        set.apply(SetEdit::Place { track: 8, at: 0, stellys: false }).unwrap();
        assert!(set.tracks[0].mine, "by hand it is the person's");
        let old: SetEdit = serde_json::from_str(r#"{"edit":"place","track":5,"at":1}"#).unwrap();
        assert_eq!(old, SetEdit::Place { track: 5, at: 1, stellys: false });
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"edit":"place","track":5,"at":1}"#);
    }

    #[test]
    fn a_fine_transition_is_forgotten_once_its_tracks_part() {
        let mut set = doc(&[1, 2, 3]);
        set.apply(SetEdit::Fine { from: 2, to: 3, fine: true }).unwrap();
        // A swap: 9 in for 3.
        set.apply(SetEdit::Place { track: 9, at: 2, stellys: false }).unwrap();
        set.apply(SetEdit::Remove { track: 3 }).unwrap();
        assert!(set.fine.is_empty());
        // Neighbours again, it is not fine by itself.
        set.apply(SetEdit::Place { track: 3, at: 2, stellys: false }).unwrap();
        assert!(!set.is_fine(2, 3));
    }

    fn doc(ids: &[i64]) -> SetDoc {
        let tracks: Vec<SetTrack> = ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect();
        let ways = ids.windows(2).map(|pair| way(pair[1], 200.0, 0.0)).collect();
        SetDoc {
            id: 1,
            name: "Friday".into(),
            plan: MixPlan { tracks: ids.to_vec(), ways, ..MixPlan::default() },
            tracks,
            ..SetDoc::default()
        }
    }

    fn way(to: i64, out: f64, into: f64) -> MixWay {
        MixWay { to, out_at: (out, out + 15.0), into_at: (into, into + 15.0), ..MixWay::default() }
    }

    #[test]
    fn a_slot_starts_and_ends_at_unix_times() {
        let slot = Slot { date: Some("2026-12-14".into()), start: 23 * 60, end: 2 * 60, utc_offset: 60 };
        let start = days_of("2026-12-14").unwrap() * 86_400 + 22 * 3600;
        assert_eq!(slot.starts_at(), Some(start));
        assert_eq!(slot.ends_at(), Some(start + 3 * 3600));
        assert_eq!(Slot { date: None, ..slot }.starts_at(), None);
    }

    #[test]
    fn a_slot_crossing_midnight_lasts_until_the_next_day() {
        let slot = Slot { date: Some("2026-12-14".into()), start: 23 * 60, end: 2 * 60, utc_offset: 60 };
        assert_eq!(slot.length(), 180);
        // 2026-12-15 00:30 at UTC+1 is 2026-12-14 23:30 UTC.
        let midnight = days_of("2026-12-15").unwrap() * 86_400;
        let half_past = midnight + 30 * 60 - 60 * 60;
        assert_eq!(slot.minute_at(half_past), Some(90));
        assert_eq!(slot.minute_at(half_past - 3 * 3600), None);
        assert_eq!(slot.minute_at(half_past + 90 * 60), None, "past the end");
        let undated = Slot { date: None, ..slot.clone() };
        assert_eq!(undated.minute_at(half_past), None);
        // Without a day, now is placed on tonight's slot or last night's.
        assert_eq!(undated.minute_now(half_past), Some(90));
        assert_eq!(undated.minute_now(half_past - 2 * 3600 - 30 * 60), None, "22:00");
        assert_eq!(undated.minute_now(half_past + 2 * 3600), None, "02:30");
        assert_eq!(undated.minute_now(half_past - 90 * 60), Some(0), "23:00");
        assert_eq!(slot.minute_now(half_past), Some(90));
    }

    /// A warm-up slot's curve starts low and rises slowly, never peaking;
    /// peak time stays high; a closing one winds down.
    #[test]
    fn a_warm_up_rises_slowly_and_never_peaks() {
        let along = |shape| (0..=20).map(|step| Curve::preset(shape).at(step as f32 / 20.0)).collect::<Vec<f32>>();
        let warm = along(Shape::WarmUp);
        assert!(warm.windows(2).all(|pair| pair[1] >= pair[0]), "rising: {warm:?}");
        assert!(warm[0] <= 0.25 && warm[20] <= 0.5, "low, and no peak: {warm:?}");
        assert!(along(Shape::PeakTime).iter().all(|&e| e >= 0.65));
        let closing = along(Shape::Closing);
        assert!(closing.windows(2).all(|pair| pair[1] <= pair[0]) && closing[20] < closing[0] - 0.3, "{closing:?}");
        assert_eq!(serde_json::to_string(&Shape::WarmUp).unwrap(), "\"warm-up\"");
        assert_eq!(serde_json::from_str::<Shape>("\"peak-time\"").unwrap(), Shape::PeakTime);
    }

    #[test]
    fn presets_have_three_to_seven_points_and_stay_in_range() {
        for shape in Shape::ALL {
            let curve = Curve::preset(shape);
            assert!(curve.is_valid(), "{shape:?}");
            for step in 0..=100 {
                let e = curve.at(step as f32 / 100.0);
                assert!((0.0..=1.0).contains(&e));
            }
        }
        assert_eq!(Shape::default(), Shape::WarmUpPeakClose);
        assert_eq!(serde_json::to_string(&Shape::BuildAllNight).unwrap(), "\"build-all-night\"");
    }

    #[test]
    fn the_curve_passes_through_its_points_and_is_smooth_between() {
        let mut curve = Curve::preset(Shape::TwoPeaks);
        for &(x, e) in &curve.points {
            assert!((curve.at(x) - e).abs() < 1e-5);
        }
        // Never beyond the handles either side, so a peak is not a bulge.
        for pair in curve.points.windows(2) {
            let (low, high) = (pair[0].1.min(pair[1].1), pair[0].1.max(pair[1].1));
            for step in 1..10 {
                let x = pair[0].0 + (pair[1].0 - pair[0].0) * step as f32 / 10.0;
                assert!(curve.at(x) >= low - 1e-5 && curve.at(x) <= high + 1e-5);
            }
        }
        // No jump: neighbouring samples are close.
        for step in 0..1000 {
            let (a, b) = (curve.at(step as f32 / 1000.0), curve.at((step + 1) as f32 / 1000.0));
            assert!((a - b).abs() < 0.02);
        }
        assert_eq!(curve.at(-1.0), curve.points[0].1);
        // A handle stays between its neighbours.
        curve.set_point(1, 0.9, 2.0);
        assert!(curve.points[1].0 < curve.points[2].0);
        assert_eq!(curve.points[1].1, 1.0);
        assert!(curve.is_valid());
    }

    #[test]
    fn moving_a_track_makes_it_an_anchor_and_bumps_the_revision() {
        let mut set = doc(&[1, 2, 3]);
        set.apply(SetEdit::Move { track: 2, to_minute: 75 }).unwrap();
        assert_eq!(set.revision, 1);
        assert_eq!(set.tracks[1].asked_at, Some(75));
        assert!(set.tracks[1].mine);
        assert_eq!(set.crate_tracks, vec![CrateEntry { track: 2, anchor: Some(75) }]);
        assert!(set.plan.ways.is_empty(), "the ways into and out of it are dropped");
        assert_eq!(set.apply(SetEdit::Move { track: 9, to_minute: 5 }), Err("not in the set"));
        assert_eq!(set.revision, 1, "a refused edit changes nothing");
    }

    #[test]
    fn my_tracks_refusals_say_my_tracks() {
        let mut set = doc(&[1, 2]);
        set.apply(SetEdit::CrateAdd { track: 5, anchor: None }).unwrap();
        assert_eq!(set.apply(SetEdit::CrateAdd { track: 5, anchor: None }), Err("already in My tracks"));
        assert_eq!(set.apply(SetEdit::CrateRemove { track: 9 }), Err("not in My tracks"));
        assert_eq!(set.apply(SetEdit::CratePin { track: 9, anchor: None }), Err("not in My tracks"));
    }

    #[test]
    fn removing_a_track_drops_its_ways() {
        let mut set = doc(&[1, 2, 3, 4]);
        set.seams = vec![2, 3];
        set.apply(SetEdit::Remove { track: 2 }).unwrap();
        assert_eq!(set.plan.tracks, vec![1, 3, 4]);
        assert_eq!(set.plan.ways.iter().map(|way| way.to).collect::<Vec<_>>(), vec![4]);
        assert_eq!(set.seams, vec![1, 2], "the runs still start at the same tracks");
        let mut set = doc(&[1, 2, 3]);
        set.apply(SetEdit::Place { track: 3, at: 0, stellys: false }).unwrap();
        assert_eq!(set.plan.tracks, vec![3, 1, 2]);
        // 1 into 2 is still next to each other; nothing leads into 3 or 1 now.
        assert_eq!(set.plan.ways.iter().map(|way| way.to).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn replace_restores_a_whole_document() {
        let mut set = doc(&[1, 2, 3]);
        let before = set.clone();
        set.apply(SetEdit::Rename { name: "Saturday".into() }).unwrap();
        set.apply(SetEdit::Remove { track: 1 }).unwrap();
        set.apply(SetEdit::Replace { doc: Box::new(before.clone()), whole: true }).unwrap();
        assert_eq!(set.revision, 3);
        assert_eq!(SetDoc { revision: 0, ..set }, before);
    }

    #[test]
    fn a_vibe_counts_with_words_at_some_strength_on_a_set_from_the_library() {
        let words = vec!["deep".to_string()];
        let mut doc = SetDoc { vibe: Some(Vibe { words: words.clone(), strength: 0.5 }), ..SetDoc::default() };
        assert!(doc.vibe_counts());
        doc.crate_only = true;
        assert!(!doc.vibe_counts(), "My tracks only");
        doc.crate_only = false;
        doc.vibe = Some(Vibe { words: words.clone(), strength: 0.0 });
        assert!(!doc.vibe_counts(), "at no strength");
        doc.vibe = Some(Vibe { words: Vec::new(), strength: 1.0 });
        assert!(!doc.vibe_counts(), "no words");
        doc.vibe = None;
        assert!(!doc.vibe_counts());
    }

    #[test]
    fn a_vibe_is_tidied_refused_when_too_long_and_left_out_when_none() {
        let mut set = doc(&[1, 2]);
        assert!(serde_json::to_value(&set).unwrap().get("vibe").is_none());
        let asked = Vibe { words: vec![" dark ".into(), "hypnotic".into(), "".into(), "Dark".into(), "90s French house".into()], strength: 0.75 };
        set.apply(SetEdit::Vibe { vibe: Some(asked) }).unwrap();
        assert_eq!(set.vibe, Some(Vibe { words: vec!["dark".into(), "hypnotic".into(), "90s French house".into()], strength: 0.75 }));
        assert_eq!(set.revision, 1);
        let nine = Vibe { words: (0..9).map(|i| format!("word {i}")).collect(), strength: 0.5 };
        assert_eq!(set.apply(SetEdit::Vibe { vibe: Some(nine) }), Err("a vibe is at most 8 words"));
        let long = Vibe { words: vec!["a".repeat(61)], strength: 0.5 };
        assert_eq!(set.apply(SetEdit::Vibe { vibe: Some(long) }), Err("a vibe's words are at most 60 characters"));
        assert_eq!(set.apply(SetEdit::Vibe { vibe: Some(Vibe { words: vec!["deep".into()], strength: 1.5 }) }), Err("a vibe's strength is 0 to 1"));
        assert_eq!(set.revision, 1, "refused: unchanged");
        for strength in [0.0, 1.0] {
            set.apply(SetEdit::Vibe { vibe: Some(Vibe { words: vec!["a".repeat(60)], strength }) }).unwrap();
            assert_eq!(set.vibe.as_ref().unwrap().strength, strength);
        }
        set.apply(SetEdit::Vibe { vibe: Some(Vibe { words: vec!["  ".into()], strength: 0.5 }) }).unwrap();
        assert_eq!(set.vibe, None, "no words is no vibe");
        let read: Vibe = serde_json::from_str(r#"{"words":["deep"]}"#).unwrap();
        assert_eq!(read.strength, 0.5);
        let edit: SetEdit = serde_json::from_str(r#"{"edit":"vibe","vibe":{"words":["deep"],"strength":0.5}}"#).unwrap();
        assert_eq!(edit, SetEdit::Vibe { vibe: Some(Vibe { words: vec!["deep".into()], strength: 0.5 }) });
        let old: SetDoc = serde_json::from_str(r#"{"id":4,"name":"Old"}"#).unwrap();
        assert!(old.vibe.is_none() && old.built_vibe.is_none());
    }

    #[test]
    fn an_undo_from_an_app_that_knows_no_vibe_keeps_it() {
        let mut set = doc(&[1, 2, 3]);
        let before = set.clone();
        set.apply(SetEdit::Vibe { vibe: Some(Vibe { words: vec!["deep".into()], strength: 0.5 }) }).unwrap();
        set.built_vibe = set.vibe.clone();
        set.apply(SetEdit::Remove { track: 3 }).unwrap();
        let old: SetEdit = serde_json::from_value(serde_json::json!({"edit": "replace", "doc": before})).unwrap();
        set.apply(old).unwrap();
        assert_eq!(set.tracks.len(), 3);
        assert_eq!(set.vibe.as_ref().map(|vibe| vibe.words.clone()), Some(vec!["deep".to_string()]));
        assert!(set.built_vibe.is_some());
        set.apply(SetEdit::Replace { doc: Box::new(before.clone()), whole: true }).unwrap();
        assert_eq!((set.vibe.clone(), set.built_vibe.clone()), (None, None));
        assert!(serde_json::to_value(SetEdit::Replace { doc: Box::new(before), whole: false }).unwrap().get("whole").is_none());
    }

    #[test]
    fn closeness_is_spreads_above_the_space_on_a_scale_of_four() {
        assert_eq!(closeness_of(0.0), 0.5);
        assert_eq!(closeness_of(-1.0), OFF_VIBE_BELOW);
        assert_eq!(closeness_of(2.0), 1.0);
        assert_eq!((closeness_of(9.0), closeness_of(-3.0)), (1.0, 0.0));
    }

    #[test]
    fn starts_follow_the_mix_out_points() {
        let mut set = doc(&[1, 2, 3]);
        set.plan.ways = vec![way(2, 200.0, 20.0), way(3, 180.0, 0.0)];
        // Each track starts at the middle of the transition into it.
        assert_eq!(starts(&set), vec![0.0, 207.5, 180.0 + 187.5]);
        // A cut has no way: the track's own length, else the unknown one.
        set.plan.ways.remove(0);
        set.lengths = vec![Some(100.0), None, None];
        assert_eq!(starts(&set)[..2], [0.0, 100.0]);
        set.plan.ways.clear();
        assert_eq!(starts(&set), vec![0.0, 100.0, 100.0 + UNKNOWN_LENGTH]);
        set.plan.ways = vec![way(3, 180.0, 0.0)];
        assert_eq!(starts(&set), vec![0.0, 100.0, 100.0 + 187.5]);
    }

    #[test]
    fn starts_agree_with_the_dj_views_spans() {
        use crate::api::MixCue;
        use crate::session::MixSegment;
        let mut set = doc(&[1, 2, 3]);
        set.plan.ways = vec![way(2, 200.0, 20.0), way(3, 180.0, 5.0)];
        // The stream as a render lays it out: transitions at the way's seconds from each track's own zero.
        let mut cues = Vec::new();
        let mut zero = 0.0;
        for (i, row) in set.tracks.iter().enumerate() {
            let way = set.plan.ways.get(i);
            let transition = way.map(|w| (zero + w.out_at.0, zero + w.out_at.1));
            let enters = if i == 0 { 0.0 } else { cues.last().and_then(|c: &MixCue| c.transition).unwrap().0 };
            cues.push(MixCue { track_id: row.id, enters, leaves: 0.0, transition, swap: None, own: None });
            if let Some(w) = way {
                zero += w.out_at.0 - w.into_at.0;
            }
        }
        let segment = MixSegment { seconds: 10_000.0, cues, ..MixSegment::default() };
        let spans: Vec<f64> = segment.spans().iter().map(|span| span.0).collect();
        assert_eq!(starts(&set), spans);
    }

    #[test]
    fn a_set_without_a_slot_reads_and_starts_from_zero() {
        let set: SetDoc = serde_json::from_str(r#"{"id":4,"name":"Old mix","tracks":[{"id":7},{"id":8}]}"#).unwrap();
        assert!(set.slot.is_none() && set.curve.is_none() && set.seams.is_empty());
        assert!(set.built_curve.is_none() && set.fine.is_empty());
        assert_eq!(starts(&set), vec![0.0, UNKNOWN_LENGTH]);
        let edit: SetEdit = serde_json::from_str(r#"{"edit":"crate-only","on":true}"#).unwrap();
        assert_eq!(edit, SetEdit::CrateOnly { on: true });
    }

    fn timed(lengths: &[f64], start: u16, end: u16) -> SetDoc {
        let ids: Vec<i64> = (1..=lengths.len() as i64).collect();
        let mut set = doc(&ids);
        set.plan.ways.clear();
        set.lengths = lengths.iter().map(|&l| Some(l)).collect();
        set.slot = Some(Slot { date: None, start, end, utc_offset: 0 });
        set
    }

    #[test]
    fn a_note_is_kept_at_a_minute_with_words_done_and_removed_each_one_edit() {
        let mut set = timed(&[1200.0; 3], 22 * 60, 23 * 60);
        set.apply(SetEdit::NoteAdd { minute: 30, text: Some("  too long a blend ".into()) }).unwrap();
        set.apply(SetEdit::NoteAdd { minute: 12, text: Some("   ".into()) }).unwrap();
        assert_eq!(set.notes, vec![
            Note { id: 2, minute: 12, text: None, done: false },
            Note { id: 1, minute: 30, text: Some("too long a blend".into()), done: false },
        ]);
        assert_eq!(set.revision, 2);
        set.apply(SetEdit::NoteDone { id: 1, done: true }).unwrap();
        assert!(set.notes[1].done);
        assert_eq!(open_notes(&set).iter().map(|note| note.id).collect::<Vec<_>>(), vec![2]);
        set.apply(SetEdit::NoteRemove { id: 2 }).unwrap();
        assert_eq!(set.notes.len(), 1);
        assert_eq!(set.apply(SetEdit::NoteRemove { id: 9 }), Err("no such note"));
        assert_eq!(set.apply(SetEdit::NoteDone { id: 9, done: true }), Err("no such note"));
        assert_eq!(set.apply(SetEdit::NoteAdd { minute: 5, text: Some("a".repeat(201)) }), Err("a note is at most 200 characters"));
        set.apply(SetEdit::NoteAdd { minute: 5, text: Some("a".repeat(200)) }).unwrap();
        assert_eq!(set.notes.iter().map(|note| note.id).max(), Some(2), "ids are max + 1, so a removed id comes back");
        assert_eq!(set.notes[0].id, 2, "the next note added took the removed id");
        while set.notes.len() < NOTES_MOST {
            set.apply(SetEdit::NoteAdd { minute: 1, text: None }).unwrap();
        }
        assert_eq!(set.apply(SetEdit::NoteAdd { minute: 1, text: None }), Err("a set keeps at most 200 notes"));
        let edit: SetEdit = serde_json::from_str(r#"{"edit":"note-add","minute":7}"#).unwrap();
        assert_eq!(edit, SetEdit::NoteAdd { minute: 7, text: None });
        assert_eq!(serde_json::to_string(&SetEdit::NoteDone { id: 1, done: true }).unwrap(), r#"{"edit":"note-done","id":1,"done":true}"#);
        assert_eq!(serde_json::to_string(&Note { id: 1, minute: 3, text: None, done: false }).unwrap(), r#"{"id":1,"minute":3}"#);
        let old: SetDoc = serde_json::from_str(r#"{"id":4,"name":"Old"}"#).unwrap();
        assert!(old.notes.is_empty());
        assert!(serde_json::to_value(SetDoc::default()).unwrap().get("notes").is_none());
    }

    #[test]
    fn a_note_past_the_end_of_the_set_and_its_slot_is_refused() {
        // A 60-minute slot and a set playing 100 minutes: notes up to minute 100.
        let mut long = timed(&[1200.0; 5], 22 * 60, 23 * 60);
        long.apply(SetEdit::NoteAdd { minute: 100, text: None }).unwrap();
        assert_eq!(long.apply(SetEdit::NoteAdd { minute: 101, text: None }), Err(PAST_THE_END));
        // A short set in a long slot: up to the slot's end and its slack.
        let mut short = timed(&[600.0], 22 * 60, 23 * 60);
        short.apply(SetEdit::NoteAdd { minute: 65, text: None }).unwrap();
        assert_eq!(short.apply(SetEdit::NoteAdd { minute: 66, text: None }), Err(PAST_THE_END));
        assert_eq!(short.revision, 1, "refused: unchanged");
        // Kept, not clamped, when the slot is shortened under it.
        short.apply(SetEdit::Slot { slot: Some(Slot { date: None, start: 22 * 60, end: 22 * 60 + 30, utc_offset: 0 }) }).unwrap();
        assert_eq!(short.notes[0].minute, 65);
    }

    #[test]
    fn an_undo_from_an_app_that_knows_no_notes_keeps_them() {
        let mut set = doc(&[1, 2, 3]);
        let before = set.clone();
        set.apply(SetEdit::NoteAdd { minute: 0, text: Some("intro too long".into()) }).unwrap();
        let old: SetEdit = serde_json::from_value(serde_json::json!({"edit": "replace", "doc": before})).unwrap();
        set.apply(old).unwrap();
        assert_eq!(set.notes.len(), 1);
        set.apply(SetEdit::Replace { doc: Box::new(before), whole: true }).unwrap();
        assert!(set.notes.is_empty(), "this app's undo takes it back");
    }

    #[test]
    fn a_set_says_how_short_or_over_its_slot_it_is() {
        let fits = timed(&[1200.0; 3], 22 * 60, 23 * 60);
        assert_eq!(played_seconds(&fits), 3600.0);
        assert_eq!(fit(&fits), Fit::default());
        assert_eq!(fit(&timed(&[900.0; 3], 22 * 60, 23 * 60)), Fit { short_by: Some(15), over_by: None });
        assert_eq!(fit(&timed(&[1195.0; 3], 22 * 60, 23 * 60)), Fit::default(), "under a minute short is not short");
        // The last may come in after the end, as a build ends a night.
        assert_eq!(fit(&timed(&[1500.0; 4], 22 * 60, 23 * 60)), Fit::default());
        assert_eq!(fit(&timed(&[1500.0; 5], 22 * 60, 23 * 60)), Fit { short_by: None, over_by: Some(65) });
    }

    #[test]
    fn a_set_without_a_slot_or_tracks_has_no_fit() {
        assert_eq!(fit(&SetDoc { slot: None, ..timed(&[60.0], 22 * 60, 23 * 60) }), Fit::default());
        let empty = timed(&[], 22 * 60, 23 * 60);
        assert_eq!((played_seconds(&empty), fit(&empty)), (0.0, Fit::default()));
    }

    #[test]
    fn my_tracks_are_the_crates_and_the_rows_kept_by_hand() {
        let mut set = doc(&[1, 2, 3, 4]);
        set.crate_tracks = vec![CrateEntry { track: 1, anchor: None }, CrateEntry { track: 7, anchor: None }];
        set.tracks[0].mine = true; // a loose crate track the build placed
        set.tracks[1].open = false; // locked
        set.tracks[2].mine = true; // put there by hand
        assert_eq!([1, 2, 3, 4, 7, 8].map(|id| set.is_mine(id)), [true, true, true, false, true, false]);
    }

    #[test]
    fn anchors_left_outside_a_shortened_slot_are_listed() {
        let mut set = doc(&[1, 2, 3]);
        set.slot = Some(Slot { date: None, start: 22 * 60, end: 2 * 60, utc_offset: 0 });
        set.apply(SetEdit::CrateAdd { track: 7, anchor: Some(200) }).unwrap();
        set.apply(SetEdit::CrateAdd { track: 8, anchor: Some(110) }).unwrap();
        set.apply(SetEdit::CrateAdd { track: 9, anchor: Some(124) }).unwrap();
        set.apply(SetEdit::Move { track: 2, to_minute: 150 }).unwrap();
        assert!(outside_the_slot(&set).is_empty());
        // Shortened to end at midnight: allowed, nothing clamped, both said by minute.
        set.apply(SetEdit::Slot { slot: Some(Slot { date: None, start: 22 * 60, end: 0, utc_offset: 0 }) }).unwrap();
        assert_eq!(outside_the_slot(&set), vec![(2, 150), (7, 200)], "124 is within the five minutes past the end");
        assert_eq!(set.crate_tracks.iter().find(|e| e.track == 7).unwrap().anchor, Some(200));
    }

    #[test]
    fn a_track_that_doesnt_fit_is_forgotten_once_it_leaves_the_crate_or_is_placed() {
        let mut set = doc(&[1, 2]);
        set.crate_tracks = [7, 8, 9].map(|track| CrateEntry { track, anchor: None }).to_vec();
        set.doesnt_fit = vec![7, 8, 9];
        assert_eq!(without_a_place(&set), [7, 8, 9]);
        set.apply(SetEdit::CrateRemove { track: 7 }).unwrap();
        set.apply(SetEdit::Place { track: 8, at: 0, stellys: false }).unwrap();
        set.apply(SetEdit::CratePin { track: 9, anchor: Some(30) }).unwrap();
        assert!(set.doesnt_fit.is_empty());
        set.doesnt_fit = vec![2];
        assert!(without_a_place(&set).is_empty(), "in the set all the same");
    }

    /// Five tracks in one run, each mixed out at 180 to 190 s of itself into
    /// the next at 0 to 10.
    fn five() -> SetDoc {
        let ways = (2..=5).map(|to| MixWay { to, out_at: (180.0, 190.0), into_at: (0.0, 10.0), ..MixWay::default() }).collect();
        SetDoc {
            tracks: (1..=5).map(|id| SetTrack { id, ..SetTrack::default() }).collect(),
            plan: MixPlan { tracks: (1..=5).collect(), ways, ..MixPlan::default() },
            lengths: vec![Some(200.0); 5],
            slot: Some(Slot { date: None, start: 20 * 60, end: 21 * 60, utc_offset: 0 }),
            ..SetDoc::default()
        }
    }

    fn runs(doc: &SetDoc) -> Vec<Vec<i64>> {
        render_runs(doc).into_iter().map(|run| run.tracks).collect()
    }

    /// At a cut the silences of the two tracks are left out, and the clock
    /// says so: the set's times are those of the streams rendered.
    #[test]
    fn a_cut_leaves_the_silences_out() {
        let music = |track, starts, ends| Music { track, starts, ends, whole: false };
        let mut doc = five();
        doc.plan.ways.remove(2);
        let before = plays_at(&doc);
        assert_eq!(runs(&doc), vec![vec![1, 2, 3], vec![4, 5]], "a cut into 4");
        doc.music = vec![music(3, 2.0, 190.0), music(4, 3.05, 200.0), music(5, 0.1, 199.9)];
        let after = plays_at(&doc);
        assert_eq!(after[..3], before[..3], "3 is mixed into, so its own silent start is not cut");
        assert!((after[3] - (before[3] - 9.7)).abs() < 1e-9, "a breath after 3 has ended: {}", after[3]);
        assert!((after[4] - (before[4] - 9.7 - 3.0)).abs() < 1e-9, "and 4 without its silent start: {}", after[4]);
        assert!((played_seconds(&doc) - after[4] - 200.0).abs() < 1e-9, "5 has next to none");
        assert!(silences(&doc).is_empty());

        // Never into a way: 3's last phrase is mixed into until 195.
        doc.music = vec![music(3, 0.0, 190.0)];
        doc.plan.ways[1].into_at = (180.0, 195.0);
        assert_eq!(part(&doc, 2), (0.0, 195.0));
    }

    #[test]
    fn a_track_alone_is_rendered_only_for_its_silences_and_a_silence_left_is_said() {
        let mut doc = five();
        doc.plan.ways.clear();
        let alone = |doc: &SetDoc| render_runs(doc).iter().map(|run| is_rendered(doc, run)).collect::<Vec<_>>();
        assert_eq!(alone(&doc), [false; 5]);
        doc.music = vec![Music { track: 2, starts: 0.0, ends: 196.0, whole: false }, Music { track: 3, starts: 1.5, ends: 200.0, whole: true }];
        assert_eq!(alone(&doc), [false, true, false, false, false]);
        let left = |doc: &SetDoc| silences(doc).into_iter().map(|(from, to, seconds)| (from, to, (seconds * 10.0).round())).collect::<Vec<_>>();
        assert_eq!(left(&doc), vec![(2, 3, 18.0)], "3 can't be rendered");
        doc.music[0].whole = true;
        assert_eq!(left(&doc), vec![(2, 3, 55.0)]);
        // An older app reads the set without them.
        assert!(!serde_json::to_string(&five()).unwrap().contains("music"));
    }

    /// A slow fade counts as silence from where the server says the music ends.
    /// Cut out of there it is left out; what is still heard of it is counted
    /// only at a cut, and only of a track that can't be rendered.
    #[test]
    fn a_slow_fade_before_a_cut_is_left_out_or_counted_as_silence() {
        let mut doc = five();
        doc.plan.ways.remove(2);
        // Five seconds of fade, too quiet to be music.
        let faded = |whole| vec![Music { track: 3, starts: 0.0, ends: 195.0, whole }];
        doc.music = faded(false);
        assert_eq!((silences(&doc), part(&doc, 2)), (vec![], (0.0, 195.3)));
        doc.music = faded(true);
        assert_eq!(silences(&doc), vec![(3, 4, 5.0)]);
        // Not measured, nothing is known of it: it is heard, and not counted.
        doc.music = vec![];
        assert_eq!((silences(&doc), part(&doc, 2)), (vec![], (0.0, 200.0)));
        // Nor is one under a way, which plays the track until it is out.
        let doc = SetDoc { music: faded(true), ..five() };
        assert_eq!(silences(&doc), vec![]);
    }

    #[test]
    fn a_gone_track_splits_its_run() {
        let with = |gone: &[i64]| SetDoc { gone: gone.to_vec(), ..five() };
        assert_eq!(runs(&with(&[])), [[1, 2, 3, 4, 5]]);
        assert_eq!(runs(&with(&[3])), [[1, 2], [4, 5]]);
        assert_eq!(render_runs(&with(&[3]))[1].ways.len(), 1, "no way into its first");
        assert_eq!(runs(&with(&[1])), [[2, 3, 4, 5]]);
        assert_eq!(runs(&with(&[5])), [[1, 2, 3, 4]]);
        assert_eq!(runs(&with(&[2, 3])), vec![vec![1], vec![4, 5]]);
        assert!(runs(&with(&[1, 2, 3, 4, 5])).is_empty());
        // Prep's clock is as planned; the night's closes up, the track
        // before playing to its end.
        assert_eq!(starts(&with(&[3])), starts(&five()));
        assert_eq!(plays_at(&with(&[3])), [0.0, 185.0, 380.0, 380.0, 565.0]);
    }

    #[test]
    fn starting_past_a_hole_plays_the_right_row() {
        let set = SetDoc { gone: vec![3], ..five() };
        let at = |minute: i64| {
            let start = starting(&set, 20 * 3_600 + minute * 60);
            (start.runs.iter().map(|run| run.tracks.clone()).collect::<Vec<_>>(), start.runs[0].tracks[start.at], start.locked)
        };
        assert_eq!(at(0), (vec![vec![1, 2], vec![4, 5]], 1, vec![1, 2, 4, 5]));
        assert_eq!(at(4), (vec![vec![1, 2], vec![4, 5]], 2, vec![2, 4, 5]));
        assert_eq!(at(7), (vec![vec![4, 5]], 4, vec![4, 5]));
        assert_eq!(at(10), (vec![vec![4, 5]], 5, vec![5]));
        let none = SetDoc { gone: (1..=5).collect(), ..five() };
        assert!(starting(&none, 20 * 3_600).runs.is_empty());
    }

    #[test]
    fn a_track_replaced_leaves_everything_else_where_it_was() {
        let mut set = five();
        set.seams = vec![2];
        set.tracks[2] = SetTrack { id: 3, open: false, asked_at: Some(20), ..SetTrack::default() };
        set.crate_tracks = vec![CrateEntry { track: 3, anchor: Some(20) }];
        set.fine = vec![(2, 3), (3, 4), (4, 5)];
        let way = |score| Some(MixWay { score, ..MixWay::default() });
        let new = set.replaced(3, 30, true, (way(0.6), way(0.7)), Some(210.0)).unwrap();
        assert_eq!(new.tracks.iter().map(|row| row.id).collect::<Vec<_>>(), [1, 2, 30, 4, 5]);
        assert!(new.tracks[2].mine && !new.tracks[2].open && new.tracks[2].asked_at == Some(20));
        assert_eq!((new.seams.as_slice(), new.lengths[2]), (&[2][..], Some(210.0)), "its run still starts at it");
        assert_eq!(new.crate_tracks, [CrateEntry { track: 30, anchor: Some(20) }]);
        assert_eq!(new.fine, [(2, 30), (30, 4), (4, 5)]);
        let score = |to: i64| new.plan.ways.iter().find(|way| way.to == to).map(|way| way.score);
        assert_eq!((score(30), score(4), new.plan.ways.len()), (Some(0.6), Some(0.7), 4));
        // With no ways given, only those beside it are left to plan.
        let new = set.replaced(3, 30, false, (None, None), None).unwrap();
        assert_eq!(new.plan.ways.iter().map(|way| way.to).collect::<Vec<_>>(), [2, 5]);
        assert_eq!(new.dropped_since(&set), [(2, 30), (30, 4)]);
        assert!(set.replaced(99, 30, false, (None, None), None).is_none() && set.replaced(3, 5, false, (None, None), None).is_none());
        // Set aside already, it is there once.
        set.crate_tracks.push(CrateEntry { track: 30, anchor: None });
        assert_eq!(set.replaced(3, 30, true, (None, None), None).unwrap().crate_tracks, [CrateEntry { track: 30, anchor: None }]);
    }
}
