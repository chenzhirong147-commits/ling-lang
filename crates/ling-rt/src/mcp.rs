use crate::{resolve_tool_path, LingVal};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone)]
pub enum McpTransport {
    Stdio(String),
    Http(String),
}

pub fn is_mcp_source(source: &str) -> bool {
    source.starts_with("mcp:")
        || source.starts_with("mcp+stdio://")
        || source.starts_with("mcp+http://")
        || source.starts_with("mcp+https://")
        || source.starts_with("mcp://")
}

/// 解析 MCP 地址与可选 `#远端工具名` 别名
/// 支持格式：
/// - `mcp:python examples/tools/mcp_server.py`
/// - `mcp+stdio://python examples/tools/mcp_server.py#remote_name`
/// - `mcp+http://127.0.0.1:9000/mcp#get_weather`
/// - `mcp+https://api.example.com/mcp`
pub fn parse_mcp_endpoint(source: &str) -> Result<(McpTransport, Option<String>), String> {
    let trimmed = source.trim();
    let (addr_part, explicit_tool) = match trimmed.rsplit_once('#') {
        Some((left, right)) if !right.trim().is_empty() => {
            (left.trim(), Some(right.trim().to_string()))
        }
        _ => (trimmed, None),
    };

    if let Some(rest) = addr_part.strip_prefix("mcp+http://") {
        Ok((McpTransport::Http(format!("http://{}", rest)), explicit_tool))
    } else if let Some(rest) = addr_part.strip_prefix("mcp+https://") {
        Ok((
            McpTransport::Http(format!("https://{}", rest)),
            explicit_tool,
        ))
    } else if let Some(rest) = addr_part.strip_prefix("mcp+stdio://") {
        Ok((McpTransport::Stdio(rest.trim().to_string()), explicit_tool))
    } else if let Some(rest) = addr_part.strip_prefix("mcp://") {
        if rest.starts_with("http://") || rest.starts_with("https://") {
            Ok((McpTransport::Http(rest.to_string()), explicit_tool))
        } else {
            Ok((McpTransport::Stdio(rest.trim().to_string()), explicit_tool))
        }
    } else if let Some(rest) = addr_part.strip_prefix("mcp:") {
        Ok((McpTransport::Stdio(rest.trim().to_string()), explicit_tool))
    } else if addr_part.starts_with("http://") || addr_part.starts_with("https://") {
        Ok((McpTransport::Http(addr_part.to_string()), explicit_tool))
    } else {
        Ok((McpTransport::Stdio(addr_part.to_string()), explicit_tool))
    }
}

/// 供 `工具 ... 来自 "..."` 调用
pub fn call_mcp_from_tool_source(
    source: &str,
    default_tool_name: &str,
    arguments: &Value,
) -> Result<String, String> {
    let (transport, explicit_name) = parse_mcp_endpoint(source)?;
    let remote_tool = explicit_name.as_deref().unwrap_or(default_tool_name);
    match transport {
        McpTransport::Stdio(cmd) => call_mcp_stdio(&cmd, remote_tool, arguments),
        McpTransport::Http(url) => call_mcp_http(&url, remote_tool, arguments),
    }
}

