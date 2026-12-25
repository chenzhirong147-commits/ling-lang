use crate::{LingVal, RuntimeConfig};
use ling_mir::MirModule;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{OnceLock, RwLock};

const LOCAL_EMBED_DIM: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KbEntry {
    id: usize,
    content: String,
    tag: String,
    embedding: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KnowledgeBase {
    name: String,
    #[serde(default)]
    persist_path: Option<String>,
    entries: Vec<KbEntry>,
}

fn kb_registry() -> &'static RwLock<HashMap<String, KnowledgeBase>> {
    static STORE: OnceLock<RwLock<HashMap<String, KnowledgeBase>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// 生成文本的向量表示：
/// 1) 非 mock 模式下，若显式传入地址/模型或配置了 LING_EMBEDDING_URL / LING_EMBEDDING_KEY，调用 OpenAI 兼容 `/embeddings` 接口；
/// 2) 否则（离线 / mock / 未单独配置嵌入服务）自动降级为确定性 128 维中文字符+二元组 L2 归一化特征向量。
pub fn embed_text(
    text: &str,
    model_opt: Option<&str>,
    url_opt: Option<&str>,
    key_env_opt: Option<&str>,
    module: &MirModule,
    config: &RuntimeConfig,
) -> Vec<f64> {
    if !config.mock_mode {
        if let Some((endpoint, model_name, api_key)) =
            resolve_embedding_config(model_opt, url_opt, key_env_opt, module)
        {
            match call_remote_embedding(&endpoint, &model_name, &api_key, text) {
                Ok(vec) if !vec.is_empty() => {
                    if config.trace {
                        eprintln!(
                            "[Trace][嵌入] 远程模型={} | 维度={} | 文本=\"{}\"",
                            model_name,
                            vec.len(),
                            text.chars().take(24).collect::<String>()
                        );
                    }
                    return vec;
                }
                Err(e) => {
                    if config.trace {
                        eprintln!(
                            "[Trace][嵌入] 远程嵌入调用失败（{}），已自动降级为本地中文特征向量",
                            e
                        );
                    }
                }
                _ => {}
            }
        }
    }
    local_chinese_embedding(text)
}

fn resolve_embedding_config(
    model_opt: Option<&str>,
    url_opt: Option<&str>,
    key_env_opt: Option<&str>,
    module: &MirModule,
) -> Option<(String, String, String)> {
    let explicit = model_opt.is_some() || url_opt.is_some() || key_env_opt.is_some();
    let env_url = std::env::var("LING_EMBEDDING_URL").ok().filter(|s| !s.is_empty());
    let env_model = std::env::var("LING_EMBEDDING_MODEL")
        .ok()
        .filter(|s| !s.is_empty());
    let env_key = std::env::var("LING_EMBEDDING_KEY")
        .ok()
        .filter(|s| !s.is_empty());

    // 仅当显式指定参数或配置了专门的 LING_EMBEDDING_* 环境变量时走远程接口，
    // 避免 DeepSeek 等纯聊天端点不支持 /embeddings 导致无谓超时。
    if !explicit && env_url.is_none() && env_model.is_none() && env_key.is_none() {
        return None;
    }

    let first_model = module.models.values().next();
    let base_url = url_opt
        .map(|s| s.to_string())
        .or(env_url)
        .or_else(|| first_model.map(|m| m.base_url.clone()))
        .unwrap_or_else(|| "https://api.openai.com/v1".into());
    let endpoint = if base_url.ends_with("/embeddings") {
        base_url
    } else {
        format!("{}/embeddings", base_url.trim_end_matches('/'))
    };

    let model_name = model_opt
        .map(|s| s.to_string())
        .or(env_model)
        .unwrap_or_else(|| "text-embedding-3-small".into());

    let api_key = key_env_opt
        .and_then(|k| std::env::var(k).ok())
        .or(env_key)
        .or_else(|| {
            first_model.and_then(|m| {
                m.api_key_env
                    .as_ref()
                    .and_then(|k| std::env::var(k).ok())
                    .or_else(|| m.api_key_literal.clone())
            })
        })
        .or_else(|| std::env::var("OPENAI_API_KEY").ok())
        .unwrap_or_default();

    if api_key.is_empty() && !endpoint.starts_with("http://127.0.0.1") && !endpoint.starts_with("http://localhost") {
        return None;
    }

    Some((endpoint, model_name, api_key))
}

fn call_remote_embedding(
    endpoint: &str,
    model_name: &str,
    api_key: &str,
    text: &str,
) -> Result<Vec<f64>, String> {
    let body = json!({
        "model": model_name,
        "input": text
    })
    .to_string();

    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "--max-time",
        "20",
        "-X",
        "POST",
        endpoint,
        "-H",
        "Content-Type: application/json",
    ]);
    if !api_key.is_empty() {
        cmd.args(["-H", &format!("Authorization: Bearer {}", api_key)]);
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
            .write_all(body.as_bytes())
            .map_err(|e| format!("写入请求体失败: {}", e))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("等待 curl 响应失败: {}", e))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let parsed: Value =
        serde_json::from_str(&raw).map_err(|e| format!("解析嵌入响应 JSON 失败: {}", e))?;
    if let Some(err) = parsed.get("error") {
        return Err(format!("嵌入接口返回错误: {}", err));
    }
    let arr = parsed["data"][0]["embedding"]
        .as_array()
        .ok_or_else(|| "嵌入响应缺少 data[0].embedding".to_string())?;
    let mut vec = Vec::with_capacity(arr.len());
    for v in arr {
        vec.push(v.as_f64().unwrap_or(0.0));
    }
    Ok(vec)
}

