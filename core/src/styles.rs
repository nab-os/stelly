//! The styles a set keeps to: broad ones, as a DJ would call a night, told by
//! how a track sounds rather than by how its album is filed. Which a track is,
//! the server works out, see its `styles`; what they are called and which go
//! together is here, for the app too.

use serde::{Deserialize, Serialize};

/// In the order of the server's model, which `bit` counts in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    Techno,
    House,
    Trance,
    Dance,
    Electronic,
    DrumAndBass,
    HipHop,
    Metal,
    Rock,
    Pop,
    Soul,
    Jazz,
    Reggae,
    Calm,
}

/// Some styles together, a bit each, as a track is several at once.
pub type Mask = u16;

impl Style {
    pub const ALL: [Style; 14] = [
        Style::Techno,
        Style::House,
        Style::Trance,
        Style::Dance,
        Style::Electronic,
        Style::DrumAndBass,
        Style::HipHop,
        Style::Metal,
        Style::Rock,
        Style::Pop,
        Style::Soul,
        Style::Jazz,
        Style::Reggae,
        Style::Calm,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Style::Techno => "techno",
            Style::House => "house",
            Style::Trance => "trance",
            Style::Dance => "dance",
            Style::Electronic => "electro",
            Style::DrumAndBass => "drum & bass",
            Style::HipHop => "hip-hop",
            Style::Metal => "metal",
            Style::Rock => "rock",
            Style::Pop => "pop",
            Style::Soul => "soul & funk",
            Style::Jazz => "jazz",
            Style::Reggae => "reggae",
            Style::Calm => "ambient",
        }
    }

    pub fn bit(self) -> Mask {
        1 << self as u16
    }

    /// Words that name it, in a vibe.
    fn names(self) -> &'static [&'static str] {
        match self {
            Style::Techno => &["techno", "acid", "industrial"],
            Style::House => &["house"],
            Style::Trance => &["trance", "psytrance"],
            Style::Dance => &["dance", "edm", "eurodance", "hardstyle"],
            Style::Electronic => &["electro", "electronic", "electronica", "électro", "électronique", "breakbeat"],
            Style::DrumAndBass => &["dnb", "jungle", "neurofunk", "dubstep"],
            Style::HipHop => &["rap", "hiphop", "trap", "drill", "grime"],
            Style::Metal => &["metal", "métal", "metalcore", "hardcore metal"],
            Style::Rock => &["rock", "punk", "grunge"],
            Style::Pop => &["pop"],
            Style::Soul => &["soul", "funk", "disco", "rnb"],
            Style::Jazz => &["jazz", "bebop"],
            Style::Reggae => &["reggae", "dub", "ska", "dancehall"],
            Style::Calm => &["ambient", "classical", "drone"],
        }
    }

    /// Whether a set goes back and forth between the two without it being
    /// heard as another style: what the model hears of the one in the other.
    pub fn kin(self, other: Style) -> bool {
        use Style::*;
        const KIN: [&[Style]; 5] = [&[Techno, House, Trance, Dance, Electronic], &[Metal, Rock], &[Rock, Pop], &[Pop, Soul], &[Soul, Reggae]];
        self == other || KIN.iter().any(|kin| kin.contains(&self) && kin.contains(&other))
    }
}

/// What a set keeps to, and what says so: nothing at all is anything goes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetStyles {
    pub styles: Vec<Style>,
    pub from: StylesFrom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StylesFrom {
    /// The person picked them.
    Picked,
    /// The vibe names them.
    Vibe,
    /// The person's own tracks, artists and albums are of them.
    Tracks,
    /// Nothing they put in says: what the set is of as it was last built.
    Built,
    /// Nothing in the set says: what there are the most tracks of for it.
    Library,
    /// The server can't tell styles, or says something newer than this app.
    #[default]
    #[serde(other)]
    Unknown,
}

/// The styles in `mask`, in order.
pub fn of_mask(mask: Mask) -> Vec<Style> {
    Style::ALL.into_iter().filter(|style| mask & style.bit() != 0).collect()
}

pub fn mask(styles: &[Style]) -> Mask {
    styles.iter().fold(0, |mask, style| mask | style.bit())
}

/// The styles a vibe's `words` name: "dark techno" techno, "90s French house"
/// house. Word by word, "drum and bass" and the like put together first.
pub fn named(words: &[String]) -> Vec<Style> {
    let mut found = 0;
    for phrase in words {
        let phrase = phrase.to_lowercase();
        let joined = ["drum and bass", "drum & bass", "drum n bass", "drum'n'bass", "d&b"].iter().fold(phrase, |phrase, dnb| phrase.replace(dnb, "dnb"));
        let joined = ["hip-hop", "hip hop"].iter().fold(joined, |phrase, rap| phrase.replace(rap, "hiphop")).replace("r&b", "rnb");
        for word in joined.split(|c: char| !c.is_alphanumeric()) {
            found |= mask(&Style::ALL.into_iter().filter(|style| style.names().contains(&word)).collect::<Vec<_>>());
        }
    }
    of_mask(found)
}

/// `styles` put together where one flows into the other, each group a part of
/// the night of its own; in the order they came.
pub fn groups(styles: &[Style]) -> Vec<Mask> {
    let mut groups: Vec<Vec<Style>> = Vec::new();
    for &style in styles {
        let (mut with, without): (Vec<_>, Vec<_>) = groups.into_iter().partition(|group| group.iter().any(|other| other.kin(style)));
        // The first it goes with keeps its place, and takes in the others.
        let mut joined: Vec<Style> = with.drain(..).flatten().collect();
        joined.push(style);
        groups = without;
        groups.push(joined);
    }
    groups.sort_by_key(|group| styles.iter().position(|style| group.contains(style)));
    groups.iter().map(|group| mask(group)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vibe_names_its_styles() {
        let named = |words: &[&str]| named(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>());
        assert_eq!(named(&["dark", "Techno"]), [Style::Techno]);
        assert_eq!(named(&["90s French house"]), [Style::House]);
        assert_eq!(named(&["drum and bass", "hip-hop"]), [Style::DrumAndBass, Style::HipHop]);
        assert_eq!(named(&["dark", "warm", "popcorn", "trapped"]), []);
    }

    #[test]
    fn styles_that_flow_together_are_one_part_of_the_night() {
        use Style::*;
        assert_eq!(groups(&[Techno, House]), [mask(&[Techno, House])]);
        assert_eq!(groups(&[HipHop, Techno, Trance]), [mask(&[HipHop]), mask(&[Techno, Trance])]);
        assert_eq!(groups(&[Metal, HipHop, Techno]).len(), 3);
        // Rock joins the two it stands between.
        assert_eq!(groups(&[Metal, Techno, Pop, Rock]), [mask(&[Metal, Pop, Rock]), mask(&[Techno])]);
        assert!(groups(&[]).is_empty());
    }

    #[test]
    fn a_mask_is_its_styles() {
        assert_eq!(of_mask(mask(&Style::ALL)), Style::ALL);
        assert_eq!(serde_json::to_string(&Style::DrumAndBass).unwrap(), "\"drum-and-bass\"");
    }
}
