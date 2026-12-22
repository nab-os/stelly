//! Which styles a track is, and which a set keeps to.
//!
//! A track's are told from its sound: a small model over CLAP's audio
//! embedding, taught by the genres a large library's albums are filed under
//! (`bench/train_styles.py`), which hears past what one album is filed as.
//! Scores a track against its neighbours alone, a night of good transitions
//! wanders from techno to rap to metal one fair step at a time; what a set
//! keeps to is what holds it together, see `draft`.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use stelly_core::sets::{Curve, SetDoc};
use stelly_core::styles::{groups, mask, named, Mask, SetStyles, Style, StylesFrom};

const DIMS: usize = 512;
/// The styles, and spoken word last, which no set is of.
const CLASSES: usize = Style::ALL.len() + 1;
/// How much of its likeliest style's share a style must have to be one of a
/// track's: a real part of it, not a trace.
const SHARE: f32 = 0.2;

static BYTES: &[u8] = include_bytes!("pipeline/styles.bin");

struct Model {
    mean: Vec<f32>,
    /// A row a dimension, the last the bias, of one a class.
    weights: Vec<[f32; CLASSES]>,
    least: [f32; CLASSES],
}

fn model() -> &'static Model {
    static MODEL: OnceLock<Model> = OnceLock::new();
    MODEL.get_or_init(|| {
        let numbers: Vec<f32> = BYTES.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        assert_eq!(numbers.len(), DIMS + (DIMS + 2) * CLASSES, "styles.bin is not of these styles");
        let row = |at: usize| -> [f32; CLASSES] { numbers[at..at + CLASSES].try_into().expect("a row") };
        Model {
            mean: numbers[..DIMS].to_vec(),
            weights: (0..=DIMS).map(|i| row(DIMS + i * CLASSES)).collect(),
            least: row(DIMS + (DIMS + 1) * CLASSES),
        }
    })
}

/// The styles of every track of a space, by id, those there is nothing to
/// hear by left out: `clap` row by row, `dims` long, as `ids`. A second or
/// so for a large library on one core, so over all of them.
pub fn of_all(ids: &[i64], clap: &[f32], dims: usize) -> HashMap<i64, Mask> {
    if dims != DIMS || clap.len() < ids.len() * DIMS {
        return HashMap::new();
    }
    let share = ids.len().div_ceil(std::thread::available_parallelism().map_or(1, usize::from)).max(1);
    std::thread::scope(|scope| {
        let parts: Vec<_> = ids
            .chunks(share)
            .zip(clap.chunks(share * DIMS))
            .map(|(ids, clap)| scope.spawn(move || ids.iter().zip(clap.chunks_exact(DIMS)).filter_map(|(&id, clap)| Some((id, of(clap)?))).collect::<Vec<_>>()))
            .collect();
        parts.into_iter().flat_map(|part| part.join().expect("a style worker")).collect()
    })
}

/// The styles of a track with CLAP audio embedding `clap`: none for one that
/// is talk, or of no style it is sure of; `None` when there is nothing to
/// hear it by.
fn of(clap: &[f32]) -> Option<Mask> {
    if clap.len() != DIMS {
        return None;
    }
    let norm = clap.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm < 1e-6 || !norm.is_finite() {
        return None;
    }
    let model = model();
    let mut scores = model.weights[DIMS];
    for ((value, mean), row) in clap.iter().zip(&model.mean).zip(&model.weights) {
        let value = value / norm - mean;
        for (score, weight) in scores.iter_mut().zip(row) {
            *score += value * weight;
        }
    }
    let top = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    scores.iter_mut().for_each(|score| *score = (*score - top).exp());
    let sum: f32 = scores.iter().sum();
    let most = 1.0 / sum;
    let is = |class: usize| scores[class] / sum >= model.least[class].max(SHARE * most);
    if is(CLASSES - 1) {
        return Some(0);
    }
    Some(mask(&Style::ALL.into_iter().filter(|&style| is(style as usize)).collect::<Vec<_>>()))
}

/// How many styles a set is given by its tracks at most, and the least part
/// of them each must be, and must add.
const FROM_TRACKS: usize = 3;
const PART: f64 = 0.2;
/// The part of the tracks after which no other style is looked for.
const ENOUGH: f64 = 0.85;

