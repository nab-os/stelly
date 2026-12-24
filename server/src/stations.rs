//! The stations one person is offered: each a style they like enough of, one
//! they made from words, or their favourites or what they never heard as a
//! whole. Found in what they like and play; what one plays is
//! `Navigator::station`'s.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use stelly_core::api::{Recipe, Station};
use stelly_core::db::{Catalog, TrackMeta};
use stelly_core::paths::{Navigator, FAVOURITES_MIN};
use stelly_core::styles::{mask, named, of_mask, Mask, Style};

use crate::discover::{karaoke, said, Person, MONTH};

/// How many likes of a style make a station of it.
const ENOUGH: usize = 20;
/// How many styles are offered at most.
const MOST: usize = 8;
/// A style is a time of day's when it is this much more of what plays then
/// than of what plays at all, on this many days.
const MORE_THEN: f64 = 1.5;
const DAYS: usize = 10;
/// One in this many of the library's tracks is near a station's words.
const NEAR: usize = 250;
/// How many of a station's tracks draw it.
const MARKS: usize = 5;

/// The parts of a day, by the hour each starts at, where the listener is.
const PARTS: [(i64, &str); 4] = [(5, "morning"), (12, "afternoon"), (18, "evening"), (22, "night")];

/// The rows a station made from `phrase` plays, the nearest to its words, as
/// `embedding`, first. A style they name is kept to: the model hears the rain
/// in "rainy Sunday jazz" better than the jazz.
pub fn near_words(nav: &Navigator, styles: &HashMap<i64, Mask>, phrase: &str, embedding: &[f32]) -> Vec<usize> {
    let wanted = mask(&named(&[phrase.to_string()]));
    let of = |&row: &usize| if wanted == 0 { !karaoke(nav.catalog.get(row)) } else { plays(styles, wanted, nav.catalog.get(row)) };
    let enough = (nav.catalog.len() / NEAR).clamp(100, 4_000);
    nav.text_anchors(embedding, nav.catalog.len()).into_iter().filter(of).take(enough).collect()
}

/// What a track the label says nothing sure of costs a station of a style, as
/// similarity: a few steps down a ranking, so that the ones it names come
/// first and the others still play.
const UNSAID: f32 = 0.08;

/// What `track` costs a station of `wanted`, see `StationOf::costs`.
fn cost(styles: &HashMap<i64, Mask>, wanted: Mask, track: &TrackMeta) -> f32 {
    match () {
        _ if !plays(styles, wanted, track) => f32::INFINITY,
        _ if said(&track.genre, &of_mask(wanted)) > 0.0 => 0.0,
        _ => UNSAID,
    }
}

/// Whether a station of `wanted` plays `track`: both the model and the label
/// have to say so, or the label nothing.
pub fn plays(styles: &HashMap<i64, Mask>, wanted: Mask, track: &TrackMeta) -> bool {
    styles.get(&track.track_id).is_some_and(|its| its & wanted != 0) && said(&track.genre, &of_mask(wanted)) >= 0.0 && !karaoke(track)
}

/// What each row costs a station of `styles`, or made from words: with
/// neither it plays everything alike.
pub fn costs(nav: &Navigator, known: &HashMap<i64, Mask>, styles: &[Style], words: Option<(&str, &[f32])>) -> Vec<f32> {
    let catalog = &nav.catalog;
    let of = |wanted: Mask, row: usize| match wanted {
        0 if karaoke(catalog.get(row)) => f32::INFINITY,
        0 => 0.0,
        _ => cost(known, wanted, catalog.get(row)),
    };
    match words {
        Some((phrase, embedding)) => {
            let wanted = mask(&named(&[phrase.to_string()]));
            let mut costs = vec![f32::INFINITY; catalog.len()];
            near_words(nav, known, phrase, embedding).into_iter().for_each(|row| costs[row] = of(wanted, row));
            costs
        }
        None => (0..catalog.len()).map(|row| of(mask(styles), row)).collect(),
    }
}

/// A style found, how many likes are of it, and the part of the day it is
/// played in more than at others.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub style: Style,
    pub likes: usize,
    pub part: Option<&'static str>,
}

/// The part of the day `at` is in, by its place in `PARTS`, and which day:
/// the small hours are the night before's. `offset` is in minutes from UTC.
fn part_of(at: i64, offset: i64) -> (usize, i64) {
    let local = at + offset * 60 - PARTS[0].0 * 3_600;
    let hour = local.rem_euclid(86_400) / 3_600 + PARTS[0].0;
    (PARTS.iter().rposition(|(from, _)| hour >= *from).unwrap_or(0), local.div_euclid(86_400))
}

