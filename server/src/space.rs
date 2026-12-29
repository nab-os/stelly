//! The one loaded copy of the space. Every client navigates through it: the
//! apps hold no space of their own, so a phone on a poor connection has
//! nothing to download before it can generate.
//!
//! Loaded at startup and again whenever a rebuild settles. Requests hold an
//! `Arc` to the copy they started on, so a swap never pulls it from under one,
//! and share it without a lock: one person's long walk holds up no one's
//! search.

use anyhow::Result;
use axum::body::Bytes;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;
use stelly_core::api::{
    BlockWeight, GenerateRequest, Mine, OrderRequest, Recipe, SpaceAlbum, SpaceArtist, SpaceIndex,
    SpaceInfo, SpaceSearch, SpaceSort, Step, TrackMeta, Word,
};
use stelly_core::db::Catalog;
use stelly_core::engine::Engine;
use stelly_core::map;
use stelly_core::paths::{Constraints, History, StationOf};
use stelly_core::phrases::{self, Phrases, PhrasesHead};
use stelly_core::vectors::{quantise, Key, VectorBlock, Vectors, VectorsHead};
use stelly_mix::mix::Mix;

/// How long a graph path may take before the wider corridor is given up on
/// for the even path. Most get through the first corridor in tens of
/// milliseconds, and never come near it.
const PATH_BUDGET: Duration = Duration::from_millis(500);

pub struct SpaceService {
    data_dir: PathBuf,
    db_path: PathBuf,
    loaded: RwLock<Option<Arc<Loaded>>>,
    /// The describing words, once embedded. Each load works out its baseline
    /// against them in the background as soon as both are there.
    vocabulary: OnceLock<Arc<Vocabulary>>,
}

struct Loaded {
    engine: Engine,
    built_at: String,
    /// Each track's searchable text, lowercased once per load rather than per
    /// query. Indexed by catalogue row, blocked rows included.
    haystacks: Vec<Haystack>,
    /// What follows from which artists are hidden, rebuilt when that changes.
    derived: RwLock<Arc<Derived>>,
    /// Held while a block list is applied and derived from, so two changes
    /// close together land in the order they came, the last one's derived
    /// last. Requests never take it.
    blocking: Mutex<()>,
    /// Where each describing word sits across this corpus, worked out in the
    /// background after the load. The words never change while the server
    /// runs, so the corpus is all it depends on.
    baseline: OnceLock<Vec<(f32, f32)>>,
    /// `/api/space/vectors`, once an explorer has asked, for the stamp it was
    /// built at. Only stelly-explorer asks, so it is built then rather than
    /// in `derive`, which every hidden artist waits on.
    vectors: Mutex<Option<Arc<Prepared>>>,
    /// `/api/mix/phrases`, once an explorer has asked, for the stamp and mix
    /// library it was built from.
    phrases: Mutex<Option<Arc<Prepared>>>,
    /// The styles of every track, see `styles`, once a set has asked.
    styles: OnceLock<Arc<HashMap<i64, stelly_core::styles::Mask>>>,
    /// What is near what each person likes, once Discover has asked.
    closes: crate::discover::Closes,
    /// Where the tracks that draw a station made from words are, by those.
    marks: Mutex<HashMap<String, Vec<(f32, f32)>>>,
}

/// The words a track can be described with, and their CLAP text embeddings,
/// row-aligned.
#[derive(Default)]
pub struct Vocabulary {
    pub words: Vec<String>,
    pub vectors: Vec<Vec<f32>>,
}

/// Searchable text, kept per field: terms are split on whitespace, so no term
/// can span two of them.
struct Haystack {
    artist: String,
    title: String,
    album: String,
}

/// Everything a client caches, worked out once per load or block change.
pub struct Derived {
    pub index: SpaceIndex,
    /// `index` as JSON.
    pub index_body: Prepared,
    /// `map::payload`, the binary the map's canvas reads.
    pub points: Prepared,
    /// `map::meta`, as JSON, for apps from before `meta_binary`.
    pub meta: Prepared,
    /// `map::meta_binary`.
    pub meta_binary: Prepared,
    pub in_space: i64,
    pub on_map: i64,
}

/// One of the bodies a client caches, serialised and compressed once here
/// rather than per request: megabytes each, asked for by every device after
/// every rebuild.
pub struct Prepared {
    /// Names this body at this stamp, for `If-None-Match`.
    pub tag: String,
    pub content_type: &'static str,
    pub raw: Bytes,
    pub zstd: Bytes,
}

/// The level the compression layer used. Level 19 takes a fifth off the
/// labels but adds a second to every derive, which hiding an artist waits on.
const ZSTD_LEVEL: i32 = 3;

impl Prepared {
    fn new(stamp: &str, name: &str, content_type: &'static str, raw: Vec<u8>) -> Self {
        // Only fails on a bad level or out of memory.
        let zstd = zstd::bulk::compress(&raw, ZSTD_LEVEL).unwrap_or_default();
        Prepared {
            tag: stelly_core::api::space_tag(stamp, name),
            content_type,
            raw: Bytes::from(raw),
            zstd: Bytes::from(zstd),
        }
    }
}

/// What a recipe's words were embedded as, those that have any: its phrase,
/// and CLAP's energy and danceability directions, one after the other, when
/// the text tower is there to give them.
#[derive(Clone, Default)]
pub struct Embedded {
    pub phrase: Option<Arc<Vec<f32>>>,
    pub axes: Option<Arc<Vec<f32>>>,
}

impl SpaceService {
    pub fn new(data_dir: PathBuf, db_path: PathBuf) -> Self {
        Self {
            data_dir,
            db_path,
            loaded: RwLock::new(None),
            vocabulary: OnceLock::new(),
        }
    }

