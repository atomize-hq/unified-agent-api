//! Opaque read-only results. Neither a digest callback nor a public Verdict constructs these.
use super::*;
use crate::depth_record::{DepthRecord, DepthResult};
use std::collections::BTreeMap;

// This private in-memory seal includes schema version and acceptance entries. It is separate
// from the acceptance digest, whose deliberate exclusion of entries prevents self-reference.
fn seal(record: &DepthRecord) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

#[derive(Debug, Clone, Default)]
pub struct EvidenceVerdicts {
    record_seal: Option<String>,
    results: BTreeMap<ObligationRef, DepthResult>,
}
impl EvidenceVerdicts {
    /// Host-taking evaluation (CP-P1): authenticate the complete population for exactly `record`
    /// through the caller's borrowed evidence host. It never resolves a binding from `workspace`,
    /// never trusts E labels, and seals the verdicts to `record` alone, so an entry appended
    /// later reads unverified until evaluated again.
    pub(crate) fn authenticate(
        workspace: &std::path::Path,
        record: &DepthRecord,
        host: &crate::isolated_maintenance::EvidenceHost,
    ) -> Result<Self, String> {
        super::verdict::isolated_record_results(workspace, record, Some(host))
    }
    pub(crate) fn result(&self, record: &DepthRecord, obligation: &ObligationRef) -> DepthResult {
        if seal(record).ok().as_ref() != self.record_seal.as_ref() {
            return DepthResult::Unverified;
        }
        self.results
            .get(obligation)
            .copied()
            .unwrap_or(DepthResult::Unverified)
    }
}

/// Production-origin proof for exactly `record`. Only the live Codex proof ever gave one, and nothing
/// collects or confirms that any more, so outside tests every production result reads unverified.
/// Isolated evidence never reaches it.
pub(crate) fn production_results(
    _workspace: &std::path::Path,
    _record: &DepthRecord,
) -> Result<EvidenceVerdicts, String> {
    #[cfg(test)]
    match STAND_IN.get() {
        Some(StandIn::Proved) => return Ok(test_results(Some(_record))),
        Some(StandIn::Refuted | StandIn::Silent) => return Ok(EvidenceVerdicts::default()),
        None => {}
    }
    Ok(EvidenceVerdicts::default())
}
/// The same for final integration, which must refuse when the evidence host gives no answer: results
/// that merely could not be looked up must not pass for results that no longer hold.
pub(crate) fn integration_results(
    _workspace: &std::path::Path,
    _record: &DepthRecord,
) -> Result<EvidenceVerdicts, String> {
    #[cfg(test)]
    if let Some(stand_in) = STAND_IN.get() {
        return match stand_in {
            StandIn::Silent => Err("no answer from the evidence host".into()),
            _ => production_results(_workspace, _record),
        };
    }
    Ok(EvidenceVerdicts::default())
}
/// What the shared publications state for `record`, for whoever regenerates or checks them. Only for
/// readers: the owning routes use [`production_results`], and final integration
/// [`integration_results`].
pub(crate) fn publication_results(
    _workspace: &std::path::Path,
    _record: &DepthRecord,
) -> Result<EvidenceVerdicts, String> {
    #[cfg(test)]
    if let Some(stand_in) = STAND_IN.get() {
        return match stand_in {
            StandIn::Refuted => Ok(EvidenceVerdicts::default()),
            _ => Ok(test_results(Some(_record))),
        };
    }
    Ok(EvidenceVerdicts::default())
}

#[cfg(test)]
#[derive(Clone, Copy)]
enum StandIn {
    Proved,
    Refuted,
    Silent,
}
#[cfg(test)]
thread_local! { static STAND_IN: std::cell::Cell<Option<StandIn>> = const { std::cell::Cell::new(None) }; }
#[cfg(test)]
fn with_stand_in<T>(stand_in: StandIn, body: impl FnOnce() -> T) -> T {
    struct Restore(Option<StandIn>);
    impl Drop for Restore {
        fn drop(&mut self) {
            STAND_IN.set(self.0);
        }
    }
    let _restore = Restore(STAND_IN.replace(Some(stand_in)));
    body()
}
/// Stand in for an answering evidence host: `body` sees production confirm exactly what E states.
/// Only the host answer is replaced; every consumer still runs its own production route.
#[cfg(test)]
pub(crate) fn with_proved_production<T>(body: impl FnOnce() -> T) -> T {
    with_stand_in(StandIn::Proved, body)
}
/// Stand in for a host whose answer no longer supports the evidence.
#[cfg(test)]
pub(crate) fn with_refuted_production<T>(body: impl FnOnce() -> T) -> T {
    with_stand_in(StandIn::Refuted, body)
}
/// Stand in for a host nobody can ask after the last commit published exactly what E states.
#[cfg(test)]
pub(crate) fn with_silent_production<T>(body: impl FnOnce() -> T) -> T {
    with_stand_in(StandIn::Silent, body)
}
#[cfg(test)]
pub(crate) fn test_results(record: Option<&DepthRecord>) -> EvidenceVerdicts {
    let Some(record) = record else {
        return EvidenceVerdicts::default();
    };
    EvidenceVerdicts {
        record_seal: seal(record).ok(),
        results: record
            .execution
            .iter()
            .flat_map(|e| &e.results)
            .map(|r| (r.obligation.clone(), r.result))
            .collect(),
    }
}

