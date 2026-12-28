//! What Discover suggests to one person, and why.
//!
//! Everything here is chosen from what they like and play, and says so: the
//! reason a suggestion gives is what chose it, never one found for it after.
//! What is near what they like is worked out once for the whole space, see
//! `Close`, as weighing every like against every track is too much for a
//! request.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use stelly_core::api::{Neighbour, Source, Why};
use stelly_core::db::TrackMeta;
use stelly_core::paths::{History, Navigator};
use stelly_core::styles::{Mask, Style};

/// How long a track liked is left before it is one forgotten, and how far
/// back `Source::Out` looks, in seconds.
pub const MONTH: i64 = 30 * 86_400;
/// How long Dig keeps from bringing back what it played, in seconds.
pub const HEARD_FOR: i64 = 90 * 86_400;
/// An artist comes back after this many others.
const APART: usize = 9;
/// How many tracks near what they like a source is drawn from: enough for
/// weeks of digging, and still near.
const DRAWN_FROM: usize = 4_000;
/// How far a day's draw may lift a track over a nearer one, as similarity.
pub const DRAW: f32 = 0.08;
/// The most played tracks that count with the likes as what they know best.
const PLAYED_MOST: usize = 100;
/// The likes and plays from which there is something to go by.
const ENOUGH: usize = 20;
/// How many tracks no longer among the most played are still gone by, before
/// all is weighed again: which those are changes with every listen.
const STALE: usize = 100;
/// How many of the map's tracks go behind a suggestion, as its sky.
const SKY: usize = 160;

/// What one person likes and plays, as Discover needs it.
#[derive(Clone, Debug, Default)]
pub struct Person {
    pub id: i64,
    pub history: History,
    /// When each track was liked, Unix seconds.
    pub liked_at: HashMap<i64, i64>,
    /// When each track last played for them.
    pub last: HashMap<i64, i64>,
    /// What Dig is not to bring: heard in it lately, or not for them.
    pub dug: HashSet<i64>,
    pub refused: HashSet<i64>,
    /// The albums out lately by artists they like, by id, the newest first,
    /// and the day each came out.
    pub released: Vec<(String, String)>,
}

impl Person {
    /// Whether there is too little to go by: a person who has just come, a
    /// track or two played or not.
    pub fn is_new(&self) -> bool {
        self.history.liked_albums.is_empty() && self.history.liked_tracks.len() + self.history.heard.len() < ENOUGH
    }

    /// The rows of the tracks they know best: those liked, then those most
    /// played; with few of either, those of the albums they like and those
    /// played once.
    fn anchors(&self, nav: &Navigator) -> Vec<usize> {
        let mut rows: Vec<usize> = self.best().iter().filter_map(|id| nav.index_of.get(id)).copied().collect();
        if rows.len() < ENOUGH {
            let mut seen: HashSet<usize> = rows.iter().copied().collect();
            let albums = nav.favourites(&self.history).into_iter().enumerate().filter(|(_, liked)| *liked).map(|(row, _)| row);
            let mut once: Vec<usize> = self.history.heard.keys().filter(|id| !self.refused.contains(id)).filter_map(|id| nav.index_of.get(id)).copied().collect();
            once.sort_unstable();
            rows.extend(albums.chain(once).filter(|row| seen.insert(*row)).take(PLAYED_MOST));
        }
        rows
    }

    /// Whether they like `track`, itself or as one of an album.
    fn likes(&self, track: &TrackMeta) -> bool {
        self.history.liked_tracks.contains(&track.track_id) || (!track.album_id.is_empty() && self.history.liked_albums.contains(&track.album_id))
    }

    fn best(&self) -> Vec<i64> {
        let mut played: Vec<(i64, u32)> = self.history.heard.iter().filter(|(id, &times)| times > 1 && !self.refused.contains(id)).map(|(&id, &times)| (id, times)).collect();
        played.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut anchors = self.history.liked_tracks.clone();
        let liked: HashSet<i64> = anchors.iter().copied().collect();
        anchors.extend(played.into_iter().map(|(id, _)| id).filter(|id| !liked.contains(id)).take(PLAYED_MOST));
        anchors
    }
}

/// How near every track of the space is to what one person knows best, and
/// to which three of them.
#[derive(Clone, Default)]
pub struct Close {
    /// Rows, those already weighed.
    anchors: Vec<usize>,
    /// Per row, the nearest three: how near, and which anchor, by its row.
    nearest: Vec<[(f32, u32); 3]>,
}

