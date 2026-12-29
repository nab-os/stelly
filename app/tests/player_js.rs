//! player.js and keyboard.js, tested in node where there is one.

use std::process::Command;

#[test]
fn the_scripts_keep_their_word() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("no node here: they are not tested");
        return;
    }
    let ran = Command::new("node").args(["--test", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/player.test.mjs"), concat!(env!("CARGO_MANIFEST_DIR"), "/tests/keyboard.test.mjs")]).output().unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
}
