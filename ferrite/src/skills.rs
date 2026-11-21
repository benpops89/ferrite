//! The embedded agent skill, and its installer.
//!
//! The skill ships inside the binary so the instructions and the CLI can never
//! drift apart: installing always writes the version that came with the binary.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

pub const SKILL_MD: &str = include_str!("../skills/ferrite/SKILL.md");

/// Which agent's skill directory to install into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Cross-agent convention: `.agents/skills/ferrite/SKILL.md`
    Agents,
    Claude,
    Cursor,
    /// Write `SKILL.md` into exactly this directory.
    Custom(PathBuf),
}

/// Install for the current project, or for the whole user account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Local,
    Global,
}

/// The directory an agent reads skills from, per target.
fn target_dir(target: &Target) -> PathBuf {
    match target {
        Target::Agents => PathBuf::from(".agents"),
        Target::Claude => PathBuf::from(".claude"),
        Target::Cursor => PathBuf::from(".cursor"),
        Target::Custom(dir) => dir.clone(),
    }
}

/// Where `SKILL.md` will land for this target and scope.
pub fn destination(target: &Target, scope: &Scope) -> PathBuf {
    let dir = match target {
        Target::Custom(dir) => dir.clone(),
        other => {
            let base = target_dir(other);
            match scope {
                Scope::Local => base.join("skills").join("ferrite"),
                Scope::Global => dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("~"))
                    .join(base)
                    .join("skills")
                    .join("ferrite"),
            }
        }
    };
    dir.join("SKILL.md")
}

/// Write the embedded skill. Overwrites any existing file: the binary is the
/// source of truth, so an upgrade never leaves a stale skill behind.
pub fn install(target: &Target, scope: &Scope, _yes: bool) -> Result<PathBuf> {
    let dst = destination(target, scope);
    install_to(&dst)
}

/// Ask which agent and which scope, when a human is at a terminal.
///
/// Returns `None` when stdin is not a TTY, so callers fall back to flags or
/// defaults instead of blocking a script.
pub fn prompt() -> Result<Option<(Target, Scope)>> {
    use std::io::IsTerminal;

    if !std::io::stdin().is_terminal() {
        return Ok(None);
    }

    let targets = ["Cross-agent (.agents)", "Claude Code (.claude)", "Cursor (.cursor)"];
    let choice = dialoguer::Select::new()
        .with_prompt("Install the ferrite skill for which agent?")
        .items(&targets)
        .default(0)
        .interact()
        .map_err(|e| Error::msg(format!("prompt failed: {e}")))?;
    let target = match choice {
        1 => Target::Claude,
        2 => Target::Cursor,
        _ => Target::Agents,
    };

    let scopes = ["This project only", "This user (global)"];
    let scope_choice = dialoguer::Select::new()
        .with_prompt("Install scope?")
        .items(&scopes)
        .default(0)
        .interact()
        .map_err(|e| Error::msg(format!("prompt failed: {e}")))?;
    let scope = if scope_choice == 1 {
        Scope::Global
    } else {
        Scope::Local
    };

    Ok(Some((target, scope)))
}

/// Write the embedded skill to an exact file path.
pub fn install_to(dst: &Path) -> Result<PathBuf> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            Error::msg(format!(
                "cannot create skill directory {}: {e}",
                parent.display()
            ))
        })?;
    }
    std::fs::write(dst, SKILL_MD)
        .map_err(|e| Error::msg(format!("cannot write {}: {e}", dst.display())))?;
    Ok(dst.to_path_buf())
}
