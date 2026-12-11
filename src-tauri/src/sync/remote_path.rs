/// Checks that a `/`-separated path listed by a remote provider maps to a
/// plain relative path under the category folder on every OS. Returns the
/// reason when it does not.
pub(crate) fn validate_remote_rel_path(rel_path: &str) -> Result<(), &'static str> {
    rel_path.split('/').try_for_each(validate_segment)
}

fn validate_segment(segment: &str) -> Result<(), &'static str> {
    match segment {
        "" => Err("empty path segment"),
        "." | ".." => Err("relative directory segment"),
        _ if segment.contains(['\\', ':', '\0']) => Err("character not allowed in file names"),
        _ if is_windows_reserved(segment) => Err("reserved file name on Windows"),
        _ => Ok(()),
    }
}

/// Windows reserves these device names, with or without an extension.
fn is_windows_reserved(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment).as_bytes();
    let named =
        |name: &[u8]| stem.len() >= name.len() && stem[..name.len()].eq_ignore_ascii_case(name);
    match stem.len() {
        3 => [b"CON", b"PRN", b"AUX", b"NUL"].iter().any(|n| named(*n)),
        4 => (named(b"COM") || named(b"LPT")) && (b'1'..=b'9').contains(&stem[3]),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_relative_paths() {
        for ok in [
            "save.bin",
            "TESTE01/DATA.BIN",
            "a/b/c.sav",
            ".hidden",
            "name.with.dots.sav",
            "con_save.sav",
            "CONSOLE.sav",
            "COM10.sav",
            "LPT0.sav",
            "café.sav",
            "セーブ/データ.bin",
            "COMé.sav",
        ] {
            assert_eq!(validate_remote_rel_path(ok), Ok(()), "{ok}");
        }
    }

    #[test]
    fn rejects_parent_and_current_dir_segments() {
        for bad in ["..", "../../x", "a/../b", "a/..", ".", "./a", "a/./b"] {
            assert!(validate_remote_rel_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_empty_and_absolute_paths() {
        for bad in ["", "/", "/etc/x", "a//b", "a/"] {
            assert!(validate_remote_rel_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn rejects_backslash_colon_and_nul() {
        for bad in [
            r"C:\x",
            r"\\?\C:\x",
            r"a\b",
            "C:",
            "a:b.sav",
            "dir/x:y",
            "a\0b",
        ] {
            assert!(validate_remote_rel_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn rejects_windows_reserved_names_with_or_without_extension() {
        for bad in [
            "CON",
            "con",
            "PRN",
            "AUX",
            "NUL",
            "COM1",
            "com9",
            "LPT1",
            "LPT9",
            "CON.sav",
            "nul.txt",
            "dir/AUX.bin",
            "Com3.tar.gz",
        ] {
            assert!(validate_remote_rel_path(bad).is_err(), "{bad}");
        }
    }
}
