//! Tracks that would go in the set being worked on: of its styles, near what
//! it holds, and mixing, smooth or ok, with one of its tracks, which is what
//! a suggestion says of itself.

use std::collections::{HashMap, HashSet};

use stelly_core::api::{Source, Why, SET_STRETCH};
use stelly_core::mixing::{level_of_score, Level, OK_FROM};
use stelly_core::paths::Navigator;
use stelly_core::styles::{mask, Mask, Style};
use stelly_mix::mix::Mix;
use stelly_mix::library::Track;
use stelly_mix::transitions::{self, SoundScale};

use crate::discover::{around, drawn, karaoke, neighbour, Ask, Person, Picked, DRAW};
use crate::stations::plays;

/// The set's tracks looked around: of a longer set, as many spread over it.
const LOOKED: usize = 40;
/// How many of the set's tracks near a candidate it is tried against.
const BESIDE: usize = 3;
/// The candidates tried, the nearest: of what they know, and of the rest.
const TRIED: (usize, usize) = (300, 600);
/// How many suggestions may name the same track of the set.
const EACH: usize = 2;
/// An artist comes back after this many others.
const APART: usize = 9;

/// The set, as far as what goes in it depends on it.
pub struct Wanted {
    /// Its tracks, in their order, then those set aside for it.
    pub tracks: Vec<i64>,
    /// What it keeps to; none, anything goes.
    pub styles: Vec<Style>,
    /// What it never takes: known to be sung, when it skips those.
    pub sung: HashSet<i64>,
}

/// A track that may go in: its row, how near it is to the set with the day's
/// draw, the set's tracks nearest it, and whether they know it.
#[derive(Clone, Copy)]
struct Candidate {
    row: usize,
    rank: f32,
    near: [(f32, usize); BESIDE],
    known: bool,
}

/// A candidate that mixes: its row, whether they know it, the set's track it
/// goes beside, whether after it, and how well.
struct Fit {
    row: usize,
    known: bool,
    beside: i64,
    after: bool,
    score: f64,
    rank: f64,
}

