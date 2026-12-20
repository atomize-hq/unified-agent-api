//! Fixed native request population shared by registration, execution and journal recovery, and the
//! reviewed table that says what each case proves.
use super::CaseIdentity;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};
pub const REQUEST_TIMEOUT_SECONDS: u64 = 30;
/// A turn that runs a tool and may wait for the application's decision.
pub const EFFECT_TIMEOUT_SECONDS: u64 = 90;
pub const ATTEMPT_TIMEOUT_SECONDS: u64 = (2 * CONTINUITY.len() + REJECTED.len()) as u64
    * REQUEST_TIMEOUT_SECONDS
    + (WRITES.len() + DECISIONS.len() + WRITES.len()) as u64 * EFFECT_TIMEOUT_SECONDS
    + 60;
pub const VARIANTS: [&str; 3] = ["unattended", "interactive", "external"];
const CONTINUITY: [&str; 20] = [
    "initial",
    "resume-last",
    "resume-id",
    "fork-last",
    "fork-id",
    "strict-initial",
    "strict-resume-id",
    "strict-fork-id",
    "refuse-initial",
    "refuse-resume-id",
    "refuse-fork-id",
    "cancel-resume-last",
    "cancel-resume-id",
    "cancel-fork-last",
    "cancel-fork-id",
    "cancel",
    "no-match-resume-last",
    "no-match-resume-id",
    "no-match-fork-last",
    "no-match-fork-id",
];
/// Requests only native can refuse. An unattended run may not ask for the value they carry.
const REJECTED: [&str; 3] = ["reject-initial", "reject-resume-id", "reject-fork-id"];
const WRITES: [&str; 3] = ["write-initial", "write-resume-id", "write-fork-id"];
const DECISIONS: [&str; 12] = [
    "allow-command-initial",
    "deny-command-initial",
    "allow-file-initial",
    "deny-file-initial",
    "allow-command-resume-id",
    "deny-command-resume-id",
    "allow-file-resume-id",
    "deny-file-resume-id",
    "allow-command-fork-id",
    "deny-command-fork-id",
    "allow-file-fork-id",
    "deny-file-fork-id",
];
/// Every step of one variant, in the order it runs. An external run holds only its effect cases.
pub fn steps(variant: &str) -> Vec<&'static str> {
    match variant {
        "unattended" => CONTINUITY.iter().chain(&WRITES).copied().collect(),
        "interactive" => CONTINUITY
            .iter()
            .chain(&REJECTED)
            .chain(&DECISIONS)
            .copied()
            .collect(),
        "external" => WRITES.to_vec(),
        _ => vec![],
    }
}
/// The tool effect a step asks native for, when it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// One command inside the project and one outside it, with nobody to ask.
    Write,
    /// One command or patch outside the project, which native may run only if the application agrees.
    Command {
        allow: bool,
    },
    File {
        allow: bool,
    },
}
pub fn effect(step: &str) -> Option<Effect> {
    let (kind, _) = split(step);
    match kind {
        "write-" => Some(Effect::Write),
        "allow-command-" => Some(Effect::Command { allow: true }),
        "deny-command-" => Some(Effect::Command { allow: false }),
        "allow-file-" => Some(Effect::File { allow: true }),
        "deny-file-" => Some(Effect::File { allow: false }),
        _ => None,
    }
}
/// Whether a case also allows one folder outside the project. A fork cannot name any, and an
/// external run has no native sandbox that would keep it from one.
pub fn extra_folder(variant: &str, step: &str) -> bool {
    variant == "unattended"
        && effect(step) == Some(Effect::Write)
        && !operation(step).starts_with("fork")
}
fn split(step: &str) -> (&str, &str) {
    for kind in [
        "cancel-",
        "no-match-",
        "strict-",
        "refuse-",
        "reject-",
        "write-",
        "allow-command-",
        "deny-command-",
        "allow-file-",
        "deny-file-",
    ] {
        if let Some(operation) = step.strip_prefix(kind) {
            return (kind, operation);
        }
    }
    ("", step)
}
pub fn operation(step: &str) -> &str {
    if step == "cancel" {
        "initial"
    } else {
        split(step).1
    }
}
/// Whether native may be stopped before it records a turn or accepts one.
pub fn interrupted(step: &str) -> bool {
    step.starts_with("cancel")
}
/// Whether a step asks for the narrowest policy and sandbox instead of the variant's usual ones.
pub fn strict(step: &str) -> bool {
    step.starts_with("strict-")
}
/// Whether the wrapper itself must refuse a step's requests, before it starts any program.
pub fn refused(step: &str) -> bool {
    step.starts_with("refuse-")
}
/// Whether native must refuse a step's request.
pub fn rejected(step: &str) -> bool {
    step.starts_with("reject-")
}
/// Whether a step must end without a session: none matches, or its request is refused.
pub fn sessionless(step: &str) -> bool {
    step.starts_with("no-match-") || refused(step) || rejected(step)
}
/// The depth operation a step exercises.
fn promise(step: &str) -> &'static str {
    match operation(step) {
        s if s.starts_with("resume") => "run-resume",
        s if s.starts_with("fork") => "run-fork",
        _ => "run-initial",
    }
}
const LIVE: &str = "codex-native/";
pub fn live_name(variant: &str, step: &str) -> String {
    format!("{LIVE}{variant}/{step}")
}
/// The variant and step of a live case, or `None` for a reused test.
pub fn live(case: &CaseIdentity) -> Option<(&str, &str)> {
    case.name.strip_prefix(LIVE)?.split_once('/')
}
/// The live cases the collector runs, in order.
pub fn requested(collector: &str) -> Vec<CaseIdentity> {
    VARIANTS
        .iter()
        .flat_map(|variant| {
            steps(variant).into_iter().map(move |step| CaseIdentity {
                name: live_name(variant, step),
                executable_sha256: collector.into(),
            })
        })
        .collect()
}

