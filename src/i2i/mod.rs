//! I2I — Instance-to-Instance Protocol
//!
//! I2I is a lightweight message envelope protocol for cross-instance communication
//! between Plato components (kernel ↔ tui ↔ os, or kernel ↔ kernel).
//!
//! Where the `EventBus` handles intra-kernel pub/sub, I2I handles *inter-process*
//! coordination: a plato-tui reporting a user action to a remote kernel, a room
//! in plato-os requesting a constraint check from a kernel, or two kernels
//! coordinating on a shared room.
//!
//! ## Message Format
//!
//! ```text
//! I2I/1.0 <verb> <target>
//! From: <instance-id>
//! To:   <instance-id>
//! Nonce: <uuid>
//! Timestamp: <iso8601>
//!
//! <json-payload>
//! ```
//!
//! This wire format is intentionally human-readable: it can be sent over TCP,
//! written to a FIFO, posted to a git commit message, or pasted into a room
//! description. Words remain the primary transport.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

/// Protocol version string.
pub const I2I_VERSION: &str = "I2I/1.0";

/// Verb for an I2I message — what kind of interaction this is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum I2IVerb {
    /// One instance announcing its presence to another.
    Announce,
    /// Request a resource or action from the target.
    Request,
    /// Response to a previous `Request`.
    Response,
    /// One-way notification; no response expected.
    Notify,
    /// Relay a constraint check to a kernel.
    ConstraintCheck,
    /// Result of a constraint check.
    ConstraintResult,
    /// Inject a TUTOR context jump into the target instance.
    TutorJump,
    /// Push an episode entry to a remote recorder.
    EpisodePush,
    /// Graceful disconnect.
    Disconnect,
}

impl fmt::Display for I2IVerb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = serde_json::to_string(self).unwrap_or_default();
        write!(f, "{}", s.trim_matches('"'))
    }
}

/// The component type originating or receiving the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ComponentKind {
    Kernel,
    Tui,
    Os,
    Agent,
    Unknown,
}

/// An I2I instance identifier: `<kind>/<name>@<host>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceId {
    pub kind: ComponentKind,
    pub name: String,
    pub host: String,
}

impl InstanceId {
    pub fn new(kind: ComponentKind, name: &str, host: &str) -> Self {
        Self {
            kind,
            name: name.to_string(),
            host: host.to_string(),
        }
    }

    pub fn local_kernel(name: &str) -> Self {
        Self::new(ComponentKind::Kernel, name, "localhost")
    }

    pub fn local_tui(name: &str) -> Self {
        Self::new(ComponentKind::Tui, name, "localhost")
    }
}

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = serde_json::to_string(&self.kind).unwrap_or_default();
        write!(f, "{}/{}@{}", kind.trim_matches('"'), self.name, self.host)
    }
}

/// An I2I message envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct I2IMessage {
    pub version: String,
    pub verb: I2IVerb,
    /// Logical target identifier (room name, identity, or wildcard `*`).
    pub target: String,
    pub from: InstanceId,
    pub to: InstanceId,
    pub nonce: Uuid,
    pub timestamp: DateTime<Utc>,
    /// Arbitrary JSON payload.
    pub payload: serde_json::Value,
    /// Optional: correlation nonce for request/response pairing.
    pub in_reply_to: Option<Uuid>,
}

