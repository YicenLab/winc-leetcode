use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone)]
pub struct IncomingMessage {
    pub id: Option<Value>,
    pub method: String,
    pub params: Value,
}

#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JSON-RPC error {}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

type PendingMap = Arc<Mutex<HashMap<i64, oneshot::Sender<std::result::Result<Value, RpcError>>>>>;

#[derive(Clone)]
pub struct WincClient {
    tx: mpsc::UnboundedSender<String>,
    next_id: Arc<AtomicI64>,
    pending: PendingMap,
}

impl WincClient {
    #[cfg(test)]
    pub fn new_test() -> (Self, mpsc::UnboundedReceiver<String>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                tx,
                next_id: Arc::new(AtomicI64::new(1)),
                pending: Arc::new(Mutex::new(HashMap::new())),
            },
            rx,
        )
    }

    /// Spawns blocking stdin/stdout LSP-framed JSON-RPC 2.0 I/O threads and returns
    /// the client handle + receiver for incoming notifications/host-requests.
    pub fn start_stdio() -> (Self, mpsc::UnboundedReceiver<IncomingMessage>) {
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        let (in_tx, in_rx) = mpsc::unbounded_channel::<IncomingMessage>();
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));

        // Writer thread: strictly owns stdout so frames are never interleaved.
        std::thread::Builder::new()
            .name("winc-rpc-stdout".to_string())
            .spawn(move || {
                let stdout = std::io::stdout();
                let mut handle = stdout.lock();
                while let Some(body) = out_rx.blocking_recv() {
                    let bytes = body.as_bytes();
                    let header = format!("Content-Length: {}\r\n\r\n", bytes.len());
                    if handle.write_all(header.as_bytes()).is_err() {
                        break;
                    }
                    if handle.write_all(bytes).is_err() {
                        break;
                    }
                    if handle.flush().is_err() {
                        break;
                    }
                }
            })
            .expect("failed to spawn stdout thread");

        // Reader thread: reads Content-Length framed JSON-RPC 2.0 messages from stdin.
        let pending_reader = Arc::clone(&pending);
        std::thread::Builder::new()
            .name("winc-rpc-stdin".to_string())
            .spawn(move || {
                let stdin = std::io::stdin();
                let mut reader = BufReader::new(stdin.lock());
                loop {
                    match read_framed_message(&mut reader) {
                        Ok(Some(val)) => {
                            let has_method = val.get("method").and_then(|m| m.as_str()).is_some();
                            if !has_method {
                                if let Some(id_num) = val.get("id").and_then(|i| i.as_i64()) {
                                    let tx_opt = {
                                        let mut map = pending_reader.lock().unwrap();
                                        map.remove(&id_num)
                                    };
                                    if let Some(resp_tx) = tx_opt {
                                        if let Some(err) = val.get("error") {
                                            let code = err
                                                .get("code")
                                                .and_then(|c| c.as_i64())
                                                .unwrap_or(-32603);
                                            let message = err
                                                .get("message")
                                                .and_then(|m| m.as_str())
                                                .unwrap_or("Unknown JSON-RPC error")
                                                .to_string();
                                            let _ = resp_tx.send(Err(RpcError { code, message }));
                                        } else {
                                            let result = val
                                                .get("result")
                                                .cloned()
                                                .unwrap_or(Value::Null);
                                            let _ = resp_tx.send(Ok(result));
                                        }
                                    }
                                }
                                continue;
                            }

                            let method = val
                                .get("method")
                                .and_then(|m| m.as_str())
                                .unwrap_or_default()
                                .to_string();
                            let params = val.get("params").cloned().unwrap_or(Value::Null);
                            let id = val.get("id").cloned();

                            if in_tx
                                .send(IncomingMessage { id, method, params })
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(None) => {
                            // EOF on stdin -> Winc closed the pipe.
                            break;
                        }
                        Err(err) => {
                            eprintln!("[winc-leetcode] stdin read error: {err:#}");
                            break;
                        }
                    }
                }
            })
            .expect("failed to spawn stdin thread");

        (
            Self {
                tx: out_tx,
                next_id: Arc::new(AtomicI64::new(1)),
                pending,
            },
            in_rx,
        )
    }

    fn notify(&self, method: &str, params: Value) {
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        if let Ok(serialized) = serde_json::to_string(&msg) {
            let _ = self.tx.send(serialized);
        }
    }

    pub fn reply_error(&self, id: Value, code: i64, message: &str) {
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message
            }
        });
        if let Ok(serialized) = serde_json::to_string(&msg) {
            let _ = self.tx.send(serialized);
        }
    }

    async fn request(&self, method: &str, params: Value, timeout_secs: u64) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (resp_tx, resp_rx) = oneshot::channel();
        {
            let mut map = self.pending.lock().unwrap();
            map.insert(id, resp_tx);
        }

        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let serialized = serde_json::to_string(&msg)?;
        if self.tx.send(serialized).is_err() {
            let mut map = self.pending.lock().unwrap();
            map.remove(&id);
            return Err(anyhow!("Winc transport closed"));
        }

        match tokio::time::timeout(Duration::from_secs(timeout_secs), resp_rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(rpc_err))) => Err(anyhow!(rpc_err)),
            Ok(Err(_)) => Err(anyhow!("Winc request {method} dropped")),
            Err(_) => {
                let mut map = self.pending.lock().unwrap();
                map.remove(&id);
                Err(anyhow!("Winc request {method} timed out after {timeout_secs}s"))
            }
        }
    }

    // ---- High-level Winc Protocol 1 (Revision 45) API helpers ----

    pub fn render_page(&self, page: &str, tab: Option<i64>, wide: bool, nodes: Vec<Value>) {
        let mut params = serde_json::Map::new();
        params.insert("page".to_string(), json!(page));
        if let Some(t) = tab {
            params.insert("tab".to_string(), json!(t));
        }
        if wide {
            params.insert("width".to_string(), json!("wide"));
        }
        params.insert("nodes".to_string(), Value::Array(nodes));
        self.notify("winc/render", Value::Object(params));
    }

    pub fn set_input(&self, page: &str, tab: Option<i64>, id: &str, value: &str) {
        let mut params = serde_json::Map::new();
        params.insert("page".to_string(), json!(page));
        if let Some(t) = tab {
            params.insert("tab".to_string(), json!(t));
        }
        params.insert("id".to_string(), json!(id));
        params.insert("value".to_string(), json!(truncate_chars(value, 10_000)));
        self.notify("winc/setInput", Value::Object(params));
    }

    pub fn set_badge(&self, page: &str, badge: Value, tooltip: Option<&str>) {
        let mut params = serde_json::Map::new();
        params.insert("page".to_string(), json!(page));
        params.insert("badge".to_string(), badge);
        if let Some(tip) = tooltip {
            params.insert("tooltip".to_string(), json!(truncate_chars(tip, 200)));
        }
        self.notify("winc/setBadge", Value::Object(params));
    }

    pub fn open_file(&self, path: &str, line: Option<usize>, column: Option<usize>) {
        let mut params = serde_json::Map::new();
        params.insert("path".to_string(), json!(path));
        params.insert("view".to_string(), json!("text"));
        if let Some(l) = line {
            params.insert("line".to_string(), json!(l.max(1)));
        }
        if let Some(c) = column {
            params.insert("column".to_string(), json!(c.max(1)));
        }
        self.notify("winc/openFile", Value::Object(params));
    }

    pub fn put_image(&self, key: &str, mime: &str, data_b64: &str) {
        self.notify(
            "winc/putImage",
            json!({
                "key": truncate_chars(key, 128),
                "mime": mime,
                "data": data_b64
            }),
        );
    }

    pub async fn show_page(&self, page: &str, focus: bool) -> Result<()> {
        let _ = self
            .request(
                "winc/showPage",
                json!({
                    "page": page,
                    "focus": focus
                }),
                5,
            )
            .await?;
        Ok(())
    }

    /// Fetches the active editor's document id and full text, or `None` if no text editor is active.
    pub async fn get_editor_snapshot(&self) -> Result<Option<(i64, String)>> {
        let res = self
            .request("winc/getEditor", json!({ "text": true }), 10)
            .await?;
        if res.is_null() {
            return Ok(None);
        }
        let doc_id = res
            .get("document")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| anyhow!("Missing document id in winc/getEditor reply"))?;
        Ok(Some((
            doc_id,
            res.get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        )))
    }

    /// Fetches the active editor's full document text, or `None` if no text editor is active.
    pub async fn get_editor_text(&self) -> Result<Option<String>> {
        Ok(self.get_editor_snapshot().await?.map(|(_, text)| text))
    }

    pub async fn get_secret(&self, key: &str) -> Result<Option<String>> {
        let res = self
            .request("winc/getSecret", json!({ "key": key }), 10)
            .await?;
        Ok(res
            .get("value")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty()))
    }

    pub async fn show_input(
        &self,
        title: &str,
        value: &str,
        placeholder: &str,
        password: bool,
    ) -> Result<Option<String>> {
        let res = self
            .request(
                "winc/showInput",
                json!({
                    "title": truncate_chars(title, 96),
                    "value": value,
                    "placeholder": truncate_chars(placeholder, 196),
                    "password": password
                }),
                300,
            )
            .await?;
        Ok(res
            .get("value")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()))
    }

    pub async fn show_pick(
        &self,
        title: &str,
        placeholder: &str,
        items: Vec<(String, Option<String>)>,
        selected: usize,
    ) -> Result<Option<usize>> {
        let capped: Vec<Value> = items
            .into_iter()
            .take(1000)
            .map(|(label, detail)| {
                let mut obj = serde_json::Map::new();
                obj.insert("label".to_string(), json!(truncate_chars(&label, 196)));
                if let Some(d) = detail {
                    if !d.is_empty() {
                        obj.insert("detail".to_string(), json!(truncate_chars(&d, 196)));
                    }
                }
                Value::Object(obj)
            })
            .collect();

        if capped.is_empty() {
            return Ok(None);
        }
        let sel = selected.min(capped.len().saturating_sub(1));
        let res = self
            .request(
                "winc/showPick",
                json!({
                    "title": truncate_chars(title, 96),
                    "placeholder": truncate_chars(placeholder, 196),
                    "items": capped,
                    "selected": sel
                }),
                300,
            )
            .await?;
        Ok(res.get("index").and_then(|v| v.as_u64()).map(|n| n as usize))
    }
}