    /// Load the space from disk, replacing whatever was loaded. Blocking:
    /// reading the catalogue and its embeddings takes a second or two. A
    /// corpus without a space yet is an error here, and leaves the old copy.
    pub fn reload(&self) -> Result<()> {
        let engine = Engine::load(&self.data_dir, &self.db_path)?;
        let built_at = engine.space.manifest.built_at.clone();
        let catalog = engine.catalog();
        let haystacks = (0..catalog.len())
            .map(|i| {
                let track = catalog.get(i);
                Haystack {
                    artist: track.artist.to_lowercase(),
                    title: track.title.to_lowercase(),
                    album: track.album.to_lowercase(),
                }
            })
            .collect();
        let derived = derive(&catalog, &built_at);

        let loaded = Loaded {
            engine,
            built_at,
            haystacks,
            derived: RwLock::new(Arc::new(derived)),
            blocking: Mutex::new(()),
            baseline: OnceLock::new(),
            vectors: Mutex::new(None),
            phrases: Mutex::new(None),
            styles: OnceLock::new(),
            closes: Default::default(),
            marks: Default::default(),
        };
        let loaded = Arc::new(loaded);
        // Under the lock `set_vocabulary` reads the load through, so
        // whichever of the two comes last starts the baseline.
        let vocabulary = {
            let mut slot = self.loaded.write().unwrap_or_else(|e| e.into_inner());
            *slot = Some(loaded.clone());
            self.vocabulary.get().cloned()
        };
        if let Some(vocabulary) = vocabulary {
            loaded.prepare(vocabulary);
        }
        // Read back, or a minute's work after a rebuild: radio walks without
        // it until then, and an excursion waits for it.
        let atlas = loaded.clone();
        std::thread::spawn(move || {
            atlas.engine.atlas_or_build();
        });
        Ok(())
    }

    /// Hand over the describing words, once embedded, and start the loaded
    /// space's baseline against them.
    pub fn set_vocabulary(&self, vocabulary: Arc<Vocabulary>) {
        let loaded = {
            let slot = self.loaded.read().unwrap_or_else(|e| e.into_inner());
            let _ = self.vocabulary.set(vocabulary.clone());
            slot.clone()
        };
        if let Some(loaded) = loaded {
            loaded.prepare(vocabulary);
        }
    }

