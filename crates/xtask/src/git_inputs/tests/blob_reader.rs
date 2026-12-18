use super::*;
use crate::git_inputs::immutable::Immutable;

fn object(root: &Path, path: &str) -> String {
    String::from_utf8(git(root, &["rev-parse", &format!(":{path}")]).unwrap())
        .unwrap()
        .trim()
        .to_owned()
}

/// Reads once to start the retained cat-file child, then proves a second read reuses it.
fn warm(cache: &Immutable, object: &str) {
    assert_eq!(cache.blob(object).unwrap(), b"initial");
    GIT_COMMANDS.with(|count| count.set(0));
    assert_eq!(cache.blob(object).unwrap(), b"initial");
    // Unix reuses one cat-file child; other platforms read each blob fresh.
    let expected = if cfg!(unix) { 0 } else { 1 };
    assert_eq!(GIT_COMMANDS.with(|count| count.get()), expected);
}

fn fresh(root: &Path, object: &str) -> Result<Vec<u8>, String> {
    git(root, &["cat-file", "blob", object])
}

#[test]
fn retained_reader_preserves_empty_and_multichunk_binary_blobs() {
    let root = fixture();
    let sizes = [0, 8191, 8192, 8193, 65537];
    for size in sizes {
        let bytes: Vec<_> = (0u8..=255).cycle().take(size).collect();
        fs::write(root.path().join(format!("binary-{size}")), bytes).unwrap();
    }
    git(root.path(), &["add", "."]).unwrap();
    let (repo, commit) = batch::commit(root.path());
    let objects: Vec<_> = sizes
        .iter()
        .map(|size| object(root.path(), &format!("binary-{size}")))
        .collect();
    let cache = Immutable::new(&repo, &commit);
    for pass in 0..2 {
        GIT_COMMANDS.with(|count| count.set(0));
        for (size, object) in sizes.iter().zip(&objects) {
            let bytes: Vec<_> = (0u8..=255).cycle().take(*size).collect();
            assert_eq!(cache.blob(object).unwrap(), bytes, "{size}");
        }
        // The warm pass must come from the retained child, not from fresh-read fallback.
        if pass == 1 && cfg!(unix) {
            assert_eq!(GIT_COMMANDS.with(|count| count.get()), 0);
        }
    }
}

#[test]
fn oversized_loose_object_returns_the_single_read_error_without_panicking() {
    let root = fixture();
    let borrowed = batch::commit(root.path());
    let cache = Immutable::new(&borrowed.0, &borrowed.1);
    let object = object(root.path(), "bound");
    warm(&cache, &object);
    // A zlib stream with one stored DEFLATE block and no Adler-32 trailer. Git can read
    // the object header, then fails while streaming the missing huge payload.
    let header = b"blob 9223372036854775808\0";
    let len = u16::try_from(header.len()).unwrap();
    let mut corrupt = vec![0x78, 0x01, 0x01];
    corrupt.extend_from_slice(&len.to_le_bytes());
    corrupt.extend_from_slice(&(!len).to_le_bytes());
    corrupt.extend_from_slice(header);
    let loose = root
        .path()
        .join(format!(".git/objects/{}/{}", &object[..2], &object[2..]));
    fs::remove_file(&loose).unwrap();
    fs::write(loose, corrupt).unwrap();
    let expected = fresh(root.path(), &object);
    assert!(expected.as_ref().unwrap_err().starts_with("git cat-file: "));
    assert_eq!(cache.blob(&object), expected);
    assert_eq!(
        read_cached(root.path(), "bound", Some(&borrowed), Some(&cache)),
        read(root.path(), "bound", Some(&borrowed))
    );
}

#[test]
fn retained_reader_detects_retargeted_gitfile() {
    retarget_git_directory(true);
}

#[test]
fn retained_reader_detects_git_directory_replaced_by_gitfile() {
    retarget_git_directory(false);
}

