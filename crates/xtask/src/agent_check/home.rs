//! What a run leaves behind in the user's own home.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

/// A file every scenario's home has. Runs in a git repository may find it, and it is not theirs to change.
const GIT_IGNORE: (&str, &str) = (".config/git/ignore", "# the user's own\n*.users-own\n");

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Entry {
    Folder,
    File(Vec<u8>),
}

pub type Snapshot = BTreeMap<PathBuf, Entry>;

/// One path that is not as it was. The path starts from the home.
pub struct Change {
    pub path: PathBuf,
    pub before: Option<Entry>,
    pub after: Option<Entry>,
}

impl Change {
    pub fn is_new_folder(&self) -> bool {
        self.before.is_none() && self.after == Some(Entry::Folder)
    }

    pub fn is_new_file(&self) -> bool {
        self.before.is_none() && matches!(self.after, Some(Entry::File(_)))
    }

    /// Whether this file still says all it said, and after that nothing but this line. Runs that start at the
    /// same time can each add it.
    pub fn only_adds_line(&self, line: &str) -> bool {
        let (Some(Entry::File(before)), Some(Entry::File(after))) = (&self.before, &self.after)
        else {
            return false;
        };
        let Some(added) = after.strip_prefix(before.as_slice()) else {
            return false;
        };
        let ends_line = before.is_empty() || before.ends_with(b"\n") || added.starts_with(b"\n");
        let mut lines = added.split(|byte| *byte == b'\n');
        ends_line && lines.all(|added| added.is_empty() || added == line.as_bytes())
    }
}

pub fn write_own_files(home: &Path) -> io::Result<()> {
    let file = home.join(GIT_IGNORE.0);
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, GIT_IGNORE.1)
}

/// An empty `.cache` is no change: some CLIs make it on Linux and leave it unused. `remove_dir` takes
/// away nothing but an empty folder, so a file, a link or a `.cache` in use still counts.
pub fn changes(home: &Path, before: &Snapshot) -> io::Result<Vec<Change>> {
    let _ = fs::remove_dir(home.join(".cache"));
    let after = snapshot(home)?;
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let changed = paths.into_iter().map(|path| Change {
        path: path.clone(),
        before: before.get(path).cloned(),
        after: after.get(path).cloned(),
    });
    Ok(changed
        .filter(|change| change.before != change.after)
        .collect())
}

pub fn snapshot(home: &Path) -> io::Result<Snapshot> {
    let mut found = Snapshot::new();
    let mut folders = vec![home.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            let name = path.strip_prefix(home).unwrap_or(&path).to_path_buf();
            if path.is_dir() {
                found.insert(name, Entry::Folder);
                folders.push(path);
            } else {
                found.insert(name, Entry::File(fs::read(&path)?));
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(home: &Path, before: &Snapshot) -> Vec<String> {
        let changes = changes(home, before).unwrap().into_iter();
        changes
            .map(|change| change.path.display().to_string())
            .collect()
    }

    #[test]
    fn only_an_empty_cache_folder_is_no_change_in_the_home() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let before = snapshot(home).unwrap();
        fs::create_dir(home.join(".cache")).unwrap();
        assert!(changed(home, &before).is_empty());
        for made in [".cache/in-use", ".config"] {
            fs::create_dir_all(home.join(made)).unwrap();
            assert!(changed(home, &before).contains(&made.to_string()));
            fs::remove_dir(home.join(made)).unwrap();
        }
        fs::write(home.join(".cache-file"), "").unwrap();
        assert_eq!(changed(home, &before), [".cache-file"]);
    }

    #[test]
    fn an_added_line_is_told_from_every_other_change_to_a_file() {
        let adds = |before: &str, after: &str| {
            let file = |text: &str| Some(Entry::File(text.into()));
            Change {
                path: "ignore".into(),
                before: file(before),
                after: file(after),
            }
            .only_adds_line("new")
        };
        assert!(adds("own\n", "own\n\nnew\n"));
        assert!(adds("own", "own\nnew\n"));
        assert!(adds("own\n", "own\nnew\n\nnew\n"));
        for after in [
            "new\n",
            "",
            "own\nother\n",
            "own\nnew\nother\n",
            "changed\nnew\n",
        ] {
            assert!(!adds("own\n", after), "{after:?}");
        }
        assert!(!adds("own", "ownnew\n"));
        assert!(!adds("own", "own new\n"));
        let gone = Change {
            path: "ignore".into(),
            before: Some(Entry::File("own\n".into())),
            after: None,
        };
        assert!(!gone.only_adds_line("new"));
    }
}
