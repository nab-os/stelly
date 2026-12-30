//! Wire types shared by the app and the server.
//!
//! Space navigation is among them: neighbours, radio, paths and drift are
//! answered by the server, which holds the one copy of the space.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// --------------------------------------------------------------- the stages

/// One step of the pipeline. Kebab-case on the wire so it matches the CLI
/// subcommand the server runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Crawl,
    Analyse,
    Dedupe,
    BuildSpace,
    Layout,
}

impl Stage {
    pub const ALL: [Stage; 5] = [Stage::Crawl, Stage::Analyse, Stage::Dedupe, Stage::BuildSpace, Stage::Layout];

    pub fn label(self) -> &'static str {
        match self {
            Stage::Crawl => "crawl",
            Stage::Analyse => "analyse",
            Stage::Dedupe => "dedupe",
            Stage::BuildSpace => "build space",
            Stage::Layout => "layout",
        }
    }

    /// The `stelly-server` subcommand that runs the same thing by hand.
    pub fn command(self) -> &'static str {
        match self {
            Stage::Crawl => "crawl",
            Stage::Analyse => "analyse",
            Stage::Dedupe => "dedupe",
            Stage::BuildSpace => "build-space",
            Stage::Layout => "layout",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Stage::Crawl => "Follow similar artists outward from your favourites.",
            Stage::Analyse => "Download excerpts and extract features. The slow one.",
            Stage::Dedupe => "Merge tracks that sound the same: one recording, several entries.",
            Stage::BuildSpace => "Assemble the vectors. Seconds, no network.",
            Stage::Layout => "UMAP projection for the map.",
        }
    }

    /// Whether finishing this stage changes the space, so the server loads it
    /// again and clients refetch what they cache of it.
    pub fn rebuilds_space(self) -> bool {
        matches!(self, Stage::BuildSpace | Stage::Layout)
    }
}

/// The four that terminate on their own, in dependency order. Crawl runs
/// until the frontier empties, so it is not queued behind other work.
pub const FULL_RUN: [Stage; 4] = [Stage::Analyse, Stage::Dedupe, Stage::BuildSpace, Stage::Layout];

// ------------------------------------------------------------- the targets

/// Shorter tracks are not analysed, not worth the request. Here so a page
/// counting what it could add to the space leaves them out too.
pub const MIN_TRACK_SECONDS: i64 = 45;

/// Something asked for by name, to be added to the space ahead of the rest of
/// the catalogue: catalogued, analysed, then built and laid out with the rest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum Target {
    /// Just the one track, though its album's tracklist is catalogued too.
    Track(i64),
    Album(String),
    /// The artist's own releases, every track of each.
    Artist(i64),
}

impl Target {
    /// The `analyse` flag that asks for the same thing by hand.
    pub fn flag(&self) -> String {
        match self {
            Target::Track(id) => format!("--track {id}"),
            Target::Album(id) => format!("--album {id}"),
            Target::Artist(id) => format!("--artist {id}"),
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Target::Track(id) => write!(f, "track {id}"),
            Target::Album(id) => write!(f, "album {id}"),
            Target::Artist(id) => write!(f, "artist {id}"),
        }
    }
}

// --------------------------------------------------------------- the counts

/// What still needs doing, phrased as the stages themselves would phrase it.
///
/// Each field is asked the way its stage asks it. Deriving them arithmetically
/// is wrong: the populations differ over blocked artists.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Corpus {
    pub tracks: i64,
    /// Rows in `features`, whatever their artist.
    pub analysed: i64,
    /// Exactly what `analyse` would queue: unanalysed, not failed, not blocked.
    pub to_analyse: i64,
    pub failed: i64,
    /// Analysed tracks `dedupe` has not compared yet.
    pub to_dedupe: i64,
    /// Frontier entries waiting for a crawl.
    pub pending: i64,
    /// What `build-space` would include if run now.
    pub buildable: i64,
    /// Tracks in the loaded space. Filled in by the client from `SpaceInfo`,
    /// what the map draws rather than what is on disk.
    pub in_space: i64,
    /// Of those, the ones with coordinates, the points actually drawn.
    pub on_map: i64,
}

// ---------------------------------------------------------------- the crawl

/// How many similar-artist hops from a favourite the crawl follows by default.
pub const DEFAULT_MAX_DISTANCE: i64 = 2;

/// A running crawl, as the pipeline view needs to show it. Polled, not pushed,
/// a server cannot write Dioxus signals.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CrawlStatus {
    pub running: bool,
    pub artists_expanded: usize,
    pub albums_expanded: usize,
    pub tracks_added: i64,
    pub errors: usize,
    pub blocked_skipped: usize,
    /// Total rows in `tracks`, so the view can show the corpus growing.
    pub tracks: i64,
    /// Frontier entries still pending.
    pub pending: i64,
    /// What the last step did, for the one-line ticker.
    pub last: Option<String>,
}

// ------------------------------------------------------------- the pipeline

/// Which stage is running, and whether the space underneath has changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PipelineStatus {
    pub running: Option<Stage>,
    /// Stages queued behind the running one, in the order they will run.
    pub queued: Vec<Stage>,
    /// Bumped when a space-rebuilding stage finishes, once the server has
    /// loaded the result. Clients ask for the space again when it moves.
    pub generation: u64,
    /// What the running analyse is scoped to, when it is not the backlog.
    #[serde(default)]
    pub target: Option<Target>,
    /// Everything asked for by name that is not on the map yet: waiting, being
    /// analysed, or waiting for the space and the layout to be rebuilt.
    #[serde(default)]
    pub adding: Vec<Target>,
    /// Targets not started yet, in the order they will run.
    #[serde(default)]
    pub waiting: Vec<Target>,
    /// How far the running stage has got, when it can tell.
    #[serde(default)]
    pub progress: Option<Progress>,
    /// What the server is still getting ready before a set can be built,
    /// such as its mix library on a start: none once it is. An older
    /// server says nothing, and builds are taken as ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting: Option<String>,
    /// The last stage that failed, until it is run again and does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Stage>,
}

/// How far through one step of a stage: `catalogue`, `analyse`,
/// `build-space` or `layout`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub step: String,
    pub done: u64,
    pub total: u64,
    /// Since the step started, for an estimate of what is left.
    pub seconds: f64,
}

impl Progress {
    pub fn fraction(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f64 / self.total as f64).clamp(0.0, 1.0)
        }
    }

    /// Seconds left at the rate so far, once there is a rate to go on.
    pub fn remaining(&self) -> Option<f64> {
        (self.done > 0 && self.done < self.total)
            .then(|| self.seconds / self.done as f64 * (self.total - self.done) as f64)
    }
}

/// A slice of a stage's output. Cursor-based, because locally the lines come
/// off a subprocess reader and remotely off SSE, and the view should not care.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LogSlice {
    pub lines: Vec<String>,
    /// Pass this back as `since` on the next call.
    pub cursor: u64,
}

// --------------------------------------------------------------- the client

/// An artist the user has hidden.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockedArtist {
    pub artist_id: i64,
    pub name: String,
    pub reason: Option<String>,
}

// ---------------------------------------------------------------- the space

/// One track of the space, as navigation and the map know it. Not a
/// provider's track: no duration, a genre and a position instead.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackMeta {
    pub track_id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub artist_id: i64,
    pub album_id: String,
    /// The album's cover, when the provider gave one.
    pub image: Option<String>,
    pub bpm: Option<f32>,
    pub seed_distance: i32,
    /// Names the recording rather than the release; see
    /// `catalogue::RemoteTrack::identity`.
    pub isrc: Option<String>,
    /// UMAP coordinates for the map, if the layout step has been run.
    pub x: Option<f32>,
    pub y: Option<f32>,
}

