//! What is heard around a transition by itself, and which track a render that
//! failed names. How a set is heard before its night is `session::rehearse`'s.

/// Seconds played before a transition's start, when it is heard by itself.
pub const LEAD: f64 = 8.0;
/// Seconds played after its end.
pub const TAIL: f64 = 8.0;

/// The track a reason names: the number after "track ", the first that
/// reads as one.
pub fn track_named(why: &str) -> Option<i64> {
    why.match_indices("track ").find_map(|(index, word)| {
        let after = &why[index + word.len()..];
        let digits = after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len());
        after[..digits].parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_names_its_track() {
        assert_eq!(track_named("HTTP 404: track 5 is not streamable"), Some(5));
        assert_eq!(track_named("track 12x"), Some(12));
        assert_eq!(track_named("no track here"), None);
        assert_eq!(track_named("the disk is full"), None);
    }
}