impl I2IMessage {
    /// Construct a new outbound message.
    pub fn new(
        verb: I2IVerb,
        target: &str,
        from: InstanceId,
        to: InstanceId,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            version: I2I_VERSION.to_string(),
            verb,
            target: target.to_string(),
            from,
            to,
            nonce: Uuid::new_v4(),
            timestamp: Utc::now(),
            payload,
            in_reply_to: None,
        }
    }

    /// Construct a reply to a previous message, preserving the correlation nonce.
    pub fn reply(original: &I2IMessage, verb: I2IVerb, payload: serde_json::Value) -> Self {
        Self {
            version: I2I_VERSION.to_string(),
            verb,
            target: original.from.to_string(),
            from: original.to.clone(),
            to: original.from.clone(),
            nonce: Uuid::new_v4(),
            timestamp: Utc::now(),
            payload,
            in_reply_to: Some(original.nonce),
        }
    }

    /// Serialize to the human-readable I2I wire format.
    pub fn to_wire(&self) -> String {
        format!(
            "{} {} {}\nFrom: {}\nTo: {}\nNonce: {}\nTimestamp: {}\n\n{}\n",
            self.version,
            self.verb,
            self.target,
            self.from,
            self.to,
            self.nonce,
            self.timestamp.to_rfc3339(),
            serde_json::to_string_pretty(&self.payload).unwrap_or_default(),
        )
    }

    /// Parse an I2I wire-format string.
    ///
    /// The header block and JSON body are separated by a blank line.
    pub fn from_wire(s: &str) -> Result<Self, I2IParseError> {
        let mut lines = s.lines();

        // First line: I2I/1.0 <VERB> <target>
        let first = lines.next().ok_or(I2IParseError::MissingHeader)?;
        let parts: Vec<&str> = first.splitn(3, ' ').collect();
        if parts.len() < 3 {
            return Err(I2IParseError::MalformedHeader);
        }
        let _version = parts[0].to_string();
        let verb: I2IVerb = serde_json::from_str(&format!("\"{}\"", parts[1]))
            .map_err(|_| I2IParseError::UnknownVerb(parts[1].to_string()))?;
        let target = parts[2].to_string();

        let mut from_str = String::new();
        let mut to_str = String::new();
        let mut nonce_str = String::new();
        let mut ts_str = String::new();

        // Header fields
        for line in lines.by_ref() {
            if line.is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("From: ") {
                from_str = v.to_string();
            } else if let Some(v) = line.strip_prefix("To: ") {
                to_str = v.to_string();
            } else if let Some(v) = line.strip_prefix("Nonce: ") {
                nonce_str = v.to_string();
            } else if let Some(v) = line.strip_prefix("Timestamp: ") {
                ts_str = v.to_string();
            }
        }

        // Remaining lines = JSON payload
        let body: String = lines.collect::<Vec<_>>().join("\n");
        let payload: serde_json::Value = if body.trim().is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_str(&body).map_err(|_| I2IParseError::InvalidPayload)?
        };

        let nonce = Uuid::parse_str(&nonce_str).unwrap_or_else(|_| Uuid::new_v4());
        let timestamp = ts_str
            .parse::<DateTime<Utc>>()
            .unwrap_or_else(|_| Utc::now());

        // Parse InstanceId strings (best-effort)
        let from = parse_instance_id(&from_str);
        let to = parse_instance_id(&to_str);

        Ok(Self {
            version: I2I_VERSION.to_string(),
            verb,
            target,
            from,
            to,
            nonce,
            timestamp,
            payload,
            in_reply_to: None,
        })
    }
}

fn parse_instance_id(s: &str) -> InstanceId {
    // Expected: "kind/name@host"
    let (kind_name, host) = s.split_once('@').unwrap_or((s, "localhost"));
    let (kind_str, name) = kind_name.split_once('/').unwrap_or(("unknown", kind_name));
    let kind = serde_json::from_str(&format!("\"{}\"", kind_str)).unwrap_or(ComponentKind::Unknown);
    InstanceId {
        kind,
        name: name.to_string(),
        host: host.to_string(),
    }
}

/// Errors from parsing I2I wire format.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum I2IParseError {
    #[error("Missing I2I header line")]
    MissingHeader,
    #[error("Malformed I2I header (expected: I2I/1.0 VERB TARGET)")]
    MalformedHeader,
    #[error("Unknown I2I verb: {0}")]
    UnknownVerb(String),
    #[error("Invalid JSON payload")]
    InvalidPayload,
}

// ─── TCP Server ──────────────────────────────────────────────────────────────

/// Callback type invoked for every well-formed inbound I2I message.
///
/// Returns an optional reply that the server writes back to the peer.
pub type MessageHandler = Arc<dyn Fn(I2IMessage) -> Option<I2IMessage> + Send + Sync>;

/// The I2I TCP server — listens on `0.0.0.0:7272` for plato-tui and other
/// instance connections.
///
/// The server accepts one connection at a time per spawned task.  Each
/// connection may send multiple messages; the server replies to each and keeps
/// the connection alive until the peer closes it.
/// Environment variable that holds the connection token.
pub const TOKEN_VAR: &str = "PLATO_KERNEL_TOKEN";
/// The shortest token that is accepted.
const TOKEN_LENGTH: usize = 16;
/// The longest line, and the longest message, that is read.
const MAX_LINE: usize = 8 * 1024;
const MAX_MESSAGE: usize = 64 * 1024;

