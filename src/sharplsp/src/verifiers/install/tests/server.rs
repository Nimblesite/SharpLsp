//! A download server on this computer that misbehaves on request.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

use sha2::{Digest as _, Sha256};

use super::super::catalog::Pin;
use super::super::fetch::hex;
use crate::signal::Signal;

/// How the server answers one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    /// With what was asked for.
    Whole,
    /// With that many bytes of it, then nothing.
    Cut(u8),
    /// With an HTTP status and no file.
    Status(u16),
    /// With the headers, then silence until the server stops.
    Stall,
    /// With everything, although only the rest was asked for.
    Restart,
    /// With as many bytes as were asked for, and not one of them right.
    Other,
}

/// The server. It answers in turn as its script says, and in full after that.
pub(crate) struct Server {
    /// Where it is.
    address: std::net::SocketAddr,
    /// What it serves.
    body: Arc<[u8]>,
    /// The byte each request started from.
    pub(crate) asked: Arc<Signal<Vec<usize>>>,
}

impl Server {
    /// Serve `body` as `script` says.
    pub(crate) fn start(body: &[u8], script: &[Answer]) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let server = Self {
            address: listener.local_addr()?,
            body: Arc::from(body),
            asked: Arc::default(),
        };
        let (body, asked) = (Arc::clone(&server.body), Arc::clone(&server.asked));
        let mut script = VecDeque::from(script.to_vec());
        drop(std::thread::spawn(move || {
            let mut silent = Vec::new();
            for connection in listener.incoming().flatten() {
                let answer = script.pop_front().unwrap_or(Answer::Whole);
                if let Ok(open) = serve(connection, &body, &asked, answer)
                    && answer == Answer::Stall
                {
                    silent.push(open);
                }
            }
        }));
        Ok(server)
    }

    /// The pin of what it serves.
    pub(crate) fn pin(&self) -> Pin {
        let digest = Sha256::digest(&self.body);
        Pin {
            url: format!("http://{}/tool", self.address),
            sha256: hex(&digest),
        }
    }
}

/// Answer one request, returning the connection.
fn serve(
    mut stream: TcpStream,
    body: &[u8],
    asked: &Signal<Vec<usize>>,
    answer: Answer,
) -> std::io::Result<TcpStream> {
    let mut start = 0;
    for line in BufReader::new(stream.try_clone()?).lines() {
        let line = line?.to_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(range) = line.strip_prefix("range: bytes=") {
            start = range.trim_end_matches('-').parse().unwrap_or_default();
        }
    }
    asked.update(|asked| asked.push(start));
    let from = if answer == Answer::Restart { 0 } else { start };
    let rest = body.get(from..).unwrap_or_default();
    let wrong: Vec<u8> = rest.iter().map(|byte| !byte).collect();
    let status = match answer {
        Answer::Status(status) => status,
        _ if from > 0 => 206,
        _ => 200,
    };
    let sent = match answer {
        Answer::Whole | Answer::Restart => rest,
        Answer::Other => &wrong,
        Answer::Cut(bytes) => rest.get(..usize::from(bytes)).unwrap_or(rest),
        Answer::Status(_) | Answer::Stall => &[],
    };
    let length = if matches!(answer, Answer::Status(_)) {
        0
    } else {
        rest.len()
    };
    write!(
        stream,
        "HTTP/1.1 {status} x\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
    )?;
    stream.write_all(sent)?;
    stream.flush()?;
    Ok(stream)
}