pub(super) fn evaluated_many(
    record: &DepthRecord,
    results: BTreeMap<ObligationRef, DepthResult>,
) -> Result<EvidenceVerdicts, String> {
    Ok(EvidenceVerdicts {
        record_seal: Some(seal(record)?),
        results,
    })
}
/// Authenticate and evaluate only the compiled isolated Codex CORE profile; no production origin.
pub fn evaluate_isolated_record(
    workspace: &std::path::Path,
    record: &DepthRecord,
) -> Result<EvidenceVerdicts, String> {
    super::verdict::isolated_record_results(workspace, record, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The live Codex proof was the only production producer. Without it a record may claim what it
    /// likes: no reader may take that for proof.
    #[test]
    fn every_production_obligation_reads_unverified_whatever_the_record_claims() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let path = root.join("cli_manifests/codex/reports/0.156.1/depth-record.json");
        let raw = std::fs::read_to_string(path).unwrap();
        let mut record = DepthRecord::parse(&raw, "codex", "0.156.1").unwrap();
        let due = crate::depth_record::due(&record).unwrap();
        assert_eq!(due.len(), 53);
        let stated = serde_json::to_value(&record).unwrap();
        let evidence = serde_json::json!([{"path": "claimed.json", "sha256": "a".repeat(64)}]);
        let results = due.iter().map(|obligation| {
            serde_json::json!({"obligation": obligation, "result": "verified", "evidence": evidence})
        });
        let claimed = serde_json::from_value(serde_json::json!({
            "identity": "a".repeat(64), "policy_identity": stated["policy"]["identity"],
            "obligations_identity": stated["obligations"]["identity"],
            "results": results.collect::<Vec<_>>(),
            "reuse_bindings": [], "debt_grants": [], "debt_retired": []
        }));
        for execution in [None, Some(claimed.unwrap())] {
            record.execution = execution;
            for read in [production_results, integration_results, publication_results] {
                let results = read(&root, &record).unwrap();
                for obligation in &due {
                    let result = results.result(&record, obligation);
                    assert_eq!(result, DepthResult::Unverified, "{obligation:?}");
                }
            }
        }
    }
    #[test]
    fn opaque_results_do_not_survive_a_changed_record() {
        let mut record = crate::depth_ci::profile::Profile::Core
            .record(include_str!("../../tests/fixtures/depth-core/record.json"))
            .unwrap();
        let obligation = crate::depth_ci::profile::Profile::Core
            .obligations(&record)
            .remove(0);
        let results = evaluated_many(
            &record,
            BTreeMap::from([(obligation.clone(), DepthResult::Verified)]),
        )
        .unwrap();
        assert_eq!(results.result(&record, &obligation), DepthResult::Verified);
        record.policy.path_enabled = false;
        assert_eq!(
            results.result(&record, &obligation),
            DepthResult::Unverified
        );
    }
    #[test]
    fn opaque_results_do_not_survive_entry_append_remove_or_reorder() {
        use crate::depth_record::AcceptanceEntry;
        let mut record = crate::depth_ci::profile::Profile::Core
            .record(include_str!("../../tests/fixtures/depth-core/record.json"))
            .unwrap();
        let obligation = crate::depth_ci::profile::Profile::Core
            .obligations(&record)
            .remove(0);
        let first = AcceptanceEntry::Promotion {
            targets: vec!["first".into()],
            record_sha256: record.stated_sha256().unwrap(),
        };
        let second = AcceptanceEntry::Promotion {
            targets: vec!["second".into()],
            record_sha256: record.stated_sha256().unwrap(),
        };
        record.acceptance_entries = vec![first, second];
        for test_constructor in [false, true] {
            if test_constructor {
                // The private acceptance-test seam seals the same complete record.
                let raw = serde_json::to_value(&record).unwrap();
                record.execution = Some(
                    serde_json::from_value(serde_json::json!({
                        "identity": "a".repeat(64), "policy_identity": raw["policy"]["identity"],
                        "obligations_identity": raw["obligations"]["identity"],
                        "results": [{"obligation": obligation, "result":"verified", "evidence":[]}],
                        "reuse_bindings":[], "debt_grants":[], "debt_retired":[]
                    }))
                    .unwrap(),
                );
            }
            let results = if test_constructor {
                test_results(Some(&record))
            } else {
                evaluated_many(
                    &record,
                    BTreeMap::from([(obligation.clone(), DepthResult::Verified)]),
                )
                .unwrap()
            };
            assert_eq!(results.result(&record, &obligation), DepthResult::Verified);
            for mutation in 0..3 {
                let mut changed = record.clone();
                match mutation {
                    0 => changed
                        .acceptance_entries
                        .push(changed.acceptance_entries[0].clone()),
                    1 => {
                        changed.acceptance_entries.pop();
                    }
                    _ => changed.acceptance_entries.swap(0, 1),
                }
                assert_eq!(
                    record.stated_sha256().unwrap(),
                    changed.stated_sha256().unwrap()
                );
                assert_eq!(
                    results.result(&changed, &obligation),
                    DepthResult::Unverified,
                    "constructor {test_constructor}, mutation {mutation}"
                );
            }
        }
    }
}
