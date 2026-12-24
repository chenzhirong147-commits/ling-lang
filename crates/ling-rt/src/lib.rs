mod mcp;
mod rag;

use ling_ast::{BinOp, TypeExpr, UnaryOp};
use ling_mir::{MirModule, ModelMeta, ParallelKind, StructMeta, TaskMeta, ToolMeta};
use ling_sap::{parse_and_align, parse_partial, render_schema_hint, SapField, SapStruct, SapType};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// 运行时统一动态值（由 Arena 托管，原生机器码通过 i64 句柄操作）
#[derive(Debug, Clone, PartialEq)]
pub enum LingVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<LingVal>),
    Map(HashMap<String, LingVal>),
    Struct {
        name: String,
        fields: HashMap<String, LingVal>,
    },
}

impl LingVal {
    pub fn to_display_string(&self) -> String {
        match self {
            LingVal::Null => "无".into(),
            LingVal::Bool(b) => if *b { "真" } else { "假" }.into(),
            LingVal::Int(i) => i.to_string(),
            LingVal::Float(f) => f.to_string(),
            LingVal::Str(s) => s.clone(),
            LingVal::List(items) => {
                let inner: Vec<String> = items.iter().map(|v| v.to_display_string()).collect();
                format!("[{}]", inner.join(", "))
            }
            LingVal::Map(map) => {
                let mut pairs: Vec<String> = map
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k, v.to_display_string()))
                    .collect();
                pairs.sort();
                format!("映射 {{ {} }}", pairs.join(", "))
            }
            LingVal::Struct { name, fields } => {
                let mut pairs: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k, v.to_display_string()))
                    .collect();
                pairs.sort();
                format!("{} {{ {} }}", name, pairs.join(", "))
            }
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            LingVal::Null => false,
            LingVal::Bool(b) => *b,
            LingVal::Int(i) => *i != 0,
            LingVal::Float(f) => *f != 0.0,
            LingVal::Str(s) => !s.is_empty(),
            LingVal::List(l) => !l.is_empty(),
            LingVal::Map(m) => !m.is_empty(),
            LingVal::Struct { .. } => true,
        }
    }

    pub fn to_json(&self) -> Value {
        ling_val_to_json(self)
    }

    pub fn from_json(v: &Value, expected_struct: Option<&str>) -> LingVal {
        match v {
            Value::Null => LingVal::Null,
            Value::Bool(b) => LingVal::Bool(*b),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    LingVal::Int(i)
                } else {
                    LingVal::Float(n.as_f64().unwrap_or(0.0))
                }
            }
            Value::String(s) => LingVal::Str(s.clone()),
            Value::Array(arr) => {
                LingVal::List(arr.iter().map(|x| LingVal::from_json(x, None)).collect())
            }
            Value::Object(map) => {
                let mut fields = HashMap::new();
                for (k, val) in map {
                    fields.insert(k.clone(), LingVal::from_json(val, None));
                }
                LingVal::Struct {
                    name: expected_struct.unwrap_or("对象").to_string(),
                    fields,
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub mock_mode: bool,
    pub trace: bool,
    pub stream: bool,
    pub use_cache: bool,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            mock_mode: false,
            trace: false,
            stream: false,
            use_cache: false,
        }
    }
}

struct ParallelJob {
    kind: ParallelKind,
    name: String,
    args: Vec<(Option<String>, LingVal)>,
}

struct RtContext {
    module: MirModule,
    config: RuntimeConfig,
    heap: Vec<LingVal>,
    staged_args: Vec<(Option<String>, i64)>,
    parallel_jobs: Vec<ParallelJob>,
    parallel_results: Vec<i64>,
    sessions: HashMap<String, Vec<Value>>,
    try_depth: usize,
    last_error: Option<String>,
    total_tokens_used: u64,
    assertion_failures: Vec<String>,
}

impl RtContext {
    fn new(module: MirModule, config: RuntimeConfig) -> Self {
        Self {
            module,
            config,
            heap: vec![LingVal::Null],
            staged_args: Vec::new(),
            parallel_jobs: Vec::new(),
            parallel_results: Vec::new(),
            sessions: HashMap::new(),
            try_depth: 0,
            last_error: None,
            total_tokens_used: 0,
            assertion_failures: Vec::new(),
        }
    }

    fn alloc(&mut self, val: LingVal) -> i64 {
        let id = self.heap.len() as i64;
        self.heap.push(val);
        id
    }

    fn get(&self, handle: i64) -> LingVal {
        self.heap
            .get(handle as usize)
            .cloned()
            .unwrap_or(LingVal::Null)
    }
}

thread_local! {
    static RT_CTX: RefCell<Option<RtContext>> = const { RefCell::new(None) };
    static STREAM_SINK: RefCell<Option<Box<dyn FnMut(&str)>>> = RefCell::new(None);
}

/// 为当前线程注册流式增量回调（供 `ling serve` 实时推送 HTTP SSE 分片）
pub fn set_stream_sink(sink: Option<Box<dyn FnMut(&str)>>) {
    STREAM_SINK.with(|cell| {
        *cell.borrow_mut() = sink;
    });
}

fn emit_stream_delta(delta: &str) -> bool {
    STREAM_SINK.with(|cell| {
        if let Some(cb) = cell.borrow_mut().as_mut() {
            cb(delta);
            true
        } else {
            false
        }
    })
}

pub fn init_runtime(module: MirModule, config: RuntimeConfig) {
    load_dotenv_if_present();
    RT_CTX.with(|cell| {
        *cell.borrow_mut() = Some(RtContext::new(module, config));
    });
}

fn load_dotenv_if_present() {
    let mut candidates = vec![PathBuf::from(".env"), PathBuf::from("../.env")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(".env"));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join(".env"));
            }
        }
    }
    let content = match candidates
        .into_iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
    {
        Some(c) => c,
        None => return,
    };
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches('"').trim_matches('\'');
            if !key.is_empty() && std::env::var(key).is_err() {
                std::env::set_var(key, val);
            }
        }
    }
}

pub fn alloc_value(val: LingVal) -> i64 {
    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        guard.as_mut().expect("runtime not initialized").alloc(val)
    })
}

pub fn read_value(handle: i64) -> LingVal {
    RT_CTX.with(|cell| {
        let guard = cell.borrow();
        guard
            .as_ref()
            .expect("runtime not initialized")
            .get(handle)
    })
}

pub fn take_assertion_failures() -> Vec<String> {
    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        guard
            .as_mut()
            .map(|ctx| std::mem::take(&mut ctx.assertion_failures))
            .unwrap_or_default()
    })
}

/// 获取当前累计消耗 Token 数（供 ling eval 统计）
pub fn get_total_tokens_used() -> u64 {
    RT_CTX.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|ctx| ctx.total_tokens_used)
            .unwrap_or(0)
    })
}

/// 交互模式每轮结束时执行 Epoch 内存回收（保留多轮会话历史，清空临时堆对象）
pub fn reset_heap_epoch() {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.heap.truncate(1);
            ctx.staged_args.clear();
            ctx.last_error = None;
        }
    });
}

/// 将外部会话历史导入当前线程运行时（供 `ling serve` 跨请求按 session_id 续接多轮对话）
pub fn import_sessions(sessions: HashMap<String, Vec<Value>>) {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.sessions = sessions;
        }
    });
}

/// 导出当前线程运行时的全部会话历史（供 `ling serve` 写回会话存储与磁盘持久化）
pub fn export_sessions() -> HashMap<String, Vec<Value>> {
    RT_CTX.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|ctx| ctx.sessions.clone())
            .unwrap_or_default()
    })
}

fn record_runtime_error(msg: String) {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            if ctx.try_depth > 0 {
                if ctx.last_error.is_none() {
                    ctx.last_error = Some(msg);
                }
            } else {
                eprintln!("[运行时错误] {}", msg);
            }
        } else {
            eprintln!("[运行时错误] {}", msg);
        }
    });
}

unsafe fn str_from_raw<'a>(ptr: *const u8, len: usize) -> &'a str {
    if ptr.is_null() || len == 0 {
        return "";
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    std::str::from_utf8(slice).unwrap_or("")
}

// ============================================================
// C-ABI 导出符号（供 Cranelift JIT / AOT 原生机器码直接调用）
// ============================================================

#[no_mangle]
pub extern "C" fn ling_rt_const_int(v: i64) -> i64 {
    alloc_value(LingVal::Int(v))
}

#[no_mangle]
pub extern "C" fn ling_rt_const_float(bits: u64) -> i64 {
    alloc_value(LingVal::Float(f64::from_bits(bits)))
}

#[no_mangle]
pub extern "C" fn ling_rt_const_bool(v: i64) -> i64 {
    alloc_value(LingVal::Bool(v != 0))
}

#[no_mangle]
pub extern "C" fn ling_rt_const_null() -> i64 {
    0
}

#[no_mangle]
pub extern "C" fn ling_rt_const_str(ptr: *const u8, len: usize) -> i64 {
    let s = unsafe { str_from_raw(ptr, len) }.to_string();
    alloc_value(LingVal::Str(s))
}

#[no_mangle]
pub extern "C" fn ling_rt_list_new() -> i64 {
    alloc_value(LingVal::List(Vec::new()))
}

#[no_mangle]
pub extern "C" fn ling_rt_list_push(list_h: i64, item_h: i64) -> i64 {
    let item = read_value(item_h);
    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some(ctx) = guard.as_mut() {
            if let Some(LingVal::List(vec)) = ctx.heap.get_mut(list_h as usize) {
                vec.push(item);
            }
        }
    });
    list_h
}

#[no_mangle]
pub extern "C" fn ling_rt_map_new() -> i64 {
    alloc_value(LingVal::Map(HashMap::new()))
}

#[no_mangle]
pub extern "C" fn ling_rt_index_get(target_h: i64, idx_h: i64) -> i64 {
    let target = read_value(target_h);
    let idx_val = read_value(idx_h);
    let out = match target {
        LingVal::Map(map) => {
            let key = idx_val.to_display_string();
            map.get(&key).cloned().unwrap_or(LingVal::Null)
        }
        LingVal::List(items) => match idx_val {
            LingVal::Int(i) => {
                let norm = if i < 0 { items.len() as i64 + i } else { i };
                if norm >= 0 {
                    items.get(norm as usize).cloned().unwrap_or(LingVal::Null)
                } else {
                    LingVal::Null
                }
            }
            _ => LingVal::Null,
        },
        LingVal::Str(s) => match idx_val {
            LingVal::Int(i) => {
                let chars: Vec<char> = s.chars().collect();
                let norm = if i < 0 { chars.len() as i64 + i } else { i };
                if norm >= 0 {
                    chars
                        .get(norm as usize)
                        .map(|c| LingVal::Str(c.to_string()))
                        .unwrap_or(LingVal::Null)
                } else {
                    LingVal::Null
                }
            }
            _ => LingVal::Null,
        },
        _ => LingVal::Null,
    };
    alloc_value(out)
}

