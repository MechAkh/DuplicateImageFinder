//! The pure part of "reveal in Explorer".

use std::path::Path;

/// Build the raw `explorer.exe` arguments that select `path`:
/// `/select,"<path>"`.
///
/// Explorer does not parse its command line the way the C runtime does. The
/// quotes must go around the path only; quoting the whole argument
/// (`"/select,C:\a b\c.jpg"`, which an argument list produces for any path
/// with a space) makes Explorer open the Documents folder instead. Pass this
/// string with `CommandExt::raw_arg`, never as a normal argument. Windows
/// forbids `"` in a path, so nothing in `path` can end the quoted string.
pub fn reveal_command_line(path: &Path) -> String {
    format!("/select,\"{}\"", path.display())
}

#[cfg(test)]
mod tests {
    use super::reveal_command_line;
    use std::path::Path;

    #[test]
    fn the_path_is_quoted_but_the_switch_is_not() {
        let line = reveal_command_line(Path::new(r"C:\Some Folder\a b.jpg"));
        assert_eq!(line, r#"/select,"C:\Some Folder\a b.jpg""#);
    }

    #[test]
    fn a_path_without_spaces_is_quoted_the_same_way() {
        let line = reveal_command_line(Path::new(r"C:\pics\a.jpg"));
        assert_eq!(line, r#"/select,"C:\pics\a.jpg""#);
    }

    #[test]
    fn the_whole_argument_is_never_quoted() {
        // The house bug: an argument list quotes `/select,<path>` as a whole
        // because it contains a space, and Explorer opens Documents.
        let line = reveal_command_line(Path::new(r"C:\Some Folder\a b.jpg"));
        assert!(!line.starts_with('"'));
        assert_ne!(line, r#""/select,C:\Some Folder\a b.jpg""#);
    }
}
