#![cfg(feature = "codex")]
//! A type that `codex` and `agent_api` read and this crate does not is only "unknown" here, which no other check
//! notices.

use std::{collections::BTreeSet, fs, path::Path};

use serde_json::Value;
use wrapper_events::{
    codex_adapter::{normalize_codex_event, CodexLineParser},
    LineInput, LineParser, NormalizationContext, NormalizedEventKind,
};

#[test]
fn every_type_that_a_real_codex_printed_has_a_kind() {
    let recordings = Path::new(env!("CARGO_MANIFEST_DIR")).join("../xtask/tests/recordings/codex");
    let context = NormalizationContext {
        agent_id: "codex".into(),
        backend_id: None,
        orchestration_session_id: None,
        run_id: None,
        world_id: None,
        channel_hint: None,
    };
    let (mut seen, mut unknown) = (BTreeSet::new(), BTreeSet::new());
    let versions = fs::read_dir(recordings).unwrap();
    let files = versions.flat_map(|version| fs::read_dir(version.unwrap().path()).unwrap());
    let files = files.map(|file| file.unwrap().path());
    for file in files.filter(|file| file.extension() == Some("jsonl".as_ref())) {
        let mut parser = CodexLineParser::new();
        for line in fs::read_to_string(&file).unwrap().lines() {
            let raw: Value = serde_json::from_str(line).unwrap();
            // Answers of `codex app-server` are among the recordings too, and are no events.
            let Some(name) = raw["type"].as_str() else {
                continue;
            };
            let name = format!(
                "{name} {}",
                raw["item"]["type"].as_str().unwrap_or_default()
            );
            let input = LineInput {
                line,
                json_capture: None,
            };
            let event = parser.parse_line(input).unwrap().unwrap();
            let events = normalize_codex_event(1, context.clone(), None, &event).0;
            if events
                .iter()
                .any(|event| event.kind == NormalizedEventKind::Unknown)
            {
                unknown.insert(name.clone());
            }
            seen.insert(name);
        }
    }
    assert!(seen.contains("item.completed collab_tool_call"), "{seen:?}");
    assert!(unknown.is_empty(), "no kind for {unknown:?}");
}