#[no_mangle]
pub extern "C" fn ling_rt_index_set(target_h: i64, idx_h: i64, val_h: i64) {
    let idx_val = read_value(idx_h);
    let val = read_value(val_h);
    let mut err_msg: Option<String> = None;
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            match ctx.heap.get_mut(target_h as usize) {
                Some(LingVal::Map(map)) => {
                    map.insert(idx_val.to_display_string(), val);
                }
                Some(LingVal::List(items)) => {
                    if let LingVal::Int(i) = idx_val {
                        let len = items.len() as i64;
                        let norm = if i < 0 { len + i } else { i };
                        if norm >= 0 && (norm as usize) < items.len() {
                            items[norm as usize] = val;
                        } else {
                            err_msg = Some(format!(
                                "列表下标赋值越界：下标 {} 超出范围（当前长度 {}）",
                                i,
                                items.len()
                            ));
                        }
                    } else {
                        err_msg = Some(format!(
                            "列表下标必须为整数，但得到了 {}",
                            idx_val.to_display_string()
                        ));
                    }
                }
                _ => {
                    err_msg = Some("下标赋值目标不是有效的列表或映射".into());
                }
            }
        }
    });
    if let Some(msg) = err_msg {
        record_runtime_error(msg);
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_try_enter() {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.try_depth += 1;
            ctx.last_error = None;
        }
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_try_exit() {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.try_depth = ctx.try_depth.saturating_sub(1);
        }
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_try_take_err() -> i64 {
    let err = RT_CTX.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.last_error.take())
    });
    match err {
        Some(msg) => alloc_value(LingVal::Str(msg)),
        None => 0,
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_throw(val_h: i64) {
    let msg = read_value(val_h).to_display_string();
    record_runtime_error(msg);
}

#[no_mangle]
pub extern "C" fn ling_rt_struct_new(name_ptr: *const u8, name_len: usize) -> i64 {
    let name = unsafe { str_from_raw(name_ptr, name_len) }.to_string();
    alloc_value(LingVal::Struct {
        name,
        fields: HashMap::new(),
    })
}

#[no_mangle]
pub extern "C" fn ling_rt_struct_set(
    obj_h: i64,
    field_ptr: *const u8,
    field_len: usize,
    val_h: i64,
) {
    let field = unsafe { str_from_raw(field_ptr, field_len) }.to_string();
    let val = read_value(val_h);
    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some(ctx) = guard.as_mut() {
            if let Some(LingVal::Struct { fields, .. }) = ctx.heap.get_mut(obj_h as usize) {
                fields.insert(field, val);
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_is_truthy(handle: i64) -> i64 {
    if read_value(handle).is_truthy() {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_unary(op_code: i64, src: i64) -> i64 {
    let v = read_value(src);
    let res = match op_code {
        0 => match v {
            LingVal::Int(i) => LingVal::Int(-i),
            LingVal::Float(f) => LingVal::Float(-f),
            _ => LingVal::Null,
        },
        1 => LingVal::Bool(!v.is_truthy()),
        _ => LingVal::Null,
    };
    alloc_value(res)
}

pub fn unary_op_code(op: UnaryOp) -> i64 {
    match op {
        UnaryOp::Neg => 0,
        UnaryOp::Not => 1,
    }
}

pub fn bin_op_code(op: BinOp) -> i64 {
    match op {
        BinOp::Add => 0,
        BinOp::Sub => 1,
        BinOp::Mul => 2,
        BinOp::Div => 3,
        BinOp::Eq => 4,
        BinOp::Ne => 5,
        BinOp::Lt => 6,
        BinOp::Le => 7,
        BinOp::Gt => 8,
        BinOp::Ge => 9,
        BinOp::And => 10,
        BinOp::Or => 11,
        BinOp::Mod => 12,
        BinOp::Coalesce => 13,
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_binary(op_code: i64, left: i64, right: i64) -> i64 {
    let l = read_value(left);
    let r = read_value(right);
    let res = match op_code {
        0 => match (&l, &r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a.wrapping_add(*b)),
            (LingVal::Float(a), LingVal::Float(b)) => LingVal::Float(a + b),
            (LingVal::Int(a), LingVal::Float(b)) => LingVal::Float(*a as f64 + b),
            (LingVal::Float(a), LingVal::Int(b)) => LingVal::Float(a + *b as f64),
            (LingVal::List(a), LingVal::List(b)) => {
                let mut merged = a.clone();
                merged.extend(b.iter().cloned());
                LingVal::List(merged)
            }
            (LingVal::Str(a), _) => LingVal::Str(format!("{}{}", a, r.to_display_string())),
            (_, LingVal::Str(b)) => LingVal::Str(format!("{}{}", l.to_display_string(), b)),
            _ => LingVal::Null,
        },
        1 => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a.wrapping_sub(b)),
            (LingVal::Float(a), LingVal::Float(b)) => LingVal::Float(a - b),
            (LingVal::Int(a), LingVal::Float(b)) => LingVal::Float(a as f64 - b),
            (LingVal::Float(a), LingVal::Int(b)) => LingVal::Float(a - b as f64),
            _ => LingVal::Null,
        },
        2 => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a.wrapping_mul(b)),
            (LingVal::Float(a), LingVal::Float(b)) => LingVal::Float(a * b),
            (LingVal::Int(a), LingVal::Float(b)) => LingVal::Float(a as f64 * b),
            (LingVal::Float(a), LingVal::Int(b)) => LingVal::Float(a * b as f64),
            _ => LingVal::Null,
        },
        3 => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) if b != 0 => match a.checked_div(b) {
                Some(q) => LingVal::Int(q),
                None => {
                    record_runtime_error("整数除法溢出".into());
                    LingVal::Null
                }
            },
            (LingVal::Float(a), LingVal::Float(b)) if b != 0.0 => LingVal::Float(a / b),
            (LingVal::Int(a), LingVal::Float(b)) if b != 0.0 => LingVal::Float(a as f64 / b),
            (LingVal::Float(a), LingVal::Int(b)) if b != 0 => LingVal::Float(a / b as f64),
            (_, LingVal::Int(0)) | (_, LingVal::Float(0.0)) => {
                record_runtime_error("除法错误：除数不能为 0".into());
                LingVal::Null
            }
            _ => LingVal::Null,
        },
        4 => LingVal::Bool(l == r),
        5 => LingVal::Bool(l != r),
        6 => LingVal::Bool(compare_num(&l, &r).is_some_and(|o| o.is_lt())),
        7 => LingVal::Bool(compare_num(&l, &r).is_some_and(|o| o.is_le())),
        8 => LingVal::Bool(compare_num(&l, &r).is_some_and(|o| o.is_gt())),
        9 => LingVal::Bool(compare_num(&l, &r).is_some_and(|o| o.is_ge())),
        10 => LingVal::Bool(l.is_truthy() && r.is_truthy()),
        11 => LingVal::Bool(l.is_truthy() || r.is_truthy()),
        12 => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) if b != 0 => match a.checked_rem(b) {
                Some(q) => LingVal::Int(q),
                None => {
                    record_runtime_error("整数取模溢出".into());
                    LingVal::Null
                }
            },
            (LingVal::Float(a), LingVal::Float(b)) if b != 0.0 => LingVal::Float(a % b),
            (LingVal::Int(a), LingVal::Float(b)) if b != 0.0 => LingVal::Float(a as f64 % b),
            (LingVal::Float(a), LingVal::Int(b)) if b != 0 => LingVal::Float(a % b as f64),
            (_, LingVal::Int(0)) | (_, LingVal::Float(0.0)) => {
                record_runtime_error("取模错误：除数不能为 0".into());
                LingVal::Null
            }
            _ => LingVal::Null,
        },
        13 => {
            if matches!(l, LingVal::Null) {
                r
            } else {
                l
            }
        }
        _ => LingVal::Null,
    };
    alloc_value(res)
}

