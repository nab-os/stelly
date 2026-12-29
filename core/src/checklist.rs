//! A set's checklist: whether it fits its slot, what is risky, what can't
//! play, how far it is rendered, and its offline copy. Worked out from the
//! set's summary alone, so the sets list, Prep and Live read it alike, and
//! the one place that says when a set is ready.

use crate::api::SetSummary;

/// One check of a set, in the order the checklist gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Fits,
    Risky,
    CantPlay,
    Rendered,
    Offline,
}

/// Where a check stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Done,
    /// Something is left for the person to do.
    Todo,
    /// Something is left for the server to do.
    Waiting,
    /// Not offered yet.
    Unavailable,
}

/// A check, where it stands, and what it says in a few words.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub check: Check,
    pub mark: Mark,
    pub words: String,
}

impl Item {
    fn new(check: Check, mark: Mark, words: impl Into<String>) -> Self {
        Self { check, mark, words: words.into() }
    }
}

/// Set `s`'s checklist: always five items, in `Check` order. The offline copy
/// is each device's own, so the app says how its stands in place of the last.
pub fn checklist(s: &SetSummary) -> Vec<Item> {
    vec![fits(s), risky(s), plays(s), rendered(s), Item::new(Check::Offline, Mark::Unavailable, "no offline copy")]
}

/// Whether every item of `items` is done, or not offered yet.
pub fn all_done(items: &[Item]) -> bool {
    items.iter().all(|item| matches!(item.mark, Mark::Done | Mark::Unavailable))
}

/// How many of set `s`'s tracks can't play: one for a server that names
/// only `unplayable`.
pub fn cant_play(s: &SetSummary) -> usize {
    match s.unplayables.len() {
        0 => usize::from(s.unplayable.is_some()),
        n => n,
    }
}

/// Whether set `s` can be started live: it has tracks, is rendered whole,
/// and nothing in it can't play or failed to render. A set with no slot
/// can still start.
pub fn ready_to_start(s: &SetSummary) -> bool {
    s.tracks > 0 && s.render.is_some_and(|done| done >= 1.0) && cant_play(s) == 0 && s.render_failed.is_none()
}

/// What Live warns of beside set `s`: its risky transitions, then how short
/// or over its slot it is. Never that it has no slot.
pub fn live_warnings(s: &SetSummary) -> Vec<String> {
    let risky = risky(s);
    let risky = (risky.mark == Mark::Todo).then_some(risky.words);
    risky.into_iter().chain(short_or_over(s)).collect()
}

fn fits(s: &SetSummary) -> Item {
    if s.slot.is_none() {
        return Item::new(Check::Fits, Mark::Todo, "no slot");
    }
    if s.tracks == 0 {
        return Item::new(Check::Fits, Mark::Todo, "no tracks yet");
    }
    match s.outside {
        0 => {}
        1 => return Item::new(Check::Fits, Mark::Todo, "1 track set outside the slot"),
        n => return Item::new(Check::Fits, Mark::Todo, format!("{n} tracks set outside the slot")),
    }
    match s.no_place {
        0 => {}
        1 => return Item::new(Check::Fits, Mark::Todo, "1 track has no place"),
        n => return Item::new(Check::Fits, Mark::Todo, format!("{n} tracks have no place")),
    }
    match short_or_over(s) {
        Some(words) => Item::new(Check::Fits, Mark::Todo, words),
        None => Item::new(Check::Fits, Mark::Done, "fits the slot"),
    }
}

/// How short or over its slot set `s` is, when it has a slot and tracks.
fn short_or_over(s: &SetSummary) -> Option<String> {
    if s.slot.is_none() || s.tracks == 0 {
        return None;
    }
    match (s.short_by, s.over_by) {
        (Some(short), _) => Some(format!("{short} min short")),
        (None, Some(over)) => Some(format!("{over} min over")),
        (None, None) => None,
    }
}

fn risky(s: &SetSummary) -> Item {
    if s.risky > 0 {
        Item::new(Check::Risky, Mark::Todo, format!("{} risky", s.risky))
    } else if s.accepted > 0 {
        Item::new(Check::Risky, Mark::Done, format!("{} fine as is", s.accepted))
    } else {
        Item::new(Check::Risky, Mark::Done, "no risky transitions")
    }
}

