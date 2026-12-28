use crate::{
    until_exit::UntilExit, ClaudeCodeError, ClaudeProcessCustody, ClaudeStreamJsonEvent,
    ClaudeStreamJsonParseError, ClaudeStreamJsonParser,
};
use std::{io, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::ChildStdout,
    sync::mpsc,
};

type Parsed = Result<ClaudeStreamJsonEvent, ClaudeStreamJsonParseError>;

/// Reads as fast as Claude Code writes, however slowly the caller takes the events. Claude Code does not
/// wait for its reader: when it is done it exits, and what did not fit into the pipe is lost.
pub(super) async fn forward_events(
    stdout: UntilExit<ChildStdout>,
    tx: mpsc::Sender<Parsed>,
    mirror: bool,
    custody: ClaudeProcessCustody,
) -> io::Result<()> {
    let (read_tx, mut read_rx) = mpsc::unbounded_channel::<Parsed>();
    let caller = tx.clone();
    tokio::spawn(async move {
        while let Some(event) = read_rx.recv().await {
            if caller.send(event).await.is_err() {
                return;
            }
        }
    });

    let mut stdout = BufReader::new(stdout);
    let mut line = Vec::new();
    let mut parser = ClaudeStreamJsonParser::new();
    let mut console = tokio::io::stdout();
    loop {
        line.clear();
        // Receiver drop is cancellation even when the child is quiet and no send is attempted.
        let read = tokio::select! {
            biased;
            _ = tx.closed() => { custody.request_termination(); return Ok(()); }
            read = stdout.read_until(b'\n', &mut line) => read?,
        };
        if read == 0 {
            return Ok(());
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if mirror {
            console.write_all(&line).await?;
            if !line.ends_with(b"\n") {
                console.write_all(b"\n").await?;
            }
            console.flush().await?;
        }
        let event = match parser.parse_bytes(&line) {
            Ok(Some(event)) => Ok(event),
            Ok(None) => continue,
            Err(error) => Err(error),
        };
        if read_tx.send(event).is_err() {
            custody.request_termination();
            return Ok(());
        }
    }
}

pub(super) fn completion(
    result: crate::process_custody::ChildOutcome<()>,
    timeout: Option<Duration>,
) -> Result<std::process::ExitStatus, ClaudeCodeError> {
    let status = result.status.map_err(ClaudeCodeError::Wait)?;
    result.stdout.map_err(ClaudeCodeError::StdoutRead)?;
    result.stderr.map_err(ClaudeCodeError::StderrRead)?;
    if result.settlement_failed {
        return Err(ClaudeCodeError::Join(
            "process settlement failed".to_string(),
        ));
    }
    if result.timed_out {
        return Err(ClaudeCodeError::Timeout {
            timeout: timeout.unwrap_or_default(),
        });
    }
    // Cancellation can intentionally dispose stdin. Its acknowledgment is recorded separately.
    if let Err(error) = result.stdin {
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(ClaudeCodeError::StdinWrite(error));
        }
    }
    Ok(status)
}
