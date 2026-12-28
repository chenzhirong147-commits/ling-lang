use crate::manifest::LingManifest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_REGISTRY_URL: &str = "http://127.0.0.1:7878";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageVersionMeta {
    pub version: String,
    pub checksum: String,
    pub file_count: usize,
    pub published_at_unix: u64,
    #[serde(default)]
    pub yanked: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackageRecord {
    pub name: String,
    pub description: String,
    pub latest: String,
    pub versions: BTreeMap<String, PackageVersionMeta>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RegistryIndex {
    pub packages: BTreeMap<String, PackageRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageBundle {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub checksum: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct RegistryServerConfig {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub auth_token: Option<String>,
}

struct RegistryStore {
    data_dir: PathBuf,
    index: RegistryIndex,
}

impl RegistryStore {
    fn open(data_dir: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(data_dir.join("packages"))
            .map_err(|e| format!("初始化注册中心存储目录 '{}' 失败: {}", data_dir.display(), e))?;
        let idx_path = data_dir.join("index.json");
        let index = if idx_path.is_file() {
            let raw = fs::read_to_string(&idx_path)
                .map_err(|e| format!("读取索引文件失败: {}", e))?;
            serde_json::from_str(&raw).unwrap_or_default()
        } else {
            RegistryIndex::default()
        };
        Ok(Self { data_dir, index })
    }

    fn save_index(&self) -> Result<(), String> {
        let raw = serde_json::to_string_pretty(&self.index)
            .map_err(|e| format!("序列化注册中心索引失败: {}", e))?;
        fs::write(self.data_dir.join("index.json"), raw)
            .map_err(|e| format!("保存注册中心索引失败: {}", e))
    }

    fn bundle_path(&self, name: &str, version: &str) -> PathBuf {
        self.data_dir
            .join("packages")
            .join(name)
            .join(version)
            .join("bundle.json")
    }
}

pub fn validate_segment(s: &str, label: &str) -> Result<(), String> {
    let t = s.trim();
    if t.is_empty()
        || t == "."
        || t == ".."
        || t.contains('/')
        || t.contains('\\')
        || t.contains("..")
        || t.contains(':')
        || t.contains('\0')
    {
        return Err(format!("非法{} '{}'", label, s));
    }
    Ok(())
}

pub fn validate_bundle_rel_path(rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() || rel.starts_with('/') || rel.starts_with('\\') || rel.contains('\0') {
        return Err(format!("非法包内文件路径: '{}'", rel));
    }
    let normalized = rel.replace('\\', "/");
    let mut out = PathBuf::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(':') {
            return Err(format!("检测到路径穿越或非法段: '{}'", rel));
        }
        out.push(seg);
    }
    Ok(out)
}

pub fn compute_bundle_checksum(files: &BTreeMap<String, String>) -> String {
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    for (rel, content) in files {
        for &b in rel.as_bytes() {
            h1 ^= b as u64;
            h1 = h1.wrapping_mul(0x100000001b3);
            h2 ^= (b as u64).wrapping_mul(31);
            h2 = h2.wrapping_mul(0x100000001b3);
        }
        h1 ^= 0xff;
        h1 = h1.wrapping_mul(0x100000001b3);
        for &b in content.as_bytes() {
            h1 ^= b as u64;
            h1 = h1.wrapping_mul(0x100000001b3);
            h2 ^= (b as u64).wrapping_mul(31);
            h2 = h2.wrapping_mul(0x100000001b3);
        }
    }
    format!("fnv1a128:{:016x}{:016x}", h1, h2)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for b in input.as_bytes() {
        let c = *b as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~') {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, BTreeMap<String, String>, Vec<u8>)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos;
            break;
        }
        if buf.len() > 64 * 1024 {
            return None;
        }
    }
    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_text.lines();
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_uppercase();
    let target = parts.next()?.to_string();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    let content_len: usize = headers
        .get("content-length")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    // 防止过大载荷耗尽内存（上限 16 MiB）
    if content_len > 16 * 1024 * 1024 {
        return None;
    }
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);
    Some((method, target, headers, body))
}

fn write_json_response(stream: &mut TcpStream, status: u16, reason: &str, body: &Value) {
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        status,
        reason,
        payload.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&payload);
    let _ = stream.flush();
}

