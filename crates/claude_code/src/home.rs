use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::ClaudeCodeError;

pub(crate) const CONFIG_DIR_ENV: &str = "CLAUDE_CONFIG_DIR";

/// The folder that holds Claude Code's settings, sign-in and sessions.
///
/// The CLI knows it as `CLAUDE_CONFIG_DIR`. Without one it uses `~/.claude` and `~/.claude.json`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaudeHomeLayout {
    root: PathBuf,
}

impl ClaudeHomeLayout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        self.root.as_path()
    }

    pub fn materialize(&self, create_dirs: bool) -> Result<(), ClaudeCodeError> {
        if !create_dirs {
            return Ok(());
        }
        fs::create_dir_all(&self.root).map_err(|source| ClaudeCodeError::PrepareClaudeHome {
            path: self.root.clone(),
            source,
        })
    }

    /// Copies the user's settings and plugins from below their home folder.
    pub fn seed_from_user_home(
        &self,
        seed_home: &Path,
    ) -> Result<ClaudeHomeSeedOutcome, ClaudeCodeError> {
        let mut outcome = ClaudeHomeSeedOutcome::default();
        seed_minimal(seed_home, self.root(), &mut outcome)?;
        Ok(outcome)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClaudeHomeSeedOutcome {
    pub copied_paths: Vec<PathBuf>,
    pub skipped_paths: Vec<PathBuf>,
}

fn seed_minimal(
    seed_home: &Path,
    target_home: &Path,
    outcome: &mut ClaudeHomeSeedOutcome,
) -> Result<(), ClaudeCodeError> {
    let mappings = [
        (
            seed_home.join(".claude.json"),
            target_home.join(".claude.json"),
        ),
        (
            seed_home.join(".claude").join("settings.json"),
            target_home.join("settings.json"),
        ),
        (
            seed_home.join(".claude").join("settings.local.json"),
            target_home.join("settings.local.json"),
        ),
    ];

    for (src, dst) in mappings {
        copy_if_exists(&src, &dst, outcome)?;
    }

    copy_dir_if_exists(
        &seed_home.join(".claude").join("plugins"),
        &target_home.join("plugins"),
        outcome,
    )?;

    Ok(())
}

fn copy_if_exists(
    src: &Path,
    dst: &Path,
    outcome: &mut ClaudeHomeSeedOutcome,
) -> Result<(), ClaudeCodeError> {
    match fs::metadata(src) {
        Ok(meta) => {
            if !meta.is_file() {
                outcome.skipped_paths.push(src.to_path_buf());
                Ok(())
            } else {
                copy_file(src, dst)?;
                outcome.copied_paths.push(dst.to_path_buf());
                Ok(())
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            outcome.skipped_paths.push(src.to_path_buf());
            Ok(())
        }
        Err(source) => Err(ClaudeCodeError::ClaudeHomeSeedIo {
            path: src.to_path_buf(),
            source,
        }),
    }
}

fn copy_dir_if_exists(
    src: &Path,
    dst: &Path,
    outcome: &mut ClaudeHomeSeedOutcome,
) -> Result<(), ClaudeCodeError> {
    match fs::metadata(src) {
        Ok(meta) => {
            if !meta.is_dir() {
                outcome.skipped_paths.push(src.to_path_buf());
                Ok(())
            } else {
                copy_dir_recursive(src, dst)?;
                outcome.copied_paths.push(dst.to_path_buf());
                Ok(())
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            outcome.skipped_paths.push(src.to_path_buf());
            Ok(())
        }
        Err(source) => Err(ClaudeCodeError::ClaudeHomeSeedIo {
            path: src.to_path_buf(),
            source,
        }),
    }
}

fn copy_file(src: &Path, dst: &Path) -> Result<(), ClaudeCodeError> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|source| ClaudeCodeError::ClaudeHomeSeedIo {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    fs::copy(src, dst).map_err(|source| ClaudeCodeError::ClaudeHomeSeedCopy {
        from: src.to_path_buf(),
        to: dst.to_path_buf(),
        error: source,
    })?;
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), ClaudeCodeError> {
    fs::create_dir_all(dst).map_err(|source| ClaudeCodeError::ClaudeHomeSeedIo {
        path: dst.to_path_buf(),
        source,
    })?;

    for entry in fs::read_dir(src).map_err(|source| ClaudeCodeError::ClaudeHomeSeedIo {
        path: src.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| ClaudeCodeError::ClaudeHomeSeedIo {
            path: src.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let file_name = entry.file_name();
        let target_path = dst.join(file_name);

        let meta =
            fs::symlink_metadata(&path).map_err(|source| ClaudeCodeError::ClaudeHomeSeedIo {
                path: path.clone(),
                source,
            })?;

        if meta.is_dir() {
            copy_dir_recursive(&path, &target_path)?;
            continue;
        }

        if meta.is_file() {
            copy_file(&path, &target_path)?;
            continue;
        }

        if meta.file_type().is_symlink() {
            // Best-effort: resolve link and copy target contents. If unreadable, skip.
            if let Ok(link_target) = fs::read_link(&path) {
                let resolved = if link_target.is_absolute() {
                    link_target
                } else {
                    path.parent()
                        .unwrap_or_else(|| Path::new("/"))
                        .join(link_target)
                };
                if let Ok(target_meta) = fs::metadata(&resolved) {
                    if target_meta.is_dir() {
                        copy_dir_recursive(&resolved, &target_path)?;
                    } else if target_meta.is_file() {
                        copy_file(&resolved, &target_path)?;
                    }
                }
            }
            continue;
        }
    }

    Ok(())
}