fn read_framed_message<R: BufRead + Read>(reader: &mut R) -> Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();

    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line).context("read header line")?;
        if bytes_read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if content_length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = Some(
                    val.trim()
                        .parse::<usize>()
                        .context("invalid Content-Length header")?,
                );
            }
        }
    }

    let len = content_length.ok_or_else(|| anyhow!("missing Content-Length header"))?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).context("read JSON-RPC body")?;
    let val: Value = serde_json::from_slice(&buf).context("parse JSON-RPC body")?;
    Ok(Some(val))
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            break;
        }
        out.push(ch);
    }
    out
}

fn truncate_bytes_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

// ---- CPUI Node Builders ----

pub fn node_heading(text: &str) -> Value {
    json!({
        "type": "heading",
        "text": truncate_chars(text, 2000)
    })
}

pub fn node_text(text: &str, muted: bool) -> Value {
    if muted {
        json!({
            "type": "text",
            "text": truncate_chars(text, 90_000),
            "muted": true
        })
    } else {
        json!({
            "type": "text",
            "text": truncate_chars(text, 90_000)
        })
    }
}

pub fn node_text_tone(text: &str, tone: &str) -> Value {
    json!({
        "type": "text",
        "text": truncate_chars(text, 90_000),
        "tone": tone
    })
}

