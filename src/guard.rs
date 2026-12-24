//! A test that watches over rule number one (no light leaves the zone) in the
//! source itself: only the zone dialog changes a zone, and only the laser
//! output uses the network, apart from the one file that fetches lyrics.
//!
//! This stops no one who wants to get past it. It makes sure that a way
//! around the safety stage never slips in unnoticed, least of all one made by
//! a coding agent on the way to something else.

use std::path::Path;

/// The zone is changed and loaded in exactly the places meant for it, and
/// nothing talks to a device behind the safety stage's back.
#[test]
fn only_the_dialog_changes_the_zone() {
    // (what to look for, the files that may have it and how often)
    let rules: [(String, &[(&str, usize)]); 7] = [
        (["change_", "zone("].concat(), &[("src/zone_dialog.rs", 1), ("src/show.rs", 2)]),
        (["SafetyStage::", "load("].concat(), &[("src/app.rs", 1)]),
        (["zone_store_", "path("].concat(), &[("src/app.rs", 1)]),
        // One file talks to lasers, and to nothing else. Its tests play
        // the laser at the other end.
        (["std::", "net"].concat(), &[("src/lasercube.rs", 3)]),
        (["Udp", "Socket"].concat(), &[("src/lasercube.rs", 7), ("src/lasercube_tests.rs", 1)]),
        (["Tcp", "Stream"].concat(), &[]),
        // The library for web requests: one file fetches lyrics with it.
        (["ur", "eq"].concat(), &[("src/lrclib.rs", 2)]),
    ];
    let exempt = ["src/safety.rs", "src/safety_tests.rs"];
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    let mut folders = vec![root.join("src")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                sources.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    assert!(sources.len() > 10);
    for (needle, allowed) in &rules {
        for (name, text) in &sources {
            if exempt.contains(&name.as_str()) {
                continue;
            }
            let found = text.matches(needle.as_str()).count();
            let wanted = allowed.iter().find(|(file, _)| file == name).map_or(0, |(_, n)| *n);
            assert_eq!(found, wanted, "`{needle}` in {name}: only the places listed in this test may do that (AGENTS.md, Rule 1)");
        }
    }
}