pub struct I2IServer {
    bind_addr: String,
    handler: MessageHandler,
    token: Option<String>,
}

impl I2IServer {
    /// A server on 127.0.0.1:7272.
    pub fn new(handler: MessageHandler) -> Self {
        Self::with_addr("127.0.0.1:7272", handler)
    }

    pub fn with_addr(addr: impl Into<String>, handler: MessageHandler) -> Self {
        Self {
            bind_addr: addr.into(),
            handler,
            token: std::env::var(TOKEN_VAR).ok().filter(|t| !t.is_empty()),
        }
    }

    /// Ask every connection for this token on its first line: `AUTH <token>`.
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// Open the listening socket. Fails for an address that other machines can
    /// reach when no token is set.
    pub async fn bind(self) -> anyhow::Result<(Self, TcpListener)> {
        if let Some(token) = &self.token {
            anyhow::ensure!(
                token.len() >= TOKEN_LENGTH && token.bytes().all(|b| b.is_ascii_graphic()),
                "{TOKEN_VAR} needs at least {TOKEN_LENGTH} visible ASCII characters"
            );
        }
        let addrs: Vec<_> = tokio::net::lookup_host(&self.bind_addr).await?.collect();
        anyhow::ensure!(
            self.token.is_some() || addrs.iter().all(|a| a.ip().is_loopback()),
            "{} can be reached from other machines, so set {TOKEN_VAR}",
            self.bind_addr
        );
        let listener = TcpListener::bind(addrs.as_slice()).await?;
        tracing::info!("I2I server listening on {}", listener.local_addr()?);
        Ok((self, listener))
    }

    pub async fn serve(self) -> anyhow::Result<()> {
        let (server, listener) = self.bind().await?;
        server.serve_on(listener).await
    }

