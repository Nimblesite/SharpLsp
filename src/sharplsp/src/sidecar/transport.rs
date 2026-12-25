//! Framed async transport over Unix domain sockets (Unix) or named pipes (Windows).
//!
//! `[SIDECAR-IPC-FRAMING]`: 4-byte little-endian length + `MessagePack` payload.

use anyhow::{Context, Result};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::io::{AsyncRead, AsyncWrite};
use tracing::{trace, warn};

use super::manager::CompilerEvent;
use super::protocol::Envelope;

/// The language and editor that receive this compiler's workspace progress.
pub(crate) type ProgressOutput = (
    &'static str,
    tokio::sync::mpsc::UnboundedSender<CompilerEvent>,
);

/// Maximum accepted frame payload size (64 MiB). `[SIDECAR-IPC-FRAMING]`
///
/// The host↔sidecar peers are same-user processes, so this is a
/// robustness/DoS guard rather than a trust boundary: it stops a corrupt or
/// runaway 4-byte length prefix (worst case `0xFFFF_FFFF` ≈ 4 GiB) from
/// triggering a giant `vec![0u8; len]` allocation and an indefinite blocking
/// read. 64 MiB comfortably exceeds any legitimate LSP payload — even large
/// semantic-token or workspace-symbol responses are far smaller.
const MAX_FRAME_LEN: usize = 64 * 1024 * 1024;

/// Async framed transport over a platform IPC stream.
pub struct FramedTransport {
    /// Responses separated from unsolicited compiler-workspace changes.
    responses: tokio::sync::mpsc::UnboundedReceiver<std::result::Result<Envelope, String>>,
    /// Notification receiver handed to the manager once per connection.
    notifications: Option<tokio::sync::mpsc::Receiver<Envelope>>,
    /// Reader ownership ends with this transport.
    reader_task: tokio::task::JoinHandle<()>,
    /// Write half of the IPC stream.
    writer: Box<dyn AsyncWrite + Send + Unpin>,
    /// The selecting editor request behind the current explicit open.
    progress_id: Arc<AtomicU64>,
}

/// Reset the transport label on every exchange outcome, including cancellation.
pub(super) struct WorkspaceProgressLabel(Arc<AtomicU64>);

impl Drop for WorkspaceProgressLabel {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Release);
    }
}

impl FramedTransport {
    /// Wrap a platform stream into split read/write halves.
    #[cfg(unix)]
    pub fn new(stream: tokio::net::UnixStream, progress: Option<ProgressOutput>) -> Self {
        let (reader, writer) = tokio::io::split(stream);
        Self::from_halves(reader, writer, progress)
    }

    /// Wrap a platform stream into split read/write halves.
    #[cfg(windows)]
    pub fn new(
        pipe: tokio::net::windows::named_pipe::NamedPipeClient,
        progress: Option<ProgressOutput>,
    ) -> Self {
        let (reader, writer) = tokio::io::split(pipe);
        Self::from_halves(reader, writer, progress)
    }