/// The fewest styles that `tracks` are of, the one most are of first: a
/// single odd track among many adds none, and stays where it is all the same.
fn of_tracks(tracks: &[Mask]) -> Vec<Style> {
    let heard: Vec<Mask> = tracks.iter().copied().filter(|&styles| styles != 0).collect();
    let least = (heard.len() as f64 * PART).ceil().max(if heard.len() > 3 { 2.0 } else { 1.0 }) as usize;
    let mut chosen = Vec::new();
    let mut left = heard.clone();
    while chosen.len() < FROM_TRACKS && left.len() as f64 > heard.len() as f64 * (1.0 - ENOUGH) {
        let count = |style: Style, among: &[Mask]| among.iter().filter(|&&styles| styles & style.bit() != 0).count();
        // Of as many of those left, the one more of all are.
        let Some(best) = Style::ALL.into_iter().filter(|style| !chosen.contains(style)).max_by_key(|&style| (count(style, &left), count(style, &heard), std::cmp::Reverse(style as usize))) else { break };
        if count(best, &left) < least {
            break;
        }
        chosen.push(best);
        left.retain(|styles| styles & best.bit() == 0);
    }
    chosen
}

/// How many tracks of dance music, all night, are enough to go by.
const LASTS: usize = 200;

/// The style with the most tracks for the whole night along `curve`, of the
/// family with the most: a library mostly of house, techno and trance has
/// more pop than any one of them. Counted where each has the fewest. Dance
/// music, where there is `LASTS` of it, comes before a larger family: these
/// are sets to mix, and a library's quiet pop is of every kind.
fn most_along(curve: &Curve, tracks: &HashMap<i64, Mask>, energies: &HashMap<i64, f32>) -> Option<Style> {
    let along: Vec<f32> = (0..=8).map(|i| curve.at(i as f32 / 8.0)).collect();
    let near: Vec<(f32, Mask)> = tracks.iter().filter_map(|(id, &styles)| Some((*energies.get(id)?, styles))).collect();
    let least = |of: Mask| along.iter().map(|wanted| near.iter().filter(|(e, styles)| styles & of != 0 && (wanted - e).abs() <= 0.1).count()).min().unwrap_or(0);
    let family = |style: Style| least(mask(&Style::ALL.into_iter().filter(|&other| groups(&[style, other]).len() == 1).collect::<Vec<_>>()));
    Style::ALL
        .into_iter()
        .map(|style| (family(style), least(style.bit()), style))
        .filter(|&(_, own, _)| own > 0)
        .max_by_key(|&(family, own, style)| (family >= LASTS && groups(&[Style::Dance, style]).len() == 1, family, own))
        .map(|(_, _, style)| style)
}