fn retarget_git_directory(starts_with_gitfile: bool) {
    let root = fixture();
    let other = fixture();
    let (repo, commit) = batch::commit(root.path());
    let object = object(root.path(), "bound");
    let gitdir_b = root.path().join("gitdir-b");
    fs::rename(other.path().join(".git"), &gitdir_b).unwrap();
    fs::remove_file(gitdir_b.join(format!("objects/{}/{}", &object[..2], &object[2..]))).unwrap();
    let gitdir_a = root.path().join("gitdir-a");
    if starts_with_gitfile {
        fs::rename(root.path().join(".git"), &gitdir_a).unwrap();
        fs::write(root.path().join(".git"), "gitdir: gitdir-a\r\n").unwrap();
    }
    let cache = Immutable::new(&repo, &commit);
    warm(&cache, &object);
    if !starts_with_gitfile {
        fs::rename(root.path().join(".git"), &gitdir_a).unwrap();
    }
    fs::write(root.path().join(".git"), "gitdir: gitdir-b\n").unwrap();
    let expected = fresh(root.path(), &object);
    assert!(expected.as_ref().unwrap_err().starts_with("git cat-file: "));
    assert_eq!(cache.blob(&object), expected);
    fs::write(root.path().join(".git"), "gitdir: gitdir-a\n").unwrap();
    assert_eq!(cache.blob(&object).unwrap(), b"initial");
}

#[test]
fn retained_reader_detects_retargeted_common_directory() {
    let root = fixture();
    let other = fixture();
    let (repo, commit) = batch::commit(root.path());
    let object = object(root.path(), "bound");
    let common_a = root.path().join("common-a");
    let common_b = root.path().join("common-b");
    fs::rename(root.path().join(".git"), &common_a).unwrap();
    fs::rename(other.path().join(".git"), &common_b).unwrap();
    fs::remove_file(common_b.join(format!("objects/{}/{}", &object[..2], &object[2..]))).unwrap();
    let gitdir = root.path().join(".git");
    fs::create_dir(&gitdir).unwrap();
    for name in ["HEAD", "index"] {
        fs::copy(common_a.join(name), gitdir.join(name)).unwrap();
    }
    fs::write(gitdir.join("commondir"), "../common-a\r\n").unwrap();
    let cache = Immutable::new(&repo, &commit);
    warm(&cache, &object);
    fs::write(gitdir.join("commondir"), "../common-b\n").unwrap();
    let expected = fresh(root.path(), &object);
    assert!(expected.as_ref().unwrap_err().starts_with("git cat-file: "));
    assert_eq!(cache.blob(&object), expected);
    fs::write(gitdir.join("commondir"), "../common-a\n").unwrap();
    assert_eq!(cache.blob(&object).unwrap(), b"initial");
}

#[cfg(unix)]
#[test]
fn retained_reader_detects_objects_directory_replaced_by_symlink() {
    use std::os::unix::fs::symlink;

    let root = fixture();
    let (repo, commit) = batch::commit(root.path());
    git(root.path(), &["repack", "-ad"]).unwrap();
    git(root.path(), &["prune-packed"]).unwrap();
    let object = object(root.path(), "bound");
    let cache = Immutable::new(&repo, &commit);
    warm(&cache, &object);
    let objects = root.path().join(".git/objects");
    let store_a = root.path().join("store-a");
    let store_b = root.path().join("store-b");
    fs::rename(&objects, &store_a).unwrap();
    fs::create_dir(&store_b).unwrap();
    symlink(&store_b, &objects).unwrap();
    let expected = fresh(root.path(), &object);
    assert!(expected.as_ref().unwrap_err().starts_with("git cat-file: "));
    assert_eq!(cache.blob(&object), expected);
    fs::remove_file(&objects).unwrap();
    symlink(&store_a, &objects).unwrap();
    assert_eq!(cache.blob(&object).unwrap(), b"initial");
}