fn check_auth(headers: &BTreeMap<String, String>, expected_token: &Option<String>) -> bool {
    let Some(tok) = expected_token else {
        return true;
    };
    let expected = format!("Bearer {}", tok);
    headers
        .get("authorization")
        .map(|actual| {
            actual.len() == expected.len()
                && actual
                    .as_bytes()
                    .iter()
                    .zip(expected.as_bytes().iter())
                    .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                    == 0
        })
        .unwrap_or(false)
}

fn handle_client(
    mut stream: TcpStream,
    store: Arc<Mutex<RegistryStore>>,
    auth_token: Arc<Option<String>>,
) {
    let Some((method, target, headers, body)) = read_http_request(&mut stream) else {
        return;
    };
    let (raw_path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    let path = raw_path.trim_end_matches('/');
    let path = if path.is_empty() { "/" } else { path };

    if method == "GET" && path == "/health" {
        let (pkgs, vers) = store
            .lock()
            .map(|st| {
                let p = st.index.packages.len();
                let v: usize = st.index.packages.values().map(|r| r.versions.len()).sum();
                (p, v)
            })
            .unwrap_or((0, 0));
        write_json_response(
            &mut stream,
            200,
            "OK",
            &json!({ "status": "ok", "service": "ling-registry", "version": env!("CARGO_PKG_VERSION"), "packages": pkgs, "versions": vers }),
        );
        return;
    }

    // GET /api/v1/packages?q=<keyword>
    if method == "GET" && path == "/api/v1/packages" {
        let mut q = String::new();
        for kv in query.split('&') {
            if let Some((k, v)) = kv.split_once('=') {
                if k == "q" {
                    q = percent_decode(v).to_lowercase();
                }
            }
        }
        let Ok(st) = store.lock() else {
            write_json_response(&mut stream, 500, "Internal Server Error", &json!({ "error": "锁异常" }));
            return;
        };
        let items: Vec<Value> = st
            .index
            .packages
            .values()
            .filter(|rec| {
                q.is_empty()
                    || rec.name.to_lowercase().contains(&q)
                    || rec.description.to_lowercase().contains(&q)
            })
            .map(|rec| {
                let vers: Vec<&String> = rec.versions.keys().collect();
                json!({
                    "name": rec.name,
                    "latest": rec.latest,
                    "description": rec.description,
                    "versions": vers
                })
            })
            .collect();
        write_json_response(
            &mut stream,
            200,
            "OK",
            &json!({ "total": items.len(), "packages": items }),
        );
        return;
    }

    if let Some(rest) = path.strip_prefix("/api/v1/packages/") {
        let segs: Vec<String> = rest.split('/').map(percent_decode).collect();
        // GET /api/v1/packages/<name>
        if method == "GET" && segs.len() == 1 {
            let name = &segs[0];
            if let Err(e) = validate_segment(name, "包名") {
                write_json_response(&mut stream, 400, "Bad Request", &json!({ "error": e }));
                return;
            }
            let Ok(st) = store.lock() else {
                write_json_response(&mut stream, 500, "Internal Server Error", &json!({ "error": "锁异常" }));
                return;
            };
            if let Some(rec) = st.index.packages.get(name) {
                write_json_response(&mut stream, 200, "OK", &json!(rec));
            } else {
                write_json_response(&mut stream, 404, "Not Found", &json!({ "error": format!("未找到包 '{}'", name) }));
            }
            return;
        }

        // GET /api/v1/packages/<name>/<version>
        if method == "GET" && segs.len() == 2 {
            let name = &segs[0];
            let req_ver = &segs[1];
            if let Err(e) = validate_segment(name, "包名").and_then(|_| validate_segment(req_ver, "版本号")) {
                write_json_response(&mut stream, 400, "Bad Request", &json!({ "error": e }));
                return;
            }
            let include_yanked = query.contains("include_yanked=1");
            let Ok(st) = store.lock() else {
                write_json_response(&mut stream, 500, "Internal Server Error", &json!({ "error": "锁异常" }));
                return;
            };
            let Some(rec) = st.index.packages.get(name) else {
                write_json_response(&mut stream, 404, "Not Found", &json!({ "error": format!("未找到包 '{}'", name) }));
                return;
            };
            let real_ver = if req_ver == "latest" {
                rec.latest.as_str()
            } else {
                req_ver.as_str()
            };
            let Some(meta) = rec.versions.get(real_ver) else {
                write_json_response(
                    &mut stream,
                    404,
                    "Not Found",
                    &json!({ "error": format!("包 '{}' 不存在版本 '{}'", name, real_ver) }),
                );
                return;
            };
            if meta.yanked && !include_yanked {
                write_json_response(
                    &mut stream,
                    410,
                    "Gone",
                    &json!({ "error": format!("包 '{}@{}' 已被撤回 (yanked)", name, real_ver) }),
                );
                return;
            }
            let bpath = st.bundle_path(name, real_ver);
            match fs::read_to_string(&bpath).and_then(|s| {
                serde_json::from_str::<Value>(&s)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            }) {
                Ok(v) => write_json_response(&mut stream, 200, "OK", &v),
                Err(e) => write_json_response(
                    &mut stream,
                    500,
                    "Internal Server Error",
                    &json!({ "error": format!("读取包数据失败: {}", e) }),
                ),
            }
            return;
        }

        // PUT /api/v1/packages/<name>/<version>
        if method == "PUT" && segs.len() == 2 {
            if !check_auth(&headers, &auth_token) {
                write_json_response(&mut stream, 401, "Unauthorized", &json!({ "error": "缺少或无效的发布令牌 (Bearer Token)" }));
                return;
            }
            let name = &segs[0];
            let version = &segs[1];
            if let Err(e) = validate_segment(name, "包名").and_then(|_| validate_segment(version, "版本号")) {
                write_json_response(&mut stream, 400, "Bad Request", &json!({ "error": e }));
                return;
            }
            let Ok(mut bundle) = serde_json::from_slice::<PackageBundle>(&body) else {
                write_json_response(&mut stream, 400, "Bad Request", &json!({ "error": "无效的包发布 JSON 载荷" }));
                return;
            };
            if bundle.files.is_empty() {
                write_json_response(&mut stream, 400, "Bad Request", &json!({ "error": "发布的包至少包含 1 个文件" }));
                return;
            }
            for rel in bundle.files.keys() {
                if let Err(e) = validate_bundle_rel_path(rel) {
                    write_json_response(&mut stream, 400, "Bad Request", &json!({ "error": e }));
                    return;
                }
            }
            let computed = compute_bundle_checksum(&bundle.files);
            if !bundle.checksum.is_empty() && bundle.checksum != computed {
                write_json_response(
                    &mut stream,
                    400,
                    "Bad Request",
                    &json!({ "error": format!("包校验和不匹配: 上传 {} vs 计算 {}", bundle.checksum, computed) }),
                );
                return;
            }
            bundle.name = name.clone();
            bundle.version = version.clone();
            bundle.checksum = computed.clone();

            let Ok(mut st) = store.lock() else {
                write_json_response(&mut stream, 500, "Internal Server Error", &json!({ "error": "锁异常" }));
                return;
            };
            if let Some(rec) = st.index.packages.get(name) {
                if rec.versions.contains_key(version) {
                    write_json_response(
                        &mut stream,
                        409,
                        "Conflict",
                        &json!({ "error": format!("版本 '{}@{}' 已存在，禁止覆盖已发布版本", name, version) }),
                    );
                    return;
                }
            }
            let bpath = st.bundle_path(name, version);
            if let Some(parent) = bpath.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    write_json_response(&mut stream, 500, "Internal Server Error", &json!({ "error": e.to_string() }));
                    return;
                }
            }
            let serialized = serde_json::to_string_pretty(&bundle).unwrap_or_default();
            if let Err(e) = fs::write(&bpath, serialized) {
                write_json_response(&mut stream, 500, "Internal Server Error", &json!({ "error": e.to_string() }));
                return;
            }
            let meta = PackageVersionMeta {
                version: version.clone(),
                checksum: computed.clone(),
                file_count: bundle.files.len(),
                published_at_unix: unix_now(),
                yanked: false,
            };
            let rec = st
                .index
                .packages
                .entry(name.clone())
                .or_insert_with(|| PackageRecord {
                    name: name.clone(),
                    description: bundle.description.clone(),
                    latest: version.clone(),
                    versions: BTreeMap::new(),
                });
            if !bundle.description.is_empty() {
                rec.description = bundle.description.clone();
            }
            rec.latest = version.clone();
            rec.versions.insert(version.clone(), meta);
            if let Err(e) = st.save_index() {
                write_json_response(&mut stream, 500, "Internal Server Error", &json!({ "error": e }));
                return;
            }
            write_json_response(
                &mut stream,
                201,
                "Created",
                &json!({
                    "ok": true,
                    "name": name,
                    "version": version,
                    "checksum": computed,
                    "files": bundle.files.len()
                }),
            );
            return;
        }

        // POST /api/v1/packages/<name>/<version>/yank
        if method == "POST" && segs.len() == 3 && segs[2] == "yank" {
            if !check_auth(&headers, &auth_token) {
                write_json_response(&mut stream, 401, "Unauthorized", &json!({ "error": "缺少或无效的管理令牌" }));
                return;
            }
            let name = &segs[0];
            let version = &segs[1];
            let Ok(mut st) = store.lock() else {
                write_json_response(&mut stream, 500, "Internal Server Error", &json!({ "error": "锁异常" }));
                return;
            };
            let Some(rec) = st.index.packages.get_mut(name) else {
                write_json_response(&mut stream, 404, "Not Found", &json!({ "error": format!("未找到包 '{}'", name) }));
                return;
            };
            let Some(meta) = rec.versions.get_mut(version) else {
                write_json_response(&mut stream, 404, "Not Found", &json!({ "error": format!("未找到版本 '{}@{}'", name, version) }));
                return;
            };
            let unyank = query.contains("undo=1");
            meta.yanked = !unyank;
            let _ = st.save_index();
            write_json_response(
                &mut stream,
                200,
                "OK",
                &json!({ "ok": true, "name": name, "version": version, "yanked": !unyank }),
            );
            return;
        }
    }

    write_json_response(&mut stream, 404, "Not Found", &json!({ "error": format!("未知接口: {} {}", method, path) }));
}

