//! Making a sequence of tracks out of the space.
//!
//! Started from a track's page, the search box or a row's menu, and landed in
//! the queue as a group of its own, after the generated ones already there or
//! else after what is playing, which can be rerolled, saved, moved or stopped
//! from its header there. The group is the session's, so it outlives a
//! reload. Eight modes, because they differ only in how the sequence is
//! chosen:
//!   - **neighbours**: the k most similar tracks.
//!   - **radio**: a greedy walk, pushed away from artists already used.
//!   - **favourites radio**: radio that keeps to the tracks you like and
//!     those of the albums you like, for when you want what you know. From
//!     a track, or from your newest likes.
//!   - **path**: A to B, shortest route or evenly paced.
//!   - **drift**: away from a track, towards a phrase.
//!   - **mood**: whatever sounds like a phrase, no track needed.
//!   - **excursion**: from what you know to somewhere next to it you have
//!     not been, and a look around there. No track needed either.
//!   - **wave**: energy rising and falling, calm at the start and at its
//!     peak at the end, as a sine or a saw. From a track, or from what you
//!     know.
//!
//! And a mix, which is not chosen out of the space but planned by the
//! server's set planner from the tracks analysed for mixing, in an order that
//! mixes, and rendered by it as one stream: it lands as a mix segment, which
//! plays as a DJ set does, see `GroupKind::Mix`.

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use crate::backend::backend;
use super::icons;
use super::player::{drop_group, queue_section, Player};
pub use crate::api::Recipe;
use crate::api::{GenerateRequest, MixPlan, MixSetRequest, Shape, Step, TrackMeta, DEFAULT_REACH};
use crate::catalogue::RemoteTrack;
use crate::session::{Carry, GroupKind, MixSegment};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Neighbours,
    Radio,
    Favourites,
    Artist,
    Path,
    Drift,
    Mood,
    Excursion,
    Wave,
    Mix,
}

/// Minutes a set is planned for, per track asked for: a track in a mix is
/// heard from its best way in to its best way out, a few minutes, and the
/// plan is cut to the count after.
pub(crate) const MIX_MINUTES_PER_TRACK: f64 = 4.0;

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Neighbours => "neighbours",
            Mode::Radio => "radio",
            Mode::Favourites => "favourites",
            Mode::Artist => "artist radio",
            Mode::Path => "path",
            Mode::Drift => "drift",
            Mode::Mood => "mood",
            Mode::Excursion => "excursion",
            Mode::Wave => "wave",
            Mode::Mix => "mix",
        }
    }

    pub(crate) fn icon(self) -> Element {
        match self {
            Mode::Neighbours => icons::neighbours(),
            Mode::Radio => icons::radio(),
            Mode::Favourites => icons::heart(true),
            Mode::Artist => icons::artist(),
            Mode::Path => icons::path(),
            Mode::Drift => icons::drift(),
            Mode::Mood => icons::mood(),
            Mode::Excursion => icons::excursion(),
            Mode::Wave => icons::wave(),
            Mode::Mix => icons::mix(),
        }
    }

    pub(crate) fn blurb(self) -> &'static str {
        match self {
            Mode::Neighbours => "The tracks most alike",
            Mode::Radio => "Keep walking, never repeat",
            Mode::Favourites => "Radio that keeps to what you like",
            Mode::Artist => "Radio through one artist's tracks",
            Mode::Path => "Walk here from the path's start",
            Mode::Drift => "Away, towards a phrase",
            Mode::Mood => "Whatever sounds like a phrase",
            Mode::Excursion => "Somewhere next door you haven't been",
            Mode::Wave => "Starts slow, ends high",
            Mode::Mix => "One continuous DJ mix",
        }
    }

    /// The mode as a section of the queue is headed.
    pub(crate) fn title(self) -> &'static str {
        match self {
            Mode::Neighbours => "Neighbours",
            Mode::Radio => "Radio",
            Mode::Favourites => "Favourites radio",
            Mode::Artist => "Artist radio",
            Mode::Path => "Path",
            Mode::Drift => "Drift",
            Mode::Mood => "Mood",
            Mode::Excursion => "Excursion",
            Mode::Wave => "Wave",
            Mode::Mix => "Mix",
        }
    }

    /// Whether the mode needs the server to embed a phrase.
    pub(crate) fn steered(self) -> bool {
        matches!(self, Mode::Drift | Mode::Mood)
    }
}

/// What is being made, see `Generator::pending`.
#[derive(Clone, PartialEq, Debug)]
pub struct Pending {
    pub mode: Mode,
    /// What it will be, as its card will be headed.
    pub what: String,
    /// What it is doing now.
    pub doing: String,
    /// The cover of the track it starts from, which its card will show.
    pub image: Option<String>,
    /// It could not be made: `doing` says why, and the card stays until it
    /// is dismissed or something else is made, rather than vanishing.
    pub failed: bool,
}

