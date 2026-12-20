//! Write the profile this checkout would use for a live attempt, for a maintainer to review.
//!
//! It builds the collector and the reviewed test programs in the closed environment and records
//! what it measured. It installs no trust: every file it writes is ordinary reviewed source, and an
//! attempt refuses until the same bytes are on protected staging.
use super::*;
use crate::depth_evidence::{native::cases, CaseIdentity};
use form::context::{expected, Expectations, Fact};

/// Beside the attempts, because each attempt's bundle retains it.
fn toolchain_path(version: &str) -> String {
    format!("cli_manifests/codex/reports/{version}/evidence/native-v1/toolchain.txt")
}
/// Every due obligation with the reviewed cases that prove it.
pub(super) fn mappings(
    view: &mut GitInputs,
    due: BTreeSet<ObligationRef>,
    population: &[CaseIdentity],
    reviewer: &str,
    executor: &str,
) -> Result<Vec<AdequacyMapping>, String> {
    let mut mappings = Vec::new();
    for obligation in due {
        let id = match &obligation.id {
            Some(id) => serde_json::to_value(id).map_err(|_| "invalid obligation id")?,
            None => "M".into(),
        };
        let id = id.as_str().ok_or("invalid obligation id")?;
        let mut assertions = Vec::new();
        for row in cases::rows() {
            if !row.supports(&obligation.operation, id) {
                continue;
            }
            let mut reference = |path: &String| {
                view.required(path)?;
                view.reference(path)
            };
            assertions.push(AssertionBinding {
                case: population
                    .iter()
                    .find(|case| case.name == row.name)
                    .ok_or("a reviewed case is not in the population")?
                    .clone(),
                assertion: reference(&row.assertion)?,
                production_inputs: row
                    .production
                    .iter()
                    .map(reference)
                    .collect::<Result<_, _>>()?,
                counterfactual: row.breaks.clone(),
            });
        }
        if assertions.is_empty() {
            return Err("a due obligation has no reviewed case".into());
        }
        let mapping = AdequacyMapping {
            obligation,
            reviewer_identity: reviewer.into(),
            executor_identity: executor.into(),
            assertions,
        };
        crate::depth_evidence::validate::mapping(&mapping)?;
        mappings.push(mapping);
    }
    Ok(mappings)
}
pub(in crate::depth_evidence::verdict) fn write(
    root: &Path,
    args: form::ProfileArgs,
) -> Result<String, String> {
    let root = &root.canonicalize().map_err(|_| "workspace unavailable")?;
    let executor = format!("github:{}:{}", args.executor_login, args.executor_id);
    if args.reviewer.trim().is_empty() || args.reviewer == executor {
        return Err("the reviewer must be named and must not be the executor".into());
    }
    let mut view = GitInputs::new(root)?;
    let acquired: serde_json::Value =
        serde_json::from_slice(&view.required(installed::ACQUISITION)?)
            .map_err(|_| "invalid native acquisition")?;
    let field = |key: &str| {
        acquired[key]
            .as_str()
            .map(str::to_owned)
            .ok_or("incomplete native acquisition")
    };
    let native = form::Runtime {
        version: field("version")?,
        target: field("target")?,
        executable_sha256: field("binary_sha256")?,
        acquisition: view.reference(installed::ACQUISITION)?,
    };
    let record_path = format!(
        "cli_manifests/codex/reports/{}/depth-record.json",
        native.version
    );
    let record = DepthRecord::parse(
        text(&view.required(&record_path)?)?,
        "codex",
        &native.version,
    )?;
    let due = crate::depth_record::due(&record)?.into_iter().collect();
    let built = crate::depth_ci::native::propose(root)?;
    let population = cases::population(&built.collector, &built.programs())?;
    // A link to a test that does not pass here would fail an attempt after it was registered.
    let uninterrupted = std::sync::atomic::AtomicBool::new(false);
    let executed = producer::execution::tests(
        |program, names| built.run_tests(program, names, &uninterrupted),
        &population,
        &uninterrupted,
    );
    let failing: Vec<_> = population
        .iter()
        .filter(|case| cases::live(case).is_none())
        .filter(|case| {
            !executed
                .iter()
                .any(|r| r.case == **case && r.outcome == CaseOutcome::Passed)
        })
        .map(|case| case.name.as_str())
        .collect();
    if !failing.is_empty() {
        return Err(format!(
            "reviewed tests do not pass in the closed build:\n{}",
            failing.join("\n")
        ));
    }
    let mappings = mappings(&mut view, due, &population, &args.reviewer, &executor)?;
    let mut approved = Vec::new();
    for fact in Fact::ALL {
        let path = expected::source(fact);
        view.required(path)?;
        approved.push(view.reference(path)?);
    }
    let toolchain = toolchain_path(&native.version);
    let intent = installed::Intent {
        schema_version: 1,
        native,
        toolchain: crate::depth_ci::reference(&toolchain, &built.toolchain),
        expectations: Expectations {
            cases: cases::requested(&built.collector)
                .iter()
                .map(|case| expected::case(case, &approved))
                .collect::<Result<_, _>>()?,
        },
    };
    view.verify()?;
    let mut summary = format!(
        "{} cases for {} obligations; all {} reviewed tests passed; collector {}.\n",
        population.len(),
        mappings.len(),
        executed.len(),
        built.collector
    );
    for (path, bytes) in [
        (toolchain.as_str(), built.toolchain),
        (
            crate::depth_ci::native::UNITS,
            producer::canonical(&built.units)?,
        ),
        (producer::INTENT, producer::canonical(&intent)?),
        (producer::MAPPINGS, producer::canonical(&mappings)?),
    ] {
        let limit = match path {
            producer::MAPPINGS => producer::MAPPINGS_BYTES,
            _ => 1_048_576,
        };
        if bytes.len() > limit {
            return Err(format!("{path} exceeds the native payload bound"));
        }
        let full = root.join(path);
        let parent = full.parent().ok_or("missing profile parent")?;
        std::fs::create_dir_all(parent).map_err(|e| format!("create {path}: {e}"))?;
        std::fs::write(&full, &bytes).map_err(|e| format!("write {path}: {e}"))?;
        summary += &format!("Wrote {path} ({} bytes).\n", bytes.len());
    }
    summary += "Nothing ran natively and nothing was approved. Review these files, then land them on staging before a live attempt.";
    Ok(summary)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_due_obligation_gets_its_reviewed_cases_and_none_is_invented() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let mut view = GitInputs::new(&root).unwrap();
        let population = cases::synthetic_population(&"e".repeat(64));
        let obligation = |operation: &str, id: Option<&str>| ObligationRef {
            operation: operation.into(),
            id: id.map(|id| serde_json::from_value(id.into()).unwrap()),
            capability: id.is_none().then(|| "agent_api.run".into()),
            target: "x86_64-unknown-linux-musl".into(),
        };
        let due: BTreeSet<_> = [
            obligation("run-initial", Some("R1")),
            obligation("run-fork", Some("S1")),
            obligation("run-resume", None),
        ]
        .into();
        let got = mappings(
            &mut view,
            due.clone(),
            &population,
            "reviewer",
            "github:a:1",
        )
        .unwrap();
        assert_eq!(
            got.iter()
                .map(|m| m.obligation.clone())
                .collect::<BTreeSet<_>>(),
            due
        );
        for mapping in &got {
            let live = mapping
                .assertions
                .iter()
                .filter(|a| cases::live(&a.case).is_some())
                .count();
            assert!(live > 0 && live < mapping.assertions.len());
        }
        let absent = [obligation("run-initial", Some("S1"))].into();
        assert!(mappings(&mut view, absent, &population, "reviewer", "github:a:1").is_err());
    }
}
