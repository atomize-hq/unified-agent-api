use quote::{quote, ToTokens};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

/// All reads in a baseline view refer to one resolved commit, never the candidate filesystem.
type CapturedFiles = BTreeMap<String, (Vec<u8>, bool)>;

#[derive(Clone)]
pub struct Source {
    root: PathBuf,
    commit: Option<String>,
    immutable: Option<crate::git_inputs::immutable::Immutable>,
    proposed: BTreeMap<String, String>,
    captured: Option<Arc<CapturedFiles>>,
    nonregular: std::collections::BTreeSet<String>,
}

impl Source {
    pub fn workspace(root: &Path) -> Result<Self, String> {
        Ok(Self {
            root: root.canonicalize().map_err(|e| e.to_string())?,
            commit: None,
            immutable: None,
            proposed: BTreeMap::new(),
            captured: None,
            nonregular: Default::default(),
        })
    }

    /// Invocation-local observations held by the host, independent of executor-writable Git objects.
    pub(crate) fn captured(root: &Path, files: CapturedFiles) -> Result<Self, String> {
        let mut source = Self::workspace(root)?;
        source.captured = Some(Arc::new(files));
        Ok(source)
    }

    /// A complete authenticated data snapshot can preserve nonregular entries while refusing
    /// to consume them as regular source inputs. No later object/worktree reopening occurs.
    pub(crate) fn captured_inventory(
        root: &Path,
        files: CapturedFiles,
        nonregular: std::collections::BTreeSet<String>,
    ) -> Result<Self, String> {
        let mut source = Self::captured(root, files)?;
        source.nonregular = nonregular;
        Ok(source)
    }

    /// A bounded read-only candidate; it never materializes proposed files in the workspace.
    pub(crate) fn proposed(root: &Path, files: BTreeMap<String, String>) -> Result<Self, String> {
        let mut source = Self::workspace(root)?;
        for path in files.keys() {
            source.optional(path)?;
        }
        source.proposed = files;
        Ok(source)
    }

    /// What a bounded candidate proposes, by path.
    pub(crate) fn proposed_files(&self) -> &BTreeMap<String, String> {
        &self.proposed
    }

