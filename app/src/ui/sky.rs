//! Why a track is suggested, drawn: where it is on the map, and a line to
//! each track you like or play that it sounds close to.
//!
//! Laid out in hundredths of the plate rather than pixels, so it fills
//! whatever room a phone or a laptop gives it.

use crate::api::Suggestion;
use dioxus::prelude::*;

/// How near the edge a named track may be, hundredths: its name has to fit.
const MARGIN: f64 = 16.0;

/// A named track on the plate.
#[derive(Clone, Debug, PartialEq)]
pub struct Star {
    pub x: f64,
    pub y: f64,
    pub name: String,
    /// Its name under it rather than over.
    pub below: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Laid {
    pub me: Star,
    pub near: Vec<Star>,
    pub around: Vec<(f64, f64)>,
}

/// From the map's places to the plate's: `points` between the margins, each
/// way on its own. All in one place, or one alone, in the middle.
pub fn fit(points: &[(f32, f32)]) -> impl Fn((f32, f32)) -> (f64, f64) {
    let ends = |of: fn(&(f32, f32)) -> f32| points.iter().map(of).fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), v| (low.min(v), high.max(v)));
    let (x, y) = (ends(|at| at.0), ends(|at| at.1));
    let along = |v: f32, (low, high): (f32, f32)| {
        let wide = f64::from(high - low);
        if wide < 1e-4 {
            // Its own scale is not known: what is around spreads as the map
            // does, a unit to half the plate.
            return 50.0 + f64::from(v - low) * 50.0;
        }
        MARGIN + f64::from(v - low) / wide * (100.0 - 2.0 * MARGIN)
    };
    // Up on the map is up here.
    move |(px, py)| (along(px, x), 100.0 - along(py, y))
}

/// Whether two names over stars so placed would run into each other.
fn collide(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 30.0 && (a.1 - b.1).abs() < 9.0
}

/// Where everything of `suggestion` goes; none when it is not on the map.
pub fn laid(suggestion: &Suggestion) -> Option<Laid> {
    let me = suggestion.track.x.zip(suggestion.track.y)?;
    let near: Vec<((f32, f32), &str)> = suggestion.near.iter().filter_map(|near| Some((near.at?, near.title.as_str()))).collect();
    let points: Vec<(f32, f32)> = std::iter::once(me).chain(near.iter().map(|(at, _)| *at)).collect();
    let place = fit(&points);
    // The track's own name first, under it, or over it with a star right
    // there; each other over its star, or under it where a name is already.
    let (x, y) = place(me);
    let below = !near.iter().any(|(at, _)| {
        let (nx, ny) = place(*at);
        (nx - x).abs() < 18.0 && (0.0..18.0).contains(&(ny - y))
    });
    let mut names = vec![(x, if below { y + 7.0 } else { y - 7.0 })];
    let me = Star { x, y, name: suggestion.track.title.clone(), below };
    let near = near
        .into_iter()
        .map(|(at, name)| {
            let (x, y) = place(at);
            let over = (x, y - 7.0);
            let below = y < 14.0 || names.iter().any(|&taken| collide(taken, over));
            names.push(if below { (x, y + 7.0) } else { over });
            Star { x, y, name: name.to_string(), below }
        })
        .collect();
    let inside = |&(x, y): &(f64, f64)| (1.0..=99.0).contains(&x) && (1.0..=99.0).contains(&y);
    let around = suggestion.around.iter().map(|&at| place(at)).filter(inside).collect();
    Some(Laid { me, near, around })
}

#[component]
pub fn Sky(suggestion: Suggestion) -> Element {
    let Some(laid) = laid(&suggestion) else {
        return rsx! {};
    };
    let names: Vec<&str> = laid.near.iter().map(|star| star.name.as_str()).collect();
    let said = if names.is_empty() {
        format!("{} on the map", laid.me.name)
    } else {
        format!("{} on the map, close to {}", laid.me.name, names.join(", "))
    };
    rsx! {
        div { class: "dig-sky", role: "img", "aria-label": "{said}",
            for (i, (x, y)) in laid.around.iter().enumerate() {
                span { key: "{i}", class: "sky-dust", style: "left: {x:.2}%; top: {y:.2}%;" }
            }
            svg { view_box: "0 0 100 100", preserve_aspect_ratio: "none", "aria-hidden": "true",
                for (i, star) in laid.near.iter().enumerate() {
                    line { key: "{i}", x1: "{star.x:.2}", y1: "{star.y:.2}", x2: "{laid.me.x:.2}", y2: "{laid.me.y:.2}" }
                }
            }
            for (i, star) in laid.near.iter().enumerate() {
                span { key: "{i}", class: if star.below { "sky-star below" } else { "sky-star" }, style: "left: {star.x:.2}%; top: {star.y:.2}%;",
                    span { class: "sky-name ellipsis", "{star.name}" }
                }
            }
            span { class: if laid.me.below { "sky-star me below" } else { "sky-star me" }, style: "left: {laid.me.x:.2}%; top: {laid.me.y:.2}%;",
                span { class: "sky-name ellipsis", "{laid.me.name}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Neighbour, TrackMeta, Why};

    fn suggestion(me: Option<(f32, f32)>, near: &[(f32, f32)]) -> Suggestion {
        Suggestion {
            track: TrackMeta { title: "Harbour lights".into(), x: me.map(|at| at.0), y: me.map(|at| at.1), ..TrackMeta::default() },
            why: Why::Sounds,
            from: 0.0,
            until: 30.0,
            seconds: None,
            bpm: None,
            camelot: None,
            drop: false,
            near: near.iter().map(|&at| Neighbour { title: "near".into(), at: Some(at), ..Neighbour::default() }).collect(),
            around: vec![(0.0, 0.0), (900.0, 0.0)],
        }
    }

    #[test]
    fn everything_named_is_well_inside() {
        let laid = laid(&suggestion(Some((3.0, 4.0)), &[(-2.0, 9.0), (8.0, 1.0), (3.1, 4.1)])).unwrap();
        for star in laid.near.iter().chain([&laid.me]) {
            assert!((MARGIN - 0.01..=100.0 - MARGIN + 0.01).contains(&star.x) && (MARGIN - 0.01..=100.0 - MARGIN + 0.01).contains(&star.y), "{star:?}");
        }
        assert_eq!(laid.around.len(), 1, "what falls outside is left out");
        // Higher on the map is higher here.
        assert!(laid.near[0].y < laid.me.y);
    }

    #[test]
    fn names_that_would_run_into_each_other_go_under() {
        let laid = laid(&suggestion(Some((0.0, 0.0)), &[(10.0, 10.0), (10.1, 10.0), (0.0, 10.0)])).unwrap();
        assert_ne!(laid.near[0].below, laid.near[1].below);
    }

    #[test]
    fn its_own_name_goes_over_with_a_star_right_under() {
        assert!(!laid(&suggestion(Some((0.0, 1.0)), &[(0.1, 0.0), (9.0, 9.0)])).unwrap().me.below);
        assert!(laid(&suggestion(Some((0.0, 0.0)), &[(0.1, 9.0), (9.0, 9.0)])).unwrap().me.below);
    }

    #[test]
    fn one_alone_is_in_the_middle_and_none_is_no_sky() {
        let alone = laid(&suggestion(Some((7.0, 7.0)), &[])).unwrap();
        assert_eq!((alone.me.x, alone.me.y, alone.near.len()), (50.0, 50.0, 0));
        assert_eq!(laid(&suggestion(None, &[(1.0, 1.0)])), None);
    }
}