impl Pending {
    /// The card of what could not be made, headed as it was and saying why.
    pub fn failed_with(self, why: String) -> Self {
        Pending { doing: why, failed: true, ..self }
    }

    /// Whether the card stays once the making is over: only a failed one.
    pub fn stays(pending: Option<&Pending>) -> bool {
        pending.is_some_and(|pending| pending.failed)
    }
}

#[derive(Clone, Copy)]
pub struct Generator {
    /// Where results go: the queue, as a group of their own.
    player: Player,
    pub mode: Signal<Mode>,
    /// The tracks the map traces: the last result, or the group whose header
    /// asked for its map.
    pub route: Signal<Vec<i64>>,
    /// A walk is running on the server.
    pub busy: Signal<bool>,
    /// The group `busy` and `status` are about: one being rerolled or saved.
    /// `None` for a new result, whose word goes where it was asked for.
    pub about: Signal<Option<u64>>,
    /// Generated groups made before the weights last moved, so the distances
    /// behind them no longer hold. The rows stay, and their header says they
    /// are out of date, rather than vanishing.
    pub stale: Signal<HashSet<u64>>,
    /// How many tracks to produce, for the modes that take a count.
    pub count: Signal<usize>,
    /// Similarity subtracted per prior use of an artist, in radio mode.
    pub artist_penalty: Signal<f32>,
    pub phrase: Signal<String>,
    pub from: Signal<Option<i64>>,
    pub to: Signal<Option<i64>>,
    /// Path shape: evenly paced interpolation rather than the shortest route.
    pub even: Signal<bool>,
    pub status: Signal<Option<String>>,
    /// Whether `status` reports a failure, to be shown as one.
    pub failed: Signal<bool>,
    /// Whether the server can steer by a phrase: it has the text tower, and
    /// the corpus the audio embeddings to match it against.
    pub tower: Signal<bool>,
    /// The sliders, sent with every request: the server keeps no weights of
    /// its own for a device.
    pub weights: Signal<HashMap<String, f32>>,
    /// The track whose page should show drift's phrase box, asked for from
    /// a row's menu, which has no room to type in.
    pub drift_for: Signal<Option<i64>>,
    /// The track whose page should show the mix's box, where what it should
    /// sound like can be said before it is made.
    pub mix_for: Signal<Option<i64>>,
    /// A new list or mix being made, for the queue to show while it waits:
    /// its mode, what it is, and what is happening now.
    pub pending: Signal<Option<Pending>>,
    /// How many nearer places the next excursion passes over, or calm
    /// openers the next wave: none for a new one, one more each time it is
    /// rerolled.
    pub skip: Signal<u32>,
    /// How a wave's energy moves.
    pub shape: Signal<Shape>,
    /// How a wave measures energy: 0 against the tracks around its start,
    /// 1 against the whole space.
    pub reach: Signal<f32>,
    /// Whose catalogue an artist radio keeps to, their id and name.
    pub artist: Signal<Option<(i64, String)>>,
}

impl Generator {
    pub fn new(player: Player) -> Self {
        Self {
            player,
            // The one mode that works before anything is selected.
            mode: Signal::new(Mode::Mood),
            route: Signal::new(Vec::new()),
            busy: Signal::new(false),
            about: Signal::new(None),
            stale: Signal::new(HashSet::new()),
            count: Signal::new(20),
            // 0.10 measured out as 19.4 distinct artists per 20 tracks
            // against 14.8 unpenalised, for 0.786 similarity against 0.796.
            artist_penalty: Signal::new(0.10),
            phrase: Signal::new(String::new()),
            from: Signal::new(None),
            to: Signal::new(None),
            even: Signal::new(false),
            status: Signal::new(None),
            failed: Signal::new(false),
            tower: Signal::new(false),
            weights: Signal::new(HashMap::new()),
            drift_for: Signal::new(None),
            mix_for: Signal::new(None),
            pending: Signal::new(None),
            skip: Signal::new(0),
            shape: Signal::new(Shape::default()),
            reach: Signal::new(DEFAULT_REACH),
            artist: Signal::new(None),
        }
    }

    /// Whether drift and mood are offerable at all.
    pub(crate) fn can_steer(&self) -> bool {
        *self.tower.read()
    }

    /// Produce a sequence, queued as a new group.
    pub fn run(self, selected: Option<i64>) {
        if *self.mode.peek() == Mode::Mix {
            if let Some(seed) = selected {
                self.mix(seed, None);
            }
            return;
        }
        let mut skip = self.skip;
        skip.set(0);
        self.produce(selected, None);
    }

