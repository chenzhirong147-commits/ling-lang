use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const CACHE_SCHEMA_VERSION: &str = "v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntryMeta {
    pub schema: String,
    pub compiler_version: String,
    pub fingerprint: String,
    pub entry_file: String,
    pub backend: String,
    pub entry_fn: String,
    pub output_ext: String,
    pub size_bytes: usize,
    pub dep_count: usize,
    pub deps: Vec<String>,
    pub created_at_unix: u64,
}

#[derive(Debug, Clone)]
pub struct CacheLookup {
    pub fingerprint: String,
    pub dep_count: usize,
    pub artifact_path: PathBuf,
    pub meta_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct CacheStats {
    pub cache_dir: PathBuf,
    pub entry_count: usize,
    pub total_bytes: u64,
    pub by_backend: BTreeMap<String, usize>,
}

/// 128-bit FNV-1a 内容摘要（与 pkg.rs 保持一致的零外部依赖强确定性哈希）
struct Fnv128 {
    h1: u64,
    h2: u64,
}

impl Fnv128 {
    fn new() -> Self {
        Self {
            h1: 0xcbf29ce484222325,
            h2: 0x84222325cbf29ce4,
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.h1 ^= b as u64;
            self.h1 = self.h1.wrapping_mul(0x100000001b3);
            self.h2 ^= (b as u64).wrapping_mul(31);
            self.h2 = self.h2.wrapping_mul(0x100000001b3);
        }
    }

    fn update_str(&mut self, s: &str) {
        self.update(&(s.len() as u64).to_le_bytes());
        self.update(s.as_bytes());
    }

    fn finish_hex(&self) -> String {
        format!("{:016x}{:016x}", self.h1, self.h2)
    }
}

/// 定位缓存根目录（优先取项目根或当前工作目录下的 `.ling_cache/v1`）
pub fn resolve_cache_dir(entry_file: &Path) -> PathBuf {
    if let Ok(custom) = std::env::var("LING_CACHE_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join(CACHE_SCHEMA_VERSION);
        }
    }
    let start_dir = entry_file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    // 向上查找 ling.toml 作为项目根
    let mut cur = fs::canonicalize(&start_dir).unwrap_or(start_dir);
    for _ in 0..5 {
        if cur.join("ling.toml").exists() || cur.join("Cargo.toml").exists() {
            return cur.join(".ling_cache").join(CACHE_SCHEMA_VERSION);
        }
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent.to_path_buf();
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".ling_cache")
        .join(CACHE_SCHEMA_VERSION)
}

/// 从源码中提取所有 `引入 “...”` / `引入 "..."` 路径（忽略注释行）
fn extract_import_paths(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('＃') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("引入") {
            let rest = rest.trim_start();
            let quoted = if let Some(after) = rest.strip_prefix('“') {
                after.split('”').next()
            } else if let Some(after) = rest.strip_prefix('"') {
                after.split('"').next()
            } else {
                None
            };
            if let Some(p) = quoted {
                let cleaned = p.trim();
                if !cleaned.is_empty() {
                    out.push(cleaned.to_string());
                }
            }
        }
    }
    out
}

/// 参照 ling-parser 的模块搜索顺序定位单个引入目标
fn resolve_import_file(current_file: &Path, import_path: &str) -> Option<PathBuf> {
    let base_dir = current_file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(std_name) = import_path
        .strip_prefix("标准/")
        .or_else(|| import_path.strip_prefix("std/"))
    {
        let fname = if std_name.ends_with(".ling") {
            std_name.to_string()
        } else {
            format!("{}.ling", std_name)
        };
        candidates.push(PathBuf::from("stdlib").join(&fname));
        candidates.push(base_dir.join("stdlib").join(&fname));
        if let Some(parent) = base_dir.parent() {
            candidates.push(parent.join("stdlib").join(&fname));
        }
    } else {
        let direct = if import_path.ends_with(".ling") {
            import_path.to_string()
        } else {
            format!("{}.ling", import_path)
        };
        candidates.push(base_dir.join(&direct));
        candidates.push(PathBuf::from(&direct));
        // 项目级 .ling_packages/<包名>/{lib.ling, main.ling, <包名>.ling}
        for root in [base_dir, Path::new(".")] {
            let pkg_dir = root.join(".ling_packages").join(import_path);
            candidates.push(pkg_dir.join("lib.ling"));
            candidates.push(pkg_dir.join("main.ling"));
            candidates.push(pkg_dir.join(format!("{}.ling", import_path)));
            candidates.push(root.join(".ling_packages").join(&direct));
        }
    }

    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    None
}