impl TrackMeta {
    /// The track as the queue holds it, which speaks in the provider's terms.
    pub fn as_remote(&self) -> crate::catalogue::RemoteTrack {
        crate::catalogue::RemoteTrack {
            id: self.track_id,
            title: self.title.clone(),
            artist: self.artist.clone(),
            artist_id: Some(self.artist_id).filter(|id| *id >= 0),
            album: self.album.clone(),
            album_id: Some(self.album_id.clone()).filter(|id| !id.is_empty()),
            duration: None,
            streamable: true,
            hires: false,
            image: self.image.clone(),
            isrc: self.isrc.clone(),
            // Neither travels through the space, `TrackMeta` carries a
            // release *year*, folded into the era block, not the full date,
            // and never carried a credit string at all.
            released: None,
            performers: None,
            liked_at: None,
        }
    }
}

/// One row of a generated sequence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    #[serde(flatten)]
    pub track: TrackMeta,
    pub similarity: Option<f32>,
    /// The part to hear, where those were asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<crate::session::Part>,
}

/// One word a track is described by, and how strongly: how many spreads
/// above the average track it sounds like the word.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub word: String,
    pub score: f32,
}

/// What a track's lyrics say of it, as LRCLIB has them: the language they are
/// in, or that it has none.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Lyrics {
    /// Not looked up yet.
    #[default]
    Unknown,
    /// LRCLIB has no lyrics for it.
    None,
    Instrumental,
    Sung {
        /// ISO 639-3, "fra".
        language: String,
        /// In English, "French".
        name: String,
        /// Whether the lyrics left no doubt. Only these place a track in the
        /// space's `language` block.
        reliable: bool,
    },
}

/// What the server's space looks like, small enough to ask for on every start.
///
/// `stamp` changes whenever anything a client caches would: a rebuild, or a
/// change to the hidden artists. Unlike the pipeline's generation it survives
/// a server restart, so a client can keep its copy across one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpaceInfo {
    /// Empty when no space has been built yet.
    pub stamp: String,
    pub n_tracks: usize,
    pub blocks: Vec<BlockWeight>,
    /// Drift and mood: the corpus carries audio embeddings and the text tower
    /// is there to embed a phrase.
    pub can_steer: bool,
    /// Visible tracks, and how many of them have a place on the map.
    pub in_space: i64,
    pub on_map: i64,
}

/// A block of the space and the weight it gets unless a slider says otherwise.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockWeight {
    pub name: String,
    pub default_weight: f32,
}

/// Every visible track id, and the albums and artists they reach, for marking
/// a Qobuz row as one the space holds without asking per row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpaceIndex {
    pub stamp: String,
    pub ids: Vec<i64>,
    pub albums: Vec<String>,
    pub artists: Vec<i64>,
}

/// The `ETag` of one of the space's cached bodies (`index`, `points`, `meta`,
/// `meta-binary`) at a stamp. A client holding that body sends it back as
/// `If-None-Match` and is told 304 rather than sent it again.
pub fn space_tag(stamp: &str, body: &str) -> String {
    format!("\"{stamp}/{body}\"")
}

/// What starts the map's meta in binary, `map::meta_binary`. JSON cannot
/// start with a zero byte, so a client holding either can tell which it holds.
pub const MAP_META_MAGIC: [u8; 4] = *b"\0mm1";

/// Whether the map's meta is `map::meta_binary`'s rather than JSON.
pub fn is_binary_map_meta(bytes: &[u8]) -> bool {
    bytes.starts_with(&MAP_META_MAGIC)
}

/// Everything one person likes, by id, for the hearts: the lists of likes
/// stop at a cap.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LikedIds {
    pub tracks: Vec<i64>,
    pub albums: Vec<String>,
    pub artists: Vec<i64>,
}

/// What the map can light up for one listener: the space's tracks they
/// like, or that are off an album they like, and those that have played for
/// them. Track ids, in no order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mine {
    pub liked: Vec<i64>,
    pub heard: Vec<i64>,
}

/// The space's own tracks matching a phrase, and the albums and artists
/// behind them, for a search narrowed to the space.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpaceSearch {
    /// Every track that matched, of which `tracks` is the head.
    pub total: usize,
    /// Matched on the title alone: a track found through its artist's or
    /// album's name is that artist's or album's tile to show.
    pub tracks: Vec<TrackMeta>,
    /// Matched on any of artist, title or album, every word somewhere.
    pub albums: Vec<SpaceAlbum>,
    pub artists: Vec<SpaceArtist>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpaceAlbum {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<i64>,
    /// Its cover, when the provider gave one.
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpaceArtist {
    pub id: i64,
    pub name: String,
}

/// How a space search orders the tracks it hands back. The order matters on
/// the server: only the head of the list crosses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpaceSort {
    /// Best match first, then the space's own order.
    #[default]
    Rank,
    Title,
    Artist,
    Album,
}

/// What produced a sequence, and what to produce one from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum Recipe {
    Neighbours { seed: i64 },
    Radio { seed: i64 },
    Path { a: i64, b: i64, even: bool },
    Drift { seed: i64, phrase: String },
    Mood { phrase: String },
    /// Somewhere next to what the listener knows, but not yet in it: from
    /// `seed`, or from their own nearest track. `skip` passes over that many
    /// nearer destinations, which is how a reroll goes somewhere new.
    Excursion {
        #[serde(default)]
        seed: Option<i64>,
        #[serde(default)]
        skip: u32,
    },
    /// Energy rising and falling along the list, calm at the start and at
    /// its highest at the end, in the shape asked for. From `seed`, or from
    /// a calm track the listener knows. `reach` is how energy is measured,
    /// from 0, against the tracks around the start, to 1, against the whole
    /// space. `skip` opens on that many tracks further down, for a reroll.
    Wave {
        #[serde(default)]
        seed: Option<i64>,
        #[serde(default)]
        shape: Shape,
        #[serde(default = "default_reach")]
        reach: f32,
        #[serde(default)]
        skip: u32,
    },
    /// Energy steered from `seed`: each track a step calmer or higher than
    /// the last, or level, see `Steer`. `from_energy` is the energy to steer
    /// from, the seed's own when `None`.
    Steer {
        seed: i64,
        steer: crate::session::Steer,
        #[serde(default)]
        from_energy: Option<f32>,
    },
    /// Radio kept to the listener's favourites, the tracks they like and
    /// every track of an album they like, for when they want what they know.
    /// From `seed`, which need not be one of them, or else from one of their
    /// likes, the newest first, `skip` passing over that many for a reroll.
    /// It ends when the favourites run out rather than going past them.
    Favourites {
        #[serde(default)]
        seed: Option<i64>,
        #[serde(default)]
        skip: u32,
    },
    /// Radio kept to one artist's catalogue in the space, for when the
    /// listener wants to go through what they made. `name` is the artist's,
    /// so a heading needs no lookup. From `seed`, which need not be theirs,
    /// or else from one of their tracks near the middle of their catalogue,
    /// `skip` going to that many other albums for a reroll. It ends when
    /// their tracks run out rather than going past them.
    Artist {
        artist: i64,
        #[serde(default)]
        name: String,
        #[serde(default)]
        seed: Option<i64>,
        #[serde(default)]
        skip: u32,
    },
    /// A station, see `Navigator::station`: tracks of its styles, or near its
    /// words, or of anything with neither, some known to the listener and
    /// some not. `name` is what it is called. From `seed`, which it does not
    /// play again, or else opening on one of their likes, `skip` passing over
    /// that many.
    Station {
        #[serde(default)]
        name: String,
        #[serde(default)]
        styles: Vec<crate::styles::Style>,
        #[serde(default)]
        phrase: Option<String>,
        /// The part of it they do not know: from 0, only what they know, to
        /// 1, nothing of it.
        #[serde(default = "even")]
        new: f32,
        /// From -1, calmer than its tracks are, to 1, more energy.
        #[serde(default)]
        energy: f32,
        #[serde(default)]
        seed: Option<i64>,
        #[serde(default)]
        skip: u32,
    },
    /// What one of Discover's sources finds, in the order it suggests it.
    /// `name` is a set's, for `Source::Set`.
    Source {
        source: Source,
        #[serde(default)]
        name: String,
    },
    /// A mode this build does not know, from a newer app or server. Read as
    /// one rather than failing the list, and with it the whole session, as
    /// every new mode did to the apps from before it: such a list shows,
    /// plays and can be dropped, but not made again here.
    #[serde(other)]
    Other,
}

