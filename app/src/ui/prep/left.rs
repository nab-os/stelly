//! What is left to do in a set before it is ready, see `to_check`, and the
//! one rule for ready, see `ready_done`.

use stelly_core::api::{SetSummary, Unavailable, Unplayable};
use stelly_core::checklist::{all_done, checklist};
use stelly_core::listen::track_named;
use stelly_core::sets::{open_notes, outside_the_slot, risky_transitions, silences, starts, SetDoc};

/// Something left to look at in a set before it is ready.
#[derive(Clone, Debug, PartialEq)]
pub enum ToCheck {
    /// A risky transition not called fine as is.
    Risky { from: i64, to: i64 },
    /// A silence left at the cut between two tracks, seconds.
    Silence { from: i64, to: i64, seconds: f64 },
    /// A track of the set that can't be fetched to render.
    CantPlay(Unplayable),
    /// A track asked at a minute the slot no longer holds.
    Outside { track: i64, minute: u32 },
    /// A track of the set the render failed on otherwise, and what the
    /// server said of it.
    CantRender { track: i64, why: String },
    /// A render that failed naming no track, and what the server said.
    RenderFailed { why: String },
    /// A note dropped at a minute of the set, not done yet.
    Note { id: u32, minute: u32, text: Option<String> },
    /// A track of the person's the last build found no place for.
    NoPlace { track: i64 },
    /// The set is short of its slot, or over it.
    Length { short: bool, minutes: u32 },
}

impl ToCheck {
    /// Whether it is the same thing to do as `other`, whatever has come to be
    /// known of it.
    pub fn same(&self, other: &ToCheck) -> bool {
        match (self, other) {
            (ToCheck::Note { id, .. }, ToCheck::Note { id: other, .. }) => id == other,
            _ if self.pair().is_some() => self.pair() == other.pair(),
            _ => std::mem::discriminant(self) == std::mem::discriminant(other) && self.track() == other.track(),
        }
    }

    /// The two tracks of the mix it is about.
    pub fn pair(&self) -> Option<(i64, i64)> {
        match self {
            ToCheck::Risky { from, to } | ToCheck::Silence { from, to, .. } => Some((*from, *to)),
            _ => None,
        }
    }

    /// The one track it is about.
    pub fn track(&self) -> Option<i64> {
        match self {
            ToCheck::CantPlay(Unplayable { track, .. }) | ToCheck::CantRender { track, .. } | ToCheck::Outside { track, .. } | ToCheck::NoPlace { track } => Some(*track),
            _ => None,
        }
    }

    /// The second of the night it is at, `starts` being where each row starts;
    /// none for what is of the whole set or not in it.
    pub fn second(&self, doc: &SetDoc, starts: &[f64]) -> Option<f64> {
        let of = |track: i64| starts.get(doc.row_of(track)?).copied();
        match self {
            ToCheck::Risky { to, .. } | ToCheck::Silence { to, .. } => of(*to),
            ToCheck::CantPlay(Unplayable { track, .. }) | ToCheck::CantRender { track, .. } => of(*track),
            ToCheck::Outside { minute, .. } | ToCheck::Note { minute, .. } => Some(f64::from(*minute) * 60.0),
            ToCheck::RenderFailed { .. } | ToCheck::NoPlace { .. } | ToCheck::Length { .. } => None,
        }
    }
}

/// What is left to do in set `doc`, with its `summary` when there is one, in
/// the order of the night, then what is at no time of it. A cut with a silence
/// is listed once, for the silence.
pub fn to_check(doc: &SetDoc, summary: Option<&SetSummary>) -> Vec<ToCheck> {
    let silent = silences(doc);
    let risky = risky_transitions(doc)
        .into_iter()
        .filter(|&(from, to)| !doc.is_fine(from, to) && !silent.iter().any(|silence| (silence.0, silence.1) == (from, to)))
        .map(|(from, to)| ToCheck::Risky { from, to })
        .collect::<Vec<_>>();
    let unplayables = unplayables_in(doc, summary);
    let cant_render = summary
        .and_then(|s| Some((failed_track(s)?, s.render_failed.clone()?)))
        .filter(|(track, _)| doc.tracks.iter().any(|row| row.id == *track) && !unplayables.iter().any(|unplayable| unplayable.track == *track))
        .map(|(track, why)| ToCheck::CantRender { track, why });
    let render_failed = summary
        .filter(|s| failed_track(s).is_none())
        .and_then(|s| s.render_failed.clone())
        .map(|why| ToCheck::RenderFailed { why });
    let cant_play = unplayables.into_iter().map(ToCheck::CantPlay);
    let outside = outside_the_slot(doc).into_iter().map(|(track, minute)| ToCheck::Outside { track, minute });
    let notes = open_notes(doc).into_iter().map(|note| ToCheck::Note { id: note.id, minute: note.minute, text: note.text.clone() });
    let silences = silent.into_iter().map(|(from, to, seconds)| ToCheck::Silence { from, to, seconds });
    let no_place = doc.doesnt_fit.iter().filter(|&&track| doc.row_of(track).is_none()).map(|&track| ToCheck::NoPlace { track });
    let length = summary.and_then(|s| match (s.short_by, s.over_by) {
        (Some(minutes), _) => Some(ToCheck::Length { short: true, minutes }),
        (None, Some(minutes)) => Some(ToCheck::Length { short: false, minutes }),
        (None, None) => None,
    });
    let mut left: Vec<ToCheck> =
        risky.into_iter().chain(silences).chain(cant_play).chain(cant_render).chain(outside).chain(notes).chain(no_place).chain(length).chain(render_failed).collect();
    let starts = starts(doc);
    // Stable: at the same time, in the order above.
    left.sort_by(|a, b| {
        let at = |item: &ToCheck| item.second(doc, &starts).unwrap_or(f64::INFINITY);
        at(a).total_cmp(&at(b))
    });
    left
}