impl Close {
    /// Worked out for `person` over `nav`, going on from `before` where it
    /// only lacks a few: a new like is one pass over the space, not hundreds.
    pub fn of(nav: &Navigator, person: &Person, before: Option<&Close>) -> Close {
        let wanted = person.anchors(nav);
        let mut close = match before {
            // One no longer liked has to go from everywhere: started again.
            Some(before) if before.stands(nav, person, &wanted) => before.clone(),
            _ => Close { anchors: Vec::new(), nearest: vec![[(f32::NEG_INFINITY, u32::MAX); 3]; nav.space.n_tracks] },
        };
        let done: HashSet<usize> = close.anchors.iter().copied().collect();
        let mut sims = vec![0.0; nav.space.n_tracks];
        for &anchor in wanted.iter().filter(|row| !done.contains(row)) {
            nav.space.similarities_into(nav.space.row(anchor), &mut sims);
            // A song is not near itself, nor another release of it.
            sims[anchor] = f32::NEG_INFINITY;
            for &twin in nav.catalog.twins(anchor) {
                sims[twin] = f32::NEG_INFINITY;
            }
            for (nearest, &sim) in close.nearest.iter_mut().zip(&sims) {
                // As near, the first row: the same whichever came first.
                let nearer = |a: (f32, u32), b: (f32, u32)| a.0 > b.0 || (a.0 == b.0 && a.1 < b.1);
                let new = (sim, anchor as u32);
                if sim.is_finite() && nearer(new, nearest[2]) {
                    nearest[2] = new;
                    if nearer(nearest[2], nearest[1]) {
                        nearest.swap(1, 2);
                    }
                    if nearer(nearest[1], nearest[0]) {
                        nearest.swap(0, 1);
                    }
                }
            }
            close.anchors.push(anchor);
        }
        close
    }

    /// Whether it is what `person` likes and plays now.
    pub fn is_for(&self, nav: &Navigator, person: &Person) -> bool {
        let wanted = person.anchors(nav);
        let weighed: HashSet<usize> = self.anchors.iter().copied().collect();
        wanted.iter().all(|row| weighed.contains(row)) && self.stands(nav, person, &wanted)
    }

    /// Whether all that was weighed still counts: wanted, or a few played
    /// less than others by now, which they still like or play.
    fn stands(&self, nav: &Navigator, person: &Person, wanted: &[usize]) -> bool {
        let wanted: HashSet<usize> = wanted.iter().copied().collect();
        let left: Vec<&TrackMeta> = self.anchors.iter().filter(|row| !wanted.contains(row)).map(|&row| nav.catalog.get(row)).collect();
        left.len() <= STALE && left.iter().all(|track| !person.refused.contains(&track.track_id) && (person.history.heard.contains_key(&track.track_id) || person.likes(track)))
    }

    fn sim(&self, row: usize) -> f32 {
        self.nearest.get(row).map_or(f32::NEG_INFINITY, |nearest| nearest[0].0)
    }

    fn near(&self, nav: &Navigator, person: &Person, row: usize) -> Vec<Neighbour> {
        let nearest = self.nearest.get(row).copied().unwrap_or([(f32::NEG_INFINITY, u32::MAX); 3]);
        let found = nearest.iter().filter(|(sim, _)| sim.is_finite()).map(|&(_, anchor)| nav.catalog.get(anchor as usize)).map(|track| neighbour(track, person.likes(track)));
        found.collect()
    }
}

pub fn neighbour(track: &TrackMeta, liked: bool) -> Neighbour {
    Neighbour { id: track.track_id, title: track.title.clone(), at: track.x.zip(track.y), liked }
}

/// A track chosen, before the part of it to hear is looked up.
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub track: TrackMeta,
    pub why: Why,
    pub near: Vec<Neighbour>,
    pub around: Vec<(f32, f32)>,
}

/// What a source is asked with.
pub struct Ask<'a> {
    pub source: &'a Source,
    pub count: usize,
    /// What Dig has shown already, the latest last.
    pub before: &'a [i64],
    /// Which day it is: the draw is another each day, and the same all day.
    pub day: i64,
    pub now: i64,
}

/// A track's place in the day's draw, 0 to 1.
pub fn drawn(track: i64, person: i64, day: i64) -> f32 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (track, person, day).hash(&mut hasher);
    (hasher.finish() >> 40) as f32 / (1u64 << 24) as f32
}

