use super::{
    conformance,
    features::Features,
    projection::{self, Model, AGENTS},
    source::{normalized, Source},
    DATA,
};
use crate::agent_registry::AgentRegistry;
use std::{collections::BTreeSet, path::Path};

pub struct Revision {
    models: Vec<Model>,
    features: Features,
}

#[derive(Clone, Copy, Debug)]
pub struct Context<'a> {
    pub os: &'a str,
    pub arch: &'a str,
    pub write: bool,
    pub sandbox: bool,
    pub hooks: bool,
    pub requested: u8,
    pub default_features: bool,
    pub default_config: bool,
}

/// Every value of the settings (`write`, `sandbox`, `hooks`), and the defaults.
pub const CONFIGS: [(bool, bool, bool, bool); 9] = [
    (false, false, false, false),
    (true, false, false, false),
    (false, true, false, false),
    (true, true, false, false),
    (false, false, true, false),
    (true, false, true, false),
    (false, true, true, false),
    (true, true, true, false),
    (false, false, false, true),
];

impl Revision {
    pub fn workspace(root: &Path) -> Result<Self, String> {
        let source = Source::workspace(root)?;
        let registry = super::check_registry(root, &source)?;
        Self::with_registry(&source, &registry)
    }
    pub fn tip(root: &Path, revision: &str) -> Result<Self, String> {
        Self::load(&Source::tip(root, revision)?)
    }
    pub fn load(source: &Source) -> Result<Self, String> {
        let registry =
            AgentRegistry::parse(&source.read(crate::agent_registry::REGISTRY_RELATIVE_PATH)?)
                .map_err(|e| e.to_string())?;
        Self::with_registry(source, &registry)
    }
    pub(crate) fn with_registry(source: &Source, registry: &AgentRegistry) -> Result<Self, String> {
        Self::read(source, projection::project(registry)?)
    }
    /// The revision a change starts from. It has its own backends: the change may add or remove one.
    pub(crate) fn previous(source: &Source, registry: &AgentRegistry) -> Result<Self, String> {
        let agents = projection::built_in(registry);
        Self::read(source, projection::project_agents(registry, &agents)?)
    }
    fn read(source: &Source, models: Vec<Model>) -> Result<Self, String> {
        if normalized(&source.read(DATA)?)? != normalized(&projection::render(&models))? {
            return Err("runtime advertising data is stale or unsupported".into());
        }
        let agents: Vec<_> = models.iter().map(|m| m.agent_id.as_str()).collect();
        conformance::check(source, &agents)?;
        let features = Features::load(source, &agents)?;
        Ok(Self { models, features })
    }

    /// The caller context is interpreted using this tree's data, feature closure and defaults.
    pub fn capabilities(
        &self,
        agent: &str,
        context: Context<'_>,
    ) -> Result<BTreeSet<String>, String> {
        let model = self
            .models
            .iter()
            .find(|m| m.agent_id == agent)
            .ok_or("unknown modeled agent")?;
        if !self
            .features
            .enabled(context.requested, context.default_features)?
            .contains(agent)
        {
            return Ok(BTreeSet::new());
        }
        // V1 source conformance admits only derived Default on plain bool fields, all false.
        let (write, sandbox, hooks) = if context.default_config {
            (false, false, false)
        } else {
            (context.write, context.sandbox, context.hooks)
        };
        Ok(model.capabilities(context.os, context.arch, write, sandbox, hooks))
    }

    /// Classify a concrete host in the exact partition used by `additions`, including OTHER.
    pub fn host_cell<'a>(&self, tip: &Self, os: &'a str, arch: &'a str) -> (&'a str, &'a str) {
        let hosts: Vec<_> = self
            .models
            .iter()
            .chain(&tip.models)
            .flat_map(|model| &model.gates)
            .flat_map(|gate| gate.hosts.iter().flatten())
            .collect();
        (
            if hosts.iter().any(|(o, _)| *o == os) {
                os
            } else {
                "other"
            },
            if hosts.iter().any(|(_, a)| *a == arch) {
                arch
            } else {
                "other"
            },
        )
    }

    pub fn additions(&self, tip: &Self) -> Result<Vec<Addition>, String> {
        let mut os_values = BTreeSet::from(["other"]);
        let mut arch_values = BTreeSet::from(["other"]);
        for model in self.models.iter().chain(&tip.models) {
            for gate in &model.gates {
                for (os, arch) in gate.hosts.iter().flatten() {
                    os_values.insert(os);
                    arch_values.insert(arch);
                }
            }
        }
        let mut added = Vec::new();
        for agent in AGENTS {
            for os in &os_values {
                for arch in &arch_values {
                    for requested in 0..1 << AGENTS.len() {
                        for default_features in [false, true] {
                            for (write, sandbox, hooks, default_config) in CONFIGS {
                                let context = Context {
                                    os,
                                    arch,
                                    requested,
                                    default_features,
                                    write,
                                    sandbox,
                                    hooks,
                                    default_config,
                                };
                                let now = self.capabilities(agent, context)?;
                                let before = if tip.models.iter().any(|m| m.agent_id == agent) {
                                    tip.capabilities(agent, context)?
                                } else {
                                    BTreeSet::new()
                                };
                                for id in now.difference(&before) {
                                    added.push(Addition {
                                        agent: agent.into(),
                                        capability: id.clone(),
                                        os: (*os).into(),
                                        arch: (*arch).into(),
                                        requested,
                                        default_features,
                                        write,
                                        sandbox,
                                        hooks,
                                        default_config,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(added)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Addition {
    pub agent: String,
    pub capability: String,
    pub os: String,
    pub arch: String,
    pub requested: u8,
    pub default_features: bool,
    pub write: bool,
    pub sandbox: bool,
    pub hooks: bool,
    pub default_config: bool,
}