    pub fn tip(root: &Path, revision: &str) -> Result<Self, String> {
        let mut source = Self::workspace(root)?;
        let top = source.git(&["rev-parse", "--show-toplevel"])?;
        if Path::new(top.trim())
            .canonicalize()
            .map_err(|e| e.to_string())?
            != source.root
        {
            return Err("advertising baseline requires the workspace's own Git repository".into());
        }
        source.commit = Some(
            source
                .git(&[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{revision}^{{commit}}"),
                ])?
                .trim()
                .into(),
        );
        source.immutable = Some(crate::git_inputs::immutable::Immutable::new(
            &source.root,
            source.commit.as_deref().ok_or("missing resolved commit")?,
        ));
        Ok(source)
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
    /// The last commits that changed `path`, newest first. None without a repository.
    pub(crate) fn revisions(&self, path: &str) -> Vec<String> {
        let log = self.git(&["log", "-n", "32", "--format=%H", "HEAD", "--", path]);
        log.unwrap_or_default().lines().map(str::to_owned).collect()
    }

    pub fn read(&self, path: &str) -> Result<String, String> {
        self.optional(path)?
            .ok_or_else(|| format!("missing advertising input: {path}"))
    }

    pub fn optional(&self, path: &str) -> Result<Option<String>, String> {
        self.optional_bytes(path)?
            .map(|bytes| String::from_utf8(bytes).map_err(|e| e.to_string()))
            .transpose()
    }

    /// Raw regular-file bytes from the same pinned view; binary fixtures are not lossy UTF-8.
    pub(crate) fn optional_bytes(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        if path.is_empty()
            || path.split('/').any(|part| {
                part.is_empty()
                    || part == "."
                    || part == ".."
                    || part == ".git"
                    || part.contains('\\')
            })
            || Path::new(path)
                .components()
                .any(|p| !matches!(p, Component::Normal(_)))
        {
            return Err(format!("invalid source path: {path}"));
        }
        if self
            .nonregular
            .iter()
            .any(|entry| path == entry || path.starts_with(&format!("{entry}/")))
        {
            return Err(format!("{path}: nonregular captured source input"));
        }
        if let Some(files) = &self.captured {
            return Ok(files.get(path).map(|(bytes, _)| bytes.clone()));
        }
        if let Some(raw) = self.proposed.get(path) {
            return Ok(Some(raw.as_bytes().to_vec()));
        }
        if let Some(commit) = &self.commit {
            // ls-tree does not follow a symlink ancestor. Distinguish that unsupported binding
            // from an absent optional file (notably .cargo/config* and build.rs).
            let mut ancestor = PathBuf::new();
            let components: Vec<_> = Path::new(path).components().collect();
            for component in &components[..components.len() - 1] {
                ancestor.push(component);
                let parent = self.git(&[
                    "ls-tree",
                    "-z",
                    "--full-tree",
                    commit,
                    "--",
                    ancestor.to_str().ok_or("non-UTF8 ancestor")?,
                ])?;
                if parent.is_empty() {
                    return Ok(None);
                }
                if !parent.starts_with("040000 tree ") {
                    return Err(format!("{path}: non-directory Git ancestor"));
                }
            }
            let rows = self.git(&["ls-tree", "-z", "--full-tree", commit, "--", path])?;
            if rows.is_empty() {
                return Ok(None);
            }
            let row = rows
                .strip_suffix('\0')
                .ok_or("malformed Git source entry")?;
            let (meta, actual) = row.split_once('\t').ok_or("invalid Git tree row")?;
            let fields: Vec<_> = meta.split_whitespace().collect();
            if actual != path
                || fields.len() != 3
                || !matches!(fields[0], "100644" | "100755")
                || fields[1] != "blob"
            {
                return Err(format!("{path}: expected a regular source blob"));
            }
            return self.git_bytes(&["cat-file", "blob", fields[2]]).map(Some);
        }
        let mut cursor = self.root.clone();
        for component in Path::new(path).components() {
            cursor.push(component);
            match fs::symlink_metadata(&cursor) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(format!("{path}: source symlink is unsupported"))
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(format!("{path}: {e}")),
            }
        }
        if !fs::symlink_metadata(&cursor)
            .map_err(|e| e.to_string())?
            .is_file()
        {
            return Err(format!("{path}: expected a regular source file"));
        }
        fs::read(&cursor)
            .map(Some)
            .map_err(|e| format!("{path}: {e}"))
    }