/// The `count` tracks `ask` wants for `person`, each with what chose it.
pub fn pick(nav: &Navigator, person: &Person, close: &Close, styles: &HashMap<i64, Mask>, ask: &Ask) -> Vec<Picked> {
    let catalog = &nav.catalog;
    let id = |row: usize| catalog.get(row).track_id;
    // A song shown or refused is, whichever release of it was.
    let mut out = HashSet::new();
    for row in ask.before.iter().chain(&person.dug).chain(&person.refused).filter_map(|id| nav.index_of.get(id)) {
        out.insert(*row);
        out.extend(catalog.twins(*row));
    }
    let favourites = nav.favourites(&person.history);
    let known = |row: usize| favourites[row] || person.history.heard.contains_key(&id(row));
    let fresh = |row: usize| !catalog.is_blocked(row) && !karaoke(catalog.get(row)) && !out.contains(&row) && !known(row) && !catalog.twins(row).iter().any(|&twin| known(twin));
    let draw = |row: usize| drawn(id(row), person.id, ask.day);
    let best = |mut rows: Vec<(f32, usize)>| -> Vec<usize> {
        rows.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        rows.truncate(DRAWN_FROM);
        for (score, row) in &mut rows {
            *score += DRAW * draw(*row);
        }
        rows.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        rows.into_iter().map(|(_, row)| row).collect()
    };

    // Rows in the order wanted, and whether an artist may come back at once
    // when nothing else is left.
    let (rows, close_ranks): (Vec<usize>, bool) = match ask.source {
        Source::New => {
            let artists: HashSet<i64> = person.history.liked_artists.iter().copied().collect();
            let near = |theirs: bool| -> Vec<(f32, usize)> {
                let rows = (0..catalog.len()).filter(|&row| fresh(row) && artists.contains(&catalog.get(row).artist_id) == theirs);
                rows.map(|row| (close.sim(row), row)).filter(|(sim, _)| theirs || sim.is_finite()).collect()
            };
            // Two draws, or both halves would go through what they know in
            // the same order.
            let turns = |rows, day| in_turns(nav, person, close, rows, day);
            (alternated(turns(near(true), ask.day), turns(near(false), !ask.day)), false)
        }
        Source::Out => {
            let place: HashMap<&str, usize> = person.released.iter().enumerate().map(|(i, (album, _))| (album.as_str(), i)).collect();
            let mut rows: Vec<(usize, usize)> = (0..catalog.len()).filter(|&row| fresh(row)).filter_map(|row| Some((*place.get(catalog.get(row).album_id.as_str())?, row))).collect();
            rows.sort_unstable();
            (rows.into_iter().map(|(_, row)| row).collect(), true)
        }
        Source::Forgotten => {
            let long = |id: i64| person.last.get(&id).or(person.liked_at.get(&id)).is_none_or(|&at| at < ask.now - MONTH);
            let rows = person.history.liked_tracks.iter().filter(|&&id| long(id)).filter_map(|id| nav.index_of.get(id)).copied();
            let mut rows: Vec<usize> = rows.filter(|&row| !catalog.is_blocked(row) && !out.contains(&row)).collect();
            rows.sort_by(|&a, &b| draw(b).total_cmp(&draw(a)));
            (rows, true)
        }
        Source::Near { track } | Source::Like { track } => match nav.index_of.get(track) {
            Some(&seed) => {
                let sims = nav.space.similarities(nav.space.row(seed));
                let twins = catalog.twins(seed);
                let mut rows: Vec<usize> = (0..catalog.len()).filter(|&row| row != seed && !twins.contains(&row) && fresh(row)).collect();
                rows.sort_unstable_by(|&a, &b| sims[b].total_cmp(&sims[a]).then(a.cmp(&b)));
                rows.truncate(DRAWN_FROM);
                (rows, true)
            }
            None => (Vec::new(), true),
        },
        Source::Styles { styles: wanted } => {
            let wanted = stelly_core::styles::mask(wanted);
            let of = |row: usize| styles.get(&id(row)).is_some_and(|styles| styles & wanted != 0);
            let wanted = stelly_core::styles::of_mask(wanted);
            // A crowd's middle is what a style mostly sounds like: a start.
            let middle = |row: usize| nav.atlas.as_ref().and_then(|atlas| atlas.crowding.get(row)).copied().unwrap_or(0.0);
            let score = |row: usize| middle(row) + said(&catalog.get(row).genre, &wanted);
            (best((0..catalog.len()).filter(|&row| fresh(row) && of(row)).map(|row| (score(row), row)).collect()), false)
        }
        // A set's is `fitting`'s.
        Source::Set { .. } | Source::Other => (Vec::new(), false),
    };

    let mut picked = Vec::new();
    let mut lately: Vec<i64> = ask.before.iter().filter_map(|id| nav.index_of.get(id)).map(|&row| catalog.get(row).artist_id).collect();
    let mut taken = HashSet::new();
    // First with every artist kept apart, then, where that leaves too few
    // and the source has no more artists to give, without.
    for apart in [true, false] {
        if !apart && !close_ranks {
            break;
        }
        for &row in &rows {
            if picked.len() == ask.count {
                break;
            }
            let track = catalog.get(row);
            let recent = &lately[lately.len().saturating_sub(APART)..];
            if taken.contains(&row) || (apart && recent.contains(&track.artist_id)) {
                continue;
            }
            taken.insert(row);
            taken.extend(catalog.twins(row));
            lately.push(track.artist_id);
            picked.push(told(nav, person, close, styles, ask.source, row));
        }
    }
    let places: Vec<(f32, f32)> = catalog.visible().filter_map(|row| catalog.get(row).x.zip(catalog.get(row).y)).collect();
    for each in &mut picked {
        each.around = around(&places, each);
    }
    picked
}

