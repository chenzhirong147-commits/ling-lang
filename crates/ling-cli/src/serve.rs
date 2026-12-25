use ling_codegen_cranelift::CompiledProgram;
use ling_mir::{lower, MirFunc, MirModule};
use ling_parser::parse_file_with_imports;
use ling_rt::{
    alloc_value, export_sessions, get_total_tokens_used, import_sessions, init_runtime,
    read_value, reset_heap_epoch, set_stream_sink, LingVal, RuntimeConfig,
};
use ling_sema::check;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct ServeOptions {
    pub file_path: PathBuf,
    pub host: String,
    pub port: u16,
    pub entry: Option<String>,
    pub api_key: Option<String>,
    pub cors_origin: String,
    pub mock: bool,
    pub trace: bool,
    pub cache: bool,
    pub watch: bool,
    pub sessions_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionRecord {
    id: String,
    updated_at: u64,
    turns: usize,
    tasks: HashMap<String, Vec<Value>>,
}

struct SessionStore {
    persist_dir: Option<PathBuf>,
    records: RwLock<HashMap<String, SessionRecord>>,
}

impl SessionStore {
    fn new(persist_dir: Option<PathBuf>) -> Self {
        let mut loaded = HashMap::new();
        if let Some(dir) = &persist_dir {
            let _ = fs::create_dir_all(dir);
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("json") {
                        if let Ok(raw) = fs::read_to_string(&p) {
                            if let Ok(rec) = serde_json::from_str::<SessionRecord>(&raw) {
                                loaded.insert(rec.id.clone(), rec);
                            }
                        }
                    }
                }
            }
        }
        Self {
            persist_dir,
            records: RwLock::new(loaded),
        }
    }

    fn load_tasks(&self, session_id: &str) -> HashMap<String, Vec<Value>> {
        self.records
            .read()
            .ok()
            .and_then(|m| m.get(session_id).map(|r| r.tasks.clone()))
            .unwrap_or_default()
    }

    fn save_tasks(&self, session_id: &str, tasks: HashMap<String, Vec<Value>>) -> usize {
        let turns: usize = tasks.values().map(|v| v.len() / 2).sum();
        let rec = SessionRecord {
            id: session_id.to_string(),
            updated_at: unix_timestamp(),
            turns,
            tasks,
        };
        if let Ok(mut guard) = self.records.write() {
            guard.insert(session_id.to_string(), rec.clone());
        }
        if let Some(dir) = &self.persist_dir {
            let _ = fs::create_dir_all(dir);
            let file_path = dir.join(format!("{}.json", safe_session_filename(session_id)));
            if let Ok(raw) = serde_json::to_string_pretty(&rec) {
                let _ = fs::write(file_path, raw);
            }
        }
        turns
    }

    fn list_summaries(&self) -> Vec<Value> {
        let Ok(guard) = self.records.read() else {
            return Vec::new();
        };
        let mut items: Vec<&SessionRecord> = guard.values().collect();
        items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        items
            .into_iter()
            .map(|r| {
                let mut task_names: Vec<&String> = r.tasks.keys().collect();
                task_names.sort();
                json!({
                    "session_id": r.id,
                    "turns": r.turns,
                    "tasks": task_names,
                    "updated_at": r.updated_at
                })
            })
            .collect()
    }

    fn get_record(&self, session_id: &str) -> Option<SessionRecord> {
        self.records.read().ok()?.get(session_id).cloned()
    }

    fn delete_one(&self, session_id: &str) -> bool {
        let existed = self
            .records
            .write()
            .ok()
            .map(|mut g| g.remove(session_id).is_some())
            .unwrap_or(false);
        if let Some(dir) = &self.persist_dir {
            let p = dir.join(format!("{}.json", safe_session_filename(session_id)));
            let _ = fs::remove_file(p);
        }
        existed
    }

    fn clear_all(&self) -> usize {
        let count = self
            .records
            .write()
            .ok()
            .map(|mut g| {
                let n = g.len();
                g.clear();
                n
            })
            .unwrap_or(0);
        if let Some(dir) = &self.persist_dir {
            if let Ok(entries) = fs::read_dir(dir) {
                for e in entries.flatten() {
                    if e.path().extension().and_then(|x| x.to_str()) == Some("json") {
                        let _ = fs::remove_file(e.path());
                    }
                }
            }
        }
        count
    }
}

fn safe_session_filename(id: &str) -> String {
    let mut out = String::with_capacity(id.len() * 2);
    for b in id.as_bytes() {
        if b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_' {
            out.push(*b as char);
        } else {
            out.push_str(&format!("_{:02x}", b));
        }
    }
    if out.is_empty() {
        "default".into()
    } else {
        out
    }
}

struct CompiledBundle {
    mir: MirModule,
    compiled: CompiledProgram,
    default_entry: String,
    flows: Vec<FlowInfo>,
    reload_count: u64,
}

#[derive(Clone)]
struct FlowInfo {
    name: String,
    params: Vec<String>,
}

