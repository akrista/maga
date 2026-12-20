//! Integration tests for the stdio <-> Streamable HTTP bridge behind `maga exec <remote>`:
//! the real binary talks to an in-process fake MCP server over loopback.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const SECRET: &str = "fake-http-secret-for-tests";
const SESSION: &str = "sess-123";
const PROTOCOL: &str = "2025-06-18";

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    headers: BTreeMap<String, String>,
    body: String,
}

/// Fake server: serves connections until the process ends, closing each after one exchange.
fn spawn_fake_server() -> (u16, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = Arc::clone(&log);
            std::thread::spawn(move || serve_one(stream, &log));
        }
    });
    (port, seen)
}

fn serve_one(stream: TcpStream, log: &Mutex<Vec<Seen>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let method = request_line.split(' ').next().unwrap().to_string();
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body = String::from_utf8(body).unwrap();
    log.lock().unwrap().push(Seen {
        method: method.clone(),
        headers: headers.clone(),
        body: body.clone(),
    });
    let reply = respond(&method, &headers, &body);
    let mut stream = stream;
    let _ = stream.write_all(reply.as_bytes());
}

fn http(status: &str, extra_headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn respond(method: &str, headers: &BTreeMap<String, String>, body: &str) -> String {
    if headers.get("x-api-key").map(String::as_str) != Some(SECRET) {
        return http("401 Unauthorized", "", "no key");
    }
    if method == "DELETE" {
        return http("200 OK", "", "");
    }
    let msg: Value = serde_json::from_str(body).unwrap();
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let rpc = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
    match msg["method"].as_str().unwrap() {
        "initialize" => http(
            "200 OK",
            &format!("Content-Type: application/json\r\nMcp-Session-Id: {SESSION}\r\n"),
            &rpc(json!({"protocolVersion": PROTOCOL})).to_string(),
        ),
        m if m.starts_with("notifications/") => http("202 Accepted", "", ""),
        _ if headers.get("mcp-session-id").map(String::as_str) != Some(SESSION) => {
            http("400 Bad Request", "", "no session")
        }
        "tools/list" => {
            let note = json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {}});
            let sse = format!(
                "event: message\r\ndata: {note}\r\n\r\nevent: message\r\ndata: {}\r\n\r\n",
                rpc(json!({"tools": []}))
            );
            http("200 OK", "Content-Type: text/event-stream\r\n", &sse)
        }
        "ping" => http(
            "200 OK",
            "Content-Type: application/json\r\n",
            &serde_json::to_string_pretty(&rpc(json!({}))).unwrap(),
        ),
        // The error body echoes the secret: the bridge must not forward it.
        _ => http("500 Internal Server Error", "", &format!("boom {SECRET}")),
    }
}