impl Recipe {
    /// The tracks it names itself.
    pub fn seeds(&self) -> Vec<i64> {
        match self {
            Recipe::Neighbours { seed } | Recipe::Radio { seed } | Recipe::Drift { seed, .. } | Recipe::Steer { seed, .. } => vec![*seed],
            Recipe::Path { a, b, .. } => vec![*a, *b],
            Recipe::Excursion { seed, .. } | Recipe::Wave { seed, .. } | Recipe::Favourites { seed, .. } | Recipe::Artist { seed, .. } | Recipe::Station { seed, .. } => seed.iter().copied().collect(),
            Recipe::Source { source: Source::Near { track } | Source::Like { track }, .. } => vec![*track],
            Recipe::Source { .. } | Recipe::Mood { .. } | Recipe::Other => Vec::new(),
        }
    }

    /// Whether the two are one station, however each is tuned.
    pub fn same_station(&self, other: &Recipe) -> bool {
        match (self, other) {
            (Recipe::Station { name, styles, phrase, .. }, Recipe::Station { name: theirs, styles: of, phrase: words, .. }) => (name, styles, phrase) == (theirs, of, words),
            _ => false,
        }
    }
}

/// How a wave's energy moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    /// Up, a gentle cool-down, then up higher: a smooth wave and a half.
    #[default]
    Sine,
    /// Up, a drop, then up higher: two ramps.
    Saw,
}

/// How far a wave measures energy by default: mostly against what is
/// around it, so it stays somewhere near its start.
pub const DEFAULT_REACH: f32 = 0.3;

fn even() -> f32 {
    0.5
}

fn default_reach() -> f32 {
    DEFAULT_REACH
}

/// Weights are sent with every request rather than held per device: the
/// sliders are the client's, and the server has nowhere to keep them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GenerateRequest {
    pub recipe: Recipe,
    pub count: usize,
    /// Similarity subtracted per prior use of an artist, for radio and mood.
    pub penalty: f32,
    #[serde(default)]
    pub weights: HashMap<String, f32>,
    /// Tracks not to pick, the ones already queued: more of a segment, or an
    /// endless queue's next one, must not play anything twice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<i64>,
    /// Each with its part to hear, for a dig. Not read by servers older than
    /// it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub best: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TracksRequest {
    pub ids: Vec<i64>,
}

/// The queue's upcoming tracks, to be put in an order that flows.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrderRequest {
    pub ids: Vec<i64>,
    pub from: Option<i64>,
    #[serde(default)]
    pub weights: HashMap<String, f32>,
}

// ------------------------------------------------------------------ the mix

/// What a track's whole-length analysis for mixing found, as the app shows
/// it: its tempo, key and shape, and where its bars, phrases, sections and
/// drops start, for its waveform; not its beats or phrases' embeddings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MixSummary {
    pub bpm: Option<f64>,
    /// Made on a grid: its beats sit on one from start to end.
    pub steady: bool,
    /// Share of its tracked beats on the grid, 0..1.
    pub on_grid: Option<f64>,
    /// "C minor".
    pub key: Option<String>,
    /// "5A".
    pub camelot: Option<String>,
    /// How clearly it is in that key, 0..1.
    pub key_strength: Option<f64>,
    /// Integrated, LUFS.
    pub loudness: Option<f64>,
    /// Seconds.
    pub first_downbeat: Option<f64>,
    /// How sure the first downbeat is, 0..1: low for a track that never
    /// changes enough to tell.
    pub downbeat_confidence: f64,
    pub bars: usize,
    /// Eight bars each.
    pub phrases: usize,
    /// Where each section starts, seconds.
    pub sections: Vec<f64>,
    pub seconds: f64,
    /// Where each bar starts, seconds. Empty from a server older than the
    /// waveform, as are the two below.
    #[serde(default)]
    pub downbeats: Vec<f64>,
    /// Where each eight-bar phrase starts, seconds.
    #[serde(default)]
    pub phrase_starts: Vec<f64>,
    /// Where the low end comes back after a breakdown or a build, seconds.
    #[serde(default)]
    pub drops: Vec<f64>,
}

/// Where a track stands for mixing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum MixState {
    /// Boxed: with its bars and phrases it is several times the others.
    Analysed { summary: Box<MixSummary> },
    /// Waiting its turn: why it was queued, "asked", "liked", "selection" or
    /// "played", and how many go before it.
    Queued { reason: String, ahead: usize },
    Analysing,
    Failed { reason: String },
    /// Nothing has asked for it.
    Unasked,
}

/// One track in the mix queue, as the pipeline controls list it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MixQueued {
    pub track_id: i64,
    pub title: String,
    pub artist: String,
    /// "asked", "liked", "selection" or "played".
    pub reason: String,
}

/// The mix queue, for the pipeline controls.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MixQueue {
    /// Tracks waiting, per reason, most urgent first.
    pub waiting: Vec<(String, usize)>,
    /// What the workers have now, or are about to.
    pub analysing: Vec<MixQueued>,
    /// The next few after them.
    pub next: Vec<MixQueued>,
    /// Tracks with a current mix analysis.
    pub analysed: usize,
    pub failed: usize,
    /// The selection last asked for, while it runs and after.
    pub selection: Option<String>,
    pub selection_running: bool,
    /// Its last line: a track done, or how it ended.
    pub last: Option<String>,
}

/// A selection of tracks to analyse for mixing, written as stelly-mix's
/// `server-analyse` takes it: `album/<id>`, `artist-name/Lun?n=30`,
/// `mood/dark rolling techno?n=200`…
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MixSelect {
    pub selection: String,
}

/// How a transition's two tracks are blended, the words stelly-mix has for
/// them: the bass handed over at once under a fade, a plain crossfade, or a
/// cut on the beat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Blend {
    BassSwap,
    Crossfade,
    Cut,
    /// A blend this build does not know, from a newer one: the render's own
    /// choice is used instead.
    #[serde(other)]
    Unknown,
}

