//! Navigation: neighbours, paths, drift, radio, excursions.

pub use crate::api::Step;
use crate::api::Shape;
use crate::session::Steer;
use crate::atlas::Atlas;
use crate::db::Catalog;
use crate::space::{dot, dots, pool, ranked, Request, WeightedSpace};
use rayon::prelude::*;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Constraints {
    /// No repeated artist within this many steps.
    pub artist_cooldown: usize,
    pub max_bpm_delta: Option<f32>,
    pub allow_same_album_consecutive: bool,
    pub exclude: HashSet<i64>,
}

impl Default for Constraints {
    fn default() -> Self {
        Self {
            artist_cooldown: 3,
            max_bpm_delta: None,
            allow_same_album_consecutive: false,
            exclude: HashSet::new(),
        }
    }
}

/// How many points along the line between a path's ends are looked around,
/// and how many tracks are taken around each: the corridor holds a few
/// thousand at most, whatever the size of the space. Narrower and the
/// corridor's graph falls apart more often, so a path that cannot get through
/// is tried once more in one twice as wide.
const CORRIDOR_WAYPOINTS: usize = 16;
const CORRIDOR_WIDTH: usize = 384;

/// How far down a ranking a walk's step sorts before looking: past the
/// rows already played, their other releases and a cooldown's artists, the
/// first one taken is almost always in here. More are sorted when it is not.
const RANKED_FIRST: usize = 64;

/// The share of a track's crowding radio takes off its similarity, see
/// `atlas`. On the 182k track space, over 300 walks of 50: none gave 10,570
/// distinct tracks, 45% of them from the most crowded tenth, at 0.932 from
/// one step to the next; 0.35 gave 12,202, 27%, at 0.902; 0.5 gave 12,691,
/// 18%, at 0.877; 1.0 went off into the outliers and stayed there.
pub const CROWDING_PULL: f32 = 0.35;

/// Taken off a track's similarity for each time it has played for whoever
/// asked, on a log scale: a track heard once loses 0.014, heard twenty
/// times 0.061, about what separates a nearest track from its tenth.
pub const HEARD_PULL: f32 = 0.02;

/// The fewest favourites a favourites radio plays from: fewer and it would
/// be the same handful every time, not a radio.
pub const FAVOURITES_MIN: usize = 8;

/// The fewest tracks an artist radio plays from: one or two is a track and
/// its neighbour, not a radio.
pub const ARTIST_MIN: usize = 3;

/// A region an excursion may be aimed at holds at least this many tracks:
/// fewer and it is a few strays, not somewhere to look around.
const REGION_MIN: usize = 20;

/// How much each track a listener knows counts towards knowing its region.
/// A track they like or have heard, fully; one off an album they like, a
/// quarter, as they have likely heard it; one by an artist they like,
/// hardly: liking an artist says little about the rest of their catalogue,
/// and the crawl grows the space out of liked artists, so counted fully
/// they cover a fifth of it and every region looks known.
const KNOWN_TRACK: f32 = 1.0;
const KNOWN_ALBUM: f32 = 0.25;
const KNOWN_ARTIST: f32 = 0.02;

/// The regions holding this share of what a listener knows are their core,
/// which an excursion stays close to.
const CORE_SHARE: f32 = 0.5;

/// How much a wave holds its energy to the one it aims at: taken off a
/// track's similarity per unit of percentile it is away from it. On the
/// 156k track space, over 60 seeds and 20 steps, energy measured against
/// the whole space: radio's follows neither shape (correlation -0.03), at
/// 0.822 from one step to the next; 0.25 follows it at 0.70 for 0.79; 0.5
/// at 0.82 for 0.78; 0.75 at 0.90 for 0.775; 1.0 at 0.95 for 0.755, past
/// which the steps grow rough for little closer a fit.
pub const WAVE_PULL: f32 = 0.75;

/// How many tracks around its start a wave measures energy against, when
/// it measures it locally.
const WAVE_LOCAL: usize = 500;

/// How far from its start a held walk's energy may stray before it is pulled
/// back, in percentile.
const HOLD_BAND: f32 = 0.05;

/// How far a station's energy slider moves what it aims at, either way.
const STATION_ENERGY: f32 = 0.25;
/// How far from its aim a station's tracks may be at no cost: all but the
/// extremes until the slider is touched, and a band once it is at an end.
const STATION_BAND: (f32, f32) = (0.3, HOLD_BAND);
/// How many tracks a station may open on when none of it is known.
const STATION_OPENERS: usize = 64;

/// What a station plays, see `Navigator::station`.
pub struct StationOf<'a> {
    /// Per row, what is taken off its similarity for how little it is the
    /// station's; infinite for one it does not play.
    pub costs: &'a [f32],
    /// The part of it to be unknown to the listener, 0 to 1.
    pub new: f32,
    /// Calmer to more energy, -1 to 1.
    pub energy: f32,
}

/// How many of the tracks nearest its start a wave may open on.
const WAVE_OPENERS: usize = 64;

/// What one listener has been near: what they like, and how often each
/// track has played for them.
#[derive(Debug, Clone, Default)]
pub struct History {
    /// Times each track has played for them, by track id.
    pub heard: HashMap<i64, u32>,
    /// Newest like first, as the server reads them, which is what a
    /// favourites radio without a seed opens on.
    pub liked_tracks: Vec<i64>,
    /// Newest like first, as `liked_tracks`.
    pub liked_albums: Vec<String>,
    pub liked_artists: Vec<i64>,
}

/// One request's view of the space: its weighting, and the catalogue as it
/// stood when the request came in. Every part is shared, so making one costs
/// three reference counts, and nothing in it changes under a walk.
pub struct Navigator {
    pub space: Arc<WeightedSpace>,
    pub catalog: Arc<Catalog>,
    pub index_of: Arc<HashMap<i64, usize>>,
    /// Crowding and regions, once worked out.
    pub atlas: Option<Arc<Atlas>>,
}

impl Navigator {
    /// The same view without `refused`, what is not for whoever asks, but
    /// for `seeds`, which the asker names themselves: every walk leaves them
    /// out as it does a hidden artist's.
    pub fn without(self, refused: &HashSet<i64>, seeds: &[i64]) -> Self {
        if refused.is_empty() {
            return self;
        }
        Navigator { catalog: Arc::new(self.catalog.without(refused, seeds, &self.index_of)), ..self }
    }

    /// Push blocked rows out of reach of any argsort over similarities.
    /// Cheaper than filtering afterwards, and matches `exclude_same_artist`.
    fn mask_blocked(&self, sims: &mut [f32]) {
        if !self.catalog.hides() {
            return;
        }
        for (s, &blocked) in sims.iter_mut().zip(self.catalog.blocked_rows()) {
            if blocked {
                *s = f32::NEG_INFINITY;
            }
        }
    }

    /// Mark row `i` as used, and with it every other release of the same
    /// recording, so no list holds one song twice. See `recording`.
    fn take(&self, used: &mut HashSet<usize>, i: usize) {
        used.insert(i);
        used.extend(self.catalog.twins(i));
    }

    fn step(&self, i: usize, similarity: Option<f32>) -> Step {
        Step {
            track: self.catalog.get(i).clone(),
            similarity,
            part: None,
        }
    }

    // ------------------------------------------------------------ primitives

    pub fn neighbours(&self, track_id: i64, k: usize, exclude_same_artist: bool) -> Vec<Step> {
        let _request = Request::start();
        let Some(&i) = self.index_of.get(&track_id) else {
            return Vec::new();
        };
        let mut sims = self.space.similarities(self.space.row(i));
        sims[i] = f32::NEG_INFINITY;
        for &twin in self.catalog.twins(i) {
            sims[twin] = f32::NEG_INFINITY;
        }
        self.mask_blocked(&mut sims);

        if let Some(artist) = self.catalog.artist(i).filter(|_| exclude_same_artist) {
            for (s, &other) in sims.iter_mut().zip(self.catalog.artist_rows()) {
                if other == artist {
                    *s = f32::NEG_INFINITY;
                }
            }
        }

        // Nearest first, skipping a release of a song already listed: they
        // sit practically on top of each other, so would come out together.
        // Twice `k` ranked to begin with leaves room for the skipped ones.
        let mut taken = HashSet::new();
        let mut order = Vec::new();
        ranked(&sims, &mut order, (2 * k).max(RANKED_FIRST))
            .take_while(|&j| sims[j].is_finite())
            .filter(|&j| {
                let fresh = !taken.contains(&j);
                if fresh {
                    self.take(&mut taken, j);
                }
                fresh
            })
            .take(k)
            .map(|j| self.step(j, Some(sims[j])))
            .collect()
    }

    /// Radio: a greedy walk that jumps to the most similar track not yet
    /// played. Deterministic: the same start, and the same listening behind
    /// it, gives the same walk.
    ///
    /// `artist_penalty` is subtracted once per time that artist appears in the
    /// walk, so the pull away from a discography grows. It reaches back over
    /// the whole walk, over the cooldown window alone it changes nothing.
    /// Crowded tracks and ones `history` has heard are pulled back too, see
    /// `CROWDING_PULL` and `HEARD_PULL`.
    pub fn radio_nearest(
        &self,
        from_id: i64,
        steps: usize,
        artist_penalty: f32,
        c: &Constraints,
        history: &History,
    ) -> Vec<Step> {
        let _request = Request::start();
        let Some(&start) = self.index_of.get(&from_id) else {
            return Vec::new();
        };
        if self.catalog.is_blocked(start) {
            return Vec::new();
        }

        let mut walk = Walk::new(self, &[start]);
        self.walk_on(&mut walk, steps, artist_penalty, &self.pulls(history), None, None, c);
        walk.steps(self)
    }

    /// A favourites radio: radio's walk, from `seed` or one of the listener's
    /// likes, that only steps onto their favourites, see `favourites`. A seed
    /// that is not one still opens the list, and the walk goes into them
    /// from there. Without a seed it opens on one of their likes, see
    /// `favourite_openers`, `skip` passing over that many.
    ///
    /// The pulls are radio's: they say nothing about which favourites are
    /// welcome, only steer away from the most played and most crowded, which
    /// spreads a session over more of them. The queue, in `c.exclude`, keeps
    /// one session from coming back to the same ones. Where radio's
    /// constraints leave nothing but favourites remain, a few liked albums by
    /// one artist say, it goes on without the artist cooldown and the album
    /// rule rather than stop, the artist penalty still spreading it; when the
    /// favourites themselves run out the list ends there, shorter.
    ///
    /// Empty with fewer than `FAVOURITES_MIN` favourites, which is no radio.
    pub fn favourites_radio(
        &self,
        seed: Option<i64>,
        skip: u32,
        steps: usize,
        artist_penalty: f32,
        c: &Constraints,
        history: &History,
    ) -> Vec<Step> {
        let _request = Request::start();
        let within = self.favourites(history);
        if within.iter().filter(|&&inside| inside).count() < FAVOURITES_MIN || steps == 0 {
            return Vec::new();
        }
        let start = match seed {
            Some(id) => match self.index_of.get(&id) {
                Some(&i) if !self.catalog.is_blocked(i) => i,
                _ => return Vec::new(),
            },
            None => {
                let openers = self.favourite_openers(history, c);
                match openers.get(skip as usize % openers.len().max(1)) {
                    Some(&i) => i,
                    None => return Vec::new(),
                }
            }
        };

        let mut walk = Walk::new(self, &[start]);
        let pulls = self.pulls(history);
        self.walk_on(&mut walk, steps, artist_penalty, &pulls, Some(&within), None, c);
        if walk.chosen.len() < steps {
            let relaxed = Constraints {
                artist_cooldown: 0,
                allow_same_album_consecutive: true,
                ..c.clone()
            };
            self.walk_on(&mut walk, steps, artist_penalty, &pulls, Some(&within), None, &relaxed);
        }
        walk.steps(self)
    }

