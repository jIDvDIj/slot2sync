//! Mapping between a file's canonical path and its local path.
//!
//! The canonical path is the key used in the remote and in every SQLite table
//! keyed by `rel_path`. The local path is where the file sits on this device,
//! relative to the category base. Frontends organize the same emulator's
//! folders differently (flat, per core, per content folder, per system), so the
//! two may differ: the engine maps at its edges (after the local scan, and when
//! placing a new download) and works only with canonical paths in between.

use std::collections::HashMap;

use super::diff::LocalFile;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Layout {
    /// Canonical path == local path, at any depth.
    // Profiles without layouts stay here, so their keys and remote data never change.
    #[default]
    Identity,
    /// Grouping segments followed by the file name, e.g. `{core}/{name}`.
    // Only tests build templates until profiles declare layouts.
    #[cfg_attr(not(test), allow(dead_code))]
    Template(Vec<Segment>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum Segment {
    /// One grouping folder, named by its kind (`core`, `content`, `system`).
    Group(String),
    Name,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapped {
    pub canonical: String,
    /// Folders in front of the file name in the local path.
    pub groups: Vec<String>,
    /// Whether the local depth matches the template's.
    pub on_layout: bool,
}

/// Local files that map to the same canonical path.
// Syncing either would silently overwrite the other, so the path is left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCollision {
    pub canonical: String,
    pub local_paths: Vec<String>,
}

impl Layout {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn parse(template: &str) -> Result<Layout, String> {
        let parts: Vec<&str> = template.split('/').collect();
        let last = parts.len() - 1;
        let mut segments = Vec::with_capacity(parts.len());
        for (i, part) in parts.iter().enumerate() {
            let kind = part
                .strip_prefix('{')
                .and_then(|p| p.strip_suffix('}'))
                .filter(|k| !k.is_empty())
                .ok_or_else(|| format!("invalid layout segment {part:?} in {template:?}"))?;
            match (kind, i == last) {
                ("name", true) => segments.push(Segment::Name),
                ("name", false) => return Err(format!("{{name}} must be last in {template:?}")),
                (_, true) => return Err(format!("layout {template:?} must end with {{name}}")),
                (group, false) => segments.push(Segment::Group(group.to_string())),
            }
        }
        Ok(Layout::Template(segments))
    }

    pub fn to_canonical(&self, local_rel: &str) -> Mapped {
        match self {
            Layout::Identity => Mapped {
                canonical: local_rel.to_string(),
                groups: Vec::new(),
                on_layout: true,
            },
            Layout::Template(segments) => {
                let (groups, name) = match local_rel.rsplit_once('/') {
                    Some((dir, name)) => (dir.split('/').map(str::to_string).collect(), name),
                    None => (Vec::new(), local_rel),
                };
                Mapped {
                    on_layout: groups.len() + 1 == segments.len(),
                    canonical: name.to_string(),
                    groups,
                }
            }
        }
    }

    /// `None` when the layout needs grouping folders that `groups` does not provide.
    // The caller must not guess a location: a wrong folder hides the save from the emulator.
    pub fn to_local(&self, canonical: &str, groups: &[String]) -> Option<String> {
        match self {
            Layout::Identity => Some(canonical.to_string()),
            Layout::Template(segments) => match segments.len() - 1 {
                0 => Some(canonical.to_string()),
                needed if needed == groups.len() => {
                    Some(format!("{}/{canonical}", groups.join("/")))
                }
                _ => None,
            },
        }
    }
}

pub fn map_scan(layout: &Layout, files: Vec<LocalFile>) -> (Vec<LocalFile>, Vec<LocalCollision>) {
    if *layout == Layout::Identity {
        return (files, Vec::new());
    }

    let mut by_canonical: HashMap<String, Vec<String>> = HashMap::new();
    let mapped: Vec<(String, LocalFile)> = files
        .into_iter()
        .map(|file| {
            let canonical = layout.to_canonical(&file.rel_path).canonical;
            by_canonical
                .entry(canonical.clone())
                .or_default()
                .push(file.rel_path.clone());
            (canonical, file)
        })
        .collect();

    let mut collisions = Vec::new();
    let mut out = Vec::with_capacity(mapped.len());
    for (canonical, mut file) in mapped {
        match by_canonical.get_mut(&canonical) {
            Some(local_paths) if local_paths.len() > 1 => {
                collisions.push(LocalCollision {
                    canonical,
                    local_paths: std::mem::take(local_paths),
                });
            }
            Some(local_paths) if local_paths.is_empty() => {}
            _ => {
                file.rel_path = canonical;
                out.push(file);
            }
        }
    }
    (out, collisions)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::sync::FileLoc;

    fn by_core() -> Layout {
        Layout::parse("{core}/{name}").unwrap()
    }

    fn local(rel: &str) -> LocalFile {
        LocalFile {
            rel_path: rel.to_string(),
            loc: FileLoc::from_path(PathBuf::from("/base").join(rel)),
            mtime_ms: 1_000,
            mtime_ns: 0,
            size_bytes: 10,
            hash: None,
        }
    }

    #[test]
    fn parse_accepts_name_alone_and_grouped_templates() {
        assert_eq!(
            Layout::parse("{name}"),
            Ok(Layout::Template(vec![Segment::Name]))
        );
        assert_eq!(
            Layout::parse("{content}/{core}/{name}"),
            Ok(Layout::Template(vec![
                Segment::Group("content".into()),
                Segment::Group("core".into()),
                Segment::Name,
            ]))
        );
    }

    #[test]
    fn parse_rejects_malformed_templates() {
        for bad in [
            "",
            "{core}",
            "{name}/{core}",
            "saves/{name}",
            "{core}//{name}",
            "{}/{name}",
            "{name}/{name}",
        ] {
            assert!(Layout::parse(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn identity_keeps_the_local_path_at_any_depth() {
        let mapped = Layout::Identity.to_canonical("ULUS10041/DATA.BIN");
        assert_eq!(mapped.canonical, "ULUS10041/DATA.BIN");
        assert!(mapped.groups.is_empty());
        assert!(mapped.on_layout);
        assert_eq!(
            Layout::Identity.to_local("ULUS10041/DATA.BIN", &["ignored".into()]),
            Some("ULUS10041/DATA.BIN".to_string())
        );
    }

    #[test]
    fn template_drops_grouping_folders_from_the_canonical_path() {
        let mapped = by_core().to_canonical("Snes9x/Chrono Trigger (USA).srm");
        assert_eq!(mapped.canonical, "Chrono Trigger (USA).srm");
        assert_eq!(mapped.groups, vec!["Snes9x".to_string()]);
        assert!(mapped.on_layout);
    }

    #[test]
    fn file_at_a_different_depth_is_off_layout() {
        let shallow = by_core().to_canonical("Pokémon Gold.srm");
        assert_eq!(shallow.canonical, "Pokémon Gold.srm");
        assert!(shallow.groups.is_empty());
        assert!(!shallow.on_layout);

        let deep = by_core().to_canonical("gb/Gambatte/Pokémon Gold.srm");
        assert_eq!(deep.canonical, "Pokémon Gold.srm");
        assert_eq!(deep.groups, vec!["gb".to_string(), "Gambatte".to_string()]);
        assert!(!deep.on_layout);
    }

    #[test]
    fn to_local_rebuilds_the_grouped_path_only_with_matching_groups() {
        assert_eq!(
            by_core().to_local("Chrono Trigger.srm", &["Snes9x".into()]),
            Some("Snes9x/Chrono Trigger.srm".to_string())
        );
        assert_eq!(by_core().to_local("Chrono Trigger.srm", &[]), None);
        assert_eq!(
            by_core().to_local("Chrono Trigger.srm", &["a".into(), "b".into()]),
            None
        );
    }

    #[test]
    fn flat_template_needs_no_groups() {
        let flat = Layout::parse("{name}").unwrap();
        assert_eq!(
            flat.to_local("Tetris.srm", &[]),
            Some("Tetris.srm".to_string())
        );
        assert_eq!(
            flat.to_local("Tetris.srm", &["Gambatte".into()]),
            Some("Tetris.srm".to_string())
        );
    }

    #[test]
    fn map_scan_with_identity_passes_files_through() {
        let (files, collisions) = map_scan(
            &Layout::Identity,
            vec![local("ULUS10041/DATA.BIN"), local("ULUS10041/ICON0.PNG")],
        );
        let rels: Vec<_> = files.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(rels, ["ULUS10041/DATA.BIN", "ULUS10041/ICON0.PNG"]);
        assert!(collisions.is_empty());
    }

    #[test]
    fn map_scan_rewrites_rel_path_and_keeps_the_local_location() {
        let (files, collisions) = map_scan(&by_core(), vec![local("Snes9x/Chrono Trigger.srm")]);
        assert!(collisions.is_empty());
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].rel_path, "Chrono Trigger.srm");
        assert_eq!(
            files[0].loc,
            FileLoc::from_path(PathBuf::from("/base").join("Snes9x/Chrono Trigger.srm"))
        );
    }

    #[test]
    fn map_scan_leaves_out_every_file_of_a_colliding_canonical_path() {
        let (files, collisions) = map_scan(
            &by_core(),
            vec![
                local("Gambatte/Tetris.srm"),
                local("Snes9x/Chrono Trigger.srm"),
                local("FCEUmm/Tetris.srm"),
            ],
        );
        let rels: Vec<_> = files.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(rels, ["Chrono Trigger.srm"]);
        assert_eq!(
            collisions,
            vec![LocalCollision {
                canonical: "Tetris.srm".into(),
                local_paths: vec!["Gambatte/Tetris.srm".into(), "FCEUmm/Tetris.srm".into()],
            }]
        );
    }

    #[test]
    fn off_layout_leftover_collides_with_the_on_layout_file() {
        let (files, collisions) = map_scan(
            &by_core(),
            vec![local("Tetris.srm"), local("Gambatte/Tetris.srm")],
        );
        assert!(files.is_empty());
        assert_eq!(collisions.len(), 1);
        assert_eq!(collisions[0].canonical, "Tetris.srm");
    }
}
