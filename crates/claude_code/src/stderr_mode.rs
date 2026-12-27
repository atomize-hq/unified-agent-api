//! What happens to a child's stderr.
use std::io;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::ChildStderr,
};

use crate::until_exit::UntilExit;

#[derive(Clone, Copy, Debug)]
pub(crate) enum StderrMode {
    Absent,
    Mirror,
    Capture { mirror: bool },
}
impl StderrMode {
    pub(crate) fn requires_pipe(self) -> bool {
        !matches!(self, Self::Absent)
    }
    fn mirrors(self) -> bool {
        matches!(self, Self::Mirror | Self::Capture { mirror: true })
    }
    fn captures(self) -> bool {
        matches!(self, Self::Capture { .. })
    }
}
pub(crate) async fn read_stderr(
    reader: UntilExit<ChildStderr>,
    mode: StderrMode,
) -> io::Result<Vec<u8>> {
    read_stderr_to(reader, tokio::io::stderr(), mode).await
}
pub(crate) async fn read_stderr_to<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    mut reader: R,
    mut console: W,
    mode: StderrMode,
) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let count = reader.read(&mut chunk).await?;
        if count == 0 {
            return Ok(bytes);
        }
        if mode.mirrors() {
            console.write_all(&chunk[..count]).await?;
            console.flush().await?;
        }
        if mode.captures() {
            bytes.extend_from_slice(&chunk[..count]);
        }
    }
}