    /// A station: radio's walk over the rows it may play, tracks known to the
    /// listener and tracks that are not taking turns in the proportion asked
    /// for, so that a slider half way is half and half however few they know
    /// of it. Known is a favourite or anything that has played for them. At
    /// either end there is only the one kind, and it stops when that runs
    /// out; between them the other goes on alone.
    ///
    /// Opens on one of their likes, or something played, `skip` passing over
    /// that many; on one of its most typical tracks when they know none. A
    /// seed, or with nothing known wanted the like it would open on, is only
    /// where the walk leaves from, and is not in the list.
    ///
    /// Its energy is aimed at the middle of its known tracks', moved by the
    /// slider: measured from the station and not from the seed, so carrying
    /// on never climbs.
    #[allow(clippy::too_many_arguments)]
    pub fn station(&self, of: &StationOf, seed: Option<i64>, skip: u32, count: usize, artist_penalty: f32, history: &History, energy: &[f32], c: &Constraints) -> Vec<Step> {
        let _request = Request::start();
        let n = self.space.n_tracks;
        if of.costs.len() != n || energy.len() != n || count == 0 {
            return Vec::new();
        }
        let mut knows = self.favourites(history);
        for row in history.heard.keys().filter_map(|id| self.index_of.get(id)) {
            knows[*row] = true;
        }
        // A song is known, whichever release of it was heard.
        for row in (0..n).filter(|&row| knows[row]).collect::<Vec<_>>() {
            for &twin in self.catalog.twins(row) {
                knows[twin] = true;
            }
        }
        let within: Vec<bool> = of.costs.iter().map(|cost| cost.is_finite()).collect();
        let known: Vec<bool> = within.iter().zip(&knows).map(|(&inside, &knows)| inside && knows).collect();
        let fresh: Vec<bool> = within.iter().zip(&knows).map(|(&inside, &knows)| inside && !knows).collect();

        let mut openers: Vec<usize> = self.favourite_openers(history, c).into_iter().filter(|&row| known[row]).collect();
        if openers.is_empty() {
            let mut heard: Vec<(u32, usize)> = history.heard.iter().filter_map(|(id, &times)| Some((times, *self.index_of.get(id)?))).filter(|&(_, row)| known[row] && self.allowed(row, &[], c)).collect();
            heard.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            openers = heard.into_iter().map(|(_, row)| row).collect();
        }
        // On what is the station's beyond doubt, when there is any.
        if openers.iter().any(|&row| of.costs[row] <= 0.0) {
            openers.retain(|&row| of.costs[row] <= 0.0);
        }
        let only_new = of.new >= 1.0;
        let (start, played) = match seed {
            Some(id) => match self.index_of.get(&id) {
                Some(&row) if !self.catalog.is_blocked(row) => (row, false),
                _ => return Vec::new(),
            },
            None if !openers.is_empty() => (openers[skip as usize % openers.len()], !only_new),
            None if of.new <= 0.0 => return Vec::new(),
            None => {
                let middle = |row: usize| self.atlas.as_ref().and_then(|atlas| atlas.crowding.get(row)).copied().unwrap_or(0.0) - of.costs[row];
                let mut typical: Vec<usize> = (0..n).filter(|&row| fresh[row] && self.allowed(row, &[], c)).collect();
                typical.sort_unstable_by(|&a, &b| middle(b).total_cmp(&middle(a)).then(a.cmp(&b)));
                typical.truncate(STATION_OPENERS);
                match typical.get(skip as usize % typical.len().max(1)) {
                    Some(&row) => (row, true),
                    None => return Vec::new(),
                }
            }
        };

        let middle = |rows: &[bool]| {
            let mut of: Vec<f32> = rows.iter().zip(energy).filter(|(&inside, energy)| inside && energy.is_finite()).map(|(_, &energy)| energy).collect();
            of.sort_unstable_by(f32::total_cmp);
            (of.len() >= FAVOURITES_MIN).then(|| of[of.len() / 2])
        };
        let centre = middle(&known).or_else(|| middle(&within)).unwrap_or(0.5);
        let moved = of.energy.clamp(-1.0, 1.0);
        let targets = vec![(centre + STATION_ENERGY * moved).clamp(0.0, 1.0); count + 2];
        let slack = STATION_BAND.0 + (STATION_BAND.1 - STATION_BAND.0) * moved.abs();
        let aim = Aim { energy, targets: &targets, strength: WAVE_PULL, slack };

        let mut pulls = self.pulls(history);
        for (pull, cost) in pulls.iter_mut().zip(of.costs).filter(|(_, cost)| cost.is_finite()) {
            *pull += cost;
        }
        let mut walk = Walk::new(self, &[start]);
        let before = usize::from(!played);
        let relaxed = Constraints { artist_cooldown: 0, allow_same_album_consecutive: true, ..c.clone() };
        while walk.chosen.len() < count + before {
            let at = (walk.chosen.len() - before) as f32;
            let wants_new = ((at + 1.0) * of.new).floor() > (at * of.new).floor();
            let (one, other) = if wants_new { (&fresh, &known) } else { (&known, &fresh) };
            let had = walk.chosen.len();
            let either = of.new > 0.0 && !only_new;
            for (rows, c) in [(one, c), (other, c), (one, &relaxed), (other, &relaxed)] {
                if std::ptr::eq(rows, other) && !either {
                    continue;
                }
                self.walk_on(&mut walk, had + 1, artist_penalty, &pulls, Some(rows), Some(&aim), c);
                if walk.chosen.len() > had {
                    break;
                }
            }
            if walk.chosen.len() == had {
                break;
            }
        }
        walk.steps(self).into_iter().skip(before).collect()
    }

    /// Per row, whether it is one of the listener's favourites: a track they
    /// like, or any track of an album they like. Not every track of an artist
    /// they like, which is their whole catalogue and mostly unheard. Hidden
    /// ones left out.
    pub fn favourites(&self, history: &History) -> Vec<bool> {
        let mut within = vec![false; self.space.n_tracks];
        for id in &history.liked_tracks {
            if let Some(&i) = self.index_of.get(id) {
                within[i] = true;
            }
        }
        if !history.liked_albums.is_empty() {
            let albums: HashSet<&str> = history.liked_albums.iter().map(String::as_str).collect();
            for i in 0..self.catalog.len().min(within.len()) {
                let album = &self.catalog.get(i).album_id;
                if !album.is_empty() && albums.contains(album.as_str()) {
                    within[i] = true;
                }
            }
        }
        for (inside, &blocked) in within.iter_mut().zip(self.catalog.blocked_rows()) {
            *inside &= !blocked;
        }
        within
    }

    /// Where a favourites radio without a seed may open, in the order a
    /// reroll goes through them: the tracks liked, newest like first, then
    /// those of the albums liked, newest first, each album in its own order;
    /// one per artist, the first of theirs, so asking again starts somewhere
    /// else rather than on the next track liked off the same record. What
    /// the queue holds already is passed over.
    fn favourite_openers(&self, history: &History, c: &Constraints) -> Vec<usize> {
        let mut rows: Vec<usize> = history.liked_tracks.iter().filter_map(|id| self.index_of.get(id).copied()).collect();
        if !history.liked_albums.is_empty() {
            let mut by_album: HashMap<&str, Vec<usize>> =
                history.liked_albums.iter().map(|album| (album.as_str(), Vec::new())).collect();
            for i in 0..self.catalog.len() {
                if let Some(rows) = by_album.get_mut(self.catalog.get(i).album_id.as_str()) {
                    rows.push(i);
                }
            }
            for album in &history.liked_albums {
                rows.extend(by_album.get(album.as_str()).into_iter().flatten());
            }
        }
        let mut artists = HashSet::new();
        let mut taken = HashSet::new();
        rows.retain(|&i| {
            let artist = self.catalog.artist(i);
            self.allowed(i, &[], c) && taken.insert(i) && artist.is_none_or(|artist| artists.insert(artist))
        });
        rows
    }

    /// An artist radio: radio's walk, from `seed` or one of the artist's
    /// tracks, that only steps onto that artist's tracks in the space, the
    /// hidden ones left out. A seed that is not theirs still opens the list,
    /// and the walk goes into their catalogue from there. Without a seed it
    /// opens on one of theirs near the middle of their catalogue, see
    /// `artist_openers`, `skip` going to that many other albums.
    ///
    /// Every track is theirs, so the artist penalty and the artist cooldown
    /// would only stall it and are left out. The album rule stays, so it
    /// moves between their records rather than going down one, but where it
    /// leaves nothing, one record remaining say, it takes a single step
    /// without it and then keeps to it again. Radio's pulls spread it over
    /// the less played, and the queue, in `c.exclude`, keeps one session
    /// from coming back to the same tracks. When their tracks run out the
    /// list ends there, shorter.
    ///
    /// Empty with fewer than `ARTIST_MIN` of their tracks, which is no radio.
    pub fn artist_radio(
        &self,
        artist: i64,
        seed: Option<i64>,
        skip: u32,
        steps: usize,
        c: &Constraints,
        history: &History,
    ) -> Vec<Step> {
        let _request = Request::start();
        let within = self.catalogue_of(artist);
        if within.iter().filter(|&&inside| inside).count() < ARTIST_MIN || steps == 0 {
            return Vec::new();
        }
        let start = match seed {
            Some(id) => match self.index_of.get(&id) {
                Some(&i) if !self.catalog.is_blocked(i) => i,
                _ => return Vec::new(),
            },
            None => {
                let openers = self.artist_openers(&within, c);
                match openers.get(skip as usize % openers.len().max(1)) {
                    Some(&i) => i,
                    None => return Vec::new(),
                }
            }
        };

        let strict = Constraints { artist_cooldown: 0, ..c.clone() };
        let relaxed = Constraints { allow_same_album_consecutive: true, ..strict.clone() };
        let mut walk = Walk::new(self, &[start]);
        let pulls = self.pulls(history);
        loop {
            self.walk_on(&mut walk, steps, 0.0, &pulls, Some(&within), None, &strict);
            let before = walk.chosen.len();
            if before >= steps {
                break;
            }
            self.walk_on(&mut walk, before + 1, 0.0, &pulls, Some(&within), None, &relaxed);
            if walk.chosen.len() == before {
                break;
            }
        }
        walk.steps(self)
    }

    /// Per row, whether it is by `artist`, hidden ones left out.
    pub fn catalogue_of(&self, artist: i64) -> Vec<bool> {
        let mut within = vec![false; self.space.n_tracks];
        for i in self.catalog.visible() {
            if i < within.len() && self.catalog.get(i).artist_id == artist {
                within[i] = true;
            }
        }
        within
    }

    /// Where an artist radio without a seed may open, in the order a reroll
    /// goes through them: of each of their albums the track nearest the
    /// middle of their whole catalogue, the mean of its rows, those albums
    /// nearest it first. The first is the track most like the rest of what
    /// they made, which leaves the walk the most of it to go through, and
    /// asking again starts on another record rather than on the next track
    /// of the same one. A track on no album counts as a record of its own.
    /// What the queue holds already is passed over.
    fn artist_openers(&self, within: &[bool], c: &Constraints) -> Vec<usize> {
        let rows: Vec<usize> = (0..within.len()).filter(|&i| within[i]).collect();
        let mut middle = vec![0.0f32; self.space.n_dims];
        for &i in &rows {
            for (sum, &value) in middle.iter_mut().zip(self.space.row(i)) {
                *sum += value;
            }
        }
        let mut sims = vec![0.0f32; self.space.n_tracks];
        self.space.similarities_into(&middle, &mut sims);
        let mut ranked: Vec<usize> = rows.into_iter().filter(|&i| self.allowed(i, &[], c)).collect();
        ranked.sort_by(|&a, &b| sims[b].total_cmp(&sims[a]).then(a.cmp(&b)));
        let mut albums = HashSet::new();
        ranked.retain(|&i| {
            let album = &self.catalog.get(i).album_id;
            album.is_empty() || albums.insert(album.as_str())
        });
        ranked
    }

    /// What is taken off each row's similarity on every step of a walk:
    /// its crowding's share, and what having heard it costs. Zero for every
    /// row before the atlas is ready and with nothing heard.
    fn pulls(&self, history: &History) -> Vec<f32> {
        let mut pulls = match &self.atlas {
            Some(atlas) if atlas.crowding.len() == self.space.n_tracks => {
                atlas.crowding.iter().map(|crowd| CROWDING_PULL * crowd).collect()
            }
            _ => vec![0.0; self.space.n_tracks],
        };
        for (id, &times) in &history.heard {
            if let Some(&i) = self.index_of.get(id) {
                pulls[i] += HEARD_PULL * (1.0 + times as f32).ln();
            }
        }
        pulls
    }

    /// Carry a walk on from its last row until it holds `steps`, each step
    /// to the best track not yet used that the constraints accept, its
    /// similarity less its `pulls` and the artist penalty. Only rows `within`
    /// marks, when given. Stops early when nothing is left to take.
    #[allow(clippy::too_many_arguments)]
    fn walk_on(
        &self,
        walk: &mut Walk,
        steps: usize,
        artist_penalty: f32,
        pulls: &[f32],
        within: Option<&[bool]>,
        aim: Option<&Aim>,
        c: &Constraints,
    ) {
        let mut sims = vec![0.0f32; self.space.n_tracks];
        let mut order = Vec::new();
        while walk.chosen.len() < steps {
            let current = *walk.chosen.last().expect("a walk starts somewhere");
            self.space.similarities_into(self.space.row(current), &mut sims);
            for (score, pull) in sims.iter_mut().zip(pulls) {
                *score -= pull;
            }
            for &i in &walk.used {
                sims[i] = f32::NEG_INFINITY;
            }
            self.mask_blocked(&mut sims);
            if let Some(within) = within {
                for (score, &inside) in sims.iter_mut().zip(within) {
                    if !inside {
                        *score = f32::NEG_INFINITY;
                    }
                }
            }

            if artist_penalty > 0.0 {
                for (score, &artist) in sims.iter_mut().zip(self.catalog.artist_rows()) {
                    match walk.times.get(artist as usize) {
                        Some(&n) if n > 0 => *score -= artist_penalty * n as f32,
                        _ => {}
                    }
                }
            }

            let aimed = aim.and_then(|aim| Some((aim, *aim.targets.get(walk.chosen.len())?)));
            if let Some((aim, target)) = aimed {
                for (score, &energy) in sims.iter_mut().zip(aim.energy) {
                    *score -= aim.cost(energy, target);
                }
            }

            // The first candidate the constraints accept, in descending order.
            let pick = ranked(&sims, &mut order, RANKED_FIRST)
                .take_while(|&j| sims[j].is_finite())
                .find(|&j| self.allowed(j, &walk.chosen, c));

            let Some(pick) = pick else { break };
            // The pulls and the aim only steer: what is reported is the
            // similarity as it always was, the artist penalty in it.
            let steered = aimed.map_or(0.0, |(aim, target)| aim.cost(aim.energy[pick], target));
            walk.push(self, pick, Some(sims[pick] + pulls[pick] + steered));
        }
    }