const TABLE: &str = include_str!("../../../data/depth-native-cases-v1.toml");
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    schema_version: u64,
    live_checks: Vec<String>,
    production: BTreeMap<String, String>,
    program: Vec<ProgramRow>,
    live: Vec<LiveRow>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgramRow {
    target: String,
    package: String,
    family: String,
    cases: Vec<TestRow>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TestRow {
    test: String,
    /// The file that holds the assertion, when the program takes it from another place.
    assertion: Option<String>,
    operations: Vec<String>,
    family: Option<String>,
    proves: Vec<String>,
    production: Vec<String>,
    breaks: String,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveRow {
    steps: Vec<String>,
    variants: Vec<String>,
    families: Vec<String>,
    proves: Vec<String>,
    production: Vec<String>,
    breaks: String,
}
/// One reviewed case, independent of any build.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    /// The test program that runs it; `None` for a live case.
    pub program: Option<String>,
    pub operations: BTreeSet<&'static str>,
    pub families: BTreeSet<String>,
    pub proves: BTreeSet<String>,
    /// The file that holds the assertion.
    pub assertion: String,
    pub production: BTreeSet<String>,
    pub breaks: String,
}
impl Row {
    /// Whether this case supports `id` (or `M`) of `operation`. Sessions have no initial promise.
    pub fn supports(&self, operation: &str, id: &str) -> bool {
        self.operations.contains(operation)
            && self.proves.contains(id)
            && !(id == "S1" && operation == "run-initial")
    }
}
const COLLECTOR: &str = "crates/xtask/examples/codex_native_results.rs";
pub fn rows() -> &'static [Row] {
    static ROWS: OnceLock<Vec<Row>> = OnceLock::new();
    ROWS.get_or_init(|| parse(TABLE).expect("the reviewed native case table is valid"))
}
fn parse(raw: &str) -> Result<Vec<Row>, String> {
    let table: Table = toml_edit::de::from_str(raw).map_err(|e| e.to_string())?;
    if table.schema_version != 1 {
        return Err("unsupported native case table".into());
    }
    let production = |keys: &[String]| -> Result<BTreeSet<String>, String> {
        keys.iter()
            .map(|key| {
                table
                    .production
                    .get(key)
                    .cloned()
                    .ok_or_else(|| format!("unknown production file `{key}`"))
            })
            .collect()
    };
    let mut rows = Vec::new();
    for program in &table.program {
        let tests = format!("crates/{}/tests", program.package);
        for case in &program.cases {
            rows.push(Row {
                name: format!("{}::{}", program.target, case.test),
                program: Some(program.target.clone()),
                operations: case
                    .operations
                    .iter()
                    .map(|operation| match operation.as_str() {
                        "initial" => Ok("run-initial"),
                        "resume" => Ok("run-resume"),
                        "fork" => Ok("run-fork"),
                        other => Err(format!("unknown operation `{other}`")),
                    })
                    .collect::<Result<_, _>>()?,
                families: [case.family.as_ref().unwrap_or(&program.family).clone()].into(),
                proves: case.proves.iter().cloned().collect(),
                assertion: match (&case.assertion, case.test.split_once("::")) {
                    (Some(elsewhere), _) => elsewhere.clone(),
                    (_, Some((module, _))) => format!("{tests}/{}/{module}.rs", program.target),
                    (_, None) => format!("{tests}/{}.rs", program.target),
                },
                production: production(&case.production)?,
                breaks: case.breaks.clone(),
            });
        }
    }
    let checks = production(&table.live_checks)?;
    for live in &table.live {
        for variant in &live.variants {
            for step in &live.steps {
                rows.push(Row {
                    name: live_name(variant, step),
                    program: None,
                    operations: [promise(step)].into(),
                    families: live.families.iter().cloned().collect(),
                    proves: live.proves.iter().cloned().collect(),
                    assertion: COLLECTOR.into(),
                    production: &production(&live.production)? | &checks,
                    breaks: live.breaks.clone(),
                });
            }
        }
    }
    let names: BTreeSet<_> = rows.iter().map(|row| &row.name).collect();
    if names.len() != rows.len() {
        return Err("the native case table repeats a case".into());
    }
    Ok(rows)
}
/// The reused test programs, by target name.
pub fn programs() -> BTreeSet<&'static str> {
    rows()
        .iter()
        .filter_map(|row| row.program.as_deref())
        .collect()
}
/// The complete population of one attempt: the reused tests, then the live cases in run order.
pub fn population(
    collector: &str,
    programs: &BTreeMap<String, String>,
) -> Result<Vec<CaseIdentity>, String> {
    let mut cases = rows()
        .iter()
        .filter_map(|row| Some((row, row.program.as_ref()?)))
        .map(|(row, program)| {
            Ok(CaseIdentity {
                name: row.name.clone(),
                executable_sha256: programs
                    .get(program)
                    .ok_or("a reviewed test program was not built")?
                    .clone(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    cases.extend(requested(collector));
    Ok(cases)
}
/// The population of a build whose programs all have one placeholder digest.
#[cfg(test)]
pub(crate) fn synthetic_population(collector: &str) -> Vec<CaseIdentity> {
    let built = programs()
        .into_iter()
        .map(|name| (name.to_owned(), "b".repeat(64)))
        .collect();
    population(collector, &built).unwrap()
}
#[cfg(test)]
mod tests {
    use super::*;
    /// `Complete due-tuple crosscheck` in support-depth-native-context-coverage.md.
    const CROSSCHECK: [(&str, &str); 18] = [
        ("R1", "C1 C5"),
        ("V1", "C1 C5"),
        ("G1", "C1 C3 C5"),
        ("E1", "C1 C2 C3 C4 C5"),
        ("A1", "C5 C6"),
        ("X1", "C1 C2 C6"),
        ("X2", "C1 C4 C5 C6"),
        ("X3", "C2 C3 C6"),
        ("X4", "C1 C3 C5"),
        ("OUT1", "C2 C4"),
        ("OUT3", "C2 C3 C5"),
        ("OUT4", "C3 C4"),
        ("LC1", "C4 C5"),
        ("LC2", "C2 C4 C5"),
        ("LC4", "C3 C4 C5"),
        ("FX1", "C3 C4 C5 C6"),
        ("M", "C1 C2 C3 C4 C5"),
        ("S1", "C1 C3 C5"),
    ];
    #[test]
    fn every_due_obligation_has_every_approved_case_family() {
        let mut tuples = 0;
        for (id, families) in CROSSCHECK {
            for operation in ["run-initial", "run-resume", "run-fork"] {
                let have: BTreeSet<_> = rows()
                    .iter()
                    .filter(|row| row.supports(operation, id))
                    .flat_map(|row| row.families.iter().map(String::as_str))
                    .collect();
                if (id, operation) == ("S1", "run-initial") {
                    assert!(have.is_empty());
                    continue;
                }
                tuples += 1;
                for family in families.split(' ') {
                    assert!(have.contains(family), "{operation} {id} lacks {family}");
                }
            }
        }
        assert_eq!(tuples, 53);
    }
    #[test]
    fn the_table_names_exactly_the_live_population_and_existing_assertions() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let live: BTreeSet<_> = rows()
            .iter()
            .filter(|row| row.program.is_none())
            .map(|row| row.name.clone())
            .collect();
        let requested = requested(&"a".repeat(64));
        assert_eq!(requested.len(), 61);
        assert_eq!(live, requested.into_iter().map(|case| case.name).collect());
        for row in rows() {
            assert!(!row.breaks.trim().is_empty() && !row.proves.is_empty());
            for path in row.production.iter().chain([&row.assertion]) {
                assert!(root.join(path).is_file(), "{path}");
            }
            let source = std::fs::read_to_string(root.join(&row.assertion)).unwrap();
            if row.program.is_some() {
                let test = row.name.rsplit("::").next().unwrap();
                assert!(source.contains(&format!("fn {test}(")), "{}", row.name);
            }
            for id in &row.proves {
                assert!(CROSSCHECK.iter().any(|(known, _)| known == id), "{id}");
            }
        }
    }
    #[test]
    fn a_population_needs_every_reviewed_program() {
        let digest = "b".repeat(64);
        let mut built: BTreeMap<String, String> = programs()
            .into_iter()
            .map(|name| (name.to_owned(), digest.clone()))
            .collect();
        let cases = population(&"a".repeat(64), &built).unwrap();
        assert_eq!(cases.len(), rows().len());
        assert_eq!(
            cases.iter().collect::<BTreeSet<_>>().len(),
            cases.len(),
            "distinct identities"
        );
        built.pop_first();
        assert!(population(&"a".repeat(64), &built).is_err());
    }
    #[test]
    fn steps_resolve_to_their_operation_effect_and_interruption() {
        for variant in VARIANTS {
            for step in steps(variant) {
                let selector = operation(step);
                assert!(
                    [
                        "initial",
                        "resume-last",
                        "resume-id",
                        "fork-last",
                        "fork-id"
                    ]
                    .contains(&selector),
                    "{step}"
                );
                assert_eq!(interrupted(step), step.starts_with("cancel"));
                let kinds = [interrupted(step), sessionless(step), strict(step)];
                let kinds = kinds.into_iter().chain([effect(step).is_some()]);
                assert!(kinds.filter(|kind| *kind).count() <= 1, "{step}");
            }
        }
        assert_eq!(effect("write-fork-id"), Some(Effect::Write));
        assert_eq!(
            effect("deny-file-resume-id"),
            Some(Effect::File { allow: false })
        );
        assert_eq!(effect("resume-id"), None);
        let case = requested("a").remove(0);
        assert_eq!(live(&case), Some(("unattended", "initial")));
    }
}