/// One way from a mix-analysed track into another, as `/api/mix/next` ranks
/// them: stelly-mix's `api::Way`, read field for field. Every field has a
/// default, so a server that adds one or drops one is still read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixWay {
    /// The track mixed into.
    pub to: i64,
    /// How good the transition is, roughly 0..1, the best first.
    pub score: f64,
    /// How alike the two phrases sound, 0..1.
    pub sound: f64,
    /// The incoming track's tempo over the one it will play at, octaves
    /// folded: above 1 it is slowed down to meet the one playing.
    pub ratio: f64,
    /// Steps round the Camelot wheel between the two keys, when both are known.
    pub key_steps: Option<u32>,
    /// The incoming track's loudness minus the outgoing one's, LU.
    pub energy: Option<f64>,
    /// The phrase mixed out of, in the track playing, and its seconds.
    pub out: usize,
    pub out_at: (f64, f64),
    /// The phrase mixed into, in the next track, and its seconds.
    pub into: usize,
    pub into_at: (f64, f64),
    /// Where the incoming track's drop lands, seconds from the mix's start,
    /// when it lands just after the hand-over.
    pub drop_lands: Option<f64>,
    /// A drop of either track falls inside the mix, where it is lost.
    pub cuts_drop: bool,
    /// How the two are blended, when the listener chose it; absent for the
    /// renderer's own choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blend: Option<Blend>,
}

/// A track that goes between two of a mix's, as `/api/mix/between` ranks
/// them: mixed into from the one before by `into` and out into the one
/// after by `out`. Either is absent when there is no track on that side, or
/// when the track does not mix with it, which only a track asked about by
/// name, with `only`, is answered with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixBridge {
    pub track_id: i64,
    pub into: Option<MixWay>,
    pub out: Option<MixWay>,
    /// How well it goes there, on the scale of one way's score: the
    /// geometric mean of the two ways' scores, or the one way's when there
    /// is a track on one side only, and 0 when it does not mix in or out.
    pub score: f64,
}

impl MixBridge {
    /// Whether it mixes in from the track before, when there is one, and
    /// out into the track after, when there is one.
    pub fn fits(&self, before: bool, after: bool) -> bool {
        (!before || self.into.is_some()) && (!after || self.out.is_some())
    }
}

/// What `/api/mix/fits` is asked: how one track would go in at each of a
/// few spots of the queue, each named by the tracks either side of it. The
/// queue asks it once as a track is dragged over it, for every gap it shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MixFitsRequest {
    pub track_id: i64,
    pub spots: Vec<MixSpot>,
    /// How far a tempo may move, in percent, as `/api/mix/next` takes it;
    /// the server's default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stretch: Option<f64>,
}

/// What `/api/mix/onward` is asked: how many good ways lead out of each of a
/// few tracks, at a tempo. At most `MIX_ONWARD_TRACKS` tracks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MixOnwardRequest {
    pub tracks: Vec<i64>,
    /// The tempo the ways are judged at, each track's own when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<f64>,
}

/// The most tracks `/api/mix/onward` is asked about at once.
pub const MIX_ONWARD_TRACKS: usize = 50;

/// How many tracks a track mixes into well: `None` when it has no mix
/// analysis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixOnward {
    pub track_id: i64,
    pub ways: Option<u32>,
}

/// A spot between two tracks, either side absent at an end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MixSpot {
    pub from: Option<i64>,
    pub to: Option<i64>,
}

/// A track's tempo, key and energy, for a list of tracks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MixBrief {
    pub track_id: i64,
    pub bpm: Option<f64>,
    pub camelot: Option<String>,
    /// Where its energy sits among the space's tracks, 0 to 1, as a wave
    /// reads it; none when the space is not built or does not hold it.
    #[serde(default)]
    pub energy: Option<f32>,
    /// How long it is. Absent from servers older than it.
    #[serde(default)]
    pub seconds: Option<f64>,
}

/// A place of a set to be fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "kebab-case")]
pub enum FixAt {
    /// Between two neighbours.
    Transition { from: i64, to: i64 },
    /// A track: one that can't play, or that a note was dropped on.
    Track { track: i64 },
}

/// What `POST /api/sets/{id}/fixes` takes: the place, in the set as it was at
/// `revision`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixRequest {
    pub revision: u64,
    #[serde(flatten)]
    pub at: FixAt,
}

/// How a fix goes about it, in the order they are tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FixKind {
    /// Others in the place of some.
    Swap,
    /// One track in between.
    One,
    /// Two tracks in between.
    Two,
    /// Some taken out.
    Remove,
}

/// A transition a fix makes; with no score, a cut.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixJoin {
    pub from: i64,
    pub to: i64,
    pub score: Option<f64>,
}

/// What would fix a place: `edits`, made one after the other, take `out` some
/// tracks and `put` others in, for the transitions `joins`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fix {
    pub kind: FixKind,
    pub out: Vec<i64>,
    pub put: Vec<FixTrack>,
    pub joins: Vec<FixJoin>,
    /// How much longer the set plays, seconds; less than 0, shorter.
    pub longer: f64,
    pub edits: Vec<crate::sets::SetEdit>,
    /// Those of `out` that a few were asked for of, and nothing of the same
    /// comes in for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<AskedOut>,
}

/// A track taken out though asked for, and the artist or album it was asked
/// for from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AskedOut {
    pub track: i64,
    pub from: String,
}

/// A track a fix puts in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixTrack {
    pub track: TrackMeta,
    pub seconds: Option<f64>,
}

/// Why nothing fixes a place by itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "kebab-case")]
pub enum Unfixed {
    /// The tracks there are the person's own.
    Yours,
    /// The tempo changes there, by more than a track between can bridge, and
    /// taking tracks out does not help; `yours` when one of them is theirs.
    Tempo {
        from: f64,
        to: f64,
        #[serde(default)]
        yours: bool,
    },
    /// Nothing that suits the set mixes there.
    Nothing,
    /// The library is still being read.
    Reading,
    #[serde(other)]
    Other,
}

/// The fixes of a place, the best first, or why there is none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fixes {
    pub fixes: Vec<Fix>,
    /// Those that take out a track asked for, after the others: the person's to
    /// choose, and never made for them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub costly: Vec<Fix>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unfixed: Option<Unfixed>,
}

/// A run of tracks from one to another to plan, as `/api/mix/fill` takes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MixFillRequest {
    pub from: i64,
    pub to: i64,
    /// How many tracks go between the two.
    pub between: usize,
    /// What the run should sound like.
    pub like: Option<String>,
    /// Tracks the run may not use.
    #[serde(default)]
    pub avoid: Vec<i64>,
    /// Largest tempo change from the first track's, percent.
    pub stretch: f64,
}

/// What a set is to be, as `/api/mix/set` takes it: stelly-mix's
/// `api::SetRequest`, field for field, every one of which it wants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MixSetRequest {
    /// The track to start from; without one, the best match for `like`.
    pub first: Option<i64>,
    /// What the set should sound like.
    pub like: Option<String>,
    pub minutes: f64,
    /// Largest tempo change from the first track's, percent.
    pub stretch: f64,
    pub beam: usize,
    pub min_transition: f64,
}

/// How far a set, or a run planned from one track to another, may move the
/// tempo from its first track's, in percent.
pub const SET_STRETCH: f64 = 6.0;

impl MixSetRequest {
    /// A set from `first`, sounding like `like` if anything, of about
    /// `minutes`, with stelly-mix's own defaults for the rest.
    pub fn from(first: i64, like: Option<String>, minutes: f64) -> Self {
        Self { first: Some(first), like, minutes, stretch: SET_STRETCH, beam: 8, min_transition: 0.35 }
    }
}

