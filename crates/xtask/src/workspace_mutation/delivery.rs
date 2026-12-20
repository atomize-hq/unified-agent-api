//! Guarded public delivery and the private mechanical entry for checked owning routes.
use super::*;

pub fn apply_mutations(
    workspace_root: &Path,
    mutations: &[PlannedMutation],
) -> Result<ApplySummary, WorkspaceMutationError> {
    const ROUTE: &str = "neutral mutation writer";
    if let Some(beside) = xtask::depth_routes::beside(workspace_root, ROUTE)
        .map_err(WorkspaceMutationError::Validation)?
    {
        let (removed, written): (Vec<_>, Vec<_>) = mutations.iter().partition(|m| m.remove);
        let written: Vec<_> = written
            .iter()
            .map(|m| (m.relative_path.clone(), m.desired_after.as_slice()))
            .collect();
        let removed: Vec<_> = removed.iter().map(|m| m.relative_path.clone()).collect();
        beside
            .check(ROUTE, &written, &removed)
            .map_err(WorkspaceMutationError::Validation)?;
        let registry = xtask::agent_registry::REGISTRY_RELATIVE_PATH;
        let registry = written
            .iter()
            .find(|(path, _)| path == Path::new(registry))
            .map(|(_, bytes)| *bytes);
        return apply_checked_mutations(workspace_root, mutations, || {
            beside
                .unchanged(ROUTE, registry)
                .map_err(WorkspaceMutationError::Validation)
        });
    }
    for mutation in mutations {
        if mutation.remove {
            xtask::depth_routes::refuse_output_scope(
                workspace_root,
                mutation.relative_path(),
                ROUTE,
            )
            .map_err(WorkspaceMutationError::Validation)?;
        } else {
            xtask::depth_routes::refuse_output(
                workspace_root,
                mutation.relative_path(),
                &mutation.desired_after,
                ROUTE,
            )
            .map_err(WorkspaceMutationError::Validation)?;
        }
    }
    apply_admitted_mutations(workspace_root, mutations)
}

#[cfg(test)]
pub(crate) fn apply_admitted_mutations_with_test_failure(
    root: &Path,
    mutations: &[PlannedMutation],
    fail_before: usize,
) -> Result<ApplySummary, WorkspaceMutationError> {
    apply_with_hook(root, mutations, |index| {
        if index == fail_before {
            Err(WorkspaceMutationError::Internal(
                "injected repair delivery failure".into(),
            ))
        } else {
            Ok(())
        }
    })
}

/// Exercise concurrent caller changes between actual writes through an owning controller.
#[cfg(test)]
pub(crate) fn apply_admitted_mutations_with_test_hook(
    root: &Path,
    mutations: &[PlannedMutation],
    hook: impl FnMut(usize) -> Result<(), WorkspaceMutationError>,
) -> Result<ApplySummary, WorkspaceMutationError> {
    apply_with_hook(root, mutations, hook)
}

impl PlannedMutation {
    /// Owning proposals may retire a regular file in the same checked batch as their writes.
    pub(crate) fn remove(relative_path: impl Into<PathBuf>, expected_before: Vec<u8>) -> Self {
        let mut mutation = Self::replace(relative_path, expected_before, Vec::new());
        mutation.remove = true;
        mutation
    }

    pub fn create(relative_path: impl Into<PathBuf>, desired_after: Vec<u8>) -> Self {
        Self {
            relative_path: relative_path.into(),
            expected_before: None,
            desired_after,
            remove: false,
            expected_mode: None,
            git_mode: None,
        }
    }

    pub fn replace(
        relative_path: impl Into<PathBuf>,
        expected_before: Vec<u8>,
        desired_after: Vec<u8>,
    ) -> Self {
        Self {
            relative_path: relative_path.into(),
            expected_before: Some(expected_before),
            desired_after,
            remove: false,
            expected_mode: None,
            git_mode: None,
        }
    }

    /// Optional mode precondition for invocation snapshots; bytes alone cannot detect chmod.
    pub(crate) fn with_expected_mode(mut self, mode: u32) -> Self {
        self.expected_mode = Some(mode);
        self
    }

    /// Exact Git regular-file mode for freeze delivery, including newly created files.
    pub(crate) fn with_git_mode(mut self, mode: u32) -> Self {
        self.git_mode = Some(mode);
        self
    }

    pub fn relative_path(&self) -> &Path {
        &self.relative_path
    }
}