/// How many tracks near one they know best are drawn from: past them it is
/// near in name only.
const EACH: usize = 40;

/// `rows`, each with how near it is to what they know best, so that each of
/// what they know best has its turn. The nearest of all first, the same few
/// tight corners of the space won every day: metal near metal, rain near
/// rain. Which comes first is the day's draw, those played more the likelier.
fn in_turns(nav: &Navigator, person: &Person, close: &Close, rows: Vec<(f32, usize)>, day: i64) -> Vec<usize> {
    let mut by_anchor: HashMap<u32, Vec<(f32, usize)>> = HashMap::new();
    for (sim, row) in rows {
        let anchor = close.nearest.get(row).map_or(u32::MAX, |nearest| nearest[0].1);
        by_anchor.entry(anchor).or_default().push((sim, row));
    }
    let id = |row: usize| nav.catalog.get(row).track_id;
    let mut turns: Vec<(f32, Vec<usize>)> = by_anchor
        .into_iter()
        .map(|(anchor, mut rows)| {
            rows.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            rows.truncate(EACH);
            for (sim, row) in &mut rows {
                *sim += DRAW * drawn(id(*row), person.id, day);
            }
            rows.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            let anchor = if anchor == u32::MAX { 0 } else { id(anchor as usize) };
            let plays = person.history.heard.get(&anchor).copied().unwrap_or(0);
            // A weighted draw: the root of an even one, the higher the
            // weight the nearer 1.
            let place = drawn(anchor, person.id, day.wrapping_mul(31)).powf(1.0 / (1.0 + (1.0 + plays as f32).ln()));
            (place, rows.into_iter().map(|(_, row)| row).collect())
        })
        .collect();
    turns.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let most = turns.iter().map(|(_, rows)| rows.len()).max().unwrap_or(0);
    (0..most).flat_map(|turn| turns.iter().filter_map(move |(_, rows)| rows.get(turn)).copied()).take(DRAWN_FROM).collect()
}

/// What the label's `genre` adds to what the model hears of `wanted`: the
/// two agreeing is the surest, and a genre far from it, metal heard as
/// techno, the least. More than any crowd's middle, which is a similarity.
pub fn said(genre: &str, wanted: &[Style]) -> f32 {
    let named = stelly_core::styles::named(&[genre.to_string()]);
    match () {
        _ if named.iter().any(|style| wanted.contains(style)) => 1.0,
        _ if named.is_empty() || named.iter().any(|style| wanted.iter().any(|one| one.kin(*style))) => 0.0,
        _ => -1.0,
    }
}

/// The songs without their singers: nobody's find.
pub fn karaoke(track: &TrackMeta) -> bool {
    [&track.genre, &track.artist, &track.title].iter().any(|said| said.to_lowercase().contains("karaok"))
}

/// `a` and `b` in turns, the rest of the longer after.
fn alternated(a: Vec<usize>, b: Vec<usize>) -> Vec<usize> {
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    let mut rows = Vec::new();
    loop {
        let (one, other) = (a.next(), b.next());
        if one.is_none() && other.is_none() {
            return rows;
        }
        rows.extend(one);
        rows.extend(other);
    }
}

