//! Whether the programs a turn runs are complete in themselves. Only their headers are read, and
//! the code-mode host's bytes for its digest.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
const MAX_HEADERS: u64 = 1_048_576;
/// The program native Codex starts from its own folder to run a code-mode model's tools.
pub const CODE_MODE_HOST: &str = "codex-code-mode-host";
/// True when `program` and the code-mode host beside it are each complete in themselves and the
/// host's digest is `host_sha256`. Native starts that host for a model whose tools run in code
/// mode, so the program's own digest does not cover all the code a turn runs.
pub fn with_reviewed_host(program: &Path, host_sha256: &str) -> bool {
    let Some(host) = program.parent().map(|dir| dir.join(CODE_MODE_HOST)) else {
        return false;
    };
    self_contained(program)
        && self_contained(&host)
        && digest(&host).as_deref() == Some(host_sha256)
}
fn digest(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    std::io::copy(&mut File::open(path).ok()?, &mut hasher).ok()?;
    Some(hex::encode(hasher.finalize()))
}
/// True for a 64-bit little-endian ELF program that names no interpreter and no shared library.
/// Such a program's own digest covers all the code it starts with; anything else, a script or a
/// launcher included, depends on files that digest does not cover.
pub fn self_contained(path: &Path) -> bool {
    inspect(path).unwrap_or(false)
}
fn number(bytes: &[u8], at: usize, size: usize) -> Option<u64> {
    let mut value = [0; 8];
    value[..size].copy_from_slice(bytes.get(at..at + size)?);
    Some(u64::from_le_bytes(value))
}
fn inspect(path: &Path) -> Option<bool> {
    let mut file = File::open(path).ok()?;
    let mut header = [0; 64];
    file.read_exact(&mut header).ok()?;
    if header[..6] != *b"\x7fELF\x02\x01" {
        return Some(false);
    }
    let mut section = |at: u64, len: u64| -> Option<Vec<u8>> {
        if len > MAX_HEADERS {
            return None;
        }
        let mut bytes = vec![0; usize::try_from(len).ok()?];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    };
    let (size, count) = (number(&header, 54, 2)?, number(&header, 56, 2)?);
    if size != 56 || count == 0 {
        return None;
    }
    let table = section(number(&header, 32, 8)?, size * count)?;
    for entry in table.chunks_exact(56) {
        match number(entry, 0, 4)? {
            // PT_INTERP: started by a dynamic loader.
            3 => return Some(false),
            // PT_DYNAMIC: a static position-independent program has one, without DT_NEEDED.
            2 => {
                let dynamic = section(number(entry, 8, 8)?, number(entry, 32, 8)?)?;
                for tag in dynamic.chunks_exact(16) {
                    match number(tag, 0, 8)? {
                        0 => break,
                        1 => return Some(false),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Some(true)
}
