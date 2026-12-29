//! The endless queue: with `Session::endless` on, the server tops the queue
//! up itself, in the mode of the last list generated or mix made, when it is
//! about to run dry, see `Session::onward`.
//!
//! Here rather than in an app because the session is the server's: it
//! plays on while every app is shut and a phone asleep, and only the server
//! is sure to be there when the last tracks start. One keeper per session,
//! started when a device turns it on, ending when one turns it off.
//!
//! A mix goes on mixing. When it ends the queue, a set is planned on from
//! its last track and joined onto its plan, rendered as a new stream, and
//! put in place of what is left of it, the same segment: the player plays on
//! in the old stream, which sounds the same as the new one up to where the
//! old last track starts mixing out into the first new one, and hands over
//! to the new one before then, as it does for an edit. A mix followed by
//! something else cannot be joined onto, its last track having played by
//! the time the queue reaches the end, so a new mix starts after the queue's
//! last track instead, planned on from it.
//!
//! While a started set's curve leads, see `Session::curve_energy`, a list
//! generated to carry the queue on, a mix's when it cannot be planned on
//! among them, holds the energy the curve asks for where the new tracks
//! will play; a lit steer leads instead. A mix still goes on mixing first.

use crate::playback::Playback;
use std::sync::Arc;
use crate::routes::{generate_for, on_space, plan_set, render_plan, with_lengths};
use crate::AppState;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::future::Future;
use stelly_core::api::{GenerateRequest, MixPlan, MixRender, MixSetRequest, Recipe};
use stelly_core::catalogue::RemoteTrack;
use stelly_core::mix_edit::{extended, first_change, started_after};
use stelly_core::session::{Carry, GroupKind, Kind, MixSegment, Onward, Part, Session, Steer};

/// How many tracks each new segment holds, as many as the app asks for by
/// default.
const SEGMENT: usize = 20;

/// And of a dig: chosen by what was heard by then, and gone through fast.
const DIG: usize = 8;

/// The artist penalty, the app's default: radio's, for every mode.
const PENALTY: f32 = 0.10;

/// Minutes of set asked for per track, as the app's mix mode asks.
const MIX_MINUTES_PER_TRACK: f64 = 4.0;

/// A mix carried on asks for a few tracks more than it takes, since it is
/// cut before anything it would repeat.
const SPARE: usize = 3;

/// What the keeper needs from the rest of the server, which its tests stand
/// in for.
pub(crate) trait Hands: Sync {
    /// A list's tracks, none when there is nothing to generate, and the
    /// parts of them to hear where they were asked for.
    fn generate(&self, request: GenerateRequest) -> impl Future<Output = (Vec<RemoteTrack>, Vec<Part>)> + Send;
    /// A set planned, as `/api/mix/set` plans it.
    fn plan(&self, request: MixSetRequest) -> impl Future<Output = Result<MixPlan, String>> + Send;
    /// A plan's render started, or found, told the listener is at second
    /// `at` of it when they already are.
    fn render(&self, plan: MixPlan, at: Option<f64>) -> impl Future<Output = Result<MixRender, String>> + Send;
    /// Rows for the tracks the space holds of these.
    fn rows(&self, ids: Vec<i64>) -> impl Future<Output = Vec<RemoteTrack>> + Send;
    /// Unix seconds now, the clock a set's curve is read by.
    fn now(&self) -> i64 {
        crate::likes::now()
    }
}

/// The server's own hands, for one listener.
struct Server {
    state: AppState,
    playback: Arc<Playback>,
}

/// One type as another that has the same fields, by their JSON: core's mix
/// types are stelly-mix's, as the app sends and reads them.
pub(crate) fn recast<A: Serialize, B: DeserializeOwned>(value: &A) -> Result<B, String> {
    serde_json::to_value(value).and_then(serde_json::from_value).map_err(|err| err.to_string())
}

