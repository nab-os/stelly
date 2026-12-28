//! A set's copy on this device, as the app shows it: how it stands, the
//! button that makes or drops it, and the keeping of it up to date. What a
//! copy is, and how it plays, is `crate::offline`'s.

use super::generate::failure;
use crate::backend::backend;
use crate::offline;
use crate::session::Playing;
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::api::SetSummary;
use stelly_core::checklist::{checklist, Check, Item, Mark};
use stelly_core::sets::{render_runs, SetDoc};

/// What is under way or went wrong for a set: with nothing here, a set
/// either has its copy or none.
#[derive(Clone, Debug, PartialEq)]
pub enum Doing {
    Getting(f32),
    Failed(String),
}

static DOING: GlobalSignal<HashMap<i64, Doing>> = Signal::global(HashMap::new);
/// Bumped whenever a copy is made or dropped, for what shows them.
static CHANGED: GlobalSignal<u64> = Signal::global(|| 0);

/// How often the copies are looked at for sets edited since.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Where a set's copy stands, as the last item of its checklist: `kept`,
/// how many of its tracks the copy holds, of how many.
fn item(kept: Option<(usize, usize)>, doing: Option<&Doing>) -> Item {
    let (mark, words) = match (doing, kept) {
        // One there already still plays while the new one comes.
        (Some(Doing::Getting(share)), _) => (Mark::Waiting, format!("copying to this device {:.0}%", (share * 100.0).floor())),
        (Some(Doing::Failed(_)), _) => (Mark::Todo, "the offline copy failed".to_string()),
        (None, Some((there, all))) if there < all => (Mark::Todo, format!("only {there} of {all} tracks play offline")),
        (None, Some(_)) => (Mark::Done, "plays offline".to_string()),
        // Not something left to do: a set plays without one.
        (None, None) => (Mark::Unavailable, "no offline copy".to_string()),
    };
    Item { check: Check::Offline, mark, words }
}

/// Set `summary`'s checklist with this device's copy in it, which the
/// server does not know of.
pub fn with_copy(summary: &SetSummary) -> Vec<Item> {
    let _ = CHANGED();
    let doing = DOING.read();
    checklist(summary)
        .into_iter()
        .map(|each| if each.check == Check::Offline { item(offline::of(summary.id).map(|copy| copy.holds()), doing.get(&summary.id)) } else { each })
        .collect()
}

/// Make set `id`'s copy, or bring it up to date.
fn get(id: i64) {
    if matches!(DOING.peek().get(&id), Some(Doing::Getting(_))) {
        return;
    }
    DOING.write().insert(id, Doing::Getting(0.0));
    spawn_forever(async move {
        let got = async {
            let doc = backend().set(id).await?;
            // The whole set, whatever the clock says it has got to.
            let pieces = super::sets::pieces_of(&doc, render_runs(&doc)).await;
            offline::keep(Playing::of(&doc), doc, pieces, |share| {
                // A hundredth at a time: each step redraws what shows it.
                let moved = !matches!(DOING.peek().get(&id), Some(Doing::Getting(was)) if share - was < 0.01);
                if moved {
                    DOING.write().insert(id, Doing::Getting(share));
                }
            })
            .await
        }
        .await;
        match got {
            Ok(()) => DOING.write().remove(&id),
            Err(err) => DOING.write().insert(id, Doing::Failed(failure(&err))),
        };
        *CHANGED.write() += 1;
    });
}

/// "570 MB", as a copy's size is said.
fn size_words(bytes: u64) -> String {
    match bytes as f64 / 1e6 {
        mb if mb >= 1000.0 => format!("{:.1} GB", mb / 1000.0),
        mb => format!("{mb:.0} MB"),
    }
}

/// What a copy holding `there` of a set's `all` tracks plays with no server.
fn copy_words((there, all): (usize, usize)) -> String {
    if there < all {
        format!("only {there} of {all} tracks play with no network")
    } else {
        format!("{all} tracks · plays with no network")
    }
}