    fn loaded(&self) -> Option<Arc<Loaded>> {
        self.loaded.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Apply a changed block list, and redo what depends on it.
    pub fn set_blocked(&self, blocked: HashSet<i64>) {
        let Some(loaded) = self.loaded() else { return };
        let _blocking = loaded.blocking.lock().unwrap_or_else(|e| e.into_inner());
        let catalog = loaded.engine.set_blocked(blocked);
        let derived = derive(&catalog, &loaded.built_at);
        *loaded.derived.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(derived);
    }

    /// What there is, for a client deciding whether its cache still holds.
    /// The default when nothing is built yet: no stamp, no tracks.
    pub fn info(&self, tower: bool) -> SpaceInfo {
        let Some(loaded) = self.loaded() else {
            return SpaceInfo::default();
        };
        let derived = loaded.derived();
        let engine = &loaded.engine;
        SpaceInfo {
            stamp: derived.index.stamp.clone(),
            n_tracks: engine.space.manifest.n_tracks,
            blocks: engine
                .space
                .manifest
                .blocks
                .iter()
                .map(|block| BlockWeight {
                    name: block.name.clone(),
                    default_weight: engine
                        .space
                        .manifest
                        .weights
                        .get(&block.name)
                        .copied()
                        .unwrap_or(block.default_weight),
                })
                .collect(),
            can_steer: tower && engine.has_audio_embeddings(),
            in_space: derived.in_space,
            on_map: derived.on_map,
        }
    }

    /// Every visible track with its row of the space, see `stelly_core::vectors`.
    /// Built under the lock, so explorers asking at once wait for one build
    /// rather than each making their own.
    pub fn vectors(&self) -> Option<Arc<Prepared>> {
        let loaded = self.loaded()?;
        let stamp = loaded.derived().index.stamp.clone();
        let tag = stelly_core::api::space_tag(&stamp, "vectors");
        let mut slot = loaded.vectors.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(body) = slot.as_ref().filter(|body| body.tag == tag) {
            return Some(body.clone());
        }
        // Without them every track is drawn keyless, which is no reason to
        // send nothing.
        let keys = read_keys(&self.db_path).unwrap_or_else(|err| {
            eprintln!("vectors: reading the keys failed: {err:#}");
            HashMap::new()
        });
        let vectors = vectors(&loaded.engine, &keys, &stamp);
        let body = Arc::new(Prepared::new(&stamp, "vectors", "application/octet-stream", vectors.encode()));
        *slot = Some(body.clone());
        Some(body)
    }

    /// Every mix-analysed track of the space with its phrases, see
    /// `stelly_core::phrases`. Built when first asked after the space or the
    /// mix library changed, under the lock, so explorers asking at once wait
    /// for one build. `None` with no space, or no semantic block to put the
    /// phrases in.
    pub fn phrases(&self, mix: &Arc<Mix>) -> Option<Arc<Prepared>> {
        let loaded = self.loaded()?;
        let stamp = loaded.derived().index.stamp.clone();
        // The mix library is replaced whole when it changes: where this one
        // sits, and how many it holds, say which it is.
        let name = format!("phrases-{:x}-{}", Arc::as_ptr(mix) as usize, mix.len());
        let tag = stelly_core::api::space_tag(&stamp, &name);
        let mut slot = loaded.phrases.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(body) = slot.as_ref().filter(|body| body.tag == tag) {
            return Some(body.clone());
        }
        let built = match phrase_rows(&loaded.engine, mix, &self.data_dir, &stamp) {
            Ok(built) => built,
            Err(err) => {
                eprintln!("phrases: {err:#}");
                return None;
            }
        };
        let body = Arc::new(Prepared::new(&stamp, &name, "application/octet-stream", built.encode()));
        *slot = Some(body.clone());
        Some(body)
    }

    pub fn derived(&self) -> Option<Arc<Derived>> {
        Some(self.loaded()?.derived())
    }

    /// The space's rows for these ids, in the order asked, leaving out any it
    /// does not hold.
    pub fn tracks(&self, ids: &[i64]) -> Option<Vec<TrackMeta>> {
        let loaded = self.loaded()?;
        let index_of = &loaded.engine.space.index_of;
        let catalog = loaded.engine.catalog();
        Some(
            ids.iter()
                .filter_map(|id| index_of.get(id))
                .map(|&row| catalog.get(row).clone())
                .collect(),
        )
    }

    /// An artist's tracks in the space, the hidden ones left out, in the
    /// space's order.
    pub fn artist_tracks(&self, artist: i64) -> Option<Vec<TrackMeta>> {
        let loaded = self.loaded()?;
        let catalog = loaded.engine.catalog();
        Some(catalog.visible().map(|i| catalog.get(i)).filter(|track| track.artist_id == artist).cloned().collect())
    }

    /// The tracks of each of a set's artists and albums in the space, the
    /// hidden ones left out, with how many the set takes of each.
    pub fn source_tracks(&self, sources: &[stelly_core::sets::Source]) -> Option<Vec<(u8, Vec<i64>)>> {
        use stelly_core::sets::SourceKind;
        let loaded = self.loaded()?;
        let catalog = loaded.engine.catalog();
        Some(
            sources
                .iter()
                .map(|source| {
                    let artist = source.id.parse::<i64>().ok();
                    let ids = catalog
                        .visible()
                        .map(|i| catalog.get(i))
                        .filter(|track| match source.kind {
                            SourceKind::Artist => Some(track.artist_id) == artist,
                            SourceKind::Album => track.album_id == source.id,
                        })
                        .map(|track| track.track_id)
                        .collect();
                    (source.count, ids)
                })
                .collect(),
        )
    }

    /// Which of the space's tracks `history` likes, directly or through an
    /// album, and which it has heard. Hidden ones left out. Not through a
    /// liked artist: the crawl grows the space out of those, so they would
    /// light up a fifth of it.
    pub fn mine(&self, history: &History) -> Option<Mine> {
        let loaded = self.loaded()?;
        let index_of = &loaded.engine.space.index_of;
        let catalog = loaded.engine.catalog();
        let shown = |id: &i64| index_of.get(id).is_some_and(|&i| !catalog.is_blocked(i));
        // A favourites radio's favourites, which the weighting has no say in.
        let favourites = loaded.engine.navigator(&HashMap::new()).favourites(history);
        Some(Mine {
            liked: (0..favourites.len()).filter(|&i| favourites[i]).map(|i| catalog.get(i).track_id).collect(),
            heard: history.heard.keys().copied().filter(|id| shown(id)).collect(),
        })
    }

    pub fn search(&self, query: &str, sort: SpaceSort, descending: bool, limit: usize, by_artist: bool) -> Option<SpaceSearch> {
        let loaded = self.loaded()?;
        let catalog = loaded.engine.catalog();
        let terms: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();

        // Tracks, on their titles, or their artists' names. Something starting with what was typed is
        // far likelier to be the thing meant than something merely containing
        // it, so those go first.
        let mut found: Vec<(u8, usize)> = Vec::new();
        for i in catalog.visible() {
            let Some(haystack) = loaded.haystacks.get(i) else { continue };
            if !terms.iter().all(|term| haystack.title.contains(term) || by_artist && haystack.artist.contains(term)) {
                continue;
            }
            let rank = match terms.first() {
                Some(first) => u8::from(!(haystack.artist.starts_with(first) || haystack.title.starts_with(first))),
                None => 0,
            };
            found.push((rank, i));
        }
        let total = found.len();
        found.sort_by_key(|entry| entry.0);

        let mut rows: Vec<usize> = found.into_iter().map(|(_, i)| i).collect();
        let field = |i: usize| -> &str {
            let haystack = &loaded.haystacks[i];
            match sort {
                SpaceSort::Title => &haystack.title,
                SpaceSort::Artist => &haystack.artist,
                SpaceSort::Album => &haystack.album,
                SpaceSort::Rank => "",
            }
        };
        // Stable either way round, so ties keep the rank order they came in.
        match (sort, descending) {
            (SpaceSort::Rank, false) => {}
            (SpaceSort::Rank, true) => rows.reverse(),
            (_, false) => rows.sort_by(|&a, &b| field(a).cmp(field(b))),
            (_, true) => rows.sort_by(|&a, &b| field(b).cmp(field(a))),
        }
        rows.truncate(limit);
        let tracks = rows.into_iter().map(|i| catalog.get(i).clone()).collect();

        let (albums, artists) = groups(&loaded.haystacks, &catalog, &terms);
        Some(SpaceSearch {
            total,
            tracks,
            albums,
            artists,
        })
    }

    /// Run a recipe. Drift and mood need the phrase embedded first, which is
    /// the caller's to do: it is async, and this blocks. `history` is the
    /// asker's, for radio and excursions, and `refused` what is not for them,
    /// which no recipe picks.
    pub fn generate(&self, request: &GenerateRequest, embedded: &Embedded, history: &History, refused: &HashSet<i64>) -> Option<Vec<Step>> {
        let (embedding, axes) = (embedded.phrase.as_deref().map(Vec::as_slice), embedded.axes.as_deref().map(Vec::as_slice));
        let loaded = self.loaded()?;
        let navigator = loaded.engine.navigator(&request.weights).without(refused, &request.recipe.seeds());
        let count = request.count;
        let exclude: std::collections::HashSet<i64> = request.exclude.iter().copied().collect();
        let constraints = Constraints { exclude: exclude.clone(), ..Constraints::default() };

        let mut steps = match (&request.recipe, embedding) {
            // Led by the seed itself, as radio and path are: the list then
            // plays as "this, and what sounds like it" rather than starting
            // somewhere other than the track that was asked about.
            (Recipe::Neighbours { seed }, _) => match navigator.index_of.get(seed) {
                Some(&i) => {
                    let mut steps = vec![Step {
                        track: navigator.catalog.get(i).clone(),
                        similarity: None,
                        part: None,
                    }];
                    // Neighbours take no constraints, so as many more are
                    // asked for as could be left out below, and the list is
                    // cut back to its length after: carried on from a
                    // queue's last track, the nearest are mostly queued.
                    steps.extend(navigator.neighbours(*seed, count.saturating_sub(1) + exclude.len(), false));
                    steps.retain(|step| !exclude.contains(&step.track.track_id));
                    steps.truncate(count);
                    steps
                }
                None => Vec::new(),
            },
            (Recipe::Radio { seed }, _) => navigator.radio_nearest(*seed, count, request.penalty, &constraints, history),
            (Recipe::Favourites { seed, skip }, _) => {
                navigator.favourites_radio(*seed, *skip, count, request.penalty, &constraints, history)
            }
            (Recipe::Artist { artist, seed, skip, .. }, _) => {
                navigator.artist_radio(*artist, *seed, *skip, count, &constraints, history)
            }
            // A mode only a newer build knows: nothing to make here.
            // Discover's own, see `discover_routes::list`.
            (Recipe::Source { .. } | Recipe::Other, _) => Vec::new(),
            (Recipe::Path { a, b, even: true }, _) => navigator.interpolate(*a, *b, count, &constraints),
            (Recipe::Path { a, b, even: false }, _) => navigator.graph_path(*a, *b, 16, count, PATH_BUDGET),
            (Recipe::Drift { seed, .. }, Some(embedding)) => {
                navigator.drift_to_text(*seed, embedding, count, 5, &constraints)
            }
            (Recipe::Mood { .. }, Some(embedding)) => navigator.mood(embedding, count, request.penalty, &constraints),
            (Recipe::Drift { .. } | Recipe::Mood { .. }, None) => Vec::new(),
            (Recipe::Station { styles, phrase, new, energy, seed, skip, .. }, embedding) => {
                let known = self.styles()?;
                let words = phrase.as_deref().zip(embedding);
                if phrase.is_some() && words.is_none() {
                    return Some(Vec::new());
                }
                let costs = crate::stations::costs(&navigator, &known, styles, words);
                let energies = loaded.engine.energy(axes.map(|axes| axes.split_at(axes.len() / 2)));
                navigator.station(&StationOf { costs: &costs, new: *new, energy: *energy }, *seed, *skip, count, request.penalty, history, &energies, &constraints)
            }
            (Recipe::Excursion { seed, skip }, _) => {
                let atlas = navigator.atlas.clone().unwrap_or_else(|| loaded.engine.atlas_or_build());
                navigator.excursion(*seed, *skip, count, request.penalty, history, &atlas, &constraints, PATH_BUDGET)
            }
            (Recipe::Steer { seed, steer, from_energy }, _) => {
                let energy = loaded.engine.energy(axes.map(|axes| axes.split_at(axes.len() / 2)));
                navigator.steered(*seed, *steer, *from_energy, count, request.penalty, history, &energy, &constraints)
            }
            (Recipe::Wave { seed, shape, reach, skip }, _) => {
                let energy = loaded.engine.energy(axes.map(|axes| axes.split_at(axes.len() / 2)));
                navigator.wave(*seed, *shape, *reach, *skip, count, request.penalty, history, &energy, &constraints)
            }
        };
        // The walks keep to the constraints, but each starts on its seed,
        // which, carrying a segment on from its last track, is queued
        // already; and neighbours take no constraints at all.
        if !exclude.is_empty() {
            steps.retain(|step| !exclude.contains(&step.track.track_id));
        }
        Some(steps)
    }

    /// The energy of those of `ids` the space holds, 0 to 1, as a wave reads
    /// it; `axes` as `generate` takes them for a wave, asked for only when
    /// the energy is not worked out yet. None while no space is built.
    pub fn energies(&self, ids: &[i64], axes: impl FnOnce() -> Option<Vec<f32>>) -> Option<HashMap<i64, f32>> {
        let loaded = self.loaded()?;
        let energy = loaded.engine.energy_with(axes);
        Some(energies_of(&loaded.engine.space.index_of, &energy, ids))
    }

    /// The words a track sounds like more than the rest of the space does,
    /// best first. Empty when the space holds no CLAP vector for it.
    pub fn describe(&self, track_id: i64, vocabulary: &Vocabulary, count: usize) -> Option<Vec<Word>> {
        let loaded = self.loaded()?;
        // When it is still being worked out this waits for it, holding up no
        // one else. The weights do not matter to a description.
        let baseline = loaded.baseline(vocabulary);
        let navigator = loaded.engine.navigator(&HashMap::new());
        let Some(scores) = navigator.describe(track_id, &vocabulary.vectors, baseline) else {
            return Some(Vec::new());
        };
        let mut words: Vec<Word> = vocabulary
            .words
            .iter()
            .zip(scores)
            .map(|(word, score)| Word { word: word.clone(), score })
            .collect();
        words.sort_by(|a, b| b.score.total_cmp(&a.score));
        words.truncate(count);
        Some(words)
    }

    /// How close those of `ids` with a CLAP vector sound to `direction`, 0
    /// to 1, against the whole space. None while no space is built, or when
    /// it has no CLAP vectors of `direction`'s length to hear it by.
    pub fn closeness(&self, ids: &[i64], direction: &[f32]) -> Option<HashMap<i64, f32>> {
        let loaded = self.loaded()?;
        let catalog = loaded.engine.catalog();
        if catalog.clap.as_ref().is_none_or(|clap| clap.is_empty()) || catalog.clap_dims != direction.len() {
            return None;
        }
        Some(loaded.engine.navigator(&HashMap::new()).closeness(ids, direction))
    }

    /// Whose every track is, by the provider's id; those it gives none are
    /// left out.
    pub fn artists(&self) -> Option<HashMap<i64, i64>> {
        let loaded = self.loaded()?;
        Some(loaded.engine.catalog().tracks.iter().filter(|track| track.artist_id >= 0).map(|track| (track.track_id, track.artist_id)).collect())
    }

    /// The styles of every track with a CLAP vector, hidden ones too; none
    /// while no space is built, empty when it has none to hear them by.
    pub fn styles(&self) -> Option<Arc<HashMap<i64, stelly_core::styles::Mask>>> {
        let loaded = self.loaded()?;
        let styles = loaded.styles.get_or_init(|| {
            let catalog = loaded.engine.catalog();
            let ids: Vec<i64> = catalog.tracks.iter().map(|track| track.track_id).collect();
            Arc::new(crate::styles::of_all(&ids, catalog.clap.as_deref().map_or(&[], Vec::as_slice), catalog.clap_dims))
        });
        Some(styles.clone())
    }

    /// What `ask` wants for `person`, see `discover`. Seconds the first time
    /// for each person; none while no space is built.
    pub fn suggest(&self, person: &crate::discover::Person, asks: &[crate::discover::Ask]) -> Option<Vec<Vec<crate::discover::Picked>>> {
        let loaded = self.loaded()?;
        let styles = self.styles()?;
        let nav = loaded.engine.navigator(&HashMap::new());
        let close = loaded.closes.of(&nav, person);
        Some(asks.iter().map(|ask| crate::discover::pick(&nav, person, &close, &styles, ask)).collect())
    }

    /// `ids` as suggested to `person` by a list that says nothing of why.
    pub fn told(&self, person: &crate::discover::Person, ids: &[i64]) -> Option<Vec<crate::discover::Picked>> {
        let loaded = self.loaded()?;
        let nav = loaded.engine.navigator(&HashMap::new());
        let close = loaded.closes.of(&nav, person);
        Some(ids.iter().filter_map(|id| nav.index_of.get(id)).map(|&row| crate::discover::known(&nav, person, &close, row)).collect())
    }

    /// What would go in a set of `person`'s, see `fitting`.
    pub fn fitting(&self, person: &crate::discover::Person, mix: &Mix, scale: stelly_mix::transitions::SoundScale, set: &crate::fitting::Wanted, ask: &crate::discover::Ask) -> Option<Vec<crate::discover::Picked>> {
        let nav = self.loaded()?.engine.navigator(&HashMap::new());
        Some(crate::fitting::pick(&nav, person, &*self.styles()?, mix, scale, set, ask))
    }

    /// The other releases of `id`, each with how alike the two sound, 0 to
    /// 1: one title by one artist is often two songs, or a remix that does
    /// not say so.
    pub fn releases(&self, id: i64) -> Vec<(i64, f32)> {
        let Some(loaded) = self.loaded() else { return Vec::new() };
        let nav = loaded.engine.navigator(&HashMap::new());
        let (Some(&row), Some(clap)) = (nav.index_of.get(&id), nav.catalog.clap.as_ref()) else { return Vec::new() };
        let dims = nav.catalog.clap_dims;
        let heard = |row: usize| clap.get(row * dims..(row + 1) * dims).unwrap_or(&[]);
        let alike = |other: usize| {
            let (a, b) = (heard(row), heard(other));
            let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
            a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>() / (norm(a) * norm(b)).max(1e-9)
        };
        nav.catalog.twins(row).iter().map(|&twin| (nav.catalog.get(twin).track_id, alike(twin))).collect()
    }

    /// `ids` and every other release of each the space holds.
    pub fn with_twins(&self, ids: Vec<i64>) -> HashSet<i64> {
        let mut all: HashSet<i64> = ids.iter().copied().collect();
        if let Some(loaded) = self.loaded().filter(|_| !ids.is_empty()) {
            let nav = loaded.engine.navigator(&HashMap::new());
            let rows = ids.iter().filter_map(|id| nav.index_of.get(id));
            all.extend(rows.flat_map(|&row| nav.catalog.twins(row)).map(|&twin| nav.catalog.get(twin).track_id));
        }
        all
    }

    /// The stations `person` is offered; none while no space is built.
    pub fn stations(&self, person: &crate::discover::Person, asked: &crate::stations::Asked) -> Option<Vec<stelly_core::api::Station>> {
        let loaded = self.loaded()?;
        let nav = loaded.engine.navigator(&HashMap::new()).without(&person.refused, &[]);
        let styles = self.styles()?;
        // A pass over the whole space for each, so once for each.
        let marks = |phrase: &str, embedding: &[f32]| {
            let known = loaded.marks.lock().unwrap_or_else(|e| e.into_inner()).get(phrase).cloned();
            known.unwrap_or_else(|| {
                let marks = crate::stations::marks_of_words(&nav, &styles, phrase, embedding);
                loaded.marks.lock().unwrap_or_else(|e| e.into_inner()).insert(phrase.to_string(), marks.clone());
                marks
            })
        };
        Some(crate::stations::offered(&nav, person, &styles, asked, &marks))
    }

    pub fn order(&self, request: &OrderRequest) -> Option<Vec<i64>> {
        let loaded = self.loaded()?;
        let navigator = loaded.engine.navigator(&request.weights);
        Some(navigator.shortest_path_order(&request.ids, request.from))
    }
}

impl Loaded {
    fn derived(&self) -> Arc<Derived> {
        self.derived.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The baseline, worked out by whoever asks first while the others wait.
    /// Half a second on 23k tracks, seconds on a large corpus.
    fn baseline(&self, vocabulary: &Vocabulary) -> &[(f32, f32)] {
        self.baseline.get_or_init(|| {
            let catalog = self.engine.catalog();
            let clap = catalog.clap.as_deref().map_or(&[][..], Vec::as_slice);
            stelly_core::paths::text_baseline(clap, catalog.clap_dims, &vocabulary.vectors)
        })
    }

    /// Work the baseline out in the background, so the first description
    /// asked of this load does not.
    fn prepare(self: &Arc<Self>, vocabulary: Arc<Vocabulary>) {
        let loaded = self.clone();
        std::thread::spawn(move || {
            loaded.baseline(&vocabulary);
        });
    }
}

fn derive(catalog: &Catalog, built_at: &str) -> Derived {
    // The build and the hidden artists are all a client's copy depends on.
    // Hashed rather than counted, so it survives a server restart.
    let mut blocked: Vec<i64> = catalog.blocked_artists().iter().copied().collect();
    blocked.sort_unstable();
    let mut hasher = DefaultHasher::new();
    blocked.hash(&mut hasher);
    let stamp = format!("{built_at}/{:016x}", hasher.finish());

    let (albums, artists) = catalog.reach();
    let ids: Vec<i64> = catalog.visible().map(|i| catalog.get(i).track_id).collect();
    let in_space = ids.len() as i64;
    let on_map = catalog.visible().filter(|&i| catalog.get(i).x.is_some()).count() as i64;

    let index = SpaceIndex {
        stamp,
        ids,
        albums: albums.into_iter().collect(),
        artists: artists.into_iter().collect(),
    };
    let stamp = &index.stamp;
    let map_meta = map::meta(catalog);
    // Side by side: the labels take the longest to compress, in both forms.
    let (index_body, points, meta, meta_binary) = std::thread::scope(|scope| {
        let points = scope.spawn(|| {
            Prepared::new(stamp, "points", "application/octet-stream", map::payload(catalog))
        });
        let meta = scope.spawn(|| {
            let meta = serde_json::to_vec(&map_meta).unwrap_or_default();
            Prepared::new(stamp, "meta", "application/json", meta)
        });
        let meta_binary = scope.spawn(|| {
            Prepared::new(stamp, "meta-binary", "application/octet-stream", map::meta_binary(&map_meta))
        });
        let index_body = serde_json::to_vec(&index).unwrap_or_default();
        let index_body = Prepared::new(stamp, "index", "application/json", index_body);
        (index_body, points.join(), meta.join(), meta_binary.join())
    });
    let joined = |body: std::thread::Result<Prepared>| body.unwrap_or_else(|panic| std::panic::resume_unwind(panic));

    Derived {
        index_body,
        points: joined(points),
        meta: joined(meta),
        meta_binary: joined(meta_binary),
        index,
        in_space,
        on_map,
    }
}

/// Each analysed track's key and how sure the analyser was of it, from what
/// `analyse` stored. The space keeps the key only as a direction on the
/// circle of fifths, normalised past reading back.
fn read_keys(db_path: &std::path::Path) -> Result<HashMap<i64, (u8, u8)>> {
    use diesel::prelude::*;
    use stelly_core::schema::features;
    let mut conn = crate::db::connect(db_path, Duration::from_secs(5))?;
    let rows: Vec<(i64, Option<String>)> = features::table
        .filter(features::descriptors_json.is_not_null())
        .select((features::track_id, features::descriptors_json))
        .load(&mut conn)?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, json)| {
            let descriptors: serde_json::Value = serde_json::from_str(&json?).ok()?;
            let key = Key::parse(descriptors.get("key")?.as_str()?, descriptors.get("scale").and_then(|v| v.as_str()))?;
            let strength = descriptors.get("key_strength").and_then(|v| v.as_f64()).unwrap_or(0.0);
            Some((id, (Key::encode(Some(key)), (strength.clamp(0.0, 1.0) * 255.0).round() as u8)))
        })
        .collect())
}