struct ServerState {
    file_path: PathBuf,
    api_key: Option<String>,
    cors_origin: String,
    rt_config: RuntimeConfig,
    started_at: Instant,
    bundle: RwLock<Arc<CompiledBundle>>,
    sessions: SessionStore,
}

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn build_bundle(
    file_path: &Path,
    preferred_entry: Option<&str>,
    reload_count: u64,
) -> Result<CompiledBundle, String> {
    let (ast, _) = parse_file_with_imports(file_path).map_err(|diags| {
        let src = fs::read_to_string(file_path).unwrap_or_default();
        let file_str = file_path.to_string_lossy();
        diags
            .into_iter()
            .map(|d| d.render(&file_str, &src))
            .collect::<Vec<_>>()
            .join("\n")
    })?;

    let sema = check(&ast).map_err(|diags| {
        let src = fs::read_to_string(file_path).unwrap_or_default();
        let file_str = file_path.to_string_lossy();
        diags
            .into_iter()
            .map(|d| d.render(&file_str, &src))
            .collect::<Vec<_>>()
            .join("\n")
    })?;

    let mir = lower(&ast, &sema);
    let flows: Vec<FlowInfo> = mir
        .functions
        .iter()
        .filter(|f| {
            !f.name.starts_with("__test_")
                && !f.name.starts_with("__par_body_")
                && !f.name.starts_with("__closure_")
                && !f.name.starts_with("__方法_")
        })
        .map(|f| FlowInfo {
            name: f.name.clone(),
            params: f.params.clone(),
        })
        .collect();

    if flows.is_empty() {
        return Err("文件中没有可暴露为 API 的 `流程` 或 `函数`".into());
    }

    let default_entry = if let Some(e) = preferred_entry {
        if flows.iter().any(|f| f.name == e) {
            e.to_string()
        } else {
            return Err(format!(
                "找不到指定的入口流程 '{}'（可用流程：{}）",
                e,
                flows
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    } else {
        flows[0].name.clone()
    };

    let compiled = CompiledProgram::compile(&mir)?;
    Ok(CompiledBundle {
        mir,
        compiled,
        default_entry,
        flows,
        reload_count,
    })
}

pub fn run_serve(opts: ServeOptions) -> Result<(), String> {
    let initial = build_bundle(&opts.file_path, opts.entry.as_deref(), 0)?;
    let bind_addr = format!("{}:{}", opts.host, opts.port);
    let listener = TcpListener::bind(&bind_addr)
        .map_err(|e| format!("无法监听地址 {}：{}", bind_addr, e))?;
    let local_addr = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or(bind_addr);

    let flow_summary: Vec<String> = initial
        .flows
        .iter()
        .map(|f| format!("{}({})", f.name, f.params.join(", ")))
        .collect();
    let default_entry = initial.default_entry.clone();

    let state = Arc::new(ServerState {
        file_path: opts.file_path.clone(),
        api_key: opts.api_key.clone(),
        cors_origin: opts.cors_origin.clone(),
        rt_config: RuntimeConfig {
            mock_mode: opts.mock,
            trace: opts.trace,
            stream: false,
            use_cache: opts.cache,
        },
        started_at: Instant::now(),
        bundle: RwLock::new(Arc::new(initial)),
        sessions: SessionStore::new(opts.sessions_dir.clone()),
    });

    if opts.watch {
        let watch_state = Arc::clone(&state);
        let watch_entry = opts.entry.clone();
        thread::spawn(move || watch_loop(watch_state, watch_entry));
    }

    println!("====================================================================");
    println!("  灵语 API 服务已启动 (ling serve v{})", env!("CARGO_PKG_VERSION"));
    println!("====================================================================");
    println!("  源码文件  : {}", opts.file_path.display());
    println!("  监听地址  : http://{}", local_addr);
    println!("  调试台 UI : http://{}/", local_addr);
    println!("  OpenAPI   : http://{}/openapi.json", local_addr);
    println!("  默认入口  : POST http://{}/run  ->  {}", local_addr, default_entry);
    println!("  OpenAI    : POST http://{}/v1/chat/completions", local_addr);
    println!("  多轮会话  : GET/DELETE http://{}/sessions（请求体传 session_id）", local_addr);
    if let Some(dir) = &opts.sessions_dir {
        println!("  会话落盘  : {}", dir.display());
    }
    println!("  全部流程  : {}", flow_summary.join(" | "));
    println!(
        "  运行模式  : {}{}{}{}",
        if opts.mock { "Mock离线" } else { "Live真实模型" },
        if opts.cache { " + 缓存" } else { "" },
        if opts.watch { " + 热重载" } else { "" },
        if opts.api_key.is_some() {
            " + API密钥鉴权"
        } else {
            ""
        }
    );
    println!("  按 Ctrl+C 停止服务");
    println!("====================================================================");

    const MAX_CONCURRENT_CONNS: usize = 128;
    let active_conns = Arc::new(AtomicUsize::new(0));

    for incoming in listener.incoming() {
        match incoming {
            Ok(mut stream) => {
                let prev = active_conns.fetch_add(1, Ordering::SeqCst);
                if prev >= MAX_CONCURRENT_CONNS {
                    active_conns.fetch_sub(1, Ordering::SeqCst);
                    send_json(
                        &mut stream,
                        503,
                        &state.cors_origin,
                        &json!({ "ok": false, "error": "服务器繁忙：并发连接数已达上限" }),
                    );
                    continue;
                }
                let st = Arc::clone(&state);
                let counter = Arc::clone(&active_conns);
                thread::spawn(move || {
                    struct ConnGuard(Arc<AtomicUsize>);
                    impl Drop for ConnGuard {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::SeqCst);
                        }
                    }
                    let _guard = ConnGuard(counter);
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        handle_connection(stream, &st);
                    }));
                });
            }
            Err(e) => {
                eprintln!("[ling serve] 接受连接失败: {}", e);
            }
        }
    }
    Ok(())
}

fn watch_loop(state: Arc<ServerState>, preferred_entry: Option<String>) {
    let mut last_sig = compute_watch_signature(&state.file_path);
    loop {
        thread::sleep(Duration::from_millis(500));
        let now_sig = compute_watch_signature(&state.file_path);
        if now_sig != last_sig {
            last_sig = now_sig;
            let next_count = state
                .bundle
                .read()
                .map(|b| b.reload_count + 1)
                .unwrap_or(1);
            match build_bundle(&state.file_path, preferred_entry.as_deref(), next_count) {
                Ok(new_bundle) => {
                    if let Ok(mut guard) = state.bundle.write() {
                        *guard = Arc::new(new_bundle);
                    }
                    println!(
                        "[热重载 #{}] 检测到源码变动，已自动重新编译并生效！",
                        next_count
                    );
                }
                Err(err) => {
                    eprintln!(
                        "[热重载失败] 保持旧版本继续提供服务，请修复以下问题：\n{}",
                        err
                    );
                }
            }
        }
    }
}

