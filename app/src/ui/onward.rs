//! How many good ways lead on from a candidate, said on the tiles of the DJ
//! shelf, in the head of the ways chooser and on the rows of the picker.
//!
//! Asked of the server, `/api/mix/onward`, for the candidates shown and no
//! more, at the tempo of the run they would join, in one request, and kept
//! by track and tempo to a tenth of a BPM for the last few hundred, so that
//! moving between gaps asks only for what has not been asked. Nothing is
//! said until the count arrives.

use super::dj_shape::briefs_of;
use crate::api::{MixOnward, MIX_ONWARD_TRACKS};
use crate::backend::backend;
use dioxus::prelude::*;
use std::collections::HashMap;
use std::sync::Mutex;

/// How many counts are kept.
const KEPT: usize = 500;

/// A tempo to a tenth of a BPM, as the counts are kept by.
type Tempo = Option<i64>;

fn tenths(tempo: Option<f64>) -> Tempo {
    tempo.filter(|tempo| tempo.is_finite()).map(|tempo| (tempo * 10.0).round() as i64)
}

/// The counts known, by track and tempo, newest last. A track with no mix
/// analysis is not kept, so that it is asked again once it has one.
#[derive(Default)]
struct Cache(Vec<((i64, Tempo), u32)>);

static CACHE: Mutex<Cache> = Mutex::new(Cache(Vec::new()));

impl Cache {
    /// Those of `ids` not known at `tempo`.
    fn lacking(&self, ids: &[i64], tempo: Tempo) -> Vec<i64> {
        ids.iter().copied().filter(|id| !self.0.iter().any(|(key, _)| *key == (*id, tempo))).collect()
    }

    /// The counts of `ids` known at `tempo`.
    fn known(&self, ids: &[i64], tempo: Tempo) -> HashMap<i64, Option<u32>> {
        self.0.iter().filter(|((id, at), _)| *at == tempo && ids.contains(id)).map(|((id, _), ways)| (*id, Some(*ways))).collect()
    }

    /// Keep what `answers` say at `tempo`, the last `KEPT` of all.
    fn keep(&mut self, tempo: Tempo, answers: &[MixOnward]) {
        for answer in answers {
            let Some(ways) = answer.ways else { continue };
            self.0.retain(|(key, _)| *key != (answer.track_id, tempo));
            self.0.push(((answer.track_id, tempo), ways));
        }
        let over = self.0.len().saturating_sub(KEPT);
        self.0.drain(..over);
    }
}

/// Ask for the counts of `ids` at `tempo` that are not kept, at most
/// `MIX_ONWARD_TRACKS` to a request.
async fn fetch(ids: Vec<i64>, tempo: Option<f64>) {
    let key = tenths(tempo);
    let missing = CACHE.lock().unwrap_or_else(|e| e.into_inner()).lacking(&ids, key);
    for chunk in missing.chunks(MIX_ONWARD_TRACKS) {
        if let Ok(answers) = backend().mix_onward(chunk.to_vec(), tempo).await {
            CACHE.lock().unwrap_or_else(|e| e.into_inner()).keep(key, &answers);
        }
    }
}

/// How many ways lead on from each of `ids` at `tempo`, those known so
/// far: a track not answered for, or without a mix analysis, is not in it.
pub fn use_onward(ids: Vec<i64>, tempo: Option<f64>) -> HashMap<i64, Option<u32>> {
    let asked = ids.clone();
    let done = use_resource(use_reactive!(|asked, tempo| async move { fetch(asked, tempo).await }));
    // Reading it is what draws again once the answer is in.
    let _ = done.read();
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).known(&ids, tenths(tempo))
}

/// Like `use_onward`, at the tempo of the run `anchor` starts, see
/// `dj_ways::tempo_track`, its own when there is none. Asks nothing until
/// that tempo is known.
pub fn use_onward_at(ids: Vec<i64>, anchor: Option<i64>) -> HashMap<i64, Option<u32>> {
    let brief = use_resource(use_reactive!(|anchor| async move {
        match anchor {
            Some(anchor) => briefs_of(vec![anchor]).await.into_iter().find(|brief| brief.track_id == anchor).and_then(|brief| brief.bpm),
            None => None,
        }
    }));
    let waiting = anchor.is_some() && brief.read().is_none();
    let tempo = brief.read().clone().flatten();
    use_onward(if waiting { Vec::new() } else { ids }, tempo)
}

/// What is said of a count: nothing until it is known.
pub fn onward_words(ways: Option<u32>) -> String {
    match ways {
        None => String::new(),
        Some(0) => "dead end".into(),
        Some(1) => "1 way on".into(),
        Some(n) => format!("{n} ways on"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(track_id: i64, ways: Option<u32>) -> MixOnward {
        MixOnward { track_id, ways }
    }

    #[test]
    fn onward_words_say_how_many_ways_lead_on() {
        assert_eq!(onward_words(None), "");
        assert_eq!(onward_words(Some(12)), "12 ways on");
        assert_eq!(onward_words(Some(0)), "dead end");
        assert_eq!(onward_words(Some(1)), "1 way on");
        assert_eq!(onward_words(Some(7)), "7 ways on");
    }

    #[test]
    fn the_onward_cache_asks_only_for_what_it_lacks() {
        let mut cache = Cache::default();
        let at = tenths(Some(120.04));
        assert_eq!(at, tenths(Some(119.96)), "a tenth of a BPM is one tempo");
        assert_ne!(at, tenths(Some(120.2)));
        cache.keep(at, &[said(1, Some(3)), said(2, Some(0)), said(3, None)]);
        assert_eq!(cache.lacking(&[1, 2, 3, 4], at), vec![3, 4], "3 has no analysis yet, so it is asked again");
        assert_eq!(cache.lacking(&[1], tenths(Some(121.0))), vec![1], "another tempo is another answer");
        assert_eq!(cache.lacking(&[1], None), vec![1], "and a track's own tempo another");
        let known = cache.known(&[1, 2, 3], at);
        assert_eq!(known, HashMap::from([(1, Some(3)), (2, Some(0))]));
    }

    #[test]
    fn the_last_few_hundred_counts_are_kept() {
        let mut cache = Cache::default();
        let many: Vec<MixOnward> = (0..KEPT as i64 + 5).map(|id| said(id, Some(1))).collect();
        cache.keep(None, &many);
        assert_eq!(cache.0.len(), KEPT);
        assert_eq!(cache.lacking(&[0, KEPT as i64 + 4], None), vec![0]);
    }
}
