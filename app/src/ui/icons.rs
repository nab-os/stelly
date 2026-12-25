//! Line icons, drawn inline rather than as emoji: the desktop webview and an
//! Android phone render the same codepoint as two different pictures, and a
//! map or a magnifier on a round button has to look like one on both.
//!
//! 24px grid, stroked with `currentColor`, so a button's colour is the icon's.
//! Sizing is the caller's, through CSS on `.icon`.

use dioxus::prelude::*;

fn stroked(body: Element) -> Element {
    rsx! {
        svg {
            class: "icon",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "2",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            {body}
        }
    }
}

fn filled(body: Element) -> Element {
    rsx! {
        svg {
            class: "icon",
            view_box: "0 0 24 24",
            fill: "currentColor",
            {body}
        }
    }
}

/// The map: the space drawn as a constellation, the Big Dipper, since the
/// map is stars joined by their nearest neighbours.
pub fn constellation() -> Element {
    stroked(rsx! {
        path {
            stroke_width: "1.25",
            d: "M3 20.5L7 16.5l4-1.5 2-5 6.5 1.5 1.5-6.5-6-1.5-2 6.5",
        }
        g { fill: "currentColor", stroke: "none",
            path { d: "M21 1.8l1 2.9 2.9 1-2.9 1-1 2.9-1-2.9-2.9-1 2.9-1z" }
            path { d: "M3 18l.8 1.9 1.9.8-1.9.8-.8 1.9-.8-1.9-1.9-.8 1.9-.8z" }
            circle { cx: "7", cy: "16.5", r: "1.4" }
            circle { cx: "11", cy: "15", r: "1.4" }
            circle { cx: "13", cy: "10", r: "1.8" }
            circle { cx: "19.5", cy: "11.5", r: "1.8" }
            circle { cx: "15", cy: "3.5", r: "1.5" }
        }
    })
}

pub fn search() -> Element {
    stroked(rsx! {
        circle { cx: "11", cy: "11", r: "7" }
        path { d: "M20 20l-4.2-4.2" }
    })
}

/// Three bars, the tracklist.
pub fn queue() -> Element {
    stroked(rsx! {
        path { d: "M4 6h16M4 12h16M4 18h16" }
    })
}

/// Lines with a plus beside them, what was added to the queue by hand.
pub fn added() -> Element {
    stroked(rsx! {
        path { d: "M4 6h12M4 12h12M4 18h7M18 15v6M15 18h6" }
    })
}

/// A chevron pointing down, at what opens below it.
pub fn chevron() -> Element {
    stroked(rsx! {
        path { d: "M6 9l6 6 6-6" }
    })
}

/// A speaker cabinet, where the sound comes out.
pub fn speaker() -> Element {
    stroked(rsx! {
        rect { x: "5", y: "2", width: "14", height: "20", rx: "2" }
        circle { cx: "12", cy: "14", r: "4" }
        path { d: "M12 6h.01" }
    })
}

pub fn volume(muted: bool) -> Element {
    stroked(rsx! {
        path { d: "M11 5L6 9H2v6h4l5 4V5z" }
        if muted {
            path { d: "M22 9l-6 6M16 9l6 6" }
        } else {
            path { d: "M15.5 8.5a5 5 0 0 1 0 7" }
            path { d: "M19 5a10 10 0 0 1 0 14" }
        }
    })
}

pub fn play() -> Element {
    filled(rsx! {
        path { d: "M7 4.5v15a1 1 0 0 0 1.5.86l12.5-7.5a1 1 0 0 0 0-1.72L8.5 3.64A1 1 0 0 0 7 4.5z" }
    })
}

pub fn pause() -> Element {
    filled(rsx! {
        rect { x: "6", y: "4", width: "4", height: "16", rx: "1" }
        rect { x: "14", y: "4", width: "4", height: "16", rx: "1" }
    })
}

pub fn previous() -> Element {
    filled(rsx! {
        path { d: "M19 5.5v13a1 1 0 0 1-1.55.83L8 13v6H6V5h2v6l9.45-6.33A1 1 0 0 1 19 5.5z" }
    })
}

pub fn next() -> Element {
    filled(rsx! {
        path { d: "M5 5.5v13a1 1 0 0 0 1.55.83L16 13v6h2V5h-2v6L6.55 4.67A1 1 0 0 0 5 5.5z" }
    })
}

/// Discover's: a compass.
pub fn compass() -> Element {
    stroked(rsx! {
        circle { cx: "12", cy: "12", r: "9" }
        path { d: "M15.5 8.5l-2 5-5 2 2-5z" }
    })
}

pub fn back() -> Element {
    stroked(rsx! {
        path { d: "M19 12H5M12 19l-7-7 7-7" }
    })
}

pub fn close() -> Element {
    stroked(rsx! {
        path { d: "M18 6L6 18M6 6l12 12" }
    })
}