/// 递归收集入口文件及其全部传递依赖文件（规范化路径去重并按字典序稳定排序）
pub fn collect_transitive_deps(entry_file: &Path) -> Result<Vec<PathBuf>, String> {
    if !entry_file.is_file() {
        return Err(format!("入口文件不存在: {}", entry_file.display()));
    }
    let mut visited: BTreeSet<PathBuf> = BTreeSet::new();
    let mut stack: Vec<PathBuf> = vec![fs::canonicalize(entry_file).unwrap_or_else(|_| entry_file.to_path_buf())];

    while let Some(cur) = stack.pop() {
        if !visited.insert(cur.clone()) {
            continue;
        }
        if let Ok(src) = fs::read_to_string(&cur) {
            for imp in extract_import_paths(&src) {
                if let Some(resolved) = resolve_import_file(&cur, &imp) {
                    let canon = fs::canonicalize(&resolved).unwrap_or(resolved);
                    if !visited.contains(&canon) {
                        stack.push(canon);
                    }
                }
            }
        }
    }
    Ok(visited.into_iter().collect())
}

/// 计算包含编译器版本、后端、入口函数、锁文件与全部传递模块源码的增量构建指纹
pub fn prepare_build_cache(
    entry_file: &Path,
    backend: &str,
    entry_fn: &str,
    extra_key: &str,
) -> Result<CacheLookup, String> {
    let deps = collect_transitive_deps(entry_file)?;
    let mut hasher = Fnv128::new();
    hasher.update_str(CACHE_SCHEMA_VERSION);
    hasher.update_str(env!("CARGO_PKG_VERSION"));
    hasher.update_str(&backend.to_lowercase());
    hasher.update_str(entry_fn);
    hasher.update_str(extra_key);

    // 纳入同目录/项目根 ling.lock 校验（依赖变动自动失效）
    let cache_dir = resolve_cache_dir(entry_file);
    if let Some(proj_root) = cache_dir.parent().and_then(|p| p.parent()) {
        let lock_path = proj_root.join("ling.lock");
        if let Ok(lock_bytes) = fs::read(&lock_path) {
            hasher.update_str("ling.lock");
            hasher.update(&lock_bytes);
        }
    }

    for dep in &deps {
        let norm = dep.to_string_lossy().replace('\\', "/");
        hasher.update_str(&norm);
        let bytes = fs::read(dep)
            .map_err(|e| format!("读取依赖文件 '{}' 失败: {}", dep.display(), e))?;
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }

    let fp = hasher.finish_hex();
    let artifact_path = cache_dir.join(format!("{}.bin", fp));
    let meta_path = cache_dir.join(format!("{}.json", fp));
    Ok(CacheLookup {
        fingerprint: fp,
        dep_count: deps.len(),
        artifact_path,
        meta_path,
    })
}

/// 命中缓存时直接将缓存产物复制到目标输出路径
pub fn try_restore_cached_artifact(lookup: &CacheLookup, output_path: &Path) -> Option<CacheEntryMeta> {
    if !lookup.artifact_path.is_file() || !lookup.meta_path.is_file() {
        return None;
    }
    let meta_raw = fs::read_to_string(&lookup.meta_path).ok()?;
    let meta: CacheEntryMeta = serde_json::from_str(&meta_raw).ok()?;
    if meta.fingerprint != lookup.fingerprint || meta.compiler_version != env!("CARGO_PKG_VERSION") {
        return None;
    }
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    fs::copy(&lookup.artifact_path, output_path).ok()?;
    Some(meta)
}

