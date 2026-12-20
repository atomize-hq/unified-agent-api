//! Construct the real implementation-approved ON3 precursor and fork a private fixture.
use super::*;

// Publish only an immutable real-writer checkpoint, after scoped host guards have dropped.
fn template(release_watch: bool) -> &'static (Fixture, SyntheticHost) {
    static TEMPLATE: std::sync::OnceLock<(Fixture, SyntheticHost)> = std::sync::OnceLock::new();
    static RELEASE_WATCH: std::sync::OnceLock<(Fixture, SyntheticHost)> =
        std::sync::OnceLock::new();
    let template = if release_watch {
        &RELEASE_WATCH
    } else {
        &TEMPLATE
    };
    template.get_or_init(|| {
        use crate::depth_acceptance::admission::{
            self, freeze::authority::Observation, Generation,
        };
        let f = public_on1::declared_chain_with_host_approval();
        if release_watch {
            public_on5::release_watch::configure(&f);
        }
        let _route = f.install();
        let parent = head(&f);
        let writer = e7_chain::freeze(&f);
        let frozen = candidate(&f, &parent);
        let publication = f.resolve().unwrap().admission_publication().unwrap();
        let record = crate::depth_record::DepthRecord::parse(
            &fs::read_to_string(f.root.path().join(RECORD)).unwrap(),
            "depth_fixture",
            "0.2.0",
        )
        .unwrap();
        let observation = Observation {
            repository: publication.authority.repository.clone(),
            predecessor: admission::emitter::object(f.root.path(), &parent).unwrap(),
            generation: Generation::from_record(&record),
            policy: publication.authority.policy.clone(),
            writer,
        };
        f.api.3.put(
            &format!("freeze-inputs/{frozen}"),
            serde_json::to_value(&observation).unwrap(),
        );
        let context =
            super::super::super::fr3_reporting::collect_checkpoint(&f, &publication, &frozen);
        check_integration(f.root.path(), &parent).unwrap();
        assert!(f
            .api
            .3
            .records()
            .iter()
            .any(|r| r.candidate.commit == frozen
                && r.successful()
                && r.checkpoint == admission::Checkpoint::RequestFreeze));
        f.host();
        local(&f, &frozen);
        check_integration(f.root.path(), &parent).unwrap();
        publication
            .resolve(f.root.path(), std::slice::from_ref(&frozen))
            .unwrap()
            .require_reporting(&context)
            .unwrap();
        implement(&f, f.root.path(), &f.api.3);
        let evidence = SyntheticHost::onboarding(f.root.path());
        let implemented = head(&f);
        evidence.staging(&frozen);
        evidence.include_reporting(&f.api.3);
        {
            let (_api, _route) = install_route(&f, f.root.path(), &f.api.3);
            let _reader = evidence.install();
            let captured = crate::isolated_maintenance::route(f.root.path())
                .unwrap()
                .unwrap()
                .capture(f.root.path())
                .unwrap();
            let host = captured.evidence_host(f.root.path()).unwrap();
            let error = EvidenceVerdicts::assemble_reporting(f.root.path(), &host)
                .err()
                .unwrap();
            assert_eq!(
                error,
                "current producer inventory differs from approved staging"
            );
        }
        // The genuine execution precedes source approval. The retained exact bytes become current
        // only after the actual implementation candidate passes real IN1 and protected readback.
        {
            let (_api, _route) = install_route(&f, f.root.path(), &f.api.3);
            check_integration(f.root.path(), &frozen).unwrap();
        }
        f.host();
        local(&f, &implemented);
        check_integration(f.root.path(), &frozen).unwrap();
        evidence.staging(&implemented);
        drop(_route);
        (f, evidence)
    })
}

pub(super) fn fork_checkpoint(release_watch: bool) -> (Fixture, SyntheticHost) {
    let (template, evidence) = template(release_watch);
    let root = tempfile::tempdir().unwrap();
    git(
        template.root.path(),
        &[
            "clone",
            "--quiet",
            "--no-hardlinks",
            ".",
            root.path().to_str().unwrap(),
        ],
    );
    // The private clone must also commit without caller-global Git identity.
    git(root.path(), &["config", "user.name", "Binding Fixture"]);
    git(
        root.path(),
        &["config", "user.email", "binding@example.invalid"],
    );
    // A clone does not copy the template's settings; see `Fixture::new_for`.
    git(root.path(), &["config", "maintenance.auto", "false"]);
    git(root.path(), &["config", "gc.auto", "0"]);
    let api = Arc::new(super::super::super::fixture::Fake(
        std::sync::Mutex::new(template.api.0.lock().unwrap().clone()),
        Default::default(),
        Default::default(),
        Arc::new(template.api.3.fork()),
        Default::default(),
    ));
    let f = Fixture {
        root,
        api,
        baseline: template.baseline.clone(),
        subject: template.subject,
    };
    (f, evidence.fork())
}