/// 供内置函数 `工具列表(服务地址)` 调用：返回标准 MCP `tools/list` 结果
pub fn mcp_list_tools(endpoint: &str) -> Result<Vec<HashMap<String, LingVal>>, String> {
    let (transport, _) = parse_mcp_endpoint(endpoint)?;
    let result_val = match transport {
        McpTransport::Stdio(cmd) => mcp_stdio_rpc(&cmd, "tools/list", json!({}))?,
        McpTransport::Http(url) => mcp_http_rpc(&url, "tools/list", json!({}))?,
    };
    let tools_arr = result_val["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::with_capacity(tools_arr.len());
    for t in tools_arr {
        let mut m = HashMap::new();
        m.insert(
            "名称".into(),
            LingVal::Str(t["name"].as_str().unwrap_or("").to_string()),
        );
        m.insert(
            "描述".into(),
            LingVal::Str(t["description"].as_str().unwrap_or("").to_string()),
        );
        let schema_str = t
            .get("inputSchema")
            .map(|s| s.to_string())
            .unwrap_or_else(|| "{}".into());
        m.insert("参数结构".into(), LingVal::Str(schema_str));
        out.push(m);
    }
    Ok(out)
}

/// 供内置函数 `调用工具(服务地址, 工具名, 参数)` 调用
pub fn mcp_call_tool(
    endpoint: &str,
    tool_name: &str,
    arguments: &Value,
) -> Result<String, String> {
    let (transport, explicit) = parse_mcp_endpoint(endpoint)?;
    let remote_name = if tool_name.trim().is_empty() {
        explicit.as_deref().unwrap_or("")
    } else {
        tool_name.trim()
    };
    if remote_name.is_empty() {
        return Err("MCP 工具名不能为空".into());
    }
    match transport {
        McpTransport::Stdio(cmd) => call_mcp_stdio(&cmd, remote_name, arguments),
        McpTransport::Http(url) => call_mcp_http(&url, remote_name, arguments),
    }
}

fn call_mcp_stdio(cmd_line: &str, tool_name: &str, arguments: &Value) -> Result<String, String> {
    let result_val = mcp_stdio_rpc(
        cmd_line,
        "tools/call",
        json!({
            "name": tool_name,
            "arguments": arguments
        }),
    )?;
    extract_mcp_call_result(&result_val)
}

fn call_mcp_http(url: &str, tool_name: &str, arguments: &Value) -> Result<String, String> {
    let result_val = mcp_http_rpc(
        url,
        "tools/call",
        json!({
            "name": tool_name,
            "arguments": arguments
        }),
    )?;
    extract_mcp_call_result(&result_val)
}

fn extract_mcp_call_result(result: &Value) -> Result<String, String> {
    let is_err = result
        .get("isError")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let text = if let Some(contents) = result.get("content").and_then(|c| c.as_array()) {
        let mut pieces = Vec::new();
        for item in contents {
            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                pieces.push(t.to_string());
            } else if let Some(t) = item
                .get("resource")
                .and_then(|r| r.get("text"))
                .and_then(|v| v.as_str())
            {
                pieces.push(t.to_string());
            } else if let Some(d) = item.get("data").and_then(|v| v.as_str()) {
                pieces.push(d.to_string());
            } else {
                pieces.push(item.to_string());
            }
        }
        pieces.join("\n")
    } else if let Some(s) = result.as_str() {
        s.to_string()
    } else {
        result.to_string()
    };

    if is_err {
        Err(format!("MCP 工具返回错误: {}", text))
    } else {
        Ok(text)
    }
}

/// 交互式逐行 stdio JSON-RPC 2.0 握手与调用（兼容长驻 MCP Server，不依赖子进程主动退出）
fn mcp_stdio_rpc(cmd_line: &str, method: &str, params: Value) -> Result<Value, String> {
    let parts = split_command_line(cmd_line);
    if parts.is_empty() {
        return Err("MCP 启动命令为空".into());
    }
    let mut cmd = Command::new(&parts[0]);
    for arg in &parts[1..] {
        if let Some(resolved) = resolve_tool_path(arg) {
            cmd.arg(resolved);
        } else {
            cmd.arg(arg);
        }
    }
    if parts[0].to_lowercase().contains("python") {
        cmd.env("PYTHONUTF8", "1");
        cmd.env("PYTHONIOENCODING", "utf-8");
    }

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动 MCP 服务 '{}' 失败: {}", cmd_line, e))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "无法打开 MCP 子进程 stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法打开 MCP 子进程 stdout".to_string())?;
    let mut reader = BufReader::new(stdout);

    // 1. initialize (id = 1)
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "ling-runtime", "version": "0.5.0" }
        }
    });
    writeln!(stdin, "{}", init_req).map_err(|e| format!("发送 initialize 失败: {}", e))?;
    stdin
        .flush()
        .map_err(|e| format!("刷新 initialize 失败: {}", e))?;

    let init_resp = read_jsonrpc_response(&mut reader, 1)?;
    if let Some(err) = init_resp.get("error") {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("MCP initialize 返回错误: {}", err));
    }

    // 2. notifications/initialized
    let initialized_notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    writeln!(stdin, "{}", initialized_notif)
        .map_err(|e| format!("发送 notifications/initialized 失败: {}", e))?;

    // 3. 目标请求 (id = 2)
    let req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": method,
        "params": params
    });
    writeln!(stdin, "{}", req).map_err(|e| format!("发送 {} 失败: {}", method, e))?;
    stdin
        .flush()
        .map_err(|e| format!("刷新 {} 失败: {}", method, e))?;

    let resp = read_jsonrpc_response(&mut reader, 2);

    // 优雅关闭 stdin，若长驻服务未立即退出则结束子进程
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();

    let msg = resp?;
    if let Some(err) = msg.get("error") {
        return Err(format!("MCP {} 返回错误: {}", method, err));
    }
    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
}