    /// Wrap an arbitrary in-memory stream — test harnesses simulate a
    /// sidecar with `tokio::io::duplex` instead of a real process.
    #[cfg(test)]
    pub fn from_stream<S>(stream: S) -> Self
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let (reader, writer) = tokio::io::split(stream);
        Self::from_halves(reader, writer, None)
    }

    /// Use the shared codec-independent notification reader.
    fn from_halves<R, W>(reader: R, writer: W, progress: Option<ProgressOutput>) -> Self
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let progress_id = Arc::new(AtomicU64::new(0));
        let decoder_id = Arc::clone(&progress_id);
        let inbound = lspkit::sidecar::inbound::spawn(
            reader,
            MAX_FRAME_LEN,
            move |frame| {
                let envelope =
                    rmp_serde::from_slice::<Envelope>(&frame).map_err(|error| error.to_string())?;
                observe_progress(&envelope, progress.as_ref(), &decoder_id);
                Ok(envelope)
            },
            |envelope| envelope.id.is_none() && envelope.method.is_some(),
        );
        Self {
            responses: inbound.responses,
            notifications: Some(inbound.notifications),
            reader_task: inbound.task,
            writer: Box::new(writer),
            progress_id,
        }
    }

    /// Label the actual workspace IPC exchange while the caller holds the transport lock.
    pub(super) fn tag_workspace_open(&self, load_id: u64) -> WorkspaceProgressLabel {
        self.progress_id.store(load_id, Ordering::Release);
        WorkspaceProgressLabel(Arc::clone(&self.progress_id))
    }

    /// Hand idle and in-flight notifications to the manager exactly once.
    pub fn take_notifications(&mut self) -> Option<tokio::sync::mpsc::Receiver<Envelope>> {
        self.notifications.take()
    }

    /// Read one framed envelope. Returns `None` at EOF.
    pub async fn read_envelope(&mut self) -> Result<Option<Envelope>> {
        self.responses
            .recv()
            .await
            .transpose()
            .map_err(anyhow::Error::msg)
    }

    /// Write one framed envelope.
    pub async fn write_envelope(&mut self, envelope: &Envelope) -> Result<()> {
        let payload = rmp_serde::to_vec_named(envelope).context("serialize envelope")?;
        let len = payload.len();
        if len > MAX_FRAME_LEN {
            anyhow::bail!("outgoing frame length {len} exceeds maximum {MAX_FRAME_LEN} bytes");
        }
        lspkit::sidecar::write_frame(&mut self.writer, &payload)
            .await
            .context(Undelivered)?;
        trace!(bytes = len, "sent frame");
        Ok(())
    }
}

/// A frame the other end never received whole, so it cannot have acted on it.
/// Implements [SIDECAR-RECOVERY-EXITED].
#[derive(Debug)]
pub(crate) struct Undelivered;

impl std::fmt::Display for Undelivered {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("write frame")
    }
}

/// Queue a project step before the decoder can release the following open response.
fn observe_progress(envelope: &Envelope, output: Option<&ProgressOutput>, progress_id: &AtomicU64) {
    let Some((language, sender)) = output else {
        return;
    };
    if envelope.id.is_some()
        || envelope.method.as_deref() != Some(crate::load_progress::SIDECAR_METHOD)
    {
        return;
    }
    match crate::load_progress::project_step(&envelope.payload, language) {
        Ok(event) => {
            let event = crate::load_progress::tagged(event, progress_id.load(Ordering::Acquire));
            if sender.send(CompilerEvent::LoadProgress(event)).is_err() {
                warn!("Load progress queue closed");
            }
        }
        Err(error) => warn!(%error, "Load step not decoded"),
    }
}

#[cfg(test)]
mod load_progress_order {
    use super::*;
    use crate::host_state::Host;
    use crate::load_progress;
    use crate::sidecar::manager::SidecarManager;

    #[tokio::test]
    async fn terminal_progress_cannot_overtake_decoded_project_progress() {
        let host = &Host::default();
        let manager = SidecarManager::csharp(host, &std::env::temp_dir());
        let mut receiver = manager
            .take_notification_receiver()
            .expect("the event queue");
        let (host, compiler) = tokio::io::duplex(4096);
        let (read, write) = tokio::io::split(host);
        let mut host = FramedTransport::from_halves(read, write, Some(manager.progress_output()));
        let mut compiler = FramedTransport::from_stream(compiler);
        let target = "/w/Selected.slnx";
        let step = Envelope {
            id: None,
            method: Some(load_progress::SIDECAR_METHOD.to_owned()),
            payload: rmp_serde::to_vec(&("loaded", "/w/Project.csproj", 1, 1, target))
                .expect("encode project progress"),
            error: None,
        };
        let reply = Envelope {
            id: Some(1),
            method: None,
            payload: Vec::new(),
            error: None,
        };
        compiler.write_envelope(&step).await.expect("send step");
        compiler.write_envelope(&reply).await.expect("send reply");

        // The transport consumer has not been scheduled to poll diagnostics or notifications.
        assert_eq!(
            host.read_envelope()
                .await
                .expect("read reply")
                .and_then(|message| message.id),
            reply.id
        );
        load_progress::finished(&manager, target, true);
        let phases: Vec<_> = std::iter::from_fn(|| receiver.try_recv().ok())
            .filter_map(|message| match message {
                CompilerEvent::LoadProgress(event) => {
                    event.params["phase"].as_str().map(str::to_owned)
                }
                CompilerEvent::Sidecar(_) | CompilerEvent::Warm => None,
            })
            .collect();
        assert_eq!(phases, ["loaded", "ready"]);
    }
}