    /// Enumerate this revision without following directory symlinks or treating read errors as absence.
    pub fn paths(&self, prefix: &str) -> Result<Vec<String>, String> {
        self.optional(&format!("{prefix}/.source-directory-probe"))?;
        if let Some(files) = &self.captured {
            let mut paths = std::collections::BTreeSet::new();
            for path in files
                .keys()
                .chain(self.nonregular.iter())
                .filter(|p| p.starts_with(&format!("{prefix}/")))
            {
                paths.insert(path.clone());
                let mut parent = Path::new(path).parent();
                while let Some(p) = parent {
                    let p = p.to_str().ok_or("non-UTF8 captured parent")?;
                    if p.len() <= prefix.len() {
                        break;
                    }
                    paths.insert(p.to_owned());
                    parent = Path::new(p).parent();
                }
            }
            return Ok(paths.into_iter().collect());
        }
        if let Some(commit) = &self.commit {
            let rows = self.git(&[
                "ls-tree",
                "-r",
                "-t",
                "-z",
                "--full-tree",
                commit,
                "--",
                prefix,
            ])?;
            return rows
                .split('\0')
                .filter(|r| !r.is_empty())
                .map(|row| {
                    row.split_once('\t')
                        .map(|(_, path)| path.to_owned())
                        .ok_or_else(|| "invalid source tree entry".into())
                })
                .collect();
        }
        fn walk(root: &Path, path: &Path, result: &mut Vec<String>) -> Result<(), String> {
            let entries = match fs::read_dir(path) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(format!("{}: {e}", path.display())),
            };
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                let kind = entry.file_type().map_err(|e| e.to_string())?;
                if kind.is_symlink() {
                    return Err(format!(
                        "{}: source symlink is unsupported",
                        entry.path().display()
                    ));
                }
                if !kind.is_dir() && !kind.is_file() {
                    return Err(format!(
                        "{}: unsupported source file type",
                        entry.path().display()
                    ));
                }
                let path = entry.path();
                result.push(
                    path.strip_prefix(root)
                        .map_err(|e| e.to_string())?
                        .to_str()
                        .ok_or("non-UTF8 source path")?
                        .replace('\\', "/"),
                );
                if kind.is_dir() {
                    walk(root, &path, result)?;
                }
            }
            Ok(())
        }
        let mut result = Vec::new();
        walk(&self.root, &self.root.join(prefix), &mut result)?;
        for path in self
            .proposed
            .keys()
            .filter(|p| p.starts_with(&format!("{prefix}/")))
        {
            if !result.contains(path) {
                result.push(path.clone());
            }
        }
        result.sort();
        Ok(result)
    }

    pub(crate) fn tree(&self) -> Result<String, String> {
        let commit = self.commit.as_ref().ok_or("expected an immutable source")?;
        Ok(self
            .git(&["rev-parse", &format!("{commit}^{{tree}}")])?
            .trim()
            .into())
    }

    pub(crate) fn executable(&self, path: &str) -> Result<bool, String> {
        // Reuse regular-file/path validation rather than introducing a second object reader.
        self.optional_bytes(path)?.ok_or("missing source mode")?;
        if let Some(files) = &self.captured {
            return files
                .get(path)
                .map(|(_, executable)| *executable)
                .ok_or("missing captured mode".into());
        }
        let commit = self.commit.as_ref().ok_or("expected an immutable source")?;
        let row = self.git(&["ls-tree", "-z", "--full-tree", commit, "--", path])?;
        Ok(row.starts_with("100755 blob "))
    }

    pub(crate) fn committed_files(&self, prefix: &str) -> Result<Vec<String>, String> {
        self.optional_bytes(&format!("{prefix}/.source-directory-probe"))?;
        if let Some(files) = &self.captured {
            if self
                .nonregular
                .iter()
                .any(|path| path.starts_with(&format!("{prefix}/")))
            {
                return Err("nonregular captured directory entry".into());
            }
            return Ok(files
                .keys()
                .filter(|path| path.starts_with(&format!("{prefix}/")))
                .cloned()
                .collect());
        }
        let commit = self.commit.as_ref().ok_or("expected an immutable source")?;
        self.git(&["ls-tree", "-r", "-z", "--full-tree", commit, "--", prefix])?
            .split('\0')
            .filter(|r| !r.is_empty())
            .map(|row| {
                let (meta, path) = row.split_once('\t').ok_or("invalid Git tree row")?;
                if !(meta.starts_with("100644 blob ") || meta.starts_with("100755 blob ")) {
                    return Err(format!("{path}: unsupported scoped source entry"));
                }
                Ok(path.to_owned())
            })
            .collect()
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        String::from_utf8(self.git_bytes(args)?).map_err(|e| e.to_string())
    }

    fn git_bytes(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        if let Some(immutable) = &self.immutable {
            if args.first() == Some(&"ls-tree") {
                if let Some(rows) = immutable.rows(
                    args.last().ok_or("missing source path")?,
                    args.contains(&"-r"),
                    args.contains(&"-t"),
                ) {
                    return Ok(rows);
                }
            } else if args.starts_with(&["cat-file", "blob"]) {
                return immutable.blob(args[2]);
            }
        }
        let out = crate::git_inputs::command(&self.root)
            .arg("--literal-pathspecs")
            .args(args)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "git {}: {}",
                args[0],
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(out.stdout)
    }
}

/// Parse real Rust, then remove documentation attributes only. This is not a text search.
pub(crate) fn normalized(raw: &str) -> Result<String, String> {
    let file = syn::parse_file(raw).map_err(|e| format!("unsupported Rust source: {e}"))?;
    fn strip(stream: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
        use proc_macro2::{Delimiter, Group, TokenTree};
        let tokens: Vec<_> = stream.into_iter().collect();
        let mut result = proc_macro2::TokenStream::new();
        let mut i = 0;
        while i < tokens.len() {
            if matches!(&tokens[i],TokenTree::Punct(p) if p.as_char()=='#') {
                let mut j = i + 1;
                if matches!(tokens.get(j),Some(TokenTree::Punct(p)) if p.as_char()=='!') {
                    j += 1;
                }
                if let Some(TokenTree::Group(g)) = tokens.get(j) {
                    if g.delimiter() == Delimiter::Bracket
                        && matches!(g.stream().into_iter().next(),Some(TokenTree::Ident(id)) if id=="doc")
                    {
                        i = j + 1;
                        continue;
                    }
                }
            }
            let token = match &tokens[i] {
                TokenTree::Group(g) => {
                    TokenTree::Group(Group::new(g.delimiter(), strip(g.stream())))
                }
                t => t.clone(),
            };
            result.extend([token]);
            i += 1;
        }
        result
    }
    Ok(strip(file.into_token_stream()).to_string())
}