fn read_jsonrpc_response<R: BufRead>(reader: &mut R, expected_id: i64) -> Result<Value, String> {
    let mut line = String::new();
    for _ in 0..512 {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取 MCP stdout 失败: {}", e))?;
        if n == 0 {
            return Err(format!(
                "MCP 服务提前关闭输出流，未收到 id={} 的 JSON-RPC 响应",
                expected_id
            ));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            let id_matches = v.get("id").and_then(|i| i.as_i64()) == Some(expected_id)
                || v.get("id").and_then(|i| i.as_str()) == Some(&expected_id.to_string());
            if id_matches {
                return Ok(v);
            }
        }
    }
    Err(format!(
        "超过最大读取行数，未收到 id={} 的 MCP 响应",
        expected_id
    ))
}

/// 标准 MCP Streamable HTTP (JSON-RPC 2.0 over HTTP POST，支持 Mcp-Session-Id 与 JSON/SSE 双响应)
fn mcp_http_rpc(url: &str, method: &str, params: Value) -> Result<Value, String> {
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "ling-runtime", "version": "0.5.0" }
        }
    });
    let (init_val, session_id) = http_post_mcp(url, &init_req, None)?;
    if let Some(err) = init_val.get("error") {
        return Err(format!("MCP HTTP initialize 返回错误: {}", err));
    }

    let notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let _ = http_post_mcp(url, &notif, session_id.as_deref());

    let call_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": method,
        "params": params
    });
    let (resp_val, _) = http_post_mcp(url, &call_req, session_id.as_deref())?;
    if let Some(err) = resp_val.get("error") {
        return Err(format!("MCP HTTP {} 返回错误: {}", method, err));
    }
    Ok(resp_val.get("result").cloned().unwrap_or(Value::Null))
}

fn http_post_mcp(
    url: &str,
    payload: &Value,
    session_id: Option<&str>,
) -> Result<(Value, Option<String>), String> {
    let body_str = payload.to_string();
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "--max-time",
        "30",
        "-i",
        "-X",
        "POST",
        url,
        "-H",
        "Content-Type: application/json",
        "-H",
        "Accept: application/json, text/event-stream",
    ]);
    if let Some(sid) = session_id {
        cmd.args(["-H", &format!("Mcp-Session-Id: {}", sid)]);
    }
    cmd.args(["--data-binary", "@-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 curl 失败: {}", e))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body_str.as_bytes())
            .map_err(|e| format!("写入 MCP HTTP 请求体失败: {}", e))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("等待 MCP HTTP 响应失败: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("MCP HTTP 请求失败: {}", stderr.trim()));
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let (headers_raw, body_raw) = split_http_headers_and_body(&raw);

    let mut found_sid = session_id.map(|s| s.to_string());
    for line in headers_raw.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("mcp-session-id") {
                let s = v.trim();
                if !s.is_empty() {
                    found_sid = Some(s.to_string());
                }
            }
        }
    }

    let body_trim = body_raw.trim();
    if body_trim.is_empty() {
        return Ok((Value::Null, found_sid));
    }

    // 1) 普通 application/json 响应
    if let Ok(v) = serde_json::from_str::<Value>(body_trim) {
        return Ok((v, found_sid));
    }

    // 2) text/event-stream SSE 响应（提取最后一条有效 JSON-RPC data）
    let mut last_json: Option<Value> = None;
    for line in body_trim.lines() {
        let t = line.trim();
        if let Some(data) = t.strip_prefix("data:") {
            let d = data.trim();
            if let Ok(v) = serde_json::from_str::<Value>(d) {
                last_json = Some(v);
            }
        }
    }
    if let Some(v) = last_json {
        return Ok((v, found_sid));
    }

    Err(format!(
        "无法解析 MCP HTTP 响应正文: {}",
        body_trim.chars().take(160).collect::<String>()
    ))
}