fn compare_num(l: &LingVal, r: &LingVal) -> Option<std::cmp::Ordering> {
    match (l, r) {
        (LingVal::Int(a), LingVal::Int(b)) => Some(a.cmp(b)),
        (LingVal::Float(a), LingVal::Float(b)) => a.partial_cmp(b),
        (LingVal::Int(a), LingVal::Float(b)) => (*a as f64).partial_cmp(b),
        (LingVal::Float(a), LingVal::Int(b)) => a.partial_cmp(&(*b as f64)),
        (LingVal::Str(a), LingVal::Str(b)) => Some(a.cmp(b)),
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_field_get(obj: i64, ptr: *const u8, len: usize) -> i64 {
    let field = unsafe { str_from_raw(ptr, len) };
    let val = read_value(obj);
    let out = match val {
        LingVal::Struct { fields, .. } => fields.get(field).cloned().unwrap_or(LingVal::Null),
        _ => LingVal::Null,
    };
    alloc_value(out)
}

#[no_mangle]
pub extern "C" fn ling_rt_arg_clear() {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.staged_args.clear();
        }
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_arg_push(name_ptr: *const u8, name_len: usize, val: i64) {
    let name = if name_ptr.is_null() || name_len == 0 {
        None
    } else {
        Some(unsafe { str_from_raw(name_ptr, name_len) }.to_string())
    };
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.staged_args.push((name, val));
        }
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_call_builtin(name_ptr: *const u8, name_len: usize) -> i64 {
    let name = unsafe { str_from_raw(name_ptr, name_len) };
    let staged: Vec<i64> = RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        let ctx = guard.as_mut().expect("runtime not initialized");
        std::mem::take(&mut ctx.staged_args)
            .into_iter()
            .map(|(_, h)| h)
            .collect()
    });
    let args: Vec<LingVal> = staged.iter().map(|&h| read_value(h)).collect();

    match name {
        "打印" => {
            let line = args
                .iter()
                .map(|a| a.to_display_string())
                .collect::<Vec<_>>()
                .join(" ");
            println!("{}", line);
            alloc_value(LingVal::Str(line))
        }
        "长度" => {
            let len = match args.first() {
                Some(LingVal::Str(s)) => s.chars().count() as i64,
                Some(LingVal::List(l)) => l.len() as i64,
                Some(LingVal::Map(m)) => m.len() as i64,
                _ => 0,
            };
            alloc_value(LingVal::Int(len))
        }
        "转文本" => {
            let s = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_default();
            alloc_value(LingVal::Str(s))
        }
        "追加" => {
            if staged.len() >= 2 {
                ling_rt_list_push(staged[0], staged[1])
            } else {
                0
            }
        }
        "拼接" => {
            let sep = args
                .get(1)
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "\n".into());
            let out = match args.first() {
                Some(LingVal::List(items)) => items
                    .iter()
                    .map(|x| x.to_display_string())
                    .collect::<Vec<_>>()
                    .join(&sep),
                Some(other) => other.to_display_string(),
                None => String::new(),
            };
            alloc_value(LingVal::Str(out))
        }
        "包含" => {
            let ok = match (args.first(), args.get(1)) {
                (Some(LingVal::Str(s)), Some(sub)) => s.contains(&sub.to_display_string()),
                (Some(LingVal::List(l)), Some(item)) => l.contains(item),
                (Some(LingVal::Map(m)), Some(k)) => m.contains_key(&k.to_display_string()),
                _ => false,
            };
            alloc_value(LingVal::Bool(ok))
        }
        "分割" => {
            let src = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let sep = args.get(1).map(|v| v.to_display_string()).unwrap_or_else(|| ",".into());
            let items: Vec<LingVal> = src
                .split(&sep)
                .map(|s| LingVal::Str(s.to_string()))
                .collect();
            alloc_value(LingVal::List(items))
        }
        "替换" => {
            let src = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let from = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let to = args.get(2).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Str(src.replace(&from, &to)))
        }
        "去空白" => {
            let src = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Str(src.trim().to_string()))
        }
        "读文件" => {
            let path = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            match std::fs::read_to_string(&path) {
                Ok(c) => alloc_value(LingVal::Str(c)),
                Err(e) => {
                    record_runtime_error(format!("读取文件 '{}' 失败: {}", path, e));
                    0
                }
            }
        }
        "写文件" => {
            let path = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let content = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            match std::fs::write(&path, &content) {
                Ok(()) => alloc_value(LingVal::Bool(true)),
                Err(e) => {
                    record_runtime_error(format!("写入文件 '{}' 失败: {}", path, e));
                    alloc_value(LingVal::Bool(false))
                }
            }
        }
        "反序列化" => {
            let raw = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            match serde_json::from_str::<Value>(&raw) {
                Ok(v) => alloc_value(LingVal::from_json(&v, None)),
                Err(e) => {
                    record_runtime_error(format!("反序列化失败: {}", e));
                    0
                }
            }
        }
        "序列化" => {
            let val = args.first().cloned().unwrap_or(LingVal::Null);
            let s = serde_json::to_string(&ling_val_to_json(&val)).unwrap_or_default();
            alloc_value(LingVal::Str(s))
        }
        "当前时间" => {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            alloc_value(LingVal::Str(secs.to_string()))
        }
        "清空会话" => {
            let key = args.first().map(|v| v.to_display_string());
            RT_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    if let Some(k) = key {
                        ctx.sessions.remove(&k);
                    } else {
                        ctx.sessions.clear();
                    }
                }
            });
            alloc_value(LingVal::Bool(true))
        }
        // ---- 内部迭代器与区间辅助 ----
        "__range" => {
            let start = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let end = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                _ => start,
            };
            let count = (end - start).clamp(0, 1_000_000) as usize;
            let items: Vec<LingVal> = (0..count).map(|k| LingVal::Int(start + k as i64)).collect();
            alloc_value(LingVal::List(items))
        }
        "__iter_item" => {
            let idx = match args.get(1) {
                Some(LingVal::Int(i)) if *i >= 0 => *i as usize,
                _ => return 0,
            };
            match args.first() {
                Some(LingVal::List(items)) => {
                    alloc_value(items.get(idx).cloned().unwrap_or(LingVal::Null))
                }
                Some(LingVal::Map(m)) => {
                    let mut keys: Vec<&String> = m.keys().collect();
                    keys.sort();
                    alloc_value(
                        keys.get(idx)
                            .map(|k| LingVal::Str((*k).clone()))
                            .unwrap_or(LingVal::Null),
                    )
                }
                _ => 0,
            }
        }
        "__iter_key" => {
            let idx = match args.get(1) {
                Some(LingVal::Int(i)) if *i >= 0 => *i as usize,
                _ => return 0,
            };
            match args.first() {
                Some(LingVal::List(_)) => alloc_value(LingVal::Int(idx as i64)),
                Some(LingVal::Map(m)) => {
                    let mut keys: Vec<&String> = m.keys().collect();
                    keys.sort();
                    alloc_value(
                        keys.get(idx)
                            .map(|k| LingVal::Str((*k).clone()))
                            .unwrap_or(LingVal::Null),
                    )
                }
                _ => 0,
            }
        }
        "__iter_val" => {
            let idx = match args.get(1) {
                Some(LingVal::Int(i)) if *i >= 0 => *i as usize,
                _ => return 0,
            };
            match args.first() {
                Some(LingVal::List(items)) => {
                    alloc_value(items.get(idx).cloned().unwrap_or(LingVal::Null))
                }
                Some(LingVal::Map(m)) => {
                    let mut keys: Vec<&String> = m.keys().collect();
                    keys.sort();
                    alloc_value(
                        keys.get(idx)
                            .and_then(|k| m.get(*k))
                            .cloned()
                            .unwrap_or(LingVal::Null),
                    )
                }
                _ => 0,
            }
        }
        // ---- v0.4 标准库：HTTP 网络 ----
        "网络请求" => {
            let method = args
                .first()
                .map(|v| v.to_display_string().to_uppercase())
                .unwrap_or_else(|| "GET".into());
            let url = args
                .get(1)
                .map(|v| v.to_display_string())
                .unwrap_or_default();
            let body = args.get(2);
            let headers = args.get(3);
            let resp_map = builtin_http_request(&method, &url, body, headers);
            alloc_value(LingVal::Map(resp_map))
        }
        "网络获取" => {
            let url = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let headers = args.get(1);
            let resp = builtin_http_request("GET", &url, None, headers);
            if let Some(LingVal::Str(err)) = resp.get("错误") {
                if !err.is_empty() {
                    record_runtime_error(err.clone());
                    return 0;
                }
            }
            alloc_value(resp.get("正文").cloned().unwrap_or(LingVal::Str(String::new())))
        }
        "网络提交" => {
            let url = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let body = args.get(1);
            let headers = args.get(2);
            let resp = builtin_http_request("POST", &url, body, headers);
            if let Some(LingVal::Str(err)) = resp.get("错误") {
                if !err.is_empty() {
                    record_runtime_error(err.clone());
                    return 0;
                }
            }
            alloc_value(resp.get("正文").cloned().unwrap_or(LingVal::Str(String::new())))
        }
        // ---- v0.4 标准库：文本与正则 ----
        "正则匹配" => {
            let text = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let pat = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            match regex::Regex::new(&pat) {
                Ok(re) => alloc_value(LingVal::Bool(re.is_match(&text))),
                Err(e) => {
                    record_runtime_error(format!("正则表达式 '{}' 无效: {}", pat, e));
                    alloc_value(LingVal::Bool(false))
                }
            }
        }
        "正则提取" => {
            let text = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let pat = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            match regex::Regex::new(&pat) {
                Ok(re) => {
                    let items: Vec<LingVal> = re
                        .captures_iter(&text)
                        .filter_map(|cap| {
                            cap.get(1)
                                .or_else(|| cap.get(0))
                                .map(|m| LingVal::Str(m.as_str().to_string()))
                        })
                        .collect();
                    alloc_value(LingVal::List(items))
                }
                Err(e) => {
                    record_runtime_error(format!("正则表达式 '{}' 无效: {}", pat, e));
                    alloc_value(LingVal::List(Vec::new()))
                }
            }
        }
        "截取" => {
            let text = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let chars: Vec<char> = text.chars().collect();
            let len = chars.len() as i64;
            let raw_start = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let raw_end = match args.get(2) {
                Some(LingVal::Int(i)) => *i,
                _ => len,
            };
            let s = if raw_start < 0 { (len + raw_start).max(0) } else { raw_start.min(len) } as usize;
            let e = if raw_end < 0 { (len + raw_end).max(0) } else { raw_end.min(len) } as usize;
            let out: String = if s <= e { chars[s..e].iter().collect() } else { String::new() };
            alloc_value(LingVal::Str(out))
        }
        "转大写" => {
            let s = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Str(s.to_uppercase()))
        }
        "转小写" => {
            let s = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Str(s.to_lowercase()))
        }
        "开头是" => {
            let s = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let pre = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(s.starts_with(&pre)))
        }
        "结尾是" => {
            let s = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let suf = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(s.ends_with(&suf)))
        }
        "转整数" => match args.first() {
            Some(LingVal::Int(i)) => alloc_value(LingVal::Int(*i)),
            Some(LingVal::Float(f)) => alloc_value(LingVal::Int(*f as i64)),
            Some(LingVal::Bool(b)) => alloc_value(LingVal::Int(if *b { 1 } else { 0 })),
            Some(LingVal::Str(s)) => match s.trim().parse::<i64>() {
                Ok(v) => alloc_value(LingVal::Int(v)),
                Err(_) => {
                    if let Ok(f) = s.trim().parse::<f64>() {
                        alloc_value(LingVal::Int(f as i64))
                    } else {
                        record_runtime_error(format!("无法将 '{}' 转为整数", s));
                        0
                    }
                }
            },
            _ => {
                record_runtime_error("转整数 参数无效".into());
                0
            }
        },
        "转小数" => match args.first() {
            Some(LingVal::Float(f)) => alloc_value(LingVal::Float(*f)),
            Some(LingVal::Int(i)) => alloc_value(LingVal::Float(*i as f64)),
            Some(LingVal::Str(s)) => match s.trim().parse::<f64>() {
                Ok(v) => alloc_value(LingVal::Float(v)),
                Err(_) => {
                    record_runtime_error(format!("无法将 '{}' 转为小数", s));
                    0
                }
            },
            _ => {
                record_runtime_error("转小数 参数无效".into());
                0
            }
        },
        // ---- v0.4 标准库：集合与字典 ----
        "删除" => {
            if staged.len() < 2 {
                return alloc_value(LingVal::Bool(false));
            }
            let target_h = staged[0] as usize;
            let key_val = args[1].clone();
            let removed = RT_CTX.with(|cell| {
                let mut guard = cell.borrow_mut();
                let Some(ctx) = guard.as_mut() else {
                    return false;
                };
                match ctx.heap.get_mut(target_h) {
                    Some(LingVal::List(items)) => {
                        if let LingVal::Int(i) = key_val {
                            let idx = if i < 0 { items.len() as i64 + i } else { i };
                            if idx >= 0 && (idx as usize) < items.len() {
                                items.remove(idx as usize);
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    }
                    Some(LingVal::Map(m)) => m.remove(&key_val.to_display_string()).is_some(),
                    _ => false,
                }
            });
            alloc_value(LingVal::Bool(removed))
        }
        "排序" => {
            let desc = args.get(1).map(|v| v.is_truthy()).unwrap_or(false);
            let mut items = match args.first() {
                Some(LingVal::List(l)) => l.clone(),
                _ => Vec::new(),
            };
            items.sort_by(|a, b| {
                let ord = compare_num(a, b)
                    .unwrap_or_else(|| a.to_display_string().cmp(&b.to_display_string()));
                if desc { ord.reverse() } else { ord }
            });
            alloc_value(LingVal::List(items))
        }
        "去重" => {
            let mut out = Vec::new();
            if let Some(LingVal::List(items)) = args.first() {
                for it in items {
                    if !out.contains(it) {
                        out.push(it.clone());
                    }
                }
            }
            alloc_value(LingVal::List(out))
        }
        "切片" => {
            let items = match args.first() {
                Some(LingVal::List(l)) => l,
                _ => return alloc_value(LingVal::List(Vec::new())),
            };
            let len = items.len() as i64;
            let raw_start = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let raw_end = match args.get(2) {
                Some(LingVal::Int(i)) => *i,
                _ => len,
            };
            let s = if raw_start < 0 { (len + raw_start).max(0) } else { raw_start.min(len) } as usize;
            let e = if raw_end < 0 { (len + raw_end).max(0) } else { raw_end.min(len) } as usize;
            let out = if s <= e { items[s..e].to_vec() } else { Vec::new() };
            alloc_value(LingVal::List(out))
        }
        "所有键" => match args.first() {
            Some(LingVal::Map(m)) => {
                let mut keys: Vec<String> = m.keys().cloned().collect();
                keys.sort();
                alloc_value(LingVal::List(keys.into_iter().map(LingVal::Str).collect()))
            }
            _ => alloc_value(LingVal::List(Vec::new())),
        },
        "所有值" => match args.first() {
            Some(LingVal::Map(m)) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                let vals: Vec<LingVal> = keys.into_iter().filter_map(|k| m.get(k).cloned()).collect();
                alloc_value(LingVal::List(vals))
            }
            _ => alloc_value(LingVal::List(Vec::new())),
        },
        "合并" => match (args.first(), args.get(1)) {
            (Some(LingVal::List(a)), Some(LingVal::List(b))) => {
                let mut out = a.clone();
                out.extend(b.iter().cloned());
                alloc_value(LingVal::List(out))
            }
            (Some(LingVal::Map(a)), Some(LingVal::Map(b))) => {
                let mut out = a.clone();
                for (k, v) in b {
                    out.insert(k.clone(), v.clone());
                }
                alloc_value(LingVal::Map(out))
            }
            _ => 0,
        },
        // ---- v0.4 标准库：数学、随机与系统 ----
        "最大" => match (args.first(), args.get(1)) {
            (Some(a), Some(b)) => {
                if compare_num(a, b).is_some_and(|o| o.is_ge()) {
                    alloc_value(a.clone())
                } else {
                    alloc_value(b.clone())
                }
            }
            _ => 0,
        },
        "最小" => match (args.first(), args.get(1)) {
            (Some(a), Some(b)) => {
                if compare_num(a, b).is_some_and(|o| o.is_le()) {
                    alloc_value(a.clone())
                } else {
                    alloc_value(b.clone())
                }
            }
            _ => 0,
        },
        "绝对值" => match args.first() {
            Some(LingVal::Int(i)) => alloc_value(LingVal::Int(i.abs())),
            Some(LingVal::Float(f)) => alloc_value(LingVal::Float(f.abs())),
            _ => 0,
        },
        "取整" => match args.first() {
            Some(LingVal::Int(i)) => alloc_value(LingVal::Int(*i)),
            Some(LingVal::Float(f)) => alloc_value(LingVal::Int(f.round() as i64)),
            _ => 0,
        },
        "随机数" => {
            let r = next_rand_u64();
            if let (Some(LingVal::Int(lo)), Some(LingVal::Int(hi))) = (args.first(), args.get(1)) {
                if hi >= lo {
                    let span = (hi - lo) as u64 + 1;
                    alloc_value(LingVal::Int(lo + (r % span) as i64))
                } else {
                    alloc_value(LingVal::Int(*lo))
                }
            } else {
                let f = (r >> 11) as f64 / ((1u64 << 53) as f64);
                alloc_value(LingVal::Float(f))
            }
        }
        "唯一标识" => alloc_value(LingVal::Str(generate_uuid_v4())),
        "休眠" => {
            let ms = match args.first() {
                Some(LingVal::Int(i)) if *i > 0 => *i as u64,
                _ => 0,
            };
            std::thread::sleep(std::time::Duration::from_millis(ms));
            alloc_value(LingVal::Bool(true))
        }
        "文件存在" => {
            let path = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(Path::new(&path).exists()))
        }
        "列目录" => {
            let dir = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| ".".into());
            match std::fs::read_dir(&dir) {
                Ok(entries) => {
                    let mut names: Vec<String> = entries
                        .flatten()
                        .filter_map(|e| e.file_name().into_string().ok())
                        .collect();
                    names.sort();
                    alloc_value(LingVal::List(names.into_iter().map(LingVal::Str).collect()))
                }
                Err(e) => {
                    record_runtime_error(format!("读取目录 '{}' 失败: {}", dir, e));
                    alloc_value(LingVal::List(Vec::new()))
                }
            }
        }
        // ---- v0.5 标准库：RAG 向量检索与本地知识库 ----
        "嵌入" => {
            let text = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let model_opt = args.get(1).and_then(|v| match v {
                LingVal::Null => None,
                other => {
                    let s = other.to_display_string();
                    if s.is_empty() { None } else { Some(s) }
                }
            });
            let url_opt = args.get(2).and_then(|v| match v {
                LingVal::Null => None,
                other => {
                    let s = other.to_display_string();
                    if s.is_empty() { None } else { Some(s) }
                }
            });
            let key_env_opt = args.get(3).and_then(|v| match v {
                LingVal::Null => None,
                other => {
                    let s = other.to_display_string();
                    if s.is_empty() { None } else { Some(s) }
                }
            });
            let (module_snap, config) = RT_CTX.with(|cell| {
                let g = cell.borrow();
                let ctx = g.as_ref().expect("runtime not initialized");
                (ctx.module.clone(), ctx.config.clone())
            });
            let vec = rag::embed_text(
                &text,
                model_opt.as_deref(),
                url_opt.as_deref(),
                key_env_opt.as_deref(),
                &module_snap,
                &config,
            );
            alloc_value(LingVal::List(vec.into_iter().map(LingVal::Float).collect()))
        }
        "相似度" => {
            let to_f64_vec = |v: Option<&LingVal>| -> Vec<f64> {
                match v {
                    Some(LingVal::List(items)) => items
                        .iter()
                        .map(|x| match x {
                            LingVal::Float(f) => *f,
                            LingVal::Int(i) => *i as f64,
                            _ => 0.0,
                        })
                        .collect(),
                    _ => Vec::new(),
                }
            };
            let a = to_f64_vec(args.first());
            let b = to_f64_vec(args.get(1));
            alloc_value(LingVal::Float(rag::cosine_similarity(&a, &b)))
        }
        "分块" => {
            let text = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let chunk_size = match args.get(1) {
                Some(LingVal::Int(i)) if *i > 0 => *i as usize,
                _ => 500,
            };
            let overlap = match args.get(2) {
                Some(LingVal::Int(i)) if *i >= 0 => *i as usize,
                _ => 80,
            };
            let chunks = rag::chunk_text(&text, chunk_size, overlap);
            alloc_value(LingVal::List(chunks.into_iter().map(LingVal::Str).collect()))
        }
        "建知识库" => {
            let name = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "默认知识库".into());
            let path_opt = args.get(1).and_then(|v| match v {
                LingVal::Null => None,
                other => {
                    let s = other.to_display_string();
                    if s.is_empty() { None } else { Some(s) }
                }
            });
            match rag::kb_create(&name, path_opt.as_deref()) {
                Ok(n) => alloc_value(LingVal::Str(n)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Str(String::new()))
                }
            }
        }
        "入库" => {
            let kb_name = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "默认知识库".into());
            let content = args.get(1).cloned().unwrap_or(LingVal::Null);
            let tag_opt = args.get(2).and_then(|v| match v {
                LingVal::Null => None,
                other => Some(other.to_display_string()),
            });
            let (module_snap, config) = RT_CTX.with(|cell| {
                let g = cell.borrow();
                let ctx = g.as_ref().expect("runtime not initialized");
                (ctx.module.clone(), ctx.config.clone())
            });
            match rag::kb_add(&kb_name, &content, tag_opt.as_deref(), &module_snap, &config) {
                Ok(n) => alloc_value(LingVal::Int(n as i64)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Int(0))
                }
            }
        }
        "检索" => {
            let kb_name = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "默认知识库".into());
            let query = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let top_k = match args.get(2) {
                Some(LingVal::Int(i)) if *i > 0 => *i as usize,
                _ => 3,
            };
            let (module_snap, config) = RT_CTX.with(|cell| {
                let g = cell.borrow();
                let ctx = g.as_ref().expect("runtime not initialized");
                (ctx.module.clone(), ctx.config.clone())
            });
            match rag::kb_search(&kb_name, &query, top_k, &module_snap, &config) {
                Ok(items) => alloc_value(LingVal::List(
                    items.into_iter().map(LingVal::Map).collect(),
                )),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::List(Vec::new()))
                }
            }
        }
        "清知识库" => {
            let kb_name = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "默认知识库".into());
            alloc_value(LingVal::Bool(rag::kb_clear(&kb_name)))
        }
        // ---- v0.5 标准库：标准 MCP 协议工具发现与调用 ----
        "工具列表" => {
            let endpoint = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            match mcp::mcp_list_tools(&endpoint) {
                Ok(tools) => alloc_value(LingVal::List(
                    tools.into_iter().map(LingVal::Map).collect(),
                )),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::List(Vec::new()))
                }
            }
        }
        "调用工具" => {
            let endpoint = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let tool_name = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let params_val = args
                .get(2)
                .map(ling_val_to_json)
                .unwrap_or_else(|| json!({}));
            match mcp::mcp_call_tool(&endpoint, &tool_name, &params_val) {
                Ok(out) => alloc_value(LingVal::Str(out)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Str(String::new()))
                }
            }
        }
        _ => 0,
    }
}