impl Drop for FramedTransport {
    fn drop(&mut self) {
        self.reader_task.abort();
    }
}

#[cfg(test)]
#[cfg_attr(
    unix,
    expect(
        clippy::panic_in_result_fn,
        reason = "test code — a failed assert IS the failure mode; returning Err instead would hide which condition broke"
    )
)]
mod tests {
    // Framing and payload-bound coverage: [SIDECAR-IPC-FRAMING].
    #[cfg(unix)]
    use super::*;
    #[cfg(unix)]
    use anyhow::Result;
    #[cfg(unix)]
    use tokio::io::AsyncWriteExt;

    /// Build a `FramedTransport` pair connected via an in-memory socket pair.
    #[cfg(unix)]
    fn make_transport_pair() -> Result<(FramedTransport, FramedTransport)> {
        let (client, server) = tokio::net::UnixStream::pair().context("create UnixStream pair")?;
        Ok((
            FramedTransport::new(client, None),
            FramedTransport::new(server, None),
        ))
    }

    /// Round-trip an `Envelope` through `write_envelope` / `read_envelope`.
    #[cfg(unix)]
    #[tokio::test]
    async fn round_trips_envelope() -> Result<()> {
        let (mut writer_transport, mut reader_transport) = make_transport_pair()?;
        let original = Envelope::request(7, "test/method", vec![0xDE, 0xAD, 0xBE, 0xEF]);

        writer_transport
            .write_envelope(&original)
            .await
            .expect("write_envelope should succeed");

        let received = reader_transport
            .read_envelope()
            .await
            .expect("read_envelope should succeed")
            .expect("envelope should be present, not EOF");

        assert_eq!(received.id, original.id);
        assert_eq!(received.method, original.method);
        assert_eq!(received.payload, original.payload);
        assert_eq!(received.error, original.error);
        Ok(())
    }

    /// `read_envelope` must return `None` when the peer closes the connection.
    #[cfg(unix)]
    #[tokio::test]
    async fn returns_none_on_eof() -> Result<()> {
        let (client, server) = tokio::net::UnixStream::pair().context("create UnixStream pair")?;
        let mut reader_transport = FramedTransport::new(server, None);

        // Drop the writer end — this closes the write half, causing EOF.
        drop(client);

        let result = reader_transport
            .read_envelope()
            .await
            .expect("read_envelope should not error on EOF");
        assert!(result.is_none(), "expected None at EOF, got Some(_)");
        Ok(())
    }

    /// A length prefix larger than `MAX_FRAME_LEN` must be rejected before any
    /// allocation, rather than triggering a multi-gigabyte `vec![0u8; len]`.
    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_oversized_frame_length() -> Result<()> {
        let (mut client, server) =
            tokio::net::UnixStream::pair().context("create UnixStream pair")?;
        let mut reader_transport = FramedTransport::new(server, None);

        // Announce a payload one byte larger than the cap, then send nothing.
        let oversized = MAX_FRAME_LEN + 1;
        client
            .write_all(&oversized.to_le_bytes())
            .await
            .expect("write oversized length prefix");
        client.flush().await.expect("flush length prefix");

        let result = reader_transport.read_envelope().await;
        assert!(
            result.is_err(),
            "an oversized frame length must be rejected, not allocated"
        );
        Ok(())
    }
}