fn plays(s: &SetSummary) -> Item {
    match cant_play(s) {
        1 => Item::new(Check::CantPlay, Mark::Todo, "1 track can't play"),
        n if n > 1 => Item::new(Check::CantPlay, Mark::Todo, format!("{n} tracks can't play")),
        _ if s.render.is_some_and(|done| done >= 1.0) && s.render_failed.is_none() => Item::new(Check::CantPlay, Mark::Done, "every track plays"),
        _ => Item::new(Check::CantPlay, Mark::Waiting, "known once rendered"),
    }
}

fn rendered(s: &SetSummary) -> Item {
    if s.tracks == 0 {
        return Item::new(Check::Rendered, Mark::Waiting, "nothing to render");
    }
    if s.render_failed.is_some() {
        return Item::new(Check::Rendered, Mark::Todo, "can't render");
    }
    match s.render {
        Some(done) if done >= 1.0 => Item::new(Check::Rendered, Mark::Done, "rendered"),
        // Begun but not to 1%: not "0% rendered".
        Some(done) if done > 0.0 && done < 0.01 => Item::new(Check::Rendered, Mark::Waiting, "rendering…"),
        Some(done) if done > 0.0 => Item::new(Check::Rendered, Mark::Waiting, format!("{}% rendered", (done * 100.0).floor() as u32)),
        Some(_) => Item::new(Check::Rendered, Mark::Waiting, "waiting to render"),
        None => Item::new(Check::Rendered, Mark::Todo, "not rendered ahead"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sets::Slot;

    fn summary() -> SetSummary {
        SetSummary {
            id: 1,
            name: "Friday".into(),
            slot: Some(Slot { start: 22 * 60, end: 2 * 60, ..Slot::default() }),
            tracks: 40,
            seconds: 4.0 * 3600.0,
            render: Some(1.0),
            ..SetSummary::default()
        }
    }

    #[test]
    fn a_set_rendered_whole_that_fits_with_nothing_risky_is_ready() {
        let list = checklist(&summary());
        assert_eq!(
            list.iter().map(|i| (i.check, i.mark, i.words.as_str())).collect::<Vec<_>>(),
            vec![
                (Check::Fits, Mark::Done, "fits the slot"),
                (Check::Risky, Mark::Done, "no risky transitions"),
                (Check::CantPlay, Mark::Done, "every track plays"),
                (Check::Rendered, Mark::Done, "rendered"),
                (Check::Offline, Mark::Unavailable, "no offline copy"),
            ]
        );
        assert!(all_done(&list) && ready_to_start(&summary()));
    }

    #[test]
    fn each_check_says_what_is_left() {
        use crate::api::{
            Unavailable::{Gone, NoProvider},
            Unplayable,
        };
        let s = SetSummary {
            short_by: Some(12),
            risky: 2,
            accepted: 1,
            unplayables: vec![Unplayable { track: 7, why: Gone }, Unplayable { track: 9, why: NoProvider }],
            unplayable: Some(Unplayable { track: 7, why: Gone }),
            render_failed: Some("track 7 is no longer available".into()),
            render: Some(0.25),
            ..summary()
        };
        let said: Vec<(Mark, String)> = checklist(&s).into_iter().map(|i| (i.mark, i.words)).collect();
        assert_eq!(
            said,
            vec![
                (Mark::Todo, "12 min short".into()),
                (Mark::Todo, "2 risky".into()),
                (Mark::Todo, "2 tracks can't play".into()),
                (Mark::Todo, "can't render".into()),
                (Mark::Unavailable, "no offline copy".into())
            ]
        );
        assert!(!ready_to_start(&s));
        assert_eq!(live_warnings(&s), vec!["2 risky".to_string(), "12 min short".to_string()]);
        assert_eq!(checklist(&SetSummary { over_by: Some(40), ..summary() })[0].words, "40 min over");
        assert_eq!(
            checklist(&SetSummary { accepted: 3, ..summary() })[1],
            Item { check: Check::Risky, mark: Mark::Done, words: "3 fine as is".into() }
        );
        let old = SetSummary { unplayable: Some(Unplayable { track: 7, why: Gone }), ..summary() };
        assert_eq!((cant_play(&old), checklist(&old)[2].words.as_str()), (1, "1 track can't play"));
        assert!(!ready_to_start(&old));
    }

    /// A render that failed with no track named as unplayable says nothing
    /// yet of whether every track plays.
    #[test]
    fn a_failed_render_does_not_say_every_track_plays() {
        let s = SetSummary { render_failed: Some("track 3 has no mix analysis".into()), ..summary() };
        let list = checklist(&s);
        assert_eq!((list[2].mark, list[2].words.as_str()), (Mark::Waiting, "known once rendered"));
        assert_eq!((list[3].mark, list[3].words.as_str()), (Mark::Todo, "can't render"));
        assert!(!all_done(&list) && !ready_to_start(&s));
    }

    #[test]
    fn a_set_not_rendered_ahead_is_not_ready_and_says_so() {
        let s = SetSummary { render: None, ..summary() };
        let list = checklist(&s);
        assert_eq!((list[2].mark, list[2].words.as_str()), (Mark::Waiting, "known once rendered"));
        assert_eq!((list[3].mark, list[3].words.as_str()), (Mark::Todo, "not rendered ahead"));
        assert!(!all_done(&list) && !ready_to_start(&s));
        assert_eq!(checklist(&SetSummary { render: Some(0.5), ..summary() })[3].words, "50% rendered");
        assert_eq!(checklist(&SetSummary { render: Some(0.0), ..summary() })[3].words, "waiting to render");
        assert_eq!(checklist(&SetSummary { render: Some(0.004), ..summary() })[3].words, "rendering…");
        assert_eq!(checklist(&SetSummary { render: Some(0.01), ..summary() })[3].words, "1% rendered");
    }

    #[test]
    fn an_empty_set_is_not_ready_and_one_without_a_slot_can_still_start() {
        let empty = SetSummary { tracks: 0, seconds: 0.0, render: None, ..summary() };
        let list = checklist(&empty);
        assert_eq!((list[0].mark, list[0].words.as_str()), (Mark::Todo, "no tracks yet"));
        assert_eq!((list[3].mark, list[3].words.as_str()), (Mark::Waiting, "nothing to render"));
        assert!(!all_done(&list) && !ready_to_start(&empty));
        let unslotted = SetSummary { slot: None, ..summary() };
        assert_eq!(checklist(&unslotted)[0], Item { check: Check::Fits, mark: Mark::Todo, words: "no slot".into() });
        assert!(ready_to_start(&unslotted), "a former mix still starts; only Ready waits for a slot");
        assert!(live_warnings(&unslotted).is_empty());
    }

    /// A track set at a time the slot no longer holds is said in Fits, as
    /// Prep lists it, so the sets list, Prep and Ready agree.
    #[test]
    fn a_track_set_outside_the_slot_does_not_fit() {
        let one = SetSummary { outside: 1, ..summary() };
        assert_eq!(checklist(&one)[0], Item { check: Check::Fits, mark: Mark::Todo, words: "1 track set outside the slot".into() });
        assert!(!all_done(&checklist(&one)));
        assert_eq!(checklist(&SetSummary { outside: 2, short_by: Some(5), ..summary() })[0].words, "2 tracks set outside the slot");
        assert_eq!(checklist(&SetSummary { outside: 1, slot: None, ..summary() })[0].words, "no slot");
    }

    /// A track with no place keeps a set from being ready; an old server, which
    /// says nothing of it, says none.
    #[test]
    fn a_track_with_no_place_keeps_a_set_from_being_ready() {
        let one = SetSummary { no_place: 1, ..summary() };
        assert_eq!(checklist(&one)[0].words, "1 track has no place");
        assert!(!all_done(&checklist(&one)));
        assert_eq!(checklist(&SetSummary { no_place: 2, ..summary() })[0].words, "2 tracks have no place");
        let old = serde_json::to_value(summary()).unwrap();
        assert!(old.get("no_place").is_none());
        assert_eq!(serde_json::from_value::<SetSummary>(old).unwrap().no_place, 0);
    }

    /// `outside` is new: an old server's summary has none, and a summary
    /// with none says nothing of it, for old apps.
    #[test]
    fn outside_is_left_out_when_none() {
        let json = serde_json::to_value(summary()).unwrap();
        assert!(json.get("outside").is_none());
        let back: SetSummary = serde_json::from_value(json).unwrap();
        assert_eq!(back.outside, 0);
        let json = serde_json::to_value(SetSummary { outside: 3, ..summary() }).unwrap();
        assert_eq!(json["outside"], 3);
    }
}