/// A saved set as listed under Library, Sets: a line, not the document.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetSummary {
    pub id: i64,
    pub name: String,
    /// The document's, to tell a set edited elsewhere. Absent from servers
    /// older than it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    pub slot: Option<crate::sets::Slot>,
    pub tracks: usize,
    /// The set's length in seconds, as far as the server knows it.
    pub seconds: f64,
    /// Transitions that are risky, a cut among them, leaving out those the
    /// person marked fine as is, but for a silence, see `sets::risky_and_fine`.
    pub risky: usize,
    /// Risky transitions the person marked fine as is.
    #[serde(skip_serializing_if = "is_zero")]
    pub accepted: usize,
    /// How much of the set is ready to play, 0..1, from its start: what is
    /// rendered and what plays as plain rows, of the set as it is now: 0
    /// while it waits for its turn; none for a set with no tracks, or one
    /// not rendered ahead.
    pub render: Option<f32>,
    /// Why a piece of it can't be rendered, when one can't: in a few words
    /// when it is a track that can't be fetched, said too as `unplayable`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_failed: Option<String>,
    /// The set's track that can't be fetched to render, and why, when that
    /// is why: for the app to name it and offer to swap it. Kept as the
    /// first of `unplayables` for old apps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unplayable: Option<Unplayable>,
    /// Every track of the set that can't be fetched to render, and why,
    /// from every failed run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unplayables: Vec<Unplayable>,
    /// Minutes the set falls short of its slot, when it does, as
    /// `sets::fit` works it out.
    pub short_by: Option<u32>,
    /// Minutes the set runs over its slot, when it does, as `sets::fit`
    /// works it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub over_by: Option<u32>,
    /// How many of the person's tracks are set at a time the slot no longer
    /// holds, as `sets::outside_the_slot` finds them.
    #[serde(skip_serializing_if = "is_zero")]
    pub outside: usize,
    /// How many of the person's tracks the last build found no place for, as
    /// `sets::without_a_place` finds them. Missing from servers older than it,
    /// as none.
    #[serde(skip_serializing_if = "is_zero")]
    pub no_place: usize,
    /// How many tracks the person put in it to be placed. Missing from
    /// servers older than it, as none.
    #[serde(skip_serializing_if = "is_zero")]
    pub yours: usize,
    /// How many of the set's notes are still open, as `sets::open_notes`
    /// finds them: left to check, so the set is not ready while any is.
    /// Missing from servers older than it, as none.
    #[serde(skip_serializing_if = "is_zero")]
    pub open_notes: usize,
    /// Unix seconds.
    pub created_at: i64,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// Something of a set to come that waits for its person: a track no provider
/// plays any more, or the same song put in from another release.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetAlert {
    pub set: i64,
    pub name: String,
    /// Unix seconds, for a set with a day.
    #[serde(default)]
    pub starts_at: Option<i64>,
    pub track: TrackMeta,
    /// What took its place, the same song.
    #[serde(default)]
    pub swapped: Option<TrackMeta>,
    /// What would go there, the best first; none while they are looked for.
    #[serde(default)]
    pub offers: Option<Vec<Offer>>,
}

/// A track that would go in the place of one gone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub track: TrackMeta,
    /// How well it mixes from the track before, and into the one after;
    /// none with nothing there.
    pub into: Option<f64>,
    pub out: Option<f64>,
    /// The part to hear, in seconds.
    pub from: f64,
    pub until: f64,
}

impl Offer {
    /// "smooth on both sides", "smooth in, ok out".
    pub fn words(&self) -> String {
        let word = |score: f64| if crate::mixing::level_of_score(score) == crate::mixing::Level::Smooth { "smooth" } else { "ok" };
        match (self.into.map(word), self.out.map(word)) {
            (Some(into), Some(out)) if into == out => format!("{into} on both sides"),
            (Some(into), Some(out)) => format!("{into} in, {out} out"),
            (Some(one), None) | (None, Some(one)) => one.to_string(),
            (None, None) => String::new(),
        }
    }
}

impl SetAlert {
    pub fn words(&self) -> String {
        let (name, gone) = (self.name.trim(), self.track.title.trim());
        if let Some(with) = &self.swapped {
            let from = if with.album.is_empty() { "from another release".to_string() } else { format!("from “{}”", with.album.trim()) };
            return format!("{name}: “{gone}” is gone, so the same song plays {from}.");
        }
        match self.offers.as_deref() {
            None => format!("{name}: “{gone}” is gone. Looking for what fits there…"),
            Some([]) => format!("{name}: “{gone}” is gone, and nothing fits there. The set plays around it."),
            Some([best, ..]) => format!("{name}: “{gone}” is gone. “{}” by {} fits, {}.", best.track.title.trim(), best.track.artist, best.words()),
        }
    }
}

/// A track of a set that can't be fetched to render it, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unplayable {
    pub track: i64,
    pub why: Unavailable,
}

/// Why a track can't be fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Unavailable {
    /// Its provider no longer streams it: delisted, or gone.
    Gone,
    /// No music provider that answers has it, which may be for now only:
    /// one that has it may be down.
    NoProvider,
    /// Fetching it failed otherwise, or for a reason this build does not
    /// know.
    #[serde(other)]
    Unknown,
}

impl Unavailable {
    /// The reason, said of the track: "«Title» is no longer available".
    pub fn words(self) -> &'static str {
        match self {
            Unavailable::Gone => "is no longer available",
            Unavailable::NoProvider => "isn't on any music provider right now",
            Unavailable::Unknown => "can't be fetched",
        }
    }
}

/// How a render's failure to fetch a track starts, before the track's id.
pub const FETCHING: &str = "fetching track ";

/// The track a render's failure `failed` (as `{:#}` words it) could not
/// fetch, and why, from what the provider said: none when it failed
/// otherwise.
pub fn unplayable(failed: &str) -> Option<Unplayable> {
    let after = &failed[failed.find(FETCHING)? + FETCHING.len()..];
    let digits = after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len());
    let track = after[..digits].parse().ok()?;
    let said = &after[digits..];
    let why = if said.contains("no music provider that is answering has") {
        Unavailable::NoProvider
    } else if ["not streamable", "delisted", "HTTP 404", "provider 404"].iter().any(|words| said.contains(words)) {
        Unavailable::Gone
    } else {
        Unavailable::Unknown
    };
    Some(Unplayable { track, why })
}

/// A new set: its name, and optionally the slot and the shape of its curve.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewSet {
    pub name: String,
    pub slot: Option<crate::sets::Slot>,
    pub shape: crate::sets::Shape,
}

/// One edit asked of a set, made against the revision the asker last saw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetEditRequest {
    pub revision: u64,
    pub edit: crate::sets::SetEdit,
}

/// A set planned by `/api/mix/set`: its tracks in order, and the way from
/// each into the next, which `/api/mix/render` takes as it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MixPlan {
    pub tracks: Vec<i64>,
    pub ways: Vec<MixWay>,
    /// Set seconds up to the last transition.
    #[serde(default)]
    pub seconds: f64,
    #[serde(default)]
    pub mean_score: f64,
}

impl MixPlan {
    /// The first `count` tracks of it, and the ways between them: a set is
    /// planned by length, and cut to the number of tracks asked for.
    pub fn first(mut self, count: usize) -> Self {
        let count = count.max(1);
        self.tracks.truncate(count);
        self.ways.truncate(self.tracks.len().saturating_sub(1));
        self
    }
}

