//! What is saved to a file, and under which name. The dialog that asks for the place is the system's
//! own (`platform::save_dialog`).

/// What is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    Image,
    Video,
}

/// `title` as a file name: without what Windows doesn't allow in one, and not too long.
/// Also on other systems: files get passed on.
pub fn file_name(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(80).collect();
    name.trim_matches(['.', ' ']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn titles_become_file_names() {
        assert_eq!(
            file_name("Report: Q4 / draft.docx - Word"),
            "Report Q4 draft.docx - Word"
        );
        assert_eq!(file_name("..\\..\\x"), "x");
        assert_eq!(file_name(" ... "), "");
        assert_eq!(file_name("a\u{0}b\nc"), "a b c");
        assert_eq!(file_name(&"x".repeat(300)).len(), 80);
    }
}