    /// Produce a sequence, in place of the rows still to come of `replace`
    /// when there is one. Spawned, because the walk is the server's: one
    /// round trip, the phrase embedded on the way for drift and mood.
    fn produce(self, selected: Option<i64>, replace: Option<u64>) {
        let mut generator = self;
        generator.status.set(None);
        generator.failed.set(false);
        generator.about.set(replace);
        generator.busy.set(true);

        let count = *self.count.peek();
        let mode = *self.mode.peek();
        let penalty = *self.artist_penalty.peek();
        let even = *self.even.peek();
        let phrase = self.phrase.peek().clone();
        let (from, to) = (*self.from.peek(), *self.to.peek());
        let skip = *self.skip.peek();
        let (shape, reach) = (*self.shape.peek(), *self.reach.peek());
        let artist = self.artist.peek().clone();

        // Built from the same peeked inputs the walk uses, so the label can
        // never describe a different run than the rows below it.
        let recipe = match mode {
            Mode::Neighbours => selected.map(|seed| Recipe::Neighbours { seed }),
            Mode::Radio => selected.map(|seed| Recipe::Radio { seed }),
            Mode::Favourites => Some(Recipe::Favourites { seed: selected, skip }),
            Mode::Artist => artist.map(|(artist, name)| Recipe::Artist { artist, name, seed: selected, skip }),
            Mode::Path => match (from, to) {
                (Some(a), Some(b)) => Some(Recipe::Path { a, b, even }),
                _ => None,
            },
            Mode::Drift => selected.map(|seed| Recipe::Drift {
                seed,
                phrase: phrase.clone(),
            }),
            Mode::Mood => Some(Recipe::Mood {
                phrase: phrase.clone(),
            }),
            Mode::Excursion => Some(Recipe::Excursion { seed: selected, skip }),
            Mode::Wave => Some(Recipe::Wave { seed: selected, shape, reach, skip }),
            // Not a walk through the space, see `mix`.
            Mode::Mix => None,
        };

        let weights = self.weights.peek().clone();
        if let (Some(recipe), None) = (&recipe, replace) {
            generator.pending.set(Some(Pending {
                mode,
                what: describe(recipe, super::side::label_for),
                doing: "finding its tracks…".into(),
                image: selected.or(from).and_then(super::side::cover_for),
                failed: false,
            }));
            let mut player = self.player;
            player.queue_open.set(true);
        }
        // What the list must go without: everything queued, but for the rows
        // still to come of the group it replaces. The session would drop
        // them anyway, see `Op::Section`; asked here, the server fills the
        // list without them rather than leaving it short.
        let exclude: Vec<i64> = {
            let queue = self.player.queue.peek();
            let index = *self.player.index.peek();
            let replaced: Vec<i64> = replace
                .and_then(|id| self.player.groups.peek().iter().find(|group| group.id == id).map(|group| group.tracks.clone()))
                .unwrap_or_default();
            queue
                .iter()
                .enumerate()
                .filter(|&(row, track)| row <= index || !replaced.contains(&track.id))
                .map(|(_, track)| track.id)
                .collect()
        };

        // Forever, not scoped: `request` is called from the row menu, which
        // closes in the same click, and a scoped task dies with it before it
        // is ever polled, leaving `busy` set and the button on "working…".
        spawn_forever(async move {
            let produced = match recipe.clone() {
                Some(recipe) => {
                    let request = GenerateRequest {
                        recipe,
                        count,
                        penalty,
                        weights,
                        exclude,
                    };
                    match backend().generate(&request).await {
                        Ok(steps) => Some(steps),
                        Err(err) => {
                            generator.status.set(Some(failure(&err)));
                            generator.failed.set(true);
                            None
                        }
                    }
                }
                None => None,
            };

            let Some(produced) = produced else {
                generator.busy.set(false);
                generator.pending.set(None);
                return;
            };
            let produced = dedup_by_recording(produced);
            super::remember(produced.iter().map(|step| &step.track));
            if produced.is_empty() {
                generator.status.set(Some(
                    match mode {
                        Mode::Mood => "nothing found, try other words",
                        Mode::Excursion => "nowhere to go yet: like or play a few tracks first",
                        Mode::Wave if selected.is_none() => "nowhere to start yet: like or play a few tracks first",
                        Mode::Favourites => "too few favourites to play from: like a few more tracks or albums first",
                        Mode::Artist => "too few of their tracks on the map to make a radio of: add more of their albums first",
                        _ => "nothing found, try a different start",
                    }
                    .into(),
                ));
            }
            if let (Some(recipe), false) = (recipe, produced.is_empty()) {
                generator.land(&produced, recipe, replace);
            }
            if let Some(group) = replace {
                generator.stale.write().remove(&group);
            }
            generator.busy.set(false);
            generator.pending.set(None);
        });
    }