/// 本地中文友好的确定性特征向量（字符 unigram + bigram + 英文词元，FNV-1a 双重签名哈希 + L2 归一化）
pub fn local_chinese_embedding(text: &str) -> Vec<f64> {
    let mut vec = vec![0.0f64; LOCAL_EMBED_DIM];
    let tokens = extract_zh_tokens(text);
    for (tok, weight) in tokens {
        let h1 = fnv1a_hash(tok.as_bytes());
        let h2 = fnv1a_hash(&h1.to_le_bytes());
        let bucket = (h1 as usize) % LOCAL_EMBED_DIM;
        let sign = if (h2 & 1) == 0 { 1.0 } else { -1.0 };
        vec[bucket] += sign * weight;
    }
    l2_normalize(&mut vec);
    vec
}

fn extract_zh_tokens(text: &str) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    let chars: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace() && !is_zh_or_ascii_punct(*c))
        .map(|c| c.to_ascii_lowercase())
        .collect();

    // 中文单字 + 二元组（bigram 权重更高，能强烈区分短语语义）
    let mut ascii_word = String::new();
    for (i, &ch) in chars.iter().enumerate() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            ascii_word.push(ch);
        } else {
            if !ascii_word.is_empty() {
                out.push((std::mem::take(&mut ascii_word), 2.0));
            }
            out.push((ch.to_string(), 1.0));
            if i + 1 < chars.len() && !chars[i + 1].is_ascii_alphanumeric() {
                let mut bi = String::with_capacity(8);
                bi.push(ch);
                bi.push(chars[i + 1]);
                out.push((bi, 2.2));
            }
        }
    }
    if !ascii_word.is_empty() {
        out.push((ascii_word, 2.0));
    }
    out
}

fn is_zh_or_ascii_punct(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '，' | '。'
                | '！'
                | '？'
                | '；'
                | '：'
                | '、'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '（'
                | '）'
                | '【'
                | '】'
                | '《'
                | '》'
                | '—'
                | '…'
                | '·'
                | '「'
                | '」'
                | '『'
                | '』'
        )
}

