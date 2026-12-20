use std::{fs, path::PathBuf};

use super::{pointers, FatalError, ValidateCtx};

const ROUTE: &str = "manifest-validate fix";

pub(super) fn apply_fix_mode(ctx: &ValidateCtx) -> Result<(), FatalError> {
    let beside = xtask::depth_routes::beside(&ctx.root, ROUTE).map_err(FatalError::Rules)?;
    let fixes = fixes(ctx)?;
    if let Some(beside) = beside {
        let root = fs::canonicalize(&ctx.root)?;
        let written: Vec<_> = fixes
            .iter()
            .map(|(path, bytes)| (root.join(path), bytes.as_slice()))
            .collect();
        beside
            .check(ROUTE, &written, &[])
            .map_err(FatalError::Rules)?;
    }
    for (path, bytes) in fixes {
        let path = ctx.root.join(path);
        fs::create_dir_all(path.parent().unwrap_or(&ctx.root))?;
        fs::write(path, bytes)?;
    }
    Ok(())
}

/// Every file fix mode writes, relative to the manifest root.
fn fixes(ctx: &ValidateCtx) -> Result<Vec<(PathBuf, Vec<u8>)>, FatalError> {
    let mut fixes = Vec::new();
    // 1) Create missing pointer files under pointers/ for every expected target, and
    // 2) normalize pointer formatting (single line + trailing newline).
    for target in &ctx.expected_targets {
        for dir in ["pointers/latest_supported", "pointers/latest_validated"] {
            let path = PathBuf::from(dir).join(format!("{target}.txt"));
            let bytes = pointers::normalized_single_line(&ctx.root.join(&path))?
                .unwrap_or_else(|| b"none\n".to_vec());
            fixes.push((path, bytes));
        }
    }
    for path in ["latest_validated.txt", "min_supported.txt"] {
        if let Some(bytes) = pointers::normalized_single_line(&ctx.root.join(path))? {
            fixes.push((path.into(), bytes));
        }
    }

    // 3) Normalize current.json to match snapshots/<latest_validated>/union.json (if possible).
    let latest_validated = fixes
        .iter()
        .find(|(path, _)| path.as_os_str() == "latest_validated.txt")
        .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok())
        .map(str::trim_end)
        .filter(|version| ctx.stable_semver_re.is_match(version));
    if let Some(version) = latest_validated {
        let union_path = ctx.root.join("snapshots").join(version).join("union.json");
        if union_path.is_file() {
            let bytes = fs::read(&union_path)?;
            fixes.push(("current.json".into(), bytes));
        }
    }
    Ok(fixes)
}