fn split_http_headers_and_body(raw: &str) -> (&str, &str) {
    // 处理可能出现的 HTTP/1.1 100 Continue 多段响应头
    let mut rest = raw;
    loop {
        let sep = rest
            .find("\r\n\r\n")
            .map(|i| (i, 4))
            .or_else(|| rest.find("\n\n").map(|i| (i, 2)));
        let Some((idx, sep_len)) = sep else {
            return ("", rest);
        };
        let hdr = &rest[..idx];
        let after = &rest[idx + sep_len..];
        let first_line = hdr.lines().next().unwrap_or("");
        if first_line.contains(" 100 ") && after.starts_with("HTTP/") {
            rest = after;
            continue;
        }
        return (hdr, after);
    }
}

fn split_command_line(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    for ch in s.chars() {
        match in_quote {
            Some(q) => {
                if ch == q {
                    in_quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    in_quote = Some(ch);
                } else if ch.is_whitespace() {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                } else {
                    cur.push(ch);
                }
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn test_mcp_streamable_http_end_to_end() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("mcp+http://{}/mcp", addr);

        // 启动一个遵循标准 MCP Streamable HTTP 规范的本地测试服务端（处理 3 次请求：initialize / initialized / tools/list 或 tools/call）
        let server = thread::spawn(move || {
            for _ in 0..6 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let body = req
                    .split_once("\r\n\r\n")
                    .map(|(_, b)| b)
                    .unwrap_or("");
                let msg: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
                let method = msg["method"].as_str().unwrap_or("");
                let id = msg.get("id").cloned().unwrap_or(json!(1));
                let (status, resp_body, extra_hdr) = match method {
                    "initialize" => (
                        "200 OK",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "protocolVersion": MCP_PROTOCOL_VERSION,
                                "capabilities": { "tools": {} },
                                "serverInfo": { "name": "test-mcp", "version": "1.0" }
                            }
                        })
                        .to_string(),
                        "Mcp-Session-Id: sess-test-001\r\n",
                    ),
                    "notifications/initialized" => ("202 Accepted", String::new(), ""),
                    "tools/list" => (
                        "200 OK",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "tools": [
                                    {
                                        "name": "查汇率",
                                        "description": "查询货币汇率",
                                        "inputSchema": { "type": "object", "properties": { "币种": { "type": "string" } } }
                                    }
                                ]
                            }
                        })
                        .to_string(),
                        "",
                    ),
                    "tools/call" => {
                        let currency = msg["params"]["arguments"]["币种"]
                            .as_str()
                            .unwrap_or("USD");
                        (
                            "200 OK",
                            format!(
                                "event: message\ndata: {}\n\n",
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": {
                                        "content": [
                                            { "type": "text", "text": format!("{}=7.25", currency) }
                                        ]
                                    }
                                })
                            ),
                            "",
                        )
                    }
                    _ => ("404 Not Found", "{}".into(), ""),
                };
                let ctype = if resp_body.starts_with("event:") {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                let http_resp = format!(
                    "HTTP/1.1 {}\r\nContent-Type: {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    status,
                    ctype,
                    extra_hdr,
                    resp_body.len(),
                    resp_body
                );
                let _ = stream.write_all(http_resp.as_bytes());
            }
        });

        let tools = mcp_list_tools(&url).expect("tools/list should succeed");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].get("名称").unwrap().to_display_string(), "查汇率");

        let out = mcp_call_tool(&url, "查汇率", &json!({ "币种": "EUR" }))
            .expect("tools/call SSE response should succeed");
        assert_eq!(out, "EUR=7.25");

        let _ = server.join();
    }
}