/// As many of `ask.count` as go in `set`, those they know and those they do
/// not in turns, and each with the track of the set it mixes with.
pub fn pick(nav: &Navigator, person: &Person, styles: &HashMap<i64, Mask>, mix: &Mix, scale: SoundScale, set: &Wanted, ask: &Ask) -> Vec<Picked> {
    let catalog = &nav.catalog;
    let id = |row: usize| catalog.get(row).track_id;
    let held: Vec<usize> = set.tracks.iter().filter(|&&id| mix.track(id).is_some()).filter_map(|id| nav.index_of.get(id)).copied().collect();
    let looked: Vec<usize> = held.iter().copied().step_by(held.len().div_ceil(LOOKED).max(1)).collect();
    if looked.is_empty() {
        return Vec::new();
    }
    let liked: HashSet<i64> = person.history.liked_tracks.iter().copied().collect();
    let mut out: HashSet<usize> = set.tracks.iter().chain(ask.before).chain(&person.refused).filter_map(|id| nav.index_of.get(id)).copied().collect();
    // Heard in Dig and not liked is an answer; liked there, it is what they
    // would want in it.
    out.extend(person.dug.iter().filter(|id| !liked.contains(id)).filter_map(|id| nav.index_of.get(id)));
    let twins: Vec<usize> = out.iter().flat_map(|&row| catalog.twins(row)).copied().collect();
    out.extend(twins);
    let wanted = mask(&set.styles);
    let may = |row: usize| {
        let track = catalog.get(row);
        !out.contains(&row)
            && !catalog.is_blocked(row)
            && !set.sung.contains(&track.track_id)
            && if wanted == 0 { !karaoke(track) } else { plays(styles, wanted, track) }
            && mix.track(track.track_id).is_some()
    };
    let candidates: Vec<usize> = (0..catalog.len()).filter(|&row| may(row)).collect();

    // Per candidate, the set's tracks nearest it.
    let mut nearest = vec![[(f32::NEG_INFINITY, 0usize); BESIDE]; candidates.len()];
    let mut sims = vec![0.0; catalog.len()];
    for &row in &looked {
        nav.space.similarities_into(nav.space.row(row), &mut sims);
        for (near, &candidate) in nearest.iter_mut().zip(&candidates) {
            let sim = sims[candidate];
            if sim > near[BESIDE - 1].0 {
                near[BESIDE - 1] = (sim, row);
                near.sort_by(|a, b| b.0.total_cmp(&a.0));
            }
        }
    }
    let favourites = nav.favourites(&person.history);
    let knows = |row: usize| favourites[row] || person.history.heard.contains_key(&id(row));
    let ranked = candidates.iter().zip(nearest).map(|(&row, near)| Candidate { row, rank: near[0].0 + DRAW * drawn(id(row), person.id, ask.day), near, known: knows(row) });
    let mut ranked: Vec<Candidate> = ranked.collect();
    ranked.sort_unstable_by(|a, b| b.rank.total_cmp(&a.rank).then(a.row.cmp(&b.row)));
    let of = |known: bool, most: usize| ranked.iter().filter(|each| each.known == known).take(most).copied().collect::<Vec<_>>();
    let tried: Vec<_> = [of(true, TRIED.0), of(false, TRIED.1)].concat();

    let options = transitions::Options { max_stretch: SET_STRETCH / 100.0, sound: scale, ..Default::default() };
    let own: Vec<&Track> = set.tracks.iter().filter_map(|&id| mix.track(id)).collect();
    let fit = |&Candidate { row, rank, near, known }: &Candidate| -> Option<Fit> {
        let track = mix.track(id(row))?;
        if own.iter().any(|other| transitions::same_song(track, other)) {
            return None;
        }
        let mut best: Option<(f64, i64, bool)> = None;
        for (_, beside) in near.iter().filter(|(sim, _)| sim.is_finite()) {
            let Some(other) = mix.track(id(*beside)) else { continue };
            for (after, from, to) in [(true, other, track), (false, track, other)] {
                let score = transitions::from(from, std::slice::from_ref(&to), &options).first().map_or(0.0, |way| way.score);
                if score >= OK_FROM && best.is_none_or(|(most, ..)| score > most) {
                    best = Some((score, id(*beside), after));
                }
            }
        }
        best.map(|(score, beside, after)| Fit { row, known, beside, after, score, rank: f64::from(rank) + score / 2.0 })
    };
    let share = tried.len().div_ceil(std::thread::available_parallelism().map_or(1, usize::from)).max(1);
    let mut fits: Vec<Fit> = std::thread::scope(|scope| {
        let parts: Vec<_> = tried.chunks(share).map(|part| scope.spawn(|| part.iter().filter_map(&fit).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|part| part.join().expect("a fitting worker")).collect()
    });
    fits.sort_by(|a, b| b.rank.total_cmp(&a.rank).then(a.row.cmp(&b.row)));

    let mut picked: Vec<Picked> = Vec::new();
    let mut lately: Vec<i64> = ask.before.iter().filter_map(|id| nav.index_of.get(id)).map(|&row| catalog.get(row).artist_id).collect();
    let mut named: HashMap<i64, usize> = HashMap::new();
    let mut taken: HashSet<usize> = HashSet::new();
    let mut known = true;
    while picked.len() < ask.count {
        let recent = &lately[lately.len().saturating_sub(APART)..];
        let free = |fit: &&Fit| !taken.contains(&fit.row) && !recent.contains(&catalog.get(fit.row).artist_id) && named.get(&fit.beside).is_none_or(|&times| times < EACH);
        let Some(next) = fits.iter().filter(free).find(|fit| fit.known == known).or_else(|| fits.iter().find(free)) else { break };
        known = !next.known;
        taken.insert(next.row);
        taken.extend(catalog.twins(next.row));
        *named.entry(next.beside).or_default() += 1;
        let track = catalog.get(next.row).clone();
        lately.push(track.artist_id);
        let beside = catalog.get(nav.index_of[&next.beside]);
        let why = Why::Mixes { with: beside.title.clone(), after: next.after, smooth: level_of_score(next.score) == Level::Smooth, liked: liked.contains(&track.track_id) };
        picked.push(Picked { why, near: vec![neighbour(beside, liked.contains(&beside.track_id))], around: Vec::new(), track });
    }
    let places: Vec<(f32, f32)> = catalog.visible().filter_map(|row| catalog.get(row).x.zip(catalog.get(row).y)).collect();
    for each in &mut picked {
        each.around = around(&places, each);
    }
    picked
}

/// The set a source digs for, if it does for one.
pub fn set_of(source: &Source) -> Option<i64> {
    match source {
        Source::Set { set } => Some(*set),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridges::tests::synthetic;
    use crate::bridges::Scales;
    use crate::discover::tests::space;
    use stelly_core::paths::History;

    const COUNT: i64 = 240;

    fn picked(set: &Wanted, person: &Person, before: &[i64], count: usize) -> Vec<Picked> {
        let mix = Mix::new(synthetic(COUNT as usize, 1));
        let nav = space(COUNT, |id| id);
        let styles = (1..=COUNT).map(|id| (id, if id % 2 == 0 { Style::Techno.bit() } else { Style::Jazz.bit() })).collect();
        let source = Source::Set { set: 1 };
        let ask = Ask { source: &source, count, before, day: 1, now: 0 };
        pick(&nav, person, &styles, &mix, Scales::default().of(&mix), set, &ask)
    }

    fn set(styles: Vec<Style>) -> Wanted {
        Wanted { tracks: vec![10, 60, 61, 120, 121, 200], styles, sung: HashSet::from([12, 14]) }
    }

    fn ids(picked: &[Picked]) -> Vec<i64> {
        picked.iter().map(|each| each.track.track_id).collect()
    }

    #[test]
    fn nothing_of_the_set_nor_refused_nor_sung_is_suggested() {
        let all = ids(&picked(&set(vec![]), &Person::default(), &[], 40));
        assert!(all.len() > 4 && !all.iter().any(|id| [10, 60, 61, 120, 121, 200, 12, 14].contains(id)), "{all:?}");
        let person = Person { refused: HashSet::from([all[0]]), dug: HashSet::from([all[1], all[2]]), history: History { liked_tracks: vec![all[2]], ..History::default() }, ..Person::default() };
        let left = ids(&picked(&set(vec![]), &person, &all[3..4], 40));
        assert!(!left.contains(&all[0]) && !left.contains(&all[1]) && !left.contains(&all[3]));
        assert!(left.contains(&all[2]), "heard in Dig, and liked there");
    }

    #[test]
    fn each_mixes_ok_or_better_with_the_track_it_names() {
        let mix = Mix::new(synthetic(COUNT as usize, 1));
        let options = transitions::Options { max_stretch: SET_STRETCH / 100.0, sound: Scales::default().of(&mix), ..Default::default() };
        let found = picked(&set(vec![]), &Person::default(), &[], 12);
        assert!(!found.is_empty());
        for each in found {
            let Why::Mixes { with, after, smooth, .. } = &each.why else { panic!("{:?}", each.why) };
            let beside = each.near[0].id;
            assert!(set(vec![]).tracks.contains(&beside) && *with == format!("t{beside}"));
            let (from, to) = if *after { (beside, each.track.track_id) } else { (each.track.track_id, beside) };
            let score = transitions::from(mix.track(from).unwrap(), &[mix.track(to).unwrap()], &options)[0].score;
            assert!(score >= OK_FROM && *smooth == (level_of_score(score) == Level::Smooth), "{score}");
        }
    }

    #[test]
    fn the_sets_styles_hold_and_an_empty_one_has_nothing() {
        let techno = ids(&picked(&set(vec![Style::Techno]), &Person::default(), &[], 40));
        assert!(!techno.is_empty() && techno.iter().all(|id| id % 2 == 0), "{techno:?}");
        assert!(picked(&Wanted { tracks: vec![], ..set(vec![]) }, &Person::default(), &[], 5).is_empty());
    }
}