/// A row chosen from `source`, with what chose it.
fn told(nav: &Navigator, person: &Person, close: &Close, styles: &HashMap<i64, Mask>, source: &Source, row: usize) -> Picked {
    let track = nav.catalog.get(row).clone();
    let mut near = close.near(nav, person, row);
    let why = match source {
        Source::New if person.history.liked_artists.contains(&track.artist_id) => Why::ArtistYouLike { artist: track.artist.clone() },
        Source::New | Source::Set { .. } | Source::Other => Why::Sounds,
        Source::Out => Why::Released { on: person.released.iter().find(|(album, _)| *album == track.album_id).map(|(_, on)| on.clone()).unwrap_or_default() },
        Source::Forgotten => Why::Liked { since: person.liked_at.get(&track.track_id).copied() },
        Source::Near { track: seed } | Source::Like { track: seed } => match nav.index_of.get(seed) {
            Some(&seed) => {
                let seed = nav.catalog.get(seed);
                near.retain(|each| each.id != seed.track_id);
                near.insert(0, neighbour(seed, person.likes(seed)));
                near.truncate(3);
                Why::CloseTo { title: seed.title.clone() }
            }
            None => Why::Sounds,
        },
        Source::Styles { styles: wanted } => {
            let its = styles.get(&track.track_id).copied().unwrap_or(0);
            Why::Style { style: wanted.iter().copied().find(|style| its & style.bit() != 0).unwrap_or(Style::Dance) }
        }
    };
    Picked { track, why, near, around: Vec::new() }
}

/// The track at `row`, chosen by a station or a radio: why it is one for
/// `person`, as far as that is known.
pub fn known(nav: &Navigator, person: &Person, close: &Close, row: usize) -> Picked {
    let track = nav.catalog.get(row).clone();
    let why = match () {
        _ if person.likes(&track) => Why::Yours,
        _ if person.history.liked_artists.contains(&track.artist_id) => Why::ArtistYouLike { artist: track.artist.clone() },
        _ => Why::Sounds,
    };
    Picked { near: close.near(nav, person, row), track, why, around: Vec::new() }
}

/// Some of the map's tracks around a suggestion and those it is near, the
/// same each time it is asked.
pub fn around(places: &[(f32, f32)], picked: &Picked) -> Vec<(f32, f32)> {
    let named: Vec<(f32, f32)> = picked.track.x.zip(picked.track.y).into_iter().chain(picked.near.iter().filter_map(|near| near.at)).collect();
    if named.is_empty() {
        return Vec::new();
    }
    let ends = |of: fn(&(f32, f32)) -> f32| {
        let (low, high) = named.iter().map(of).fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), v| (low.min(v), high.max(v)));
        // Never so close that a lone track has an empty sky.
        let margin = ((high - low) * 0.35).max(0.4);
        (low - margin, high + margin)
    };
    let (x, y) = (ends(|at| at.0), ends(|at| at.1));
    let inside: Vec<(f32, f32)> = places.iter().copied().filter(|at| at.0 >= x.0 && at.0 <= x.1 && at.1 >= y.0 && at.1 <= y.1).collect();
    let step = inside.len().div_ceil(SKY).max(1);
    inside.into_iter().step_by(step).collect()
}

/// How long a part is heard, seconds.
const HEARD: f64 = 30.0;
/// What a drop must have after it to be the one started by.
const AFTER_DROP: f64 = 26.0;
/// How many bars before a drop the part starts.
const BARS_BEFORE: usize = 4;

/// The part of a track to hear, and whether it starts by a drop: four bars
/// before the first drop with room after it, else the loudest stretch by its
/// waveform, `peaks` as `/api/mix/peaks` gives it, else from a third in.
pub fn excerpt(drops: &[f64], bars: &[f64], peaks: Option<&[u8]>, seconds: f64) -> (f64, f64, bool) {
    let part = |from: f64, drop: bool| {
        let from = from.min(seconds - HEARD).max(0.0);
        (from, (from + HEARD).min(seconds), drop)
    };
    if let Some(&drop) = drops.iter().find(|&&drop| drop + AFTER_DROP <= seconds) {
        let bar = bars.partition_point(|&bar| bar < drop - 0.05);
        let from = bar.checked_sub(BARS_BEFORE).and_then(|bar| bars.get(bar)).copied().unwrap_or(drop - 8.0);
        return part(from, true);
    }
    let columns: Vec<f64> = peaks.unwrap_or_default().as_chunks::<2>().0.iter().map(|[_, rms]| f64::from(*rms)).collect();
    let wide = (columns.len() as f64 * HEARD / seconds.max(1.0)).round() as usize;
    if wide > 0 && wide < columns.len() {
        let mut sum: f64 = columns[..wide].iter().sum();
        let mut best = (sum, 0);
        for start in 1..=columns.len() - wide {
            sum += columns[start + wide - 1] - columns[start - 1];
            if sum > best.0 + 1e-9 {
                best = (sum, start);
            }
        }
        return part(best.1 as f64 / columns.len() as f64 * seconds, false);
    }
    part(seconds / 3.0, false)
}