/// Each visible track the mix library holds, by id, with its phrases' starts
/// and their sounds put into the semantic block. Hundreds of thousands of
/// phrases through a 512-wide PCA: shared over the cores.
fn phrase_rows(engine: &Engine, mix: &Mix, data_dir: &std::path::Path, stamp: &str) -> Result<Phrases> {
    use anyhow::Context;
    let space = &engine.space;
    let block = space.manifest.blocks.iter().find(|b| b.name == "semantic").context("the space has no semantic block")?;
    let (mean, components) = space.semantic_pca(data_dir)?;
    let dims = block.end - block.start;
    anyhow::ensure!(components.len() == dims * mean.len(), "semantic_pca.bin does not fit the semantic block, rebuild the space");

    let catalog = engine.catalog();
    let visible: HashSet<i64> = catalog.visible().map(|i| catalog.get(i).track_id).collect();
    let mut ids: Vec<i64> = mix.summaries().into_iter().map(|s| s.id).filter(|id| visible.contains(id)).collect();
    ids.sort_unstable();

    let one = |id: i64| -> Option<(i64, Vec<f32>, Vec<i8>)> {
        let track = mix.track(id)?;
        let mut starts = Vec::with_capacity(track.segments.len());
        let mut rows = Vec::with_capacity(track.segments.len() * dims);
        for segment in track.segments.iter().take(u16::MAX as usize) {
            if segment.embedding.len() != mean.len() {
                continue;
            }
            starts.push(segment.start as f32);
            let row = phrases::semantic(&segment.embedding, &mean, &components, &block.mean, &block.std);
            rows.extend(row.iter().map(|x| quantise(*x)));
        }
        (!starts.is_empty()).then_some((id, starts, rows))
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    let chunk = ids.len().div_ceil(threads).max(1);
    let built: Vec<(i64, Vec<f32>, Vec<i8>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = ids.chunks(chunk).map(|part| scope.spawn(move || part.iter().filter_map(|id| one(*id)).collect::<Vec<_>>())).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });

    let mut out = Phrases {
        head: PhrasesHead { stamp: stamp.to_string(), block: block.name.clone(), start: block.start, dims, ..Default::default() },
        ..Phrases::default()
    };
    for (id, starts, rows) in built {
        out.ids.push(id);
        out.counts.push(starts.len() as u16);
        out.starts.extend(starts);
        out.rows.extend(rows);
    }
    out.head.tracks = out.ids.len();
    out.head.phrases = out.starts.len();
    Ok(out)
}

