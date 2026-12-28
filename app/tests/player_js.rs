//! player.js, tested in node where there is one.

use std::process::Command;

#[test]
fn player_js_keeps_its_word() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("no node here: player.js is not tested");
        return;
    }
    let ran = Command::new("node").args(["--test", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/player.test.mjs")]).output().unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
}