/// 编译成功后原子写入缓存产物与元数据
pub fn store_cached_artifact(
    lookup: &CacheLookup,
    entry_file: &Path,
    backend: &str,
    entry_fn: &str,
    output_path: &Path,
) -> Result<(), String> {
    if !output_path.is_file() {
        return Ok(());
    }
    if let Some(parent) = lookup.artifact_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建增量缓存目录 '{}' 失败: {}", parent.display(), e))?;
    }
    let tmp_bin = lookup.artifact_path.with_extension("bin.tmp");
    fs::copy(output_path, &tmp_bin)
        .map_err(|e| format!("写入缓存暂存文件失败: {}", e))?;
    let _ = fs::remove_file(&lookup.artifact_path);
    fs::rename(&tmp_bin, &lookup.artifact_path)
        .map_err(|e| format!("提交缓存产物失败: {}", e))?;

    let size_bytes = fs::metadata(&lookup.artifact_path)
        .map(|m| m.len() as usize)
        .unwrap_or(0);
    let deps: Vec<String> = collect_transitive_deps(entry_file)
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let meta = CacheEntryMeta {
        schema: CACHE_SCHEMA_VERSION.to_string(),
        compiler_version: env!("CARGO_PKG_VERSION").to_string(),
        fingerprint: lookup.fingerprint.clone(),
        entry_file: entry_file.to_string_lossy().replace('\\', "/"),
        backend: backend.to_string(),
        entry_fn: entry_fn.to_string(),
        output_ext: output_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string(),
        size_bytes,
        dep_count: deps.len(),
        deps,
        created_at_unix: now,
    };
    let json = serde_json::to_string_pretty(&meta)
        .map_err(|e| format!("序列化缓存元数据失败: {}", e))?;
    fs::write(&lookup.meta_path, json)
        .map_err(|e| format!("写入缓存元数据失败: {}", e))
}

pub fn inspect_cache(cwd: &Path) -> CacheStats {
    let cache_dir = resolve_cache_dir(&cwd.join("main.ling"));
    let mut entry_count = 0usize;
    let mut total_bytes = 0u64;
    let mut by_backend: BTreeMap<String, usize> = BTreeMap::new();
    if let Ok(rd) = fs::read_dir(&cache_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension().and_then(|s| s.to_str()) == Some("json") {
                if let Ok(raw) = fs::read_to_string(&p) {
                    if let Ok(meta) = serde_json::from_str::<CacheEntryMeta>(&raw) {
                        entry_count += 1;
                        *by_backend.entry(meta.backend).or_insert(0) += 1;
                    }
                }
            }
            if let Ok(md) = ent.metadata() {
                if md.is_file() {
                    total_bytes += md.len();
                }
            }
        }
    }
    CacheStats {
        cache_dir,
        entry_count,
        total_bytes,
        by_backend,
    }
}

pub fn clean_cache(cwd: &Path) -> Result<(usize, u64), String> {
    let stats = inspect_cache(cwd);
    if stats.cache_dir.exists() {
        fs::remove_dir_all(&stats.cache_dir)
            .map_err(|e| format!("清理缓存目录 '{}' 失败: {}", stats.cache_dir.display(), e))?;
    }
    Ok((stats.entry_count, stats.total_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_incremental_cache_transitive_invalidation_and_restore() {
        let root = std::env::temp_dir().join("ling_inc_cache_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("ling.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let dep_path = root.join("工具箱.ling");
        let main_path = root.join("主程序.ling");
        fs::write(&dep_path, "函数 加一（甲：整数）-》 整数 ｛ 返回 甲 ＋ 1 ｝\n").unwrap();
        fs::write(
            &main_path,
            "引入 “工具箱”\n流程 主（）-》 整数 ｛ 返回 加一（41） ｝\n",
        )
        .unwrap();

        let lookup1 = prepare_build_cache(&main_path, "wasm", "主", "").expect("lookup1");
        assert_eq!(lookup1.dep_count, 2, "应自动追踪入口 + 引入模块共 2 个文件");

        // 首次写入产物并验证缓存命中还原
        let out_wasm = root.join("out.wasm");
        fs::write(&out_wasm, b"\x00asm\x01\x00\x00\x00").unwrap();
        store_cached_artifact(&lookup1, &main_path, "wasm", "主", &out_wasm).expect("store");

        let restored = root.join("restored.wasm");
        let hit = try_restore_cached_artifact(&lookup1, &restored).expect("cache hit");
        assert_eq!(hit.dep_count, 2);
        assert_eq!(fs::read(&restored).unwrap(), b"\x00asm\x01\x00\x00\x00");

        // 修改传递依赖文件后指纹必须变化并触发未命中
        fs::write(&dep_path, "函数 加一（甲：整数）-》 整数 ｛ 返回 甲 ＋ 2 ｝\n").unwrap();
        let lookup2 = prepare_build_cache(&main_path, "wasm", "主", "").expect("lookup2");
        assert_ne!(lookup1.fingerprint, lookup2.fingerprint);
        assert!(try_restore_cached_artifact(&lookup2, &restored).is_none());

        // 统计与清理验证
        let st = inspect_cache(&root);
        assert_eq!(st.entry_count, 1);
        assert_eq!(st.by_backend.get("wasm"), Some(&1));
        let (removed, _) = clean_cache(&root).expect("clean");
        assert_eq!(removed, 1);

        let _ = fs::remove_dir_all(&root);
    }
}