/// What set `doc` keeps to: what the person picked, else what its vibe
/// names, else what their tracks and `sources`' are, else what it was last
/// built of, else what the library has most of for its curve, by `energies`,
/// asked for only then.
/// No styles at all, when they picked none, is anything goes.
pub fn choose(
    doc: &SetDoc,
    tracks: &HashMap<i64, Mask>,
    sources: &[(u8, Vec<i64>)],
    energies: &dyn Fn() -> HashMap<i64, f32>,
) -> SetStyles {
    // With no way to tell one from another, anything goes.
    if tracks.is_empty() {
        return SetStyles::default();
    }
    if let Some(styles) = &doc.styles {
        return SetStyles { styles: styles.clone(), from: StylesFrom::Picked };
    }
    let vibe = doc.vibe.as_ref().map(|vibe| named(&vibe.words)).unwrap_or_default();
    if !vibe.is_empty() {
        return SetStyles { styles: vibe, from: StylesFrom::Vibe };
    }
    let own: HashSet<i64> = doc.tracks.iter().filter(|row| row.mine).map(|row| row.id).chain(doc.crate_tracks.iter().map(|entry| entry.track)).collect();
    let mut says: Vec<Mask> = own.iter().filter_map(|id| tracks.get(id)).copied().collect();
    // An artist or album is worth the few tracks taken of it, each of the
    // styles most of theirs are.
    for (count, ids) in sources {
        let theirs: Vec<Mask> = ids.iter().filter_map(|id| tracks.get(id)).copied().collect();
        let mostly = Style::ALL.into_iter().filter(|style| theirs.iter().filter(|&&styles| styles & style.bit() != 0).count() * 2 > theirs.len());
        let mostly = mask(&mostly.collect::<Vec<_>>());
        says.extend(std::iter::repeat_n(mostly, usize::from(*count)));
    }
    let styles = of_tracks(&says);
    if !styles.is_empty() {
        return SetStyles { styles, from: StylesFrom::Tracks };
    }
    let rows: Vec<Mask> = doc.tracks.iter().filter_map(|row| tracks.get(&row.id)).copied().collect();
    let styles = of_tracks(&rows);
    if !styles.is_empty() {
        return SetStyles { styles, from: StylesFrom::Built };
    }
    let most = doc.curve.as_ref().and_then(|curve| most_along(curve, tracks, &energies()));
    SetStyles { styles: most.into_iter().collect(), from: StylesFrom::Library }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::sets::{CrateEntry, SetTrack, Shape, Vibe};
    use Style::*;

    #[test]
    fn the_model_is_whole_and_sure_of_nothing_it_cannot_hear() {
        assert!(model().weights.iter().flatten().chain(&model().mean).all(|v| v.is_finite()));
        assert!(model().least.iter().all(|least| (0.0..1.0).contains(least)));
        assert_eq!(of(&[0.0; DIMS]), None);
        assert_eq!(of(&[1.0; 8]), None);
        // Along a style's own weights, a track is that style.
        for style in Style::ALL {
            let clap: Vec<f32> = (0..DIMS).map(|i| model().mean[i] + model().weights[i][style as usize] * 0.05).collect();
            assert!(of(&clap).unwrap() & style.bit() != 0, "{style:?}");
        }
    }

    #[test]
    fn a_sets_tracks_say_its_styles_and_an_odd_one_does_not() {
        let techno = mask(&[Techno, Trance]);
        assert_eq!(of_tracks(&[techno, techno, mask(&[Trance]), techno, mask(&[HipHop])]), [Trance]);
        let half = [mask(&[HipHop]), mask(&[HipHop]), mask(&[Metal]), mask(&[Metal])];
        assert_eq!(of_tracks(&half), [HipHop, Metal]);
        assert_eq!(of_tracks(&[mask(&[Jazz])]), [Jazz]);
        assert_eq!(of_tracks(&[0, 0]), []);
        assert_eq!(of_tracks(&[]), []);
    }

    #[test]
    fn a_set_with_nothing_in_it_is_of_the_librarys_largest_family() {
        let of = [mask(&[House]), mask(&[House]), mask(&[Techno]), mask(&[Trance]), mask(&[Trance]), mask(&[Trance]), mask(&[HipHop]), mask(&[HipHop]), mask(&[HipHop]), mask(&[HipHop])];
        let tracks: HashMap<i64, Mask> = (0..).zip(of).collect();
        let energies = (0..10).map(|id| (id, 0.6)).collect();
        let curve = Curve::preset(Shape::Steady);
        assert_eq!(most_along(&curve, &tracks, &energies), Some(Trance));
        assert_eq!(most_along(&curve, &tracks, &HashMap::new()), None);
    }

    #[test]
    fn what_the_person_says_comes_first() {
        let tracks: HashMap<i64, Mask> = [(1, mask(&[HipHop])), (2, mask(&[HipHop]))].into();
        let energies = || HashMap::from([(1, 0.6), (2, 0.6)]);
        let choose = |doc: &SetDoc| choose(doc, &tracks, &[], &energies);
        let mut doc = SetDoc { curve: Some(Curve::preset(Shape::Steady)), ..SetDoc::default() };
        assert_eq!(choose(&doc), SetStyles { styles: vec![HipHop], from: StylesFrom::Library });
        let built = SetDoc { tracks: vec![SetTrack { id: 1, open: true, ..SetTrack::default() }], ..doc.clone() };
        assert_eq!(choose(&built).from, StylesFrom::Built);
        doc.crate_tracks = vec![CrateEntry { track: 1, anchor: None }, CrateEntry { track: 2, anchor: None }];
        assert_eq!(choose(&doc).from, StylesFrom::Tracks);
        doc.vibe = Some(Vibe { words: vec!["dark techno".into()], strength: 0.5 });
        assert_eq!(choose(&doc), SetStyles { styles: vec![Techno], from: StylesFrom::Vibe });
        doc.styles = Some(vec![]);
        assert_eq!(choose(&doc), SetStyles { styles: vec![], from: StylesFrom::Picked }, "anything goes");
    }
}