/// A pushpin, a track pinned where it is. Stroked; a pinned one's is
/// filled through CSS.
pub fn pin() -> Element {
    stroked(rsx! {
        path { d: "M12 17v5" }
        path { d: "M5 17h14v-1.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V6h1a2 2 0 0 0 0-4H8a2 2 0 0 0 0 4h1v4.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24Z" }
    })
}

/// A clock with the arrow running back, a recent search.
pub fn history() -> Element {
    stroked(rsx! {
        path { d: "M3 12a9 9 0 1 0 3-6.7L3 8" }
        path { d: "M3 3v5h5" }
        path { d: "M12 7v5l3 2" }
    })
}

/// Home, which is the favourites.
pub fn home() -> Element {
    stroked(rsx! {
        path { d: "M3 10.5L12 3l9 7.5" }
        path { d: "M5 9v11a1 1 0 0 0 1 1h4v-6h4v6h4a1 1 0 0 0 1-1V9" }
    })
}

/// A calendar with today marked, the new releases.
pub fn releases() -> Element {
    stroked(rsx! {
        rect { x: "3", y: "5", width: "18", height: "16", rx: "2" }
        path { d: "M3 10h18M8 3v4M16 3v4" }
        path { d: "M12 13l1 2 2 .3-1.5 1.4.4 2.1-1.9-1-1.9 1 .4-2.1L9 15.3l2-.3z" }
    })
}

pub fn heart(full: bool) -> Element {
    rsx! {
        svg {
            class: "icon",
            view_box: "0 0 24 24",
            fill: if full { "currentColor" } else { "none" },
            stroke: "currentColor",
            stroke_width: "2",
            stroke_linejoin: "round",
            path { d: "M20.8 4.6a5.5 5.5 0 0 0-7.8 0L12 5.7l-1-1.1a5.5 5.5 0 0 0-7.8 7.8l1 1.1L12 21.2l7.8-7.7 1-1.1a5.5 5.5 0 0 0 0-7.8z" }
        }
    }
}

pub fn settings() -> Element {
    stroked(rsx! {
        circle { cx: "12", cy: "12", r: "3" }
        path { d: "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" }
    })
}

/// A station's tuning: two faders.
pub fn faders() -> Element {
    stroked(rsx! {
        path { d: "M3 8h5M12 8h9M3 16h9M16 16h5" }
        rect { x: "8", y: "5", width: "4", height: "6", rx: "1" }
        rect { x: "12", y: "13", width: "4", height: "6", rx: "1" }
    })
}

/// The generate panel's own mark, on the phone's button that slides it in.
pub fn spark() -> Element {
    stroked(rsx! {
        path { d: "M12 3l1.9 5.8L20 11l-6.1 2.2L12 19l-1.9-5.8L4 11l6.1-2.2z" }
    })
}

pub fn grid() -> Element {
    stroked(rsx! {
        rect { x: "4", y: "4", width: "7", height: "7", rx: "1" }
        rect { x: "13", y: "4", width: "7", height: "7", rx: "1" }
        rect { x: "4", y: "13", width: "7", height: "7", rx: "1" }
        rect { x: "13", y: "13", width: "7", height: "7", rx: "1" }
    })
}

pub fn list() -> Element {
    stroked(rsx! {
        path { d: "M9 6h11M9 12h11M9 18h11" }
        circle { cx: "4.5", cy: "6", r: "1" }
        circle { cx: "4.5", cy: "12", r: "1" }
        circle { cx: "4.5", cy: "18", r: "1" }
    })
}

/// Round marks for artists, square for albums, taken in turn: one list with
/// every kind of thing in it.
pub fn mixed() -> Element {
    stroked(rsx! {
        g { fill: "currentColor", stroke: "none",
            circle { cx: "5", cy: "4.5", r: "2" }
            rect { x: "3", y: "7.5", width: "4", height: "4", rx: "0.5" }
            circle { cx: "5", cy: "14.5", r: "2" }
            rect { x: "3", y: "17.5", width: "4", height: "4", rx: "0.5" }
        }
        path { d: "M10 4.5h10M10 9.5h10M10 14.5h10M10 19.5h10" }
    })
}

/// The same marks as `mixed`, gathered by kind.
pub fn split() -> Element {
    stroked(rsx! {
        g { fill: "currentColor", stroke: "none",
            circle { cx: "5", cy: "3.5", r: "2" }
            circle { cx: "5", cy: "8.5", r: "2" }
            rect { x: "3", y: "13.5", width: "4", height: "4", rx: "0.5" }
            rect { x: "3", y: "18.5", width: "4", height: "4", rx: "0.5" }
        }
        path { d: "M10 3.5h10M10 8.5h10M10 15.5h10M10 20.5h10" }
    })
}

