use std::path::Path;

/// Returns `true` if `path` is a portable relative path that cannot escape the
/// directory it is resolved against.
///
/// Themes and plugins reference files (wallpapers, entry points) from their
/// manifests. Those manifests come from third parties, so every such path must
/// pass this check before it is joined to a base directory. A path is accepted
/// only if it:
///
/// - is valid UTF-8 and contains no control characters,
/// - is relative: it does not start with `/`, and has no drive prefix,
/// - is made of non-empty segments separated by `/`, none of them `.` or `..`,
/// - never uses `\` or `:`, so it means the same thing on every operating
///   system.
///
/// ```
/// use std::path::Path;
/// use lumina_core::is_safe_relative_path;
///
/// assert!(is_safe_relative_path(Path::new("art/wallpaper.webp")));
/// assert!(!is_safe_relative_path(Path::new("../secrets.txt")));
/// assert!(!is_safe_relative_path(Path::new("/etc/passwd")));
/// ```
#[must_use]
pub fn is_safe_relative_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    if text.contains(['\\', ':']) || text.chars().any(char::is_control) {
        return false;
    }
    text.split('/')
        .all(|segment| !matches!(segment, "" | "." | ".."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_relative_paths() {
        for p in [
            "wallpaper.webp",
            "art/wallpaper.webp",
            "a/b/c.png",
            ".hidden/x",
            "a..b/c",
        ] {
            assert!(
                is_safe_relative_path(Path::new(p)),
                "{p} should be accepted"
            );
        }
    }

    #[test]
    fn rejects_escaping_and_absolute_paths() {
        for p in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "./a",
            "a/./b",
            "..",
            ".",
            "a//b",
            "a/",
            "/",
        ] {
            assert!(
                !is_safe_relative_path(Path::new(p)),
                "{p:?} should be rejected"
            );
        }
    }

    #[test]
    fn rejects_non_portable_separators() {
        for p in ["a\\b.png", "C:\\x.png", "C:/x.png"] {
            assert!(
                !is_safe_relative_path(Path::new(p)),
                "{p:?} should be rejected"
            );
        }
    }

    #[test]
    fn rejects_control_characters() {
        for p in ["a\0b", "a\nb", "a\tb"] {
            assert!(
                !is_safe_relative_path(Path::new(p)),
                "{p:?} should be rejected"
            );
        }
    }
}
