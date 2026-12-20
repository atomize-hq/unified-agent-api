//! What built and linked the closed programs, as content identities.
use super::*;

pub(in crate::depth_ci) fn identity(path: &Path) -> Result<String, String> {
    Ok(reference("", &fs::read(path).map_err(|e| e.to_string())?).sha256)
}
fn fingerprint(path: &Path, base: &Path, rows: &mut Vec<(String, String)>) -> Result<(), String> {
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            fingerprint(&entry.path(), base, rows)?
        } else if kind.is_file() {
            rows.push((
                entry
                    .path()
                    .strip_prefix(base)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .into_owned(),
                identity(&entry.path())?,
            ));
        } else {
            return Err("unsupported toolchain/output symlink or file type".into());
        }
        if rows.len() > 4096 {
            return Err("toolchain/output inventory bounds exceeded".into());
        }
    }
    Ok(())
}
pub(in crate::depth_ci) fn toolchain(
    env: &BuildEnv,
    executables: &[&Path],
    scripts: &[Value],
) -> Result<String, String> {
    let mut standard = vec![];
    let stdlib = env.sysroot.join("lib/rustlib").join(TARGET).join("lib");
    fingerprint(&stdlib, &stdlib, &mut standard)?;
    standard.sort();
    let version = required(env.command(&env.rustc).arg("-Vv"), 65536)?;
    if !version
        .lines()
        .any(|l| l == format!("release: {TOOLCHAIN}"))
    {
        return Err("unrecognized Rust release".into());
    }
    let mut native = BTreeMap::new();
    for tool in ["cc", "ld"] {
        let path = PathBuf::from("/usr/bin").join(tool);
        native.insert(tool.to_owned(),json!({"sha256":identity(&fs::canonicalize(&path).map_err(|e|e.to_string())?)?,"version":required(env.command(&path).arg("--version"),65536)?}));
    }
    let mut linked = BTreeMap::new();
    for executable in executables {
        let libraries = required(
            env.command(Path::new("/usr/bin/ldd")).arg(executable),
            65536,
        )?;
        for word in libraries.split_whitespace().filter(|s| s.starts_with('/')) {
            let path = Path::new(word);
            linked.insert(
                path.file_name()
                    .ok_or("invalid linked library")?
                    .to_string_lossy()
                    .into_owned(),
                identity(path)?,
            );
        }
    }
    let mut generated = vec![];
    for script in scripts {
        if !script["linked_libs"].as_array().is_some_and(Vec::is_empty)
            || !script["linked_paths"].as_array().is_some_and(Vec::is_empty)
        {
            return Err("native build script linkage is unsupported".into());
        }
        let out = Path::new(
            script["out_dir"]
                .as_str()
                .ok_or("missing build script outputs")?,
        );
        let mut files = vec![];
        fingerprint(out, out, &mut files)?;
        files.sort();
        generated.push(json!({"package_id":script["package_id"],"cfgs":script["cfgs"],"env":script["env"],"files":files}));
    }
    generated.sort_by_key(Value::to_string);
    serde_json::to_string(&json!({"rustc":version,"rustc_sha256":identity(&env.rustc)?,"cargo":required(env.command(&env.cargo).arg("-Vv"),65536)?,"cargo_sha256":identity(&env.cargo)?,"standard_library":standard,"native_tools":native,"runtime_libraries":linked,"build_scripts":generated})).map_err(|e|e.to_string())
}
