//! Path and file name rules of `send_file` and `create_yapp`, as pure functions over text so
//! they can be tested with Windows paths on any build machine (review 2026-12-13, finding 3).
//!
//! - **Folder containment** ([`within`]): both sides are normalised first. On Windows the
//!   verbatim prefix `\\?\` (and `\\?\UNC\` for a share) that `canonicalize` adds is dropped,
//!   `/` is read as `\`, and the comparison ignores case, as the file system does; a folder
//!   contains a path only at a separator boundary (`C:\share` never contains `C:\shared`).
//! - **File names** ([`portable_name`]): a name is refused when Windows could not hold it:
//!   the reserved device names (CON, PRN, AUX, NUL, COM1-9, LPT1-9, with any extension),
//!   `<>:"/\|?*`, control characters, or a trailing dot or space. A file an agent sends
//!   travels to every member's device, Windows ones included.
use std::path::{Path, PathBuf};

/// `path` as the comparison reads it: on Windows without the verbatim prefix, with `\\` as the
/// only separator, lower case, and no trailing separator; elsewhere without a trailing `/`.
#[must_use]
pub fn normalized(path: &str, windows: bool) -> String {
    if !windows {
        let trimmed = path.trim_end_matches('/');
        return if trimmed.is_empty() && path.starts_with('/') {
            "/".to_owned()
        } else {
            trimmed.to_owned()
        };
    }
    let path = path.replace('/', "\\");
    let path = if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{share}")
    } else if let Some(local) = path.strip_prefix(r"\\?\") {
        local.to_owned()
    } else {
        path
    };
    path.trim_end_matches('\\').to_lowercase()
}

/// Whether `child` lies inside the folder `base` (or is it), compared as the platform's file
/// system compares (`windows`: no verbatim prefix, any case).
#[must_use]
pub fn within(child: &str, base: &str, windows: bool) -> bool {
    let child = normalized(child, windows);
    let base = normalized(base, windows);
    let separator = if windows { '\\' } else { '/' };
    !base.is_empty()
        && (child == base
            || child
                .strip_prefix(&base)
                .is_some_and(|rest| rest.starts_with(separator) || base.ends_with(separator)))
}

/// The device names Windows reserves, with any extension.
const RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Whether `name` (one file name, no folder) is one every device can hold.
#[must_use]
pub fn portable_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    !name.is_empty()
        && !name.ends_with('.')
        && !name.ends_with(' ')
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        && !RESERVED.contains(&stem.trim_end().to_owned().as_str())
}

/// `path` without the Windows verbatim prefix when that names the same place, for storing and
/// showing a picked folder (`\\?\C:\Users` -> `C:\Users`, `\\?\UNC\srv\s` -> `\\srv\s`).
#[must_use]
pub fn simplified(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    match text.strip_prefix(r"\\?\") {
        // Only a drive path (`C:\...`) loses its prefix; anything else stays verbatim.
        Some(local) if local.as_bytes().get(1) == Some(&b':') => PathBuf::from(local),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_folders_contain_paths_whatever_their_prefix_and_case() {
        let rows = [
            (
                r"C:\Users\Ada\share\agenda.txt",
                r"\\?\C:\Users\Ada\share",
                true,
            ),
            (
                r"\\?\C:\Users\Ada\share\agenda.txt",
                r"C:\Users\Ada\share",
                true,
            ),
            (
                r"c:\users\ada\SHARE\Agenda.txt",
                r"\\?\C:\Users\Ada\share",
                true,
            ),
            (
                r"C:/Users/Ada/share/agenda.txt",
                r"C:\Users\Ada\share\",
                true,
            ),
            (r"C:\Users\Ada\share", r"C:\Users\Ada\share", true),
            (r"C:\Users\Ada\shared\x.txt", r"C:\Users\Ada\share", false),
            (r"C:\Users\Ada\x.txt", r"C:\Users\Ada\share", false),
            (r"D:\Users\Ada\share\x.txt", r"C:\Users\Ada\share", false),
            (r"\\?\UNC\server\files\a.txt", r"\\server\files", true),
            (r"\\server\files\a.txt", r"\\?\UNC\server\files", true),
            (r"\\server\other\a.txt", r"\\?\UNC\server\files", false),
        ];
        for (child, base, inside) in rows {
            assert_eq!(within(child, base, true), inside, "{child} in {base}");
        }
    }

    #[test]
    fn unix_folders_compare_exactly() {
        assert!(within("/home/ada/share/a.txt", "/home/ada/share", false));
        assert!(within("/home/ada/share/a.txt", "/home/ada/share/", false));
        assert!(!within("/home/ada/shared/a.txt", "/home/ada/share", false));
        assert!(
            !within("/home/Ada/share/a.txt", "/home/ada/share", false),
            "case matters"
        );
    }

    #[test]
    fn names_windows_cannot_hold_are_refused() {
        for bad in [
            "CON",
            "con.txt",
            "Nul.js",
            "PRN",
            "aux.html",
            "COM1",
            "com9.log",
            "LPT1.txt",
            "a<b.txt",
            "a>b",
            "a:b",
            "a\"b",
            "a|b",
            "a?b",
            "a*b",
            "a/b",
            "a\\b",
            "dot.",
            "space ",
            "",
            "tab\tname",
        ] {
            assert!(!portable_name(bad), "{bad:?}");
        }
        for good in [
            "console.txt",
            "com10.txt",
            "lpt.txt",
            "agenda.txt",
            "Ada's notes.md",
            "a.b.c",
        ] {
            assert!(portable_name(good), "{good:?}");
        }
    }

    #[test]
    fn a_verbatim_prefix_is_dropped_for_showing_a_folder() {
        assert_eq!(
            normalized(r"\\?\C:\Users\Ada\Share\", true),
            normalized(r"c:/users/ada/share", true)
        );
        assert_eq!(
            normalized(r"\\?\UNC\srv\s", true),
            normalized(r"\\SRV\s", true)
        );
    }
}