/// What is worked out for each person over one space.
#[derive(Default)]
pub struct Closes(Mutex<HashMap<i64, Theirs>>);

/// One person's, once worked out.
type Theirs = Arc<Mutex<Option<Arc<Close>>>>;

impl Closes {
    /// `person`'s, brought up to date if they like or play others by now.
    /// Seconds the first time, for hundreds of likes; the caller is off the
    /// runtime.
    pub fn of(&self, nav: &Navigator, person: &Person) -> Arc<Close> {
        // Their own lock is held meanwhile, so two asks at once weigh once.
        let theirs = self.0.lock().unwrap_or_else(|e| e.into_inner()).entry(person.id).or_default().clone();
        let mut held = theirs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(close) = held.as_ref().filter(|close| close.is_for(nav, person)) {
            return close.clone();
        }
        let close = Arc::new(Close::of(nav, person, held.as_deref()));
        *held = Some(close.clone());
        close
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use stelly_core::db::Catalog;
    use stelly_core::space::WeightedSpace;

    const NOW: i64 = 1_800_000_000;

    /// Tracks 1 to `count` a degree apart on a circle, by `artist(id)`, each
    /// on album "a<id>".
    pub(crate) fn space(count: i64, artist: impl Fn(i64) -> i64) -> Navigator {
        let tracks: Vec<TrackMeta> = (1..=count)
            .map(|id| TrackMeta {
                track_id: id,
                title: format!("t{id}"),
                artist: format!("artist {}", artist(id)),
                artist_id: artist(id),
                album_id: format!("a{id}"),
                x: Some(id as f32 / 10.0),
                y: Some(0.0),
                ..TrackMeta::default()
            })
            .collect();
        let unit = (1..=count).flat_map(|id| [(id as f32).to_radians().cos(), (id as f32).to_radians().sin()]).collect();
        Navigator {
            space: Arc::new(WeightedSpace { unit, n_tracks: count as usize, n_dims: 2, scale: vec![1.0, 1.0] }),
            catalog: Arc::new(Catalog::new(tracks, None, 0, HashSet::new())),
            index_of: Arc::new((1..=count).map(|id| (id, id as usize - 1)).collect()),
            atlas: None,
        }
    }

    fn person() -> Person {
        Person {
            id: 1,
            history: History { liked_tracks: vec![20, 21, 60], liked_artists: vec![3], heard: [(22, 5), (23, 1)].into(), ..History::default() },
            liked_at: [(20, NOW - 2 * MONTH), (21, NOW - 2 * MONTH), (60, NOW - 100)].into(),
            last: [(21, NOW - 100), (22, NOW - 100), (23, NOW - 100)].into(),
            dug: [24].into(),
            refused: [25].into(),
            released: vec![("a70".into(), "2026-12-20".into()), ("a71".into(), "2026-12-01".into()), ("a22".into(), "2026-12-01".into())],
        }
    }

    fn picked(nav: &Navigator, person: &Person, source: Source, count: usize, before: &[i64], day: i64) -> Vec<Picked> {
        let close = Close::of(nav, person, None);
        pick(nav, person, &close, &HashMap::new(), &Ask { source: &source, count, before, day, now: NOW })
    }

    fn ids(picked: &[Picked]) -> Vec<i64> {
        picked.iter().map(|each| each.track.track_id).collect()
    }

    #[test]
    fn new_holds_nothing_heard_liked_dug_or_refused_and_half_is_by_others() {
        // Eighty artists of one track, and artist 3's ten.
        let nav = space(90, |id| if id % 9 == 0 { 3 } else { 100 + id });
        let person = person();
        let found = picked(&nav, &person, Source::New, 8, &[], 1);
        assert_eq!(found.len(), 8);
        for known in [20, 21, 60, 22, 23, 24, 25] {
            assert!(!ids(&found).contains(&known), "{known}");
        }
        assert!(matches!(&found[0].why, Why::ArtistYouLike { artist } if artist == "artist 3"));
        assert_eq!(found[1].why, Why::Sounds);
        // One artist of theirs, so once in ten: the rest are others'.
        assert_eq!(found.iter().filter(|each| each.track.artist_id == 3).count(), 1);
    }

    #[test]
    fn an_artist_keeps_nine_others_away_across_batches() {
        let nav = space(300, |id| id % 14);
        let person = Person { history: History { liked_tracks: vec![150], ..History::default() }, ..Person::default() };
        let mut before = Vec::new();
        for _ in 0..5 {
            let batch = ids(&picked(&nav, &person, Source::New, 7, &before, 1));
            assert_eq!(batch.len(), 7);
            before.extend(batch);
        }
        for ten in before.windows(10) {
            let artists: HashSet<i64> = ten.iter().map(|id| id % 14).collect();
            assert_eq!(artists.len(), 10, "{ten:?}");
        }
    }

    #[test]
    fn each_of_what_they_like_has_its_turn_and_the_most_played_sooner() {
        let nav = space(300, |id| id);
        let likes: Vec<i64> = (1..=10).map(|n| n * 28).collect();
        let mut person = Person { history: History { liked_tracks: likes.clone(), ..History::default() }, ..Person::default() };
        let nearest = |found: &[Picked]| found.iter().map(|each| each.near[0].id).collect::<Vec<_>>();
        let found = nearest(&picked(&nav, &person, Source::New, 10, &[], 1));
        assert_eq!(found.iter().collect::<HashSet<_>>().len(), 10, "{found:?}");
        // Played a lot, one of them opens more of the days.
        let opens = |person: &Person| (0..60).filter(|&day| nearest(&picked(&nav, person, Source::New, 1, &[], day)) == [140]).count();
        let before = opens(&person);
        person.history.heard = [(140, 200)].into();
        assert!(opens(&person) > before + 10, "{before} then {}", opens(&person));
    }

    #[test]
    fn a_days_draw_is_the_same_all_day_and_another_the_next() {
        let nav = space(300, |id| id);
        let person = person();
        let day = |day| ids(&picked(&nav, &person, Source::New, 10, &[], day));
        assert_eq!(day(1), day(1));
        assert_ne!(day(1), day(2));
    }

    #[test]
    fn one_who_likes_only_an_album_or_has_played_little_has_something_new() {
        let nav = space(90, |id| id);
        let album = Person { history: History { liked_albums: vec!["a30".into()], ..History::default() }, ..Person::default() };
        assert!(!album.is_new());
        let found = picked(&nav, &album, Source::New, 5, &[], 1);
        assert!(found.len() == 5 && found.iter().all(|each| each.near[0].id == 30 && each.near[0].liked));
        let once = Person { history: History { heard: [(40, 1)].into(), ..History::default() }, ..Person::default() };
        assert!(once.is_new(), "one track played is not something to go by");
        assert_eq!(picked(&nav, &once, Source::New, 5, &[], 1).len(), 5);
    }

    #[test]
    fn what_is_played_less_by_now_still_counts_and_what_is_refused_does_not() {
        let nav = space(90, |id| id);
        let before = Close::of(&nav, &person(), None);
        let mut less = person();
        less.history.heard = [(22, 1), (23, 5)].into();
        less.history.liked_tracks = (1..=20).chain([21, 60]).collect();
        assert!(before.stands(&nav, &less, &less.anchors(&nav)));
        less.refused.insert(22);
        assert!(!before.stands(&nav, &less, &less.anchors(&nav)));
    }

    #[test]
    fn a_style_is_what_the_label_says_too() {
        use Style::*;
        assert_eq!((said("Techno", &[Techno]), said("Drum & Bass", &[DrumAndBass])), (1.0, 1.0));
        assert_eq!(said("Hip-Hop/Rap", &[HipHop, Jazz]), 1.0);
        assert_eq!((said("Trance", &[Techno]), said("Divers", &[Techno]), said("", &[Techno])), (0.0, 0.0, 0.0));
        assert_eq!(said("Metal", &[Techno]), -1.0);
        let by = |genre: &str, artist: &str| TrackMeta { genre: genre.into(), artist: artist.into(), ..TrackMeta::default() };
        assert!(karaoke(&by("Karaoké", "")) && karaoke(&by("Classique", "ZZang KARAOKE")) && !karaoke(&by("Pop", "Karin")));
    }

    #[test]
    fn forgotten_is_liked_and_unplayed_for_a_month() {
        let nav = space(90, |id| id);
        // 21 played since, 60 only just liked.
        assert_eq!(ids(&picked(&nav, &person(), Source::Forgotten, 5, &[], 1)), [20]);
        assert!(picked(&nav, &person(), Source::Forgotten, 5, &[20], 1).is_empty());
    }

    #[test]
    fn out_is_the_newest_first_even_by_one_artist() {
        let nav = space(90, |_| 3);
        let found = picked(&nav, &person(), Source::Out, 5, &[], 1);
        assert_eq!(ids(&found), [70, 71], "not 22, heard already");
        assert_eq!(found[0].why, Why::Released { on: "2026-12-20".into() });
    }

    #[test]
    fn near_a_track_is_the_nearest_not_known_and_names_it() {
        let nav = space(90, |id| id);
        let found = picked(&nav, &person(), Source::Like { track: 23 }, 3, &[], 1);
        // 27 and 19 are as far.
        assert_eq!((ids(&found)[0], HashSet::from([ids(&found)[1], ids(&found)[2]])), (26, HashSet::from([27, 19])), "20 to 25 are known, dug or refused");
        assert_eq!((found[0].why.clone(), found[0].near[0].id), (Why::CloseTo { title: "t23".into() }, 23));
        assert!(picked(&nav, &person(), Source::Near { track: 999 }, 3, &[], 1).is_empty());
    }

    #[test]
    fn the_reason_names_what_they_like_or_play_and_is_near() {
        let nav = space(90, |id| id);
        let person = person();
        let close = Close::of(&nav, &person, None);
        let near = close.near(&nav, &person, 57); // Track 58.
        assert_eq!(near.iter().map(|each| (each.id, each.liked)).collect::<Vec<_>>(), [(60, true), (23, false), (22, false)]);
        let found = picked(&nav, &person, Source::New, 5, &[], 1);
        assert!(found.iter().all(|each| !each.near.is_empty() && !each.around.is_empty() && each.around.len() <= SKY));
    }

    #[test]
    fn a_new_like_changes_what_is_close_as_starting_again_would() {
        let nav = space(90, |id| id);
        let mut person = person();
        let before = Close::of(&nav, &person, None);
        assert!(before.is_for(&nav, &person));
        person.history.liked_tracks.insert(0, 80);
        assert!(!before.is_for(&nav, &person));
        let (on, afresh) = (Close::of(&nav, &person, Some(&before)), Close::of(&nav, &person, None));
        assert!(on.nearest == afresh.nearest);
        person.history.liked_tracks.clear();
        assert!(Close::of(&nav, &person, Some(&before)).nearest == Close::of(&nav, &person, None).nearest);
    }

    #[test]
    fn with_nothing_to_go_by_no_source_fails() {
        let nav = space(90, |id| id);
        let nobody = Person::default();
        let some = Person { history: History { liked_tracks: (1..=12).collect(), heard: (30..38).map(|id| (id, 1)).collect(), ..History::default() }, ..Person::default() };
        assert!(nobody.is_new() && !some.is_new());
        for source in [Source::New, Source::Out, Source::Forgotten, Source::Other] {
            assert!(picked(&nav, &nobody, source, 5, &[], 1).is_empty());
        }
        let styles: HashMap<i64, Mask> = (1..=90).map(|id| (id, if id > 80 { Style::Techno.bit() } else { 0 })).collect();
        let close = Close::of(&nav, &nobody, None);
        let source = Source::Styles { styles: vec![Style::Techno] };
        let found = pick(&nav, &nobody, &close, &styles, &Ask { source: &source, count: 5, before: &[], day: 1, now: NOW });
        assert!(found.len() == 5 && found.iter().all(|each| each.track.track_id > 80 && each.why == Why::Style { style: Style::Techno }));
    }

    #[test]
    fn a_part_starts_four_bars_before_a_drop_with_room_after_it() {
        let bars: Vec<f64> = (0..90).map(|bar| f64::from(bar) * 2.0).collect();
        assert_eq!(excerpt(&[12.0, 60.0], &bars, None, 180.0), (4.0, 34.0, true));
        assert_eq!(excerpt(&[4.0], &bars, None, 180.0), (0.0, 30.0, true), "fewer than four bars before it");
        assert_eq!(excerpt(&[170.0], &bars, None, 180.0), (60.0, 90.0, false), "too near the end");
        // Quiet but for a stretch from 100 s: 10 columns a second.
        let peaks: Vec<u8> = (0..1800).flat_map(|column| [255, if (1000..1300).contains(&column) { 200 } else { 40 }]).collect();
        let (from, until, drop) = excerpt(&[], &bars, Some(&peaks), 180.0);
        assert!((from - 100.0).abs() < 0.2 && (until - 130.0).abs() < 0.2 && !drop, "{from} {until}");
        assert_eq!(excerpt(&[], &[], None, 20.0), (0.0, 20.0, false), "a track shorter than the part");
    }
}
