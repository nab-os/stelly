//! The tracks' briefs, their tempo, key and energy, as `/api/mix/briefs`
//! says, kept once asked for so the views that show them do not ask again.

use crate::api::MixBrief;
use crate::backend::backend;
use std::sync::Mutex;

/// How many tracks' briefs are kept.
const KEPT: usize = 200;

/// The last few hundred briefs asked for, newest last. A track whose tempo
/// or energy is not known is not kept, so that it is asked again once it
/// has been analysed, or the space built.
static BRIEFS: Mutex<Vec<MixBrief>> = Mutex::new(Vec::new());

/// The briefs of `ids`, those not kept asked for at once.
pub(super) async fn briefs_of(ids: Vec<i64>) -> Vec<MixBrief> {
    let mut found: Vec<MixBrief> = {
        let kept = BRIEFS.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter().filter(|brief| ids.contains(&brief.track_id)).cloned().collect()
    };
    let missing: Vec<i64> = ids.into_iter().filter(|id| !found.iter().any(|brief| brief.track_id == *id)).collect();
    if missing.is_empty() {
        return found;
    }
    let asked = backend().mix_briefs(missing).await.unwrap_or_default();
    keep(&mut BRIEFS.lock().unwrap_or_else(|e| e.into_inner()), &asked);
    found.extend(asked);
    found
}

/// Keep the briefs of `asked` whose tempo and energy are known in `kept`,
/// in place of any older ones of the same tracks, the last `KEPT` of them.
fn keep(kept: &mut Vec<MixBrief>, asked: &[MixBrief]) {
    for brief in asked.iter().filter(|brief| brief.bpm.is_some() && brief.energy.is_some()) {
        kept.retain(|known| known.track_id != brief.track_id);
        kept.push(brief.clone());
    }
    let over = kept.len().saturating_sub(KEPT);
    kept.drain(..over);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brief_is_kept_only_once_its_tempo_and_energy_are_known() {
        let mut kept = vec![brief(1, 120.0, "8A", 0.5)];
        let unmeasured = MixBrief { energy: None, ..brief(2, 124.0, "9A", 0.0) };
        let unanalysed = MixBrief { bpm: None, ..brief(3, 0.0, "1A", 0.4) };
        keep(&mut kept, &[unmeasured, unanalysed, brief(1, 121.0, "8A", 0.6), brief(4, 128.0, "10A", 0.7)]);
        assert_eq!(kept, vec![brief(1, 121.0, "8A", 0.6), brief(4, 128.0, "10A", 0.7)], "2 and 3 asked again");
        let many: Vec<MixBrief> = (10..10 + KEPT as i64 + 5).map(|id| brief(id, 120.0, "8A", 0.5)).collect();
        keep(&mut kept, &many);
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept.last().map(|brief| brief.track_id), many.last().map(|brief| brief.track_id));
    }

    fn brief(track_id: i64, bpm: f64, camelot: &str, energy: f32) -> MixBrief {
        MixBrief { track_id, bpm: Some(bpm), camelot: Some(camelot.into()), energy: Some(energy), seconds: None }
    }
}