/// The visible tracks, in catalogue order, which is the space's row order.
fn vectors(engine: &Engine, keys: &HashMap<i64, (u8, u8)>, stamp: &str) -> Vectors {
    let catalog = engine.catalog();
    let space = &engine.space;
    let rows: Vec<usize> = catalog.visible().collect();
    let dims = space.manifest.n_dims;

    let mut genres: Vec<String> = Vec::new();
    let mut genre_of: HashMap<&str, u16> = HashMap::new();
    let mut v = Vectors {
        head: VectorsHead {
            stamp: stamp.to_string(),
            n: rows.len(),
            dims,
            blocks: space
                .manifest
                .blocks
                .iter()
                .map(|b| VectorBlock {
                    name: b.name.clone(),
                    start: b.start,
                    end: b.end,
                    columns: b.columns.clone(),
                    default_weight: b.default_weight,
                })
                .collect(),
            genres: Vec::new(),
        },
        rows: Vec::with_capacity(rows.len() * dims),
        ..Vectors::default()
    };
    for &i in &rows {
        let track = catalog.get(i);
        v.ids.push(track.track_id);
        v.xy.push([track.x.unwrap_or(f32::NAN), track.y.unwrap_or(f32::NAN)]);
        let genre = *genre_of.entry(track.genre.as_str()).or_insert_with(|| {
            genres.push(track.genre.clone());
            (genres.len() - 1) as u16
        });
        v.genre.push(genre);
        v.artist.push(track.artist_id);
        v.rows.extend(space.row(i).iter().map(|x| quantise(*x)));
        v.bpm.push(track.bpm.unwrap_or(f32::NAN));
        let (key, strength) = keys.get(&track.track_id).copied().unwrap_or((Key::NONE, 0));
        v.key.push(key);
        v.key_strength.push(strength);
        v.titles.push(track.title.clone());
        v.artists.push(track.artist.clone());
        v.albums.push(track.album.clone());
    }
    v.head.genres = genres;
    v
}