/// 启动 HTTP/1.1 包注册中心服务端（供 `ling registry serve` 与端到端测试调用）
pub fn run_registry_server(cfg: RegistryServerConfig) -> Result<(), String> {
    let store = Arc::new(Mutex::new(RegistryStore::open(cfg.data_dir.clone())?));
    let auth = Arc::new(cfg.auth_token.clone());
    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener =
        TcpListener::bind(&addr).map_err(|e| format!("监听注册中心地址 '{}' 失败: {}", addr, e))?;
    let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(cfg.port);
    println!(
        "灵语包注册中心已启动: http://{}:{} (数据目录: {}, 鉴权: {})",
        cfg.host,
        actual_port,
        cfg.data_dir.display(),
        if cfg.auth_token.is_some() { "Bearer Token" } else { "开放模式" }
    );
    for stream in listener.incoming() {
        if let Ok(st) = stream {
            let s = Arc::clone(&store);
            let a = Arc::clone(&auth);
            thread::spawn(move || handle_client(st, s, a));
        }
    }
    Ok(())
}

// ============================================================
// 纯 Rust HTTP/1.1 注册中心客户端（零外部依赖，支持发包/搜索/下载）
// ============================================================

fn parse_http_url(base_url: &str) -> Result<(String, u16, String), String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| format!("目前仅支持 http:// 注册中心地址，收到: '{}'", base_url))?;
    let (host_port, base_path) = match rest.split_once('/') {
        Some((hp, p)) => (hp, format!("/{}", p.trim_end_matches('/'))),
        None => (rest, String::new()),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>()
                .map_err(|_| format!("无效端口号: '{}'", p))?,
        ),
        None => (host_port.to_string(), 80),
    };
    Ok((host, port, base_path))
}