fn next_rand_u64() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x1234_5678);
    let c = COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let mut x = nanos ^ c.rotate_left(17);
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

fn generate_uuid_v4() -> String {
    let a = next_rand_u64();
    let b = next_rand_u64();
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&a.to_le_bytes());
    bytes[8..].copy_from_slice(&b.to_le_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11],
        bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

fn builtin_http_request(
    method: &str,
    url: &str,
    body: Option<&LingVal>,
    headers: Option<&LingVal>,
) -> HashMap<String, LingVal> {
    let mut out = HashMap::new();
    let marker = "\n__LING_HTTP_STATUS__:";
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--max-time", "30", "-X", method, url, "-w", "\n__LING_HTTP_STATUS__:%{http_code}"]);

    let mut has_content_type = false;
    if let Some(LingVal::Map(hdrs)) = headers {
        for (k, v) in hdrs {
            if k.eq_ignore_ascii_case("content-type") {
                has_content_type = true;
            }
            cmd.args(["-H", &format!("{}: {}", k, v.to_display_string())]);
        }
    }

    let payload_opt: Option<String> = match body {
        None | Some(LingVal::Null) => None,
        Some(LingVal::Str(s)) => Some(s.clone()),
        Some(other) => {
            if !has_content_type {
                cmd.args(["-H", "Content-Type: application/json"]);
            }
            Some(serde_json::to_string(&ling_val_to_json(other)).unwrap_or_default())
        }
    };

    if payload_opt.is_some() {
        cmd.args(["--data-binary", "@-"]);
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    match cmd.spawn() {
        Ok(mut child) => {
            if let Some(payload) = payload_opt {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(payload.as_bytes());
                }
            }
            match child.wait_with_output() {
                Ok(output) => {
                    if !output.status.success() {
                        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
                        out.insert("状态码".into(), LingVal::Str("0".into()));
                        out.insert("正文".into(), LingVal::Str(String::new()));
                        out.insert("错误".into(), LingVal::Str(format!("HTTP 请求失败: {}", err)));
                    } else {
                        let raw = String::from_utf8_lossy(&output.stdout).to_string();
                        let (body_str, code_str) = match raw.rsplit_once(marker) {
                            Some((b, c)) => (b.to_string(), c.trim().to_string()),
                            None => (raw, "200".into()),
                        };
                        out.insert("状态码".into(), LingVal::Str(code_str));
                        out.insert("正文".into(), LingVal::Str(body_str));
                        out.insert("错误".into(), LingVal::Str(String::new()));
                    }
                }
                Err(e) => {
                    out.insert("状态码".into(), LingVal::Str("0".into()));
                    out.insert("正文".into(), LingVal::Str(String::new()));
                    out.insert("错误".into(), LingVal::Str(format!("等待 curl 失败: {}", e)));
                }
            }
        }
        Err(e) => {
            out.insert("状态码".into(), LingVal::Str("0".into()));
            out.insert("正文".into(), LingVal::Str(String::new()));
            out.insert("错误".into(), LingVal::Str(format!("启动 curl 失败: {}", e)));
        }
    }
    out
}

#[no_mangle]
pub extern "C" fn ling_rt_call_tool(name_ptr: *const u8, name_len: usize) -> i64 {
    let tool_name = unsafe { str_from_raw(name_ptr, name_len) };
    let (module_snap, args, config) = RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        let ctx = guard.as_mut().expect("runtime not initialized");
        let staged = std::mem::take(&mut ctx.staged_args);
        let vals: Vec<(Option<String>, LingVal)> = staged
            .into_iter()
            .map(|(n, h)| (n, ctx.get(h)))
            .collect();
        (ctx.module.clone(), vals, ctx.config.clone())
    });

    let (val, _) = execute_tool_sync(tool_name, &args, &module_snap, &config);
    alloc_value(val)
}

#[no_mangle]
pub extern "C" fn ling_rt_invoke_task(name_ptr: *const u8, name_len: usize) -> i64 {
    let task_name = unsafe { str_from_raw(name_ptr, name_len) };
    let (module_snap, args, config, history) = RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        let ctx = guard.as_mut().expect("runtime not initialized");
        let staged = std::mem::take(&mut ctx.staged_args);
        let vals: Vec<(Option<String>, LingVal)> = staged
            .into_iter()
            .map(|(n, h)| (n, ctx.get(h)))
            .collect();
        let hist = ctx.sessions.get(task_name).cloned().unwrap_or_default();
        (ctx.module.clone(), vals, ctx.config.clone(), hist)
    });

    let (val, _, new_turn, tokens_delta, err_opt) =
        execute_task_sync(task_name, &args, &module_snap, &config, &history);

    if let Some(err_msg) = err_opt {
        record_runtime_error(err_msg);
    }

    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some(ctx) = guard.as_mut() {
            ctx.total_tokens_used += tokens_delta;
            if let Some((user_msg, assistant_msg, max_window)) = new_turn {
                let entry = ctx.sessions.entry(task_name.to_string()).or_default();
                entry.push(user_msg);
                entry.push(assistant_msg);
                let max_msgs = max_window * 2;
                if entry.len() > max_msgs {
                    let drop_n = entry.len() - max_msgs;
                    entry.drain(0..drop_n);
                }
            }
        }
    });

    alloc_value(val)
}