/// The track set `summary`'s render failure names, as the server words
/// it, "track 7 has no mix analysis"; none when it names none.
pub fn failed_track(summary: &SetSummary) -> Option<i64> {
    track_named(summary.render_failed.as_deref()?)
}

/// The tracks of set `doc` that can't be fetched to render for a known
/// reason, by its `summary` when there is one, in row order.
pub fn unplayables_in(doc: &SetDoc, summary: Option<&SetSummary>) -> Vec<Unplayable> {
    let unplayables: Vec<Unplayable> = match summary {
        Some(s) if !s.unplayables.is_empty() => s.unplayables.clone(),
        Some(s) => s.unplayable.into_iter().collect(),
        None => Vec::new(),
    };
    doc.tracks
        .iter()
        .filter_map(|row| unplayables.iter().find(|unplayable| unplayable.track == row.id && unplayable.why != Unavailable::Unknown))
        .copied()
        .collect()
}

/// Whether the set is ready: every check of its `summary` done and nothing
/// `left` in the set itself.
pub fn ready_done(summary: Option<&SetSummary>, left: &[ToCheck]) -> bool {
    left.is_empty() && summary.is_some_and(|s| all_done(&checklist(s)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::api::{MixPlan, MixWay, Unavailable};
    use stelly_core::sets::{CrateEntry, SetTrack, Slot};

    fn night(scores: &[f64]) -> SetDoc {
        let ids: Vec<i64> = (1..=scores.len() as i64 + 1).collect();
        SetDoc {
            tracks: ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect(),
            plan: MixPlan { tracks: ids.clone(), ways: ids[1..].iter().zip(scores).map(|(&to, &score)| MixWay { to, score, ..MixWay::default() }).collect(), ..MixPlan::default() },
            ..super::super::tests::set()
        }
    }

    #[test]
    fn what_is_left_to_check_comes_from_the_set_and_its_summary() {
        let mut doc = night(&[0.8, 0.2]);
        doc.crate_tracks = vec![CrateEntry { track: 9, anchor: Some(200) }];
        doc.slot = Some(Slot { end: 0, ..doc.slot.clone().unwrap() }); // 23:00–00:00
        let summary = SetSummary {
            unplayables: vec![
                Unplayable { track: 1, why: Unavailable::Gone },
                Unplayable { track: 44, why: Unavailable::Gone },
                Unplayable { track: 2, why: Unavailable::Unknown },
            ],
            ..SetSummary::default()
        };
        assert_eq!(
            to_check(&doc, Some(&summary)),
            vec![
                ToCheck::Risky { from: 2, to: 3 },
                ToCheck::CantPlay(Unplayable { track: 1, why: Unavailable::Gone }),
                ToCheck::Outside { track: 9, minute: 200 },
            ]
        );
    }

    /// In the order of the night, then what is at no time of it; a cut with a
    /// silence is one place, listed for the silence.
    #[test]
    fn what_is_left_is_in_the_order_of_the_night() {
        use stelly_core::sets::{Music, Note};
        let doc = SetDoc {
            // Cut everywhere, and 3 goes on in silence for a minute.
            tracks: (1..=5).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect(),
            lengths: vec![Some(600.0); 5],
            music: vec![Music { track: 3, starts: 0.0, ends: 540.0, whole: true }],
            notes: vec![Note { id: 1, minute: 15, ..Note::default() }],
            crate_tracks: vec![CrateEntry { track: 9, anchor: None }, CrateEntry { track: 8, anchor: Some(300) }],
            doesnt_fit: vec![9],
            fine: vec![(4, 5)],
            ..super::super::tests::set()
        };
        let summary = SetSummary { unplayables: vec![Unplayable { track: 1, why: Unavailable::Gone }], short_by: Some(130), render_failed: Some("the disk is full".into()), ..SetSummary::default() };
        assert_eq!(
            to_check(&doc, Some(&summary)),
            [
                ToCheck::CantPlay(Unplayable { track: 1, why: Unavailable::Gone }),
                ToCheck::Risky { from: 1, to: 2 },
                ToCheck::Note { id: 1, minute: 15, text: None },
                ToCheck::Risky { from: 2, to: 3 },
                ToCheck::Silence { from: 3, to: 4, seconds: 60.0 },
                ToCheck::Outside { track: 8, minute: 300 },
                ToCheck::NoPlace { track: 9 },
                ToCheck::Length { short: true, minutes: 130 },
                ToCheck::RenderFailed { why: "the disk is full".into() },
            ]
        );
        let over = SetSummary { over_by: Some(9), ..SetSummary::default() };
        assert_eq!(to_check(&doc, Some(&over)).last(), Some(&ToCheck::Length { short: false, minutes: 9 }));
    }

    /// A render that failed on a track of the set, not for want of it, is
    /// left to check, the track named, so it is not ready, and one
    /// naming no track is too; one already said to be unplayable, or naming
    /// a track not of the set, is not.
    #[test]
    fn a_render_failed_on_a_track_is_left_to_check() {
        let doc = night(&[0.8]);
        let failed = |why: &str| SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(0.5), render_failed: Some(why.into()), ..SetSummary::default() };
        let analysis = failed("track 2 has no mix analysis");
        assert_eq!(failed_track(&analysis), Some(2));
        let left = to_check(&doc, Some(&analysis));
        assert_eq!(left, vec![ToCheck::CantRender { track: 2, why: "track 2 has no mix analysis".into() }]);
        assert!(!ready_done(Some(&analysis), &left));
        assert_eq!(to_check(&doc, Some(&failed("track 44 has no mix analysis"))), vec![], "not of the set");
        assert_eq!(failed_track(&failed("the disk is full")), None);
        // Naming no track: left to check all the same, so it is not ready.
        let disk = failed("the disk is full");
        let left = to_check(&doc, Some(&disk));
        assert_eq!(left, vec![ToCheck::RenderFailed { why: "the disk is full".into() }]);
        assert!(!ready_done(Some(&disk), &left));
        let gone = SetSummary { unplayables: vec![Unplayable { track: 2, why: Unavailable::Gone }], ..failed("track 2 is no longer available") };
        assert_eq!(to_check(&doc, Some(&gone)), vec![ToCheck::CantPlay(Unplayable { track: 2, why: Unavailable::Gone })], "said once");
    }

    /// Ready only when every check is done and nothing is left to
    /// check in the set itself, a track set at a time outside the slot
    /// included, which the summary does not know of.
    #[test]
    fn ready_is_done_only_with_nothing_left_to_check() {
        let doc = night(&[0.8]);
        let ready = SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(1.0), ..SetSummary::default() };
        assert!(ready_done(Some(&ready), &[]));
        let outside = [ToCheck::Outside { track: 9, minute: 200 }];
        assert!(!ready_done(Some(&ready), &outside));
        assert!(!ready_done(None, &[]));
    }

    #[test]
    fn open_notes_are_left_to_check_after_the_rest() {
        use stelly_core::sets::Note;
        let mut doc = night(&[0.2]);
        doc.notes = vec![
            Note { id: 1, minute: 40, text: Some("muddy".into()), done: false },
            Note { id: 2, minute: 10, text: None, done: true },
            Note { id: 3, minute: 5, text: None, done: false },
        ];
        assert_eq!(to_check(&doc, None), vec![
            ToCheck::Risky { from: 1, to: 2 },
            ToCheck::Note { id: 3, minute: 5, text: None },
            ToCheck::Note { id: 1, minute: 40, text: Some("muddy".into()) },
        ]);
        let ready = SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(1.0), ..SetSummary::default() };
        let calm = SetDoc { fine: vec![(1, 2)], ..doc.clone() };
        let left = to_check(&calm, Some(&ready));
        assert!(!ready_done(Some(&ready), &left));
        let noted = SetDoc { notes: vec![], ..calm };
        assert!(ready_done(Some(&ready), &to_check(&noted, Some(&ready))));
    }
}
