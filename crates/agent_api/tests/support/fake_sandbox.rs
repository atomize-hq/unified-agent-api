//! Runs with a fake `claude` must not depend on whether this computer has a sandbox that works.
//!
//! On Linux the wrapper finds the sandbox's two programs by `PATH`. macOS always has its own, and Windows
//! has none.
use std::{path::Path, sync::OnceLock};

/// A `PATH` whose sandbox programs always work, and this computer's other programs.
pub fn path() -> String {
    static FOLDER: OnceLock<tempfile::TempDir> = OnceLock::new();
    let folder = FOLDER.get_or_init(|| {
        let folder = tempfile::tempdir().expect("a folder for the fake sandbox");
        for name in ["bwrap", "socat"] {
            write_program(&folder.path().join(name));
        }
        folder
    });
    let rest = std::env::var_os("PATH").unwrap_or_default();
    let folders = [folder.path().to_owned()]
        .into_iter()
        .chain(std::env::split_paths(&rest));
    let folders = std::env::join_paths(folders).expect("a PATH");
    folders.to_string_lossy().into_owned()
}

fn write_program(file: &Path) {
    std::fs::write(file, "#!/bin/sh\nexit 0\n").expect("write a fake program");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(file, mode).expect("make it a program");
    }
}