#[no_mangle]
pub extern "C" fn ling_rt_par_begin() {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.parallel_jobs.clear();
            ctx.parallel_results.clear();
        }
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_par_add(kind_code: i64, name_ptr: *const u8, name_len: usize) {
    let name = unsafe { str_from_raw(name_ptr, name_len) }.to_string();
    let kind = if kind_code == 1 {
        ParallelKind::Tool
    } else {
        ParallelKind::Task
    };
    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        let ctx = guard.as_mut().expect("runtime not initialized");
        let staged = std::mem::take(&mut ctx.staged_args);
        let args: Vec<(Option<String>, LingVal)> = staged
            .into_iter()
            .map(|(n, h)| (n, ctx.get(h)))
            .collect();
        ctx.parallel_jobs.push(ParallelJob { kind, name, args });
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_par_exec() {
    let (jobs, module_snap, config) = RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        let ctx = guard.as_mut().expect("runtime not initialized");
        let jobs = std::mem::take(&mut ctx.parallel_jobs);
        (jobs, ctx.module.clone(), ctx.config.clone())
    });

    if jobs.is_empty() {
        return;
    }

    let job_count = jobs.len();
    let wall_start = Instant::now();

    let outputs: Vec<(LingVal, u128)> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(job_count);
        for job in &jobs {
            let m = &module_snap;
            let cfg = &config;
            handles.push(scope.spawn(move || match job.kind {
                ParallelKind::Task => {
                    let (v, ms, _, _, _) = execute_task_sync(&job.name, &job.args, m, cfg, &[]);
                    (v, ms)
                }
                ParallelKind::Tool => execute_tool_sync(&job.name, &job.args, m, cfg),
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or((LingVal::Null, 0)))
            .collect()
    });

    let wall_ms = wall_start.elapsed().as_millis();
    let sum_ms: u128 = outputs.iter().map(|(_, ms)| *ms).sum();

    if config.trace {
        let speedup = if wall_ms > 0 {
            sum_ms as f64 / wall_ms as f64
        } else {
            1.0
        };
        eprintln!(
            "\n[Trace][并行扇出] {} 个分支多线程并发完成 | 实际耗时 {}ms（串行累计 {}ms，加速 {:.2}x）",
            job_count, wall_ms, sum_ms, speedup
        );
    }

    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        let ctx = guard.as_mut().expect("runtime not initialized");
        ctx.parallel_results = outputs
            .into_iter()
            .map(|(val, _)| ctx.alloc(val))
            .collect();
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_par_take(idx: i64) -> i64 {
    RT_CTX.with(|cell| {
        let guard = cell.borrow();
        guard
            .as_ref()
            .and_then(|ctx| ctx.parallel_results.get(idx as usize).copied())
            .unwrap_or(0)
    })
}

/// 动态列表/映射多线程限流并发批处理（对应 `并行 遍历 ... 限流 N ｛ ... ｝`）
/// 严格按原输入顺序收集结果列表，并汇总所有工作线程消耗的 Token 与运行错误。
#[no_mangle]
pub extern "C" fn ling_rt_par_map(
    fn_ptr: *const u8,
    iterable_h: i64,
    concurrency_h: i64,
    captures_h: i64,
    has_kv: i64,
) -> i64 {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    let (iter_val, conc_val, caps_val, module_snap, config) = RT_CTX.with(|cell| {
        let guard = cell.borrow();
        let ctx = guard.as_ref().expect("runtime not initialized");
        (
            ctx.get(iterable_h),
            ctx.get(concurrency_h),
            ctx.get(captures_h),
            ctx.module.clone(),
            ctx.config.clone(),
        )
    });

    let items: Vec<(LingVal, LingVal)> = match iter_val {
        LingVal::List(list) => list
            .into_iter()
            .enumerate()
            .map(|(idx, v)| {
                if has_kv != 0 {
                    (LingVal::Int(idx as i64), v)
                } else {
                    (v, LingVal::Null)
                }
            })
            .collect(),
        LingVal::Map(m) => {
            let mut keys: Vec<String> = m.keys().cloned().collect();
            keys.sort();
            keys.into_iter()
                .map(|k| {
                    let v = m.get(&k).cloned().unwrap_or(LingVal::Null);
                    if has_kv != 0 {
                        (LingVal::Str(k), v)
                    } else {
                        (LingVal::Str(k), LingVal::Null)
                    }
                })
                .collect()
        }
        _ => Vec::new(),
    };

    if items.is_empty() {
        return alloc_value(LingVal::List(Vec::new()));
    }

    let limit = match conc_val {
        LingVal::Int(n) if n > 0 => (n as usize).clamp(1, 64),
        _ => 4,
    };
    let worker_count = limit.min(items.len()).max(1);
    let fn_addr = fn_ptr as usize;
    let total = items.len();
    let wall_start = Instant::now();

    let next_idx = AtomicUsize::new(0);
    let results: Mutex<Vec<LingVal>> = Mutex::new(vec![LingVal::Null; total]);
    let worker_tokens: Mutex<u64> = Mutex::new(0);
    let worker_errors: Mutex<Vec<String>> = Mutex::new(Vec::new());

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let items_ref = &items;
            let caps_ref = &caps_val;
            let mod_ref = &module_snap;
            let cfg_ref = &config;
            let next_ref = &next_idx;
            let res_ref = &results;
            let tok_ref = &worker_tokens;
            let err_ref = &worker_errors;

            scope.spawn(move || {
                init_runtime(mod_ref.clone(), cfg_ref.clone());
                let body_fn: extern "C" fn(i64, i64, i64) -> i64 =
                    unsafe { std::mem::transmute(fn_addr) };
                loop {
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= total {
                        break;
                    }
                    let (ref k_val, ref v_val) = items_ref[idx];
                    let k_h = alloc_value(k_val.clone());
                    let v_h = alloc_value(v_val.clone());
                    let c_h = alloc_value(caps_ref.clone());

                    let out_h = body_fn(k_h, v_h, c_h);
                    let out_val = read_value(out_h);

                    let maybe_err = RT_CTX.with(|cell| {
                        cell.borrow_mut()
                            .as_mut()
                            .and_then(|c| c.last_error.take())
                    });
                    if let Some(e) = maybe_err {
                        if let Ok(mut errs) = err_ref.lock() {
                            errs.push(e);
                        }
                    }
                    if let Ok(mut slot) = res_ref.lock() {
                        slot[idx] = out_val;
                    }
                    reset_heap_epoch();
                }

                let t = get_total_tokens_used();
                if let Ok(mut sum) = tok_ref.lock() {
                    *sum += t;
                }
            });
        }
    });

    let added_tokens = worker_tokens.into_inner().unwrap_or(0);
    let collected_errors = worker_errors.into_inner().unwrap_or_default();
    let final_list = results.into_inner().unwrap_or_default();

    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.total_tokens_used += added_tokens;
        }
    });
    for e in collected_errors {
        record_runtime_error(e);
    }

    if config.trace {
        eprintln!(
            "\n[Trace][并行遍历] 共 {} 项 | 并发限流 {} | 实际耗时 {}ms",
            total,
            worker_count,
            wall_start.elapsed().as_millis()
        );
    }

    alloc_value(LingVal::List(final_list))
}

#[no_mangle]
pub extern "C" fn ling_rt_semantic_check(
    target: i64,
    cond_ptr: *const u8,
    cond_len: usize,
) -> i64 {
    let text = read_value(target).to_display_string();
    let cond = unsafe { str_from_raw(cond_ptr, cond_len) };
    let (module_snap, config) = RT_CTX.with(|cell| {
        let guard = cell.borrow();
        let ctx = guard.as_ref().expect("runtime not initialized");
        (ctx.module.clone(), ctx.config.clone())
    });

    let matched = if config.mock_mode {
        mock_semantic_eval(&text, cond)
    } else {
        let sys = "你是严谨的语义判定器。根据给定条件判断目标文本是否满足条件，只能输出 true 或 false。";
        let user = format!("判定条件：{}\n目标文本：{}", cond, text);
        let dummy_task = TaskMeta {
            name: "若语义".into(),
            params: vec![],
            param_types: vec![],
            ret_ty: TypeExpr::Bool,
            use_target: None,
            role: None,
            prompt: String::new(),
            allowed_tools: vec![],
            confirm_tools: vec![],
            max_steps: 1,
            max_tokens: None,
            session_window: 1,
            stream: false,
            session: false,
            retries: 1,
        };
        let msgs = vec![
            json!({"role": "system", "content": sys}),
            json!({"role": "user", "content": user}),
        ];
        match call_llm_messages(&dummy_task, &module_snap, &msgs, None, false, config.use_cache) {
            Ok(resp) => parse_and_align(&resp.content, &SapType::Bool)
                .ok()
                .and_then(|o| o.value.as_bool())
                .unwrap_or_else(|| mock_semantic_eval(&text, cond)),
            Err(_) => mock_semantic_eval(&text, cond),
        }
    };

    if config.trace {
        eprintln!(
            "[Trace][若语义] 模式={} | 条件=\"{}\" | 文本=\"{}\" => {}",
            if config.mock_mode { "Mock" } else { "Live API" },
            cond,
            text.chars().take(40).collect::<String>(),
            if matched { "真" } else { "假" }
        );
    }
    alloc_value(LingVal::Bool(matched))
}

#[no_mangle]
pub extern "C" fn ling_rt_assert(cond: i64, msg_ptr: *const u8, msg_len: usize) {
    let ok = read_value(cond).is_truthy();
    if !ok {
        let msg = unsafe { str_from_raw(msg_ptr, msg_len) }.to_string();
        RT_CTX.with(|cell| {
            if let Some(ctx) = cell.borrow_mut().as_mut() {
                ctx.assertion_failures.push(msg);
            }
        });
    }
}

// ============================================================
// 外部工具与标准 MCP (JSON-RPC over stdio) 执行引擎
// ============================================================

fn execute_tool_sync(
    tool_name: &str,
    args: &[(Option<String>, LingVal)],
    module: &MirModule,
    config: &RuntimeConfig,
) -> (LingVal, u128) {
    let started = Instant::now();
    let Some(tool) = module.tools.get(tool_name) else {
        eprintln!("[运行时错误] 找不到已声明的工具 '{}'", tool_name);
        return (LingVal::Null, 0);
    };

    let mut payload = Map::new();
    let mut pos_vals = Vec::new();
    for (idx, (arg_name, val)) in args.iter().enumerate() {
        let key = arg_name
            .clone()
            .or_else(|| tool.params.get(idx).cloned())
            .unwrap_or_else(|| format!("arg{}", idx));
        let jv = ling_val_to_json(val);
        payload.insert(key, jv.clone());
        pos_vals.push(jv);
    }

    // 1. 标准 MCP 协议客户端（支持 mcp:<cmd> / mcp+stdio://<cmd> / mcp+http(s)://<url>[#远端工具名]）
    if mcp::is_mcp_source(&tool.source) {
        let args_obj = Value::Object(payload);
        match mcp::call_mcp_from_tool_source(&tool.source, tool_name, &args_obj) {
            Ok(raw_out) => {
                let elapsed = started.elapsed().as_millis();
                let val = parse_tool_output(&raw_out, tool, &module.structs, config.trace, elapsed);
                return (val, elapsed);
            }
            Err(e) => {
                record_runtime_error(format!("MCP 工具 '{}' 调用失败: {}", tool_name, e));
                return (LingVal::Null, started.elapsed().as_millis());
            }
        }
    }

    payload.insert("_args".into(), Value::Array(pos_vals));
    let payload_json = Value::Object(payload).to_string();

    let resolved_path = resolve_tool_path(&tool.source);
    if resolved_path.is_none() && !tool.source.starts_with("cmd:") {
        if config.mock_mode {
            let elapsed = started.elapsed().as_millis();
            let summary = format!(
                "工具[{}]模拟返回: 参数({})状态正常",
                tool_name,
                args.iter()
                    .map(|(_, v)| v.to_display_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            return (LingVal::Str(summary), elapsed);
        }
        eprintln!(
            "[运行时错误] 工具 '{}' 指向的外部脚本 '{}' 不存在",
            tool_name, tool.source
        );
        return (LingVal::Null, started.elapsed().as_millis());
    }

    let raw_out = match run_external_tool_process(tool, resolved_path.as_deref(), &payload_json) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[运行时错误] 执行工具 '{}' 失败: {}", tool_name, e);
            return (LingVal::Null, started.elapsed().as_millis());
        }
    };

    let elapsed = started.elapsed().as_millis();
    let val = parse_tool_output(&raw_out, tool, &module.structs, config.trace, elapsed);
    (val, elapsed)
}