/// The albums and artists behind the tracks matching every term somewhere in
/// artist, title or album, best match first.
fn groups(haystacks: &[Haystack], catalog: &Catalog, terms: &[String]) -> (Vec<SpaceAlbum>, Vec<SpaceArtist>) {
    let Some(first) = terms.first() else {
        return Default::default();
    };

    let mut albums: Vec<(u8, SpaceAlbum)> = Vec::new();
    let mut artists: Vec<(u8, SpaceArtist)> = Vec::new();
    let mut album_at: HashMap<String, usize> = HashMap::new();
    let mut artist_at: HashMap<i64, usize> = HashMap::new();

    for i in catalog.visible() {
        let Some(haystack) = haystacks.get(i) else { continue };
        if !terms.iter().all(|term| {
            haystack.artist.contains(term) || haystack.title.contains(term) || haystack.album.contains(term)
        }) {
            continue;
        }
        let track = catalog.get(i);

        // Named after what was typed first, the same preference a track gets,
        // but on the album's own title here.
        let rank = u8::from(!(haystack.artist.starts_with(first) || haystack.album.starts_with(first)));
        let artist_id = Some(track.artist_id).filter(|id| *id >= 0);

        if !track.album_id.is_empty() {
            let at = *album_at.entry(track.album_id.clone()).or_insert_with(|| {
                albums.push((
                    rank,
                    SpaceAlbum {
                        id: track.album_id.clone(),
                        title: track.album.clone(),
                        artist: track.artist.clone(),
                        artist_id,
                        image: track.image.clone(),
                    },
                ));
                albums.len() - 1
            });
            albums[at].0 = albums[at].0.min(rank);
        }

        if let Some(id) = artist_id {
            let rank = u8::from(!haystack.artist.starts_with(first));
            let at = *artist_at.entry(id).or_insert_with(|| {
                artists.push((rank, SpaceArtist { id, name: track.artist.clone() }));
                artists.len() - 1
            });
            artists[at].0 = artists[at].0.min(rank);
        }
    }

    albums.sort_by_key(|entry| entry.0);
    artists.sort_by_key(|entry| entry.0);
    (
        albums.into_iter().map(|(_, album)| album).collect(),
        artists.into_iter().map(|(_, artist)| artist).collect(),
    )
}