impl Hands for Server {
    async fn generate(&self, request: GenerateRequest) -> (Vec<RemoteTrack>, Vec<Part>) {
        let (state, user_id) = (&self.state, self.playback.acts_for());
        let request = GenerateRequest { weights: state.hub.tuning(user_id).await.unwrap_or_default(), ..request };
        match generate_for(state, user_id, request).await {
            Ok(steps) => (with_lengths(state, &self.playback, steps.iter().map(|step| step.track.as_remote()).collect()).await, steps.into_iter().filter_map(|step| step.part).collect()),
            Err(err) => {
                eprintln!("endless: generating for user {user_id} failed: {}", err.message());
                Default::default()
            }
        }
    }

    async fn plan(&self, request: MixSetRequest) -> Result<MixPlan, String> {
        let planned = plan_set(&self.state, self.playback.acts_for(), recast(&request)?).await.map_err(|err| err.message().to_string())?;
        recast(&planned)
    }

    async fn render(&self, plan: MixPlan, at: Option<f64>) -> Result<MixRender, String> {
        render_plan(&self.state, recast(&plan)?, at).await.map_err(|err| err.message().to_string())
    }

    async fn rows(&self, ids: Vec<i64>) -> Vec<RemoteTrack> {
        match on_space(&self.state, move |space| space.tracks(&ids)).await {
            Ok(found) => with_lengths(&self.state, &self.playback, found.iter().map(|track| track.as_remote()).collect()).await,
            Err(_) => Vec::new(),
        }
    }
}

/// Keep `playback`'s queue going for as long as it is endless, unless a
/// keeper already does.
pub fn keep(state: AppState, playback: Arc<Playback>) {
    if !playback.claim_keeper() {
        return;
    }
    tokio::spawn(async move {
        run(&playback, &Server { state, playback: playback.clone() }).await;
        playback.release_keeper();
    });
}

/// The keeper's loop: every time the session changes, top it up if it wants
/// more, until it is no longer endless.
async fn run(playback: &Playback, hands: &impl Hands) {
    let mut changes = playback.subscribe();
    // Where carrying on last gave nothing, so it is not asked again until the
    // queue or the track playing moves on: a space not built yet, a phrase
    // with nothing like it, a mix edited while it was being carried on.
    let mut gave_nothing: Option<(u64, usize)> = None;
    loop {
        let session = playback.snapshot();
        if !session.endless {
            return;
        }
        let at = (session.queue_version, session.index);
        if let Some(onward) = session.wants_more().filter(|_| gave_nothing != Some(at)) {
            if !carry_on(playback, hands, &session, onward).await {
                gave_nothing = Some(at);
            }
            // Looked at again at once: the new segment, or turned off.
            continue;
        }
        if changes.changed().await.is_err() {
            return;
        }
    }
}