    /// Accept connections on a socket from [`I2IServer::bind`].
    pub async fn serve_on(self, listener: TcpListener) -> anyhow::Result<()> {
        loop {
            match listener.accept().await {
                Ok((stream, peer)) => {
                    tracing::debug!("I2I: accepted connection from {}", peer);
                    let h = self.handler.clone();
                    let token = self.token.clone();
                    tokio::spawn(async move {
                        if let Err(e) = handle_connection(stream, h, token).await {
                            tracing::warn!("I2I connection error from {}: {}", peer, e);
                        }
                    });
                }
                Err(e) => {
                    tracing::error!("I2I accept error: {}", e);
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }
        }
    }
}

/// The next line without its ending, or `None` at the end of the stream.
async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> anyhow::Result<Option<String>> {
    let mut line = Vec::new();
    let mut limited = reader.take(MAX_LINE as u64 + 1);
    if limited.read_until(b'\n', &mut line).await? == 0 {
        return Ok(None);
    }
    anyhow::ensure!(line.len() <= MAX_LINE, "line too long");
    while matches!(line.last(), Some(b'\n' | b'\r')) {
        line.pop();
    }
    Ok(Some(String::from_utf8(line)?))
}

/// Compare without stopping at the first difference.
fn same_token(given: &[u8], token: &[u8]) -> bool {
    let mut difference = given.len() ^ token.len();
    for (i, &expected) in token.iter().enumerate() {
        difference |= usize::from(given.get(i).copied().unwrap_or(0) ^ expected);
    }
    std::hint::black_box(difference) == 0
}

async fn handle_connection(
    stream: TcpStream,
    handler: MessageHandler,
    token: Option<String>,
) -> anyhow::Result<()> {
    let (reader_half, mut writer_half) = stream.into_split();
    let mut reader = BufReader::new(reader_half);

    if let Some(token) = token {
        let wait = std::time::Duration::from_secs(10);
        let first = tokio::time::timeout(wait, read_line(&mut reader)).await??;
        let given = first.as_deref().and_then(|l| l.strip_prefix("AUTH "));
        anyhow::ensure!(
            given.is_some_and(|g| same_token(g.as_bytes(), token.as_bytes())),
            "wrong or missing token"
        );
    }

    // Accumulate lines into a message buffer.
    // Wire format: header lines terminated by a blank line, then JSON body.
    let mut buf = String::new();
    let mut blank_seen = false;
    let mut body_lines: Vec<String> = Vec::new();
    let mut size = 0;

    while let Some(line) = read_line(&mut reader).await? {
        size += line.len() + 1;
        anyhow::ensure!(size <= MAX_MESSAGE, "message too long");
        if !blank_seen {
            if line.is_empty() {
                blank_seen = true;
                buf.push('\n');
            } else {
                buf.push_str(&line);
                buf.push('\n');
            }
        } else {
            // Accumulate JSON body until the peer sends another blank line
            // (message terminator) or closes the connection.
            if line.is_empty() {
                // End of this message — dispatch it
                let full = format!("{}\n{}", buf, body_lines.join("\n"));
                blank_seen = false;

                match I2IMessage::from_wire(&full) {
                    Ok(msg) => {
                        tracing::debug!("I2I rx: {:?} → {}", msg.verb, msg.target);
                        if let Some(reply) = handler(msg) {
                            let wire = reply.to_wire();
                            // Terminate with a blank line so the peer knows the reply ended.
                            writer_half.write_all(wire.as_bytes()).await?;
                            writer_half.write_all(b"\n").await?;
                        }
                    }
                    Err(e) => {
                        tracing::warn!("I2I parse error: {}", e);
                    }
                }

                buf.clear();
                body_lines.clear();
                size = 0;
            } else {
                body_lines.push(line);
            }
        }
    }

    Ok(())
}

pub fn default_kernel_handler(kernel_id: InstanceId) -> MessageHandler {
    Arc::new(move |msg: I2IMessage| -> Option<I2IMessage> {
        match &msg.verb {
            I2IVerb::TutorJump => {
                let anchor = msg
                    .payload
                    .get("anchor")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                tracing::info!("I2I TUTOR_JUMP for anchor '{}'", anchor);
                let reply = I2IMessage {
                    version: I2I_VERSION.to_string(),
                    verb: I2IVerb::Response,
                    target: msg.from.to_string(),
                    from: kernel_id.clone(),
                    to: msg.from.clone(),
                    nonce: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    payload: serde_json::json!({
                        "anchor": anchor,
                        "status": "queued",
                        "note": "TUTOR jump enqueued — tile will be injected into next prompt context"
                    }),
                    in_reply_to: Some(msg.nonce),
                };
                Some(reply)
            }
            I2IVerb::ConstraintCheck => {
                let command = msg.payload.get("command").and_then(|v| v.as_str());
                let command = command.unwrap_or("").to_string();
                let (result, reason) = crate::constraint_engine::judge_text(&command);
                let reply = I2IMessage {
                    version: I2I_VERSION.to_string(),
                    verb: I2IVerb::ConstraintResult,
                    target: msg.from.to_string(),
                    from: kernel_id.clone(),
                    to: msg.from.clone(),
                    nonce: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    payload: serde_json::json!({
                        "command": command,
                        "result": result,
                        "reason": reason
                    }),
                    in_reply_to: Some(msg.nonce),
                };
                Some(reply)
            }
            I2IVerb::Announce => {
                tracing::info!("I2I: instance announced: {}", msg.from);
                None
            }
            I2IVerb::Disconnect => {
                tracing::info!("I2I: instance disconnected: {}", msg.from);
                None
            }
            _ => None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_roundtrip_wire() {
        let msg = I2IMessage::new(
            I2IVerb::Notify,
            "room/convergence-station",
            InstanceId::local_kernel("kernel-1"),
            InstanceId::local_tui("tui-1"),
            json!({ "event": "constraint_updated", "room": "convergence-station" }),
        );
        let wire = msg.to_wire();
        assert!(wire.starts_with("I2I/1.0 NOTIFY"));

        let parsed = I2IMessage::from_wire(&wire).expect("should parse");
        assert_eq!(parsed.verb, I2IVerb::Notify);
        assert_eq!(parsed.target, "room/convergence-station");
    }

    #[test]
    fn test_reply_links_nonce() {
        let req = I2IMessage::new(
            I2IVerb::Request,
            "constraint-check",
            InstanceId::local_tui("tui-1"),
            InstanceId::local_kernel("kernel-1"),
            json!({ "command": "look" }),
        );
        let resp = I2IMessage::reply(&req, I2IVerb::Response, json!({ "result": "Allow" }));
        assert_eq!(resp.in_reply_to, Some(req.nonce));
    }

    #[test]
    fn test_instance_id_display() {
        let id = InstanceId::local_kernel("alpha");
        assert_eq!(id.to_string(), "kernel/alpha@localhost");
    }
}