pub(crate) fn same<T: ToTokens>(item: &T, expected: &str, label: &str) -> Result<(), String> {
    let raw = quote!(#item).to_string();
    if normalized(&raw)? != normalized(expected)? {
        return Err(format!("{label}: unsupported source form"));
    }
    Ok(())
}

pub(crate) fn fingerprint(raw: &str) -> Result<String, String> {
    Ok(hex::encode(Sha256::digest(normalized(raw)?.as_bytes())))
}

#[cfg(test)]
mod immutable_tests;

#[cfg(test)]
mod captured_tests {
    use super::*;
    #[test]
    fn captured_inventory_preserves_and_refuses_nonregular_input_names() {
        let root = tempfile::tempdir().unwrap();
        let source = Source::captured_inventory(
            root.path(),
            BTreeMap::from([("data/regular".into(), (b"bytes".to_vec(), false))]),
            ["data/link".into(), "module".into()].into_iter().collect(),
        )
        .unwrap();
        assert!(source.optional("data/link").is_err());
        assert!(source.optional("module/child").is_err());
        assert!(source.paths("data").unwrap().contains(&"data/link".into()));
        assert!(source.committed_files("data").is_err());
        assert_eq!(source.read("data/regular").unwrap(), "bytes");
    }

    #[test]
    fn immutable_reads_use_constant_git_processes() {
        let root = tempfile::tempdir().unwrap();
        let workspace = Source::workspace(root.path()).unwrap();
        workspace.git(&["init", "-q"]).unwrap();
        fs::create_dir(root.path().join("scope")).unwrap();
        for i in 0..64 {
            fs::write(root.path().join(format!("scope/{i}")), format!("bytes {i}")).unwrap();
        }
        workspace.git(&["add", "."]).unwrap();
        workspace
            .git(&[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "fixture",
            ])
            .unwrap();
        let source = Source::tip(root.path(), "HEAD").unwrap();
        crate::git_inputs::tests::GIT_COMMANDS.with(|count| count.set(0));
        for i in 0..64 {
            assert_eq!(
                source.clone().read(&format!("scope/{i}")).unwrap(),
                format!("bytes {i}")
            );
            assert!(!source.executable(&format!("scope/{i}")).unwrap());
        }
        assert_eq!(source.paths("scope").unwrap().len(), 65);
        assert_eq!(source.committed_files("scope").unwrap().len(), 64);
        // Unix reuses one cat-file child; other platforms read each blob fresh (no stable store identity).
        let expected = if cfg!(unix) { 3 } else { 3 + 63 };
        assert_eq!(
            crate::git_inputs::tests::GIT_COMMANDS.with(|count| count.get()),
            expected
        );
    }
    #[test]
    fn captured_views_never_reopen_executor_files_or_git_objects() {
        let root = tempfile::tempdir().unwrap();
        let files = BTreeMap::from([("reports/1/input.bin".into(), (vec![0, 255, 4], true))]);
        let source = Source::captured(root.path(), files).unwrap();
        fs::write(root.path().join("reports"), "now a file, not a directory").unwrap();
        assert_eq!(
            source.optional_bytes("reports/1/input.bin").unwrap(),
            Some(vec![0, 255, 4])
        );
        assert!(source.executable("reports/1/input.bin").unwrap());
        assert_eq!(
            source.paths("reports").unwrap(),
            ["reports/1", "reports/1/input.bin"]
        );
        assert!(source.optional("reports/missing").unwrap().is_none());
        assert!(source.optional("reports/../elsewhere").is_err());
    }
}