    /// Put a result in the queue as a group, see `Op::Section`. Into an empty
    /// queue it is the queue, and plays.
    fn land(self, produced: &[Step], recipe: Recipe, replace: Option<u64>) {
        let mut generator = self;
        let mut player = self.player;
        let tracks: Vec<RemoteTrack> = produced.iter().map(|step| as_remote(&step.track)).collect();
        generator.route.set(tracks.iter().map(|track| track.id).collect());
        queue_section(player, tracks, GroupKind::Generated { recipe }, replace);
        // The group has to be somewhere to look at.
        player.queue_open.set(true);
    }

    /// Make a group again from what made it. The rows still to come are
    /// swapped for the new ones; those already played stay where they are.
    /// An excursion goes one place further instead, a wave opens one track
    /// further, favourites without a track open on another like, and an
    /// artist radio without one on another of their albums: the same one
    /// again is not what asking twice means.
    pub fn reroll(self, group: u64, recipe: &Recipe) {
        match recipe {
            Recipe::Excursion { seed, skip } => self.rerun(&Recipe::Excursion { seed: *seed, skip: skip + 1 }, Some(group)),
            Recipe::Favourites { seed, skip } => self.rerun(&Recipe::Favourites { seed: *seed, skip: skip + 1 }, Some(group)),
            Recipe::Artist { artist, name, seed, skip } => self.rerun(
                &Recipe::Artist { artist: *artist, name: name.clone(), seed: *seed, skip: skip + 1 },
                Some(group),
            ),
            Recipe::Wave { seed, shape, reach, skip } => self.rerun(
                &Recipe::Wave { seed: *seed, shape: *shape, reach: *reach, skip: skip + 1 },
                Some(group),
            ),
            _ => self.rerun(recipe, Some(group)),
        }
    }

    /// More of a segment, carried on from its last track as an endless queue
    /// would, in the mode of the last list or mix up to it, see
    /// `Session::onward`: a list lands right after it and joins it, picking
    /// nothing already queued; a mix is joined onto, or a new one follows
    /// the segment, see `mix_edit::carry_on`.
    pub fn extend(self, group: u64) {
        let mut generator = self;
        let player = self.player;
        let session = player.peek_session();
        let Some(members) = session.groups.iter().find(|g| g.id == group).map(|g| g.tracks.clone()) else {
            return;
        };
        let Some(onward) = session.queue.iter().rposition(|track| members.contains(&track.id)).and_then(|row| session.onward(row)) else {
            return;
        };
        let recipe = match onward.carry {
            Carry::Generate(recipe) => recipe,
            Carry::JoinMix | Carry::NewMix { .. } => {
                super::mix_edit::carry_on(player, generator, group, onward);
                return;
            }
        };
        let queue = session.queue;
        let request = GenerateRequest {
            recipe,
            count: *self.count.peek(),
            penalty: *self.artist_penalty.peek(),
            weights: self.weights.peek().clone(),
            exclude: queue.iter().map(|track| track.id).collect(),
        };
        generator.status.set(None);
        generator.failed.set(false);
        generator.about.set(Some(group));
        generator.busy.set(true);
        spawn_forever(async move {
            match backend().generate(&request).await {
                Ok(steps) => {
                    let steps = dedup_by_recording(steps);
                    super::remember(steps.iter().map(|step| &step.track));
                    if steps.is_empty() {
                        generator.status.set(Some("nothing more found".into()));
                    } else {
                        super::player::extend_group(player, group, steps.iter().map(|step| as_remote(&step.track)).collect());
                    }
                }
                Err(err) => {
                    generator.status.set(Some(failure(&err)));
                    generator.failed.set(true);
                }
            }
            generator.busy.set(false);
        });
    }

    /// Take what is left of a group out of the queue, and forget it. What is
    /// playing keeps playing, even if the group put it there.
    pub fn stop(self, group: u64) {
        let mut generator = self;
        drop_group(self.player, group);
        generator.stale.write().remove(&group);
        if *generator.about.peek() == Some(group) {
            generator.status.set(None);
            generator.failed.set(false);
        }
    }

    /// Run a mode directly, rather than whichever one the panel happens to be
    /// showing. Switches the panel to match, so its inputs describe the rows
    /// that just appeared.
    pub fn request(self, mode: Mode, seed: i64) {
        let mut generator = self;
        generator.mode.set(mode);
        generator.run(Some(seed));
    }

    /// Set one end of a path. Runs once both ends are known, two deliberate
    /// acts, so nothing is produced by accident, but naming the second end
    /// does not then need a third click to be worth anything.
    pub fn set_path_end(self, end: PathEnd, id: i64) {
        let mut generator = self;
        match end {
            PathEnd::A => generator.from.set(Some(id)),
            PathEnd::B => generator.to.set(Some(id)),
        }
        if generator.from.peek().is_some() && generator.to.peek().is_some() {
            generator.mode.set(Mode::Path);
            generator.run(None);
        }
    }