/// Each of `ids` the space holds, with its row of `energy`; a track whose
/// energy could not be worked out has none.
fn energies_of(index_of: &HashMap<i64, usize>, energy: &[f32], ids: &[i64]) -> HashMap<i64, f32> {
    ids.iter()
        .filter_map(|&id| Some((id, *energy.get(*index_of.get(&id)?)?)))
        .filter(|(_, energy)| energy.is_finite())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{energies_of, Haystack};
    use std::collections::HashMap;

    #[test]
    fn a_brief_carries_energy_when_the_space_has_it() {
        let index_of: HashMap<i64, usize> = [(10, 0), (20, 1), (30, 2)].into();
        let energy = [0.25, f32::NAN, 0.9];
        let found = energies_of(&index_of, &energy, &[30, 20, 10, 99]);
        assert_eq!(found, HashMap::from([(30, 0.9), (10, 0.25)]), "the unknown and the unmeasured are left out");
    }

    /// A phrase that sounds exactly like its track's excerpt is the track's
    /// own semantic block: the phrases go through what `build-space` did.
    /// Over a built space, `STELLY_DATA_DIR`, the demo corpus's will do.
    #[test]
    #[ignore = "needs a built space"]
    fn a_phrase_like_its_track_is_its_track_s_semantic_block() {
        let data_dir = std::path::PathBuf::from(std::env::var("STELLY_DATA_DIR").expect("STELLY_DATA_DIR"));
        let engine = stelly_core::engine::Engine::load(&data_dir, &data_dir.join("stelly.db")).unwrap();
        let space = &engine.space;
        let block = space.manifest.blocks.iter().find(|b| b.name == "semantic").unwrap();
        let (mean, components) = space.semantic_pca(&data_dir).unwrap();
        let catalog = engine.catalog();
        let clap = catalog.clap.as_ref().expect("CLAP embeddings");
        let d = catalog.clap_dims;
        let mut worst = 0f32;
        for i in 0..catalog.len() {
            let row = stelly_core::phrases::semantic(&clap[i * d..(i + 1) * d], &mean, &components, &block.mean, &block.std);
            let stored = &space.row(i)[block.start..block.end];
            for (a, b) in row.iter().zip(stored) {
                worst = worst.max((a - b).abs());
            }
        }
        assert!(!catalog.is_empty());
        assert!(worst < 1e-3, "off by {worst}");
    }

    impl Haystack {
        fn contains(&self, term: &str) -> bool {
            self.artist.contains(term) || self.title.contains(term) || self.album.contains(term)
        }
    }

    /// The map's "likes" lights a liked track, every track off a liked
    /// album, and nothing by a liked artist alone; "heard" what has played.
    /// Ids the space does not hold are left out. Over a built space,
    /// `STELLY_DATA_DIR`.
    #[test]
    #[ignore = "needs a built space"]
    fn mine_is_likes_through_albums_and_what_has_played() {
        let data_dir = std::path::PathBuf::from(std::env::var("STELLY_DATA_DIR").expect("STELLY_DATA_DIR"));
        let space = super::SpaceService::new(data_dir.clone(), data_dir.join("stelly.db"));
        space.reload().unwrap();
        let catalog = space.loaded().unwrap().engine.catalog();
        let mut rows = catalog.visible();
        let (a, b, c) = (rows.next().unwrap(), rows.next().unwrap(), rows.next().unwrap());
        let (a, b, c) = (catalog.get(a).clone(), catalog.get(b).clone(), catalog.get(c).clone());
        let album: Vec<i64> = catalog
            .visible()
            .map(|i| catalog.get(i))
            .filter(|t| t.album_id == b.album_id)
            .map(|t| t.track_id)
            .collect();
        let history = stelly_core::paths::History {
            heard: [(c.track_id, 3), (-1, 1)].into(),
            liked_tracks: vec![a.track_id, -1],
            liked_albums: vec![b.album_id.clone()],
            liked_artists: vec![c.artist_id],
        };
        let mine = space.mine(&history).unwrap();
        let liked: std::collections::HashSet<i64> = mine.liked.iter().copied().collect();
        assert!(liked.contains(&a.track_id));
        assert!(album.iter().all(|id| liked.contains(id)));
        assert_eq!(liked.len(), mine.liked.len(), "no id twice");
        assert!(!liked.contains(&-1));
        assert_eq!(mine.heard, vec![c.track_id]);
    }

    fn haystack(artist: &str, title: &str, album: &str) -> Haystack {
        Haystack {
            artist: artist.to_lowercase(),
            title: title.to_lowercase(),
            album: album.to_lowercase(),
        }
    }

    /// The filter used to test terms against `format!("{artist} {title} {album}")`.
    /// Testing each field separately is the same predicate only because terms
    /// are split on whitespace and so can never span the joins, if that ever
    /// stops being true, this test is where it shows up.
    #[test]
    fn per_field_matches_the_joined_string() {
        let cases = [
            ("Aphex Twin", "Xtal", "Selected Ambient Works"),
            ("Burial", "Near Dark", "Untrue"),
            ("", "Untitled", ""),
        ];

        for (artist, title, album) in cases {
            let subject = haystack(artist, title, album);
            let joined = format!(
                "{} {} {}",
                artist.to_lowercase(),
                title.to_lowercase(),
                album.to_lowercase()
            );

            for term in ["aph", "xtal", "works", "near", "untrue", "zzz", "twin"] {
                assert_eq!(
                    subject.contains(term),
                    joined.contains(term),
                    "{term:?} against {artist:?}/{title:?}/{album:?}"
                );
            }
        }
    }

    /// The one case where the two differ, and why splitting on whitespace
    /// before matching keeps the difference unreachable.
    #[test]
    fn a_term_spanning_two_fields_cannot_be_produced_by_splitting() {
        let subject = haystack("Aphex Twin", "Xtal", "Ambient");
        // The joined string contains "twin xtal"; no single field does.
        assert!(!subject.contains("twin xtal"));
        assert!("aphex twin xtal ambient".contains("twin xtal"));
        // But a query is split first, so "twin xtal" is never one term.
        let terms: Vec<&str> = "twin xtal".split_whitespace().collect();
        assert_eq!(terms, ["twin", "xtal"]);
        assert!(terms.iter().all(|term| subject.contains(term)));
    }
}