pub(crate) fn resolve_tool_path(source: &str) -> Option<String> {
    let p = Path::new(source);
    if p.exists() {
        return Some(p.to_string_lossy().into_owned());
    }
    let parent_p = Path::new("..").join(source);
    if parent_p.exists() {
        return Some(parent_p.to_string_lossy().into_owned());
    }
    let in_examples = Path::new("examples").join(source);
    if in_examples.exists() {
        return Some(in_examples.to_string_lossy().into_owned());
    }
    let in_parent_examples = Path::new("../examples").join(source);
    if in_parent_examples.exists() {
        return Some(in_parent_examples.to_string_lossy().into_owned());
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for base in [Some(dir), dir.parent()] {
                if let Some(b) = base {
                    let c1 = b.join(source);
                    if c1.exists() {
                        return Some(c1.to_string_lossy().into_owned());
                    }
                    let c2 = b.join("examples").join(source);
                    if c2.exists() {
                        return Some(c2.to_string_lossy().into_owned());
                    }
                }
            }
        }
    }
    None
}

fn run_external_tool_process(
    tool: &ToolMeta,
    resolved_path: Option<&str>,
    payload_json: &str,
) -> Result<String, String> {
    let mut cmd = if let Some(raw_cmd) = tool.source.strip_prefix("cmd:") {
        if cfg!(target_os = "windows") {
            let mut c = Command::new("cmd");
            c.args(["/C", raw_cmd.trim()]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", raw_cmd.trim()]);
            c
        }
    } else {
        let path_str = resolved_path.ok_or_else(|| format!("脚本路径 '{}' 不存在", tool.source))?;
        let ext = Path::new(path_str)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        match ext.as_str() {
            "py" => {
                let mut c = Command::new("python");
                c.arg(path_str);
                c.env("PYTHONUTF8", "1");
                c.env("PYTHONIOENCODING", "utf-8");
                c
            }
            "js" | "mjs" | "cjs" => {
                let mut c = Command::new("node");
                c.arg(path_str);
                c
            }
            "ps1" => {
                let mut c = Command::new("powershell");
                c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path_str]);
                c
            }
            "bat" | "cmd" => {
                let mut c = Command::new("cmd");
                c.args(["/C", path_str]);
                c
            }
            _ => Command::new(path_str),
        }
    };

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动外部工具进程失败: {}", e))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(payload_json.as_bytes())
            .map_err(|e| format!("向工具 stdin 写入 JSON 失败: {}", e))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("等待外部工具退出失败: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "退出码 {:?}，stderr: {}",
            output.status.code(),
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn parse_tool_output(
    raw_out: &str,
    tool: &ToolMeta,
    structs: &HashMap<String, StructMeta>,
    trace: bool,
    elapsed_ms: u128,
) -> LingVal {
    let val = match &tool.ret_ty {
        Some(ty) if !matches!(ty, TypeExpr::Text) => {
            let sap_schema = type_to_sap(ty, structs);
            let struct_name = match ty {
                TypeExpr::Named(n) => Some(n.as_str()),
                _ => None,
            };
            match parse_and_align(raw_out, &sap_schema) {
                Ok(sap_out) => LingVal::from_json(&sap_out.value, struct_name),
                Err(e) => {
                    eprintln!(
                        "[运行时警告] 工具 '{}' 输出未能按目标类型解析（{}），已回退为原始文本",
                        tool.name, e
                    );
                    LingVal::Str(raw_out.to_string())
                }
            }
        }
        _ => LingVal::Str(raw_out.to_string()),
    };

    if trace {
        eprintln!(
            "[Trace][工具: {}] 来源={} | 耗时 {}ms => {}",
            tool.name,
            tool.source,
            elapsed_ms,
            val.to_display_string()
        );
    }
    val
}

fn ling_val_to_json(val: &LingVal) -> Value {
    match val {
        LingVal::Null => Value::Null,
        LingVal::Bool(b) => Value::Bool(*b),
        LingVal::Int(i) => json!(i),
        LingVal::Float(f) => json!(f),
        LingVal::Str(s) => Value::String(s.clone()),
        LingVal::List(items) => Value::Array(items.iter().map(ling_val_to_json).collect()),
        LingVal::Map(map) => {
            let mut m = Map::new();
            for (k, v) in map {
                m.insert(k.clone(), ling_val_to_json(v));
            }
            Value::Object(m)
        }
        LingVal::Struct { fields, .. } => {
            let mut m = Map::new();
            for (k, v) in fields {
                m.insert(k.clone(), ling_val_to_json(v));
            }
            Value::Object(m)
        }
    }
}

// ============================================================
// 任务推理核心：ReAct 自主工具调用 + 多模态 + 会话记忆 + 流式 + 缓存 + SAP
// ============================================================

fn execute_task_sync(
    task_name: &str,
    args: &[(Option<String>, LingVal)],
    module: &MirModule,
    config: &RuntimeConfig,
    session_history: &[Value],
) -> (LingVal, u128, Option<(Value, Value, usize)>, u64, Option<String>) {
    let started = Instant::now();
    let Some(task) = module.tasks.get(task_name) else {
        return (
            LingVal::Null,
            0,
            None,
            0,
            Some(format!("找不到任务 '{}'", task_name)),
        );
    };

    let mut vars: HashMap<String, String> = HashMap::new();
    let mut image_urls: Vec<String> = Vec::new();
    for (idx, (arg_name, val)) in args.iter().enumerate() {
        let key = arg_name
            .clone()
            .or_else(|| task.params.get(idx).cloned())
            .unwrap_or_else(|| format!("arg{}", idx));
        let p_ty = task.param_types.get(idx);
        let raw_str = val.to_display_string();
        match p_ty {
            Some(TypeExpr::Image) => {
                if let Some(data_url) = encode_image_arg(&raw_str) {
                    image_urls.push(data_url);
                    vars.insert(key, format!("[已附加图片: {}]", raw_str));
                } else {
                    vars.insert(key, raw_str);
                }
            }
            Some(TypeExpr::File) => {
                let content = std::fs::read_to_string(&raw_str).unwrap_or(raw_str);
                vars.insert(key, content);
            }
            _ => {
                vars.insert(key, raw_str);
            }
        }
    }

    let rendered_prompt = render_template(&task.prompt, &vars);
    let sap_schema = type_to_sap(&task.ret_ty, &module.structs);
    let schema_hint = render_schema_hint(&sap_schema);
    let system_msg = match &task.role {
        Some(role) => format!("{}\n\n{}", role, schema_hint),
        None => schema_hint,
    };

    let want_stream = (task.stream || config.stream) && task.allowed_tools.is_empty();

    if config.trace {
        eprintln!(
            "\n[Trace][任务: {}] 模式={}{}{}{}\n  System: {}\n  Prompt: {}",
            task.name,
            if config.mock_mode { "Mock" } else { "Live API" },
            if !task.allowed_tools.is_empty() {
                format!(" | Agent工具={:?}", task.allowed_tools)
            } else {
                String::new()
            },
            if want_stream { " | 流式" } else { "" },
            if task.session {
                format!(" | 多轮会话(窗口={})", task.session_window)
            } else {
                String::new()
            },
            system_msg.lines().next().unwrap_or(""),
            rendered_prompt.replace('\n', " ")
        );
    }

    let expected_struct_name = match &task.ret_ty {
        TypeExpr::Named(n) => Some(n.as_str()),
        _ => None,
    };

    let (tools_schema, wire_to_tool) =
        build_openai_tools_schema(&task.allowed_tools, &module.tools);

    let max_attempts = if config.mock_mode {
        1
    } else {
        (task.retries + 1).max(1)
    };
    let mut current_prompt = rendered_prompt.clone();
    let mut result_val = LingVal::Null;
    let mut session_pair: Option<(Value, Value, usize)> = None;
    let mut tokens_sum = 0u64;
    let mut last_err: Option<String> = None;

    for attempt in 1..=max_attempts {
        let user_msg = build_user_message(&current_prompt, &image_urls);
        let mut messages = vec![json!({"role": "system", "content": system_msg})];
        if task.session {
            messages.extend(session_history.iter().cloned());
        }
        messages.push(user_msg.clone());

        let (raw_output, usage_info, used_model, from_cache) = if config.mock_mode {
            (
                mock_llm_response(task, &current_prompt, &sap_schema),
                None,
                "mock".to_string(),
                false,
            )
        } else {
            let mut final_resp: Option<LlmCallResult> = None;
            let max_react = task.max_steps.max(1);
            for react_step in 0..max_react {
                if let Some(budget) = task.max_tokens {
                    if tokens_sum >= budget {
                        last_err = Some(format!(
                            "任务 '{}' 已达 Token 预算上限 ({}/{})",
                            task.name, tokens_sum, budget
                        ));
                        break;
                    }
                }
                let res = call_llm_messages_with_schema(
                    task,
                    module,
                    &messages,
                    tools_schema.as_ref(),
                    want_stream && react_step == 0,
                    config.use_cache && tools_schema.is_none(),
                    Some(&sap_schema),
                );
                match res {
                    Ok(resp) => {
                        if let Some((p, c)) = resp.usage {
                            tokens_sum += p + c;
                        }
                        if !resp.tool_calls.is_empty() {
                            if config.trace {
                                eprintln!(
                                    "  [Trace][Agent ReAct 第{}/{}轮] 模型自主决定调用 {} 个工具",
                                    react_step + 1,
                                    max_react,
                                    resp.tool_calls.len()
                                );
                            }
                            messages.push(json!({
                                "role": "assistant",
                                "content": resp.content,
                                "tool_calls": resp.raw_tool_calls
                            }));
                            for tc in &resp.tool_calls {
                                let real_name = wire_to_tool
                                    .get(&tc.name)
                                    .map(|s| s.as_str())
                                    .unwrap_or(tc.name.as_str());

                                // 高危工具人工二次确认护栏
                                if task.confirm_tools.iter().any(|c| c == real_name) {
                                    print!(
                                        "\n[安全确认] Agent 请求执行敏感工具 '{}'({})，是否允许？(y/N): ",
                                        real_name, tc.arguments_json
                                    );
                                    let _ = io::stdout().flush();
                                    let mut ans = String::new();
                                    let _ = io::stdin().read_line(&mut ans);
                                    if !matches!(ans.trim().to_lowercase().as_str(), "y" | "yes" | "是")
                                    {
                                        messages.push(json!({
                                            "role": "tool",
                                            "tool_call_id": tc.id,
                                            "content": "用户已拒绝执行该敏感工具"
                                        }));
                                        continue;
                                    }
                                }

                                let tool_args = json_to_tool_args(&tc.arguments_json);
                                let (tval, _) =
                                    execute_tool_sync(real_name, &tool_args, module, config);
                                messages.push(json!({
                                    "role": "tool",
                                    "tool_call_id": tc.id,
                                    "content": tval.to_display_string()
                                }));
                            }
                            continue;
                        }
                        final_resp = Some(resp);
                        break;
                    }
                    Err(err) => {
                        last_err = Some(format!("任务 '{}' 真实 API 调用失败: {}", task.name, err));
                        break;
                    }
                }
            }
            match final_resp {
                Some(r) => (r.content, r.usage, r.model_used, r.from_cache),
                None => break,
            }
        };

        match parse_and_align(&raw_output, &sap_schema) {
            Ok(sap_out) => {
                let elapsed = started.elapsed().as_millis();
                if config.trace {
                    if let Some(think) = &sap_out.thinking {
                        eprintln!("  [Trace][思考过程已剥离] {}", think);
                    }
                    for w in &sap_out.warnings {
                        eprintln!("  [Trace][SAP修复] {}", w);
                    }
                    let token_str = if from_cache {
                        " | [命中本地缓存 0 Tokens]".to_string()
                    } else {
                        usage_info
                            .map(|(p, c)| format!(" | Tokens: in={} out={}", p, c))
                            .unwrap_or_default()
                    };
                    eprintln!(
                        "  [Trace][结果] 模型={} | 第{}次尝试 | 耗时 {}ms{} => {}",
                        used_model, attempt, elapsed, token_str, sap_out.value
                    );
                }
                result_val = LingVal::from_json(&sap_out.value, expected_struct_name);
                last_err = None;
                if task.session {
                    session_pair = Some((
                        user_msg,
                        json!({"role": "assistant", "content": raw_output}),
                        task.session_window,
                    ));
                }
                break;
            }
            Err(err) => {
                if attempt < max_attempts {
                    if config.trace {
                        eprintln!(
                            "  [Trace][SAP自愈重试 {}/{}] 校验失败: {}，正构造纠错提示词重试...",
                            attempt, max_attempts, err
                        );
                    }
                    current_prompt = format!(
                        "{}\n\n你上一次的输出校验失败，错误原因：{}\n请修正上述错误，严格按要求的 JSON 结构重新输出。",
                        rendered_prompt, err.message
                    );
                } else {
                    last_err = Some(format!(
                        "任务 '{}' 在 {} 次尝试后 SAP 解析仍失败: {}",
                        task.name, max_attempts, err
                    ));
                }
            }
        }
    }

    (
        result_val,
        started.elapsed().as_millis(),
        session_pair,
        tokens_sum,
        last_err,
    )
}

fn build_user_message(prompt: &str, image_urls: &[String]) -> Value {
    if image_urls.is_empty() {
        return json!({"role": "user", "content": prompt});
    }
    let mut parts = vec![json!({"type": "text", "text": prompt})];
    for url in image_urls {
        parts.push(json!({
            "type": "image_url",
            "image_url": { "url": url }
        }));
    }
    json!({"role": "user", "content": parts})
}

fn encode_image_arg(path_or_url: &str) -> Option<String> {
    if path_or_url.starts_with("http://")
        || path_or_url.starts_with("https://")
        || path_or_url.starts_with("data:image/")
    {
        return Some(path_or_url.to_string());
    }
    let bytes = std::fs::read(path_or_url).ok()?;
    let mime = match Path::new(path_or_url)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/png",
    };
    Some(format!("data:{};base64,{}", mime, base64_encode(&bytes)))
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn build_openai_tools_schema(
    allowed: &[String],
    tools: &HashMap<String, ToolMeta>,
) -> (Option<Value>, HashMap<String, String>) {
    let mut wire_map = HashMap::new();
    if allowed.is_empty() {
        return (None, wire_map);
    }
    let mut list = Vec::new();
    for (idx, name) in allowed.iter().enumerate() {
        if let Some(t) = tools.get(name) {
            let wire_name = if t
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                t.name.clone()
            } else {
                format!("ling_tool_{}", idx)
            };
            wire_map.insert(wire_name.clone(), t.name.clone());

            let mut props = Map::new();
            for (pidx, pname) in t.params.iter().enumerate() {
                let json_ty = match t.param_types.get(pidx) {
                    Some(TypeExpr::Int | TypeExpr::IntRange { .. }) => "integer",
                    Some(TypeExpr::Float) => "number",
                    Some(TypeExpr::Bool) => "boolean",
                    _ => "string",
                };
                props.insert(pname.clone(), json!({"type": json_ty}));
            }
            let desc = format!(
                "[{}] {}",
                t.name,
                t.doc
                    .clone()
                    .unwrap_or_else(|| format!("调用工具 {}", t.name))
            );
            list.push(json!({
                "type": "function",
                "function": {
                    "name": wire_name,
                    "description": desc,
                    "parameters": {
                        "type": "object",
                        "properties": props,
                        "required": t.params
                    }
                }
            }));
        }
    }
    if list.is_empty() {
        (None, wire_map)
    } else {
        (Some(Value::Array(list)), wire_map)
    }
}

