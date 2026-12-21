//! Every member of a case's context counts by itself, also when it has the form it should have.
use super::{approved_turn, fixture};
use xtask::depth_evidence::{
    native::{context::*, NativeObservation, NativeStep},
    CaseIdentity, CaseOutcome,
};

fn thread() -> ThreadSettings {
    ThreadSettings {
        operation: ThreadOperation::Start,
        model_reviewed: true,
        provider_openai: true,
        service_tier_default: true,
        approval: Some(ThreadApproval::OnRequest),
        reviewer_user: true,
        sandbox_mode: Some(Sandbox::WorkspaceWrite),
        cwd_matches: true,
        runtime_roots_match: true,
        instructions_empty: true,
    }
}
/// Whether a case is admitted that was approved as it ran, except for what `change` did to it.
fn admits(change: impl FnOnce(&mut CaseContext)) -> bool {
    let (mut obs, mut e, cases, results, inputs) = fixture();
    let (case, expected) = (&mut obs.cases[0], &mut e.cases[0]);
    for launch in &mut case.launches {
        launch.route = Route::AppServer;
    }
    case.route = Route::AppServer;
    (expected.route, expected.programs) = (case.route, vec![case.route]);
    case.thread_settings = Some(thread());
    case.authentication = Some(Authentication::File);
    case.turn = Some(approved_turn());
    expected.thread_settings = case.thread_settings.clone();
    expected.authentication = case.authentication;
    expected.turn = case.turn.clone();
    change(case);
    obs.validate(&e, &cases, &results, &inputs, &"f".repeat(64))
        .is_ok()
}
#[test]
fn another_sign_in_than_the_approved_one_is_refused() {
    assert!(admits(|_| ()));
    assert!(!admits(
        |c| c.authentication = Some(Authentication::Environment)
    ));
    assert!(!admits(|c| c.authentication = None));
}
#[test]
fn a_program_started_anywhere_but_where_it_was_approved_is_refused() {
    assert!(admits(|_| ()));
    // Both records of a start count, the one before it and the one after.
    for record in 0..2 {
        for (what, change) in [
            ("folder", (|l| l.cwd_matches = false) as fn(&mut Launch)),
            ("home", |l| l.home_matches = false),
            ("program", |l| l.binary_matches = false),
            ("environment", |l| l.environment_known = false),
            ("route", |l| l.route = Route::ResumeExec),
        ] {
            assert!(
                !admits(|c| change(&mut c.launches[record])),
                "{what} {record}"
            );
        }
    }
    assert!(!admits(|c| c.self_contained = false));
    assert!(!admits(|c| c.local_before = false));
}
#[test]
fn a_session_opened_with_anything_but_the_approved_settings_is_refused() {
    assert!(admits(|_| ()));
    assert!(!admits(|c| c.thread_settings = None));
    for (what, change) in [
        (
            "operation",
            (|t| t.operation = ThreadOperation::Resume) as fn(&mut ThreadSettings),
        ),
        ("model", |t| t.model_reviewed = false),
        ("provider", |t| t.provider_openai = false),
        ("service tier", |t| t.service_tier_default = false),
        ("approval", |t| t.approval = Some(ThreadApproval::Never)),
        ("unknown approval", |t| t.approval = None),
        ("reviewer", |t| t.reviewer_user = false),
        ("sandbox", |t| {
            t.sandbox_mode = Some(Sandbox::DangerFullAccess)
        }),
        ("unknown sandbox", |t| t.sandbox_mode = None),
        ("folder", |t| t.cwd_matches = false),
        ("folders", |t| t.runtime_roots_match = false),
        ("instructions", |t| t.instructions_empty = false),
    ] {
        assert!(
            !admits(|c| change(c.thread_settings.as_mut().unwrap())),
            "{what}"
        );
    }
}
/// Each of these is a configuration Codex may report, so only the comparison tells it from another.
#[test]
fn another_configuration_than_the_approved_one_is_refused() {
    let approved = Config {
        model_reviewed: true,
        provider_openai: true,
        approval: Some(Approval::Never),
        sandbox: Some(Sandbox::WorkspaceWrite),
        origins_present: true,
        layers_complete: true,
        requirements_empty: true,
    };
    let reported = |change: fn(&mut Option<Config>)| {
        let (mut obs, mut e, cases, results, inputs) = fixture();
        e.cases[0].config = Some(approved.clone());
        obs.cases[0].config = Some(approved.clone());
        change(&mut obs.cases[0].config);
        obs.validate(&e, &cases, &results, &inputs, &"f".repeat(64))
            .is_ok()
    };
    assert!(reported(|_| ()));
    assert!(!reported(|c| *c = None));
    type Change = fn(&mut Option<Config>);
    let others: [(&str, Change); 3] = [
        ("approval", |c| {
            c.as_mut().unwrap().approval = Some(Approval::OnRequest)
        }),
        ("sandbox", |c| {
            c.as_mut().unwrap().sandbox = Some(Sandbox::DangerFullAccess)
        }),
        ("layers", |c| c.as_mut().unwrap().layers_complete = false),
    ];
    for (what, change) in others {
        assert!(!reported(change), "{what}");
    }
    // One that nobody approved does not pass because it is a possible one.
    assert!(!admits(|c| c.config = Some(approved.clone())));
}
/// Null says that Codex reported something unknown. A member that is not there says nothing.
#[test]
fn a_member_left_out_of_the_session_or_turn_settings_is_not_null() {
    let (mut obs, ..) = fixture();
    let case = &mut obs.cases[0];
    (case.thread_settings, case.turn) = (Some(thread()), Some(approved_turn()));
    let valid = serde_json::to_value(&obs).unwrap();
    let reads = |v: &serde_json::Value| Observation::parse(v.to_string().as_bytes()).is_ok();
    assert!(reads(&valid));
    for settings in ["thread_settings", "turn"] {
        for member in ["approval", "sandbox_mode"] {
            let mut unknown = valid.clone();
            let own = &mut unknown["cases"][0][settings];
            own[member] = serde_json::Value::Null;
            let mut omitted = unknown.clone();
            assert!(reads(&unknown), "{settings} {member}");
            let own = omitted["cases"][0][settings].as_object_mut().unwrap();
            assert!(own.remove(member).is_some());
            assert!(!reads(&omitted), "{settings} {member}");
        }
    }
}
#[test]
fn a_journal_step_of_another_case_or_with_a_malformed_session_is_not_read() {
    const ID: &str = "aaaaaaaa-1111-4111-8111-111111111111";
    let case = CaseIdentity {
        name: "native/context-test".into(),
        executable_sha256: "a".repeat(64),
    };
    let step = NativeStep {
        case: case.clone(),
        observation: NativeObservation {
            session_id: Some(ID.into()),
            ..Default::default()
        },
        outcome: CaseOutcome::Failed,
        elapsed_ms: 420_000,
        failure: None,
    };
    let read = |step: &NativeStep| NativeStep::read(&serde_json::to_vec(step).unwrap(), &case);
    assert_eq!(read(&step), Ok(step.clone()));
    for attack in 0..8 {
        let mut other = step.clone();
        let id = &mut other.observation.session_id;
        match attack {
            0 => other.case.name = "native/another".into(),
            1 => other.case.executable_sha256 = "b".repeat(64),
            2 => other.elapsed_ms += 1,
            3 => *id = Some("sk-secret-in-place-of-an-identity".into()),
            4 => *id = Some(ID.to_uppercase()),
            5 => *id = Some(ID.replace('-', "a")),
            6 => *id = Some(ID[1..].into()),
            _ => *id = Some(String::new()),
        }
        let refused = read(&other).unwrap_err();
        assert!(!refused.contains("sk-"), "attack {attack}");
    }
    let mut more = serde_json::to_value(&step).unwrap();
    more["note"] = "sk-secret".into();
    let refused = NativeStep::read(more.to_string().as_bytes(), &case).unwrap_err();
    assert!(!refused.contains("sk-"));
}
