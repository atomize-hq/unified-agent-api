//! Whether one program is complete in itself. Only its headers are read.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
const MAX_HEADERS: u64 = 1_048_576;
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
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_script_a_linked_program_and_a_truncated_file_are_not_self_contained() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("script");
        std::fs::write(&script, "#!/bin/sh\nexec codex \"$@\"\n").unwrap();
        assert!(!self_contained(&script));
        assert!(!self_contained(&dir.path().join("missing")));
        #[cfg(target_os = "linux")]
        {
            let linked = std::env::current_exe().unwrap();
            assert!(!self_contained(&linked));
            let cut = dir.path().join("cut");
            std::fs::write(&cut, &std::fs::read(linked).unwrap()[..80]).unwrap();
            assert!(!self_contained(&cut));
        }
    }
    #[test]
    fn a_program_without_interpreter_or_libraries_is_self_contained() {
        // A header with one loadable segment, then the same with an added DT_NEEDED entry.
        let program = |needed: bool| {
            let mut bytes = vec![0u8; 64 + 2 * 56 + 32];
            bytes[..6].copy_from_slice(b"\x7fELF\x02\x01");
            bytes[32..40].copy_from_slice(&64u64.to_le_bytes());
            bytes[54..56].copy_from_slice(&56u16.to_le_bytes());
            bytes[56..58].copy_from_slice(&2u16.to_le_bytes());
            bytes[64] = 1;
            bytes[120] = 2;
            bytes[128..136].copy_from_slice(&176u64.to_le_bytes());
            bytes[152..160].copy_from_slice(&32u64.to_le_bytes());
            bytes[176] = u8::from(needed);
            bytes
        };
        let dir = tempfile::tempdir().unwrap();
        for (needed, expected) in [(false, true), (true, false)] {
            let path = dir.path().join(format!("program-{needed}"));
            std::fs::write(&path, program(needed)).unwrap();
            assert_eq!(self_contained(&path), expected);
        }
    }
}