fn fnv1a_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn l2_normalize(v: &mut [f64]) {
    let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm > 1e-12 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

/// 计算两个向量的余弦相似度
pub fn cosine_similarity(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let mut dot = 0.0;
    let mut na = 0.0;
    let mut nb = 0.0;
    for i in 0..n {
        dot += a[i] * b[i];
        na += a[i] * a[i];
        nb += b[i] * b[i];
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom <= 1e-12 {
        0.0
    } else {
        dot / denom
    }
}

/// 中文标点与换行感知滑动窗口分块
pub fn chunk_text(text: &str, chunk_size: usize, overlap: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let max_len = chunk_size.max(1);
    let ov = overlap.min(max_len.saturating_sub(1));
    if chars.len() <= max_len {
        return vec![trimmed.to_string()];
    }

    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let hard_end = (start + max_len).min(chars.len());
        let mut end = hard_end;
        // 若未到结尾，尽量回退到自然断句符（换行 / 句号 / 感叹号 / 问号 / 分号）
        if hard_end < chars.len() {
            let search_floor = start + (max_len / 2);
            for pos in (search_floor..hard_end).rev() {
                if matches!(chars[pos], '\n' | '。' | '！' | '？' | '；' | '.' | '!' | '?') {
                    end = pos + 1;
                    break;
                }
            }
        }
        let seg: String = chars[start..end].iter().collect();
        let seg_trim = seg.trim();
        if !seg_trim.is_empty() {
            chunks.push(seg_trim.to_string());
        }
        if end >= chars.len() {
            break;
        }
        let next_start = end.saturating_sub(ov);
        start = if next_start <= start { end } else { next_start };
    }
    chunks
}

/// 创建或加载本地轻量知识库
pub fn kb_create(name: &str, persist_path: Option<&str>) -> Result<String, String> {
    let kb_name = if name.trim().is_empty() {
        "默认知识库".to_string()
    } else {
        name.trim().to_string()
    };

    let mut kb = if let Some(path) = persist_path {
        if !path.is_empty() && Path::new(path).exists() {
            let raw = std::fs::read_to_string(path)
                .map_err(|e| format!("读取知识库文件 '{}' 失败: {}", path, e))?;
            let mut loaded: KnowledgeBase = serde_json::from_str(&raw)
                .map_err(|e| format!("解析知识库文件 '{}' 失败: {}", path, e))?;
            loaded.name = kb_name.clone();
            loaded.persist_path = Some(path.to_string());
            loaded
        } else {
            KnowledgeBase {
                name: kb_name.clone(),
                persist_path: if path.is_empty() {
                    None
                } else {
                    Some(path.to_string())
                },
                entries: Vec::new(),
            }
        }
    } else {
        KnowledgeBase {
            name: kb_name.clone(),
            persist_path: None,
            entries: Vec::new(),
        }
    };

    if let Some(p) = &kb.persist_path {
        save_kb_to_disk(&kb, p)?;
    }

    let mut map = kb_registry()
        .write()
        .map_err(|_| "知识库锁异常".to_string())?;
    // 如果内存中已有且未指定新文件，则保留已有数据
    if persist_path.is_none() && map.contains_key(&kb_name) {
        return Ok(kb_name);
    }
    kb.name = kb_name.clone();
    map.insert(kb_name.clone(), kb);
    Ok(kb_name)
}

/// 向知识库写入单条或批量文本片段，自动向量化并同步落盘
pub fn kb_add(
    name: &str,
    content: &LingVal,
    tag_opt: Option<&str>,
    module: &MirModule,
    config: &RuntimeConfig,
) -> Result<usize, String> {
    let kb_name = if name.trim().is_empty() {
        "默认知识库".to_string()
    } else {
        name.trim().to_string()
    };
    let tag = tag_opt.unwrap_or("默认").to_string();

    let texts: Vec<String> = match content {
        LingVal::List(items) => items
            .iter()
            .map(|v| v.to_display_string())
            .filter(|s| !s.trim().is_empty())
            .collect(),
        other => {
            let s = other.to_display_string();
            if s.trim().is_empty() {
                Vec::new()
            } else {
                vec![s]
            }
        }
    };

    // 先在锁外计算向量，避免长时间占锁
    let mut prepared = Vec::with_capacity(texts.len());
    for t in texts {
        let emb = embed_text(&t, None, None, None, module, config);
        prepared.push((t, emb));
    }

    let mut map = kb_registry()
        .write()
        .map_err(|_| "知识库锁异常".to_string())?;
    let kb = map.entry(kb_name.clone()).or_insert_with(|| KnowledgeBase {
        name: kb_name.clone(),
        persist_path: None,
        entries: Vec::new(),
    });

    for (t, emb) in prepared {
        let next_id = kb.entries.len() + 1;
        kb.entries.push(KbEntry {
            id: next_id,
            content: t,
            tag: tag.clone(),
            embedding: emb,
        });
    }

    let total = kb.entries.len();
    if let Some(p) = kb.persist_path.clone() {
        save_kb_to_disk(kb, &p)?;
    }
    Ok(total)
}

/// 混合检索：向量余弦相似度 (0.55) + 中文词元/二元组词频覆盖 (0.45)
pub fn kb_search(
    name: &str,
    query: &str,
    top_k: usize,
    module: &MirModule,
    config: &RuntimeConfig,
) -> Result<Vec<HashMap<String, LingVal>>, String> {
    let kb_name = if name.trim().is_empty() {
        "默认知识库".to_string()
    } else {
        name.trim().to_string()
    };
    let q_emb = embed_text(query, None, None, None, module, config);
    let q_tokens: HashSet<String> = extract_zh_tokens(query)
        .into_iter()
        .map(|(t, _)| t)
        .collect();

    let entries = {
        let map = kb_registry()
            .read()
            .map_err(|_| "知识库锁异常".to_string())?;
        let Some(kb) = map.get(&kb_name) else {
            return Ok(Vec::new());
        };
        kb.entries.clone()
    };

    let mut scored: Vec<(f64, &KbEntry)> = entries
        .iter()
        .map(|e| {
            let cos = cosine_similarity(&q_emb, &e.embedding).max(0.0);
            let lex = lexical_overlap(&q_tokens, &e.content);
            let score = 0.55 * cos + 0.45 * lex;
            (score, e)
        })
        .collect();

    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let k = top_k.max(1);
    let mut results = Vec::new();
    for (score, entry) in scored.into_iter().take(k) {
        let mut item = HashMap::new();
        item.insert("内容".into(), LingVal::str(entry.content.as_str()));
        item.insert("分数".into(), LingVal::str(format!("{:.4}", score)));
        item.insert("标签".into(), LingVal::str(entry.tag.as_str()));
        item.insert("编号".into(), LingVal::str(entry.id.to_string()));
        results.push(item);
    }

    if config.trace {
        eprintln!(
            "[Trace][知识库检索] 库={} | 查询=\"{}\" | 命中 {}/{} 条",
            kb_name,
            query.chars().take(24).collect::<String>(),
            results.len(),
            entries.len()
        );
    }
    Ok(results)
}

pub fn kb_clear(name: &str) -> bool {
    let Ok(mut map) = kb_registry().write() else {
        return false;
    };
    if let Some(kb) = map.get_mut(name) {
        kb.entries.clear();
        if let Some(p) = kb.persist_path.clone() {
            let _ = save_kb_to_disk(kb, &p);
        }
        true
    } else {
        false
    }
}

fn lexical_overlap(q_tokens: &HashSet<String>, doc: &str) -> f64 {
    if q_tokens.is_empty() {
        return 0.0;
    }
    let doc_tokens: HashSet<String> = extract_zh_tokens(doc)
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    let hits = q_tokens.iter().filter(|t| doc_tokens.contains(*t)).count();
    hits as f64 / q_tokens.len() as f64
}

fn save_kb_to_disk(kb: &KnowledgeBase, path: &str) -> Result<(), String> {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let json = serde_json::to_string_pretty(kb)
        .map_err(|e| format!("序列化知识库失败: {}", e))?;
    std::fs::write(path, json).map_err(|e| format!("写入知识库文件 '{}' 失败: {}", path, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_module() -> MirModule {
        MirModule {
            models: HashMap::new(),
            policies: HashMap::new(),
            structs: HashMap::new(),
            tasks: HashMap::new(),
            tools: HashMap::new(),
            functions: Vec::new(),
            tests: Vec::new(),
        }
    }

    #[test]
    fn test_chunk_and_rag_search_zh() {
        let doc = "灵语是一门面向中文开发者的原生AI编程语言。它内置了高容错结构化解析器SAP。\n\n售后退货政策：商品签收后7天内支持无理由退货，生鲜食品除外。运费险由平台承担。";
        let chunks = chunk_text(doc, 40, 6);
        assert!(chunks.len() >= 2);

        let m = empty_module();
        let cfg = RuntimeConfig {
            mock_mode: true,
            ..Default::default()
        };
        let kb_name = "单测知识库_rag";
        kb_create(kb_name, None).unwrap();
        let total = kb_add(
            kb_name,
            &LingVal::List(chunks.into_iter().map(LingVal::str).collect()),
            Some("手册"),
            &m,
            &cfg,
        )
        .unwrap();
        assert!(total >= 2);

        let hits = kb_search(kb_name, "退货政策和运费险怎么算", 2, &m, &cfg).unwrap();
        assert!(!hits.is_empty());
        let top_content = hits[0].get("内容").unwrap().to_display_string();
        assert!(
            top_content.contains("退货") || top_content.contains("运费险"),
            "Top hit should match refund policy, got: {}",
            top_content
        );
        assert!(kb_clear(kb_name));
    }
}
