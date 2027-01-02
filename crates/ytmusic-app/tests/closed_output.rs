//! Whoever started the app may be gone, and nobody reads what it prints any more.

use std::process::Command;

#[test]
fn it_prints_without_an_output() {
    for asks in ["--version", "--help"] {
        let (_, nobody) = std::io::pipe().unwrap();
        let mut app = Command::new(env!("CARGO_BIN_EXE_ytmusic"));
        let ended = app.arg(asks).stdout(nobody).output().unwrap();
        let words = String::from_utf8_lossy(&ended.stderr);
        assert!(ended.status.success(), "{asks}: {words}");
    }
}