    /// Start a path here, forgetting any end it had: a new start is a new
    /// path, and keeping the old end would walk it at once.
    pub fn start_path(self, id: i64) {
        let mut generator = self;
        generator.to.set(None);
        generator.from.set(Some(id));
    }

    /// Forget a half-built path.
    pub fn cancel_path(self) {
        let mut generator = self;
        generator.from.set(None);
        generator.to.set(None);
    }

    /// Ask for drift's phrase on a track's page, without running it. What
    /// drift still lacks is the phrase, and guessing one would be inventing
    /// the user's intent.
    pub fn aim_drift(self, id: i64) {
        let mut generator = self;
        generator.drift_for.set(Some(id));
    }

    /// Ask for the mix's box on a track's page, where what it should sound
    /// like can be said, or left out.
    pub fn aim_mix(self, id: i64) {
        let mut generator = self;
        generator.mix_for.set(Some(id));
    }

    /// A DJ mix from `seed`, sounding like `like` if that says anything, of
    /// as many tracks as the others are long: planned by the server, which
    /// starts rendering it as one stream at once, and queued as a mix
    /// segment, landing as a generated list does. See `GroupKind::Mix`.
    pub fn mix(self, seed: i64, like: Option<String>) {
        let count = *self.count.peek();
        self.mix_of(seed, like, count);
    }

    /// `mix`, of `count` tracks rather than as many as the others are long:
    /// a saved mix planned again is as long as it was.
    pub fn mix_of(self, seed: i64, like: Option<String>, count: usize) {
        let mut generator = self;
        let like = like.map(|like| like.trim().to_string()).filter(|like| !like.is_empty());
        generator.mode.set(Mode::Mix);
        generator.mix_for.set(None);
        generator.status.set(None);
        generator.failed.set(false);
        generator.about.set(None);
        let what = match &like {
            Some(like) => format!("Mix from {} → “{like}”", super::side::title_for(seed)),
            None => format!("Mix from {}", super::side::title_for(seed)),
        };
        let pending = Pending {
            mode: Mode::Mix,
            what,
            doing: "planning the set…".into(),
            image: super::side::cover_for(seed),
            failed: false,
        };
        let card = pending.clone();
        self.land_mix(pending, make_mix(seed, like, count, generator), move |done| {
            if let Err(message) = done {
                let mut generator = generator;
                generator.pending.set(Some(card.failed_with(message.clone())));
                generator.status.set(Some(message));
                generator.failed.set(true);
            }
        });
    }

    /// Play a saved mix again: its plan rendered, or its render found if the
    /// server still has it, landing as a mix made now does, under `name`.
    /// `then` hears how it went: `None` once it is queued, else why not,
    /// which `is_stale_plan` tells apart when the tracks' analyses have
    /// moved on from the plan.
    pub fn replay(self, name: String, plan: MixPlan, like: Option<String>, then: impl FnOnce(Option<anyhow::Error>) + 'static) {
        let pending = Pending {
            mode: Mode::Mix,
            what: name,
            doing: "starting the render…".into(),
            image: plan.tracks.first().copied().and_then(super::side::cover_for),
            failed: false,
        };
        self.land_mix(pending, render_mix(plan, like, self), move |done| then(done.err()));
    }