fn compute_watch_signature(entry: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut files = vec![entry.to_path_buf()];
    if let Some(dir) = entry.parent() {
        if let Ok(rd) = fs::read_dir(dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.extension().and_then(|e| e.to_str()) == Some("ling") && p != entry {
                    files.push(p);
                }
            }
        }
    }
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let m = file_mtime(&p);
            (p, m)
        })
        .collect()
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn handle_connection(mut stream: TcpStream, state: &ServerState) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));

    let req = match parse_http_request(&mut stream) {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(msg) => {
            send_json(
                &mut stream,
                400,
                &state.cors_origin,
                &json!({ "ok": false, "error": msg }),
            );
            return;
        }
    };

    if req.method == "OPTIONS" {
        send_empty(&mut stream, 204, &state.cors_origin);
        return;
    }

    let path_only = req.path.split('?').next().unwrap_or("/");
    let decoded_path = percent_decode(path_only);

    // 公开端点：首页调试台 / 健康检查 / OpenAPI 文档
    match (req.method.as_str(), decoded_path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            let bundle = state.bundle.read().unwrap().clone();
            let html = render_console_html(&state.file_path, &bundle, state.api_key.is_some());
            send_html(&mut stream, 200, &state.cors_origin, &html);
            return;
        }
        ("GET", "/health") => {
            let bundle = state.bundle.read().unwrap().clone();
            let flows: Vec<Value> = bundle
                .flows
                .iter()
                .map(|f| json!({ "name": f.name, "params": f.params }))
                .collect();
            send_json(
                &mut stream,
                200,
                &state.cors_origin,
                &json!({
                    "ok": true,
                    "version": env!("CARGO_PKG_VERSION"),
                    "file": state.file_path.to_string_lossy(),
                    "default_entry": bundle.default_entry,
                    "flows": flows,
                    "reloads": bundle.reload_count,
                    "active_sessions": state.sessions.list_summaries().len(),
                    "uptime_secs": state.started_at.elapsed().as_secs()
                }),
            );
            return;
        }
        ("GET", "/openapi.json") => {
            let bundle = state.bundle.read().unwrap().clone();
            let spec = build_openapi_spec(&state.file_path, &bundle);
            send_json(&mut stream, 200, &state.cors_origin, &spec);
            return;
        }
        _ => {}
    }

    // API 鉴权校验（当设置了 --api-key 时保护所有执行端点与 /v1/*）
    if let Some(expected_key) = &state.api_key {
        if !check_auth(&req.headers, expected_key) {
            send_json(
                &mut stream,
                401,
                &state.cors_origin,
                &json!({
                    "ok": false,
                    "error": "未授权：请提供有效的 Authorization: Bearer <密钥> 或 X-API-Key 请求头"
                }),
            );
            return;
        }
    }

    let bundle = state.bundle.read().unwrap().clone();

    match (req.method.as_str(), decoded_path.as_str()) {
        ("GET", "/v1/models") => {
            let now = unix_timestamp();
            let mut data: Vec<Value> = bundle
                .flows
                .iter()
                .map(|f| {
                    json!({
                        "id": f.name,
                        "object": "model",
                        "created": now,
                        "owned_by": "ling-lang"
                    })
                })
                .collect();
            data.push(json!({
                "id": "ling-default",
                "object": "model",
                "created": now,
                "owned_by": "ling-lang"
            }));
            send_json(
                &mut stream,
                200,
                &state.cors_origin,
                &json!({ "object": "list", "data": data }),
            );
        }
        ("POST", "/run") => {
            handle_flow_invoke(&mut stream, &req, &bundle, &bundle.default_entry, state);
        }
        ("POST", p) if p.starts_with("/api/") => {
            let flow_name = p.trim_start_matches("/api/").trim_matches('/');
            if flow_name.is_empty() || flow_name.starts_with("__test_") {
                send_json(
                    &mut stream,
                    404,
                    &state.cors_origin,
                    &json!({ "ok": false, "error": "流程名称无效" }),
                );
                return;
            }
            handle_flow_invoke(&mut stream, &req, &bundle, flow_name, state);
        }
        ("POST", "/v1/chat/completions") => {
            handle_openai_chat(&mut stream, &req, &bundle, state);
        }
        ("GET", "/sessions") => {
            let list = state.sessions.list_summaries();
            send_json(
                &mut stream,
                200,
                &state.cors_origin,
                &json!({ "ok": true, "count": list.len(), "sessions": list }),
            );
        }
        ("GET", p) if p.starts_with("/sessions/") => {
            let sid = p.trim_start_matches("/sessions/").trim_matches('/');
            match state.sessions.get_record(sid) {
                Some(rec) => send_json(
                    &mut stream,
                    200,
                    &state.cors_origin,
                    &json!({
                        "ok": true,
                        "session_id": rec.id,
                        "turns": rec.turns,
                        "updated_at": rec.updated_at,
                        "tasks": rec.tasks
                    }),
                ),
                None => send_json(
                    &mut stream,
                    404,
                    &state.cors_origin,
                    &json!({ "ok": false, "error": format!("未找到会话 '{}'", sid) }),
                ),
            }
        }
        ("DELETE", "/sessions") => {
            let cleared = state.sessions.clear_all();
            send_json(
                &mut stream,
                200,
                &state.cors_origin,
                &json!({ "ok": true, "cleared": cleared }),
            );
        }
        ("DELETE", p) if p.starts_with("/sessions/") => {
            let sid = p.trim_start_matches("/sessions/").trim_matches('/');
            let existed = state.sessions.delete_one(sid);
            send_json(
                &mut stream,
                200,
                &state.cors_origin,
                &json!({ "ok": true, "session_id": sid, "deleted": existed }),
            );
        }
        _ => {
            send_json(
                &mut stream,
                404,
                &state.cors_origin,
                &json!({
                    "ok": false,
                    "error": format!("未找到接口 {} {}", req.method, decoded_path),
                    "endpoints": [
                        "GET /",
                        "GET /health",
                        "GET /openapi.json",
                        "GET /v1/models",
                        "POST /run",
                        "POST /api/<流程名>",
                        "POST /v1/chat/completions",
                        "GET /sessions",
                        "GET /sessions/<session_id>",
                        "DELETE /sessions/<session_id>"
                    ]
                }),
            );
        }
    }
}

fn handle_flow_invoke(
    stream: &mut TcpStream,
    req: &HttpRequest,
    bundle: &CompiledBundle,
    flow_name: &str,
    state: &ServerState,
) {
    let Some(func) = bundle
        .mir
        .functions
        .iter()
        .find(|f| f.name == flow_name && !f.name.starts_with("__test_"))
    else {
        send_json(
            stream,
            404,
            &state.cors_origin,
            &json!({
                "ok": false,
                "error": format!("未找到流程 '{}'", flow_name),
                "available_flows": bundle.flows.iter().map(|f| &f.name).collect::<Vec<_>>()
            }),
        );
        return;
    };

    let body_json = match parse_json_body(&req.body) {
        Ok(v) => v,
        Err(e) => {
            send_json(
                stream,
                400,
                &state.cors_origin,
                &json!({ "ok": false, "error": e }),
            );
            return;
        }
    };

    let want_stream = body_json
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || req
            .headers
            .get("accept")
            .map(|a| a.contains("text/event-stream"))
            .unwrap_or(false);

    let session_id = extract_session_id(&body_json, &req.headers);

    let args = match extract_flow_args(func, &body_json) {
        Ok(a) => a,
        Err(e) => {
            send_json(
                stream,
                400,
                &state.cors_origin,
                &json!({ "ok": false, "error": e, "expected_params": func.params }),
            );
            return;
        }
    };

    let started = Instant::now();
    if want_stream {
        if write_sse_headers(stream, &state.cors_origin).is_err() {
            return;
        }
        let streamed_any = Arc::new(AtomicBool::new(false));
        let streamed_flag = Arc::clone(&streamed_any);
        let mut writer_clone = match stream.try_clone() {
            Ok(s) => Some(s),
            Err(_) => None,
        };

        let result = execute_flow(
            bundle,
            flow_name,
            &args,
            &state.rt_config,
            true,
            session_id.as_deref(),
            &state.sessions,
            Some(Box::new(move |delta: &str| {
                streamed_flag.store(true, Ordering::SeqCst);
                if let Some(w) = writer_clone.as_mut() {
                    let payload = json!({ "delta": delta }).to_string();
                    let _ = write!(w, "event: delta\ndata: {}\n\n", payload);
                    let _ = w.flush();
                }
            })),
        );

        let elapsed_ms = started.elapsed().as_millis();
        match result {
            Ok((val, tokens, turns)) => {
                let res_payload = json!({
                    "ok": true,
                    "flow": flow_name,
                    "session_id": session_id,
                    "session_turns": turns,
                    "result": val.to_json(),
                    "display": val.to_display_string(),
                    "streamed_chunks": streamed_any.load(Ordering::SeqCst),
                    "elapsed_ms": elapsed_ms,
                    "tokens": tokens
                });
                let _ = write!(stream, "event: result\ndata: {}\n\nevent: done\ndata: [DONE]\n\n", res_payload);
                let _ = stream.flush();
                log_request("POST", flow_name, 200, elapsed_ms, tokens);
            }
            Err(err) => {
                let err_payload = json!({ "ok": false, "error": err });
                let _ = write!(stream, "event: error\ndata: {}\n\n", err_payload);
                let _ = stream.flush();
                log_request("POST", flow_name, 500, elapsed_ms, 0);
            }
        }
    } else {
        match execute_flow(
            bundle,
            flow_name,
            &args,
            &state.rt_config,
            false,
            session_id.as_deref(),
            &state.sessions,
            None,
        ) {
            Ok((val, tokens, turns)) => {
                let elapsed_ms = started.elapsed().as_millis();
                log_request("POST", flow_name, 200, elapsed_ms, tokens);
                send_json(
                    stream,
                    200,
                    &state.cors_origin,
                    &json!({
                        "ok": true,
                        "flow": flow_name,
                        "session_id": session_id,
                        "session_turns": turns,
                        "result": val.to_json(),
                        "display": val.to_display_string(),
                        "elapsed_ms": elapsed_ms,
                        "tokens": tokens
                    }),
                );
            }
            Err(err) => {
                let elapsed_ms = started.elapsed().as_millis();
                log_request("POST", flow_name, 500, elapsed_ms, 0);
                send_json(
                    stream,
                    500,
                    &state.cors_origin,
                    &json!({ "ok": false, "flow": flow_name, "error": err }),
                );
            }
        }
    }
}

