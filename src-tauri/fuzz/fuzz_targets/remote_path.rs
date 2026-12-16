#![no_main]

use std::path::{Component, Path};

use libfuzzer_sys::fuzz_target;

#[path = "../../src/sync/remote_path.rs"]
mod remote_path;

// A path accepted from a remote listing must stay under the category folder.
fuzz_target!(|rel_path: &str| {
    if remote_path::validate_remote_rel_path(rel_path).is_err() {
        return;
    }
    let base = Path::new("base");
    let joined = base.join(rel_path);
    let inside = joined
        .strip_prefix(base)
        .expect("an accepted path left the base folder");
    assert!(inside
        .components()
        .all(|component| matches!(component, Component::Normal(_))));
});