    /// An excursion: somewhere in the space this listener has hardly been,
    /// but next to where they mostly are. Their likes and listens, and the
    /// seed when there is one, say how well they know each region; of the
    /// less familiar half, the one nearest their core is the destination,
    /// or the `skip`th nearest, so asking again goes somewhere else. The list
    /// walks there by the shortest path from whichever of their tracks is
    /// closest, at most half of `count` on the way, and spends the rest
    /// looking around inside, as radio would, walking on outside it if the
    /// region runs out first.
    ///
    /// Empty when there is nothing to start from: no seed and nothing liked
    /// or heard.
    #[allow(clippy::too_many_arguments)]
    pub fn excursion(
        &self,
        seed: Option<i64>,
        skip: u32,
        count: usize,
        artist_penalty: f32,
        history: &History,
        atlas: &Atlas,
        c: &Constraints,
        budget: Duration,
    ) -> Vec<Step> {
        let _request = Request::start();
        let n = self.space.n_tracks;
        if atlas.region.len() != n || count == 0 {
            return Vec::new();
        }

        let home = self.home(seed, history);
        if home.is_empty() {
            return Vec::new();
        }
        let known = self.familiarity(&home, atlas);
        let mut size = vec![0usize; atlas.n_regions];
        for i in self.catalog.visible() {
            size[atlas.region[i] as usize] += 1;
        }
        let density: Vec<f32> = (0..atlas.n_regions).map(|r| known[r] / size[r].max(1) as f32).collect();

        // The core: the most familiar regions, enough to hold half of it.
        let mut by_known: Vec<usize> = (0..atlas.n_regions).collect();
        by_known.sort_by(|&a, &b| known[b].total_cmp(&known[a]).then(a.cmp(&b)));
        let total: f32 = known.iter().sum();
        let mut core = Vec::new();
        let mut held = 0.0;
        for r in by_known {
            if held >= CORE_SHARE * total || known[r] <= 0.0 {
                break;
            }
            held += known[r];
            core.push(r);
        }

        // Where to go: the less familiar half of the regions, nearest the
        // core first.
        let mut sorted = density.clone();
        sorted.sort_by(f32::total_cmp);
        let median = sorted[sorted.len() / 2];
        let mut unknown: Vec<(usize, f32)> = (0..atlas.n_regions)
            .filter(|&r| size[r] >= REGION_MIN && (density[r] < median || density[r] == 0.0))
            .map(|r| {
                let near = core
                    .iter()
                    .map(|&c| dot(atlas.centroid(r), atlas.centroid(c)))
                    .fold(f32::NEG_INFINITY, f32::max);
                (r, near)
            })
            .collect();
        if unknown.is_empty() {
            return Vec::new();
        }
        unknown.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let target = unknown[skip as usize % unknown.len()].0 as u16;

        // The region as this weighting places it: its rows, and their middle.
        let within: Vec<bool> = (0..n)
            .map(|i| atlas.region[i] == target && !self.catalog.is_blocked(i))
            .collect();
        let d = self.space.n_dims;
        let mut middle = vec![0.0f32; d];
        for i in (0..n).filter(|&i| within[i]) {
            for (m, v) in middle.iter_mut().zip(self.space.row(i)) {
                *m += v;
            }
        }
        let closest = |rows: &mut dyn Iterator<Item = usize>| {
            rows.map(|i| (i, dot(self.space.row(i), &middle)))
                .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
                .map(|(i, _)| i)
        };
        let Some(arrival) = closest(&mut (0..n).filter(|&i| within[i])) else {
            return Vec::new();
        };
        // From the seed, or else the nearest track they actually know, not
        // just one by an artist they like, when there is one.
        let best_known = home.iter().map(|&(_, weight)| weight).fold(0.0, f32::max);
        let start = match seed.and_then(|id| self.index_of.get(&id).copied()) {
            Some(start) if !self.catalog.is_blocked(start) => start,
            _ => match closest(&mut home.iter().filter(|&&(_, weight)| weight >= best_known.min(KNOWN_ALBUM)).map(|&(i, _)| i)) {
                Some(start) => start,
                None => return Vec::new(),
            },
        };

        // On the way: the shortest path, thinned evenly to half the list.
        let id = |i: usize| self.catalog.get(i).track_id;
        let path: Vec<usize> = self
            .graph_path(id(start), id(arrival), 16, count, budget)
            .iter()
            .filter_map(|step| self.index_of.get(&step.track.track_id).copied())
            .collect();
        let path = if path.is_empty() { vec![start] } else { path };
        let way = thin(&path, (count / 2).max(2).min(count));

        let mut walk = Walk::new(self, &way);
        let pulls = self.pulls(history);
        self.walk_on(&mut walk, count, artist_penalty, &pulls, Some(&within), None, c);
        self.walk_on(&mut walk, count, artist_penalty, &pulls, None, None, c);
        walk.steps(self)
    }

    /// A wave: a walk whose energy follows `shape`, calm at the start and at
    /// its highest at the end, see `energy`. Each step is the radio's, less
    /// `WAVE_PULL` for each unit of percentile between a track's energy and
    /// the energy aimed at there.
    ///
    /// Energy is measured as `reach` says: at 0, ranked among the
    /// `WAVE_LOCAL` tracks nearest the start, so a calm corner of the space
    /// still has its own peaks; at 1, ranked in the whole space; in between,
    /// a blend of the two.
    ///
    /// From `seed`, or else from a track the listener knows, the nearest
    /// their median energy first, `skip` passing over as many. The list
    /// opens on the seed when
    /// it is calm enough, otherwise on a calm track near it, and the seed
    /// comes in where the wave first reaches its energy. With a seed,
    /// `skip` passes over that many openers instead.
    #[allow(clippy::too_many_arguments)]
    pub fn wave(
        &self,
        seed: Option<i64>,
        shape: Shape,
        reach: f32,
        skip: u32,
        count: usize,
        artist_penalty: f32,
        history: &History,
        energy: &[f32],
        c: &Constraints,
    ) -> Vec<Step> {
        let _request = Request::start();
        let n = self.space.n_tracks;
        if energy.len() != n || count == 0 {
            return Vec::new();
        }
        let targets = crate::energy::targets(shape, count);

        let seeded = seed
            .and_then(|id| self.index_of.get(&id).copied())
            .filter(|&i| !self.catalog.is_blocked(i));
        let anchor = match seeded {
            Some(i) => i,
            None => {
                let home = self.home(None, history);
                let best_known = home.iter().map(|&(_, weight)| weight).fold(0.0, f32::max);
                let mut known: Vec<usize> = home
                    .iter()
                    .filter(|&&(_, weight)| weight > 0.0 && weight >= best_known.min(KNOWN_ALBUM))
                    .map(|&(i, _)| i)
                    .collect();
                if known.is_empty() {
                    return Vec::new();
                }
                // Their most typical first, not their calmest: around the
                // calmest, measured locally, even the peak is quiet. The
                // opener is calm all the same, found near it.
                let mut by_energy: Vec<f32> = known.iter().map(|&i| energy[i]).collect();
                by_energy.sort_by(f32::total_cmp);
                let typical = by_energy[by_energy.len() / 2];
                let off = |i: usize| (energy[i] - typical).abs();
                known.sort_by(|&a, &b| off(a).total_cmp(&off(b)).then(a.cmp(&b)));
                known[skip as usize % known.len()]
            }
        };

        // Energy as this wave measures it.
        let mut sims = self.space.similarities(self.space.row(anchor));
        self.mask_blocked(&mut sims);
        let mut order = Vec::new();
        let around: Vec<usize> = ranked(&sims, &mut order, WAVE_LOCAL)
            .take_while(|&j| sims[j].is_finite())
            .take(WAVE_LOCAL)
            .collect();
        let mut local: Vec<f32> = around.iter().map(|&j| energy[j]).collect();
        local.sort_by(f32::total_cmp);
        let reach = reach.clamp(0.0, 1.0);
        let felt: Vec<f32> = energy
            .iter()
            .map(|&e| (1.0 - reach) * crate::energy::rank_in(&local, e) + reach * e)
            .collect();
        let aim = Aim { energy: &felt, targets: &targets, strength: WAVE_PULL, slack: 0.0 };

        // The opener: the nearest calm one, the anchor itself if it is calm.
        let pulls = self.pulls(history);
        let mut opening: Vec<(usize, f32)> = ranked(&sims, &mut order, WAVE_OPENERS)
            .take_while(|&j| sims[j].is_finite())
            .take(WAVE_OPENERS)
            .filter(|&j| self.allowed(j, &[], c))
            .map(|j| (j, sims[j] - pulls[j] - WAVE_PULL * (felt[j] - targets[0]).abs()))
            .collect();
        if opening.is_empty() {
            return Vec::new();
        }
        opening.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let passed = if seeded.is_some() { skip as usize } else { 0 };
        let opener = opening[passed % opening.len()].0;

        let mut walk = Walk::new(self, &[opener]);
        match seeded.filter(|&s| s != opener && !walk.used.contains(&s)) {
            // The seed, where the wave first comes up to it, the way there
            // kept among the tracks around it so it does not arrive out of
            // nowhere.
            Some(seed) => {
                let mut near = vec![false; n];
                for &j in &around {
                    near[j] = true;
                }
                let at = (1..count).find(|&k| targets[k] >= felt[seed]).unwrap_or(count - 1).max(1);
                let mut set_aside = HashSet::new();
                self.take(&mut set_aside, seed);
                walk.used.extend(&set_aside);
                self.walk_on(&mut walk, at, artist_penalty, &pulls, Some(&near), Some(&aim), c);
                if walk.chosen.len() < count {
                    let similarity = walk.chosen.last().map(|&p| dot(self.space.row(p), self.space.row(seed)));
                    walk.push(self, seed, similarity);
                }
                self.walk_on(&mut walk, count, artist_penalty, &pulls, None, Some(&aim), c);
            }
            None => self.walk_on(&mut walk, count, artist_penalty, &pulls, None, Some(&aim), c),
        }
        walk.steps(self)
    }

    /// Tracks that steer the energy on from `seed`, `count` of them, not
    /// counting the seed: each one aimed a step calmer or higher than the
    /// last, or level, see `energy::steered_targets`. `energy` is the
    /// percentile of each track, and the walk starts at `from_energy`, the
    /// seed's own when `None`. Holding keeps within `HOLD_BAND` of the
    /// start, off which the wave's pull is doubled. Empty when the seed is
    /// not in the space or is hidden.
    #[allow(clippy::too_many_arguments)]
    pub fn steered(
        &self,
        seed: i64,
        steer: Steer,
        from_energy: Option<f32>,
        count: usize,
        artist_penalty: f32,
        history: &History,
        energy: &[f32],
        c: &Constraints,
    ) -> Vec<Step> {
        let _request = Request::start();
        let n = self.space.n_tracks;
        if energy.len() != n || count == 0 {
            return Vec::new();
        }
        let Some(start) = self.index_of.get(&seed).copied().filter(|&i| !self.catalog.is_blocked(i)) else {
            return Vec::new();
        };
        let from = from_energy.unwrap_or(energy[start]);
        // The seed stands at step 0, so the walk aims from step 1.
        let mut targets = vec![from];
        targets.extend(crate::energy::steered_targets(from, steer, count));
        let aim = match steer {
            Steer::Hold => Aim { energy, targets: &targets, strength: 2.0 * WAVE_PULL, slack: HOLD_BAND },
            Steer::Calmer | Steer::More => Aim { energy, targets: &targets, strength: WAVE_PULL, slack: 0.0 },
        };
        let pulls = self.pulls(history);
        let mut walk = Walk::new(self, &[start]);
        self.walk_on(&mut walk, count + 1, artist_penalty, &pulls, None, Some(&aim), c);
        walk.steps(self).into_iter().skip(1).collect()
    }