    /// Wait for a mix being made, shown as `pending` in the queue meanwhile,
    /// and queue it as a segment of its own when it comes. `done` hears
    /// whether it was, or why not.
    fn land_mix<E: 'static>(
        self,
        pending: Pending,
        made: impl std::future::Future<Output = Result<(Vec<RemoteTrack>, GroupKind), E>> + 'static,
        done: impl FnOnce(Result<(), E>) + 'static,
    ) {
        let mut generator = self;
        let mut player = self.player;
        generator.busy.set(true);
        generator.pending.set(Some(pending));
        player.queue_open.set(true);
        spawn_forever(async move {
            match made.await {
                Ok((tracks, kind)) => {
                    generator.route.set(tracks.iter().map(|track| track.id).collect());
                    queue_section(player, tracks, kind, None);
                    player.queue_open.set(true);
                    done(Ok(()));
                }
                Err(err) => done(Err(err)),
            }
            generator.busy.set(false);
            if !Pending::stays(generator.pending.peek().as_ref()) {
                generator.pending.set(None);
            }
        });
    }

    /// Say what making a list is doing now.
    fn doing(self, doing: &str) {
        let mut pending = self.pending;
        let mut current = pending.write();
        if let Some(current) = current.as_mut() {
            current.doing = doing.to_string();
        }
    }

    /// Drift from a track towards a phrase.
    pub fn drift(self, seed: i64, phrase: &str) {
        let mut generator = self;
        generator.phrase.set(phrase.to_string());
        generator.drift_for.set(None);
        generator.request(Mode::Drift, seed);
    }

    /// Run a recipe again, restoring the inputs that produced it, in place
    /// of `replace`. Re-running "whatever the panel is showing now" would
    /// quietly answer a different question, since the mode and the selection
    /// have both been free to move since the result was made.
    pub fn rerun(self, recipe: &Recipe, replace: Option<u64>) {
        let mut generator = self;
        match recipe {
            Recipe::Neighbours { seed } => {
                generator.mode.set(Mode::Neighbours);
                generator.produce(Some(*seed), replace);
            }
            Recipe::Radio { seed } => {
                generator.mode.set(Mode::Radio);
                generator.produce(Some(*seed), replace);
            }
            Recipe::Favourites { seed, skip } => {
                generator.mode.set(Mode::Favourites);
                generator.skip.set(*skip);
                generator.produce(*seed, replace);
            }
            Recipe::Artist { artist, name, seed, skip } => {
                generator.mode.set(Mode::Artist);
                generator.artist.set(Some((*artist, name.clone())));
                generator.skip.set(*skip);
                generator.produce(*seed, replace);
            }
            // Made by a newer Stelly, in a mode this one cannot make again.
            Recipe::Other | Recipe::Steer { .. } => {
                generator.status.set(Some("made by a newer version of Stelly: update to make it again".into()));
                generator.failed.set(true);
            }
            Recipe::Path { a, b, even } => {
                generator.mode.set(Mode::Path);
                generator.from.set(Some(*a));
                generator.to.set(Some(*b));
                generator.even.set(*even);
                generator.produce(None, replace);
            }
            Recipe::Drift { seed, phrase } => {
                generator.mode.set(Mode::Drift);
                generator.phrase.set(phrase.clone());
                generator.produce(Some(*seed), replace);
            }
            Recipe::Mood { phrase } => {
                generator.mode.set(Mode::Mood);
                generator.phrase.set(phrase.clone());
                generator.produce(None, replace);
            }
            Recipe::Excursion { seed, skip } => {
                generator.mode.set(Mode::Excursion);
                generator.skip.set(*skip);
                generator.produce(*seed, replace);
            }
            Recipe::Wave { seed, shape, reach, skip } => {
                generator.mode.set(Mode::Wave);
                generator.shape.set(*shape);
                generator.reach.set(*reach);
                generator.skip.set(*skip);
                generator.produce(*seed, replace);
            }
        }
    }

    /// An excursion from what you like and have played, with no track to
    /// leave from.
    pub fn explore(self) {
        let mut generator = self;
        generator.mode.set(Mode::Excursion);
        generator.run(None);
    }

    /// A favourites radio with no track to start from: it opens on one of
    /// your newest likes.
    pub fn favourites_radio(self) {
        let mut generator = self;
        generator.mode.set(Mode::Favourites);
        generator.run(None);
    }

    /// An artist radio through `artist`'s tracks on the map, from `seed`, or
    /// without one from a track near the middle of their catalogue.
    pub fn artist_radio(self, artist: i64, name: String, seed: Option<i64>) {
        let mut generator = self;
        generator.artist.set(Some((artist, name)));
        generator.mode.set(Mode::Artist);
        generator.run(seed);
    }

    /// Run mood on a phrase, from a preset or the box.
    pub fn feel(self, phrase: &str) {
        let mut generator = self;
        generator.mode.set(Mode::Mood);
        generator.phrase.set(phrase.to_string());
        generator.run(None);
    }

    /// The weights moved, so the distances that produced the generated groups
    /// in the queue no longer hold. Say so and keep the rows: silently
    /// emptying them would read as the app discarding your work.
    pub fn invalidate(mut self) {
        let generated: Vec<u64> = self
            .player
            .groups
            .peek()
            .iter()
            .filter(|group| matches!(group.kind, GroupKind::Generated { .. }))
            .map(|group| group.id)
            .collect();
        if !generated.is_empty() {
            self.stale.write().extend(generated);
        }
    }
}

/// A failed request in words: a server that did not answer is said plainly,
/// anything else is the server's own message.
pub(crate) fn failure(err: &anyhow::Error) -> String {
    if crate::backend::is_unreachable(err) {
        "Couldn't reach the server. Try again once it's back.".into()
    } else {
        format!("{err:#}")
    }
}

/// Plan a mix, have it rendered, and make its rows and its segment, see
/// `render_mix`.
async fn make_mix(seed: i64, like: Option<String>, count: usize, generator: Generator) -> Result<(Vec<RemoteTrack>, GroupKind), String> {
    let request = MixSetRequest::from(seed, like.clone(), count as f64 * MIX_MINUTES_PER_TRACK);
    let plan = backend().mix_set(&request).await.map_err(|err| mix_failure(seed, &err))?.first(count);
    if plan.tracks.len() < 2 {
        return Err(format!("nothing mixes well enough from {}", super::side::title_for(seed)));
    }
    render_mix(plan, like, generator).await.map_err(|err| mix_failure(seed, &err))
}