fn http_request_json(
    base_url: &str,
    method: &str,
    path_and_query: &str,
    token: Option<&str>,
    body: Option<&[u8]>,
) -> Result<(u16, Value), String> {
    let (host, port, base_path) = parse_http_url(base_url)?;
    let addr = format!("{}:{}", host, port);
    let mut stream = TcpStream::connect(&addr)
        .map_err(|e| format!("连接包注册中心 '{}' 失败: {}", addr, e))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

    let payload = body.unwrap_or(&[]);
    let full_path = format!("{}{}", base_path, path_and_query);
    let mut req = format!(
        "{} {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n",
        method, full_path, host, port
    );
    if let Some(tok) = token {
        if !tok.is_empty() {
            req.push_str(&format!("Authorization: Bearer {}\r\n", tok));
        }
    }
    if !payload.is_empty() {
        req.push_str("Content-Type: application/json; charset=utf-8\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("发送请求头失败: {}", e))?;
    if !payload.is_empty() {
        stream
            .write_all(payload)
            .map_err(|e| format!("发送请求体失败: {}", e))?;
    }
    let _ = stream.flush();

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("读取注册中心响应失败: {}", e))?;
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err("注册中心返回无效 HTTP 报文".to_string());
    };
    let head_str = String::from_utf8_lossy(&raw[..split]);
    let status: u16 = head_str
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);
    let body_bytes = &raw[split + 4..];
    let json_val: Value = serde_json::from_slice(body_bytes).unwrap_or_else(|_| {
        json!({ "raw": String::from_utf8_lossy(body_bytes).to_string() })
    });
    Ok((status, json_val))
}