/// What a mix's stream is: MPEG-1 Layer III, every frame as long.
pub const STREAM_RATE: u32 = 48_000;
pub const STREAM_FRAME_SAMPLES: u64 = 1152;
pub const STREAM_FRAME_BYTES: u64 = 576;

/// Where the frame holding second `at` of a mix's stream starts in it.
pub fn stream_byte_at(at: f64) -> u64 {
    (at * f64::from(STREAM_RATE)).round().max(0.0) as u64 / STREAM_FRAME_SAMPLES * STREAM_FRAME_BYTES
}

/// One track of a rendered mix, in the stream's seconds: what the player
/// shows as playing at a given time, and where a skip to it seeks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MixCue {
    pub track_id: i64,
    /// When it starts to be heard: the start of the transition into it, or 0
    /// for the first.
    pub enters: f64,
    /// When it is last heard: the end of the transition out of it, or the end
    /// of the stream for the last.
    pub leaves: f64,
    /// The transition out of it, start and end, and where its bass hands over
    /// to the next one's; none for the last.
    pub transition: Option<(f64, f64)>,
    pub swap: Option<f64>,
    /// Where the track's own seconds lie along the stream: its second `x` is
    /// the stream's `own.0 + x * own.1`, the second its tempo matched to the
    /// mix's. What a player playing the track itself while the stream is not
    /// rendered there yet goes by. Absent from servers older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<(f64, f64)>,
}

/// A planned mix as the server renders it: one stream, the tracks along it,
/// and how much of it can be played yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MixRender {
    /// The same plan always has the same key, and is rendered once.
    pub key: String,
    /// The stream's path on the server, for the audio element: it carries
    /// its own secret, since an audio element sends no bearer token.
    pub stream: String,
    /// The stream's length, seconds, known from the plan before any of it is
    /// rendered.
    pub seconds: f64,
    /// Seconds from its start rendered and ready to play. A seek past this
    /// waits for the render to get there.
    pub rendered: f64,
    pub done: bool,
    /// Why the render stopped, if it failed; what was rendered before still
    /// plays.
    pub failed: Option<String>,
    pub tracks: Vec<MixCue>,
}

/// One run of a set as the server renders it, by the set's clock.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetRun {
    pub tracks: Vec<i64>,
    /// Each of its tracks' start, set seconds, as `sets::starts`.
    pub starts: Vec<f64>,
    pub from: f64,
    pub to: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Its render on the server, stream and cues, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render: Option<MixRender>,
    /// Why the keeper can't render it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// A set's runs, as `/api/sets/{id}/renders` answers for the set's
/// revision.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetRenders {
    pub revision: u64,
    pub runs: Vec<SetRun>,
}

/// A mix someone kept, as `/api/mixes` lists them. What is kept is the plan,
/// never the render: a render is thrown away once nobody has listened to it
/// for a while, and the same plan asked for again is rendered again the same.
/// The plan is also all a DJ export needs, with the tracks' own analyses.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedMix {
    pub id: i64,
    pub name: String,
    /// What it was asked to sound like, if anything.
    pub like: Option<String>,
    /// The track it starts from, which it is planned again from when the
    /// tracks' analyses have moved on from the plan.
    pub first: i64,
    /// How many tracks it has.
    pub tracks: usize,
    /// The stream's length, as it was rendered when it was saved.
    pub seconds: f64,
    /// Unix seconds.
    pub created_at: i64,
    /// Its tracks in order and the ways between them, which
    /// `/api/mix/render` takes as they are. Only when one saved mix is asked
    /// for: a listing leaves it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<MixPlan>,
}

/// A mix to keep, as `/api/mixes` takes it: the plan it was rendered from,
/// what it was to sound like, and the length of its stream.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaveMix {
    pub name: String,
    #[serde(default)]
    pub like: Option<String>,
    pub plan: MixPlan,
    #[serde(default)]
    pub seconds: f64,
}

// --------------------------------------------------------------- DJ exports

/// A program a saved mix can be exported for, as `/api/mix/exports/targets`
/// lists them, in stelly-mix's words.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportTarget {
    /// What `/api/mixes/{id}/export` is asked for: "rekordbox", "traktor",
    /// "engine", "serato", "mixxx" or "plain".
    pub id: String,
    /// For people: "Rekordbox", "Engine DJ", "Anything".
    pub title: String,
    /// What it will not manage, in a sentence, if anything.
    pub caveat: Option<String>,
    /// What to do with the folder once it is written.
    pub next: String,
    /// Whether its mix points are written into the files themselves, which
    /// only a FLAC takes: CD quality or better.
    pub in_files: bool,
}

/// A saved mix to export, as `/api/mixes/{id}/export` takes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportRequest {
    /// An `ExportTarget`'s id.
    pub target: String,
    /// The quality the tracks are fetched in, as the provider allows it.
    #[serde(default)]
    pub quality: crate::catalogue::Quality,
}

/// How far an export has got on the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportStage {
    /// Behind another export: the server writes one at a time.
    #[default]
    Waiting,
    /// Fetching the tracks from the provider, `done` of `total`.
    Fetching,
    /// Writing the folder: the tracks copied in and their cues, `done` of
    /// `total`, then the playlist and the target's own files.
    Writing,
    /// The folder is written, its files to fetch.
    Ready,
    Failed,
}

/// One file of an export's folder, as `/api/mix/exports/{job}/files/{n}`
/// serves it, `n` its place in `ExportJob::files`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportFile {
    /// Its name in the folder.
    pub name: String,
    pub bytes: u64,
}

/// A saved mix being exported, as the server reports it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportJob {
    /// What it is asked about by. Long and random: it also lets its files
    /// be fetched, by whoever asked for it.
    pub id: String,
    /// The saved mix exported.
    pub mix: i64,
    pub target: String,
    pub stage: ExportStage,
    pub done: usize,
    pub total: usize,
    pub error: Option<String>,
    /// The folder's name, the mix's, as stelly-mix made it safe.
    pub folder: String,
    /// The folder's path on the server, which the target's own files name
    /// their tracks by, and which `export::relocate` turns into wherever it
    /// lands.
    pub dir: String,
    /// Once it is `Ready`.
    pub files: Vec<ExportFile>,
}

// ----------------------------------------------------------------- the auth

/// What a device is allowed to do. `Play` is every device; `Admin` is the
/// pipeline's hours of CPU, the shared rate limit, the family's hidden artists,
/// pairing and people, and `block --purge`, which deletes rows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Play,
    /// Was `pipeline` before 0.17; still read as such.
    #[serde(alias = "pipeline")]
    Admin,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Play => "play",
            Scope::Admin => "admin",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "play" => Some(Scope::Play),
            "admin" | "pipeline" => Some(Scope::Admin),
            _ => None,
        }
    }

    /// `admin` implies `play`: a device trusted to start `analyse` is
    /// already trusted to search. The reverse is not true.
    pub fn covers(self, needed: Scope) -> bool {
        self == needed || (self == Scope::Admin && needed == Scope::Play)
    }
}

/// A paired device, as the settings list them. The token itself is never
/// in here, it is shown once, at pairing, and only its hash is stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: i64,
    pub name: String,
    pub scope: Scope,
    pub created_at: String,
    pub last_seen: Option<String>,
    /// Whose device it is. Absent from servers older than users.
    #[serde(default)]
    pub user_id: i64,
    #[serde(default)]
    pub user: String,
}

