use super::{effect, input::View, manifest, Effect};
use crate::runtime_advertising::{revision::Revision, source::normalized};
use crate::support_matrix::{
    render_agent_api_runtime_support_data_from_projection, render_runtime_support_lists,
    RuntimeSupportProjectionRecord,
};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};

const TABLE_LOOKUP: &str = "fn runtime_family_records(runtime_family: &str) -> Option<&'static [EmbeddedRuntimeSupportRecord]> { RUNTIME_SUPPORT.iter().find(|(family, _)| *family == runtime_family).map(|(_, records)| *records) }";
/// The agents with embedded versions, and whether the generated file has the table that finds them.
/// A revision before that table names each agent in the selector.
fn families(view: &View) -> Result<(Vec<String>, bool), String> {
    let raw = view
        .source
        .read("crates/agent_api/src/runtime_support.rs")?;
    let file = syn::parse_file(&raw).map_err(|e| e.to_string())?;
    let functions: Vec<_> = file
        .items
        .iter()
        .filter_map(|i| {
            if let syn::Item::Fn(f) = i {
                (f.sig.ident == "runtime_family_records").then_some(f)
            } else {
                None
            }
        })
        .collect();
    if functions.len() != 1 {
        return Err("unsupported embedded runtime family selector".into());
    }
    let function = functions[0];
    let includes=file.items.iter().filter(|i|matches!(i,syn::Item::Macro(m) if m.to_token_stream().to_string()=="include ! (\"runtime_support_data.rs\") ;")).count();
    if includes != 1
        || file.items.iter().any(
            |i| matches!(i,syn::Item::Const(c) if c.ident.to_string().ends_with("RUNTIME_SUPPORT")),
        )
    {
        return Err("unsupported embedded runtime data binding".into());
    }
    if normalized(&function.to_token_stream().to_string())? == normalized(TABLE_LOOKUP)? {
        let names = table_families(view)?;
        return Ok((names, true));
    }
    let [syn::Stmt::Expr(syn::Expr::Match(m), None)] = function.block.stmts.as_slice() else {
        return Err("unsupported embedded family selector body".into());
    };
    let mut names = BTreeSet::new();
    for arm in &m.arms {
        match &arm.pat {
            syn::Pat::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) => {
                if !names.insert(s.value()) {
                    return Err("duplicate embedded family".into());
                }
            }
            syn::Pat::Wild(_) => {}
            _ => return Err("unsupported embedded family predicate".into()),
        }
    }
    let mut arms = String::new();
    for name in &names {
        if view.registry.find(name).is_none() {
            return Err("unknown embedded runtime family".into());
        }
        arms.push_str(&format!(
            "{name:?} => Some({}_RUNTIME_SUPPORT),",
            name.to_uppercase()
        ));
    }
    let expected=format!("fn runtime_family_records(runtime_family: &str) -> Option<&'static [EmbeddedRuntimeSupportRecord]> {{ match runtime_family {{ {arms} _ => None, }} }}");
    if normalized(&function.to_token_stream().to_string())? != normalized(&expected)? {
        return Err("unsupported embedded runtime family selector semantics".into());
    }
    Ok((names.into_iter().collect(), false))
}
/// The agents that the generated table names. The comparison of the whole file checks the rest.
fn table_families(view: &View) -> Result<Vec<String>, String> {
    let path = crate::support_matrix::AGENT_API_RUNTIME_SUPPORT_DATA_OUTPUT_PATH;
    let raw = view.source.read(path)?;
    let file = syn::parse_file(&raw).map_err(|e| format!("{path}: {e}"))?;
    let table = file.items.iter().find_map(|item| match item {
        syn::Item::Const(c) if c.ident == "RUNTIME_SUPPORT" => Some(&c.expr),
        _ => None,
    });
    let unsupported = || format!("{path}: unsupported table of agents");
    let Some(syn::Expr::Reference(table)) = table.map(|table| &**table) else {
        return Err(unsupported());
    };
    let syn::Expr::Array(rows) = &*table.expr else {
        return Err(unsupported());
    };
    let names = rows.elems.iter().map(|row| match row {
        syn::Expr::Tuple(row) => match row.elems.first() {
            Some(syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(name),
                ..
            })) => Ok(name.value()),
            _ => Err(unsupported()),
        },
        _ => Err(unsupported()),
    });
    names.collect()
}
fn projection(view: &View) -> Result<BTreeMap<(String, String), Option<String>>, String> {
    let (families, has_table) = families(view)?;
    let mut projection = Vec::new();
    let mut values = BTreeMap::new();
    for family in &families {
        let root = &view
            .registry
            .find(family)
            .ok_or("missing runtime family root")?
            .manifest_root;
        for target in manifest::targets(view, root)? {
            let pointer =
                manifest::pointer_path(view, root, "latest_validated_by_target", Some(&target))?;
            let version = manifest::pointer(view, &pointer)?;
            if let Some(version) = &version {
                let path = format!("{root}/versions/{version}.json");
                let metadata = view.json(&path)?;
                if metadata["semantic_version"] != *version || metadata["schema_version"] != 1 {
                    return Err(format!("{path}: invalid embedded runtime version"));
                }
            }
            values.insert((family.clone(), target.clone()), version.clone());
            projection.push(RuntimeSupportProjectionRecord {
                runtime_family: family.clone(),
                target_triple: target,
                latest_validated: version,
            });
        }
    }
    projection.sort_by(|a, b| {
        (&a.runtime_family, &a.target_triple).cmp(&(&b.runtime_family, &b.target_triple))
    });
    let expected = if has_table {
        render_agent_api_runtime_support_data_from_projection(&projection)
    } else {
        render_runtime_support_lists(&projection)
    };
    let path = crate::support_matrix::AGENT_API_RUNTIME_SUPPORT_DATA_OUTPUT_PATH;
    if normalized(&view.source.read(path)?)? != normalized(&expected)? {
        return Err(format!(
            "{path}: differs from its revision's runtime projection"
        ));
    }
    Ok(values)
}
/// Everything the adapter crate embeds and advertises, for a revision that must be complete.
pub(super) fn detect(
    before: &View,
    after: &View,
    effects: &mut BTreeSet<Effect>,
) -> Result<(), String> {
    support(before, after, effects)?;
    advertising(before, after, effects)
}
/// The same for a neutral proposal, which holds only files it changes. An adapter crate it leaves
/// alone says nothing new about this agent, also while another agent's backend is incomplete.
pub(super) fn detect_own(
    before: &View,
    after: &View,
    effects: &mut BTreeSet<Effect>,
) -> Result<(), String> {
    use crate::runtime_advertising::{features, projection, DATA};
    let data = crate::support_matrix::AGENT_API_RUNTIME_SUPPORT_DATA_OUTPUT_PATH;
    let agent = &after.entry.agent_id;
    let mut complete = false;
    for (path, text) in after.source.proposed_files() {
        if path == data {
            let item = format!("{}_RUNTIME_SUPPORT", agent.to_uppercase());
            if stated(before, data, &item)? != stated(after, data, &item)? {
                support(before, after, effects)?;
            } else {
                projection(after)?;
            }
        } else if path == DATA {
            let expected = projection::render(&projection::project(&after.registry)?);
            if normalized(text)? != normalized(&expected)? {
                return Err("runtime advertising data is stale or unsupported".into());
            }
            let item = agent.to_uppercase();
            complete |= stated(before, DATA, &item)? != stated(after, DATA, &item)?;
        } else if path == "Cargo.toml" {
            features::check_workspace_manifest(text)?;
        } else {
            complete |= path.starts_with("crates/agent_api/") || path.starts_with(".cargo/");
        }
    }
    if complete {
        return detect(before, after, effects);
    }
    Ok(())
}
/// One agent's generated item in a generated file, whatever its formatting.
fn stated(view: &View, path: &str, item: &str) -> Result<Option<String>, String> {
    let file = syn::parse_file(&view.source.read(path)?).map_err(|e| format!("{path}: {e}"))?;
    let mut found = file.items.iter().filter(|i| match i {
        syn::Item::Const(c) => c.ident == item,
        syn::Item::Static(s) => s.ident == item,
        _ => false,
    });
    let first = found.next();
    if found.next().is_some() {
        return Err(format!("{path}: duplicate {item}"));
    }
    first
        .map(|item| normalized(&item.to_token_stream().to_string()))
        .transpose()
}
fn support(before: &View, after: &View, effects: &mut BTreeSet<Effect>) -> Result<(), String> {
    let old = projection(before)?;
    let now = projection(after)?;
    for ((agent, target), version) in now {
        if agent != after.entry.agent_id {
            continue;
        }
        if let Some(version) = version {
            if old.get(&(agent, target.clone())).and_then(Option::as_ref) != Some(&version) {
                effect(
                    effects,
                    &version,
                    Some(&target),
                    crate::support_matrix::AGENT_API_RUNTIME_SUPPORT_DATA_OUTPUT_PATH,
                    "embedded runtime support",
                );
            }
        }
    }
    Ok(())
}
/// Recorded target labels are interpreted explicitly; gated-label grammar remains D5's.
pub(super) fn host(target: &str) -> Result<(&str, &str), String> {
    match target {
        "x86_64-unknown-linux-musl" | "x86_64-unknown-linux-gnu" | "linux-x64" => {
            Ok(("linux", "x86_64"))
        }
        "aarch64-unknown-linux-musl" | "aarch64-unknown-linux-gnu" | "linux-arm64" => {
            Ok(("linux", "aarch64"))
        }
        "x86_64-apple-darwin" | "darwin-x64" => Ok(("macos", "x86_64")),
        "aarch64-pc-windows-msvc" | "win32-arm64" => Ok(("windows", "aarch64")),
        "aarch64-apple-darwin" | "darwin-arm64" => Ok(("macos", "aarch64")),
        "x86_64-pc-windows-msvc" | "win32-x64" => Ok(("windows", "x86_64")),
        _ => Err(format!("unresolved advertising target label {target}")),
    }
}
fn advertising(before: &View, after: &View, effects: &mut BTreeSet<Effect>) -> Result<(), String> {
    let old = Revision::previous(&before.source, &before.registry)?;
    let now = Revision::with_registry(&after.source, &after.registry)?;
    for added in now.additions(&old)? {
        if added.agent != after.entry.agent_id {
            continue;
        }
        for (version, enrollment) in after.enrollments() {
            let mut claimed = enrollment.capabilities.iter();
            if !claimed.any(|c| c.id == added.capability) {
                continue;
            }
            for target in crate::support_matrix::depth::enrolled_targets(enrollment) {
                let (os, arch) = host(target)?;
                if now.host_cell(&old, os, arch) == (added.os.as_str(), added.arch.as_str()) {
                    effect(
                        effects,
                        version,
                        Some(target),
                        "crates/agent_api/src/runtime_advertising/data.rs",
                        &format!("runtime advertising {}", added.capability),
                    );
                }
            }
        }
    }
    Ok(())
}