/// Whether a planned mix was refused because the tracks' analyses have moved
/// on from it: a track analysed again since names its phrases otherwise, or
/// no longer has an analysis at all. The server says "plan the mix again".
pub(crate) fn is_stale_plan(err: &anyhow::Error) -> bool {
    let message = format!("{err:#}");
    message.contains("plan the mix again") || message.contains("has no mix analysis")
}

/// Have a planned mix rendered, or its render found, and make its rows and
/// its segment: the tracks from the space's rows, in plan order. One the
/// space does not hold still gets a row, under the name it is known by, so
/// the mix's rows stay in its order and its stream plays through.
async fn render_mix(plan: MixPlan, like: Option<String>, generator: Generator) -> anyhow::Result<(Vec<RemoteTrack>, GroupKind)> {
    generator.doing("starting the render…");
    let render = backend().mix_render(&plan).await?;
    generator.doing("fetching its tracks…");
    let tracks = mix_rows(&plan.tracks, &[]).await;
    let from = tracks.first().map(|track| track.title.clone()).unwrap_or_default();
    let kind = GroupKind::Mix(MixSegment {
        from,
        like,
        key: render.key,
        stream: render.stream,
        seconds: render.seconds,
        cues: render.tracks,
        ways: plan.ways,
    });
    Ok((tracks, kind))
}

/// A mix's tracks as rows of the queue, in its order: those of `known` as
/// they are, the rest from the space's rows. One the space does not hold
/// still gets a row, under the name it is known by, so the mix's rows stay
/// in its order and its stream plays through.
pub(crate) async fn mix_rows(ids: &[i64], known: &[RemoteTrack]) -> Vec<RemoteTrack> {
    let wanted: Vec<i64> = ids.iter().copied().filter(|id| !known.iter().any(|track| track.id == *id)).collect();
    let rows = if wanted.is_empty() { Vec::new() } else { backend().space_tracks(wanted).await.unwrap_or_default() };
    super::remember(rows.iter());
    ids.iter()
        .map(|&id| match (known.iter().find(|track| track.id == id), rows.iter().find(|row| row.track_id == id)) {
            (Some(track), _) => track.clone(),
            (None, Some(row)) => as_remote(row),
            (None, None) => RemoteTrack { id, title: super::side::title_for(id), streamable: true, ..Default::default() },
        })
        .collect()
}

/// Why a mix could not be made, in words: the server's own message, except
/// for the track it was to start from having no analysis for mixing, which
/// is said with what to do about it.
pub(crate) fn mix_failure(seed: i64, err: &anyhow::Error) -> String {
    let message = format!("{err:#}");
    let title = super::side::title_for(seed);
    if message.contains(&format!("track {seed} has no mix analysis")) {
        format!("{title} has no mix analysis yet: analyse it under “For mixing” on its page first")
    } else if message.contains("has no tempo") {
        format!("{title} has no steady tempo to set a mix's")
    } else {
        failure(err)
    }
}

/// Which end of a path a track is being named as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PathEnd {
    A,
    B,
}

/// An artist radio's artist, as a heading names them: their name, or a
/// stand-in for a recipe that came without one.
pub(crate) fn artist_name(name: &str) -> &str {
    if name.is_empty() {
        "Artist"
    } else {
        name
    }
}

/// The result's heading. Says what made these rows, because with generation
/// explicit they outlive the selection and the tab that produced them.
pub(crate) fn describe(recipe: &Recipe, label: impl Fn(Option<i64>) -> String) -> String {
    match recipe {
        Recipe::Neighbours { seed } => format!("Neighbours of {}", label(Some(*seed))),
        Recipe::Radio { seed } => format!("Radio from {}", label(Some(*seed))),
        Recipe::Favourites { seed: Some(seed), .. } => format!("Favourites radio from {}", label(Some(*seed))),
        Recipe::Favourites { seed: None, .. } => "Favourites radio from your newest likes".into(),
        Recipe::Artist { name, seed: Some(seed), .. } => format!("{} radio from {}", artist_name(name), label(Some(*seed))),
        Recipe::Artist { name, seed: None, .. } => format!("{} radio", artist_name(name)),
        Recipe::Other => "A list made by a newer version of Stelly".into(),
        Recipe::Steer { seed, .. } => format!("Steered from {}", label(Some(*seed))),
        Recipe::Path { a, b, even } => format!(
            "Path {} → {}{}",
            label(Some(*a)),
            label(Some(*b)),
            if *even { ", evenly paced" } else { "" }
        ),
        Recipe::Drift { seed, phrase } => {
            format!("Drift from {} towards “{phrase}”", label(Some(*seed)))
        }
        Recipe::Mood { phrase } => format!("Sounds like “{phrase}”"),
        Recipe::Excursion { seed: Some(seed), .. } => format!("Excursion from {}", label(Some(*seed))),
        Recipe::Excursion { seed: None, .. } => "Excursion somewhere new".into(),
        Recipe::Wave { seed: Some(seed), shape, .. } => format!("Wave ({}) from {}", shape_label(*shape), label(Some(*seed))),
        Recipe::Wave { seed: None, shape, .. } => format!("Wave ({}) from what you know", shape_label(*shape)),
    }
}