pub fn node_rich_text(spans: Vec<Value>) -> Value {
    json!({
        "type": "text",
        "spans": spans
    })
}

pub fn node_separator() -> Value {
    json!({ "type": "separator" })
}

pub fn node_button(
    id: &str,
    text: &str,
    primary: bool,
    icon: Option<&str>,
    compact: bool,
    tooltip: Option<&str>,
    disabled: bool,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".to_string(), json!("button"));
    obj.insert("id".to_string(), json!(truncate_chars(id, 128)));
    obj.insert("text".to_string(), json!(truncate_chars(text, 200)));
    if primary {
        obj.insert("primary".to_string(), json!(true));
    }
    if let Some(ic) = icon {
        obj.insert("icon".to_string(), json!(ic));
    }
    if compact {
        obj.insert("compact".to_string(), json!(true));
    }
    if let Some(tip) = tooltip {
        obj.insert("tooltip".to_string(), json!(truncate_chars(tip, 490)));
    }
    if disabled {
        obj.insert("disabled".to_string(), json!(true));
    }
    Value::Object(obj)
}

pub fn node_input(
    id: &str,
    value: &str,
    placeholder: &str,
    label: Option<&str>,
    multiline: bool,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".to_string(), json!("input"));
    obj.insert("id".to_string(), json!(truncate_chars(id, 128)));
    obj.insert("value".to_string(), json!(truncate_chars(value, 10_000)));
    obj.insert(
        "placeholder".to_string(),
        json!(truncate_chars(placeholder, 1000)),
    );
    if let Some(lbl) = label {
        obj.insert("label".to_string(), json!(truncate_chars(lbl, 500)));
    }
    if multiline {
        obj.insert("multiline".to_string(), json!(true));
    }
    Value::Object(obj)
}

pub fn node_select(
    id: &str,
    options: Vec<String>,
    selected: usize,
    compact: bool,
    label: Option<&str>,
    icon: Option<&str>,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".to_string(), json!("select"));
    obj.insert("id".to_string(), json!(truncate_chars(id, 128)));
    obj.insert("options".to_string(), json!(options));
    obj.insert("value".to_string(), json!(selected));
    if compact {
        obj.insert("compact".to_string(), json!(true));
    }
    if let Some(lbl) = label {
        obj.insert("label".to_string(), json!(truncate_chars(lbl, 500)));
    }
    if let Some(ic) = icon {
        obj.insert("icon".to_string(), json!(ic));
    }
    Value::Object(obj)
}

pub fn node_markdown(source: &str) -> Value {
    json!({
        "type": "markdown",
        "source": truncate_bytes_utf8(source, 250_000)
    })
}

