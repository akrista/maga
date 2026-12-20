//! stdio <-> Streamable HTTP bridge behind `maga exec <remote-server>`.
//!
//! The harness launches `maga exec <name>` as a stdio MCP server: one JSON-RPC message per line
//! on stdin. Each message is POSTed to the server's URL with its headers resolved from the
//! secret store; every JSON message in the reply (plain JSON or SSE) becomes one stdout line.
//! Requests run on their own thread (a slow tool call must not block the others);
//! notifications and responses are forwarded inline to keep their order.
//!
//! Secrets never reach stdout, stderr or a JSON-RPC error: errors carry the HTTP status or a
//! scrubbed transport message, and stderr logs name the server only.

use crate::domain::exec::ResolvedRemote;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Mutex;
use std::time::Duration;

const SESSION_HEADER: &str = "Mcp-Session-Id";
const PROTOCOL_HEADER: &str = "MCP-Protocol-Version";
/// JSON-RPC "server error" range: the upstream call failed.
const UPSTREAM_ERROR: i64 = -32000;
const PARSE_ERROR: i64 = -32700;

struct Bridge<'a> {
    name: &'a str,
    remote: &'a ResolvedRemote,
    agent: ureq::Agent,
    session: Mutex<Option<String>>,
    protocol: Mutex<Option<String>>,
    stdout: Mutex<std::io::Stdout>,
}

/// Bridges stdin to the remote server until stdin closes, then ends the session.
pub fn run(name: &str, remote: &ResolvedRemote) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(300)))
        .build()
        .into();
    let bridge = Bridge {
        name,
        remote,
        agent,
        session: Mutex::new(None),
        protocol: Mutex::new(None),
        stdout: Mutex::new(std::io::stdout()),
    };
    std::thread::scope(|scope| {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let line = line.trim().to_string();
            if line.is_empty() {
                continue;
            }
            let is_request = serde_json::from_str::<Value>(&line)
                .is_ok_and(|v| v.get("method").is_some() && v.get("id").is_some());
            if is_request {
                let bridge = &bridge;
                scope.spawn(move || bridge.handle(&line));
            } else {
                bridge.handle(&line);
            }
        }
    });
    bridge.end_session();
}

impl Bridge<'_> {
    fn scrub(&self, text: &str) -> String {
        self.remote
            .secrets
            .iter()
            .fold(text.to_string(), |acc, s| acc.replace(s.as_str(), "***"))
    }

    fn lock<T>(slot: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        slot.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_line(&self, value: &Value) {
        let mut out = Self::lock(&self.stdout);
        // A closed stdout means the harness is gone; nothing useful left to do with the error.
        let _ = writeln!(out, "{value}").and_then(|()| out.flush());
    }

    fn handle(&self, line: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            self.write_line(&rpc_error(Value::Null, PARSE_ERROR, "invalid JSON"));
            return;
        };
        let request_id = msg
            .get("method")
            .and(msg.get("id"))
            .cloned()
            .filter(|id| !id.is_null());
        if let Err(detail) = self.forward(&msg, request_id.as_ref()) {
            eprintln!("maga exec: {}: {detail}", self.name);
            if let Some(id) = request_id {
                self.write_line(&rpc_error(id, UPSTREAM_ERROR, &detail));
            }
        }
    }

    fn with_headers<B>(&self, mut req: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        for (key, value) in &self.remote.headers {
            req = req.header(key.as_str(), value.as_str());
        }
        if let Some(id) = Self::lock(&self.session).as_deref() {
            req = req.header(SESSION_HEADER, id);
        }
        if let Some(version) = Self::lock(&self.protocol).as_deref() {
            req = req.header(PROTOCOL_HEADER, version);
        }
        req
    }

    /// POSTs one message; `request_id` is set when a response is expected.
    fn forward(&self, msg: &Value, request_id: Option<&Value>) -> Result<(), String> {
        let req = self
            .agent
            .post(&self.remote.url)
            .header("Accept", "application/json, text/event-stream");
        let resp = self
            .with_headers(req)
            .send_json(msg)
            .map_err(|e| self.scrub(&format!("request failed: {e}")))?;
        let (parts, body) = resp.into_parts();
        let status = parts.status.as_u16();
        if status >= 400 {
            return Err(match status {
                401 | 403 => format!("HTTP {status}: credentials rejected by the server"),
                _ => format!("HTTP {status}"),
            });
        }
        if let Some(id) = parts
            .headers
            .get(SESSION_HEADER)
            .and_then(|v| v.to_str().ok())
        {
            *Self::lock(&self.session) = Some(id.to_string());
        }
        let content_type = parts
            .headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut answered = false;
        let mut deliver = |text: &str| match serde_json::from_str::<Value>(text) {
            Ok(value) => {
                self.remember_protocol(msg, &value);
                answered |= request_id.is_some_and(|id| value.get("id") == Some(id));
                self.write_line(&value);
            }
            Err(_) => eprintln!("maga exec: {}: ignored a non-JSON message", self.name),
        };
        let mut reader = body.into_reader();
        if content_type.contains("text/event-stream") {
            read_sse(BufReader::new(reader), &mut deliver)
                .map_err(|e| self.scrub(&format!("stream failed: {e}")))?;
        } else {
            let mut text = String::new();
            reader
                .read_to_string(&mut text)
                .map_err(|e| self.scrub(&format!("reading the response failed: {e}")))?;
            if !text.trim().is_empty() {
                deliver(&text);
            }
        }
        // 202/204 for a request is a protocol violation: never leave the harness waiting.
        if request_id.is_some() && !answered {
            return Err("the server sent no response".to_string());
        }
        Ok(())
    }

    /// Keeps the negotiated protocol version to send on later requests, as the spec requires.
    fn remember_protocol(&self, request: &Value, response: &Value) {
        if request.get("method").and_then(Value::as_str) == Some("initialize")
            && let Some(version) = response
                .pointer("/result/protocolVersion")
                .and_then(Value::as_str)
        {
            *Self::lock(&self.protocol) = Some(version.to_string());
        }
    }

    /// Best-effort `DELETE` so the server can free the session; servers may answer 405.
    fn end_session(&self) {
        if Self::lock(&self.session).is_none() {
            return;
        }
        let req = self.agent.delete(&self.remote.url);
        if let Err(e) = self.with_headers(req).call() {
            eprintln!(
                "maga exec: {}: {}",
                self.name,
                self.scrub(&format!("ending the session failed: {e}"))
            );
        }
    }
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Calls `on_event` with the `data` of each SSE event (multi-line data joined by `\n`).
fn read_sse(reader: impl BufRead, on_event: &mut impl FnMut(&str)) -> std::io::Result<()> {
    let mut data: Vec<String> = Vec::new();
    for line in reader.lines() {
        let line = line?;
        if line.is_empty() {
            if !data.is_empty() {
                on_event(&data.join("\n"));
                data.clear();
            }
        } else if let Some(rest) = line.strip_prefix("data:") {
            data.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
        }
    }
    if !data.is_empty() {
        on_event(&data.join("\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_events_are_split_and_multiline_data_is_joined() {
        let text = ": comment\nevent: message\ndata: {\"a\":1}\n\ndata: {\"b\":\ndata: 2}\n\ndata:{\"c\":3}";
        let mut events = Vec::new();
        read_sse(text.as_bytes(), &mut |e| events.push(e.to_string())).unwrap();
        assert_eq!(events, ["{\"a\":1}", "{\"b\":\n2}", "{\"c\":3}"]);
    }
}