// The generate modes. Each draws its walk: the big dot is the seed track,
// the small ones what the walk picks.

/// Spokes from the seed to the closest few; the far one is left out.
pub fn neighbours() -> Element {
    stroked(rsx! {
        path { stroke_width: "1.5", d: "M12 12L6 7M12 12l6.5-3M12 12l-5 6M12 12l5 5" }
        g { fill: "currentColor", stroke: "none",
            circle { cx: "12", cy: "12", r: "2.6" }
            circle { cx: "6", cy: "7", r: "1.6" }
            circle { cx: "18.5", cy: "9", r: "1.6" }
            circle { cx: "7", cy: "18", r: "1.6" }
            circle { cx: "17", cy: "17", r: "1.6" }
        }
        circle { cx: "20.5", cy: "3", r: "1.1", stroke_width: "1.2" }
    })
}

/// A mix: one track handed to the next, the outgoing one going down as
/// the incoming one comes up, as a crossfader draws it.
pub fn mix() -> Element {
    stroked(rsx! {
        path { d: "M3 7h5l8 10h5M3 17h5l8-10h5" }
        g { fill: "currentColor", stroke: "none",
            circle { cx: "3", cy: "7", r: "2" }
            circle { cx: "21", cy: "17", r: "2" }
        }
    })
}

/// A record, its label and a groove: your sets, the top bar's way to them.
pub fn record() -> Element {
    stroked(rsx! {
        circle { cx: "12", cy: "12", r: "9" }
        circle { cx: "12", cy: "12", r: "2.5" }
        path { d: "M12 5.5a6.5 6.5 0 0 1 6.5 6.5" }
    })
}

/// Hop to the nearest, then the nearest from there, with nowhere in
/// particular to end.
pub fn radio() -> Element {
    stroked(rsx! {
        path { stroke_width: "1.5", d: "M4 18l4-6 5.5 3 1.5-7 5 3" }
        path { stroke_width: "1.5", d: "M18.6 7.6L20 11l-3.7.4" }
        g { fill: "currentColor", stroke: "none",
            circle { cx: "4", cy: "18", r: "2.6" }
            circle { cx: "8", cy: "12", r: "1.6" }
            circle { cx: "13.5", cy: "15", r: "1.6" }
            circle { cx: "15", cy: "8", r: "1.6" }
        }
    })
}

/// A microphone: one artist's own tracks, an artist radio.
pub fn artist() -> Element {
    stroked(rsx! {
        rect { x: "9", y: "3", width: "6", height: "11", rx: "3" }
        path { d: "M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21" }
    })
}

/// Out from a cluster of known dots, along a dashed way, to a place not
/// yet been, with a little in it.
pub fn excursion() -> Element {
    stroked(rsx! {
        g { fill: "currentColor", stroke: "none",
            circle { cx: "4.5", cy: "19", r: "2.4" }
            circle { cx: "8.6", cy: "20.2", r: "1.2" }
            circle { cx: "4", cy: "14.4", r: "1.2" }
        }
        path { stroke_width: "1.5", stroke_dasharray: "2 2.4", d: "M8.5 16.5c1.5-5.5 4.2-8.4 7.4-9.4" }
        circle { stroke_width: "1.5", cx: "18", cy: "6.5", r: "4" }
        g { fill: "currentColor", stroke: "none",
            circle { cx: "16.9", cy: "5.7", r: "1" }
            circle { cx: "19.3", cy: "7.6", r: "1" }
        }
    })
}

/// From A to a hollow B, in even steps.
pub fn path() -> Element {
    stroked(rsx! {
        path { stroke_width: "1.5", d: "M5 19C5 13.4 14 12.3 17.5 8.5" }
        g { fill: "currentColor", stroke: "none",
            circle { cx: "5", cy: "19", r: "2.6" }
            circle { cx: "7.2", cy: "14.8", r: "1.4" }
            circle { cx: "12", cy: "12", r: "1.4" }
            circle { cx: "16.8", cy: "9.2", r: "1.4" }
        }
        circle { cx: "19", cy: "5", r: "2.4", stroke_width: "1.75" }
    })
}

/// A trail leaving the seed and bending towards a phrase.
pub fn drift() -> Element {
    stroked(rsx! {
        g { fill: "currentColor", stroke: "none",
            circle { cx: "5", cy: "19", r: "2.6" }
            circle { cx: "6", cy: "14", r: "1.1" }
            circle { cx: "8.1", cy: "11.4", r: "1.1" }
            circle { cx: "11.2", cy: "10", r: "1.1" }
        }
        path {
            stroke_width: "1.75",
            d: "M14 3h6a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2h-4l-3 2.5V10a2 2 0 0 1-1-1.7V5a2 2 0 0 1 2-2z",
        }
    })
}