pub fn node_code(language: &str, text: &str) -> Value {
    json!({
        "type": "code",
        "language": truncate_chars(language, 32),
        "text": truncate_chars(text, 90_000)
    })
}

pub fn node_link(text: &str, url: &str) -> Value {
    json!({
        "type": "link",
        "text": truncate_chars(text, 500),
        "url": truncate_chars(url, 2048)
    })
}

pub fn node_table(caption: Option<&str>, head: Vec<Vec<Value>>, body: Vec<Vec<Value>>) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".to_string(), json!("table"));
    if let Some(c) = caption {
        obj.insert("caption".to_string(), json!(truncate_chars(c, 500)));
    }
    obj.insert("head".to_string(), json!(head));
    obj.insert("body".to_string(), json!(body));
    Value::Object(obj)
}

pub fn node_row(gap: u32, children: Vec<Value>) -> Value {
    json!({
        "type": "box",
        "direction": "row",
        "gap": gap.min(64),
        "children": children
    })
}

pub fn node_column(id: Option<&str>, gap: u32, grow: bool, card: bool, children: Vec<Value>) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".to_string(), json!("box"));
    obj.insert("direction".to_string(), json!("column"));
    obj.insert("gap".to_string(), json!(gap.min(64)));
    if let Some(i) = id {
        obj.insert("id".to_string(), json!(truncate_chars(i, 128)));
    }
    if grow {
        obj.insert("grow".to_string(), json!(true));
    }
    if card {
        obj.insert("style".to_string(), json!("card"));
    }
    obj.insert("children".to_string(), Value::Array(children));
    Value::Object(obj)
}

pub fn node_tabs(id: &str, titles: Vec<String>, selected: Option<usize>, accordion: bool, children: Vec<Value>) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".to_string(), json!("tabs"));
    obj.insert("id".to_string(), json!(truncate_chars(id, 128)));
    obj.insert("titles".to_string(), json!(titles));
    match selected {
        Some(idx) => obj.insert("selected".to_string(), json!(idx)),
        None => obj.insert("selected".to_string(), Value::Null),
    };
    if accordion {
        obj.insert("kind".to_string(), json!("accordion"));
    }
    obj.insert("children".to_string(), Value::Array(children));
    Value::Object(obj)
}

pub fn node_tree(id: &str, items: Vec<Value>, selected: Option<&str>) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".to_string(), json!("tree"));
    obj.insert("id".to_string(), json!(truncate_chars(id, 128)));
    obj.insert("items".to_string(), Value::Array(items));
    match selected {
        Some(sel) => obj.insert("selected".to_string(), json!(truncate_chars(sel, 1024))),
        None => obj.insert("selected".to_string(), Value::Null),
    };
    Value::Object(obj)
}

#[allow(clippy::too_many_arguments)]
pub fn tree_item(
    id: &str,
    text: &str,
    detail: Option<&str>,
    icon: Option<&str>,
    mark: Option<&str>,
    count: Option<usize>,
    tooltip: Option<&str>,
    expanded: Option<bool>,
    expandable: Option<bool>,
    children: Option<Vec<Value>>,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("id".to_string(), json!(truncate_chars(id, 1024)));
    obj.insert("text".to_string(), json!(truncate_chars(text, 1900)));
    if let Some(d) = detail {
        if !d.is_empty() {
            obj.insert("detail".to_string(), json!(truncate_chars(d, 1900)));
        }
    }
    if let Some(ic) = icon {
        obj.insert("icon".to_string(), json!(ic));
    }
    if let Some(m) = mark {
        obj.insert("mark".to_string(), json!(m));
    }
    if let Some(c) = count {
        obj.insert("count".to_string(), json!(c));
    }
    if let Some(tip) = tooltip {
        obj.insert("tooltip".to_string(), json!(truncate_chars(tip, 490)));
    }
    if let Some(exp) = expanded {
        obj.insert("expanded".to_string(), json!(exp));
    }
    if let Some(exp_able) = expandable {
        obj.insert("expandable".to_string(), json!(exp_able));
    }
    if let Some(ch) = children {
        obj.insert("items".to_string(), Value::Array(ch));
    }
    Value::Object(obj)
}

pub fn node_clickable_card(id: &str, gap: u32, selected: bool, children: Vec<Value>) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".to_string(), json!("box"));
    obj.insert("direction".to_string(), json!("column"));
    obj.insert("id".to_string(), json!(truncate_chars(id, 128)));
    obj.insert("gap".to_string(), json!(gap.min(64)));
    obj.insert("style".to_string(), json!("card"));
    obj.insert("click".to_string(), json!(true));
    if selected {
        obj.insert("selected".to_string(), json!(true));
    }
    obj.insert("children".to_string(), Value::Array(children));
    Value::Object(obj)
}