    /// The rows a listener knows, each with how well, see `KNOWN_TRACK`:
    /// the seed, the tracks they like or have heard, and those of the albums
    /// and artists they like. Hidden ones left out.
    pub fn home(&self, seed: Option<i64>, history: &History) -> Vec<(usize, f32)> {
        let mut weight: HashMap<usize, f32> = HashMap::new();
        let mut know = |i: usize, w: f32| {
            let slot = weight.entry(i).or_insert(0.0);
            *slot = slot.max(w);
        };
        if !history.liked_albums.is_empty() || !history.liked_artists.is_empty() {
            let albums: HashSet<&str> = history.liked_albums.iter().map(String::as_str).collect();
            let artists: HashSet<i64> = history.liked_artists.iter().copied().collect();
            for i in 0..self.catalog.len() {
                let track = self.catalog.get(i);
                if !track.album_id.is_empty() && albums.contains(track.album_id.as_str()) {
                    know(i, KNOWN_ALBUM);
                } else if artists.contains(&track.artist_id) {
                    know(i, KNOWN_ARTIST);
                }
            }
        }
        for id in seed.iter().chain(&history.liked_tracks).chain(history.heard.keys()) {
            if let Some(&i) = self.index_of.get(id) {
                know(i, KNOWN_TRACK);
            }
        }
        let mut rows: Vec<(usize, f32)> = weight.into_iter().filter(|&(i, _)| !self.catalog.is_blocked(i)).collect();
        rows.sort_unstable_by_key(|&(i, _)| i);
        rows
    }

    /// How much of `home` each region holds.
    pub fn familiarity(&self, home: &[(usize, f32)], atlas: &Atlas) -> Vec<f32> {
        let mut known = vec![0.0f32; atlas.n_regions];
        for &(i, weight) in home {
            if let Some(&r) = atlas.region.get(i) {
                known[r as usize] += weight;
            }
        }
        known
    }

    fn allowed(&self, candidate: usize, chosen: &[usize], c: &Constraints) -> bool {
        if self.catalog.is_blocked(candidate) {
            return false;
        }
        let meta = self.catalog.get(candidate);
        if c.exclude.contains(&meta.track_id) {
            return false;
        }
        let Some(&previous) = chosen.last() else {
            return true;
        };

        if let Some(artist) = self.catalog.artist(candidate).filter(|_| c.artist_cooldown > 0) {
            let start = chosen.len().saturating_sub(c.artist_cooldown);
            if chosen[start..].iter().any(|&p| self.catalog.artist(p) == Some(artist)) {
                return false;
            }
        }

        let prev_meta = self.catalog.get(previous);
        if !c.allow_same_album_consecutive
            && !meta.album_id.is_empty()
            && meta.album_id == prev_meta.album_id
        {
            return false;
        }

        if let (Some(limit), Some(a), Some(b)) = (c.max_bpm_delta, meta.bpm, prev_meta.bpm) {
            if (a - b).abs() > limit {
                return false;
            }
        }

        true
    }

    /// The track nearest `waypoint` that the constraints accept. `scratch`
    /// is the caller's, kept from one waypoint to the next.
    fn snap(
        &self,
        waypoint: &[f32],
        chosen: &[usize],
        used: &HashSet<usize>,
        c: &Constraints,
        scratch: &mut (Vec<f32>, Vec<usize>),
    ) -> Option<usize> {
        let (sims, order) = scratch;
        sims.resize(self.space.n_tracks, 0.0);
        self.space.similarities_into(waypoint, sims);
        ranked(sims, order, RANKED_FIRST).find(|&j| !used.contains(&j) && self.allowed(j, chosen, c))
    }

    // ----------------------------------------------------------------- modes

    pub fn interpolate(
        &self,
        from_id: i64,
        to_id: i64,
        steps: usize,
        c: &Constraints,
    ) -> Vec<Step> {
        let _request = Request::start();
        let (Some(&a), Some(&b)) = (self.index_of.get(&from_id), self.index_of.get(&to_id)) else {
            return Vec::new();
        };
        if self.catalog.is_blocked(a) || self.catalog.is_blocked(b) {
            return Vec::new();
        }
        let d = self.space.n_dims;
        let start = self.space.row(a).to_vec();
        let end = self.space.row(b).to_vec();

        let mut chosen = vec![a];
        let mut used: HashSet<usize> = HashSet::new();
        self.take(&mut used, a);
        self.take(&mut used, b);

        let mut scratch = Default::default();
        for step in 1..steps.saturating_sub(1) {
            let t = step as f32 / (steps - 1) as f32;
            let waypoint: Vec<f32> = (0..d).map(|k| (1.0 - t) * start[k] + t * end[k]).collect();
            match self.snap(&waypoint, &chosen, &used, c, &mut scratch) {
                Some(pick) => {
                    chosen.push(pick);
                    self.take(&mut used, pick);
                }
                None => break,
            }
        }
        chosen.push(b);
        chosen.into_iter().map(|i| self.step(i, None)).collect()
    }

    /// The tracks a path from `a` to `b` may pass through: those nearest to
    /// points along the straight line between them, the two ends, and every
    /// release of each.
    ///
    /// A path wanders off that line, but not far, and the space is too big to
    /// look further: a kNN graph over all of it is every row against every
    /// row, minutes on a server's space of a few hundred thousand tracks, all
    /// of it holding the engine every other request waits on.
    fn corridor(&self, a: usize, b: usize, width: usize) -> Vec<usize> {
        let d = self.space.n_dims;
        let (start, end) = (self.space.row(a), self.space.row(b));
        let mut rows: HashSet<usize> = HashSet::from([a, b]);
        // The waypoints are independent, so they are looked around at once.
        // The rows come out the same in any order: they are sorted below.
        let around: Vec<Vec<usize>> = pool().install(|| {
            (0..=CORRIDOR_WAYPOINTS)
                .into_par_iter()
                .map_init(
                    || vec![0.0f32; self.space.n_tracks],
                    |sims, step| {
                        let t = step as f32 / CORRIDOR_WAYPOINTS as f32;
                        let waypoint: Vec<f32> = (0..d).map(|k| (1.0 - t) * start[k] + t * end[k]).collect();
                        self.space.similarities_into(&waypoint, sims);
                        self.mask_blocked(sims);
                        crate::space::top_k(sims, width)
                            .into_iter()
                            .filter(|&j| sims[j].is_finite())
                            .collect()
                    },
                )
                .collect()
        });
        rows.extend(around.into_iter().flatten());
        let twins: Vec<usize> = rows.iter().flat_map(|&i| self.catalog.twins(i).iter().copied()).collect();
        rows.extend(twins.into_iter().filter(|&j| !self.catalog.is_blocked(j)));
        let mut rows: Vec<usize> = rows.into_iter().collect();
        rows.sort_unstable();
        rows
    }

    /// kNN graph over `rows` alone, keyed by space row, edges weighted by
    /// cosine distance. Rows shared out over the scan threads, one buffer per
    /// worker.
    fn knn_among(&self, rows: &[usize], k: usize) -> HashMap<usize, Vec<(usize, f32)>> {
        let m = rows.len();
        let mut graph: Vec<Vec<(usize, f32)>> = vec![Vec::new(); m];
        pool().install(|| {
            graph.par_iter_mut().enumerate().for_each_init(
                || vec![0.0f32; m],
                |sims, (i, edges)| {
                    let row = self.space.row(rows[i]);
                    dots(row, sims, |j| self.space.row(rows[j]));
                    sims[i] = f32::NEG_INFINITY;
                    *edges = crate::space::top_k(sims, k)
                        .into_iter()
                        .filter(|&j| sims[j].is_finite())
                        .map(|j| (rows[j], 1.0 - sims[j]))
                        .collect();
                },
            );
        });

        rows.iter().copied().zip(graph).collect()
    }

    /// Order tracks so that consecutive ones sit close together in the space:
    /// a greedy nearest-neighbour tour, then 2-opt until it stops improving.
    ///
    /// An *open* path, not a tour, a playlist ends rather than returning to
    /// where it began, so the last point has no outgoing edge and reversing
    /// the final segment re-hangs one edge instead of two.
    ///
    /// `from` anchors the walk to a track already playing: it is measured from
    /// but never returned. Ids the space does not hold are dropped, since
    /// there is no distance to place them by; the caller decides where those
    /// end up.
    pub fn shortest_path_order(&self, track_ids: &[i64], from: Option<i64>) -> Vec<i64> {
        /// Above this the pairwise matrix stops being worth its memory and
        /// 2-opt stops being worth its time. `LIST_CAP` keeps a queue an order
        /// of magnitude under it in practice.
        const SORT_CAP: usize = 1024;

        // Positions, not rows: a queue may hold the same track twice, and both
        // copies have to come out the other side.
        let placeable: Vec<(usize, usize)> = track_ids
            .iter()
            .enumerate()
            .filter_map(|(pos, id)| self.index_of.get(id).map(|&row| (pos, row)))
            .collect();

        if placeable.len() < 3 || placeable.len() > SORT_CAP {
            return placeable.iter().map(|&(pos, _)| track_ids[pos]).collect();
        }

        // Node 0 is the anchor when there is one, so it can be pinned at the
        // front and stripped at the end without a second bookkeeping pass.
        let anchor = from.and_then(|id| self.index_of.get(&id).copied());
        let mut rows: Vec<usize> = Vec::with_capacity(placeable.len() + 1);
        rows.extend(anchor);
        rows.extend(placeable.iter().map(|&(_, row)| row));

        // Cosine distance, over rows the weighted space already normalised.
        let n = rows.len();
        let mut dist = vec![0.0f32; n * n];
        for a in 0..n {
            for b in (a + 1)..n {
                let (x, y) = (self.space.row(rows[a]), self.space.row(rows[b]));
                let d = 1.0 - dot(x, y);
                dist[a * n + b] = d;
                dist[b * n + a] = d;
            }
        }
        let d = |a: usize, b: usize| dist[a * n + b];

        // Greedy nearest neighbour. Without an anchor the first node stays
        // first, so sorting does not also change what plays next.
        let mut tour: Vec<usize> = vec![0];
        let mut left: Vec<usize> = (1..n).collect();
        while !left.is_empty() {
            let last = *tour.last().unwrap();
            let pick = left
                .iter()
                .enumerate()
                .min_by(|a, b| d(last, *a.1).total_cmp(&d(last, *b.1)))
                .map(|(i, _)| i)
                .unwrap();
            tour.push(left.remove(pick));
        }

        // 2-opt, leaving tour[0] alone. Bounded rather than run to a fixed
        // point: the epsilon already rules out cycling on near-equal edges,
        // and this keeps a pathological queue from stalling the UI thread.
        for _ in 0..32 {
            let mut improved = false;
            for i in 1..n - 1 {
                for j in (i + 1)..n {
                    let prev = tour[i - 1];
                    let (head, tail) = (tour[i], tour[j]);
                    let (removed, added) = if j + 1 < n {
                        let next = tour[j + 1];
                        (d(prev, head) + d(tail, next), d(prev, tail) + d(head, next))
                    } else {
                        (d(prev, head), d(prev, tail))
                    };

                    if added + 1e-6 < removed {
                        tour[i..=j].reverse();
                        improved = true;
                    }
                }
            }
            if !improved {
                break;
            }
        }

        // Node k > 0 is placeable[k - 1] when an anchor took node 0.
        let offset = usize::from(anchor.is_some());
        tour.into_iter()
            .filter(|&node| !(anchor.is_some() && node == 0))
            .map(|node| track_ids[placeable[node - offset].0])
            .collect()
    }

    /// Dijkstra over a kNN graph of the corridor between the two ends.
    /// Usually better than `interpolate`: a straight line through a
    /// high-dimensional space crosses empty regions, whereas this stays on the
    /// data manifold.
    ///
    /// A path that cannot get through is tried again in a corridor twice as
    /// wide, unless the first try already took half of `budget`: the wider one
    /// looks through twice the rows, and would overrun it. The even path of
    /// `steps` stands in then, rather than nothing.
    pub fn graph_path(&self, from_id: i64, to_id: i64, k: usize, steps: usize, budget: Duration) -> Vec<Step> {
        let _request = Request::start();
        let (Some(&start), Some(&goal)) = (self.index_of.get(&from_id), self.index_of.get(&to_id))
        else {
            return Vec::new();
        };
        if self.catalog.is_blocked(start) || self.catalog.is_blocked(goal) {
            return Vec::new();
        }

        let started = Instant::now();
        let through = |width: usize| {
            let graph = self.knn_among(&self.corridor(start, goal, width), k);
            self.walk(start, goal, &graph)
        };
        let walked = match through(CORRIDOR_WIDTH) {
            Some(walked) => walked,
            None if started.elapsed() * 2 >= budget => {
                return self.interpolate(from_id, to_id, steps, &Constraints::default());
            }
            None => through(2 * CORRIDOR_WIDTH).unwrap_or_default(),
        };
        walked.into_iter().map(|i| self.step(i, None)).collect()
    }