fn collect_publishable_files(root: &Path, cur: &Path, out: &mut BTreeMap<String, String>) -> Result<(), String> {
    let entries = fs::read_dir(cur)
        .map_err(|e| format!("读取包目录 '{}' 失败: {}", cur.display(), e))?;
    for ent in entries.flatten() {
        let p = ent.path();
        let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if matches!(
            fname,
            ".git" | ".ling_packages" | ".ling_cache" | ".ling_registry" | "target" | "node_modules" | "dist"
        ) {
            continue;
        }
        if p.is_dir() {
            collect_publishable_files(root, &p, out)?;
        } else if p.is_file() {
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
            if ext == "ling" || fname == "ling.toml" || fname.eq_ignore_ascii_case("README.md") {
                let rel = p
                    .strip_prefix(root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .replace('\\', "/");
                let text = fs::read_to_string(&p)
                    .map_err(|e| format!("读取包文件 '{}' 失败: {}", p.display(), e))?;
                out.insert(rel, text);
            }
        }
    }
    Ok(())
}

pub fn default_registry_url() -> String {
    std::env::var("LING_REGISTRY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_REGISTRY_URL.to_string())
}

/// 打包当前目录并通过 HTTP PUT 发布至灵语包注册中心
pub fn cmd_publish(
    pkg_dir: &Path,
    registry_url: &str,
    token: Option<&str>,
    description: Option<&str>,
) -> Result<Value, String> {
    let manifest_path = pkg_dir.join("ling.toml");
    let manifest = LingManifest::load_from_path(&manifest_path)
        .ok_or_else(|| format!("未在 '{}' 找到 ling.toml，请先运行 ling init", pkg_dir.display()))?;
    validate_segment(&manifest.name, "包名")?;
    validate_segment(&manifest.version, "版本号")?;

    let mut files = BTreeMap::new();
    collect_publishable_files(pkg_dir, pkg_dir, &mut files)?;
    if files.is_empty() {
        return Err("包目录中未找到可发布的 .ling 文件".to_string());
    }
    let checksum = compute_bundle_checksum(&files);
    let bundle = PackageBundle {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        description: description.unwrap_or("").to_string(),
        checksum: checksum.clone(),
        files,
    };
    let payload = serde_json::to_vec(&bundle).map_err(|e| format!("序列化发布包失败: {}", e))?;
    let path = format!(
        "/api/v1/packages/{}/{}",
        percent_encode(&manifest.name),
        percent_encode(&manifest.version)
    );
    let (status, resp) = http_request_json(registry_url, "PUT", &path, token, Some(&payload))?;
    if status != 201 && status != 200 {
        let msg = resp["error"].as_str().unwrap_or("未知错误");
        return Err(format!("发布失败 (HTTP {}): {}", status, msg));
    }
    println!(
        "已发布 {}@{} 至 {} [{} 个文件, 校验 {}]",
        manifest.name,
        manifest.version,
        registry_url,
        bundle.files.len(),
        checksum
    );
    Ok(resp)
}

/// 在包注册中心搜索包
pub fn cmd_search(registry_url: &str, keyword: &str) -> Result<Value, String> {
    let path = if keyword.trim().is_empty() {
        "/api/v1/packages".to_string()
    } else {
        format!("/api/v1/packages?q={}", percent_encode(keyword.trim()))
    };
    let (status, resp) = http_request_json(registry_url, "GET", &path, None, None)?;
    if status != 200 {
        let msg = resp["error"].as_str().unwrap_or("未知错误");
        return Err(format!("搜索注册中心失败 (HTTP {}): {}", status, msg));
    }
    let arr = resp["packages"].as_array().cloned().unwrap_or_default();
    if arr.is_empty() {
        println!("注册中心 '{}' 中未找到匹配 '{}' 的包。", registry_url, keyword);
    } else {
        println!("注册中心 '{}' 共匹配 {} 个包:", registry_url, arr.len());
        for p in &arr {
            let name = p["name"].as_str().unwrap_or("");
            let latest = p["latest"].as_str().unwrap_or("");
            let desc = p["description"].as_str().unwrap_or("");
            println!("  - {}@{}  {}", name, latest, desc);
        }
    }
    Ok(resp)
}

/// 从包注册中心下载指定包并校验完整性后解包至目标目录
pub fn download_registry_package(
    registry_url: &str,
    name: &str,
    version: &str,
    dest_dir: &Path,
) -> Result<(String, String), String> {
    validate_segment(name, "包名")?;
    validate_segment(version, "版本号")?;
    let path = format!(
        "/api/v1/packages/{}/{}",
        percent_encode(name),
        percent_encode(version)
    );
    let (status, resp) = http_request_json(registry_url, "GET", &path, None, None)?;
    if status != 200 {
        let msg = resp["error"].as_str().unwrap_or("未知错误");
        return Err(format!(
            "从注册中心下载 '{}@{}' 失败 (HTTP {}): {}",
            name, version, status, msg
        ));
    }
    let bundle: PackageBundle = serde_json::from_value(resp)
        .map_err(|e| format!("解析下载包内容失败: {}", e))?;
    let expected = compute_bundle_checksum(&bundle.files);
    if !bundle.checksum.is_empty() && bundle.checksum != expected {
        return Err(format!(
            "包 '{}@{}' 校验和不一致（可能已被篡改）: 声明 {} vs 实际 {}",
            name, bundle.version, bundle.checksum, expected
        ));
    }
    for (rel, content) in &bundle.files {
        let safe_rel = validate_bundle_rel_path(rel)?;
        let out_path = dest_dir.join(safe_rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建包内目录 '{}' 失败: {}", parent.display(), e))?;
        }
        fs::write(&out_path, content)
            .map_err(|e| format!("写入包文件 '{}' 失败: {}", out_path.display(), e))?;
    }
    Ok((bundle.version, expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_registry_publish_search_download_auth_and_yank_e2e() {
        let tmp = std::env::temp_dir().join("ling_registry_e2e_test");
        let _ = fs::remove_dir_all(&tmp);
        let reg_dir = tmp.join("registry_data");
        let pkg_src = tmp.join("my_math_pkg");
        let consumer_dir = tmp.join("consumer_app");
        fs::create_dir_all(&pkg_src).unwrap();
        fs::create_dir_all(&consumer_dir).unwrap();

        fs::write(
            pkg_src.join("ling.toml"),
            "[package]\nname = \"高数工具\"\nversion = \"1.2.0\"\nentry = \"lib.ling\"\n",
        )
        .unwrap();
        fs::write(
            pkg_src.join("lib.ling"),
            "函数 立方（值：整数）-》 整数 ｛ 返回 值 × 值 × 值 ｝\n",
        )
        .unwrap();

        // 启动本地测试注册中心（绑定随机端口 0 + Bearer 鉴权）
        let store = Arc::new(Mutex::new(RegistryStore::open(reg_dir).unwrap()));
        let auth = Arc::new(Some("secret-pub-token".to_string()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let reg_url = format!("http://127.0.0.1:{}", port);

        thread::spawn(move || {
            for stream in listener.incoming().take(12) {
                if let Ok(st) = stream {
                    handle_client(st, Arc::clone(&store), Arc::clone(&auth));
                }
            }
        });

        // 1. 无令牌发布应被 401 拦截
        let unauth = cmd_publish(&pkg_src, &reg_url, None, Some("纯灵语数学扩展"));
        assert!(unauth.is_err(), "无令牌发布必须拒绝");
        assert!(unauth.unwrap_err().contains("401"));

        // 2. 携带正确令牌发布成功
        let pub_ok = cmd_publish(&pkg_src, &reg_url, Some("secret-pub-token"), Some("纯灵语数学扩展"))
            .expect("publish ok");
        assert_eq!(pub_ok["ok"], json!(true));
        assert_eq!(pub_ok["version"], json!("1.2.0"));

        // 3. 重复发布相同版本应返回 409 Conflict
        let dup = cmd_publish(&pkg_src, &reg_url, Some("secret-pub-token"), None);
        assert!(dup.is_err() && dup.unwrap_err().contains("409"));

        // 4. 搜索包成功
        let found = cmd_search(&reg_url, "高数").expect("search");
        assert_eq!(found["total"], json!(1));
        assert_eq!(found["packages"][0]["latest"], json!("1.2.0"));

        // 5. 下载最新包并校验内容完整
        let extract_dir = consumer_dir.join(".ling_packages").join("高数工具");
        fs::create_dir_all(&extract_dir).unwrap();
        let (ver, csum) =
            download_registry_package(&reg_url, "高数工具", "latest", &extract_dir).expect("download");
        assert_eq!(ver, "1.2.0");
        assert!(csum.starts_with("fnv1a128:"));
        let lib_txt = fs::read_to_string(extract_dir.join("lib.ling")).unwrap();
        assert!(lib_txt.contains("函数 立方"));

        // 6. Yank 撤回后下载返回 410 Gone
        let yank_path = format!("/api/v1/packages/{}/1.2.0/yank", percent_encode("高数工具"));
        let (ys, _) = http_request_json(&reg_url, "POST", &yank_path, Some("secret-pub-token"), None).unwrap();
        assert_eq!(ys, 200);
        let after_yank = download_registry_package(&reg_url, "高数工具", "1.2.0", &extract_dir);
        assert!(after_yank.is_err() && after_yank.unwrap_err().contains("410"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
