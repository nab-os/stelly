//! What this device remembers between runs, besides the pairing: the stream
//! quality, grid or list for each kind of page, whether mixed pages split
//! by kind, what to say about new releases, what was searched for, and
//! whether the tour has been shown.
//!
//! Its own file next to `server.json` rather than inside it: forgetting the
//! pairing should not also forget how the lists were laid out.

use super::library::{Grouping, TracksView, ViewKind};
use crate::client_data_dir;
use crate::catalogue::Quality;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// Every field defaults, so a file from an older build, or a hand-edited one
/// missing a key, still loads the rest.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Prefs {
    #[serde(deserialize_with = "quality")]
    pub quality: Option<Quality>,
    pub layouts: HashMap<ViewKind, TracksView>,
    /// Mixed views in one list, or split by kind.
    pub grouping: Grouping,
    /// Off stops asking GitHub about releases at all. `None` is on.
    pub release_checks: Option<bool>,
    /// The release whose notice was closed. Only that one: the next release
    /// is announced again.
    pub dismissed_release: Option<String>,
    /// Recent searches, newest first. See `search_history`.
    pub searches: Vec<String>,
    /// The tour has been through once, finished or skipped. Missing from a
    /// file written before there was a tour, and so shown once to everyone.
    pub toured: bool,
    /// The map draws every point, rather than thinning crowded patches into
    /// glowing groups.
    pub every_dot: bool,
    /// When the listener wants the plan in the DJ view to end, "HH:MM" local
    /// time, which the timeline measures it against. `None` when not set.
    pub end_at: Option<String>,
    /// The set every "+" adds to, see `working`. `None` until one is picked.
    #[serde(default)]
    pub working_set: Option<i64>,
    /// Discover plays the best 30 seconds of each track, not the whole.
    pub best_parts: bool,
    /// How loud this device was left, 0.0 to 1.0. `None` until it was first
    /// opened, and on a phone, whose own volume it is.
    pub volume: Option<f64>,
    /// What unmuting goes back to: the level it was last muted from here.
    pub unmuted: Option<f64>,
}

impl Prefs {
    fn path() -> PathBuf {
        client_data_dir().join("prefs.json")
    }

    /// Missing or unreadable is the same as never having changed anything.
    pub fn load() -> Self {
        std::fs::read(Self::path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// The stored quality, lossy if none.
    pub fn quality(&self) -> Quality {
        self.quality.unwrap_or_default()
    }

    pub fn checks_releases(&self) -> bool {
        self.release_checks.unwrap_or(true)
    }

    fn save(&self) -> anyhow::Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

/// Change one thing and write the file back. Read fresh each time, so two
/// settings changed from different screens cannot overwrite each other. A
/// failed write only costs the setting on the next start, so it is logged
/// rather than shown.
pub fn update(change: impl FnOnce(&mut Prefs)) {
    let mut prefs = Prefs::load();
    change(&mut prefs);
    if let Err(err) = prefs.save() {
        eprintln!("could not save preferences: {err:#}");
    }
}

/// A quality by name. Anything else is none, rather than a file that fails
/// to load and takes every other preference with it.
fn quality<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Quality>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::String(name) => name.parse().ok(),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_json() {
        let mut prefs = Prefs {
            quality: Some(Quality::Lossless),
            ..Prefs::default()
        };
        prefs.layouts.insert(ViewKind::Mixed, TracksView::List);
        prefs.layouts.insert(ViewKind::Artist, TracksView::Grid);
        prefs.grouping = Grouping::Split;

        let text = serde_json::to_string(&prefs).unwrap();
        assert_eq!(serde_json::from_str::<Prefs>(&text).unwrap(), prefs);
    }

    #[test]
    fn partial_file_keeps_defaults() {
        let prefs: Prefs = serde_json::from_str(r#"{"layouts":{"albums":"list"}}"#).unwrap();
        assert_eq!(prefs.quality(), Quality::Lossy);
        assert_eq!(prefs.layouts.get(&ViewKind::Albums), Some(&TracksView::List));
        assert_eq!(prefs.grouping, Grouping::Mixed);
    }

    #[test]
    fn unknown_qualities_load() {
        let quality = |text: &str| serde_json::from_str::<Prefs>(text).unwrap().quality();
        assert_eq!(quality(r#"{"quality":"hires"}"#), Quality::Hires);
        assert_eq!(quality(r#"{"quality":6}"#), Quality::Lossy);
        assert_eq!(quality(r#"{"quality":99}"#), Quality::Lossy);
        assert_eq!(quality(r#"{"quality":null}"#), Quality::Lossy);
    }
}