fn handle_openai_chat(
    stream: &mut TcpStream,
    req: &HttpRequest,
    bundle: &CompiledBundle,
    state: &ServerState,
) {
    let body_json = match parse_json_body(&req.body) {
        Ok(v) => v,
        Err(e) => {
            send_json(
                stream,
                400,
                &state.cors_origin,
                &json!({ "error": { "message": e, "type": "invalid_request_error" } }),
            );
            return;
        }
    };

    let req_model = body_json
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("ling-default");
    let flow_name = if bundle.flows.iter().any(|f| f.name == req_model) {
        req_model.to_string()
    } else {
        bundle.default_entry.clone()
    };

    let func = match bundle.mir.functions.iter().find(|f| f.name == flow_name) {
        Some(f) => f,
        None => {
            send_json(
                stream,
                404,
                &state.cors_origin,
                &json!({ "error": { "message": format!("未找到入口流程 '{}'", flow_name), "type": "invalid_request_error" } }),
            );
            return;
        }
    };

    // 提取 messages 中最后一条 user 消息作为主输入
    let user_msg = extract_last_user_message(&body_json).unwrap_or_default();
    let args: Vec<LingVal> = if func.params.is_empty() {
        Vec::new()
    } else if func.params.len() == 1 {
        vec![LingVal::str(user_msg)]
    } else {
        // 如果消息本身是 JSON 对象，尝试按字段名映射多参数；否则将第一参数设为消息文本，其余留空
        if let Ok(parsed_obj) = serde_json::from_str::<Value>(&user_msg) {
            if parsed_obj.is_object() {
                extract_flow_args(func, &parsed_obj).unwrap_or_else(|_| {
                    let mut v = vec![LingVal::str(user_msg.as_str())];
                    v.resize(func.params.len(), LingVal::str(""));
                    v
                })
            } else {
                let mut v = vec![LingVal::str(user_msg)];
                v.resize(func.params.len(), LingVal::str(""));
                v
            }
        } else {
            let mut v = vec![LingVal::str(user_msg)];
            v.resize(func.params.len(), LingVal::str(""));
            v
        }
    };

    let want_stream = body_json
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let session_id = extract_session_id(&body_json, &req.headers);
    let created = unix_timestamp();
    let completion_id = format!("chatcmpl-ling-{}", created);
    let started = Instant::now();

    if want_stream {
        if write_sse_headers(stream, &state.cors_origin).is_err() {
            return;
        }
        let streamed_any = Arc::new(AtomicBool::new(false));
        let streamed_flag = Arc::clone(&streamed_any);
        let mut writer_clone = stream.try_clone().ok();
        let cid_clone = completion_id.clone();
        let model_clone = flow_name.clone();

        let result = execute_flow(
            bundle,
            &flow_name,
            &args,
            &state.rt_config,
            true,
            session_id.as_deref(),
            &state.sessions,
            Some(Box::new(move |delta: &str| {
                streamed_flag.store(true, Ordering::SeqCst);
                if let Some(w) = writer_clone.as_mut() {
                    let chunk = json!({
                        "id": cid_clone,
                        "object": "chat.completion.chunk",
                        "created": created,
                        "model": model_clone,
                        "choices": [{
                            "index": 0,
                            "delta": { "role": "assistant", "content": delta },
                            "finish_reason": Value::Null
                        }]
                    });
                    let _ = write!(w, "data: {}\n\n", chunk);
                    let _ = w.flush();
                }
            })),
        );

        let elapsed_ms = started.elapsed().as_millis();
        match result {
            Ok((val, tokens, _)) => {
                if !streamed_any.load(Ordering::SeqCst) {
                    let content = val_to_chat_content(&val);
                    let chunk = json!({
                        "id": completion_id,
                        "object": "chat.completion.chunk",
                        "created": created,
                        "model": flow_name,
                        "choices": [{
                            "index": 0,
                            "delta": { "role": "assistant", "content": content },
                            "finish_reason": Value::Null
                        }]
                    });
                    let _ = write!(stream, "data: {}\n\n", chunk);
                }
                let end_chunk = json!({
                    "id": completion_id,
                    "object": "chat.completion.chunk",
                    "created": created,
                    "model": flow_name,
                    "choices": [{
                        "index": 0,
                        "delta": {},
                        "finish_reason": "stop"
                    }]
                });
                let _ = write!(stream, "data: {}\n\ndata: [DONE]\n\n", end_chunk);
                let _ = stream.flush();
                log_request("POST", "/v1/chat/completions", 200, elapsed_ms, tokens);
            }
            Err(err) => {
                let err_chunk = json!({ "error": { "message": err, "type": "server_error" } });
                let _ = write!(stream, "data: {}\n\ndata: [DONE]\n\n", err_chunk);
                let _ = stream.flush();
                log_request("POST", "/v1/chat/completions", 500, elapsed_ms, 0);
            }
        }
    } else {
        match execute_flow(
            bundle,
            &flow_name,
            &args,
            &state.rt_config,
            false,
            session_id.as_deref(),
            &state.sessions,
            None,
        ) {
            Ok((val, tokens, turns)) => {
                let elapsed_ms = started.elapsed().as_millis();
                let content = val_to_chat_content(&val);
                log_request("POST", "/v1/chat/completions", 200, elapsed_ms, tokens);
                send_json(
                    stream,
                    200,
                    &state.cors_origin,
                    &json!({
                        "id": completion_id,
                        "object": "chat.completion",
                        "created": created,
                        "model": flow_name,
                        "session_id": session_id,
                        "session_turns": turns,
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": content
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {
                            "prompt_tokens": 0,
                            "completion_tokens": tokens,
                            "total_tokens": tokens
                        },
                        "ling_result": val.to_json()
                    }),
                );
            }
            Err(err) => {
                let elapsed_ms = started.elapsed().as_millis();
                log_request("POST", "/v1/chat/completions", 500, elapsed_ms, 0);
                send_json(
                    stream,
                    500,
                    &state.cors_origin,
                    &json!({ "error": { "message": err, "type": "server_error" } }),
                );
            }
        }
    }
}

