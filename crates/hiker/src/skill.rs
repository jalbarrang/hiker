//! Embedded agent skill installer (`hiker skill`).
//!
//! The skill files live in `crates/hiker/skills/hiker` and are compiled into
//! the binary, so `hiker skill` works offline and always installs the skill
//! that matches this hiker version.

use std::path::{Path, PathBuf};

/// Directory name the skill is installed under.
pub const SKILL_NAME: &str = "hiker";

/// Relative destination -> embedded contents.
const FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../skills/hiker/SKILL.md")),
    (
        "reference/create.md",
        include_str!("../skills/hiker/reference/create.md"),
    ),
    (
        "reference/gen.md",
        include_str!("../skills/hiker/reference/gen.md"),
    ),
    (
        "reference/grammar.md",
        include_str!("../skills/hiker/reference/grammar.md"),
    ),
    (
        "reference/verify.md",
        include_str!("../skills/hiker/reference/verify.md"),
    ),
];

/// Where the skill is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `.agents/skills/hiker` under the current repository.
    Project,
    /// `.agents/skills/hiker` under the user's home directory.
    User,
}

impl Layout {
    /// The skill directory for this layout.
    pub fn dir(self, cwd: &Path) -> Result<PathBuf, String> {
        let root = match self {
            Layout::Project => cwd.to_path_buf(),
            Layout::User => home_dir().ok_or_else(|| {
                "cannot determine home directory (set HOME or USERPROFILE)".to_string()
            })?,
        };
        Ok(root.join(".agents").join("skills").join(SKILL_NAME))
    }
}

/// The user's home directory, from the platform's environment variables.
fn home_dir() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|p| !p.as_os_str().is_empty())
        .or_else(|| {
            let drive = std::env::var_os("HOMEDRIVE")?;
            let path = std::env::var_os("HOMEPATH")?;
            Some(PathBuf::from(drive).join(path))
        })
}

/// Write every embedded skill file under `dir`, overwriting previous copies.
/// Returns the number of files written.
pub fn install_to(dir: &Path) -> Result<usize, String> {
    for (rel, contents) in FILES {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
        std::fs::write(&path, contents)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    }
    Ok(FILES.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_every_embedded_file() {
        let dir = std::env::temp_dir().join(format!("hiker_skill_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(install_to(&dir).unwrap(), FILES.len());
        for (rel, _) in FILES {
            let path = dir.join(rel);
            assert!(path.is_file(), "missing {}", path.display());
        }
        let skill_md = std::fs::read_to_string(dir.join("SKILL.md")).unwrap();
        assert!(skill_md.contains("name: hiker"));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn layouts_use_the_agent_skills_standard_dir() {
        let cwd = Path::new("/repo");
        match Layout::Project.dir(cwd) {
            Ok(dir) => assert_eq!(dir, PathBuf::from("/repo/.agents/skills/hiker")),
            Err(e) => panic!("unexpected error: {e}"),
        }
    }
}