/// Ready's button for the copy: make one once the set is `rendered`, or drop
/// the one there is, saying what it takes.
#[component]
pub fn CopyButton(id: i64, rendered: bool) -> Element {
    let _ = CHANGED();
    let doing = DOING.read().get(&id).cloned();
    let kept = offline::of(id);
    rsx! {
        match (doing, kept) {
            (Some(Doing::Getting(_)), _) => rsx! {},
            (Some(Doing::Failed(why)), _) => rsx! {
                span { class: "error", "{why}" }
                button { class: "chip", onclick: move |_| get(id), "try again" }
            },
            (None, Some(kept)) => rsx! {
                button {
                    class: "chip",
                    title: "drop the copy from this device: the set itself stays",
                    onclick: move |_| {
                        if let Err(err) = offline::remove(id) {
                            DOING.write().insert(id, Doing::Failed(failure(&err)));
                        }
                        *CHANGED.write() += 1;
                    },
                    "remove · {size_words(kept.bytes())}"
                }
            },
            (None, None) => rsx! {
                button {
                    class: "chip",
                    disabled: !rendered,
                    title: if rendered { "download the set, to play it with no network" } else { "once the set is rendered" },
                    onclick: move |_| get(id),
                    "keep a copy here"
                }
            },
        }
    }
}

/// Whether the set as the server has it, `doc`, plays as the one kept: not
/// edited, and what the server knows of its tracks still the same.
fn same(doc: &SetDoc, kept: &SetDoc) -> bool {
    (doc.revision, &doc.gone, &doc.music) == (kept.revision, &kept.gone, &kept.music)
}

/// Keeps the copies up to date while the app runs: a set edited since its
/// copy was made, or not all in it, gets a new one as soon as it is
/// rendered, only the runs it lacks fetched, and a set deleted lets its copy
/// go.
#[component]
pub fn OfflineKeeper() -> Element {
    use_future(move || async move {
        loop {
            tokio::time::sleep(LOOK_EVERY).await;
            let kept = offline::all();
            if kept.is_empty() {
                continue;
            }
            // With no server there is nothing to compare with, and a copy
            // is what is left.
            let Ok(sets) = backend().sets().await else { continue };
            for copy in kept {
                let id = copy.doc.id;
                match sets.iter().find(|set| set.id == id) {
                    None => {
                        let _ = offline::remove(id);
                        *CHANGED.write() += 1;
                    }
                    Some(set) if set.render.is_some_and(|done| done >= 1.0) && !DOING.peek().contains_key(&id) => {
                        if backend().set(id).await.is_ok_and(|doc| !copy.is_whole() || !same(&doc, &copy.doc)) {
                            get(id);
                        }
                    }
                    Some(_) => {}
                }
            }
        }
    });
    rsx! {}
}

/// In place of the sets list when the server can't be reached: the sets that
/// play all the same.
#[component]
pub fn KeptSets() -> Element {
    let _ = CHANGED();
    let kept = offline::all();
    if kept.is_empty() {
        return rsx! {};
    }
    rsx! {
        h3 { class: "shelf-head", "On this device" }
        ul { class: "list",
            for copy in kept {
                li { key: "{copy.doc.id}", class: "set-item",
                    div { class: "row",
                        div { class: "set-open",
                            span { class: "title ellipsis", "{copy.doc.name}" }
                            span { class: "muted set-size", "{copy_words(copy.holds())}" }
                        }
                    }
                    div { class: "actions",
                        super::sets::StartButton { id: copy.doc.id, name: copy.doc.name.clone(), primary: false }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::checklist::all_done;

    #[test]
    fn a_copy_is_optional_until_it_is_asked_for() {
        assert!(all_done(&[item(None, None)]), "a set is ready without one");
        assert_eq!(item(Some((8, 8)), None).words, "plays offline");
        let part = item(Some((60, 105)), None);
        assert_eq!((part.mark, part.words.as_str()), (Mark::Todo, "only 60 of 105 tracks play offline"));
        assert_eq!(copy_words((60, 105)), "only 60 of 105 tracks play with no network");
        let getting = item(Some((8, 8)), Some(&Doing::Getting(0.437)));
        assert_eq!((getting.mark, getting.words.as_str()), (Mark::Waiting, "copying to this device 43%"));
        assert_eq!(item(None, Some(&Doing::Failed("x".into()))).mark, Mark::Todo);
        assert_eq!(size_words(571_400_000), "571 MB");
        assert_eq!(size_words(1_240_000_000), "1.2 GB");
    }
}
