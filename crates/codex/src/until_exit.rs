//! Reading a child's output until the child has exited.
//!
//! The end of a pipe only comes when nobody holds it any more. A process that the child started and left
//! behind can hold it for as long as it likes, so waiting for the end could take for ever.
use std::{
    future::Future,
    io,
    pin::Pin,
    task::{ready, Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, ReadBuf},
    process::{Child, ChildStderr, ChildStdout},
    sync::watch,
};

/// How long an empty pipe stays open for others after the child has exited. All that the child wrote is
/// in the pipe by then.
const AFTER_EXIT: Duration = Duration::from_secs(1);

/// Ends like the pipe does, or once the child is gone, `AFTER_EXIT` is over and nothing is left to read.
/// Whoever reads slowly still gets everything: it never ends while there is something in the pipe.
pub(crate) struct UntilExit<R> {
    pipe: R,
    over: Pin<Box<dyn Future<Output = ()> + Send>>,
    ended: bool,
}

type Output = (
    watch::Sender<bool>,
    Option<UntilExit<ChildStdout>>,
    Option<UntilExit<ChildStderr>>,
);

/// Both outputs of a child, and what tells their readers that the child has exited.
pub(crate) fn take_output(child: &mut Child) -> Output {
    let (exited, _) = watch::channel(false);
    let stdout = child.stdout.take();
    let stdout = stdout.map(|pipe| UntilExit::new(pipe, exited.subscribe()));
    let stderr = child.stderr.take();
    let stderr = stderr.map(|pipe| UntilExit::new(pipe, exited.subscribe()));
    (exited, stdout, stderr)
}

impl<R> UntilExit<R> {
    fn new(pipe: R, mut exited: watch::Receiver<bool>) -> Self {
        let over = Box::pin(async move {
            let _ = exited.wait_for(|exited| *exited).await;
            tokio::time::sleep(AFTER_EXIT).await;
        });
        Self {
            pipe,
            over,
            ended: false,
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for UntilExit<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.ended {
            return Poll::Ready(Ok(()));
        }
        // The pipe comes first, so what is in it is never cut off.
        if let Poll::Ready(read) = Pin::new(&mut self.pipe).poll_read(cx, buf) {
            return Poll::Ready(read);
        }
        ready!(self.over.as_mut().poll(cx));
        self.ended = true;
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn an_open_pipe_ends_only_after_the_child_and_never_before_it_is_empty() {
        let (mut held_open, pipe) = tokio::io::duplex(64);
        let (exited, watch) = watch::channel(false);
        let mut reader = UntilExit::new(pipe, watch);
        let long = AFTER_EXIT + AFTER_EXIT / 5;
        let mut one = [0; 1];

        // A quiet child that is still there has not finished.
        let quiet = tokio::time::timeout(long, reader.read(&mut one)).await;
        assert!(quiet.is_err());

        // The rest is read however late the reader comes for it.
        held_open.write_all(b"end").await.unwrap();
        exited.send_replace(true);
        assert_eq!(reader.read(&mut one).await.unwrap(), 1);
        tokio::time::sleep(long).await;
        let mut rest = Vec::new();
        let read = tokio::time::timeout(long * 2, reader.read_to_end(&mut rest)).await;
        assert_eq!(read.expect("it ends").unwrap(), 2);
        assert_eq!(rest, b"nd");
        assert_eq!(reader.read(&mut one).await.unwrap(), 0);
    }
}