    /// Dijkstra from `start` to `goal`, the rows on the way, both ends
    /// included. `None` when the graph does not join them.
    fn walk(&self, start: usize, goal: usize, graph: &HashMap<usize, Vec<(usize, f32)>>) -> Option<Vec<usize>> {
        let mut best: HashMap<usize, f32> = HashMap::from([(start, 0.0)]);
        let mut previous: HashMap<usize, usize> = HashMap::new();
        // A song's releases are one place on the way: reaching a song closes
        // all of them, so the path cannot step onto it a second time, and the
        // way on is through any of their edges, since a song's nearest
        // neighbours are mostly its own other releases and closing them alone
        // could leave it none. An edge to a release of the destination
        // arrives at the destination.
        let mut visited: HashSet<usize> = HashSet::new();
        let goal_twins: HashSet<usize> = self.catalog.twins(goal).iter().copied().collect();
        let mut queue = BinaryHeap::new();
        queue.push(Entry {
            cost: 0.0,
            node: start,
        });

        while let Some(Entry { cost, node }) = queue.pop() {
            if !visited.insert(node) {
                continue;
            }
            if node == goal {
                break;
            }
            let twins = self.catalog.twins(node);
            visited.extend(twins.iter().filter(|&&twin| twin != goal));
            let edges = std::iter::once(node)
                .chain(twins.iter().copied())
                .filter_map(|from| graph.get(&from))
                .flat_map(|edges| edges.iter().copied());
            for (neighbour, edge) in edges {
                let neighbour = if goal_twins.contains(&neighbour) { goal } else { neighbour };
                if visited.contains(&neighbour) {
                    continue;
                }
                // Nudge away from same-artist chains.
                let penalty = if self.catalog.get(neighbour).artist_id == self.catalog.get(node).artist_id {
                    0.05
                } else {
                    0.0
                };
                let new_cost = cost + edge + penalty;
                if new_cost < *best.get(&neighbour).unwrap_or(&f32::INFINITY) {
                    best.insert(neighbour, new_cost);
                    previous.insert(neighbour, node);
                    queue.push(Entry {
                        cost: new_cost,
                        node: neighbour,
                    });
                }
            }
        }

        if goal != start && !previous.contains_key(&goal) {
            return None;
        }

        let mut path = vec![goal];
        while *path.last().unwrap() != start {
            path.push(previous[path.last().unwrap()]);
        }
        path.reverse();
        Some(path)
    }

    /// How well each track's audio matches a text embedding, blocked rows at
    /// minus infinity. `None` when the catalog carries no CLAP vectors, or
    /// ones of a different width than the text tower's.
    fn text_similarities(&self, clap: &[f32]) -> Option<Vec<f32>> {
        let matrix = self.catalog.clap.as_ref()?;
        let dims = self.catalog.clap_dims;
        if dims == 0 || clap.len() != dims {
            return None;
        }

        // On this thread even when it is alone: the scan is bound by memory,
        // not the cores, so splitting it gains little, and sixteen moods at
        // once took twice as long split.
        let mut sims = vec![0.0f32; self.catalog.len()];
        dots(clap, &mut sims, |i| &matrix[i * dims..(i + 1) * dims]);
        self.mask_blocked(&mut sims);
        Some(sims)
    }

    /// Indices of the tracks whose audio best matches a text embedding.
    pub fn text_anchors(&self, clap: &[f32], k: usize) -> Vec<usize> {
        match self.text_similarities(clap) {
            Some(sims) => crate::space::top_k(&sims, k),
            None => Vec::new(),
        }
    }

    /// A destination in the space for a described sound.
    ///
    /// Not the text embedding through the audio PCA: CLAP has a modality gap,
    /// so those coordinates encode the gap rather than the content and a walk
    /// never arrives. Averaging the best-matching tracks stays inside the
    /// audio distribution.
    pub fn text_target(&self, clap: &[f32], k: usize) -> Option<Vec<f32>> {
        let anchors = self.text_anchors(clap, k);
        if anchors.is_empty() {
            return None;
        }
        let d = self.space.n_dims;
        let mut target = vec![0.0f32; d];
        for &i in &anchors {
            let row = self.space.row(i);
            for (t, v) in target.iter_mut().zip(row) {
                *t += v;
            }
        }
        let scale = 1.0 / anchors.len() as f32;
        for t in target.iter_mut() {
            *t *= scale;
        }
        Some(target)
    }

    /// Walk from a track towards a described sound.
    pub fn drift_to_text(
        &self,
        from_id: i64,
        clap: &[f32],
        steps: usize,
        k: usize,
        c: &Constraints,
    ) -> Vec<Step> {
        let _request = Request::start();
        let Some(&start_index) = self.index_of.get(&from_id) else {
            return Vec::new();
        };
        if self.catalog.is_blocked(start_index) {
            return Vec::new();
        }
        let Some(target) = self.text_target(clap, k) else {
            return Vec::new();
        };
        let start = self.space.row(start_index).to_vec();

        let mut chosen = vec![start_index];
        let mut used: HashSet<usize> = HashSet::new();
        self.take(&mut used, start_index);

        let mut scratch = Default::default();
        for step in 1..steps {
            let t = step as f32 / (steps - 1) as f32;
            let waypoint: Vec<f32> = start
                .iter()
                .zip(&target)
                .map(|(s, g)| (1.0 - t) * s + t * g)
                .collect();
            match self.snap(&waypoint, &chosen, &used, c, &mut scratch) {
                Some(pick) => {
                    chosen.push(pick);
                    self.take(&mut used, pick);
                }
                None => break,
            }
        }
        chosen.into_iter().map(|i| self.step(i, None)).collect()
    }

    /// Tracks that sound like a description, with no track to start from.
    ///
    /// Picked on CLAP's own text-to-audio score rather than a point in the
    /// space: there is no walk to keep inside the audio distribution, only a
    /// ranking, and that is what CLAP measures directly. Straight top-k is
    /// one artist's back catalogue more often than not, so the same pull
    /// radio uses applies here, and the constraints stop an album running
    /// twice in a row. Then ordered through the space, so the set plays as a
    /// sequence rather than a ranking.
    pub fn mood(
        &self,
        clap: &[f32],
        count: usize,
        artist_penalty: f32,
        c: &Constraints,
    ) -> Vec<Step> {
        let _request = Request::start();
        let Some(sims) = self.text_similarities(clap) else {
            return Vec::new();
        };
        // The greedy pick only ever reaches this far down the ranking, and
        // scanning the pool is cheaper than re-sorting the corpus per step.
        let pool: Vec<usize> = crate::space::top_k(&sims, (count * 10).max(200))
            .into_iter()
            .filter(|&j| sims[j].is_finite())
            .collect();

        let mut chosen: Vec<usize> = Vec::with_capacity(count);
        let mut taken: HashSet<usize> = HashSet::new();
        let mut uses: HashMap<i64, usize> = HashMap::new();
        while chosen.len() < count {
            let pick = pool
                .iter()
                .copied()
                .filter(|j| !taken.contains(j) && self.allowed(*j, &chosen, c))
                .map(|j| {
                    let artist = self.catalog.get(j).artist_id;
                    let times = uses.get(&artist).copied().unwrap_or(0);
                    (j, sims[j] - artist_penalty * times as f32)
                })
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(Ordering::Equal));
            let Some((pick, _)) = pick else { break };
            let artist = self.catalog.get(pick).artist_id;
            if artist != -1 {
                *uses.entry(artist).or_insert(0) += 1;
            }
            chosen.push(pick);
            self.take(&mut taken, pick);
        }

        let ids: Vec<i64> = chosen
            .iter()
            .map(|&i| self.catalog.get(i).track_id)
            .collect();
        self.shortest_path_order(&ids, None)
            .into_iter()
            .filter_map(|id| self.index_of.get(&id).copied())
            .map(|i| self.step(i, Some(sims[i])))
            .collect()
    }

    /// One track's CLAP vector, if it has one. A track analysed before the
    /// embeddings were stored has a row of zeros instead.
    fn clap_row(&self, i: usize) -> Option<&[f32]> {
        let dims = self.catalog.clap_dims;
        let row = self.catalog.clap.as_ref()?.get(i * dims..(i + 1) * dims)?;
        row.iter().any(|v| *v != 0.0).then_some(row)
    }

    /// See `text_baseline`, over this catalogue's CLAP vectors.
    pub fn text_baseline(&self, phrases: &[Vec<f32>]) -> Vec<(f32, f32)> {
        let clap = self.catalog.clap.as_deref().map_or(&[][..], Vec::as_slice);
        text_baseline(clap, self.catalog.clap_dims, phrases)
    }

    /// How much more than the average track this one sounds like each
    /// phrase, in spreads, row-aligned with `phrases`. `None` when the space
    /// does not hold the track or has no CLAP vector for it.
    pub fn describe(&self, track_id: i64, phrases: &[Vec<f32>], baseline: &[(f32, f32)]) -> Option<Vec<f32>> {
        let row = self.clap_row(*self.index_of.get(&track_id)?)?;
        Some(
            phrases
                .iter()
                .zip(baseline)
                .map(|(phrase, (mean, spread))| (dot(row, phrase) - mean) / spread)
                .collect(),
        )
    }

    /// How close each track sounds to `direction`, 0 to 1 (`closeness_of`),
    /// measured against the whole space as `describe` measures a phrase. A
    /// track with no CLAP vector, or not in the space, is left out; none is
    /// close at all to a direction of another length than the CLAP rows.
    pub fn closeness(&self, ids: &[i64], direction: &[f32]) -> HashMap<i64, f32> {
        if direction.len() != self.catalog.clap_dims {
            return HashMap::new();
        }
        let phrases = [direction.to_vec()];
        let baseline = self.text_baseline(&phrases);
        ids.iter()
            .filter_map(|&id| {
                let z = *self.describe(id, &phrases, &baseline)?.first()?;
                Some((id, crate::sets::closeness_of(z)))
            })
            .collect()
    }
}

/// One direction from several word embeddings: their mean, L2-normalised.
/// `None` for no vectors, vectors of different lengths, or a zero mean.
pub fn mean_direction(vectors: &[&[f32]]) -> Option<Vec<f32>> {
    let dims = vectors.first()?.len();
    if dims == 0 || vectors.iter().any(|v| v.len() != dims) {
        return None;
    }
    let mut mean = vec![0.0f32; dims];
    for v in vectors {
        for (m, x) in mean.iter_mut().zip(*v) {
            *m += x;
        }
    }
    let n = vectors.len() as f32;
    mean.iter_mut().for_each(|m| *m /= n);
    let norm = mean.iter().map(|m| m * m).sum::<f32>().sqrt();
    if norm < 1e-6 {
        return None;
    }
    mean.iter_mut().for_each(|m| *m /= norm);
    Some(mean)
}

/// Where each phrase's similarity sits across the corpus: (mean, spread),
/// over `clap`'s rows of `dims`. Depends on the corpus alone, so it is worked
/// out once per load. A free function so it can run on a shared copy of the
/// vectors, without the navigator they belong to.
///
/// Without it the words that describe a track best are the ones that
/// describe every track: "music" matches anything, "piano" matches far
/// more than it should. Measured against the corpus, a word only scores
/// when this track sounds like it more than the others do.
pub fn text_baseline(clap: &[f32], dims: usize, phrases: &[Vec<f32>]) -> Vec<(f32, f32)> {
    // A track analysed before the embeddings were stored has a row of zeros.
    let rows: Vec<&[f32]> = clap
        .chunks_exact(dims.max(1))
        .filter(|row| row.iter().any(|v| *v != 0.0))
        .collect();
    phrases
        .iter()
        .map(|phrase| {
            if rows.is_empty() || phrase.len() != dims {
                return (0.0, 1.0);
            }
            let mut sims = vec![0.0f32; rows.len()];
            dots(phrase, &mut sims, |i| rows[i]);
            let mean = sims.iter().sum::<f32>() / sims.len() as f32;
            let variance = sims.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / sims.len() as f32;
            (mean, variance.sqrt().max(1e-6))
        })
        .collect()
}

/// A walk under way: the rows so far, with the similarity each was reached
/// at, the rows no longer to be taken, and how often each artist has come up.
/// What a wave walks towards: the energy aimed at on each step, and how
/// far from it each row's is.
struct Aim<'a> {
    energy: &'a [f32],
    targets: &'a [f32],
    strength: f32,
    /// How far off the target costs nothing.
    slack: f32,
}

impl Aim<'_> {
    /// What a track of `energy` costs, aiming at `target`.
    fn cost(&self, energy: f32, target: f32) -> f32 {
        self.strength * ((energy - target).abs() - self.slack).max(0.0)
    }
}

struct Walk {
    chosen: Vec<usize>,
    similarity: Vec<Option<f32>>,
    used: HashSet<usize>,
    times: Vec<u16>,
}

impl Walk {
    /// A walk that has already been through `rows`, in order.
    fn new(nav: &Navigator, rows: &[usize]) -> Self {
        let mut walk = Walk {
            chosen: Vec::with_capacity(rows.len()),
            similarity: Vec::with_capacity(rows.len()),
            used: HashSet::new(),
            times: vec![0u16; nav.catalog.artist_count()],
        };
        for &i in rows {
            walk.push(nav, i, None);
        }
        walk
    }