/// Carry the queue on as `onward` says. Whether anything landed. A mix that
/// cannot be planned on, its last track never analysed for mixing, say, or
/// whose render is refused, goes on as radio rather than run dry.
async fn carry_on(playback: &Playback, hands: &impl Hands, session: &Session, onward: Onward) -> bool {
    let mixed = match &onward.carry {
        Carry::Generate(_) => None,
        Carry::JoinMix => Some(join_mix(playback, hands, session, &onward).await),
        Carry::NewMix { like } => Some(new_mix(playback, hands, session, onward.from, like.clone()).await),
    };
    match mixed {
        Some(Ok(landed)) => return landed,
        Some(Err(why)) => eprintln!("endless: carrying a mix on from track {} failed, radio instead: {why}", onward.from),
        None => {}
    }
    let (from, carry) = (onward.from, onward.carry.clone());
    // The set's curve where the queue now ends, which is where the new
    // tracks start.
    let ends_in = session.row_starts(session.position).last().copied().unwrap_or(0.0);
    let curve = session.curve_energy(hands.now(), ends_in);
    let recipe = match (session.steer, curve, onward.carry) {
        // Steered, what is generated goes on the same way, from the last track.
        (Some(steer), _, _) => Recipe::Steer { seed: onward.from, steer, from_energy: None },
        // A set's curve, held at the energy it asks for.
        (None, Some(energy), _) => Recipe::Steer { seed: onward.from, steer: Steer::Hold, from_energy: Some(energy) },
        (None, None, Carry::Generate(recipe)) => recipe,
        (None, None, _) => Recipe::Radio { seed: onward.from },
    };
    // More of a dig is heard by its parts too.
    let best = session.what.as_ref().is_some_and(|what| what.kind == Kind::Dig);
    let (tracks, parts) = hands
        .generate(GenerateRequest {
            recipe: recipe.clone(),
            count: if best { DIG } else { SEGMENT },
            best,
            penalty: PENALTY,
            weights: Default::default(),
            exclude: session.queue.iter().map(|track| track.id).collect(),
        })
        .await;
    // Tuned, or the queue changed, while these were picked: they are not
    // what it wants next any more, and it is looked at again.
    let queue = playback.snapshot();
    let still = queue.queue.len().checked_sub(1).and_then(|last| queue.onward(last)).is_some_and(|now| now.from == from && now.carry == carry);
    still && !tracks.is_empty() && playback.carry(tracks, GroupKind::Generated { recipe }, parts)
}

/// A set from `from` like `like`, of about as many tracks as a segment.
async fn planned(hands: &impl Hands, from: i64, like: Option<String>) -> Result<MixPlan, String> {
    let minutes = (SEGMENT + SPARE) as f64 * MIX_MINUTES_PER_TRACK;
    let rest = hands.plan(MixSetRequest::from(from, like, minutes)).await?;
    if rest.tracks.first() != Some(&from) {
        return Err(format!("the set does not start from track {from}"));
    }
    Ok(rest)
}

/// A mix's tracks as rows of the queue, in its order: those the queue holds
/// as they are, the rest from the space's rows. One the space does not hold
/// still gets a row, so the mix's rows stay in its order and its stream
/// plays through.
async fn rows(hands: &impl Hands, ids: &[i64], known: &[RemoteTrack]) -> Vec<RemoteTrack> {
    let wanted: Vec<i64> = ids.iter().copied().filter(|id| !known.iter().any(|track| track.id == *id)).collect();
    let found = if wanted.is_empty() { Vec::new() } else { hands.rows(wanted).await };
    ids.iter()
        .map(|&id| {
            known.iter().chain(&found).find(|track| track.id == id).cloned().unwrap_or_else(|| RemoteTrack {
                id,
                title: format!("Track {id}"),
                streamable: true,
                ..Default::default()
            })
        })
        .collect()
}

/// More of the mix that ends the queue, joined onto it, see the module's
/// comment. Whether it landed: it does not when the mix was edited
/// meanwhile, or the stream got to its last track's way out first.
async fn join_mix(playback: &Playback, hands: &impl Hands, session: &Session, onward: &Onward) -> Result<bool, String> {
    let group = onward.navigation.ok_or("no mix to join onto")?;
    let old = session
        .groups
        .iter()
        .find_map(|candidate| match &candidate.kind {
            GroupKind::Mix(mix) if candidate.id == group => Some(mix.clone()),
            _ => None,
        })
        .ok_or("no mix to join onto")?;
    let rest = planned(hands, onward.from, old.like.clone()).await?;
    let plan = extended(old.plan(), rest, &session.not_to_mix(), SEGMENT).ok_or("nothing new mixes on from its last track")?;
    let changed = first_change(&old.plan(), &plan).ok_or("the mix came out as it was")?;
    let render = hands.render(plan.clone(), session.stream_at(group)).await?;
    let tracks = rows(hands, &plan.tracks, &session.queue).await;
    let mix = MixSegment {
        from: old.from.clone(),
        like: old.like.clone(),
        key: render.key,
        stream: render.stream,
        seconds: render.seconds,
        cues: render.tracks,
        ways: plan.ways,
    };
    Ok(playback.rejoin(group, &old.key, changed, tracks, mix))
}

