use crate::{
    agent_registry::{
        support_depth::DepthEnrollmentDeclaration, AgentRegistry, AgentRegistryEntry,
        REGISTRY_RELATIVE_PATH,
    },
    depth_record::DepthRecord,
    runtime_advertising::source::Source,
};
use serde::{
    de::{self, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Unlike Value's default reader, this rejects duplicate JSON object members before projection.
pub fn json(raw: &str) -> Result<Value, String> {
    struct Unique(Value);
    impl<'de> Deserialize<'de> for Unique {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Unique;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("JSON without duplicate members")
                }
                fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<Unique, M::Error> {
                    let mut values = serde_json::Map::new();
                    while let Some((k, v)) = m.next_entry::<String, Unique>()? {
                        if values.insert(k.clone(), v.0).is_some() {
                            return Err(de::Error::custom(format!("duplicate JSON member {k}")));
                        }
                    }
                    Ok(Unique(Value::Object(values)))
                }
                fn visit_seq<M: SeqAccess<'de>>(self, mut m: M) -> Result<Unique, M::Error> {
                    let mut a = Vec::new();
                    while let Some(v) = m.next_element::<Unique>()? {
                        a.push(v.0);
                    }
                    Ok(Unique(Value::Array(a)))
                }
                fn visit_bool<E: de::Error>(self, v: bool) -> Result<Unique, E> {
                    Ok(Unique(v.into()))
                }
                fn visit_str<E: de::Error>(self, v: &str) -> Result<Unique, E> {
                    Ok(Unique(v.into()))
                }
                fn visit_i64<E: de::Error>(self, v: i64) -> Result<Unique, E> {
                    Ok(Unique(v.into()))
                }
                fn visit_u64<E: de::Error>(self, v: u64) -> Result<Unique, E> {
                    Ok(Unique(v.into()))
                }
                fn visit_f64<E: de::Error>(self, v: f64) -> Result<Unique, E> {
                    serde_json::Number::from_f64(v)
                        .map(|n| Unique(Value::Number(n)))
                        .ok_or_else(|| E::custom("invalid number"))
                }
                fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
                    Ok(Unique(Value::Null))
                }
            }
            d.deserialize_any(V)
        }
    }
    serde_json::from_str::<Unique>(raw)
        .map(|v| v.0)
        .map_err(|e| e.to_string())
}
pub fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing/invalid {key}"))
}
pub fn strings(value: &Value) -> Result<Vec<String>, String> {
    let values = value.as_array().ok_or("expected string array")?;
    let mut result = Vec::new();
    for v in values {
        let s = v.as_str().ok_or("expected string")?.to_owned();
        if result.contains(&s) {
            return Err(format!("duplicate value {s}"));
        }
        result.push(s);
    }
    Ok(result)
}

pub struct View {
    pub source: Source,
    pub registry: AgentRegistry,
    pub entry: AgentRegistryEntry,
    pub records: BTreeMap<String, DepthRecord>,
}
impl View {
    pub fn load(source: Source, agent: &str) -> Result<Self, String> {
        let registry = AgentRegistry::parse(&source.read(REGISTRY_RELATIVE_PATH)?)
            .map_err(|e| e.to_string())?;
        Self::with_registry(source, &registry, agent)
    }
    pub(super) fn with_registry(
        source: Source,
        registry: &AgentRegistry,
        agent: &str,
    ) -> Result<Self, String> {
        Self::collect(source, registry, agent, false)
    }
    /// The same for work that leaves this agent's own files alone. A record that does not read is
    /// then this agent's to repair, and until that its declaration says what it covers.
    pub(super) fn beside(
        source: Source,
        registry: &AgentRegistry,
        agent: &str,
    ) -> Result<Self, String> {
        Self::collect(source, registry, agent, true)
    }
    fn collect(
        source: Source,
        registry: &AgentRegistry,
        agent: &str,
        skip_unreadable: bool,
    ) -> Result<Self, String> {
        let entry = registry
            .find(agent)
            .ok_or("record lost its registry anchor")?
            .clone();
        let prefix = format!("{}/reports/", entry.manifest_root);
        let mut records = BTreeMap::new();
        for path in source.paths(prefix.trim_end_matches('/'))? {
            let Some(relative) = path.strip_prefix(&prefix) else {
                continue;
            };
            let parts: Vec<_> = relative.split('/').collect();
            if parts.len() == 2 && parts[1] == "depth-record.json" {
                let read = || {
                    let raw = source.read(&path)?;
                    json(&raw)?;
                    DepthRecord::parse(&raw, agent, parts[0])
                };
                match read() {
                    Ok(record) => records.insert(parts[0].into(), record),
                    Err(_) if skip_unreadable => continue,
                    Err(error) => return Err(error),
                };
            }
        }
        Ok(Self {
            source,
            registry: registry.clone(),
            entry,
            records,
        })
    }
    pub fn optional_json(&self, path: &str) -> Result<Option<Value>, String> {
        self.source
            .optional(path)?
            .map(|raw| json(&raw).map_err(|e| format!("{path}: {e}")))
            .transpose()
    }
    pub fn json(&self, path: &str) -> Result<Value, String> {
        json(&self.source.read(path)?).map_err(|e| format!("{path}: {e}"))
    }
    /// Every version that has depth: one with a record, and one declared before its first freeze.
    pub(super) fn versions(&self) -> BTreeSet<String> {
        let declared = self.declared().map(|d| d.version.clone());
        self.records.keys().cloned().chain(declared).collect()
    }
    /// What each version with depth promises: as its record froze it, or else as declared.
    pub(super) fn enrollments(&self) -> Vec<(&str, &DepthEnrollmentDeclaration)> {
        let recorded = self.records.iter();
        let recorded = recorded.map(|(v, r)| (v.as_str(), &r.policy.selection.enrollment));
        let declared = self.declared().map(|d| (d.version.as_str(), d));
        let declared = declared.filter(|(version, _)| !self.records.contains_key(*version));
        recorded.chain(declared).collect()
    }
    fn declared(&self) -> impl Iterator<Item = &DepthEnrollmentDeclaration> {
        let table = self.entry.support_depth.as_ref();
        table
            .and_then(|t| t.enrollments.as_ref())
            .into_iter()
            .flatten()
    }
    /// The targets a version's depth covers, as its record froze them or else as declared.
    pub(super) fn covered_targets(&self, version: &str) -> BTreeSet<&str> {
        use crate::support_matrix::depth;
        match self.records.get(version) {
            Some(record) => depth::covered_targets(record),
            None => self
                .declared()
                .filter(|d| d.version == version)
                .flat_map(depth::enrolled_targets)
                .collect(),
        }
    }
    pub fn covered(&self, version: &str, target: Option<&str>) -> bool {
        let covered = self.covered_targets(version);
        !covered.is_empty() && target.map_or(true, |target| covered.contains(target))
    }
}
