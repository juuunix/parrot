//! The skill that teaches Claude Code how to use `parrot`.
use std::path::Path;

pub const NAME: &str = "parrot";

/// Text of the skill file. `parrot` is the path of the command and `library` is the library folder. Reading is allowed only inside the library.
pub fn text(parrot: &Path, library: &Path) -> String {
    include_str!("skill.md").replace("{{PARROT}}", &parrot.to_string_lossy()).replace("{{LIBRARY}}", &library.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_only_harmless_commands() {
        let text = text(Path::new("/앱 자리/parrot"), Path::new("/문서/보관함"));
        assert!(!text.contains("{{") && text.starts_with(&format!("---\nname: {NAME}\n")));
        let allowed = text.lines().find(|l| l.starts_with("allowed-tools:")).unwrap();
        // Commands that delete or transcribe again need the user's approval every time
        assert_eq!(allowed, r#"allowed-tools: Bash("/앱 자리/parrot" get *), Bash("/앱 자리/parrot" find *), Bash("/앱 자리/parrot" list), Read(//문서/보관함/**)"#);
    }
}