/// A new mix after the queue's last track, `from`, planned on from it and
/// starting with the track after it. Whether it landed.
async fn new_mix(playback: &Playback, hands: &impl Hands, session: &Session, from: i64, like: Option<String>) -> Result<bool, String> {
    let rest = planned(hands, from, like.clone()).await?;
    let plan = started_after(rest, &session.not_to_mix(), SEGMENT).ok_or("nothing new mixes on from the last track")?;
    let render = hands.render(plan.clone(), None).await?;
    let tracks = rows(hands, &plan.tracks, &session.queue).await;
    let mix = MixSegment {
        from: tracks.first().map(|track| track.title.clone()).unwrap_or_default(),
        like,
        key: render.key,
        stream: render.stream,
        seconds: render.seconds,
        cues: render.tracks,
        ways: plan.ways,
    };
    Ok(playback.carry(tracks, GroupKind::Mix(mix), Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use stelly_core::api::{MixCue, MixWay};
    use stelly_core::session::{Command, Op, Steer};

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, title: format!("t{id}"), artist: "a".into(), ..Default::default() }
    }

    fn device() -> stelly_core::api::Device {
        stelly_core::api::Device {
            id: 1,
            name: "phone".into(),
            scope: stelly_core::api::Scope::Play,
            created_at: String::new(),
            last_seen: None,
            user_id: 1,
            user: String::new(),
        }
    }

    fn send(playback: &Playback, op: Op) {
        let queue_version = playback.snapshot().queue_version;
        playback.command(&device(), Command { op, queue_version, stamp: None }).unwrap();
    }

    fn plan(ids: &[i64]) -> MixPlan {
        let ways = ids.iter().skip(1).map(|&to| MixWay { to, score: 0.5, ..MixWay::default() }).collect();
        MixPlan { tracks: ids.to_vec(), ways, ..MixPlan::default() }
    }

    /// A render of `plan`, each track 200 seconds in, mixing out over the
    /// last 30 of them.
    fn rendered(plan: &MixPlan) -> MixRender {
        let n = plan.tracks.len();
        let tracks = plan
            .tracks
            .iter()
            .enumerate()
            .map(|(k, &track_id)| {
                let start = k as f64 * 200.0;
                let transition = (k + 1 < n).then_some((start + 170.0, start + 200.0));
                MixCue {
                    own: None,
                    track_id,
                    enters: (start - 30.0).max(0.0),
                    leaves: transition.map_or(n as f64 * 200.0, |(_, end)| end),
                    transition,
                    swap: transition.map(|(a, b)| (a + b) / 2.0),
                }
            })
            .collect();
        let key = format!("{:?}", plan.tracks);
        MixRender {
            stream: format!("/stream/{key}"),
            key,
            seconds: n as f64 * 200.0,
            rendered: 0.0,
            done: false,
            failed: None,
            tracks,
        }
    }

    fn mix_of(ids: &[i64]) -> MixSegment {
        let plan = plan(ids);
        let render = rendered(&plan);
        MixSegment {
            from: format!("t{}", ids[0]),
            like: Some("dusk".into()),
            key: render.key,
            stream: render.stream,
            seconds: render.seconds,
            cues: render.tracks,
            ways: plan.ways,
        }
    }

    /// The server's hands, as the tests have them: each generated list five
    /// new tracks, a set from a track what `sets` says, and a render laid
    /// out by `rendered`.
    #[derive(Default)]
    struct Fake {
        /// The clock, when the test sets it.
        now: Option<i64>,
        empty: bool,
        sets: HashMap<i64, Vec<i64>>,
        generated: Mutex<Vec<GenerateRequest>>,
        planned: Mutex<Vec<MixSetRequest>>,
        renders: Mutex<Vec<(MixPlan, Option<f64>)>>,
    }

    impl Hands for Fake {
        async fn generate(&self, request: GenerateRequest) -> (Vec<RemoteTrack>, Vec<Part>) {
            let mut generated = self.generated.lock().unwrap();
            let best = request.best;
            generated.push(request);
            if self.empty {
                return Default::default();
            }
            let next = 100 + generated.len() as i64 * 10;
            let part = |track| Part { track, from: 60.0, until: 90.0, why: String::new() };
            ((next..next + 5).map(track).collect(), if best { (next..next + 5).map(part).collect() } else { Vec::new() })
        }

        async fn plan(&self, request: MixSetRequest) -> Result<MixPlan, String> {
            let first = request.first.unwrap_or_default();
            self.planned.lock().unwrap().push(request);
            self.sets.get(&first).map(|ids| plan(ids)).ok_or_else(|| format!("track {first} has no mix analysis"))
        }

        async fn render(&self, plan: MixPlan, at: Option<f64>) -> Result<MixRender, String> {
            let render = rendered(&plan);
            self.renders.lock().unwrap().push((plan, at));
            Ok(render)
        }

        async fn rows(&self, ids: Vec<i64>) -> Vec<RemoteTrack> {
            ids.into_iter().map(track).collect()
        }

        fn now(&self) -> i64 {
            self.now.unwrap_or_else(crate::likes::now)
        }
    }

    /// Turn the queue endless and keep it with `fake`, for long enough to
    /// carry it on.
    async fn kept(playback: &Arc<Playback>, fake: &Arc<Fake>) -> tokio::task::JoinHandle<()> {
        send(playback, Op::Endless { on: true });
        let keeper = {
            let (playback, fake) = (playback.clone(), fake.clone());
            tokio::spawn(async move { run(&playback, &*fake).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        keeper
    }

    async fn stop(playback: &Playback, keeper: tokio::task::JoinHandle<()>) {
        send(playback, Op::Endless { on: false });
        tokio::time::timeout(Duration::from_secs(1), keeper).await.expect("it stops").unwrap();
    }

    fn ids(playback: &Playback) -> Vec<i64> {
        playback.snapshot().queue.iter().map(|track| track.id).collect()
    }

    /// A queue of `n` tracks, the last two a radio, playing the first.
    fn queued(n: i64) -> Arc<Playback> {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: (1..=n - 2).map(track).collect(), index: 0, group: None, what: None, on: false });
        send(&playback, Op::Append {
            tracks: vec![track(n - 1), track(n)],
            group: Some(GroupKind::Generated { recipe: Recipe::Radio { seed: 1 } }),
        });
        playback
    }

    #[tokio::test]
    async fn an_endless_queue_on_steer_asks_for_a_steered_list() {
        let playback = queued(4);
        send(&playback, Op::Steer { steer: Some(Steer::More) });
        let fake = Arc::new(Fake::default());
        let keeper = kept(&playback, &fake).await;
        let asked = fake.generated.lock().unwrap().clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].recipe, Recipe::Steer { seed: 4, steer: Steer::More, from_energy: None });
        assert_eq!(playback.snapshot().queue.len(), 9);
        stop(&playback, keeper).await;
    }

    #[tokio::test]
    async fn without_steer_it_carries_on_as_before() {
        let playback = queued(4);
        send(&playback, Op::Steer { steer: Some(Steer::More) });
        send(&playback, Op::Steer { steer: None });
        let fake = Arc::new(Fake::default());
        let keeper = kept(&playback, &fake).await;
        let asked = fake.generated.lock().unwrap().clone();
        assert_eq!(asked[0].recipe, Recipe::Radio { seed: 4 });
        stop(&playback, keeper).await;
    }

    #[tokio::test]
    async fn a_dig_goes_on_with_its_source_and_by_parts() {
        let playback = Playback::new();
        let recipe = Recipe::Source { source: stelly_core::api::Source::New, name: String::new() };
        send(&playback, Op::Dig { tracks: (1..4).map(track).collect(), parts: vec![], name: "New to you".into(), recipe: recipe.clone() });
        let fake = Arc::new(Fake::default());
        let keeper = kept(&playback, &fake).await;
        let asked = fake.generated.lock().unwrap().clone();
        assert_eq!((&asked[0].recipe, asked[0].best, asked[0].count), (&recipe, true, DIG));
        let session = playback.snapshot();
        assert_eq!(session.part_at(3).map(|part| part.from), Some(60.0));
        stop(&playback, keeper).await;
    }

    #[tokio::test]
    async fn near_the_end_it_carries_the_last_segment_on() {
        let playback = queued(4);
        let fake = Arc::new(Fake::default());
        let keeper = kept(&playback, &fake).await;
        let session = playback.snapshot();
        assert_eq!(session.queue.len(), 9, "one segment of five more");
        let asked = fake.generated.lock().unwrap().clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].recipe, Recipe::Radio { seed: 4 });
        assert_eq!(asked[0].exclude, vec![1, 2, 3, 4]);
        assert!(session.group_of(110).unwrap().continued);

        // Playing on into the new segment asks for the next one.
        send(&playback, Op::Jump { index: 5 });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(playback.snapshot().queue.len(), 14);
        stop(&playback, keeper).await;
    }

    /// Generating that gives nothing is not asked again and again: only
    /// once the queue or the track playing has moved.
    #[tokio::test]
    async fn nothing_generated_is_not_asked_again_until_something_moves() {
        let playback = queued(4);
        let fake = Arc::new(Fake { empty: true, ..Fake::default() });
        let _keeper = kept(&playback, &fake).await;
        send(&playback, Op::Pause);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(fake.generated.lock().unwrap().len(), 1, "a pause moves nothing");
        send(&playback, Op::Jump { index: 1 });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(fake.generated.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn neighbours_go_on_as_the_last_tracks_neighbours_past_an_album() {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: vec![track(1), track(2)], index: 0, group: None, what: None, on: false });
        send(&playback, Op::Append {
            tracks: vec![track(3), track(4)],
            group: Some(GroupKind::Generated { recipe: Recipe::Neighbours { seed: 1 } }),
        });
        let album = GroupKind::Album { album_id: "a".into(), title: "a".into(), artist: "a".into(), image: None };
        send(&playback, Op::Append { tracks: vec![track(5)], group: Some(album) });
        send(&playback, Op::Jump { index: 1 });
        let fake = Arc::new(Fake::default());
        let keeper = kept(&playback, &fake).await;
        let asked = fake.generated.lock().unwrap().clone();
        assert_eq!(asked[0].recipe, Recipe::Neighbours { seed: 5 });
        assert_eq!(asked[0].exclude, vec![1, 2, 3, 4, 5], "nothing queued comes again");
        let session = playback.snapshot();
        assert_eq!(session.group_of(110).unwrap().kind, GroupKind::Generated { recipe: Recipe::Neighbours { seed: 5 } });
        stop(&playback, keeper).await;
    }

    #[tokio::test]
    async fn a_mix_ending_the_queue_is_joined_onto_as_the_same_segment() {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: vec![track(1)], index: 0, group: None, what: None, on: false });
        send(&playback, Op::Append { tracks: [11, 12, 13, 14].map(track).to_vec(), group: Some(GroupKind::Mix(mix_of(&[11, 12, 13, 14]))) });
        // Playing the mix's second track: four left, within a mix's five.
        send(&playback, Op::Jump { index: 2 });
        let group = playback.snapshot().group_of(11).unwrap().id;
        // The set comes back round to 12, the mix's own, and is cut there.
        let fake = Arc::new(Fake { sets: [(14, vec![14, 15, 16, 17, 18, 19, 12, 30])].into(), ..Fake::default() });
        let keeper = kept(&playback, &fake).await;

        assert_eq!(ids(&playback), vec![1, 11, 12, 13, 14, 15, 16, 17, 18, 19]);
        let session = playback.snapshot();
        let joined = session.groups.iter().find(|candidate| candidate.id == group).expect("the same segment");
        let GroupKind::Mix(mix) = &joined.kind else { panic!("still a mix") };
        assert_eq!(mix.tracks(), vec![11, 12, 13, 14, 15, 16, 17, 18, 19]);
        assert_eq!(mix.ways.iter().map(|way| way.to).collect::<Vec<_>>(), vec![12, 13, 14, 15, 16, 17, 18, 19], "14 mixes into 15");
        assert_eq!(mix.like.as_deref(), Some("dusk"));
        assert_eq!(session.group_of(15).unwrap().id, group);

        let planned = fake.planned.lock().unwrap().clone();
        assert_eq!((planned[0].first, planned[0].like.as_deref()), (Some(14), Some("dusk")));
        let renders = fake.renders.lock().unwrap().clone();
        assert_eq!(renders.len(), 1);
        let at = renders[0].1.expect("the listener is in the mix");
        assert!((at - 185.0).abs() < 1.0, "told the listener is at the start of 12's part, the swap into it: {at}");
        assert!(fake.generated.lock().unwrap().is_empty());
        stop(&playback, keeper).await;
    }

    #[tokio::test]
    async fn an_album_after_a_mix_is_followed_by_a_new_mix() {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: vec![track(1)], index: 0, group: None, what: None, on: false });
        send(&playback, Op::Append { tracks: [11, 12].map(track).to_vec(), group: Some(GroupKind::Mix(mix_of(&[11, 12]))) });
        let album = GroupKind::Album { album_id: "a".into(), title: "a".into(), artist: "a".into(), image: None };
        send(&playback, Op::Append { tracks: vec![track(20), track(21)], group: Some(album) });
        send(&playback, Op::Jump { index: 1 });
        let mix = playback.snapshot().group_of(11).unwrap().id;
        // From 21: 20 is the album's, still to come, and the new mix takes
        // it; 12 is the other mix's, and the set is cut before it.
        let fake = Arc::new(Fake { sets: [(21, vec![21, 22, 20, 23, 25, 26, 12, 24])].into(), ..Fake::default() });
        let keeper = kept(&playback, &fake).await;

        assert_eq!(ids(&playback), vec![1, 11, 12, 21, 22, 20, 23, 25, 26]);
        let session = playback.snapshot();
        let new = session.group_of(22).unwrap();
        assert_ne!(new.id, mix);
        assert!(new.continued);
        let GroupKind::Mix(segment) = &new.kind else { panic!("a mix") };
        assert_eq!(segment.tracks(), vec![22, 20, 23, 25, 26]);
        assert_eq!(segment.like.as_deref(), Some("dusk"));
        assert_eq!(session.group_of(20).unwrap().id, new.id);
        assert_eq!(fake.renders.lock().unwrap()[0].1, None);
        stop(&playback, keeper).await;
    }

    #[tokio::test]
    async fn a_mix_that_cannot_be_planned_on_goes_on_as_radio() {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: vec![track(1)], index: 0, group: None, what: None, on: false });
        send(&playback, Op::Append { tracks: [11, 12].map(track).to_vec(), group: Some(GroupKind::Mix(mix_of(&[11, 12]))) });
        let fake = Arc::new(Fake::default());
        let keeper = kept(&playback, &fake).await;
        assert_eq!(fake.planned.lock().unwrap().len(), 1);
        assert_eq!(fake.generated.lock().unwrap()[0].recipe, Recipe::Radio { seed: 12 });
        assert_eq!(playback.snapshot().queue.len(), 8);
        stop(&playback, keeper).await;
    }

    /// 23:00 on 2026-12-14, UTC: the start of the slot `started` plays in.
    const SLOT_START: i64 = 20_801 * 86_400 + 23 * 3600;

    /// A set of tracks 1 and 2, five minutes each, then a mix of 11 into 12,
    /// started 23:00 to 02:00 on a curve that builds all night, and paused
    /// at its first track; `slot` false for one with no slot.
    fn started(slot: bool) -> Arc<Playback> {
        use stelly_core::session::{Playing, SetPiece};
        use stelly_core::sets::{Curve, Shape, Slot};
        let timed = |id: i64| RemoteTrack { duration: Some(300), ..track(id) };
        let playback = Playback::new();
        let playing = Playing {
            id: 3,
            name: "Friday".into(),
            slot: slot.then(|| Slot { date: Some("2026-12-14".into()), start: 23 * 60, end: 2 * 60, utc_offset: 0 }),
            curve: Some(Curve::preset(Shape::BuildAllNight)),
            ..Playing::default()
        };
        let pieces = vec![
            SetPiece { tracks: vec![timed(1)], kind: None },
            SetPiece { tracks: vec![timed(2)], kind: None },
            SetPiece { tracks: vec![timed(11), timed(12)], kind: Some(GroupKind::Mix(mix_of(&[11, 12]))) },
        ];
        send(&playback, Op::StartSet { playing, pieces, at: 0, locked: vec![1, 2, 11, 12] });
        send(&playback, Op::Pause);
        playback
    }

    #[tokio::test]
    async fn endless_follows_the_sets_curve_unless_a_steer_is_lit() {
        use stelly_core::sets::{Curve, Shape};
        let curve = Curve::preset(Shape::BuildAllNight);
        // The queue ends 300 + 300 + 400 seconds on: 1000 seconds before
        // 00:30, half way through the slot.
        let now = SLOT_START + 5400 - 1000;
        // The set ends in a mix: it goes on mixing, joined onto.
        let playback = started(true);
        let fake = Arc::new(Fake { now: Some(now), sets: [(12, vec![12, 13, 14])].into(), ..Fake::default() });
        let keeper = kept(&playback, &fake).await;
        assert_eq!(fake.planned.lock().unwrap()[0].first, Some(12));
        let session = playback.snapshot();
        assert!(matches!(session.group_of(13).unwrap().kind, GroupKind::Mix(_)), "a mix, not a plain list");
        assert_eq!(session.group_of(13).unwrap().id, session.group_of(11).unwrap().id);
        stop(&playback, keeper).await;

        // A mix that cannot be planned on goes on as a list held on the
        // curve.
        let playback = started(true);
        let fake = Arc::new(Fake { now: Some(now), ..Fake::default() });
        let keeper = kept(&playback, &fake).await;
        let asked = fake.generated.lock().unwrap().clone();
        assert_eq!(asked[0].recipe, Recipe::Steer { seed: 12, steer: Steer::Hold, from_energy: Some(curve.at(0.5)) });
        stop(&playback, keeper).await;

        // A lit steer leads instead.
        let playback = started(true);
        send(&playback, Op::Steer { steer: Some(Steer::More) });
        let fake = Arc::new(Fake { now: Some(now), ..Fake::default() });
        let keeper = kept(&playback, &fake).await;
        assert_eq!(fake.generated.lock().unwrap()[0].recipe, Recipe::Steer { seed: 12, steer: Steer::More, from_energy: None });
        stop(&playback, keeper).await;

        // A set with no slot has no curve to follow: the mix carries on.
        let playback = started(false);
        let fake = Arc::new(Fake { now: Some(now), sets: [(12, vec![12, 13, 14])].into(), ..Fake::default() });
        let keeper = kept(&playback, &fake).await;
        assert_eq!(fake.planned.lock().unwrap()[0].first, Some(12));
        assert!(fake.generated.lock().unwrap().iter().all(|asked| !matches!(asked.recipe, Recipe::Steer { .. })));
        stop(&playback, keeper).await;
    }

    #[test]
    fn one_keeper_per_session() {
        let playback = Playback::new();
        assert!(playback.claim_keeper());
        assert!(!playback.claim_keeper());
        playback.release_keeper();
        assert!(playback.claim_keeper());
    }
}