fn extract_session_id(body: &Value, headers: &HashMap<String, String>) -> Option<String> {
    for key in ["session_id", "会话编号", "会话"] {
        if let Some(s) = body.get(key).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    for hkey in ["x-ling-session-id", "x-session-id"] {
        if let Some(s) = headers.get(hkey) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn execute_flow(
    bundle: &CompiledBundle,
    flow_name: &str,
    args: &[LingVal],
    base_cfg: &RuntimeConfig,
    enable_stream: bool,
    session_id: Option<&str>,
    session_store: &SessionStore,
    sink: Option<Box<dyn FnMut(&str)>>,
) -> Result<(LingVal, u64, usize), String> {
    let mut cfg = base_cfg.clone();
    cfg.stream = enable_stream;
    init_runtime(bundle.mir.clone(), cfg);
    if let Some(sid) = session_id {
        let history = session_store.load_tasks(sid);
        if !history.is_empty() {
            import_sessions(history);
        }
    }
    set_stream_sink(sink);

    let handles: Vec<i64> = args.iter().cloned().map(alloc_value).collect();
    let before_tokens = get_total_tokens_used();
    let call_res = bundle.compiled.call_native(flow_name, &handles);
    let after_tokens = get_total_tokens_used();
    set_stream_sink(None);

    let turns = if let Some(sid) = session_id {
        let updated = export_sessions();
        session_store.save_tasks(sid, updated)
    } else {
        0
    };

    let res = match call_res {
        Ok(ret_h) => Ok((
            read_value(ret_h),
            after_tokens.saturating_sub(before_tokens),
            turns,
        )),
        Err(e) => Err(e),
    };
    reset_heap_epoch();
    res
}

fn val_to_chat_content(val: &LingVal) -> String {
    match val {
        LingVal::Str(s) => s.to_string(),
        LingVal::Struct { .. } | LingVal::Map(_) | LingVal::List(_) => {
            serde_json::to_string_pretty(&val.to_json()).unwrap_or_else(|_| val.to_display_string())
        }
        _ => val.to_display_string(),
    }
}

fn extract_last_user_message(body: &Value) -> Option<String> {
    let msgs = body.get("messages")?.as_array()?;
    for msg in msgs.iter().rev() {
        if msg.get("role").and_then(|r| r.as_str()) == Some("user") {
            if let Some(s) = msg.get("content").and_then(|c| c.as_str()) {
                return Some(s.to_string());
            }
            if let Some(arr) = msg.get("content").and_then(|c| c.as_array()) {
                let joined: Vec<&str> = arr
                    .iter()
                    .filter_map(|part| part.get("text").and_then(|t| t.as_str()))
                    .collect();
                if !joined.is_empty() {
                    return Some(joined.join("\n"));
                }
            }
        }
    }
    None
}

fn extract_flow_args(func: &MirFunc, body: &Value) -> Result<Vec<LingVal>, String> {
    if func.params.is_empty() {
        return Ok(Vec::new());
    }

    // 方式 1：{"args": [...]} 位置参数数组
    if let Some(arr) = body.get("args").and_then(|v| v.as_array()) {
        if arr.len() < func.params.len() {
            return Err(format!(
                "参数不足：流程 '{}' 需要 {} 个参数（{}），实际只传了 {} 个",
                func.name,
                func.params.len(),
                func.params.join(", "),
                arr.len()
            ));
        }
        return Ok(arr
            .iter()
            .take(func.params.len())
            .map(|v| LingVal::from_json(v, None))
            .collect());
    }

    // 方式 2：按流程参数名具名传入，如 {"用户原文": "..."}
    if let Some(obj) = body.as_object() {
        let matched_count = func
            .params
            .iter()
            .filter(|p| obj.contains_key(p.as_str()))
            .count();
        if matched_count == func.params.len() {
            return Ok(func
                .params
                .iter()
                .map(|p| LingVal::from_json(&obj[p], None))
                .collect());
        }

        // 方式 3：单参数快捷字段 {"input": ...} / {"text": ...} / {"message": ...} / {"query": ...}
        if func.params.len() == 1 {
            for alias in ["input", "text", "message", "query", "prompt", "内容", "输入"] {
                if let Some(v) = obj.get(alias) {
                    return Ok(vec![LingVal::from_json(v, None)]);
                }
            }
        }
    }

    Err(format!(
        "缺少必填参数：流程 '{}' 需要参数 [{}]，请按字段名传 JSON（例如 {{{}}}）或使用 {{\"args\": [...]}}",
        func.name,
        func.params.join(", "),
        func.params
            .iter()
            .map(|p| format!("\"{}\": \"...\"", p))
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

fn parse_json_body(body: &[u8]) -> Result<Value, String> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    let text = String::from_utf8(body.to_vec())
        .map_err(|_| "请求体不是合法的 UTF-8 编码".to_string())?;
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&text).map_err(|e| format!("请求体 JSON 格式错误：{}", e))
}

fn parse_http_request(stream: &mut TcpStream) -> Result<Option<HttpRequest>, String> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut request_line = String::new();
    let n = reader
        .read_line(&mut request_line)
        .map_err(|e| format!("读取请求行失败：{}", e))?;
    if n == 0 {
        return Ok(None);
    }

    let parts: Vec<&str> = request_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return Err("非法 HTTP 请求行".into());
    }
    let method = parts[0].to_uppercase();
    let path = parts[1].to_string();

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取请求头失败：{}", e))?;
        if bytes == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }

    // 处理 curl 大请求体时的 Expect: 100-continue
    if headers
        .get("expect")
        .map(|v| v.to_lowercase().contains("100-continue"))
        .unwrap_or(false)
    {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = stream.flush();
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if content_len > 16 * 1024 * 1024 {
        return Err("请求体超过 16MB 限制".into());
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|e| format!("读取请求体不完整：{}", e))?;
    }

    Ok(Some(HttpRequest {
        method,
        path,
        headers,
        body,
    }))
}

fn check_auth(headers: &HashMap<String, String>, expected_key: &str) -> bool {
    if let Some(auth) = headers.get("authorization") {
        let token = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
            .unwrap_or(auth.as_str())
            .trim();
        if token == expected_key {
            return true;
        }
    }
    if let Some(x_key) = headers.get("x-api-key") {
        if x_key.trim() == expected_key {
            return true;
        }
    }
    false
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

fn send_empty(stream: &mut TcpStream, status: u16, cors: &str) {
    let resp = format!(
        "HTTP/1.1 {} {}\r\n\
         Access-Control-Allow-Origin: {}\r\n\
         Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type, Authorization, X-API-Key, X-Ling-Session-Id, X-Session-Id\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n",
        status,
        status_reason(status),
        cors
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn send_json(stream: &mut TcpStream, status: u16, cors: &str, value: &Value) {
    let body = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into());
    let bytes = body.as_bytes();
    let header = format!(
        "HTTP/1.1 {} {}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Access-Control-Allow-Origin: {}\r\n\
         Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type, Authorization, X-API-Key, X-Ling-Session-Id, X-Session-Id\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        status,
        status_reason(status),
        cors,
        bytes.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(bytes);
    let _ = stream.flush();
}

fn send_html(stream: &mut TcpStream, status: u16, cors: &str, html: &str) {
    let bytes = html.as_bytes();
    let header = format!(
        "HTTP/1.1 {} {}\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Access-Control-Allow-Origin: {}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        status,
        status_reason(status),
        cors,
        bytes.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(bytes);
    let _ = stream.flush();
}

fn write_sse_headers(stream: &mut TcpStream, cors: &str) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/event-stream; charset=utf-8\r\n\
         Cache-Control: no-cache\r\n\
         Access-Control-Allow-Origin: {}\r\n\
         Access-Control-Allow-Headers: Content-Type, Authorization, X-API-Key, X-Ling-Session-Id, X-Session-Id\r\n\
         Connection: close\r\n\r\n",
        cors
    );
    stream.write_all(header.as_bytes())?;
    stream.flush()
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn log_request(method: &str, target: &str, status: u16, elapsed_ms: u128, tokens: u64) {
    println!(
        "[ling serve] {} {} -> {} ({}ms, {} tokens)",
        method, target, status, elapsed_ms, tokens
    );
}

fn build_openapi_spec(file_path: &Path, bundle: &CompiledBundle) -> Value {
    let mut paths = serde_json::Map::new();
    for flow in &bundle.flows {
        let mut props = serde_json::Map::new();
        for p in &flow.params {
            props.insert(p.clone(), json!({ "type": "string" }));
        }
        let op = json!({
            "post": {
                "summary": format!("调用灵语流程：{}", flow.name),
                "requestBody": {
                    "required": !flow.params.is_empty(),
                    "content": {
                        "application/json": {
                            "schema": {
                                "type": "object",
                                "properties": props,
                                "required": flow.params
                            }
                        }
                    }
                },
                "responses": {
                    "200": {
                        "description": "执行成功",
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "ok": { "type": "boolean" },
                                        "flow": { "type": "string" },
                                        "result": {},
                                        "display": { "type": "string" },
                                        "elapsed_ms": { "type": "integer" },
                                        "tokens": { "type": "integer" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
        paths.insert(format!("/api/{}", flow.name), op.clone());
        if flow.name == bundle.default_entry {
            paths.insert("/run".to_string(), op);
        }
    }
    paths.insert(
        "/v1/chat/completions".to_string(),
        json!({
            "post": {
                "summary": "OpenAI 兼容对话接口（直接驱动灵语流程）",
                "responses": { "200": { "description": "OpenAI ChatCompletion 响应" } }
            }
        }),
    );

    json!({
        "openapi": "3.0.3",
        "info": {
            "title": format!("灵语 API 服务 - {}", file_path.file_name().and_then(|s| s.to_str()).unwrap_or("app.ling")),
            "version": env!("CARGO_PKG_VERSION")
        },
        "paths": paths
    })
}

fn render_console_html(file_path: &Path, bundle: &CompiledBundle, need_auth: bool) -> String {
    let file_name = file_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("app.ling");
    let flows_json = serde_json::to_string(
        &bundle
            .flows
            .iter()
            .map(|f| json!({ "name": f.name, "params": f.params }))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".into());
    let default_entry = serde_json::to_string(&bundle.default_entry).unwrap_or_else(|_| "\"\"".into());

    format!(
        r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>灵语 API 调试台 - {file_name}</title>
<style>
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif; background: #0f172a; color: #e2e8f0; }}
  header {{ padding: 18px 28px; background: #1e293b; border-bottom: 1px solid #334155; display: flex; justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 12px; }}
  .title {{ font-size: 18px; font-weight: 700; color: #38bdf8; }}
  .badge {{ font-size: 12px; padding: 3px 10px; border-radius: 999px; background: #0ea5e922; color: #7dd3fc; border: 1px solid #0ea5e955; }}
  main {{ max-width: 1080px; margin: 24px auto; padding: 0 20px; display: grid; grid-template-columns: 1fr 1fr; gap: 20px; }}
  @media (max-width: 860px) {{ main {{ grid-template-columns: 1fr; }} }}
  .card {{ background: #1e293b; border: 1px solid #334155; border-radius: 12px; padding: 20px; }}
  h2 {{ margin: 0 0 14px; font-size: 15px; color: #f8fafc; }}
  label {{ display: block; font-size: 13px; color: #94a3b8; margin: 10px 0 6px; }}
  select, input, textarea {{ width: 100%; background: #0f172a; color: #f1f5f9; border: 1px solid #334155; border-radius: 8px; padding: 10px 12px; font-size: 14px; font-family: inherit; }}
  textarea {{ min-height: 84px; resize: vertical; }}
  .row {{ display: flex; gap: 10px; align-items: center; margin-top: 14px; flex-wrap: wrap; }}
  button {{ background: #0ea5e9; color: #082f49; font-weight: 700; border: none; border-radius: 8px; padding: 10px 18px; cursor: pointer; font-size: 14px; }}
  button:hover {{ background: #38bdf8; }}
  button:disabled {{ opacity: 0.5; cursor: wait; }}
  pre {{ background: #020617; border: 1px solid #1e293b; border-radius: 8px; padding: 14px; overflow: auto; font-size: 13px; line-height: 1.55; margin: 8px 0 0; white-space: pre-wrap; word-break: break-word; }}
  .meta {{ font-size: 12px; color: #94a3b8; margin-top: 8px; }}
  a {{ color: #38bdf8; text-decoration: none; }}
</style>
</head>
<body>
<header>
  <div>
    <span class="title">灵语（Ling）API 调试台</span>
    <span class="badge" style="margin-left:8px">{file_name}</span>
  </div>
  <div style="font-size:13px;color:#94a3b8">
    <a href="/health" target="_blank">/health</a> ·
    <a href="/openapi.json" target="_blank">/openapi.json</a> ·
    <a href="/v1/models" target="_blank">/v1/models</a> ·
    <a href="/sessions" target="_blank">/sessions</a>
  </div>
</header>
<main>
  <div class="card">
    <h2>1. 选择流程并传参</h2>
    <label>目标流程</label>
    <select id="flowSelect"></select>
    <div id="authWrap" style="display:{auth_display}">
      <label>API 密钥（Bearer Token）</label>
      <input id="apiKeyInput" type="password" placeholder="输入启动时 --api-key 指定的密钥" />
    </div>
    <label>多轮会话编号（session_id，留空则无状态调用）</label>
    <div class="row" style="margin-top:0">
      <input id="sessionInput" type="text" placeholder="例如 user-001" style="flex:1" />
      <button id="newSessBtn" type="button" style="background:#334155;color:#e2e8f0;padding:10px 12px">新建</button>
      <button id="clearSessBtn" type="button" style="background:#475569;color:#e2e8f0;padding:10px 12px">清空</button>
    </div>
    <div id="paramsWrap"></div>
    <div class="row">
      <button id="runBtn">调用接口</button>
      <label style="margin:0;display:inline-flex;align-items:center;gap:6px;cursor:pointer">
        <input id="streamChk" type="checkbox" style="width:auto" /> 流式 SSE
      </label>
      <span id="statusText" class="meta" style="margin:0"></span>
    </div>
    <label style="margin-top:16px">等价 curl 调用示例</label>
    <pre id="curlPreview"></pre>
  </div>
  <div class="card">
    <h2>2. 返回结果（JSON / 流式输出）</h2>
    <div id="metrics" class="meta">等待调用...</div>
    <pre id="output">点击左侧「调用接口」测试你的灵语流程</pre>
  </div>
</main>
<script>
const FLOWS = {flows_json};
const DEFAULT_ENTRY = {default_entry};
const flowSelect = document.getElementById("flowSelect");
const paramsWrap = document.getElementById("paramsWrap");
const curlPreview = document.getElementById("curlPreview");
const output = document.getElementById("output");
const metrics = document.getElementById("metrics");
const runBtn = document.getElementById("runBtn");
const streamChk = document.getElementById("streamChk");
const apiKeyInput = document.getElementById("apiKeyInput");
const sessionInput = document.getElementById("sessionInput");
const newSessBtn = document.getElementById("newSessBtn");
const clearSessBtn = document.getElementById("clearSessBtn");

FLOWS.forEach(f => {{
  const opt = document.createElement("option");
  opt.value = f.name;
  opt.textContent = f.name + "(" + f.params.join(", ") + ")" + (f.name === DEFAULT_ENTRY ? " [默认]" : "");
  if (f.name === DEFAULT_ENTRY) opt.selected = true;
  flowSelect.appendChild(opt);
}});

function currentFlow() {{
  return FLOWS.find(f => f.name === flowSelect.value) || FLOWS[0];
}}

function collectPayload() {{
  const payload = {{}};
  paramsWrap.querySelectorAll("[data-param]").forEach(el => {{
    const raw = el.value;
    if (/^-?\d+$/.test(raw.trim())) payload[el.dataset.param] = Number(raw.trim());
    else payload[el.dataset.param] = raw;
  }});
  if (streamChk.checked) payload.stream = true;
  if (sessionInput.value.trim()) payload.session_id = sessionInput.value.trim();
  return payload;
}}

function refreshCurl() {{
  const f = currentFlow();
  const payload = JSON.stringify(collectPayload(), null, 2);
  const url = location.origin + "/api/" + encodeURIComponent(f.name);
  const auth = apiKeyInput.value ? ` \\\n  -H "Authorization: Bearer ${{apiKeyInput.value}}"` : "";
  curlPreview.textContent = `curl -X POST "${{url}}" \\\n  -H "Content-Type: application/json"${{auth}} \\\n  -d '${{payload}}'`;
}}

function renderParams() {{
  const f = currentFlow();
  paramsWrap.innerHTML = "";
  if (!f.params.length) {{
    paramsWrap.innerHTML = '<div class="meta">该流程无需输入参数</div>';
  }} else {{
    f.params.forEach(p => {{
      const lab = document.createElement("label");
      lab.textContent = p;
      const ta = document.createElement("textarea");
      ta.dataset.param = p;
      ta.placeholder = "请输入参数 " + p;
      ta.addEventListener("input", refreshCurl);
      paramsWrap.appendChild(lab);
      paramsWrap.appendChild(ta);
    }});
  }}
  refreshCurl();
}}

flowSelect.addEventListener("change", renderParams);
streamChk.addEventListener("change", refreshCurl);
apiKeyInput.addEventListener("input", refreshCurl);
sessionInput.addEventListener("input", refreshCurl);
newSessBtn.addEventListener("click", () => {{
  sessionInput.value = "sess-" + Math.random().toString(36).slice(2, 8);
  refreshCurl();
}});
clearSessBtn.addEventListener("click", async () => {{
  const sid = sessionInput.value.trim();
  if (!sid) return;
  const headers = {{}};
  if (apiKeyInput.value) headers["Authorization"] = "Bearer " + apiKeyInput.value;
  await fetch("/sessions/" + encodeURIComponent(sid), {{ method: "DELETE", headers }});
  metrics.textContent = "已清空会话：" + sid;
}});
renderParams();

runBtn.addEventListener("click", async () => {{
  const f = currentFlow();
  const payload = collectPayload();
  const headers = {{ "Content-Type": "application/json" }};
  if (apiKeyInput.value) headers["Authorization"] = "Bearer " + apiKeyInput.value;
  runBtn.disabled = true;
  output.textContent = "请求中...";
  metrics.textContent = "正在调用 /api/" + f.name + " ...";
  const t0 = performance.now();
  try {{
    const resp = await fetch("/api/" + encodeURIComponent(f.name), {{
      method: "POST",
      headers,
      body: JSON.stringify(payload)
    }});
    if (payload.stream && resp.ok && resp.body) {{
      output.textContent = "";
      const reader = resp.body.getReader();
      const dec = new TextDecoder();
      let buf = "";
      while (true) {{
        const {{ done, value }} = await reader.read();
        if (done) break;
        buf += dec.decode(value, {{ stream: true }});
        output.textContent = buf;
      }}
      metrics.textContent = "流式完成 | HTTP " + resp.status + " | " + Math.round(performance.now() - t0) + "ms";
    }} else {{
      const data = await resp.json();
      output.textContent = JSON.stringify(data, null, 2);
      metrics.textContent = "HTTP " + resp.status + " | 耗时 " + (data.elapsed_ms ?? Math.round(performance.now() - t0)) + "ms | Tokens: " + (data.tokens ?? 0);
    }}
  }} catch (e) {{
    output.textContent = "调用失败: " + e;
  }} finally {{
    runBtn.disabled = false;
  }}
}});
</script>
</body>
</html>"##,
        file_name = file_name,
        auth_display = if need_auth { "block" } else { "none" },
        flows_json = flows_json,
        default_entry = default_entry,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send_raw_http(addr: &str, raw_req: &str) -> String {
        let mut s = TcpStream::connect(addr).expect("connect loopback");
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(raw_req.as_bytes()).unwrap();
        s.flush().unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    #[test]
    fn test_percent_decode_utf8() {
        assert_eq!(
            percent_decode("/api/%E5%88%86%E7%B1%BB%E6%BC%94%E7%A4%BA"),
            "/api/分类演示"
        );
        assert_eq!(percent_decode("/api/hello+world"), "/api/hello world");
    }

    #[test]
    fn test_serve_end_to_end_rest_and_openai_and_auth() {
        let tmp = std::env::temp_dir().join(format!(
            "ling_serve_test_{}.ling",
            unix_timestamp()
        ));
        let src = r#"
结构 响应卡片 ｛
    标题：文本
    分值：整数
｝

流程 生成卡片（用户输入：文本，倍数：整数）-》 响应卡片 ｛
    返回 响应卡片 ｛ 标题：“收到：” ＋ 用户输入，分值：倍数 × 10 ｝
｝

函数 问候（名字：文本）-》 文本 ｛
    返回 “你好，” ＋ 名字 ＋ “！”
｝
"#;
        fs::write(&tmp, src).unwrap();

        let bundle = build_bundle(&tmp, None, 0).expect("compile bundle");
        let state = Arc::new(ServerState {
            file_path: tmp.clone(),
            api_key: Some("secret-123".into()),
            cors_origin: "*".into(),
            rt_config: RuntimeConfig {
                mock_mode: true,
                trace: false,
                stream: false,
                use_cache: false,
            },
            started_at: Instant::now(),
            bundle: RwLock::new(Arc::new(bundle)),
            sessions: SessionStore::new(None),
        });

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let st_bg = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let st = Arc::clone(&st_bg);
                thread::spawn(move || handle_connection(stream, &st));
            }
        });

        // 1. GET /health 无需鉴权
        let r_health = send_raw_http(&addr, "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(r_health.starts_with("HTTP/1.1 200 OK"), "{}", r_health);
        assert!(r_health.contains("生成卡片"), "{}", r_health);

        // 2. GET /openapi.json
        let r_oas = send_raw_http(&addr, "GET /openapi.json HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(r_oas.starts_with("HTTP/1.1 200 OK"), "{}", r_oas);
        assert!(r_oas.contains("\"openapi\": \"3.0.3\""), "{}", r_oas);

        // 3. POST /run 未带密钥返回 401
        let r_unauth = send_raw_http(
            &addr,
            "POST /run HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}",
        );
        assert!(
            r_unauth.starts_with("HTTP/1.1 401 Unauthorized"),
            "{}",
            r_unauth
        );

        // 4. POST /run 带 Bearer 密钥 + 中文具名参数 -> 返回强类型 JSON 结构
        let body = r#"{"用户输入":"灵语","倍数":3}"#;
        let req = format!(
            "POST /run HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret-123\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let r_run = send_raw_http(&addr, &req);
        assert!(r_run.starts_with("HTTP/1.1 200 OK"), "{}", r_run);
        assert!(r_run.contains("收到：灵语"), "{}", r_run);
        assert!(r_run.contains("\"分值\": 30"), "{}", r_run);

        // 5. POST /api/<URL编码中文流程名>
        let body2 = r#"{"input":"开发者"}"#;
        let req2 = format!(
            "POST /api/%E9%97%AE%E5%80%99 HTTP/1.1\r\nHost: localhost\r\nX-API-Key: secret-123\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body2.len(),
            body2
        );
        let r_greet = send_raw_http(&addr, &req2);
        assert!(r_greet.starts_with("HTTP/1.1 200 OK"), "{}", r_greet);
        assert!(r_greet.contains("你好，开发者！"), "{}", r_greet);

        // 6. POST /v1/chat/completions（OpenAI 兼容 + SSE 流式）
        let oai_body = r#"{"model":"问候","messages":[{"role":"user","content":"世界"}],"stream":true}"#;
        let req3 = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret-123\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            oai_body.len(),
            oai_body
        );
        let r_oai = send_raw_http(&addr, &req3);
        assert!(r_oai.contains("text/event-stream"), "{}", r_oai);
        assert!(r_oai.contains("你好，世界！"), "{}", r_oai);
        assert!(r_oai.contains("[DONE]"), "{}", r_oai);

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn test_serve_persistent_session_id_and_endpoints() {
        let ts = unix_timestamp();
        let tmp = std::env::temp_dir().join(format!("ling_serve_sess_{}.ling", ts));
        let sess_dir = std::env::temp_dir().join(format!("ling_serve_sess_dir_{}", ts));
        let src = r#"
任务 对话助手（话：文本）-》 文本 ｛
    会话：真
    会话窗口：10
    提示：《《请回复：【【话】】》》
｝

流程 聊一聊（话：文本）-》 文本 ｛
    返回 话 -》 对话助手
｝
"#;
        fs::write(&tmp, src).unwrap();

        let bundle = build_bundle(&tmp, None, 0).expect("compile session bundle");
        let state = Arc::new(ServerState {
            file_path: tmp.clone(),
            api_key: None,
            cors_origin: "*".into(),
            rt_config: RuntimeConfig {
                mock_mode: true,
                trace: false,
                stream: false,
                use_cache: false,
            },
            started_at: Instant::now(),
            bundle: RwLock::new(Arc::new(bundle)),
            sessions: SessionStore::new(Some(sess_dir.clone())),
        });

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let st_bg = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let st = Arc::clone(&st_bg);
                thread::spawn(move || handle_connection(stream, &st));
            }
        });

        // 第 1 轮对话
        let b1 = r#"{"话":"你好","session_id":"u-42"}"#;
        let r1 = send_raw_http(
            &addr,
            &format!(
                "POST /run HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                b1.len(),
                b1
            ),
        );
        assert!(r1.starts_with("HTTP/1.1 200 OK"), "{}", r1);
        assert!(r1.contains("\"session_turns\": 1"), "{}", r1);

        // 第 2 轮对话（同一 session_id 应累计到 2 轮）
        let b2 = r#"{"话":"刚才聊了啥","session_id":"u-42"}"#;
        let r2 = send_raw_http(
            &addr,
            &format!(
                "POST /run HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                b2.len(),
                b2
            ),
        );
        assert!(r2.contains("\"session_turns\": 2"), "{}", r2);

        // 重建 SessionStore 从磁盘加载，验证落盘持久化生效
        let reloaded = SessionStore::new(Some(sess_dir.clone()));
        let rec = reloaded.get_record("u-42").expect("session persisted to disk");
        assert_eq!(rec.turns, 2);

        // GET /sessions 与 GET /sessions/u-42
        let r_list = send_raw_http(&addr, "GET /sessions HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(r_list.contains("\"u-42\""), "{}", r_list);
        let r_one = send_raw_http(&addr, "GET /sessions/u-42 HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(r_one.contains("\"turns\": 2"), "{}", r_one);

        // DELETE /sessions/u-42
        let r_del = send_raw_http(&addr, "DELETE /sessions/u-42 HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(r_del.contains("\"deleted\": true"), "{}", r_del);

        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_dir_all(&sess_dir);
    }
}
