//! Download one pinned file, hashing the bytes as they arrive. A cut connection goes on where
//! it stopped. Implements [VERIFY-INSTALL-PINS], [VERIFY-INSTALL-FAILURES].

use std::io::Write;
use std::time::Duration;

use reqwest::{Client, StatusCode, header};
use sha2::{Digest, Sha256};

use super::catalog::Pin;
use super::problem::Problem;

/// How often one download is asked for without a new byte before giving up.
const ATTEMPTS: u32 = 4;

/// The wait before the second attempt; each later one waits that much longer.
const PAUSE: Duration = Duration::from_millis(500);

/// How long a server may take to accept a connection.
const CONNECT: Duration = Duration::from_secs(20);

/// How long a connection may stay silent.
const SILENCE: Duration = Duration::from_mins(1);

/// What has arrived so far.
#[derive(Default)]
struct Arrived {
    /// The hash of it.
    digest: Sha256,
    /// How many bytes it is.
    bytes: u64,
}

/// One download and who is told how far it is: bytes so far, and in all when known.
pub struct Fetch<'a, S, T> {
    /// What to get.
    pub pin: &'a Pin,
    /// Where it goes.
    pub sink: S,
    /// Who is told.
    pub told: T,
}

impl<S: Write, T: FnMut(u64, Option<u64>)> Fetch<'_, S, T> {
    /// Get all of it. Anything but the pinned bytes is an error.
    pub async fn run(mut self) -> Result<(), Problem> {
        let client = client().map_err(Problem::Client)?;
        let mut arrived = Arrived::default();
        let (mut attempt, mut before) = (1, 0);
        while let Err(problem) = self.rest(&client, &mut arrived).await {
            if arrived.bytes > before {
                (attempt, before) = (1, arrived.bytes);
            }
            if !problem.passes() || attempt == ATTEMPTS {
                return Err(problem);
            }
            tracing::warn!(%problem, attempt, bytes = arrived.bytes, "download goes on");
            tokio::time::sleep(PAUSE.saturating_mul(attempt)).await;
            attempt = attempt.saturating_add(1);
        }
        self.sink.flush()?;
        if hex(&arrived.digest.finalize()) == self.pin.sha256 {
            return Ok(());
        }
        Err(Problem::WrongHash { host: self.host() })
    }

    /// Ask for what has not arrived yet.
    async fn rest(&mut self, client: &Client, arrived: &mut Arrived) -> Result<(), Problem> {
        let resumed = arrived.bytes > 0;
        let mut request = client.get(&self.pin.url);
        if resumed {
            request = request.header(header::RANGE, format!("bytes={}-", arrived.bytes));
        }
        let mut answer = request.send().await.map_err(|error| self.failed(&error))?;
        let status = answer.status();
        if !status.is_success() {
            let (host, status) = (self.host(), status.as_u16());
            return Err(Problem::Refused { host, status });
        }
        if resumed && status != StatusCode::PARTIAL_CONTENT {
            return Err(Problem::Interrupted { host: self.host() });
        }
        let total = answer.content_length();
        let total = total.map(|rest| rest.saturating_add(arrived.bytes));
        while let Some(chunk) = answer.chunk().await.map_err(|error| self.failed(&error))? {
            self.sink.write_all(&chunk)?;
            arrived.digest.update(&chunk);
            let more = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
            arrived.bytes = arrived.bytes.saturating_add(more);
            (self.told)(arrived.bytes, total);
        }
        Ok(())
    }

    /// The server the pin names.
    fn host(&self) -> String {
        let url = url::Url::parse(&self.pin.url).ok();
        let host = url.as_ref().and_then(url::Url::host_str);
        host.unwrap_or("the server").to_owned()
    }

    /// What `error` means to the user. Its own text may hold a proxy's password.
    fn failed(&self, error: &reqwest::Error) -> Problem {
        let host = self.host();
        if !error.is_connect() {
            return Problem::Interrupted { host };
        }
        if proxied() {
            return Problem::Proxy { host };
        }
        Problem::Offline { host }
    }
}

/// The client downloads use: the machine's certificates and the environment's proxy.
fn client() -> reqwest::Result<Client> {
    Client::builder()
        .user_agent("sharplsp")
        .connect_timeout(CONNECT)
        .read_timeout(SILENCE)
        // The bytes that are hashed are the bytes that were sent.
        .no_gzip()
        .build()
}

/// Whether the environment names a proxy for secure connections.
fn proxied() -> bool {
    ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// `bytes` in lower-case hexadecimal.
pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        // Writing to a string cannot fail.
        let _written = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