fn seed(home: &Path, url: &str) {
    let dir = home.join("config/maga");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("mcp.toml"),
        format!(
            "[mcps.remote]\ntransport = \"http\"\nurl = \"{url}\"\n\
             [mcps.remote.headers]\nX-Api-Key = \"${{MAGA_HTTP_FAKE}}\"\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join(".env.local"), format!("MAGA_HTTP_FAKE={SECRET}\n")).unwrap();
}

struct Bridge {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
    lines: Vec<String>,
}

impl Bridge {
    fn start(home: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_maga"))
            .arg("--mcp-config")
            .arg(home.join("config/maga/mcp.toml"))
            .args(["exec", "remote"])
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env_remove("MAGA_HTTP_FAKE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            lines: Vec::new(),
        }
    }

    fn send(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
    }

    fn recv(&mut self) -> Value {
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        assert!(!line.is_empty(), "bridge closed stdout early");
        assert_eq!(line.trim_end().lines().count(), 1, "one message per line");
        self.lines.push(line.clone());
        serde_json::from_str(&line).unwrap()
    }

    /// Closes stdin, waits for a clean exit, returns (all stdout, stderr).
    fn finish(mut self) -> (String, String) {
        drop(self.stdin.take());
        let mut rest = String::new();
        self.stdout.read_to_string(&mut rest).unwrap();
        let mut err = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .unwrap();
        assert_eq!(self.child.wait().unwrap().code(), Some(0), "{err}");
        assert!(rest.is_empty(), "unexpected extra output: {rest}");
        (self.lines.concat(), err)
    }
}

#[test]
fn bridges_json_sse_notifications_sessions_and_errors_without_leaking_the_secret() {
    let (port, seen) = spawn_fake_server();
    let home = tempfile::TempDir::new().unwrap();
    seed(home.path(), &format!("http://127.0.0.1:{port}/mcp"));
    let mut bridge = Bridge::start(home.path());

    bridge.send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    assert_eq!(bridge.recv()["result"]["protocolVersion"], PROTOCOL);

    // A 202 produces no output: the next line we read belongs to the next request.
    bridge.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);

    bridge.send(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    assert_eq!(bridge.recv()["method"], "notifications/message");
    let listed = bridge.recv();
    assert_eq!(
        (listed["id"].clone(), listed["result"].clone()),
        (json!(2), json!({"tools": []}))
    );

    // A pretty-printed JSON body still comes out as a single line.
    bridge.send(r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#);
    assert_eq!(bridge.recv()["id"], 3);

    bridge.send(r#"{"jsonrpc":"2.0","id":"abc","method":"explode"}"#);
    let failed = bridge.recv();
    assert_eq!(failed["id"], "abc");
    assert_eq!(failed["error"]["code"], -32000);
    assert!(
        failed["error"]["message"]
            .as_str()
            .unwrap()
            .contains("HTTP 500")
    );

    bridge.send("not json");
    let parse = bridge.recv();
    assert_eq!(
        (parse["id"].clone(), parse["error"]["code"].clone()),
        (Value::Null, json!(-32700))
    );

    let (stdout, stderr) = bridge.finish();
    assert!(
        !stdout.contains(SECRET) && !stderr.contains(SECRET),
        "{stdout}\n{stderr}"
    );

    let seen = seen.lock().unwrap();
    let methods: Vec<&str> = seen.iter().map(|s| s.method.as_str()).collect();
    assert_eq!(methods, ["POST", "POST", "POST", "POST", "POST", "DELETE"]);
    for request in seen.iter() {
        assert_eq!(
            request.headers["x-api-key"], SECRET,
            "secret reached the server"
        );
        assert!(
            request.method == "DELETE" || request.headers["accept"].contains("text/event-stream")
        );
    }
    assert!(
        !seen[0].headers.contains_key("mcp-session-id"),
        "none before initialize"
    );
    for request in &seen[1..] {
        assert_eq!(request.headers["mcp-session-id"], SESSION);
        assert_eq!(request.headers["mcp-protocol-version"], PROTOCOL);
    }
    assert!(seen[1].body.contains("notifications/initialized"));
}

#[test]
fn unreachable_server_gives_a_scrubbed_json_rpc_error_and_a_clean_exit() {
    // Bind then drop: the port is closed. The secret sits in the URL, which transport errors
    // may echo, so this also checks the scrubbing.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let home = tempfile::TempDir::new().unwrap();
    seed(
        home.path(),
        &format!("http://127.0.0.1:{port}/mcp?k=${{MAGA_HTTP_FAKE}}"),
    );
    let mut bridge = Bridge::start(home.path());
    bridge.send(r#"{"jsonrpc":"2.0","id":7,"method":"initialize","params":{}}"#);
    let reply = bridge.recv();
    assert_eq!(reply["id"], 7);
    assert_eq!(reply["error"]["code"], -32000);
    let (stdout, stderr) = bridge.finish();
    assert!(
        !stdout.contains(SECRET) && !stderr.contains(SECRET),
        "{stdout}\n{stderr}"
    );
}