/// One member of the family. Each has their own devices, play session and
/// likes; the Qobuz account and the space are everyone's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub created_at: String,
}

/// A room: a queue of its own, played by its speakers and controlled by
/// several people.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Room {
    pub id: i64,
    pub name: String,
    /// The devices that make its sound.
    pub speakers: Vec<i64>,
    /// The people, by user id, who control it from anywhere.
    pub people: Vec<i64>,
    /// Whoever is on the same network as a speaker controls it too.
    pub home: bool,
}

/// A room as one device sees it now, for the menu that picks where to play.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomNow {
    #[serde(flatten)]
    pub room: Room,
    /// Whether this device may control it, from where it is.
    pub yours: bool,
    /// Whether this device is one of its speakers.
    pub here: bool,
    /// Whether a speaker is connected.
    pub ready: bool,
    pub playing: bool,
    /// Whether its queue holds anything still to play, paused or not.
    pub busy: bool,
    /// The set playing that is someone else's to run, by name.
    pub guarded: Option<String>,
    /// Who started what plays.
    pub host: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
    /// The names of the people following it, its speakers aside.
    pub with: Vec<String>,
}

/// What asking for a track came to, see `POST /api/session/request`: the
/// row it went in at, and whether it mixes there; no row when it was set
/// aside for whoever runs the set, as it would not mix.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Requested {
    pub at: Option<usize>,
    pub mixes: bool,
}

/// Where Dig takes its tracks from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "kebab-case")]
pub enum Source {
    /// Never heard nor liked: half by artists they like, half by others that
    /// sound close to what they like.
    New,
    /// Released lately by artists they like.
    Out,
    /// Liked, and not played for a month.
    Forgotten,
    /// The nearest to a track, not heard yet: to the one playing.
    Near { track: i64 },
    /// The same, for "more like this".
    Like { track: i64 },
    /// Of these styles, for someone Stelly knows nothing of yet.
    Styles { styles: Vec<crate::styles::Style> },
    /// What mixes with a track of one of their sets.
    Set { set: i64 },
    #[serde(other)]
    Other,
}

impl Source {
    /// What it is called, by the titles `title` knows; `set` is a set's name.
    pub fn name(&self, set: &str, title: impl Fn(i64) -> Option<String>) -> String {
        match self {
            Source::New => "New to you".into(),
            Source::Out => "Just out".into(),
            Source::Forgotten => "Liked and forgotten".into(),
            Source::Near { track } | Source::Like { track } => title(*track).map_or("Near it".into(), |title| format!("Near {title}")),
            Source::Styles { styles } => {
                let all = styles.iter().map(|style| style.label()).collect::<Vec<_>>().join(", ");
                let mut letters = all.chars();
                letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
            }
            Source::Set { .. } => format!("For {set}"),
            Source::Other => "Suggestions".into(),
        }
    }
}

/// Why a track is suggested: what chose it, and nothing else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "kebab-case")]
pub enum Why {
    ArtistYouLike { artist: String },
    /// It sounds close to `Suggestion::near`.
    Sounds,
    /// The day, as `2026-12-09`.
    Released { on: String },
    /// Unix seconds; not known for a like older than Stelly kept them.
    Liked { since: Option<i64> },
    /// They like it, or its album.
    Yours,
    /// Close to a track named: the one playing, or the one asked for.
    CloseTo { title: String },
    Style { style: crate::styles::Style },
    /// It mixes with a track of the set, after it or before it.
    Mixes { with: String, after: bool, smooth: bool, liked: bool },
    #[serde(other)]
    Other,
}

/// A track they like or play, near a suggestion.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Neighbour {
    pub id: i64,
    pub title: String,
    /// On the map.
    pub at: Option<(f32, f32)>,
    /// Liked, or else played.
    pub liked: bool,
}

/// One track Dig plays: which, why, where from, and where it is on the map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub track: TrackMeta,
    pub why: Why,
    /// The part to hear, in seconds.
    pub from: f64,
    pub until: f64,
    /// The whole track's length, once it was analysed for mixing.
    #[serde(default)]
    pub seconds: Option<f64>,
    #[serde(default)]
    pub bpm: Option<f64>,
    #[serde(default)]
    pub camelot: Option<String>,
    /// Whether the part starts by a drop.
    #[serde(default)]
    pub drop: bool,
    /// Up to three, the nearest first.
    #[serde(default)]
    pub near: Vec<Neighbour>,
    /// A few of the map's tracks around, as a sky behind.
    #[serde(default)]
    pub around: Vec<(f32, f32)>,
}

impl Suggestion {
    /// What of it is heard, and why.
    pub fn part(&self) -> crate::session::Part {
        crate::session::Part { track: self.track.track_id, from: self.from, until: self.until, why: self.words() }
    }

    /// Why, in words: "You like Tiral, and it sounds close to Night ferry."
    pub fn words(&self) -> String {
        let near = self.near.first().map(|near| near.title.trim());
        match (&self.why, near) {
            (Why::ArtistYouLike { artist }, Some(near)) => format!("You like {artist}, and it sounds close to {near}."),
            (Why::ArtistYouLike { artist }, None) => format!("You like {artist}."),
            (Why::Sounds, Some(near)) => format!("It sounds close to {near}, which you {}.", if self.near[0].liked { "like" } else { "play" }),
            (Why::Released { on }, _) => format!("{} released it on {on}.", self.track.artist),
            (Why::Liked { .. }, _) => "You like it, and have not played it for a month or more.".into(),
            (Why::Yours, _) => "You like it.".into(),
            (Why::CloseTo { title }, _) => format!("It sounds close to {}.", title.trim()),
            (Why::Mixes { with, after, smooth, liked }, _) => format!(
                "{} {} “{with}”{}.",
                if *smooth { "Smooth" } else { "Ok" },
                if *after { "after" } else { "before" },
                if *liked { ", and you like it" } else { "" }
            ),
            (Why::Style { style }, _) => format!("It is {}.", style.label()),
            (Why::Sounds | Why::Other, _) => String::new(),
        }
    }
}

/// What Discover shows one person now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Discover {
    /// There is a space to suggest from; else how far analysing it is.
    pub ready: bool,
    pub analysed: i64,
    pub to_analyse: i64,
    /// Nothing is known of them yet.
    pub fresh: bool,
    /// The styles they picked for a start.
    pub styles: Vec<crate::styles::Style>,
    pub sources: Vec<SourceNow>,
    pub stations: Vec<Station>,
}

/// Something to put on, found in what one likes and plays or made from words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Station {
    pub name: String,
    /// Why it is there.
    pub why: String,
    pub recipe: Recipe,
    /// Where a few of its tracks are on the map, to draw it by.
    #[serde(default)]
    pub marks: Vec<(f32, f32)>,
    /// One made from words, by the number it is removed by.
    #[serde(default)]
    pub made: Option<i64>,
}

/// One of Dig's sources, with what it would open on; nothing when it is
/// used up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceNow {
    pub source: Source,
    pub first: Option<Suggestion>,
}

/// What Dig asks for more with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DigRequest {
    pub source: Source,
    pub count: usize,
    /// What it has shown or has waiting, the latest last.
    #[serde(default)]
    pub before: Vec<i64>,
}

/// What a person says of a track in Dig; taken back with none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DigAnswer {
    /// Heard, and passed over or liked: not brought back for a while.
    Heard,
    /// Not for them: never picked for them again.
    Never,
}