/// The styles that make a station, the most played this month first, from
/// what each like is of and what each play was of and when. Those `picked`
/// for a start stand in while no style has likes enough.
pub fn found(likes: &[Mask], plays: &[(Mask, i64)], picked: &[Style], now: i64, offset: i64) -> Vec<Found> {
    let of = |style: Style| likes.iter().filter(|&&its| its & style.bit() != 0).count();
    let mut found: Vec<(usize, Found)> = Style::ALL
        .into_iter()
        .filter(|&style| of(style) >= ENOUGH)
        .map(|style| {
            let its: Vec<i64> = plays.iter().filter(|(mask, _)| mask & style.bit() != 0).map(|&(_, at)| at).collect();
            let lately = its.iter().filter(|&&at| at >= now - MONTH).count();
            (lately, Found { style, likes: of(style), part: mostly(&its, plays, offset) })
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.likes.cmp(&a.1.likes)));
    if found.is_empty() {
        return picked.iter().map(|&style| Found { style, likes: of(style), part: None }).take(MOST).collect();
    }
    found.into_iter().map(|(_, found)| found).take(MOST).collect()
}

/// The part of the day `its` plays are in the most more than all are.
fn mostly(its: &[i64], all: &[(Mask, i64)], offset: i64) -> Option<&'static str> {
    let overall = its.len() as f64 / all.len().max(1) as f64;
    let more = |part: usize| {
        let days: HashSet<i64> = its.iter().map(|&at| part_of(at, offset)).filter(|(its, _)| *its == part).map(|(_, day)| day).collect();
        let then = its.iter().filter(|&&at| part_of(at, offset).0 == part).count() as f64;
        let any = all.iter().filter(|(_, at)| part_of(*at, offset).0 == part).count() as f64;
        (days.len() >= DAYS && overall > 0.0).then(|| then / any.max(1.0) / overall).filter(|more| *more >= MORE_THEN).map(|more| (more, part))
    };
    (0..PARTS.len()).filter_map(more).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, part)| PARTS[part].1)
}

/// A station's words with a capital: a style's label has none.
fn titled(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn station(name: String, why: String, styles: Vec<Style>, phrase: Option<String>, new: f32) -> Station {
    Station { why, recipe: Recipe::Station { name: name.clone(), styles, phrase, new, energy: 0.0, seed: None, skip: 0 }, name, marks: Vec::new(), made: None }
}

/// Where a few of `rows` are on the map, each next to the one before.
fn marks(catalog: &Catalog, rows: impl Iterator<Item = usize>) -> Vec<(f32, f32)> {
    let mut left: Vec<(f32, f32)> = rows.filter_map(|row| catalog.get(row).x.zip(catalog.get(row).y)).take(MARKS).collect();
    left.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut marks: Vec<(f32, f32)> = left.first().copied().into_iter().collect();
    left.drain(..marks.len());
    while let Some(&(x, y)) = marks.last().filter(|_| !left.is_empty()) {
        let far = |at: &(f32, f32)| (at.0 - x).powi(2) + (at.1 - y).powi(2);
        let next = (0..left.len()).min_by(|&a, &b| far(&left[a]).total_cmp(&far(&left[b]))).unwrap_or(0);
        marks.push(left.remove(next));
    }
    marks
}

/// A station made from words, and those as an embedding, when they could be.
pub struct Made {
    pub id: i64,
    pub phrase: String,
    pub embedding: Option<Arc<Vec<f32>>>,
}

/// Where the tracks nearest some words are.
pub type MarksOf<'a> = dyn Fn(&str, &[f32]) -> Vec<(f32, f32)> + 'a;

pub fn marks_of_words(nav: &Navigator, styles: &HashMap<i64, Mask>, phrase: &str, embedding: &[f32]) -> Vec<(f32, f32)> {
    marks(&nav.catalog, near_words(nav, styles, phrase, embedding).into_iter())
}

/// What one person is asked with, besides what they like.
pub struct Asked<'a> {
    pub plays: &'a [(i64, i64)],
    pub picked: &'a [Style],
    pub made: &'a [Made],
    pub now: i64,
    pub offset: i64,
}

