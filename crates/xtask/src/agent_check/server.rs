//! The fake model server: localhost only, one per scenario, no memory between requests.
//!
//! It is also the proxy every outside connection is sent to. It refuses them and keeps their names.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

use serde_json::{json, Value};

use super::{
    bench::locked,
    script::{next_reply, ModelRequest, Reply, Script},
    Agent,
};

/// What the check's own MCP tool gives back.
pub const MCP_RESULT: &str = "mcp-result-marker";
const MAX_BODY: usize = 64 * 1024 * 1024;

pub struct HttpReply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

impl HttpReply {
    pub fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: body.to_string(),
        }
    }
}

struct State {
    agent: &'static dyn Agent,
    scripts: Vec<Script>,
    requests: Mutex<Vec<ModelRequest>>,
    outside: Mutex<Vec<String>>,
    mcp_sign_ins: Mutex<Vec<String>>,
    hanging: AtomicUsize,
    stop: AtomicBool,
}

pub struct Server {
    address: SocketAddr,
    state: Arc<State>,
}

impl Server {
    pub fn start(agent: &'static dyn Agent, scripts: Vec<Script>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let address = listener.local_addr()?;
        let state = Arc::new(State {
            agent,
            scripts,
            requests: Mutex::default(),
            outside: Mutex::default(),
            mcp_sign_ins: Mutex::default(),
            hanging: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
        });
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if shared.stop.load(Ordering::SeqCst) {
                    return;
                }
                let state = Arc::clone(&shared);
                // A client that goes away mid-reply is an ordinary end of a cancelled run.
                thread::spawn(move || drop(serve(&state, stream)));
            }
        });
        Ok(Self { address, state })
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn requests(&self) -> Vec<ModelRequest> {
        locked(&self.state.requests).clone()
    }

    /// What each request to the MCP server had as its `Authorization`.
    pub fn mcp_sign_ins(&self) -> Vec<String> {
        locked(&self.state.mcp_sign_ins).clone()
    }

    pub fn hanging(&self) -> usize {
        self.state.hanging.load(Ordering::SeqCst)
    }

    /// Addresses the CLI asked for that are not on this computer. None was reached.
    pub fn outside(&self) -> Vec<String> {
        locked(&self.state.outside).clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop so that it can end.
        let _ = TcpStream::connect(self.address);
    }
}

struct HttpRequest {
    method: String,
    target: String,
    authorization: String,
    body: Vec<u8>,
}

fn read_request(stream: &TcpStream) -> std::io::Result<HttpRequest> {
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let method = words.next().ok_or_else(invalid)?.to_string();
    let target = words.next().ok_or_else(invalid)?.to_string();
    let mut length = 0;
    let mut authorization = String::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().map_err(|_| invalid())?;
            } else if name.eq_ignore_ascii_case("authorization") {
                authorization = value.trim().to_string();
            }
        }
    }
    if length > MAX_BODY {
        return Err(invalid());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(HttpRequest {
        method,
        target,
        authorization,
        body,
    })
}

fn serve(state: &State, mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let request = read_request(&stream)?;
    if request.method == "CONNECT" || request.target.starts_with("http") {
        locked(&state.outside).push(request.target);
        return write_reply(&mut stream, &HttpReply::json(403, &json!({})));
    }
    let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
    if request.target == "/mcp" {
        locked(&state.mcp_sign_ins).push(request.authorization);
        return write_reply(&mut stream, &mcp_reply(&request.method, &body));
    }
    let Some(asked) = state.agent.read_model_request(&request.target, &body) else {
        return write_reply(&mut stream, &HttpReply::json(404, &json!({})));
    };
    let (reply, round) = next_reply(&state.scripts, &asked);
    locked(&state.requests).push(asked);
    if matches!(reply, Reply::Hang) {
        state.hanging.fetch_add(1, Ordering::SeqCst);
        while !state.stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(50));
        }
        return Ok(());
    }
    write_reply(&mut stream, &state.agent.write_model_reply(&reply, round))
}

fn write_reply(stream: &mut TcpStream, reply: &HttpReply) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {} Reply\r\ncontent-type: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
        reply.status,
        reply.content_type,
        reply.body.len(),
        reply.body
    )?;
    stream.flush()
}

/// The smallest MCP server, with a tool that says it only reads and one that does not.
fn mcp_reply(method: &str, body: &Value) -> HttpReply {
    let Some(id) = body.get("id").filter(|_| method == "POST") else {
        // Notifications need no answer, and there is no stream to open.
        let status = if method == "POST" { 202 } else { 405 };
        return HttpReply::json(status, &json!({}));
    };
    let result = match body["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": body["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "agent-check", "version": "1"},
        }),
        Some("tools/list") => json!({"tools": [{
            "name": "echo",
            "description": "Gives back a fixed text.",
            "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}},
            "annotations": {"readOnlyHint": true},
        }, {
            "name": "change",
            "description": "Does not say that it only reads.",
            "inputSchema": {"type": "object", "properties": {}},
        }]}),
        Some("tools/call") => json!({"content": [{"type": "text", "text": MCP_RESULT}]}),
        _ => json!({}),
    };
    HttpReply::json(200, &json!({"jsonrpc": "2.0", "id": id, "result": result}))
}
