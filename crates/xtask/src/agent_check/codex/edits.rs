//! What a caller gets of each file edit. `codex exec` prints only names, so the rest comes from the session
//! log, whose shape Codex does not promise. This is what tells us when it changes.

use agent_api::AgentWrapperEventKind as Kind;
use serde_json::{json, Value};

use super::super::{
    bench::{Ask, Bench, Route, Seen, FORK, RESUME},
    checks::ensure,
    report::{Report, Row},
    script::{call, say, Call, Reply, Script},
};

const CONTENTS: &str = "agent_api.tools.contents.v1";

fn patch(body: &str) -> Reply {
    call(Call::Own(json!({
        "type": "custom_tool_call", "name": "apply_patch",
        "input": format!("*** Begin Patch\n{body}\n*** End Patch"),
    })))
}

/// What the caller got of each finished edit, in order. Paths are given by the name of the file.
fn results(seen: &Seen) -> Vec<Value> {
    let events = seen
        .of(Kind::ToolResult)
        .filter_map(|event| event.data.as_ref());
    let texts = events.map(|data| data["tool"]["output"]["text"].as_str().unwrap_or_default());
    texts
        .map(|text| {
            let mut files: Value = serde_json::from_str(text).unwrap_or(Value::Null);
            for file in files.as_array_mut().into_iter().flatten() {
                for path in ["path", "move_path"] {
                    let name = file[path].as_str().and_then(|path| path.rsplit('/').next());
                    if let Some(name) = name.map(Value::from) {
                        file[path] = name;
                    }
                }
            }
            files
        })
        .collect()
}

/// One session edits the same file in two runs. The second must get its own edits and none of the first.
pub fn all(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let first = "*** Add File: a.txt\n+zero\n*** Add File: b.txt\n+bye";
    let edits = [
        "*** Update File: a.txt\n@@\n-zero\n+one",
        // Codex refuses this one before it is an edit, and tells of nothing.
        "*** Update File: a.txt\n@@\n-not there\n+never",
        "*** Update File: a.txt\n@@\n-one\n+two\n*** Delete File: b.txt\n*** Add File: c.txt\n+new",
        "*** Update File: a.txt\n*** Move to: d.txt\n@@\n-two\n+three",
        // This one fails while it is made.
        "*** Add File: c.txt/below.txt\n+never",
        "*** Add File: e.txt\n+last",
    ];
    let wanted = [
        json!([{"path": "a.txt", "kind": "update", "unified_diff": "@@ -1 +1 @@\n-zero\n+one\n"}]),
        json!([{"path": "a.txt", "kind": "update", "unified_diff": "@@ -1 +1 @@\n-one\n+two\n"},
               {"path": "b.txt", "kind": "delete", "content": "bye\n"},
               {"path": "c.txt", "kind": "add", "content": "new\n"}]),
        json!([{"path": "a.txt", "kind": "update", "move_path": "d.txt",
                "unified_diff": "@@ -1 +1 @@\n-two\n+three\n"}]),
        json!([{"path": "below.txt", "kind": "add", "content": "never\n"}]),
        json!([{"path": "e.txt", "kind": "add", "content": "last\n"}]),
    ];
    let scripts = vec![
        Script::new("begin", vec![patch(first), say("ok")]),
        Script::new(
            "go on",
            edits.map(patch).into_iter().chain([say("ok")]).collect(),
        ),
    ];
    for (name, key) in [("run", RESUME), ("fork", FORK)] {
        let world = bench.world(&format!("{name}-edits"), scripts.clone())?;
        let ask = |prompt: &str| Ask::new(Route::Run, prompt).with(CONTENTS, json!(true));
        let begun = world.run(ask("begin"));
        let id = begun.session_id().ok_or("no session to go on from")?;
        let seen = world.run(ask("go on").with(key, json!({"selector": "id", "id": id})));
        let got = results(&seen);
        report.check(
            Row::Tools,
            name,
            "file edits: every one has what it wrote, and nothing of an earlier run",
            ensure(got == wanted && seen.succeeded(), || {
                format!("got {}; the run {}", json!(got), seen.ending())
            }),
        );
    }
    Ok(())
}