/// The stations `person` is offered: the last they made, their first style,
/// their favourites and somewhere new, then the others.
pub fn offered(nav: &Navigator, person: &Person, styles: &HashMap<i64, Mask>, asked: &Asked, marks_of: &MarksOf) -> Vec<Station> {
    let catalog = &nav.catalog;
    let row = |id: &i64| nav.index_of.get(id).copied();
    let of = |row: usize| Style::ALL.iter().filter(|style| plays(styles, style.bit(), catalog.get(row))).fold(0, |its, style| its | style.bit());
    let likes: Vec<usize> = person.history.liked_tracks.iter().filter_map(row).filter(|&row| !catalog.is_blocked(row)).collect();
    let liked: Vec<Mask> = likes.iter().map(|&row| of(row)).collect();
    let mut known: HashMap<i64, Mask> = HashMap::new();
    let played: Vec<(Mask, i64)> = asked.plays.iter().filter_map(|(id, at)| Some((*known.entry(*id).or_insert(row(id).map(of)?), *at))).collect();

    let mut made = asked.made.iter().map(|made| {
        let marks = made.embedding.as_ref().map(|embedding| marks_of(&made.phrase, embedding)).unwrap_or_default();
        Station { marks, made: Some(made.id), ..station(titled(&made.phrase), "made from your words".into(), Vec::new(), Some(made.phrase.clone()), 0.5) }
    });
    let mut of_styles = found(&liked, &played, asked.picked, asked.now, asked.offset).into_iter().map(|found| {
        let label = found.style.label();
        let name = titled(&found.part.map_or_else(|| label.to_string(), |part| format!("{part} {label}")));
        let why = match (found.part, found.likes) {
            (Some(part), likes) => format!("{likes} of your likes, most played in the {part}").replace("in the night", "at night"),
            (None, 0) => "you picked it".into(),
            (None, likes) => format!("{likes} of your likes"),
        };
        let its = likes.iter().zip(&liked).filter(|(_, its)| *its & found.style.bit() != 0).map(|(&row, _)| row);
        Station { marks: marks(catalog, its), ..station(name, why, vec![found.style], None, 0.5) }
    });
    let mut whole = Vec::new();
    if nav.favourites(&person.history).iter().filter(|&&it| it).count() >= FAVOURITES_MIN {
        whole.push(station("Your favourites".into(), "only what you know".into(), Vec::new(), None, 0.0));
    }
    if !likes.is_empty() || !person.history.heard.is_empty() {
        whole.push(station("Somewhere new".into(), "nothing you have heard".into(), Vec::new(), None, 1.0));
    }
    // The first four are what shows until more are asked for.
    made.next().into_iter().chain(of_styles.next()).chain(whole).chain(made).chain(of_styles).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Style::*;

    const NOW: i64 = 1_766_000_000;
    /// Midnight, UTC.
    const DAY: i64 = NOW - NOW % 86_400;

    fn styles(found: &[Found]) -> Vec<Style> {
        found.iter().map(|found| found.style).collect()
    }

    #[test]
    fn twenty_likes_make_a_station_nineteen_do_not() {
        let mut likes = vec![Techno.bit(); 20];
        likes.extend(vec![Jazz.bit(); 19]);
        assert_eq!(styles(&found(&likes, &[], &[Pop], NOW, 0)), [Techno]);
        assert_eq!(styles(&found(&likes[1..], &[], &[Pop, Rock], NOW, 0)), [Pop, Rock], "none yet: the ones picked");
    }

    #[test]
    fn at_most_eight_the_most_played_this_month_first() {
        let likes: Vec<Mask> = Style::ALL.iter().flat_map(|style| vec![style.bit(); 20]).collect();
        let plays = [(Reggae.bit(), NOW - 10), (Reggae.bit(), NOW - 20), (Metal.bit(), NOW - 30), (Techno.bit(), NOW - 2 * MONTH)];
        let found = found(&likes, &plays, &[], NOW, 0);
        assert_eq!((found.len(), &styles(&found)[..2]), (8, &[Reggae, Metal][..]));
    }

    /// `each` plays of a style at an hour of each of `days` days.
    fn at(style: Style, hour: i64, days: i64, each: usize) -> Vec<(Mask, i64)> {
        (0..days).flat_map(|day| vec![(style.bit(), DAY - day * 86_400 + hour * 3_600); each]).collect()
    }

    #[test]
    fn a_time_of_day_needs_half_as_much_again_and_ten_days() {
        let likes = vec![HipHop.bit(); 20];
        let part = |plays: &[(Mask, i64)], offset| found(&likes, plays, &[], NOW, offset)[0].part;
        // Two of three in the morning, one of four at all.
        let more = [at(HipHop, 8, 24, 2), at(Rock, 8, 24, 1), at(Rock, 19, 24, 5)].concat();
        assert_eq!(part(&more, 0), Some("morning"));
        assert_eq!(part(&more, 6 * 60), Some("afternoon"), "the hours are the listener's");
        let few = [at(HipHop, 8, 9, 2), at(Rock, 8, 9, 1), at(Rock, 19, 9, 5)].concat();
        assert_eq!(part(&few, 0), None, "nine days");
        let little = [at(HipHop, 23, 24, 5), at(Rock, 23, 24, 5), at(HipHop, 15, 24, 4), at(Rock, 15, 24, 6)].concat();
        assert_eq!(part(&little, 0), None, "1.1 times as often is not more");
    }

    #[test]
    fn the_small_hours_are_the_night_before() {
        assert_eq!(part_of(DAY + 2 * 3_600, 0), (3, part_of(DAY - 3_600, 0).1));
        assert_eq!(PARTS[part_of(DAY + 5 * 3_600, 0).0].1, "morning");
        assert_eq!(titled("morning drum & bass"), "Morning drum & bass");
    }
}
