//! Own only fresh empty no-match projects; keep the original context, and the project each case
//! really runs in, bound throughout.
use super::{context, Path};
use sha2::{Digest, Sha256};
use xtask::depth_evidence::native::context::guard::{LocalGuard, ProjectGuard};
pub struct Scenario {
    project: Option<tempfile::TempDir>,
    absent_id: Option<String>,
    /// The project this case runs in. A refusal is kept, so the case itself records it.
    local: Option<Option<LocalGuard>>,
    effects: Option<ProjectGuard>,
}
impl Scenario {
    pub fn new(step: &str, baseline: Option<&LocalGuard>, own: &Path) -> Result<Self, String> {
        let project = if step.starts_with("no-match-") {
            Some(
                tempfile::Builder::new()
                    .prefix("uaa-native-no-match-")
                    .tempdir()
                    .map_err(|_| "cannot create empty native scenario")?,
            )
        } else {
            None
        };
        // Disposable, random directory identity gives the unknown-id control a fresh UUID.
        // No source/credential bytes or path strings enter the retained finite observation.
        let absent_id = project.as_ref().map(|p| {
            let d = hex::encode(Sha256::digest(p.path().as_os_str().as_encoded_bytes()));
            format!(
                "{}-{}-4{}-8{}-{}",
                &d[..8],
                &d[8..12],
                &d[13..16],
                &d[17..20],
                &d[20..32]
            )
        });
        let runs_in = project.as_ref().map_or(own, |p| p.path());
        let local = baseline.map(|g| context::guard(Some(g.home()), runs_in).ok());
        let effects = project
            .as_ref()
            .filter(|_| baseline.is_some())
            .map(|p| ProjectGuard::inspect(p.path()).map_err(|e| e.to_string()))
            .transpose()?;
        Ok(Self {
            project,
            absent_id,
            local,
            effects,
        })
    }
    pub fn absent_id(&self) -> Option<&str> {
        self.absent_id.as_deref()
    }
    pub fn project(&self) -> Option<&Path> {
        self.project.as_ref().map(|p| p.path())
    }
    pub fn unchanged(&self, baseline: Option<&ProjectGuard>) -> Option<bool> {
        baseline
            .map(|p| p.unchanged() && self.effects.as_ref().map(|p| p.unchanged()).unwrap_or(true))
    }
    pub fn eligible(&self, baseline: Option<&LocalGuard>, effects: Option<&ProjectGuard>) -> bool {
        let local = self.local.iter().map(Option::as_ref);
        (baseline.map(Some).into_iter().chain(local))
            .all(|g| g.is_some_and(|g| g.recheck(&context::environment()).is_ok()))
            && self.unchanged(effects).unwrap_or(true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_controls_own_distinct_empty_projects_and_valid_fresh_ids() {
        let a = Scenario::new("no-match-resume-id", None, Path::new("unused")).unwrap();
        let b = Scenario::new("no-match-fork-last", None, Path::new("unused")).unwrap();
        assert_ne!(a.project(), b.project());
        assert_ne!(a.absent_id(), b.absent_id());
        assert!(xtask::depth_evidence::native::native_session_id(
            a.absent_id().unwrap()
        ));
        assert_eq!(std::fs::read_dir(a.project().unwrap()).unwrap().count(), 0);
        assert!(a.eligible(None, None));
        assert!(a.unchanged(None).is_none());
        let normal = Scenario::new("initial", None, Path::new("unused")).unwrap();
        assert!(normal.project().is_none());
    }
    #[test]
    fn empty_project_control_cannot_reset_original_project_effect_baseline() {
        for operation in ["resume-last", "resume-id", "fork-last", "fork-id"] {
            let original = tempfile::tempdir().unwrap();
            let guard = ProjectGuard::inspect(original.path()).unwrap();
            let step = format!("no-match-{operation}");
            let scenario = Scenario::new(&step, None, Path::new("unused")).unwrap();
            assert!(scenario.eligible(None, Some(&guard)), "{step}");
            std::fs::write(original.path().join("unexpected"), b"changed").unwrap();
            assert!(!scenario.eligible(None, Some(&guard)), "{step}");
            assert_eq!(scenario.unchanged(Some(&guard)), Some(false), "{step}");
        }
    }
    /// The project the other cases use stays as it was here, so only its own project can tell.
    #[test]
    fn a_change_to_the_empty_project_itself_is_seen() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let folder = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            path
        };
        let (home, original) = (folder("home"), folder("work"));
        let local = LocalGuard::inspect_with_system(
            &home,
            &original,
            &Default::default(),
            &dir.path().join("absent-system"),
        )
        .unwrap();
        let effects = ProjectGuard::inspect(&original).unwrap();
        for operation in ["resume-last", "resume-id", "fork-last", "fork-id"] {
            let step = format!("no-match-{operation}");
            let scenario = Scenario::new(&step, Some(&local), &original).unwrap();
            assert_eq!(scenario.unchanged(Some(&effects)), Some(true), "{step}");
            std::fs::write(scenario.project().unwrap().join("unexpected"), b"new").unwrap();
            assert!(effects.unchanged());
            assert_eq!(scenario.unchanged(Some(&effects)), Some(false), "{step}");
        }
    }
}