fn json_to_tool_args(args_str: &str) -> Vec<(Option<String>, LingVal)> {
    let Ok(val) = serde_json::from_str::<Value>(args_str) else {
        return vec![(None, LingVal::Str(args_str.to_string()))];
    };
    if let Some(obj) = val.as_object() {
        obj.iter()
            .map(|(k, v)| (Some(k.clone()), LingVal::from_json(v, None)))
            .collect()
    } else {
        vec![(None, LingVal::from_json(&val, None))]
    }
}

struct ParsedToolCall {
    id: String,
    name: String,
    arguments_json: String,
}

struct LlmCallResult {
    content: String,
    usage: Option<(u64, u64)>,
    model_used: String,
    tool_calls: Vec<ParsedToolCall>,
    raw_tool_calls: Value,
    from_cache: bool,
}

fn call_llm_messages(
    task: &TaskMeta,
    module: &MirModule,
    messages: &[Value],
    tools_schema: Option<&Value>,
    stream: bool,
    use_cache: bool,
) -> Result<LlmCallResult, String> {
    call_llm_messages_with_schema(task, module, messages, tools_schema, stream, use_cache, None)
}

fn call_llm_messages_with_schema(
    task: &TaskMeta,
    module: &MirModule,
    messages: &[Value],
    tools_schema: Option<&Value>,
    stream: bool,
    use_cache: bool,
    partial_schema: Option<&SapType>,
) -> Result<LlmCallResult, String> {
    let (mut candidate_models, timeout_secs) = match &task.use_target {
        Some(target) => {
            if let Some(p) = module.policies.get(target) {
                let list: Vec<ModelMeta> = p
                    .order
                    .iter()
                    .filter_map(|m| module.models.get(m).cloned())
                    .collect();
                (list, p.timeout_secs)
            } else if let Some(m) = module.models.get(target) {
                (vec![m.clone()], 30)
            } else {
                (Vec::new(), 30)
            }
        }
        None => (module.models.values().cloned().collect(), 30),
    };

    if let Ok(env_key) = std::env::var("LING_API_KEY") {
        if !env_key.trim().is_empty() {
            candidate_models.push(ModelMeta {
                name: "env-default".into(),
                driver: "openai-compatible".into(),
                base_url: std::env::var("LING_BASE_URL")
                    .unwrap_or_else(|_| "https://api.deepseek.com/v1".into()),
                model_name: std::env::var("LING_MODEL")
                    .unwrap_or_else(|_| "deepseek-chat".into()),
                api_key_env: None,
                api_key_literal: Some(env_key),
                temperature: Some(0.2),
            });
        }
    }

    if candidate_models.is_empty() {
        return Err("未配置可用模型（请在 .ling 中定义模型或在 .env 中设置 LING_API_KEY）".into());
    }

    let mut last_err = String::new();
    for m in candidate_models {
        let api_key = m
            .api_key_literal
            .clone()
            .or_else(|| m.api_key_env.as_deref().and_then(|k| std::env::var(k).ok()))
            .unwrap_or_default();
        let is_local = m.base_url.contains("localhost") || m.base_url.contains("127.0.0.1");
        if api_key.is_empty() && !is_local {
            last_err = format!("模型 '{}' 缺少 API 密钥", m.name);
            continue;
        }

        let mut body = json!({
            "model": m.model_name,
            "temperature": m.temperature.unwrap_or(0.2),
            "messages": messages,
            "stream": stream
        });
        if let Some(tools) = tools_schema {
            body["tools"] = tools.clone();
        }
        let body_str = body.to_string();

        // 本地缓存检查（--cache）
        if use_cache {
            if let Some(cached) = cache_get(&m.model_name, &body_str) {
                if stream {
                    println!("{}", cached);
                }
                return Ok(LlmCallResult {
                    content: cached,
                    usage: None,
                    model_used: m.model_name,
                    tool_calls: Vec::new(),
                    raw_tool_calls: Value::Null,
                    from_cache: true,
                });
            }
        }

        let url = format!("{}/chat/completions", m.base_url.trim_end_matches('/'));

        if stream {
            match post_json_sse_stream(&url, &api_key, &body_str, timeout_secs, partial_schema) {
                Ok(full_text) => {
                    if use_cache {
                        cache_put(&m.model_name, &body_str, &full_text);
                    }
                    return Ok(LlmCallResult {
                        content: full_text,
                        usage: None,
                        model_used: m.model_name,
                        tool_calls: Vec::new(),
                        raw_tool_calls: Value::Null,
                        from_cache: false,
                    });
                }
                Err(e) => {
                    last_err = format!("流式请求模型 '{}' 失败: {}", m.name, e);
                    continue;
                }
            }
        }

        let mut resp_result = Err(String::new());
        for net_try in 0..3 {
            resp_result = post_json_https(&url, &api_key, &body_str, timeout_secs);
            if resp_result.is_ok() {
                break;
            }
            if net_try < 2 {
                std::thread::sleep(std::time::Duration::from_millis(300 * (net_try + 1)));
            }
        }

        match resp_result {
            Ok(resp_text) => {
                let v: Value = serde_json::from_str(&resp_text)
                    .map_err(|e| format!("响应 JSON 解析失败: {}", e))?;
                let msg = &v["choices"][0]["message"];
                let content = msg["content"].as_str().unwrap_or("").to_string();
                let mut tool_calls = Vec::new();
                let raw_tcs = msg["tool_calls"].clone();
                if let Some(arr) = raw_tcs.as_array() {
                    for tc in arr {
                        let id = tc["id"].as_str().unwrap_or("call_0").to_string();
                        let name = tc["function"]["name"].as_str().unwrap_or("").to_string();
                        let arguments_json = tc["function"]["arguments"]
                            .as_str()
                            .unwrap_or("{}")
                            .to_string();
                        if !name.is_empty() {
                            tool_calls.push(ParsedToolCall {
                                id,
                                name,
                                arguments_json,
                            });
                        }
                    }
                }
                let usage = match (
                    v["usage"]["prompt_tokens"].as_u64(),
                    v["usage"]["completion_tokens"].as_u64(),
                ) {
                    (Some(p), Some(c)) => Some((p, c)),
                    _ => None,
                };
                if use_cache && tool_calls.is_empty() && !content.is_empty() {
                    cache_put(&m.model_name, &body_str, &content);
                }
                return Ok(LlmCallResult {
                    content,
                    usage,
                    model_used: m.model_name,
                    tool_calls,
                    raw_tool_calls: raw_tcs,
                    from_cache: false,
                });
            }
            Err(e) => {
                last_err = format!("请求模型 '{}' 失败: {}", m.name, e);
            }
        }
    }
    Err(last_err)
}

fn fnv1a_64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn cache_path(model: &str, body: &str) -> PathBuf {
    let key = format!("{}::{}", model, body);
    let h = fnv1a_64(key.as_bytes());
    PathBuf::from(".ling-cache").join(format!("{:016x}.txt", h))
}

fn cache_get(model: &str, body: &str) -> Option<String> {
    std::fs::read_to_string(cache_path(model, body)).ok()
}

fn cache_put(model: &str, body: &str, content: &str) {
    let _ = std::fs::create_dir_all(".ling-cache");
    let _ = std::fs::write(cache_path(model, body), content);
}

fn post_json_https(
    url: &str,
    api_key: &str,
    body_json: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let mut child = Command::new("curl")
        .args([
            "-sS",
            "--fail-with-body",
            "--max-time",
            &timeout_secs.to_string(),
            "-X",
            "POST",
            url,
            "-H",
            "Content-Type: application/json",
            "-H",
            &format!("Authorization: Bearer {}", api_key),
            "--data-binary",
            "@-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动 curl 失败: {}", e))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body_json.as_bytes())
            .map_err(|e| format!("写入请求体失败: {}", e))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("等待 curl 响应失败: {}", e))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        Err(format!("HTTP 请求错误: {} {}", stderr.trim(), stdout.trim()))
    }
}

