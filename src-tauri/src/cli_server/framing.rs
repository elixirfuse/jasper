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

/// Read the JSON header line from a connection. Reads byte-by-byte until the
/// first `\n`, then deserializes. The card's "unshift trailing bytes back onto
/// the stream" matters only for interactive stdin passthrough (deferred), so
/// here trailing bytes are simply discarded with a documented note.
pub async fn read_header<R>(reader: &mut R) -> Result<WireHeader, FramingError>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = reader.read(&mut byte).await.map_err(FramingError::Io)?;
        if n == 0 {
            // EOF before newline.
            if line.is_empty() {
                return Err(FramingError::Eof);
            }
            break; // tolerate a header sent without a trailing newline
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        // Bound the header at 64 KiB so a misbehaving client can't exhaust memory.
        if line.len() > 64 * 1024 {
            return Err(FramingError::HeaderTooLarge);
        }
    }
    // Trailing bytes after the newline are intentionally discarded: the
    // non-interactive path doesn't read stdin beyond the header. (When the
    // interactive TUI lands, this becomes a buffered-reader unshift.)
    let s = std::str::from_utf8(&line).map_err(|_| FramingError::NonUtf8)?;
    serde_json::from_str::<WireHeader>(s).map_err(|e| FramingError::InvalidJson(e.to_string()))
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