/// A wave's shape in a word.
pub(crate) fn shape_label(shape: Shape) -> &'static str {
    match shape {
        Shape::Sine => "sine",
        Shape::Saw => "saw",
    }
}

/// Keep the first occurrence of each recording, dropping the rest.
///
/// The server's walks already skip other releases of a song they have used
/// (see `stelly_core::recording`), which keeps their counts full. This is the
/// same rule again for a server older than that, where the duplicate is
/// dropped and the list comes out a track short instead.
fn dedup_by_recording(steps: Vec<Step>) -> Vec<Step> {
    crate::recording::first_of_each(steps, |step| &step.track)
}

/// Present a space track to the player, which speaks in Qobuz terms.
pub(crate) fn as_remote(meta: &TrackMeta) -> RemoteTrack {
    meta.as_remote()
}


#[cfg(test)]
mod tests {
    use super::{dedup_by_recording, Mode, Pending};

    fn making() -> Pending {
        Pending { mode: Mode::Mix, what: "Mix from Spitfire".into(), doing: "planning the set…".into(), image: None, failed: false }
    }

    #[test]
    fn a_failed_mix_keeps_its_card_saying_why() {
        let failed = making().failed_with("nothing mixes well enough from Spitfire".into());
        assert!(failed.failed);
        assert_eq!(failed.what, "Mix from Spitfire", "still headed as it was");
        assert_eq!(failed.doing, "nothing mixes well enough from Spitfire");
        assert!(Pending::stays(Some(&failed)), "a failed card stays until dismissed or replaced");
        assert!(!Pending::stays(Some(&making())), "one that landed goes");
        assert!(!Pending::stays(None));
    }
    use crate::api::{Step, TrackMeta};

    fn step(track_id: i64, isrc: Option<&str>) -> Step {
        Step {
            track: TrackMeta {
                track_id,
                title: format!("track {track_id}"),
                artist: "someone".into(),
                album: String::new(),
                genre: String::new(),
                artist_id: 1,
                album_id: String::new(),
                image: None,
                bpm: None,
                seed_distance: 0,
                isrc: isrc.map(str::to_string),
                x: None,
                y: None,
            },
            similarity: None,
        }
    }

    /// Two different track ids, same recording, a single and an album cut,
    /// say. The second is what this filter exists to catch.
    #[test]
    fn drops_a_second_row_with_the_same_isrc() {
        let mut album_cut = step(2, Some("gbaaa0000001"));
        album_cut.track.title = "track 1".into();
        let steps = vec![step(1, Some("GBAAA0000001")), album_cut];
        let kept = dedup_by_recording(steps);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].track.track_id, 1);
    }

    /// No ISRC is not the same as a shared one, two untagged tracks must
    /// not collapse into each other just because both keys are absent.
    #[test]
    fn untagged_tracks_are_never_treated_as_duplicates() {
        let steps = vec![step(1, None), step(2, None)];
        assert_eq!(dedup_by_recording(steps).len(), 2);
    }

    /// A remaster with an ISRC of its own is still the same song.
    #[test]
    fn drops_a_remaster_under_another_isrc() {
        let mut remaster = step(2, Some("GBAAA0000099"));
        remaster.track.title = "track 1 - 2011 Remaster".into();
        let kept = dedup_by_recording(vec![step(1, Some("GBAAA0000001")), remaster]);
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn distinct_recordings_all_survive() {
        let steps = vec![
            step(1, Some("GBAAA0000001")),
            step(2, Some("GBAAA0000002")),
            step(3, None),
        ];
        assert_eq!(dedup_by_recording(steps).len(), 3);
    }

    /// An artist radio is headed by whose it is, and one from a recipe that
    /// came without a name still reads as a heading.
    #[test]
    fn an_artist_radio_is_described_by_its_artist() {
        use super::{describe, Recipe};
        let label = |id: Option<i64>| format!("track {}", id.unwrap_or_default());
        let seedless = Recipe::Artist { artist: 1, name: "Low".into(), seed: None, skip: 0 };
        assert_eq!(describe(&seedless, label), "Low radio");
        let seeded = Recipe::Artist { artist: 1, name: "Low".into(), seed: Some(4), skip: 2 };
        assert_eq!(describe(&seeded, label), "Low radio from track 4");
        let nameless = Recipe::Artist { artist: 1, name: String::new(), seed: None, skip: 0 };
        assert_eq!(describe(&nameless, label), "Artist radio");
    }
}