/// A phrase and the tracks that gather under it, with no seed to start from.
/// A wave climbing: down, up, down, and up higher, a dot where it ends.
pub fn wave() -> Element {
    stroked(rsx! {
        path { stroke_width: "1.5", d: "M2 19c2.5 0 3.5-9 6-9s3 5 5.5 5 3.5-10 6-10" }
        g { fill: "currentColor", stroke: "none",
            circle { cx: "2.6", cy: "19", r: "1.6" }
            circle { cx: "19.5", cy: "5", r: "2.4" }
        }
    })
}

pub fn mood() -> Element {
    stroked(rsx! {
        path {
            stroke_width: "1.75",
            d: "M10 3H4a2 2 0 0 0-2 2v3a2 2 0 0 0 2 2h4l3 2.5V10a2 2 0 0 0 1-1.7V5a2 2 0 0 0-2-2z",
        }
        g { fill: "currentColor", stroke: "none",
            circle { cx: "14.5", cy: "15.5", r: "1.6" }
            circle { cx: "19", cy: "13.5", r: "1.6" }
            circle { cx: "20", cy: "19", r: "1.6" }
            circle { cx: "15", cy: "20.5", r: "1.6" }
        }
    })
}

/// A dot sounding out both ways: what plays now, Live.
pub fn live() -> Element {
    stroked(rsx! {
        circle { cx: "12", cy: "12", r: "3" }
        path { d: "M6.3 6.3a8 8 0 0 0 0 11.4M17.7 6.3a8 8 0 0 1 0 11.4" }
    })
}

/// A plus: add it.
pub fn plus() -> Element {
    stroked(rsx! {
        path { d: "M12 5v14M5 12h14" }
    })
}

/// Done, for a pipeline step with nothing left to do.
pub fn check() -> Element {
    stroked(rsx! {
        path { d: "M5 12.5l4.5 4.5L19 7.5" }
    })
}

pub fn stop() -> Element {
    filled(rsx! {
        rect { x: "6", y: "6", width: "12", height: "12", rx: "2" }
    })
}

/// The server this device talks to.
pub fn server() -> Element {
    stroked(rsx! {
        rect { x: "3", y: "4", width: "18", height: "7", rx: "2" }
        rect { x: "3", y: "13", width: "18", height: "7", rx: "2" }
        path { d: "M7 7.5h.01M7 16.5h.01" }
    })
}

/// Crawl: outward from the favourites, artist to similar artist.
pub fn crawl() -> Element {
    stroked(rsx! {
        circle { cx: "12", cy: "12", r: "2.5" }
        circle { cx: "4.5", cy: "5.5", r: "1.5" }
        circle { cx: "19.5", cy: "6.5", r: "1.5" }
        circle { cx: "18", cy: "19", r: "1.5" }
        circle { cx: "5", cy: "18.5", r: "1.5" }
        path { d: "M10.2 10.3L5.6 6.6M13.9 10.6l4.4-3.2M13.8 13.9l3.2 4M10.1 13.7l-4 3.8" }
    })
}

/// Analyse: listening to the audio.
pub fn waveform() -> Element {
    stroked(rsx! {
        path { d: "M3 12h1M7 8v8M11 4v16M15 7v10M19 10v4M21 12h0" }
    })
}

/// Build space: the vectors assembled into one block.
/// Two of the same, overlapping: tracks that are one recording.
pub fn twins() -> Element {
    stroked(rsx! {
        circle { cx: "9", cy: "12", r: "6" }
        circle { cx: "15", cy: "12", r: "6" }
    })
}

pub fn cube() -> Element {
    stroked(rsx! {
        path { d: "M12 2.5l8.5 4.75v9.5L12 21.5l-8.5-4.75v-9.5z" }
        path { d: "M3.5 7.25L12 12l8.5-4.75M12 12v9.5" }
    })
}

/// The title bar's window buttons, finer than the rest so they read as the
/// window's rather than the app's.
pub fn window_minimize() -> Element {
    window_glyph(rsx! { path { d: "M6 12h12" } })
}

pub fn window_maximize() -> Element {
    window_glyph(rsx! { rect { x: "6", y: "6", width: "12", height: "12", rx: "1.5" } })
}

/// Two windows, one behind the other: back to the size it was.
pub fn window_restore() -> Element {
    window_glyph(rsx! {
        rect { x: "5", y: "9", width: "10", height: "10", rx: "1.5" }
        path { d: "M9 9V6.5A1.5 1.5 0 0 1 10.5 5h7A1.5 1.5 0 0 1 19 6.5v7a1.5 1.5 0 0 1-1.5 1.5H15" }
    })
}

pub fn window_close() -> Element {
    window_glyph(rsx! { path { d: "M7 7l10 10M17 7L7 17" } })
}

fn window_glyph(body: Element) -> Element {
    rsx! {
        svg {
            class: "icon",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.5",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            {body}
        }
    }
}
