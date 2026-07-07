use serde::{Deserialize, Serialize};

/// The JSON header a CLI client sends as the first line of a connection
/// (card EH-0006, observed wire framing). `argv` includes the program name at
/// index 0; `tty` selects interactive vs non-interactive; `cwd` is the client's
/// working directory for vault resolution.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WireHeader {
    pub argv: Vec<String>,
    #[serde(default)]
    pub tty: bool,
    #[serde(default)]
    pub cwd: String,
}

/// Wire-framing errors. `HandshakeTimeout` is produced by the caller wrapping
/// `read_header` in `tokio::time::timeout`.
#[derive(Debug)]
pub enum FramingError {
    Io(std::io::Error),
    Eof,
    NonUtf8,
    HeaderTooLarge,
    InvalidJson(String),
    HandshakeTimeout,
}

/// Read the JSON header line from a connection. Reads byte-by-byte from a
/// buffered reader until the first `\n` (or EOF), with a 64 KiB size guard
/// checked before every byte pushed so a misbehaving client can't exhaust
/// memory.
///
/// Returns the parsed header plus any bytes the internal `BufReader` already
/// pulled off the wire past the header's newline (e.g. the client's first
/// keystrokes, sent in the same write as the header for an interactive
/// session). Those bytes live in `BufReader`'s private buffer and would
/// otherwise vanish silently when it's dropped at the end of this function —
/// the caller (EH-0009's TUI loop) must feed them back in as the first chunk
/// of terminal input before reading any more off the raw stream.
pub async fn read_header<R>(reader: &mut R) -> Result<(WireHeader, Vec<u8>), FramingError>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut buf = BufReader::new(reader);
    let mut line = Vec::new();
    loop {
        let available = match buf.fill_buf().await {
            Ok([]) => {
                // EOF. Tolerate a header sent without a trailing newline;
                // only treat empty-on-entry as a protocol error.
                if line.is_empty() {
                    return Err(FramingError::Eof);
                }
                break;
            }
            Ok(b) => b,
            Err(e) => return Err(FramingError::Io(e)),
        };
        // Bound BEFORE consuming any bytes — a misbehaving client that keeps
        // sending without `\n` must trigger HeaderTooLarge, not grow `line`
        // unboundedly (#48).
        if line.len() + available.len() > 64 * 1024 {
            // Scan this chunk for a newline. If one is within the bound, the
            // line ends here; otherwise we'd exceed it.
            if let Some(nl) = available.iter().position(|&b| b == b'\n') {
                if line.len() + nl <= 64 * 1024 {
                    line.extend_from_slice(&available[..=nl]);
                    buf.consume(nl + 1);
                    break;
                }
            }
            return Err(FramingError::HeaderTooLarge);
        }
        // Scan for newline in this chunk. If found, consume up to and including
        // it and stop; otherwise buffer the whole chunk and continue.
        if let Some(nl) = available.iter().position(|&b| b == b'\n') {
            line.extend_from_slice(&available[..=nl]);
            buf.consume(nl + 1);
            break;
        }
        let len = available.len();
        line.extend_from_slice(available);
        buf.consume(len);
    }
    // Strip the trailing newline if present (always present unless EOF).
    if line.ends_with(b"\n") {
        line.pop();
    }
    let s = std::str::from_utf8(&line).map_err(|_| FramingError::NonUtf8)?;
    let header = serde_json::from_str::<WireHeader>(s)
        .map_err(|e| FramingError::InvalidJson(e.to_string()))?;
    // Whatever's left in the BufReader's internal buffer arrived on the wire
    // already but hasn't been handed to the caller yet.
    let trailing = buf.buffer().to_vec();
    Ok((header, trailing))
}

/// Human-readable summary of a [`FramingError`] for the error reply.
pub fn framing_err_msg(e: &FramingError) -> &'static str {
    match e {
        FramingError::Io(_) => "connection read failed",
        FramingError::Eof => "connection closed before header",
        FramingError::NonUtf8 => "header was not valid UTF-8",
        FramingError::HeaderTooLarge => "header exceeded 64 KiB",
        FramingError::InvalidJson(_) => "header was not valid JSON",
        FramingError::HandshakeTimeout => "handshake timeout",
    }
}
