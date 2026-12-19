//! A DJ export's folder moved from where the server wrote it to where the
//! desktop app puts it.
//!
//! stelly-mix's export names each track by its absolute path in the files
//! that keep a library, Rekordbox's XML and Traktor's collection, since the
//! program reading them may be opened from anywhere. The server writes the
//! folder in a directory of its own, so those paths are the server's, and the
//! app rewrites them to the folder's new place as it saves them. Everything
//! else in the folder, the playlist and the tracks, names its tracks by
//! their names alone and moves as it is.
//!
//! The paths are spelled here as stelly-mix spells them, in `export.rs`: a
//! `file://localhost` URL for Rekordbox, and Traktor's volume and `/:`-broken
//! directory. A test on the server holds the two spellings together.

use std::path::Path;

/// The files whose contents name the tracks by path.
pub const RELOCATED: [&str; 2] = ["rekordbox.xml", "collection.nml"];

/// `name`'s `text` with the folder `from`, as the server wrote it, moved to
/// `to`; `None` for a file that names nothing by path, which moves as it is.
pub fn relocate(name: &str, text: &str, from: &str, to: &Path) -> Option<String> {
    let to = to.to_string_lossy();
    match name {
        "rekordbox.xml" => {
            Some(text.replace(&format!("Location=\"{}/", file_url(from)), &format!("Location=\"{}/", file_url(&to))))
        }
        "collection.nml" => {
            let (from_volume, from_dir) = traktor_location(from);
            let (to_volume, to_dir) = traktor_location(&to);
            Some(
                text.replace(&format!("DIR=\"{}\"", escape(&from_dir)), &format!("DIR=\"{}\"", escape(&to_dir)))
                    .replace(&format!("VOLUME=\"{}\"", escape(&from_volume)), &format!("VOLUME=\"{}\"", escape(&to_volume)))
                    .replace(
                        &format!("KEY=\"{}", escape(&format!("{from_volume}{from_dir}"))),
                        &format!("KEY=\"{}", escape(&format!("{to_volume}{to_dir}"))),
                    ),
            )
        }
        _ => None,
    }
}

/// A Windows drive apart from the rest, which is then written with forward
/// slashes; anything else as it is, on a system that is not Windows.
fn split_volume(text: &str) -> (String, String) {
    let bytes = text.as_bytes();
    let drive = bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1) == Some(&b':');
    if !drive && !cfg!(windows) {
        return (String::new(), text.to_string());
    }
    let text = text.replace('\\', "/");
    match drive {
        true => (text[..2].to_string(), text[2..].to_string()),
        false => (String::new(), text),
    }
}

/// Traktor's way of writing a directory: its volume, and each part of the
/// rest after a `/:`.
pub fn traktor_location(path: &str) -> (String, String) {
    let (volume, rest) = split_volume(path);
    let mut dir = String::new();
    for part in rest.split('/').filter(|part| !part.is_empty()) {
        dir.push_str("/:");
        dir.push_str(part);
    }
    dir.push_str("/:");
    (volume, dir)
}

/// Rekordbox's way of writing a path: a `file://localhost` URL, every byte
/// but the plainest escaped.
pub fn file_url(path: &str) -> String {
    let (volume, rest) = split_volume(path);
    let full = format!("{volume}{rest}");
    let mut out = String::from("file://localhost");
    if !full.starts_with('/') {
        out.push('/');
    }
    for byte in full.bytes() {
        match byte {
            b'/' => out.push('/'),
            b':' => out.push(':'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: &str = "/var/cache/stelly/exports/ab12/Mix from Lune";

    #[test]
    fn rekordbox_finds_its_tracks_where_the_folder_landed() {
        let xml = format!(
            "<TRACK TrackID=\"1\" Location=\"{}/01%20-%20Lune.flac\">\n<NODE Name=\"Mix from Lune\"/>",
            file_url(FROM)
        );
        let moved = relocate("rekordbox.xml", &xml, FROM, Path::new("/home/sam/Music/Mix from Lune")).unwrap();
        assert!(moved.contains("Location=\"file://localhost/home/sam/Music/Mix%20from%20Lune/01%20-%20Lune.flac\""), "{moved}");
        assert!(!moved.contains("exports"));
        assert!(moved.contains("<NODE Name=\"Mix from Lune\"/>"), "the rest left as it was");
    }

    #[test]
    fn traktor_finds_its_tracks_where_the_folder_landed() {
        let (volume, dir) = traktor_location(FROM);
        let nml = format!(
            "<LOCATION DIR=\"{dir}\" FILE=\"01 - Lune.flac\" VOLUME=\"{volume}\"/>\n<PRIMARYKEY TYPE=\"TRACK\" KEY=\"{volume}{dir}01 - Lune.flac\"/>"
        );
        let moved = relocate("collection.nml", &nml, FROM, Path::new("/home/sam/Music/Mix from Lune")).unwrap();
        assert!(moved.contains("DIR=\"/:home/:sam/:Music/:Mix from Lune/:\""), "{moved}");
        assert!(moved.contains("KEY=\"/:home/:sam/:Music/:Mix from Lune/:01 - Lune.flac\""), "{moved}");
    }

    #[test]
    fn a_windows_folder_is_written_with_its_drive() {
        assert_eq!(traktor_location("C:\\Users\\Sam\\Mix"), ("C:".into(), "/:Users/:Sam/:Mix/:".into()));
        assert_eq!(file_url("C:\\Users\\Sam\\A Mix"), "file://localhost/C:/Users/Sam/A%20Mix");
        let (volume, dir) = traktor_location(FROM);
        let nml = format!("<LOCATION DIR=\"{dir}\" FILE=\"a.flac\" VOLUME=\"{volume}\"/>");
        let moved = relocate("collection.nml", &nml, FROM, Path::new("D:\\Sets\\Mix")).unwrap();
        assert_eq!(moved, "<LOCATION DIR=\"/:Sets/:Mix/:\" FILE=\"a.flac\" VOLUME=\"D:\"/>");
    }

    #[test]
    fn what_names_nothing_by_path_moves_as_it_is() {
        assert_eq!(relocate("Mix from Lune.m3u8", "#EXTM3U\n01 - Lune.flac\n", FROM, Path::new("/x")), None);
    }
}