/// 真实 SSE 流式输出（文本模式逐字打印；结构体模式触发 Partial SAP 增量字段预览）
fn post_json_sse_stream(
    url: &str,
    api_key: &str,
    body_json: &str,
    timeout_secs: u64,
    partial_schema: Option<&SapType>,
) -> Result<String, String> {
    let mut child = Command::new("curl")
        .args([
            "-sS",
            "-N",
            "--no-buffer",
            "--max-time",
            &timeout_secs.to_string(),
            "-X",
            "POST",
            url,
            "-H",
            "Content-Type: application/json",
            "-H",
            &format!("Authorization: Bearer {}", api_key),
            "--data-binary",
            "@-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动流式 curl 失败: {}", e))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body_json.as_bytes())
            .map_err(|e| format!("写入请求体失败: {}", e))?;
    }

    let stdout = child.stdout.take().ok_or("无法获取 curl stdout")?;
    let reader = BufReader::new(stdout);
    let mut full = String::new();
    let mut printed_any = false;
    let is_struct_stream = matches!(partial_schema, Some(SapType::Struct(_)));
    let mut last_partial_preview = String::new();

    for line_res in reader.lines() {
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if let Some(data) = trimmed.strip_prefix("data:") {
            let payload = data.trim();
            if payload == "[DONE]" {
                break;
            }
            if let Ok(v) = serde_json::from_str::<Value>(payload) {
                if let Some(delta) = v["choices"][0]["delta"]["content"].as_str() {
                    if !delta.is_empty() {
                        full.push_str(delta);
                        if is_struct_stream {
                            if let Some(sch) = partial_schema {
                                if let Some(partial_val) = parse_partial(&full, sch) {
                                    let snap = partial_val.to_string();
                                    if snap != last_partial_preview {
                                        eprintln!("  [流式部分对象] {}", snap);
                                        last_partial_preview = snap;
                                    }
                                }
                            }
                        } else if !emit_stream_delta(delta) {
                            print!("{}", delta);
                            let _ = io::stdout().flush();
                            printed_any = true;
                        }
                    }
                }
            }
        }
    }
    if printed_any {
        println!();
    }
    let _ = child.wait();
    if full.is_empty() {
        Err("流式响应为空".into())
    } else {
        Ok(full)
    }
}

fn render_template(tpl: &str, vars: &HashMap<String, String>) -> String {
    let mut out = tpl.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("｛｛{}｝｝", k), v);
        out = out.replace(&format!("【【{}】】", k), v);
    }
    out
}

fn type_to_sap(ty: &TypeExpr, structs: &HashMap<String, StructMeta>) -> SapType {
    match ty {
        TypeExpr::Void => SapType::Optional(Box::new(SapType::Text)),
        TypeExpr::Text | TypeExpr::Image | TypeExpr::File => SapType::Text,
        TypeExpr::Int => SapType::Int,
        TypeExpr::Float => SapType::Float,
        TypeExpr::Bool => SapType::Bool,
        TypeExpr::IntRange { min, max } => SapType::IntRange {
            min: *min,
            max: *max,
        },
        TypeExpr::Literal(s) => SapType::Enum(vec![s.clone()]),
        TypeExpr::List(inner) => SapType::List(Box::new(type_to_sap(inner, structs))),
        TypeExpr::Map(_, _) => SapType::Text,
        TypeExpr::Optional(inner) => SapType::Optional(Box::new(type_to_sap(inner, structs))),
        TypeExpr::Union(items) => {
            let mut lits = Vec::new();
            for it in items {
                if let TypeExpr::Literal(s) = it {
                    lits.push(s.clone());
                }
            }
            if !lits.is_empty() {
                SapType::Enum(lits)
            } else {
                SapType::Text
            }
        }
        TypeExpr::Named(name) => {
            if let Some(s) = structs.get(name) {
                SapType::Struct(SapStruct {
                    name: s.name.clone(),
                    fields: s
                        .fields
                        .iter()
                        .map(|f| SapField {
                            name: f.name.clone(),
                            doc: f.doc.clone(),
                            ty: type_to_sap(&f.ty, structs),
                        })
                        .collect(),
                })
            } else {
                SapType::Text
            }
        }
    }
}

fn mock_llm_response(task: &TaskMeta, prompt: &str, schema: &SapType) -> String {
    match schema {
        SapType::Struct(s) => {
            let mut entries = Vec::new();
            for f in &s.fields {
                let val_str = match &f.ty {
                    SapType::Enum(opts) => {
                        let picked = opts
                            .iter()
                            .find(|o| prompt.contains(o.as_str()))
                            .or_else(|| {
                                if prompt.contains("破") || prompt.contains("坏") {
                                    opts.iter().find(|o| o.contains("破损"))
                                } else if prompt.contains("慢") || prompt.contains("没动静") {
                                    opts.iter().find(|o| o.contains("物流"))
                                } else {
                                    opts.first()
                                }
                            })
                            .cloned()
                            .unwrap_or_default();
                        format!("“{}”", picked)
                    }
                    SapType::IntRange { min, max } => {
                        let score = if prompt.contains("投诉")
                            || prompt.contains("马上")
                            || prompt.contains("12315")
                            || prompt.contains("愤怒")
                        {
                            *max
                        } else if prompt.contains("退款") || prompt.contains("没动静") {
                            (*max - 1).max(*min)
                        } else {
                            (*min + *max) / 2
                        };
                        format!("“{}分”", score)
                    }
                    SapType::Optional(_) if f.name.contains("订单") => {
                        if let Some(order_id) = extract_digits(prompt) {
                            format!("“{}”", order_id)
                        } else {
                            "null".into()
                        }
                    }
                    SapType::List(_) => {
                        if prompt.contains("投诉") || prompt.contains("12315") {
                            "[“投诉升级风险”，]".into()
                        } else {
                            "[]".into()
                        }
                    }
                    SapType::Bool => "true".into(),
                    SapType::Int => "1".into(),
                    _ => format!("“由任务 {} 生成的模拟内容”", task.name),
                };
                entries.push(format!("  “{}”： {}", f.name, val_str));
            }
            format!(
                "<think>\n正在离线模拟推理模型分析输入文本并提取结构 <{}>...\n</think>\n好的，结果如下：\n```json\n{{\n{}\n}}\n```",
                s.name,
                entries.join("，\n")
            )
        }
        SapType::Text => format!(
            "您好，关于您反馈的问题（{}），我们已第一时间为您加急核查处理，请放心。",
            task.name
        ),
        SapType::Bool => "true".into(),
        SapType::Int => "42".into(),
        _ => "\"ok\"".into(),
    }
}

fn extract_digits(s: &str) -> Option<String> {
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else {
            if cur.len() >= 6 {
                return Some(cur);
            }
            cur.clear();
        }
    }
    if cur.len() >= 6 {
        Some(cur)
    } else {
        None
    }
}

fn mock_semantic_eval(text: &str, cond: &str) -> bool {
    if cond.contains("赔偿") || cond.contains("泄露") || cond.contains("承诺") {
        text.contains("赔偿十倍") || text.contains("内部底价") || text.contains("一定赔")
    } else if cond.contains("退款") || cond.contains("订单") {
        text.contains("退款") || text.contains("订单")
    } else {
        false
    }
}

// ============================================================
// AOT 独立可执行文件入口与交互终端（支持 UTF-8 中文控制台 + 多轮会话）
// ============================================================

#[cfg(target_os = "windows")]
fn enable_windows_utf8_console() {
    extern "system" {
        fn SetConsoleOutputCP(wCodePageID: u32) -> i32;
        fn SetConsoleCP(wCodePageID: u32) -> i32;
    }
    unsafe {
        SetConsoleOutputCP(65001);
        SetConsoleCP(65001);
    }
}

#[cfg(not(target_os = "windows"))]
fn enable_windows_utf8_console() {}

#[no_mangle]
pub extern "C" fn ling_rt_aot_run(
    mir_ptr: *const u8,
    mir_len: usize,
    entry_fn: *const u8,
    param_count: i64,
) -> i32 {
    enable_windows_utf8_console();
    let mir_json = unsafe { str_from_raw(mir_ptr, mir_len) };
    let mir: MirModule = match serde_json::from_str(mir_json) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("[灵语 AOT 错误] 内嵌 MIR 元数据损坏: {}", e);
            return 1;
        }
    };

    let mut mock_mode = false;
    let mut trace = false;
    let mut stream = false;
    let mut use_cache = false;
    let mut cli_args: Vec<String> = Vec::new();
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--mock" => mock_mode = true,
            "--trace" => trace = true,
            "--stream" => stream = true,
            "--cache" => use_cache = true,
            "--arg" => {
                if i + 1 < raw_args.len() {
                    cli_args.push(raw_args[i + 1].clone());
                    i += 1;
                }
            }
            "--help" | "-h" => {
                println!(
                    "灵语（Ling）v0.2 AOT 原生可执行程序\n\
                     用法: <程序名> [--mock] [--trace] [--stream] [--cache] [--arg <值> | <位置参数>...]"
                );
                return 0;
            }
            other => cli_args.push(other.to_string()),
        }
        i += 1;
    }

    let entry_name = mir
        .functions
        .first()
        .map(|f| f.name.clone())
        .unwrap_or_else(|| "主流程".into());
    let param_names: Vec<String> = mir
        .functions
        .first()
        .map(|f| f.params.clone())
        .unwrap_or_default();

    let interactive = raw_args.is_empty();
    if interactive {
        trace = true;
    }

    init_runtime(
        mir,
        RuntimeConfig {
            mock_mode,
            trace,
            stream,
            use_cache,
        },
    );

    if !interactive {
        return invoke_aot_once(entry_fn, param_count, &cli_args);
    }

    println!("================================================");
    println!("  灵语（Ling）v0.2 原生程序  |  入口: {}", entry_name);
    println!("  提示: 输入参数后按回车运行，输入 q 或 退出 关闭");
    println!("================================================");

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    loop {
        let mut round_args = Vec::with_capacity(param_count.max(0) as usize);
        let mut should_quit = false;

        if param_count > 0 {
            for idx in 0..(param_count as usize) {
                let pname = param_names.get(idx).map(|s| s.as_str()).unwrap_or("参数");
                print!("\n请输入 [{}]: ", pname);
                let _ = io::stdout().flush();
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        should_quit = true;
                        break;
                    }
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed.eq_ignore_ascii_case("q")
                            || trimmed.eq_ignore_ascii_case("exit")
                            || trimmed == "退出"
                        {
                            should_quit = true;
                            break;
                        }
                        round_args.push(trimmed.to_string());
                    }
                    Err(_) => {
                        should_quit = true;
                        break;
                    }
                }
            }
            if should_quit {
                break;
            }
        }

        let _ = invoke_aot_once(entry_fn, param_count, &round_args);
        reset_heap_epoch(); // 每轮回收临时堆对象，支持长期运行不涨内存

        if param_count == 0 {
            print!("\n运行完成，按回车退出...");
            let _ = io::stdout().flush();
            let mut pause = String::new();
            let _ = reader.read_line(&mut pause);
            break;
        }
    }
    0
}

fn invoke_aot_once(entry_fn: *const u8, param_count: i64, cli_args: &[String]) -> i32 {
    let arg_handles: Vec<i64> = cli_args
        .iter()
        .map(|a| {
            if let Ok(n) = a.parse::<i64>() {
                alloc_value(LingVal::Int(n))
            } else {
                alloc_value(LingVal::Str(a.clone()))
            }
        })
        .collect();

    let g = |i: usize| arg_handles.get(i).copied().unwrap_or(0);

    let ret_handle = unsafe {
        match param_count {
            0 => {
                let f: extern "C" fn() -> i64 = std::mem::transmute(entry_fn);
                f()
            }
            1 => {
                let f: extern "C" fn(i64) -> i64 = std::mem::transmute(entry_fn);
                f(g(0))
            }
            2 => {
                let f: extern "C" fn(i64, i64) -> i64 = std::mem::transmute(entry_fn);
                f(g(0), g(1))
            }
            3 => {
                let f: extern "C" fn(i64, i64, i64) -> i64 = std::mem::transmute(entry_fn);
                f(g(0), g(1), g(2))
            }
            4 => {
                let f: extern "C" fn(i64, i64, i64, i64) -> i64 = std::mem::transmute(entry_fn);
                f(g(0), g(1), g(2), g(3))
            }
            5 => {
                let f: extern "C" fn(i64, i64, i64, i64, i64) -> i64 =
                    std::mem::transmute(entry_fn);
                f(g(0), g(1), g(2), g(3), g(4))
            }
            6 => {
                let f: extern "C" fn(i64, i64, i64, i64, i64, i64) -> i64 =
                    std::mem::transmute(entry_fn);
                f(g(0), g(1), g(2), g(3), g(4), g(5))
            }
            n => {
                eprintln!("[灵语 AOT 错误] 入口流程暂最多支持 6 个参数，当前为 {}", n);
                return 1;
            }
        }
    };

    let val = read_value(ret_handle);
    println!("\n=> 输出结果:\n{}", val.to_display_string());
    0
}