/// A track kept for a set to come.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub track: crate::catalogue::RemoteTrack,
    /// Unix seconds; 0 leaves it to the server.
    #[serde(default)]
    pub at: i64,
    /// What played as it was kept, by name; empty when nothing did.
    #[serde(default)]
    pub from: String,
}

/// What makes or changes a room; what is left out stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speakers: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub people: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home: Option<bool>,
}

/// The one time a token is ever transmitted.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairingGrant {
    pub device: Device,
    pub token: String,
}

// -------------------------------------------------------------- the errors

/// A failure, in the shape the client can turn back into an `anyhow::Error`.
/// The server sends the message it would have logged: a family on a private
/// network, and a real error beats a sanitised 500.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiError {
    pub message: String,
    /// Which refusal it is, for the few a client tells apart from the rest
    /// of a status's: `NO_WAY`. Absent from the others, and from servers
    /// older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// The code of `/api/mix/fill`'s refusal when there is no run from the one
/// track to the other, see `ApiError::code`.
pub const NO_WAY: &str = "no-way";

/// What a draft or the vibe endpoint says when the server can't hear a vibe.
pub const VIBE_UNAVAILABLE: &str = "vibe not available on this server";

/// How close tracks sound to a set's vibe, 0 to 1, by track id; a track
/// with no CLAP vector is left out. `said` is why there is none, if so.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetVibe {
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub closeness: HashMap<i64, f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suggestion_says_why_in_words() {
        let near = |title: &str, liked| Neighbour { title: title.into(), liked, ..Neighbour::default() };
        let mut one = Suggestion {
            track: TrackMeta { artist: "Tiral".into(), ..TrackMeta::default() },
            why: Why::ArtistYouLike { artist: "Tiral".into() },
            from: 0.0, until: 30.0, seconds: None, bpm: None, camelot: None, drop: false,
            near: vec![near("Night ferry", true)],
            around: vec![],
        };
        assert_eq!(one.words(), "You like Tiral, and it sounds close to Night ferry.");
        one.why = Why::Sounds;
        assert_eq!(one.words(), "It sounds close to Night ferry, which you like.");
        one.near = vec![near("Night ferry", false)];
        assert_eq!(one.words(), "It sounds close to Night ferry, which you play.");
        one.why = Why::Released { on: "2026-12-09".into() };
        assert_eq!(one.words(), "Tiral released it on 2026-12-09.");
        // Nothing to say is said as nothing, never made up.
        (one.why, one.near) = (Why::Sounds, vec![]);
        assert_eq!(one.words(), "");
        let newer: Suggestion = serde_json::from_value(serde_json::json!({ "track": TrackMeta::default(), "why": { "why": "moon-phase" }, "from": 1.0, "until": 31.0 })).unwrap();
        assert_eq!((newer.why.clone(), newer.words()), (Why::Other, String::new()));
    }

    #[test]
    fn a_sets_vibe_reads_by_track_and_says_when_it_cant() {
        let vibe: SetVibe = serde_json::from_str(r#"{"closeness":{"7":0.8,"9":0.1}}"#).unwrap();
        assert_eq!((vibe.closeness.get(&7), vibe.said), (Some(&0.8), None));
        let json = serde_json::to_value(SetVibe { said: Some(VIBE_UNAVAILABLE.into()), ..SetVibe::default() }).unwrap();
        assert_eq!(json, serde_json::json!({"said": "vibe not available on this server"}));
    }

    /// A set's track that can't be fetched is said apart from the render's
    /// failure, which old apps read as they did; a reason this build does
    /// not know reads as unknown.
    #[test]
    fn an_unplayable_track_is_a_field_of_its_own() {
        let summary = SetSummary {
            render_failed: Some("track 7 is no longer available".into()),
            unplayable: Some(Unplayable { track: 7, why: Unavailable::Gone }),
            ..SetSummary::default()
        };
        let json = serde_json::to_value(&summary).unwrap();
        assert_eq!(json["render_failed"], "track 7 is no longer available");
        assert_eq!(json["unplayable"], serde_json::json!({ "track": 7, "why": "gone" }));
        assert_eq!(serde_json::from_value::<SetSummary>(json).unwrap(), summary);
        let old: SetSummary = serde_json::from_str(r#"{"id":1,"render_failed":"no"}"#).unwrap();
        assert_eq!(old.unplayable, None);
        let unknown: Unplayable = serde_json::from_str(r#"{"track":7,"why":"melted"}"#).unwrap();
        assert_eq!(unknown.why, Unavailable::Unknown);
        assert_eq!(Unavailable::Gone.words(), "is no longer available");
        assert_eq!(Unavailable::NoProvider.words(), "isn't on any music provider right now");
        assert_eq!(Unavailable::Unknown.words(), "can't be fetched");
        assert!(serde_json::to_value(SetSummary::default()).unwrap().get("unplayable").is_none());
    }

    /// A summary from a server that predates the checklist reads with none
    /// of its new fields, and a summary with nothing new to say writes none.
    #[test]
    fn a_summary_from_an_old_server_reads_with_nothing_new() {
        let old: SetSummary = serde_json::from_str(r#"{"id":1,"risky":2,"unplayable":{"track":7,"why":"gone"}}"#).unwrap();
        assert_eq!((old.over_by, old.unplayables.clone(), old.accepted), (None, vec![], 0));
        let json = serde_json::to_value(SetSummary::default()).unwrap();
        assert!(json.get("over_by").is_none() && json.get("unplayables").is_none());
        assert!(json.get("accepted").is_none());
    }

    #[test]
    fn a_plan_is_cut_with_its_ways() {
        let plan = MixPlan { tracks: vec![1, 2, 3, 4], ways: vec![MixWay::default(); 3], ..Default::default() };
        let cut = plan.clone().first(2);
        assert_eq!((cut.tracks, cut.ways.len()), (vec![1, 2], 1));
        assert_eq!(plan.clone().first(10), plan);
        assert_eq!(plan.first(0).tracks, vec![1], "a track at least");
    }

    #[test]
    fn admin_was_called_pipeline() {
        assert_eq!(Scope::parse("pipeline"), Some(Scope::Admin));
        assert_eq!(serde_json::from_str::<Scope>("\"pipeline\"").unwrap(), Scope::Admin);
        assert_eq!(serde_json::to_string(&Scope::Admin).unwrap(), "\"admin\"");
    }

    #[test]
    fn a_way_reads_as_the_server_writes_it() {
        let sent = r#"{"to":42,"score":0.71,"sound":0.8,"ratio":1.02,"key_steps":1,"energy":-1.5,
            "out":12,"out_at":[252.0,267.1],"into":2,"into_at":[36.0,51.1],"drop_lands":16.0,"cuts_drop":false}"#;
        let way: MixWay = serde_json::from_str(sent).unwrap();
        assert_eq!(way.to, 42);
        assert_eq!(way.out_at, (252.0, 267.1));
        assert_eq!(way.into_at, (36.0, 51.1));
        assert_eq!(way.key_steps, Some(1));
        assert_eq!(way.drop_lands, Some(16.0));

        // From a server before drops, and with a key unknown.
        let older = r#"{"to":7,"score":0.5,"sound":0.4,"ratio":0.97,"key_steps":null,"energy":null,
            "out":0,"out_at":[0.0,15.0],"into":1,"into_at":[15.0,30.0]}"#;
        let way: MixWay = serde_json::from_str(older).unwrap();
        assert_eq!((way.to, way.key_steps, way.drop_lands, way.cuts_drop), (7, None, None, false));
    }
}