    fn push(&mut self, nav: &Navigator, i: usize, similarity: Option<f32>) {
        self.chosen.push(i);
        self.similarity.push(similarity);
        nav.take(&mut self.used, i);
        if let Some(artist) = nav.catalog.artist(i) {
            self.times[artist as usize] = self.times[artist as usize].saturating_add(1);
        }
    }

    fn steps(self, nav: &Navigator) -> Vec<Step> {
        self.chosen.into_iter().zip(self.similarity).map(|(i, sim)| nav.step(i, sim)).collect()
    }
}

/// `keep` rows of `rows`, spread evenly, the first and last among them.
fn thin(rows: &[usize], keep: usize) -> Vec<usize> {
    if rows.len() <= keep || keep < 2 {
        return rows.iter().copied().take(keep.max(rows.len().min(1))).collect();
    }
    (0..keep).map(|k| rows[k * (rows.len() - 1) / (keep - 1)]).collect()
}

/// Min-heap entry for Dijkstra. BinaryHeap is a max-heap, so the ordering is
/// reversed on cost.
struct Entry {
    cost: f32,
    node: usize,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.cost == other.cost && self.node == other.node
    }
}
impl Eq for Entry {}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .cost
            .partial_cmp(&self.cost)
            .unwrap_or(Ordering::Equal)
            .then(other.node.cmp(&self.node))
    }
}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TrackMeta;

    /// Points on a unit circle, one per track id. Cosine distance between two
    /// of them grows with the angle between them, so the shortest route
    /// through a set of them is simply angle order, which makes the expected
    /// answer something the test can state rather than recompute.
    fn navigator(angles_deg: &[(i64, f32)]) -> Navigator {
        let mut unit = Vec::new();
        let mut tracks = Vec::new();
        let mut index_of = HashMap::new();

        for (row, &(id, degrees)) in angles_deg.iter().enumerate() {
            let radians = degrees.to_radians();
            unit.push(radians.cos());
            unit.push(radians.sin());
            tracks.push(TrackMeta {
                track_id: id,
                ..Default::default()
            });
            index_of.insert(id, row);
        }

        Navigator {
            space: Arc::new(WeightedSpace {
                unit,
                n_tracks: angles_deg.len(),
                n_dims: 2,
                scale: vec![1.0, 1.0],
            }),
            catalog: Arc::new(Catalog::new(tracks, None, 0, HashSet::new())),
            index_of: Arc::new(index_of),
            atlas: None,
        }
    }

    /// The fixture's catalogue, which nothing else holds yet.
    fn catalog(nav: &mut Navigator) -> &mut Catalog {
        Arc::get_mut(&mut nav.catalog).expect("a fixture's catalogue is its own")
    }

    /// The fixture with a one-dimensional CLAP score and an artist per
    /// track, so a mood's picks are something the test can state.
    fn scored(rows: &[(i64, f32, f32, i64)]) -> Navigator {
        let angles: Vec<(i64, f32)> = rows.iter().map(|&(id, angle, _, _)| (id, angle)).collect();
        let mut nav = navigator(&angles);
        let mut tracks = nav.catalog.tracks.to_vec();
        for (track, &(_, _, _, artist)) in tracks.iter_mut().zip(rows) {
            track.artist_id = artist;
        }
        let clap = Arc::new(rows.iter().map(|&(_, _, score, _)| score).collect());
        nav.catalog = Arc::new(Catalog::new(tracks, Some(clap), 1, HashSet::new()));
        nav
    }

    fn ids(steps: &[Step]) -> Vec<i64> {
        let mut ids: Vec<i64> = steps.iter().map(|s| s.track.track_id).collect();
        ids.sort();
        ids
    }

    fn fixture() -> Navigator {
        navigator(&[
            (10, 0.0),
            (11, 10.0),
            (12, 20.0),
            (13, 30.0),
            (14, 40.0),
            (15, 50.0),
        ])
    }

    #[test]
    fn orders_by_distance_from_the_anchor() {
        let nav = fixture();
        // Shuffled, and not starting at the track nearest the anchor, so
        // input order and the answer cannot coincide by luck.
        assert_eq!(
            nav.shortest_path_order(&[13, 11, 15, 12, 14], Some(10)),
            vec![11, 12, 13, 14, 15]
        );
    }

    #[test]
    fn without_an_anchor_the_first_track_stays_first() {
        let nav = fixture();
        let ordered = nav.shortest_path_order(&[13, 11, 15, 12, 14], None);
        assert_eq!(ordered[0], 13, "the anchorless start is held in place");

        // Whatever route it picks from there, nothing may be lost or repeated.
        let mut seen = ordered.clone();
        seen.sort();
        assert_eq!(seen, vec![11, 12, 13, 14, 15]);
    }

    #[test]
    fn drops_ids_the_space_does_not_hold() {
        let nav = fixture();
        assert_eq!(
            nav.shortest_path_order(&[14, 999, 12, 998, 11], Some(10)),
            vec![11, 12, 14]
        );
    }

    #[test]
    fn returns_every_placeable_input_even_when_repeated() {
        // A queue cannot hold the same recording twice, so this should not
        // come up, but ordering is a pure reshuffle and must not be the
        // thing that silently drops a track if it ever does.
        let nav = fixture();
        let ordered = nav.shortest_path_order(&[14, 12, 14, 11], Some(10));

        let mut seen = ordered.clone();
        seen.sort();
        assert_eq!(seen, vec![11, 12, 14, 14], "nothing in, nothing lost");

        // Two copies sit at zero distance, so nothing can come between them.
        let first = ordered.iter().position(|&id| id == 14).unwrap();
        assert_eq!(ordered[first + 1], 14);
    }

    #[test]
    fn too_few_to_reorder_passes_through() {
        let nav = fixture();
        assert_eq!(nav.shortest_path_order(&[14, 11], Some(10)), vec![14, 11]);
        assert!(nav.shortest_path_order(&[], Some(10)).is_empty());
    }

    #[test]
    fn several_words_are_one_direction_between_them() {
        let (a, b) = ([1.0f32, 0.0], [0.0f32, 1.0]);
        let mean = mean_direction(&[&a, &b]).unwrap();
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert!((mean[0] - half).abs() < 1e-6 && (mean[1] - half).abs() < 1e-6, "{mean:?}");
        assert_eq!(mean_direction(&[&a]).unwrap(), vec![1.0, 0.0]);
        assert!(mean_direction(&[]).is_none());
        assert!(mean_direction(&[&a, &[1.0, 0.0, 0.0]]).is_none(), "of different towers");
        assert!(mean_direction(&[&a, &[-1.0, 0.0]]).is_none(), "cancelling out");
    }

    #[test]
    fn closeness_is_measured_against_the_space_and_needs_a_clap_vector() {
        let mut nav = navigator(&[(10, 0.0), (11, 10.0), (12, 20.0), (13, 30.0)]);
        catalog(&mut nav).clap = Some(vec![0.9, 0.1, 0.9, 0.6, 0.9, 0.1, 0.0, 0.0].into());
        catalog(&mut nav).clap_dims = 2;
        let close = nav.closeness(&[10, 11, 12, 13, 99], &[0.0, 1.0]);
        assert!(close[&11] > 0.8 && close[&10] < 0.5, "{close:?}");
        assert_eq!(close[&10], close[&12]);
        assert!(!close.contains_key(&13) && !close.contains_key(&99), "no vector, or not in the space");
        assert!(nav.closeness(&[10, 11], &[0.0, 1.0, 0.0]).is_empty(), "a direction of another tower");
        assert!(nav.closeness(&[10, 11], &[1.0]).is_empty(), "a direction of another tower");
    }

    /// Every track scores high on the first phrase and only track 11 on the
    /// second: measured against the corpus, the second describes 11 better.
    #[test]
    fn describe_favours_what_sets_a_track_apart() {
        let mut nav = navigator(&[(10, 0.0), (11, 10.0), (12, 20.0)]);
        catalog(&mut nav).clap = Some(vec![0.9, 0.1, 0.9, 0.6, 0.9, 0.1].into());
        catalog(&mut nav).clap_dims = 2;
        let phrases = vec![vec![1.0, 0.0], vec![0.0, 1.0]];
        let baseline = nav.text_baseline(&phrases);
        let scores = nav.describe(11, &phrases, &baseline).unwrap();
        assert!(scores[1] > 1.0, "{scores:?}");
        assert!(scores[1] > scores[0], "{scores:?}");
    }

    #[test]
    fn describe_needs_a_clap_vector() {
        let mut nav = navigator(&[(10, 0.0), (11, 10.0)]);
        catalog(&mut nav).clap = Some(vec![0.5, 0.5, 0.0, 0.0].into());
        catalog(&mut nav).clap_dims = 2;
        let phrases = vec![vec![1.0, 0.0]];
        let baseline = nav.text_baseline(&phrases);
        assert!(nav.describe(11, &phrases, &baseline).is_none());
        assert!(nav.describe(99, &phrases, &baseline).is_none());
        assert!(nav.describe(10, &phrases, &baseline).is_some());
    }

    #[test]
    fn mood_takes_the_tracks_that_match_best() {
        let nav = scored(&[
            (10, 0.0, 0.1, 1),
            (11, 10.0, 0.9, 2),
            (12, 20.0, 0.3, 3),
            (13, 30.0, 0.8, 4),
            (14, 40.0, 0.7, 5),
        ]);
        let picked = nav.mood(&[1.0], 3, 0.0, &Constraints::default());
        assert_eq!(ids(&picked), vec![11, 13, 14]);
    }

    /// The top three are one artist's; with the pull on, the second pick
    /// goes to the other artist even though it scores lower.
    #[test]
    fn mood_spreads_across_artists() {
        let nav = scored(&[
            (10, 0.0, 0.90, 1),
            (11, 10.0, 0.89, 1),
            (12, 20.0, 0.88, 1),
            (13, 30.0, 0.80, 2),
        ]);
        let unconstrained = Constraints {
            artist_cooldown: 0,
            ..Constraints::default()
        };
        let picked = nav.mood(&[1.0], 2, 0.2, &unconstrained);
        assert_eq!(ids(&picked), vec![10, 13]);
    }

    #[test]
    fn mood_without_clap_vectors_finds_nothing() {
        assert!(fixture().mood(&[1.0], 3, 0.1, &Constraints::default()).is_empty());
    }

    /// One artist's songs round the circle, some on two releases: rows with
    /// the same title once release wording is set aside are one recording.
    fn with_twins(rows: &[(i64, f32, &str)]) -> Navigator {
        let angles: Vec<(i64, f32)> = rows.iter().map(|&(id, angle, _)| (id, angle)).collect();
        let mut nav = navigator(&angles);
        let mut tracks = nav.catalog.tracks.to_vec();
        for (track, &(_, _, title)) in tracks.iter_mut().zip(rows) {
            track.title = title.into();
            track.artist_id = 1;
        }
        nav.catalog = Arc::new(Catalog::new(tracks, None, 0, HashSet::new()));
        nav
    }

    const TWINS: [(i64, f32, &str); 8] = [
        (1, 0.0, "a"),
        (2, 1.0, "a (2011 Remaster)"),
        (3, 2.0, "b"),
        (4, 3.0, "b - Single Version"),
        (5, 10.0, "c"),
        (6, 11.0, "c [Deluxe Edition]"),
        (7, 20.0, "d"),
        (8, 30.0, "e"),
    ];

    /// No constraint that would keep a twin out on its own account.
    fn loose() -> Constraints {
        Constraints {
            artist_cooldown: 0,
            allow_same_album_consecutive: true,
            ..Constraints::default()
        }
    }

    fn assert_no_song_twice(nav: &Navigator, steps: &[Step]) {
        let songs: Vec<String> = steps
            .iter()
            .map(|step| crate::recording::song_title(&step.track.title))
            .collect();
        let unique: HashSet<&String> = songs.iter().collect();
        assert_eq!(unique.len(), songs.len(), "a song twice in {songs:?}");
        assert!(!steps.is_empty());
        let _ = nav;
    }

    #[test]
    fn neighbours_skip_other_releases_and_still_fill_the_count() {
        let nav = with_twins(&TWINS);
        let found = nav.neighbours(1, 3, false);
        assert_eq!(ids(&found), vec![3, 5, 7]);
    }

    #[test]
    fn radio_never_plays_a_song_twice() {
        let nav = with_twins(&TWINS);
        let walk = nav.radio_nearest(1, 5, 0.0, &loose(), &History::default());
        assert_eq!(ids(&walk), vec![1, 3, 5, 7, 8]);
    }

    #[test]
    fn interpolate_never_plays_a_song_twice() {
        let nav = with_twins(&TWINS);
        let walk = nav.interpolate(1, 8, 6, &loose());
        assert_no_song_twice(&nav, &walk);
        assert_eq!(walk.last().map(|step| step.track.track_id), Some(8));
    }

    #[test]
    fn graph_path_never_steps_onto_a_twin() {
        let nav = with_twins(&TWINS);
        let path = nav.graph_path(1, 8, 4, 6, Duration::MAX);
        assert_no_song_twice(&nav, &path);
        assert_eq!(path.first().map(|step| step.track.track_id), Some(1));
        assert_eq!(path.last().map(|step| step.track.track_id), Some(8));
    }

    #[test]
    fn mood_never_takes_a_song_twice() {
        let mut nav = with_twins(&TWINS);
        // The twins score highest, both of each pair.
        catalog(&mut nav).clap = Some(vec![0.9, 0.9, 0.8, 0.8, 0.7, 0.7, 0.1, 0.1].into());
        catalog(&mut nav).clap_dims = 1;
        let picked = nav.mood(&[1.0], 3, 0.0, &loose());
        assert_no_song_twice(&nav, &picked);
        assert_eq!(picked.len(), 3);
    }

    /// 1 and 2 are one song, and only 2 has an edge on to 3: the song is left
    /// through its other release rather than being a dead end.
    #[test]
    fn graph_path_leaves_a_song_through_any_of_its_releases() {
        let nav = with_twins(&[(1, 0.0, "a"), (2, 4.0, "a - Remastered"), (3, 6.0, "b"), (4, 20.0, "c")]);
        let path = nav.graph_path(1, 3, 1, 6, Duration::MAX);
        assert_eq!(ids(&path), vec![1, 3]);
    }

    /// An atlas over the fixture as given: no crowding unless said, and
    /// every row's region.
    fn with_atlas(nav: &mut Navigator, crowding: Vec<f32>, region: Vec<u16>, centroids_deg: &[f32]) {
        let centroids = centroids_deg.iter().flat_map(|a| [a.to_radians().cos(), a.to_radians().sin()]).collect();
        nav.atlas = Some(Arc::new(Atlas {
            built_at: "t".into(),
            crowding,
            region,
            centroids,
            n_regions: centroids_deg.len(),
            n_dims: 2,
        }));
    }

    /// 11 at 10° is a hair nearer 10 than 12 at 10.5°, but sits in a crowd:
    /// radio takes 12 first once it knows.
    #[test]
    fn radio_steps_around_a_crowd() {
        let mut nav = navigator(&[(10, 0.0), (11, 10.0), (12, 10.5), (13, 90.0)]);
        let first = |nav: &Navigator| nav.radio_nearest(10, 2, 0.0, &loose(), &History::default())[1].track.track_id;
        assert_eq!(first(&nav), 11);
        with_atlas(&mut nav, vec![0.0, 0.9, 0.0, 0.0], vec![0; 4], &[0.0]);
        assert_eq!(first(&nav), 12);
        let similarity = nav.radio_nearest(10, 2, 0.0, &loose(), &History::default())[1].similarity.unwrap();
        assert!((similarity - 10.5f32.to_radians().cos()).abs() < 1e-5, "reported as it always was: {similarity}");
    }

    #[test]
    fn radio_passes_over_what_was_heard_lately() {
        let nav = navigator(&[(10, 0.0), (11, 10.0), (12, 10.5), (13, 90.0)]);
        let history = History {
            heard: HashMap::from([(11, 5)]),
            ..History::default()
        };
        assert_eq!(nav.radio_nearest(10, 2, 0.0, &loose(), &history)[1].track.track_id, 12);
    }

    /// Three regions of 20 tracks round the circle: the liked one at 0° to
    /// 19°, a near one from 40°, a far one from 180°.
    fn regions() -> Navigator {
        let mut rows = Vec::new();
        let mut region = Vec::new();
        for (r, from) in [(0u16, 0.0f32), (1, 40.0), (2, 180.0)] {
            for k in 0..20 {
                rows.push((100 * (r as i64 + 1) + k, from + k as f32));
                region.push(r);
            }
        }
        let mut nav = navigator(&rows);
        let n = rows.len();
        with_atlas(&mut nav, vec![0.0; n], region, &[9.5, 49.5, 189.5]);
        nav
    }

    fn excursion(nav: &Navigator, seed: Option<i64>, skip: u32, history: &History) -> Vec<i64> {
        let atlas = nav.atlas.clone().unwrap();
        nav.excursion(seed, skip, 10, 0.0, history, &atlas, &loose(), Duration::MAX)
            .iter()
            .map(|step| step.track.track_id)
            .collect()
    }

    #[test]
    fn an_excursion_goes_next_door_and_looks_around() {
        let nav = regions();
        let liked = History {
            liked_tracks: vec![100, 105],
            ..History::default()
        };
        let ids = excursion(&nav, None, 0, &liked);
        assert_eq!(ids.len(), 10);
        assert!(ids[0] < 200, "leaves from home: {ids:?}");
        let inside = ids.iter().filter(|&&id| (200..300).contains(&id)).count();
        assert!(inside >= 5, "most of it in the near region: {ids:?}");
        assert!(!ids.iter().any(|&id| id >= 300), "never as far as the far one: {ids:?}");
    }

    #[test]
    fn asking_again_goes_one_further() {
        let nav = regions();
        let ids = excursion(&nav, Some(103), 1, &History::default());
        assert_eq!(ids[0], 103);
        assert!(ids.iter().filter(|&&id| id >= 300).count() >= 5, "{ids:?}");
    }

    /// What has been heard counts as known: with the near region listened
    /// to, the far one is next door.
    #[test]
    fn listening_somewhere_makes_it_known() {
        let nav = regions();
        let history = History {
            liked_tracks: vec![100],
            heard: HashMap::from([(210, 1)]),
            ..History::default()
        };
        assert!(excursion(&nav, None, 0, &history).iter().any(|&id| id >= 300));
    }

    #[test]
    fn an_excursion_needs_somewhere_to_leave_from() {
        assert!(excursion(&regions(), None, 0, &History::default()).is_empty());
    }

    /// Two pairs that are each other's only neighbour: no corridor joins 1 to
    /// 4. Out of time, the even path stands in for the wider try; given the
    /// time, the answer is what it always was.
    #[test]
    fn graph_path_out_of_time_falls_back_to_the_even_path() {
        let nav = navigator(&[(1, 0.0), (2, 1.0), (3, 50.0), (4, 51.0)]);
        assert!(nav.graph_path(1, 4, 1, 3, Duration::MAX).is_empty());
        let fallback = nav.graph_path(1, 4, 1, 3, Duration::ZERO);
        assert_eq!(ids(&fallback), ids(&nav.interpolate(1, 4, 3, &Constraints::default())));
        assert_eq!(fallback.last().map(|step| step.track.track_id), Some(4));
    }

    /// Thirty tracks 3° apart, ids 100 to 129, each by an artist of its own
    /// unless `artist` says otherwise, and on an album only when `album`
    /// names one. `blocked` hides those artists.
    fn circle(artist: impl Fn(i64) -> i64, album: impl Fn(i64) -> &'static str, blocked: &[i64]) -> Navigator {
        let rows: Vec<(i64, f32)> = (0..30).map(|k| (100 + k, 3.0 * k as f32)).collect();
        let mut nav = navigator(&rows);
        let mut tracks = nav.catalog.tracks.to_vec();
        for track in &mut tracks {
            track.artist_id = artist(track.track_id);
            track.album_id = album(track.track_id).into();
        }
        nav.catalog = Arc::new(Catalog::new(tracks, None, 0, blocked.iter().copied().collect()));
        nav
    }

    fn walked(steps: &[Step]) -> Vec<i64> {
        steps.iter().map(|step| step.track.track_id).collect()
    }

    /// Six liked tracks, newest first, four off a liked album, and one by a
    /// liked artist, which is not a favourite for that.
    fn liked() -> History {
        History {
            liked_tracks: vec![110, 100, 102, 104, 106, 108],
            liked_albums: vec!["fav".into()],
            liked_artists: vec![125],
            ..History::default()
        }
    }

    fn fav_album(id: i64) -> &'static str {
        if (120..124).contains(&id) {
            "fav"
        } else {
            ""
        }
    }

    #[test]
    fn favourites_are_liked_tracks_and_liked_albums_but_not_liked_artists() {
        let nav = circle(|id| id, fav_album, &[104]);
        let within = nav.favourites(&liked());
        let ids: Vec<i64> = (0..30).filter(|&i| within[i]).map(|i| 100 + i as i64).collect();
        assert_eq!(ids, vec![100, 102, 106, 108, 110, 120, 121, 122, 123], "104 is hidden, 125 only by a liked artist");
    }

    /// From a seed that is not one of them, into them, and no further than
    /// them: ten favourites, so the seed and ten, though twenty were asked.
    /// What is not for someone is in none of their walks, nor is another
    /// release of it; one they start from themselves still opens the list.
    #[test]
    fn what_is_refused_is_in_no_walk() {
        let everyone = Constraints::default();
        let refused = HashSet::from([11]);
        let nav = || fixture().without(&refused, &[]);
        assert!(ids(&fixture().neighbours(10, 3, false)).contains(&11), "it would be the nearest");
        assert!(!ids(&nav().neighbours(10, 3, false)).contains(&11));
        assert!(!ids(&nav().radio_nearest(10, 5, 0.0, &everyone, &History::default())).contains(&11));
        assert!(!ids(&nav().interpolate(10, 13, 4, &everyone)).contains(&11));
        assert!(!ids(&nav().graph_path(10, 13, 3, 4, Duration::from_secs(1))).contains(&11));
        let liked = History { liked_tracks: vec![10, 11, 12], ..History::default() };
        assert!(!nav().favourites(&liked).iter().zip(nav().catalog.tracks.iter()).any(|(on, track)| *on && track.track_id == 11));
        let seeded = fixture().without(&refused, &[11]);
        assert_eq!(seeded.radio_nearest(11, 3, 0.0, &everyone, &History::default())[0].track.track_id, 11);
        assert!(!fixture().catalog.hides() && nav().catalog.hides());

        let scores = scored(&[(1, 0.0, 0.9, 1), (2, 10.0, 0.8, 2), (3, 20.0, 0.7, 3)]);
        assert_eq!(ids(&scores.without(&HashSet::from([1]), &[]).mood(&[1.0], 3, 0.0, &everyone)), [2, 3]);
    }

    #[test]
    fn a_favourites_radio_keeps_to_them_and_ends_when_they_run_out() {
        let nav = circle(|id| id, fav_album, &[]);
        let ids = walked(&nav.favourites_radio(Some(101), 0, 20, 0.1, &loose(), &liked()));
        assert_eq!(ids[0], 101);
        let mut rest = ids[1..].to_vec();
        rest.sort();
        assert_eq!(rest, vec![100, 102, 104, 106, 108, 110, 120, 121, 122, 123]);
    }

    /// A liked album by one artist: radio's cooldown and album rule would
    /// stop after its first track, but favourites remain, so it plays on.
    #[test]
    fn a_favourites_radio_of_one_record_still_plays_it() {
        let nav = circle(|_| 7, |id| if id < 110 { "one" } else { "" }, &[]);
        let history = History { liked_albums: vec!["one".into()], ..History::default() };
        let ids = walked(&nav.favourites_radio(Some(100), 0, 20, 0.1, &Constraints::default(), &history));
        assert_eq!(ids.len(), 10, "{ids:?}");
        assert!(ids.iter().all(|&id| id < 110), "{ids:?}");
    }

    /// Without a seed it opens on the newest like, then, asked again, on the
    /// next by another artist: 100 is by 110's, so the second is 102. What
    /// the queue holds is passed over. The twelve-track walk from 110 with
    /// radio's constraints still keeps to the ten favourites.
    #[test]
    fn a_favourites_radio_without_a_seed_opens_on_the_newest_likes() {
        let nav = circle(|id| if id == 100 { 110 } else { id }, fav_album, &[]);
        let first = |skip: u32, c: &Constraints| walked(&nav.favourites_radio(None, skip, 5, 0.1, c, &liked()))[0];
        assert_eq!(first(0, &loose()), 110);
        assert_eq!(first(1, &loose()), 102);
        // Past the liked tracks, the liked album's.
        assert_eq!(first(5, &loose()), 120);
        assert_eq!(first(6, &loose()), 121);
        // With 110 queued, its artist's next like opens instead.
        let queued = Constraints { exclude: HashSet::from([110]), ..loose() };
        assert_eq!(first(0, &queued), 100);
        let mut ids = walked(&nav.favourites_radio(None, 0, 12, 0.1, &Constraints::default(), &liked()));
        ids.sort();
        assert_eq!(ids, vec![100, 102, 104, 106, 108, 110, 120, 121, 122, 123]);
    }

    /// Forty tracks round the circle, the even ones known, energy rising
    /// with the row.
    fn station_of(new: f32, energy: f32, seed: Option<i64>, count: usize) -> Vec<i64> {
        let nav = circle(|id| id, |_| "", &[]);
        let n = nav.space.n_tracks;
        let history = History { liked_tracks: (100..100 + n as i64).filter(|id| id % 2 == 0).collect(), ..History::default() };
        let energies: Vec<f32> = (0..n).map(|row| row as f32 / n as f32).collect();
        walked(&nav.station(&StationOf { costs: &vec![0.0; n], new, energy }, seed, 0, count, 0.0, &history, &energies, &loose()))
    }

    #[test]
    fn a_station_plays_what_is_known_and_what_is_not_in_the_part_asked() {
        let known = |ids: &[i64]| ids.iter().filter(|id| *id % 2 == 0).count();
        assert_eq!(known(&station_of(0.0, 0.0, None, 8)), 8);
        let new = station_of(1.0, 0.0, None, 8);
        assert_eq!((new.len(), known(&new)), (8, 0));
        assert_eq!(known(&station_of(0.5, 0.0, None, 8)), 4);
        assert_eq!(known(&station_of(0.25, 0.0, None, 8)), 6);
        // The seed is where it leaves from, and has played.
        let on = station_of(0.5, 0.0, Some(102), 6);
        assert!(on.len() == 6 && !on.contains(&102), "{on:?}");
        // Only what is known, it ends with it.
        let all = station_of(0.0, 0.0, None, 1_000);
        assert!(known(&all) == all.len() && all.len() < 1_000);
    }

    #[test]
    fn a_station_nobody_knows_opens_on_its_own_tracks() {
        let nav = circle(|id| id, |_| "", &[]);
        let n = nav.space.n_tracks;
        let costs: Vec<f32> = (0..n).map(|row| if row >= n / 2 { 0.0 } else { f32::INFINITY }).collect();
        let of = |new| StationOf { costs: &costs, new, energy: 0.0 };
        let play = |new| walked(&nav.station(&of(new), None, 1, 5, 0.0, &History::default(), &vec![0.5; n], &loose()));
        let ids = play(0.5);
        assert!(ids.len() == 5 && ids.iter().all(|id| *id >= 100 + n as i64 / 2), "{ids:?}");
        assert!(play(0.0).is_empty());
    }

    #[test]
    fn more_energy_does_not_climb_from_one_part_of_a_station_to_the_next() {
        let mean = |ids: &[i64]| ids.iter().sum::<i64>() as f32 / ids.len() as f32;
        let (calm, high) = (station_of(0.5, -1.0, None, 6), station_of(0.5, 1.0, None, 6));
        assert!(mean(&calm) < mean(&high), "{calm:?} {high:?}");
        let mut last = high;
        for _ in 0..4 {
            let next = station_of(0.5, 1.0, last.last().copied(), 6);
            assert!((mean(&next) - mean(&last)).abs() < 5.0, "{last:?} {next:?}");
            last = next;
        }
    }

    #[test]
    fn a_favourites_radio_needs_enough_favourites() {
        let nav = circle(|id| id, fav_album, &[]);
        let few = History { liked_tracks: vec![100, 101, 102], ..History::default() };
        assert!(nav.favourites_radio(None, 0, 10, 0.1, &loose(), &few).is_empty());
        assert!(nav.favourites_radio(Some(100), 0, 10, 0.1, &loose(), &few).is_empty());
    }

    /// From a seed that is not theirs, into the artist's ten tracks, and no
    /// further than them, though twenty were asked and radio's cooldown
    /// would have stopped it after one.
    #[test]
    fn an_artist_radio_keeps_to_their_tracks_and_ends_when_they_run_out() {
        let nav = circle(|id| if (110..120).contains(&id) { 7 } else { id }, |_| "", &[]);
        let ids = walked(&nav.artist_radio(7, Some(101), 0, 20, &Constraints::default(), &History::default()));
        assert_eq!(ids[0], 101);
        let mut rest = ids[1..].to_vec();
        rest.sort();
        assert_eq!(rest, (110..120).collect::<Vec<i64>>());
        // What the queue holds is not played again.
        let queued = Constraints { exclude: HashSet::from([112, 113]), ..Constraints::default() };
        let ids = walked(&nav.artist_radio(7, Some(110), 0, 20, &queued, &History::default()));
        assert_eq!(ids.len(), 8, "{ids:?}");
        assert!(!ids.contains(&112) && !ids.contains(&113), "{ids:?}");
    }

    /// Seven tracks on one record and three on another: it goes from one to
    /// the other while both have some left, then plays the rest of the first
    /// one after another rather than stop.
    #[test]
    fn an_artist_radio_alternates_albums_until_it_cannot() {
        let album = |id: i64| if id < 107 { "a" } else { "b" };
        let nav = circle(|id| if id < 110 { 7 } else { id }, album, &[]);
        let ids = walked(&nav.artist_radio(7, Some(100), 0, 20, &Constraints::default(), &History::default()));
        assert_eq!(ids.len(), 10, "{ids:?}");
        let repeats = ids.windows(2).filter(|pair| album(pair[0]) == album(pair[1])).count();
        assert_eq!(repeats, 3, "{ids:?}");
        assert!(ids[..6].windows(2).all(|pair| album(pair[0]) != album(pair[1])), "{ids:?}");
    }

    /// Seven tracks 3° apart, their middle 103's: it opens there, and asked
    /// again on the nearest track of another record, 102, then on the third
    /// record's, 105, then round again. A hidden artist has nothing to play.
    #[test]
    fn an_artist_radio_without_a_seed_opens_near_the_middle_then_on_other_albums() {
        let album = |id: i64| match id {
            100..=102 => "a",
            103..=104 => "b",
            _ => "c",
        };
        let nav = circle(|id| if id < 107 { 7 } else { id }, album, &[]);
        let first = |skip: u32, c: &Constraints| walked(&nav.artist_radio(7, None, skip, 5, c, &History::default()))[0];
        assert_eq!(first(0, &Constraints::default()), 103);
        assert_eq!(first(1, &Constraints::default()), 102);
        assert_eq!(first(2, &Constraints::default()), 105);
        assert_eq!(first(3, &Constraints::default()), 103);
        // With 103 queued, a track next to it opens instead.
        let queued = Constraints { exclude: HashSet::from([103]), ..Constraints::default() };
        assert!([102, 104].contains(&first(0, &queued)));

        let hidden = circle(|id| if id < 107 { 7 } else { id }, album, &[7]);
        assert!(hidden.catalogue_of(7).iter().all(|&inside| !inside));
        assert!(hidden.artist_radio(7, None, 0, 5, &Constraints::default(), &History::default()).is_empty());
    }

    #[test]
    fn an_artist_radio_needs_enough_tracks() {
        let nav = circle(|id| if id < 102 { 7 } else { id }, |_| "", &[]);
        assert!(nav.artist_radio(7, None, 0, 10, &loose(), &History::default()).is_empty());
        assert!(nav.artist_radio(7, Some(100), 0, 10, &loose(), &History::default()).is_empty());
        let nav = circle(|id| if id < 103 { 7 } else { id }, |_| "", &[]);
        assert_eq!(nav.artist_radio(7, None, 0, 10, &loose(), &History::default()).len(), 3);
    }

    /// Tracks a degree apart round the circle, with energies scattered over
    /// them: any 20 neighbours hold calm ones and intense ones.
    fn energetic(count: usize) -> (Navigator, Vec<f32>) {
        let rows: Vec<(i64, f32)> = (0..count).map(|k| (1000 + k as i64, k as f32)).collect();
        // A stride coprime with the count scatters 0..count over it.
        let energy = (0..count).map(|k| ((k * 37) % count) as f32 / (count - 1) as f32).collect();
        (navigator(&rows), energy)
    }

    fn wave(nav: &Navigator, energy: &[f32], seed: Option<i64>, shape: Shape, reach: f32, history: &History) -> Vec<usize> {
        nav.wave(seed, shape, reach, 0, 20, 0.0, history, energy, &loose())
            .iter()
            .map(|step| nav.index_of[&step.track.track_id])
            .collect()
    }

    #[test]
    fn a_steered_walk_rises_for_more_energy() {
        use crate::session::Steer;
        let (nav, energy) = energetic(400);
        let seed = (0..400).find(|&i| energy[i] > 0.25 && energy[i] < 0.35).unwrap();
        let walk = |steer| -> Vec<f32> {
            nav.steered(1000 + seed as i64, steer, None, 30, 0.0, &History::default(), &energy, &loose())
                .iter()
                .map(|step| energy[nav.index_of[&step.track.track_id]])
                .collect()
        };
        let mean = |rows: &[f32]| rows.iter().sum::<f32>() / rows.len() as f32;
        let more = walk(Steer::More);
        assert_eq!(more.len(), 30);
        assert!(mean(&more[20..]) > mean(&more[..10]), "{more:?}");
        let calmer = walk(Steer::Calmer);
        assert!(mean(&calmer[20..]) < mean(&calmer[..10]), "{calmer:?}");
        let hold = walk(Steer::Hold);
        assert!(hold.iter().all(|e| (e - energy[seed]).abs() < 0.2), "{hold:?}");
        assert!(nav.steered(555, Steer::More, None, 5, 0.0, &History::default(), &energy, &loose()).is_empty());
    }

    #[test]
    fn a_wave_follows_its_shape() {
        let (nav, energy) = energetic(200);
        for shape in [Shape::Sine, Shape::Saw] {
            let rows = wave(&nav, &energy, Some(1100), shape, 1.0, &History::default());
            assert_eq!(rows.len(), 20);
            let aim = crate::energy::targets(shape, 20);
            let off = |rows: &[usize]| rows.iter().zip(&aim).map(|(&i, t)| (energy[i] - t).abs()).sum::<f32>() / 20.0;
            let radio: Vec<usize> = nav
                .radio_nearest(1100, 20, 0.0, &loose(), &History::default())
                .iter()
                .map(|step| nav.index_of[&step.track.track_id])
                .collect();
            assert!(off(&rows) < 0.1 && off(&rows) < off(&radio) / 2.0, "{shape:?}: {} against {}", off(&rows), off(&radio));
            assert!(energy[rows[0]] < 0.3 && energy[rows[19]] > 0.8, "{shape:?}: {rows:?}");
        }
    }

    /// An intense seed does not open the list: a calm track near it does,
    /// and the seed comes in on the way up.
    #[test]
    fn an_intense_seed_comes_in_on_the_way_up() {
        let (nav, energy) = energetic(200);
        let seed = (0..200).find(|&i| energy[i] > 0.6 && energy[i] < 0.7 && i > 50).unwrap();
        let rows = wave(&nav, &energy, Some(1000 + seed as i64), Shape::Saw, 1.0, &History::default());
        assert!(rows[0] != seed && energy[rows[0]] < 0.3, "{rows:?}");
        let at = rows.iter().position(|&i| i == seed).expect("the seed is in it");
        assert!((5..12).contains(&at), "it comes in on the first climb: {at}");
    }

    /// Without a seed it starts near the track the listener knows whose
    /// energy is the most typical of theirs, on a calm one, a reroll from
    /// near the next; and without one of those it has nowhere to start.
    #[test]
    fn a_wave_without_a_seed_starts_from_what_is_known() {
        let (nav, energy) = energetic(200);
        assert!(wave(&nav, &energy, None, Shape::Sine, 1.0, &History::default()).is_empty());
        let liked: Vec<usize> = vec![20, 100, 150];
        let history = History { liked_tracks: liked.iter().map(|&k| 1000 + k as i64).collect(), ..History::default() };
        let mut by_energy = liked.clone();
        by_energy.sort_by(|&a, &b| energy[a].total_cmp(&energy[b]));
        let typical = by_energy[1];
        let rows = wave(&nav, &energy, None, Shape::Sine, 1.0, &history);
        assert_eq!(rows.len(), 20);
        assert!(rows[0].abs_diff(typical) < 40 && energy[rows[0]] < 0.2, "opens calm near {typical}: {rows:?}");
        let again: Vec<Step> = nav.wave(None, Shape::Sine, 1.0, 1, 20, 0.0, &history, &energy, &loose());
        let opener = nav.index_of[&again[0].track.track_id];
        assert!(opener.abs_diff(typical) >= 40, "a reroll starts from another: {opener}");
    }

    /// Measured locally, a calm corner of the space has its own peak.
    #[test]
    fn a_local_wave_peaks_where_it_is() {
        // More calm tracks than a wave measures against, then far off as
        // many intense ones.
        let half = 2 * WAVE_LOCAL;
        let rows: Vec<(i64, f32)> = (0..2 * half).map(|k| (1000 + k as i64, k as f32 * 0.05 + if k < half { 0.0 } else { 90.0 })).collect();
        let nav = navigator(&rows);
        let energy: Vec<f32> = (0..2 * half)
            .map(|k| (k >= half) as u8 as f32 * 0.6 + ((k * 37) % half) as f32 / half as f32 * 0.4)
            .collect();
        let local = wave(&nav, &energy, Some(1000 + half as i64 / 2), Shape::Sine, 0.0, &History::default());
        assert!(local.iter().all(|&i| i < half), "{local:?}");
        assert!(energy[local[19]] > 0.3, "ends on the corner's own peak: {}", energy[local[19]]);
    }
}
