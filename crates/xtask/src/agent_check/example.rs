//! `crates/agent_api/examples/any_agent.rs`: one program that runs every agent and knows none of them.
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use serde_json::Value;

use super::{
    bench::Bench,
    checks::ensure,
    report::{Report, Row},
    script::{call, say, Call, Failure, Reply, Script, INPUT_TOKENS, OUTPUT_TOKENS},
};

/// Four short runs.
const LIMIT: Duration = Duration::from_secs(120);

/// The program as a reader of the example gets it.
pub fn build(repo: &Path) -> Result<PathBuf, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let built = Command::new(cargo)
        .args(["build", "--quiet", "--locked", "-p", "unified-agent-api"])
        .args(["--all-features", "--example", "any_agent"])
        .arg("--message-format=json")
        .current_dir(repo)
        .output()
        .map_err(|error| format!("build the example: {error}"))?;
    let messages = String::from_utf8_lossy(&built.stdout);
    let messages = messages
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let mut programs = messages
        .filter(|message| message["target"]["name"] == "any_agent")
        .filter_map(|message| message["executable"].as_str().map(PathBuf::from));
    match programs.next().filter(|_| built.status.success()) {
        Some(program) => Ok(program),
        None => Err(format!(
            "the example does not build: {}",
            String::from_utf8_lossy(&built.stderr)
        )),
    }
}

pub fn run(bench: &Bench, program: &Path, report: &mut Report) -> Result<(), String> {
    let echo = call(Call::Shell("echo kiwi".into()));
    let scripts = vec![
        Script::new("Run the command", vec![echo, say("It printed kiwi.")]),
        Script::new("Which fruit", vec![say("Kiwi.")]),
        Script::new("Say hello", vec![Reply::Fail(Failure::RejectedModel)]),
        Script::new("Count slowly", vec![Reply::Hang]),
    ];
    let world = bench.world("example", scripts)?;
    let output = world.place.work.join("example-output");
    let text = |error: std::io::Error| format!("run the example: {error}");
    let mut example = Command::new(program)
        .arg(bench.agent.id())
        .arg(&world.place.launcher)
        .envs(world.env())
        .envs([bench.agent.settings_env(&world.place)])
        .current_dir(&world.place.work)
        .stdout(File::create(&output).map_err(text)?)
        .spawn()
        .map_err(text)?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = example.try_wait().map_err(text)? {
            break Some(status);
        }
        if started.elapsed() > LIMIT {
            let _ = example.kill();
            let _ = example.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let output = fs::read_to_string(output).map_err(text)?;
    let good = status.is_some_and(|status| status.success());
    // In this order, with other lines between them.
    let (input, output_tokens) = (2 * INPUT_TOKENS, 2 * OUTPUT_TOKENS);
    let wanted = [
        "[command_execution running: ",
        "[command_execution completed: kiwi]",
        "It printed kiwi.",
        &format!("[{input} tokens in, {output_tokens} out"),
        "Kiwi.",
        " tokens in, ",
        "[ended as RejectedModel]",
        "[ended as Cancelled]",
    ];
    let mut rest = output.as_str();
    let missing = wanted.into_iter().find(|wanted| {
        let found = rest.split_once(wanted);
        rest = found.map_or(rest, |(_, after)| after);
        found.is_none()
    });
    report.check(
        Row::SharedApiOnly,
        "all",
        "the example program shows text, tools, usage, an error, a resumed and a cancelled run",
        ensure(good && missing.is_none(), || {
            format!("it ended with {status:?}, without {missing:?}: {output}")
        }),
    );
    Ok(())
}
