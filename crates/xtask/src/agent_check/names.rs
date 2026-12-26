//! The names of all settings of the pinned version, each sorted into allowed or refused for custom
//! settings. A new version can bring a name that would get past a shared option, so none may go unsorted.

use std::{collections::BTreeSet, fs, path::Path};

use agent_api::{AgentWrapperError, AgentWrapperGateway, AgentWrapperKind, AgentWrapperRunRequest};
use serde_json::{json, Value};

use super::{
    bench::Bench,
    checks::ensure,
    report::{Report, Row},
    Agent, BackendOptions,
};

/// The committed list. A name below a table has a dot.
struct Sorted<'a> {
    allowed: BTreeSet<&'a str>,
    refused: BTreeSet<&'a str>,
}

impl<'a> Sorted<'a> {
    fn read(text: &'a str) -> Result<Self, String> {
        let mut sorted = Self {
            allowed: BTreeSet::new(),
            refused: BTreeSet::new(),
        };
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let is_new = match line.split_once(' ') {
                Some(("allowed", name)) => sorted.allowed.insert(name),
                Some(("refused", name)) => sorted.refused.insert(name),
                _ => return Err(format!("not `allowed` or `refused` and a name: {line}")),
            };
            if !is_new {
                return Err(format!("twice in the list: {line}"));
            }
        }
        match sorted.allowed.intersection(&sorted.refused).next() {
            Some(name) => Err(format!("allowed and refused: {name}")),
            None => Ok(sorted),
        }
    }

    fn all(&self) -> BTreeSet<&'a str> {
        &self.allowed | &self.refused
    }
}

pub(crate) struct Compared {
    pub new: Vec<String>,
    pub gone: Vec<String>,
}

/// The names of a program against a list, which holds those of the version before. `home` is empty.
pub(crate) fn compare(
    agent: &dyn Agent,
    list: &str,
    program: &Path,
    home: &Path,
) -> Result<Compared, String> {
    let known = Sorted::read(list)?.all();
    let names = agent.setting_names(program, home, &known)?;
    let is_new = |name: &&String| !known.contains(name.as_str());
    let is_gone = |name: &&&str| !names.contains(**name);
    Ok(Compared {
        new: names.iter().filter(is_new).cloned().collect(),
        gone: known
            .iter()
            .filter(is_gone)
            .map(|name| name.to_string())
            .collect(),
    })
}

pub(super) fn all(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let home = bench.folder("names")?;
    let list = bench.agent.sorted_setting_names();
    let sorted = match compare(bench.agent, list, bench.program(), &home) {
        Ok(names) => ensure(names.new.is_empty(), || {
            format!(
                "not sorted into allowed or refused: {}",
                names.new.join(", ")
            )
        }),
        Err(error) => Err(error),
    };
    let what = "every setting this version knows is sorted into allowed or refused";
    report.check(Row::Requests, "all", what, sorted);

    let sorted = Sorted::read(list)?;
    let world = bench.world("setting-names", Vec::new())?;
    // What the wrapper lets through then fails, as there is nothing to start.
    fs::remove_file(&world.place.launcher).map_err(|error| error.to_string())?;
    let (key, _, _) = bench.agent.custom_settings();
    let kind = AgentWrapperKind::new(bench.agent.id()).map_err(|error| error.to_string())?;
    let mut gateway = AgentWrapperGateway::new();
    gateway
        .register(world.backend(BackendOptions::default()))
        .map_err(|error| error.to_string())?;
    let mut wrong = Vec::new();
    for name in sorted.all() {
        let request = AgentWrapperRunRequest {
            prompt: "hi".into(),
            working_dir: Some(world.place.work.clone()),
            env: world.env(),
            extensions: [(key.to_string(), setting(name))].into(),
            ..AgentWrapperRunRequest::default()
        };
        let ended = bench.block_on(async {
            let handle = gateway.run(&kind, request).await?;
            drop(handle.events);
            handle.completion.await
        });
        let refused = matches!(ended, Err(AgentWrapperError::InvalidRequest { .. }));
        if refused != sorted.refused.contains(name) {
            let does = if refused { "refuses" } else { "allows" };
            wrong.push(format!("it {does} {name}"));
        }
    }
    let what = "the wrapper refuses the settings that are sorted so, and no others";
    let found = ensure(wrong.is_empty(), || wrong.join("; "));
    report.check(Row::Requests, "all", what, found);
    Ok(())
}

fn setting(name: &str) -> Value {
    let inside_out = name.rsplit('.');
    inside_out.fold(json!(true), |value, part| json!({ part: value }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_sorted_once() {
        let sorted = Sorted::read("# names\nallowed tui\nrefused model\n").unwrap();
        assert_eq!(sorted.all(), BTreeSet::from(["model", "tui"]));
        for wrong in [
            "tui",
            "maybe tui",
            "allowed tui\nrefused tui",
            "allowed tui\nallowed tui",
        ] {
            assert!(Sorted::read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_name_with_a_dot_is_a_setting_in_a_table() {
        assert_eq!(setting("tui"), json!({"tui": true}));
        assert_eq!(
            setting("features.hooks"),
            json!({"features": {"hooks": true}})
        );
    }
}
