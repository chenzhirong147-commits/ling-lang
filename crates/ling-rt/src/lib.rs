pub mod conc;
pub mod cow;
mod db;
mod ffi;
mod gui;
mod mcp;
mod rag;

pub use cow::{SharedMap, SharedStr, SharedVec};

use ling_ast::{BinOp, TypeExpr, UnaryOp};
use ling_mir::{MirModule, ModelMeta, ParallelKind, StructMeta, TaskMeta, ToolMeta};
use ling_sap::{parse_and_align, parse_partial, render_schema_hint, SapField, SapStruct, SapType};
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static REGISTERED_FNS: OnceLock<Mutex<HashMap<String, (usize, usize)>>> = OnceLock::new();

thread_local! {
    static APP_STATE_KV: RefCell<HashMap<String, LingVal>> = RefCell::new(HashMap::new());
}

fn registered_fn_table() -> &'static Mutex<HashMap<String, (usize, usize)>> {
    REGISTERED_FNS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 注册原生灵语函数指针，供 GUI 按钮/键盘事件或动态回调按中文函数名直接调用
pub fn register_native_fn(name: &str, fn_ptr: *const u8, param_count: usize) {
    if fn_ptr.is_null() {
        return;
    }
    if let Ok(mut guard) = registered_fn_table().lock() {
        guard.insert(name.to_string(), (fn_ptr as usize, param_count));
    }
}

/// 清空已注册的原生函数表（供多次 JIT 复用进程时重置）
pub fn clear_registered_fns() {
    if let Ok(mut guard) = registered_fn_table().lock() {
        guard.clear();
    }
}

/// 按函数名回调已编译的灵语原生函数（同时支持 JIT 与 AOT 独立 .exe）
pub fn call_registered_fn(name: &str, args: &[LingVal]) -> Result<LingVal, String> {
    let entry = registered_fn_table()
        .lock()
        .ok()
        .and_then(|g| g.get(name).copied())
        .ok_or_else(|| format!("未找到已注册的灵语回调函数 '{}'", name))?;
    let (addr, param_count) = entry;
    let gc_mark = gc_scope_enter();
    let handles: Vec<i64> = args.iter().cloned().map(alloc_value).collect();
    let g = |i: usize| handles.get(i).copied().unwrap_or(0);
    let ret_h = unsafe {
        match param_count {
            0 => {
                let f: extern "C" fn() -> i64 = std::mem::transmute(addr);
                f()
            }
            1 => {
                let f: extern "C" fn(i64) -> i64 = std::mem::transmute(addr);
                f(g(0))
            }
            2 => {
                let f: extern "C" fn(i64, i64) -> i64 = std::mem::transmute(addr);
                f(g(0), g(1))
            }
            3 => {
                let f: extern "C" fn(i64, i64, i64) -> i64 = std::mem::transmute(addr);
                f(g(0), g(1), g(2))
            }
            4 => {
                let f: extern "C" fn(i64, i64, i64, i64) -> i64 = std::mem::transmute(addr);
                f(g(0), g(1), g(2), g(3))
            }
            5 => {
                let f: extern "C" fn(i64, i64, i64, i64, i64) -> i64 = std::mem::transmute(addr);
                f(g(0), g(1), g(2), g(3), g(4))
            }
            6 => {
                let f: extern "C" fn(i64, i64, i64, i64, i64, i64) -> i64 =
                    std::mem::transmute(addr);
                f(g(0), g(1), g(2), g(3), g(4), g(5))
            }
            n => {
                gc_scope_leave(gc_mark);
                return Err(format!("回调函数 '{}' 参数过多（{} > 6）", name, n));
            }
        }
    };
    let ret_val = read_value(ret_h);
    gc_scope_leave(gc_mark);
    Ok(ret_val)
}

/// 按函数名回调已编译的灵语原生函数，同时复用调用方传入的 `self_h` 句柄（保证 `自身.字段 = ...` 原地修改生效）
fn call_registered_fn_with_self_handle(
    name: &str,
    self_h: i64,
    extra_args: &[LingVal],
) -> Result<LingVal, String> {
    let entry = registered_fn_table()
        .lock()
        .ok()
        .and_then(|g| g.get(name).copied())
        .ok_or_else(|| format!("未找到已注册的灵语回调函数 '{}'", name))?;
    let (addr, param_count) = entry;
    let gc_mark = gc_scope_enter();
    let mut handles: Vec<i64> = Vec::with_capacity(1 + extra_args.len());
    handles.push(self_h);
    for a in extra_args {
        handles.push(alloc_value(a.clone()));
    }
    let g = |i: usize| handles.get(i).copied().unwrap_or(0);
    let ret_h = unsafe {
        match param_count {
            0 => {
                let f: extern "C" fn() -> i64 = std::mem::transmute(addr);
                f()
            }
            1 => {
                let f: extern "C" fn(i64) -> i64 = std::mem::transmute(addr);
                f(g(0))
            }
            2 => {
                let f: extern "C" fn(i64, i64) -> i64 = std::mem::transmute(addr);
                f(g(0), g(1))
            }
            3 => {
                let f: extern "C" fn(i64, i64, i64) -> i64 = std::mem::transmute(addr);
                f(g(0), g(1), g(2))
            }
            4 => {
                let f: extern "C" fn(i64, i64, i64, i64) -> i64 = std::mem::transmute(addr);
                f(g(0), g(1), g(2), g(3))
            }
            5 => {
                let f: extern "C" fn(i64, i64, i64, i64, i64) -> i64 = std::mem::transmute(addr);
                f(g(0), g(1), g(2), g(3), g(4))
            }
            6 => {
                let f: extern "C" fn(i64, i64, i64, i64, i64, i64) -> i64 =
                    std::mem::transmute(addr);
                f(g(0), g(1), g(2), g(3), g(4), g(5))
            }
            n => {
                gc_scope_leave(gc_mark);
                return Err(format!("方法 '{}' 参数过多（{} > 6）", name, n));
            }
        }
    };
    let ret_val = read_value(ret_h);
    gc_scope_leave(gc_mark);
    Ok(ret_val)
}

#[no_mangle]
pub extern "C" fn ling_rt_register_fn(
    name_ptr: *const u8,
    name_len: usize,
    fn_ptr: *const u8,
    param_count: i64,
) {
    let name = unsafe { str_from_raw(name_ptr, name_len) };
    register_native_fn(name, fn_ptr, param_count.max(0) as usize);
}

/// 运行时统一动态值（由 Arena 托管，原生机器码通过 i64 句柄操作；复合类型采用 Arc 写时复制 COW）
#[derive(Debug, Clone, PartialEq)]
pub enum LingVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(SharedStr),
    List(SharedVec<LingVal>),
    Map(SharedMap<String, LingVal>),
    Struct {
        name: SharedStr,
        fields: SharedMap<String, LingVal>,
    },
    Enum {
        type_name: SharedStr,
        variant: SharedStr,
        fields: SharedVec<LingVal>,
    },
    Closure {
        fn_ptr: usize,
        param_count: usize,
        has_captures: bool,
        captures: SharedVec<LingVal>,
    },
}

impl LingVal {
    #[inline]
    pub fn str(s: impl Into<SharedStr>) -> Self {
        LingVal::Str(s.into())
    }

    #[inline]
    pub fn list(v: impl Into<SharedVec<LingVal>>) -> Self {
        LingVal::List(v.into())
    }

    #[inline]
    pub fn map(m: impl Into<SharedMap<String, LingVal>>) -> Self {
        LingVal::Map(m.into())
    }

    #[inline]
    pub fn as_str_cow(&self) -> std::borrow::Cow<'_, str> {
        match self {
            LingVal::Str(s) => std::borrow::Cow::Borrowed(s.as_str()),
            other => std::borrow::Cow::Owned(other.to_display_string()),
        }
    }

    pub fn to_display_string(&self) -> String {
        match self {
            LingVal::Null => "无".into(),
            LingVal::Bool(b) => if *b { "真" } else { "假" }.into(),
            LingVal::Int(i) => i.to_string(),
            LingVal::Float(f) => f.to_string(),
            LingVal::Str(s) => s.to_string(),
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
            LingVal::Enum {
                variant, fields, ..
            } => {
                if fields.is_empty() {
                    variant.to_string()
                } else {
                    let inner: Vec<String> =
                        fields.iter().map(|v| v.to_display_string()).collect();
                    format!("{}（{}）", variant, inner.join("，"))
                }
            }
            LingVal::Closure { .. } => "<函数>".into(),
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
            LingVal::Enum { .. } => true,
            LingVal::Closure { .. } => true,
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
            Value::String(s) => LingVal::str(s.as_str()),
            Value::Array(arr) => {
                LingVal::List(arr.iter().map(|x| LingVal::from_json(x, None)).collect())
            }
            Value::Object(map) => {
                let mut fields = HashMap::new();
                for (k, val) in map {
                    fields.insert(k.clone(), LingVal::from_json(val, None));
                }
                LingVal::Struct {
                    name: SharedStr::from(expected_struct.unwrap_or("对象")),
                    fields: SharedMap::from(fields),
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

// ============================================================
// 零分配标签立即数句柄（Tagged Immediate Handles）与静态常量串驻留
//   h == 0                        -> Null
//   h > 0 (top2 == 00)            -> Arena 堆槽 ctx.heap[h]
//   (h as u64) >> 62 == 2 (10)    -> 62 位有符号立即数整数（±2.3×10^18，零堆分配）
//   h == -1                       -> Bool(false)
//   h == -2                       -> Bool(true)
//   h == -3                       -> Str("")
//   h <= -4 && top2 == 11         -> 驻留静态字面量串 static_strs[-4 - h]
// ============================================================

const HANDLE_NULL: i64 = 0;
const HANDLE_FALSE: i64 = -1;
const HANDLE_TRUE: i64 = -2;
const HANDLE_EMPTY_STR: i64 = -3;
const STATIC_STR_BASE: i64 = -4;

const TAG_INT_MIN: i64 = -(1i64 << 61);
const TAG_INT_MAX: i64 = (1i64 << 61) - 1;
const TAG_INT_BITS: u64 = 0x8000_0000_0000_0000;
const TAG_INT_MASK: u64 = 0x3FFF_FFFF_FFFF_FFFF;

#[inline(always)]
fn try_encode_int(v: i64) -> Option<i64> {
    if (TAG_INT_MIN..=TAG_INT_MAX).contains(&v) {
        Some((((v as u64) & TAG_INT_MASK) | TAG_INT_BITS) as i64)
    } else {
        None
    }
}

#[inline(always)]
fn try_decode_int(h: i64) -> Option<i64> {
    if ((h as u64) >> 62) == 2 {
        Some((h << 2) >> 2)
    } else {
        None
    }
}

#[inline(always)]
fn try_decode_static_str_idx(h: i64) -> Option<usize> {
    if h <= STATIC_STR_BASE && ((h as u64) >> 62) == 3 {
        Some((STATIC_STR_BASE - h) as usize)
    } else {
        None
    }
}

struct RtContext {
    module: MirModule,
    config: RuntimeConfig,
    heap: Vec<LingVal>,
    static_strs: Vec<SharedStr>,
    static_str_cache: HashMap<(usize, usize), i64>,
    free_slots: Vec<usize>,
    gc_scope_stack: Vec<usize>,
    root_frames: Vec<(*const i64, usize)>,
    gc_protected_below: usize,
    gc_threshold: usize,
    gc_cycles: u64,
    gc_reclaimed: u64,
    gc_peak_slots: usize,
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
            static_strs: Vec::new(),
            static_str_cache: HashMap::new(),
            free_slots: Vec::new(),
            gc_scope_stack: Vec::new(),
            root_frames: Vec::new(),
            gc_protected_below: 1,
            gc_threshold: 8192,
            gc_cycles: 0,
            gc_reclaimed: 0,
            gc_peak_slots: 1,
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

    #[inline]
    fn intern_const_str(&mut self, ptr: *const u8, len: usize) -> i64 {
        if len == 0 || ptr.is_null() {
            return HANDLE_EMPTY_STR;
        }
        let key = (ptr as usize, len);
        if let Some(&h) = self.static_str_cache.get(&key) {
            return h;
        }
        let s = unsafe { str_from_raw(ptr, len) };
        let idx = self.static_strs.len();
        self.static_strs.push(SharedStr::from(s));
        let h = STATIC_STR_BASE - (idx as i64);
        self.static_str_cache.insert(key, h);
        h
    }

    fn alloc(&mut self, val: LingVal) -> i64 {
        match &val {
            LingVal::Null => return HANDLE_NULL,
            LingVal::Bool(false) => return HANDLE_FALSE,
            LingVal::Bool(true) => return HANDLE_TRUE,
            LingVal::Int(i) => {
                if let Some(h) = try_encode_int(*i) {
                    return h;
                }
            }
            LingVal::Str(s) if s.is_empty() => return HANDLE_EMPTY_STR,
            _ => {}
        }
        if let Some(slot) = self.free_slots.pop() {
            if slot > 0 && slot < self.heap.len() {
                self.heap[slot] = val;
                return slot as i64;
            }
        }
        if !self.root_frames.is_empty() && self.heap.len() >= self.gc_threshold {
            self.gc_collect();
            if let Some(slot) = self.free_slots.pop() {
                if slot > 0 && slot < self.heap.len() {
                    self.heap[slot] = val;
                    return slot as i64;
                }
            }
        }
        let id = self.heap.len() as i64;
        self.heap.push(val);
        if self.heap.len() > self.gc_peak_slots {
            self.gc_peak_slots = self.heap.len();
        }
        id
    }

    #[inline]
    fn get(&self, handle: i64) -> LingVal {
        if handle == HANDLE_NULL {
            return LingVal::Null;
        }
        if handle > 0 {
            return self
                .heap
                .get(handle as usize)
                .cloned()
                .unwrap_or(LingVal::Null);
        }
        if let Some(i) = try_decode_int(handle) {
            return LingVal::Int(i);
        }
        if handle == HANDLE_FALSE {
            return LingVal::Bool(false);
        }
        if handle == HANDLE_TRUE {
            return LingVal::Bool(true);
        }
        if handle == HANDLE_EMPTY_STR {
            return LingVal::Str(SharedStr::new());
        }
        if let Some(idx) = try_decode_static_str_idx(handle) {
            if let Some(s) = self.static_strs.get(idx) {
                return LingVal::Str(s.clone());
            }
        }
        LingVal::Null
    }

    #[inline]
    fn get_str_ref(&self, handle: i64) -> Option<&str> {
        if handle == HANDLE_EMPTY_STR {
            return Some("");
        }
        if let Some(idx) = try_decode_static_str_idx(handle) {
            return self.static_strs.get(idx).map(|s| s.as_str());
        }
        if handle > 0 {
            if let Some(LingVal::Str(s)) = self.heap.get(handle as usize) {
                return Some(s.as_str());
            }
        }
        None
    }

    fn scope_enter(&mut self) -> usize {
        let mark = self.heap.len();
        self.gc_scope_stack.push(mark);
        mark
    }

    fn scope_leave(&mut self, mark: usize) -> usize {
        if let Some(top) = self.gc_scope_stack.last().copied() {
            if top == mark {
                self.gc_scope_stack.pop();
            }
        }
        let mut reclaimed = 0usize;
        if self.heap.len() > mark && mark >= 1 {
            reclaimed = self.heap.len() - mark;
            self.heap.truncate(mark);
            self.free_slots.retain(|&s| s < mark);
            if self.heap.capacity() > 4096 && self.heap.capacity() > self.heap.len() * 4 {
                self.heap.shrink_to(self.heap.len().max(256));
            }
            self.gc_cycles += 1;
            self.gc_reclaimed += reclaimed as u64;
        }
        reclaimed
    }

    fn gc_collect(&mut self) -> HashMap<String, LingVal> {
        let mut reclaimed = 0usize;

        // 当存在已登记的调用帧根栈时，执行精确非移动 Mark-Sweep 回收
        if !self.root_frames.is_empty() && self.heap.len() > 1 {
            let heap_len = self.heap.len();
            let mut marked = vec![false; heap_len];
            let protected = self.gc_protected_below.min(heap_len).max(1);
            for slot in &mut marked[..protected] {
                *slot = true;
            }

            let mark_handle = |h: i64, marked: &mut [bool]| {
                if h > 0 {
                    let idx = h as usize;
                    if idx < marked.len() {
                        marked[idx] = true;
                    }
                }
            };

            for &(ptr, len) in &self.root_frames {
                if !ptr.is_null() && len > 0 {
                    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
                    for &h in slice {
                        mark_handle(h, &mut marked);
                    }
                }
            }
            for &(_, h) in &self.staged_args {
                mark_handle(h, &mut marked);
            }
            for &h in &self.parallel_results {
                mark_handle(h, &mut marked);
            }

            // 标记原先已在 free_slots 中的槽位避免重复计数
            let mut already_free = vec![false; heap_len];
            for &s in &self.free_slots {
                if s < heap_len {
                    already_free[s] = true;
                }
            }

            // Sweep: 释放未标记的死槽位，压入 free_slots 复用
            for idx in protected..heap_len {
                if !marked[idx] && !already_free[idx] {
                    self.heap[idx] = LingVal::Null;
                    self.free_slots.push(idx);
                    already_free[idx] = true;
                    reclaimed += 1;
                }
            }

            // 截断末尾连续空槽位
            while self.heap.len() > protected && already_free[self.heap.len() - 1] {
                self.heap.pop();
            }
            let new_len = self.heap.len();
            self.free_slots.retain(|&s| s < new_len);

            // 几何自适应水位：若可用空闲槽不足半数说明活跃集大，倍增阈值保证摊还 O(1)；否则保持紧致上限
            let live_count = new_len.saturating_sub(1 + self.free_slots.len());
            if self.free_slots.len() < new_len / 2 {
                self.gc_threshold = (new_len * 2).max(8192);
            } else {
                self.gc_threshold = (live_count * 2).max(8192);
            }
        } else {
            // 无帧根栈（纯 Rust 测试/外部调用场景）：清理末尾连续空槽
            while self.heap.len() > 1 {
                let last_idx = self.heap.len() - 1;
                if let Some(pos) = self.free_slots.iter().position(|&s| s == last_idx) {
                    self.free_slots.swap_remove(pos);
                    self.heap.pop();
                    reclaimed += 1;
                } else {
                    break;
                }
            }
        }

        if self.heap.capacity() > 1024 && self.heap.capacity() > self.heap.len() * 2 {
            self.heap.shrink_to(self.heap.len().max(256));
        }
        if self.staged_args.capacity() > 256 && self.staged_args.is_empty() {
            self.staged_args.shrink_to(32);
        }
        if self.parallel_results.capacity() > 256 && self.parallel_results.is_empty() {
            self.parallel_results.shrink_to(32);
        }
        self.gc_cycles += 1;
        self.gc_reclaimed += reclaimed as u64;

        let mut stats = self.gc_stats();
        stats.insert("本次回收".into(), LingVal::Int(reclaimed as i64));
        stats
    }

    fn gc_stats(&self) -> HashMap<String, LingVal> {
        let active = self.heap.len().saturating_sub(1 + self.free_slots.len());
        let mut map = HashMap::new();
        map.insert("活跃句柄".into(), LingVal::Int(active as i64));
        map.insert("空闲槽位".into(), LingVal::Int(self.free_slots.len() as i64));
        map.insert("堆总槽位".into(), LingVal::Int(self.heap.len() as i64));
        map.insert("堆容量".into(), LingVal::Int(self.heap.capacity() as i64));
        map.insert("峰值句柄".into(), LingVal::Int(self.gc_peak_slots as i64));
        map.insert("回收轮次".into(), LingVal::Int(self.gc_cycles as i64));
        map.insert("累计回收".into(), LingVal::Int(self.gc_reclaimed as i64));
        map.insert("作用域深度".into(), LingVal::Int(self.gc_scope_stack.len() as i64));
        map
    }
}

thread_local! {
    static RT_CTX: RefCell<Option<RtContext>> = const { RefCell::new(None) };
    static HAS_PENDING_ERROR: Cell<bool> = const { Cell::new(false) };
    static STREAM_SINK: RefCell<Option<Box<dyn FnMut(&str)>>> = RefCell::new(None);
    static REGEX_CACHE: RefCell<HashMap<String, regex::Regex>> = RefCell::new(HashMap::new());
}

fn cached_regex(pat: &str) -> Result<regex::Regex, regex::Error> {
    REGEX_CACHE.with(|cell| {
        if let Some(re) = cell.borrow().get(pat) {
            return Ok(re.clone());
        }
        let re = regex::Regex::new(pat)?;
        let mut cache = cell.borrow_mut();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(pat.to_string(), re.clone());
        Ok(re)
    })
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
    HAS_PENDING_ERROR.with(|f| f.set(false));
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
    match &val {
        LingVal::Null => return HANDLE_NULL,
        LingVal::Bool(false) => return HANDLE_FALSE,
        LingVal::Bool(true) => return HANDLE_TRUE,
        LingVal::Int(i) => {
            if let Some(h) = try_encode_int(*i) {
                return h;
            }
        }
        LingVal::Str(s) if s.is_empty() => return HANDLE_EMPTY_STR,
        _ => {}
    }
    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        guard.as_mut().expect("runtime not initialized").alloc(val)
    })
}

pub fn read_value(handle: i64) -> LingVal {
    if handle == HANDLE_NULL {
        return LingVal::Null;
    }
    if handle < 0 {
        if let Some(i) = try_decode_int(handle) {
            return LingVal::Int(i);
        }
        if handle == HANDLE_FALSE {
            return LingVal::Bool(false);
        }
        if handle == HANDLE_TRUE {
            return LingVal::Bool(true);
        }
        if handle == HANDLE_EMPTY_STR {
            return LingVal::Str(SharedStr::new());
        }
    }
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

/// 进入确定性内存回收作用域（记录堆水位，供请求/GUI回调/基准迭代退出时零泄漏回收）
pub fn gc_scope_enter() -> usize {
    RT_CTX.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .map(|ctx| ctx.scope_enter())
            .unwrap_or(1)
    })
}

/// 离开内存回收作用域，立即释放该作用域内新分配的所有临时堆句柄并自动收缩容量
pub fn gc_scope_leave(mark: usize) -> usize {
    RT_CTX.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .map(|ctx| ctx.scope_leave(mark))
            .unwrap_or(0)
    })
}

/// 获取当前线程堆内存统计快照
pub fn get_gc_stats() -> HashMap<String, LingVal> {
    RT_CTX.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|ctx| ctx.gc_stats())
            .unwrap_or_default()
    })
}

/// 交互模式 / 长驻服务每轮结束时执行 Epoch 内存回收（保留多轮会话历史，清空临时堆对象）
pub fn reset_heap_epoch() {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            let reclaimed = ctx.heap.len().saturating_sub(1);
            ctx.heap.truncate(1);
            ctx.free_slots.clear();
            ctx.gc_scope_stack.clear();
            if ctx.heap.capacity() > 4096 {
                ctx.heap.shrink_to(256);
            }
            if reclaimed > 0 {
                ctx.gc_cycles += 1;
                ctx.gc_reclaimed += reclaimed as u64;
            }
            ctx.staged_args.clear();
            ctx.root_frames.clear();
            ctx.gc_protected_below = 1;
            ctx.gc_threshold = 8192;
            ctx.last_error = None;
            HAS_PENDING_ERROR.with(|f| f.set(false));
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

/// 供后台异步任务克隆当前线程运行时的模块与配置快照
pub fn clone_runtime_snapshot() -> Option<(MirModule, RuntimeConfig, HashMap<String, Vec<Value>>)> {
    RT_CTX.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|ctx| (ctx.module.clone(), ctx.config.clone(), ctx.sessions.clone()))
    })
}

/// 在后台异步线程中初始化运行时上下文
pub fn init_runtime_from_snapshot(
    snapshot: (MirModule, RuntimeConfig, HashMap<String, Vec<Value>>),
) {
    let (module, config, sessions) = snapshot;
    init_runtime(module, config);
    import_sessions(sessions);
}

pub fn export_app_state() -> HashMap<String, LingVal> {
    APP_STATE_KV.with(|cell| cell.borrow().clone())
}

pub fn import_app_state(map: HashMap<String, LingVal>) {
    APP_STATE_KV.with(|cell| *cell.borrow_mut() = map);
}

/// 构造一等公民闭包对象（由 Cranelift 生成的 `MakeClosure` 调用）
#[no_mangle]
pub extern "C" fn ling_rt_make_closure(
    fn_ptr: *const u8,
    param_count: i64,
    caps_list_h: i64,
    has_captures: i64,
) -> i64 {
    let captures = match read_value(caps_list_h) {
        LingVal::List(items) => items,
        _ => SharedVec::new(),
    };
    alloc_value(LingVal::Closure {
        fn_ptr: fn_ptr as usize,
        param_count: param_count.max(0) as usize,
        has_captures: has_captures != 0,
        captures,
    })
}

/// 调用一等公民闭包或命名函数值（同时被 `CallClosure` 和 `过滤`/`变换`/`归约`/`任一`/`全部` 复用）
pub fn invoke_closure_val(callee: &LingVal, args: &[LingVal]) -> Result<LingVal, String> {
    match callee {
        LingVal::Closure {
            fn_ptr,
            param_count,
            has_captures,
            captures,
        } => {
            if *fn_ptr == 0 {
                return Err("尝试调用空函数指针".into());
            }
            let mut call_handles: Vec<i64> = Vec::with_capacity(*param_count + 1);
            for i in 0..*param_count {
                let h = args
                    .get(i)
                    .cloned()
                    .map(alloc_value)
                    .unwrap_or(0);
                call_handles.push(h);
            }
            if *has_captures {
                call_handles.push(alloc_value(LingVal::List(captures.clone())));
            }
            let g = |i: usize| call_handles.get(i).copied().unwrap_or(0);
            let ret_h = unsafe {
                match call_handles.len() {
                    0 => {
                        let f: extern "C" fn() -> i64 = std::mem::transmute(*fn_ptr);
                        f()
                    }
                    1 => {
                        let f: extern "C" fn(i64) -> i64 = std::mem::transmute(*fn_ptr);
                        f(g(0))
                    }
                    2 => {
                        let f: extern "C" fn(i64, i64) -> i64 = std::mem::transmute(*fn_ptr);
                        f(g(0), g(1))
                    }
                    3 => {
                        let f: extern "C" fn(i64, i64, i64) -> i64 = std::mem::transmute(*fn_ptr);
                        f(g(0), g(1), g(2))
                    }
                    4 => {
                        let f: extern "C" fn(i64, i64, i64, i64) -> i64 =
                            std::mem::transmute(*fn_ptr);
                        f(g(0), g(1), g(2), g(3))
                    }
                    5 => {
                        let f: extern "C" fn(i64, i64, i64, i64, i64) -> i64 =
                            std::mem::transmute(*fn_ptr);
                        f(g(0), g(1), g(2), g(3), g(4))
                    }
                    6 => {
                        let f: extern "C" fn(i64, i64, i64, i64, i64, i64) -> i64 =
                            std::mem::transmute(*fn_ptr);
                        f(g(0), g(1), g(2), g(3), g(4), g(5))
                    }
                    7 => {
                        let f: extern "C" fn(i64, i64, i64, i64, i64, i64, i64) -> i64 =
                            std::mem::transmute(*fn_ptr);
                        f(g(0), g(1), g(2), g(3), g(4), g(5), g(6))
                    }
                    n => return Err(format!("闭包参数过多（总参数数 {} > 7）", n)),
                }
            };
            Ok(read_value(ret_h))
        }
        LingVal::Str(fn_name) => call_registered_fn(fn_name, args),
        other => Err(format!("目标 '{}' 不是可调用的函数或闭包", other.to_display_string())),
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_call_closure(callee_h: i64) -> i64 {
    let callee = read_value(callee_h);
    let args: Vec<LingVal> = RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        let ctx = guard.as_mut().expect("runtime not initialized");
        let staged = std::mem::take(&mut ctx.staged_args);
        staged.into_iter().map(|(_, h)| ctx.get(h)).collect()
    });
    match invoke_closure_val(&callee, &args) {
        Ok(val) => alloc_value(val),
        Err(e) => {
            record_runtime_error(e);
            0
        }
    }
}

fn record_runtime_error(msg: String) {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            if ctx.try_depth > 0 {
                if ctx.last_error.is_none() {
                    ctx.last_error = Some(msg);
                    HAS_PENDING_ERROR.with(|f| f.set(true));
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
    if let Some(h) = try_encode_int(v) {
        h
    } else {
        alloc_value(LingVal::Int(v))
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_const_float(bits: u64) -> i64 {
    alloc_value(LingVal::Float(f64::from_bits(bits)))
}

#[no_mangle]
pub extern "C" fn ling_rt_const_bool(v: i64) -> i64 {
    if v != 0 { HANDLE_TRUE } else { HANDLE_FALSE }
}

#[no_mangle]
pub extern "C" fn ling_rt_const_null() -> i64 {
    HANDLE_NULL
}

#[no_mangle]
pub extern "C" fn ling_rt_const_str(ptr: *const u8, len: usize) -> i64 {
    if len == 0 || ptr.is_null() {
        return HANDLE_EMPTY_STR;
    }
    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        guard
            .as_mut()
            .expect("runtime not initialized")
            .intern_const_str(ptr, len)
    })
}

#[no_mangle]
pub extern "C" fn ling_rt_list_new() -> i64 {
    alloc_value(LingVal::List(SharedVec::new()))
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
    alloc_value(LingVal::Map(SharedMap::new()))
}

#[no_mangle]
pub extern "C" fn ling_rt_index_get(target_h: i64, idx_h: i64) -> i64 {
    let out = RT_CTX.with(|cell| {
        let guard = cell.borrow();
        let Some(ctx) = guard.as_ref() else {
            return LingVal::Null;
        };
        if let Some(s_str) = ctx.get_str_ref(target_h) {
            let idx_i = try_decode_int(idx_h).or_else(|| match ctx.get(idx_h) {
                LingVal::Int(i) => Some(i),
                _ => None,
            });
            return match idx_i {
                Some(i) => {
                    if s_str.is_ascii() {
                        let len = s_str.len() as i64;
                        let norm = if i < 0 { len + i } else { i };
                        if norm >= 0 && (norm as usize) < s_str.len() {
                            let idx = norm as usize;
                            LingVal::str(&s_str[idx..idx + 1])
                        } else {
                            LingVal::Null
                        }
                    } else if i >= 0 {
                        s_str
                            .chars()
                            .nth(i as usize)
                            .map(|c| LingVal::str(c.to_string()))
                            .unwrap_or(LingVal::Null)
                    } else {
                        let len = s_str.chars().count() as i64;
                        let norm = len + i;
                        if norm >= 0 {
                            s_str
                                .chars()
                                .nth(norm as usize)
                                .map(|c| LingVal::str(c.to_string()))
                                .unwrap_or(LingVal::Null)
                        } else {
                            LingVal::Null
                        }
                    }
                }
                None => LingVal::Null,
            };
        }
        if target_h <= 0 {
            return LingVal::Null;
        }
        let target = ctx.heap.get(target_h as usize).unwrap_or(&LingVal::Null);
        match target {
            LingVal::Map(map) => {
                if let Some(k) = ctx.get_str_ref(idx_h) {
                    map.get(k).cloned().unwrap_or(LingVal::Null)
                } else {
                    let key = ctx.get(idx_h).to_display_string();
                    map.get(&key).cloned().unwrap_or(LingVal::Null)
                }
            }
            LingVal::Struct { fields, .. } => {
                if let Some(k) = ctx.get_str_ref(idx_h) {
                    fields.get(k).cloned().unwrap_or(LingVal::Null)
                } else {
                    let key = ctx.get(idx_h).to_display_string();
                    fields.get(&key).cloned().unwrap_or(LingVal::Null)
                }
            }
            LingVal::List(items) => {
                let idx_i = try_decode_int(idx_h).or_else(|| match ctx.get(idx_h) {
                    LingVal::Int(i) => Some(i),
                    _ => None,
                });
                match idx_i {
                    Some(i) => {
                        let norm = if i < 0 { items.len() as i64 + i } else { i };
                        if norm >= 0 {
                            items.get(norm as usize).cloned().unwrap_or(LingVal::Null)
                        } else {
                            LingVal::Null
                        }
                    }
                    None => LingVal::Null,
                }
            }
            _ => LingVal::Null,
        }
    });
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
    HAS_PENDING_ERROR.with(|f| f.set(false));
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
    HAS_PENDING_ERROR.with(|f| f.set(false));
    let err = RT_CTX.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.last_error.take())
    });
    match err {
        Some(msg) => alloc_value(LingVal::str(msg)),
        None => 0,
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_has_err() -> i64 {
    if HAS_PENDING_ERROR.with(|f| f.get()) {
        HANDLE_TRUE
    } else {
        HANDLE_FALSE
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_gc_frame_push(roots_ptr: *const i64, count: usize) {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            if ctx.root_frames.is_empty() {
                ctx.gc_protected_below = ctx.heap.len();
            }
            ctx.root_frames.push((roots_ptr, count));
        }
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_gc_frame_pop() {
    RT_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.root_frames.pop();
        }
    });
}

#[no_mangle]
pub extern "C" fn ling_rt_throw(val_h: i64) {
    let msg = read_value(val_h).to_display_string();
    record_runtime_error(msg);
}

#[no_mangle]
pub extern "C" fn ling_rt_struct_new(name_ptr: *const u8, name_len: usize) -> i64 {
    let name = unsafe { str_from_raw(name_ptr, name_len) };
    alloc_value(LingVal::Struct {
        name: SharedStr::from(name),
        fields: SharedMap::new(),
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

fn take_staged_args() -> Vec<(Option<String>, i64)> {
    RT_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        guard
            .as_mut()
            .map(|ctx| std::mem::take(&mut ctx.staged_args))
            .unwrap_or_default()
    })
}

#[no_mangle]
pub extern "C" fn ling_rt_enum_new(
    type_ptr: *const u8,
    type_len: usize,
    var_ptr: *const u8,
    var_len: usize,
) -> i64 {
    let type_name = SharedStr::from(unsafe { str_from_raw(type_ptr, type_len) });
    let variant = SharedStr::from(unsafe { str_from_raw(var_ptr, var_len) });
    let staged = take_staged_args();
    let fields: SharedVec<LingVal> = staged.into_iter().map(|(_, h)| read_value(h)).collect();
    alloc_value(LingVal::Enum {
        type_name,
        variant,
        fields,
    })
}

#[no_mangle]
pub extern "C" fn ling_rt_enum_is_variant(
    val_h: i64,
    var_ptr: *const u8,
    var_len: usize,
) -> i64 {
    let expected = unsafe { str_from_raw(var_ptr, var_len) };
    let matched = match read_value(val_h) {
        LingVal::Enum { variant, .. } => variant == expected,
        _ => false,
    };
    alloc_value(LingVal::Bool(matched))
}

#[no_mangle]
pub extern "C" fn ling_rt_enum_field(val_h: i64, index: i64) -> i64 {
    let val = match read_value(val_h) {
        LingVal::Enum { fields, .. } => fields
            .get(index.max(0) as usize)
            .cloned()
            .unwrap_or(LingVal::Null),
        _ => LingVal::Null,
    };
    alloc_value(val)
}

#[no_mangle]
pub extern "C" fn ling_rt_call_method(
    obj_h: i64,
    method_ptr: *const u8,
    method_len: usize,
) -> i64 {
    let method = unsafe { str_from_raw(method_ptr, method_len) }.to_string();
    let staged = take_staged_args();
    let extra_args: Vec<LingVal> = staged.iter().map(|&(_, h)| read_value(h)).collect();
    let obj = read_value(obj_h);

    // 1. 优先分发结构体或代数枚举的 `实现` 绑定方法 `__方法_<类型名>_<方法名>`
    let type_name_opt = match &obj {
        LingVal::Struct { name, .. } => Some(name.clone()),
        LingVal::Enum { type_name, .. } => Some(type_name.clone()),
        _ => None,
    };
    if let Some(tname) = type_name_opt {
        let mangled = format!("__方法_{}_{}", tname, method);
        if let Ok(ret) = call_registered_fn_with_self_handle(&mangled, obj_h, &extra_args) {
            return alloc_value(ret);
        }
        // 也支持带命名空间后缀回退（如 `模块.结构`）
        if let Some((_, short)) = tname.rsplit_once('.') {
            let short_mangled = format!("__方法_{}_{}", short, method);
            if let Ok(ret) =
                call_registered_fn_with_self_handle(&short_mangled, obj_h, &extra_args)
            {
                return alloc_value(ret);
            }
        }
    }

    // 2. 容器与文本常用内置方法语法糖（如 `文本.长度()`、`列表.追加(x)`、`文本.转大写()`）
    match (obj, method.as_str()) {
        (LingVal::Str(s), "长度") => alloc_value(LingVal::Int(if s.is_ascii() { s.len() } else { s.chars().count() } as i64)),
        (LingVal::Str(s), "转大写") => alloc_value(LingVal::str(s.to_uppercase())),
        (LingVal::Str(s), "转小写") => alloc_value(LingVal::str(s.to_lowercase())),
        (LingVal::Str(s), "去空白") => alloc_value(LingVal::str(s.trim())),
        (LingVal::Str(s), "包含") => {
            let sub = extra_args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            alloc_value(LingVal::Bool(s.contains(sub.as_ref())))
        }
        (LingVal::Str(s), "分割") => {
            let sep = extra_args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(","));
            alloc_value(LingVal::List(
                s.split(sep.as_ref()).map(LingVal::str).collect(),
            ))
        }
        (LingVal::List(l), "长度") => alloc_value(LingVal::Int(l.len() as i64)),
        (LingVal::List(_), "追加") => {
            if let Some(&(_, item_h)) = staged.first() {
                ling_rt_list_push(obj_h, item_h)
            } else {
                obj_h
            }
        }
        (LingVal::List(l), "拼接") => {
            let sep = extra_args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(","));
            let out = l
                .iter()
                .map(|x| x.to_display_string())
                .collect::<Vec<_>>()
                .join(sep.as_ref());
            alloc_value(LingVal::str(out))
        }
        (LingVal::Map(m), "长度") => alloc_value(LingVal::Int(m.len() as i64)),
        (LingVal::Map(m) | LingVal::Struct { fields: m, .. }, "所有键") => {
            let mut ks: Vec<String> = m.keys().cloned().collect();
            ks.sort();
            alloc_value(LingVal::List(ks.into_iter().map(LingVal::str).collect()))
        }
        (LingVal::Map(m) | LingVal::Struct { fields: m, .. }, "所有值") => {
            let mut ks: Vec<&String> = m.keys().collect();
            ks.sort();
            let vals: SharedVec<LingVal> = ks.into_iter().filter_map(|k| m.get(k).cloned()).collect();
            alloc_value(LingVal::List(vals))
        }
        (other, m) => {
            record_runtime_error(format!(
                "类型 '{}' 未定义方法 '{}'",
                other.to_display_string(),
                m
            ));
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_is_truthy(handle: i64) -> i64 {
    if handle == HANDLE_NULL || handle == HANDLE_FALSE || handle == HANDLE_EMPTY_STR {
        return 0;
    }
    if handle == HANDLE_TRUE {
        return 1;
    }
    if handle < 0 {
        if let Some(i) = try_decode_int(handle) {
            return i64::from(i != 0);
        }
        if try_decode_static_str_idx(handle).is_some() {
            return 1;
        }
    }
    if read_value(handle).is_truthy() {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_unary(op_code: i64, src: i64) -> i64 {
    if op_code == 1 {
        return if ling_rt_is_truthy(src) != 0 {
            HANDLE_FALSE
        } else {
            HANDLE_TRUE
        };
    }
    if op_code == 0 {
        if let Some(i) = try_decode_int(src) {
            return ling_rt_const_int(i.wrapping_neg());
        }
    }
    if op_code == 2 {
        if let Some(i) = try_decode_int(src) {
            return ling_rt_const_int(!i);
        }
    }
    let v = read_value(src);
    let res = match op_code {
        0 => match v {
            LingVal::Int(i) => LingVal::Int(i.wrapping_neg()),
            LingVal::Float(f) => LingVal::Float(-f),
            _ => LingVal::Null,
        },
        1 => LingVal::Bool(!v.is_truthy()),
        2 => match v {
            LingVal::Int(i) => LingVal::Int(!i),
            _ => LingVal::Null,
        },
        _ => LingVal::Null,
    };
    alloc_value(res)
}

pub fn unary_op_code(op: UnaryOp) -> i64 {
    match op {
        UnaryOp::Neg => 0,
        UnaryOp::Not => 1,
        UnaryOp::BitNot => 2,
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
        BinOp::Pow => 14,
        BinOp::BitAnd => 15,
        BinOp::BitOr => 16,
        BinOp::BitXor => 17,
    }
}

#[no_mangle]
pub extern "C" fn ling_rt_binary(op_code: i64, left: i64, right: i64) -> i64 {
    // 零分配快路径 1：双 62 位标签整数算术与比较（无 TLS 借用、无堆分配）
    if let (Some(a), Some(b)) = (try_decode_int(left), try_decode_int(right)) {
        match op_code {
            0 => return ling_rt_const_int(a.wrapping_add(b)),
            1 => return ling_rt_const_int(a.wrapping_sub(b)),
            2 => return ling_rt_const_int(a.wrapping_mul(b)),
            3 => {
                if b == 0 {
                    record_runtime_error("除法错误：除数不能为 0".into());
                    return HANDLE_NULL;
                }
                return match a.checked_div(b) {
                    Some(q) => ling_rt_const_int(q),
                    None => {
                        record_runtime_error("整数除法溢出".into());
                        HANDLE_NULL
                    }
                };
            }
            4 => return if a == b { HANDLE_TRUE } else { HANDLE_FALSE },
            5 => return if a != b { HANDLE_TRUE } else { HANDLE_FALSE },
            6 => return if a < b { HANDLE_TRUE } else { HANDLE_FALSE },
            7 => return if a <= b { HANDLE_TRUE } else { HANDLE_FALSE },
            8 => return if a > b { HANDLE_TRUE } else { HANDLE_FALSE },
            9 => return if a >= b { HANDLE_TRUE } else { HANDLE_FALSE },
            10 => return if a != 0 && b != 0 { HANDLE_TRUE } else { HANDLE_FALSE },
            11 => return if a != 0 || b != 0 { HANDLE_TRUE } else { HANDLE_FALSE },
            12 => {
                if b == 0 {
                    record_runtime_error("取模错误：除数不能为 0".into());
                    return HANDLE_NULL;
                }
                return match a.checked_rem(b) {
                    Some(q) => ling_rt_const_int(q),
                    None => {
                        record_runtime_error("整数取模溢出".into());
                        HANDLE_NULL
                    }
                };
            }
            13 => return left,
            14 => {
                if b >= 0 && b <= u32::MAX as i64 {
                    return ling_rt_const_int(a.wrapping_pow(b as u32));
                }
                if b > u32::MAX as i64 {
                    let res = match a {
                        0 => 0,
                        1 => 1,
                        -1 => if b % 2 == 0 { 1 } else { -1 },
                        _ => 0,
                    };
                    return ling_rt_const_int(res);
                }
                // 整数负幂保持整数语义（与整数除法 `1 / 2 == 0` 一致）；需浮点幂请用 `2.0 ** -1`
                if a == 0 {
                    record_runtime_error("幂运算错误：0 的负整数次幂无意义".into());
                    return HANDLE_NULL;
                }
                let res = match a {
                    1 => 1,
                    -1 => if b % 2 == 0 { 1 } else { -1 },
                    _ => 0,
                };
                return ling_rt_const_int(res);
            }
            15 => return ling_rt_const_int(a & b),
            16 => return ling_rt_const_int(a | b),
            17 => return ling_rt_const_int(a ^ b),
            _ => {}
        }
    }
    // 零分配快路径 2：Null / Bool / 相同标签句柄相等比较、空合并与逻辑运算
    if op_code == 4 || op_code == 5 {
        if left == HANDLE_NULL || right == HANDLE_NULL {
            let eq = left == right;
            return if (op_code == 4) == eq { HANDLE_TRUE } else { HANDLE_FALSE };
        }
        if left == right && left < 0 {
            return if op_code == 4 { HANDLE_TRUE } else { HANDLE_FALSE };
        }
    } else if op_code == 13 {
        return if left == HANDLE_NULL { right } else { left };
    } else if op_code == 10 {
        let ok = ling_rt_is_truthy(left) != 0 && ling_rt_is_truthy(right) != 0;
        return if ok { HANDLE_TRUE } else { HANDLE_FALSE };
    } else if op_code == 11 {
        let ok = ling_rt_is_truthy(left) != 0 || ling_rt_is_truthy(right) != 0;
        return if ok { HANDLE_TRUE } else { HANDLE_FALSE };
    }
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
            (LingVal::Str(a), _) => LingVal::str(format!("{}{}", a, r.as_str_cow())),
            (_, LingVal::Str(b)) => LingVal::str(format!("{}{}", l.as_str_cow(), b)),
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
        14 => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) if b >= 0 && b <= u32::MAX as i64 => {
                LingVal::Int(a.wrapping_pow(b as u32))
            }
            (LingVal::Int(a), LingVal::Int(b)) if b > u32::MAX as i64 => LingVal::Int(match a {
                0 => 0,
                1 => 1,
                -1 => if b % 2 == 0 { 1 } else { -1 },
                _ => 0,
            }),
            (LingVal::Int(a), LingVal::Int(b)) => {
                if a == 0 {
                    record_runtime_error("幂运算错误：0 的负整数次幂无意义".into());
                    LingVal::Null
                } else {
                    LingVal::Int(match a {
                        1 => 1,
                        -1 => if b % 2 == 0 { 1 } else { -1 },
                        _ => 0,
                    })
                }
            }
            (LingVal::Float(a), LingVal::Float(b)) => LingVal::Float(a.powf(b)),
            (LingVal::Int(a), LingVal::Float(b)) => LingVal::Float((a as f64).powf(b)),
            (LingVal::Float(a), LingVal::Int(b)) => LingVal::Float(a.powf(b as f64)),
            _ => LingVal::Null,
        },
        15 => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a & b),
            _ => LingVal::Null,
        },
        16 => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a | b),
            _ => LingVal::Null,
        },
        17 => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a ^ b),
            _ => LingVal::Null,
        },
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
    let out = RT_CTX.with(|cell| {
        let guard = cell.borrow();
        match guard.as_ref().and_then(|ctx| ctx.heap.get(obj as usize)) {
            Some(LingVal::Struct { fields, .. }) => {
                fields.get(field).cloned().unwrap_or(LingVal::Null)
            }
            _ => LingVal::Null,
        }
    });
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
    // O(1) 零克隆快路径：避免高频 长度/追加/__iter_*/删除/所有键 克隆整个大列表或大映射
    if name == "长度" {
        if let Some(&h) = staged.first() {
            if h == HANDLE_EMPTY_STR {
                return ling_rt_const_int(0);
            }
            let len = RT_CTX.with(|cell| {
                let guard = cell.borrow();
                let Some(ctx) = guard.as_ref() else {
                    return 0i64;
                };
                if let Some(s) = ctx.get_str_ref(h) {
                    return if s.is_ascii() {
                        s.len() as i64
                    } else {
                        s.chars().count() as i64
                    };
                }
                if h <= 0 {
                    return 0;
                }
                match ctx.heap.get(h as usize) {
                    Some(LingVal::List(l)) => l.len() as i64,
                    Some(LingVal::Map(m)) => m.len() as i64,
                    _ => 0,
                }
            });
            return ling_rt_const_int(len);
        }
        return ling_rt_const_int(0);
    }
    if name == "追加" {
        if let (Some(&list_h), Some(&item_h)) = (staged.first(), staged.get(1)) {
            let item = read_value(item_h);
            let pushed = RT_CTX.with(|cell| {
                let mut guard = cell.borrow_mut();
                if let Some(ctx) = guard.as_mut() {
                    if let Some(LingVal::List(items)) = ctx.heap.get_mut(list_h as usize) {
                        items.push(item);
                        return true;
                    }
                }
                false
            });
            if pushed {
                return list_h;
            }
        }
    }
    if name == "__iter_item" || name == "__iter_key" || name == "__iter_val" {
        if let (Some(&col_h), Some(&idx_h)) = (staged.first(), staged.get(1)) {
            let idx = match read_value(idx_h) {
                LingVal::Int(i) if i >= 0 => i as usize,
                _ => return 0,
            };
            let out = RT_CTX.with(|cell| {
                let guard = cell.borrow();
                let ctx = guard.as_ref()?;
                match ctx.heap.get(col_h as usize) {
                    Some(LingVal::List(items)) => {
                        if name == "__iter_key" {
                            Some(LingVal::Int(idx as i64))
                        } else {
                            Some(items.get(idx).cloned().unwrap_or(LingVal::Null))
                        }
                    }
                    Some(LingVal::Map(m)) => {
                        let mut keys: Vec<&String> = m.keys().collect();
                        keys.sort();
                        if name == "__iter_val" {
                            Some(
                                keys.get(idx)
                                    .and_then(|k| m.get(*k))
                                    .cloned()
                                    .unwrap_or(LingVal::Null),
                            )
                        } else {
                            Some(
                                keys.get(idx)
                                    .map(|k| LingVal::str(k.as_str()))
                                    .unwrap_or(LingVal::Null),
                            )
                        }
                    }
                    _ => None,
                }
            });
            return match out {
                Some(v) => alloc_value(v),
                None => 0,
            };
        }
    }
    if name == "删除" {
        if let (Some(&target_h), Some(&key_h)) = (staged.first(), staged.get(1)) {
            let key_val = read_value(key_h);
            let removed = RT_CTX.with(|cell| {
                let mut guard = cell.borrow_mut();
                let Some(ctx) = guard.as_mut() else {
                    return false;
                };
                match ctx.heap.get_mut(target_h as usize) {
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
            return alloc_value(LingVal::Bool(removed));
        }
    }
    if name == "所有键" {
        if let Some(&col_h) = staged.first() {
            let keys = RT_CTX.with(|cell| {
                let guard = cell.borrow();
                match guard.as_ref().and_then(|c| c.heap.get(col_h as usize)) {
                    Some(LingVal::Map(m) | LingVal::Struct { fields: m, .. }) => {
                        let mut ks: Vec<String> = m.keys().cloned().collect();
                        ks.sort();
                        ks.into_iter().map(LingVal::str).collect()
                    }
                    _ => SharedVec::new(),
                }
            });
            return alloc_value(LingVal::List(keys));
        }
    }

    // 零拷贝原地写字节快路径：在 read_value 克隆 Arc 前直接就地写入，避免 O(N^2) COW 复制
    if name == "写字节" {
        if let (Some(&target_h), Some(&idx_h), Some(&val_h)) =
            (staged.first(), staged.get(1), staged.get(2))
        {
            let idx = match read_value(idx_h) {
                LingVal::Int(i) => i,
                LingVal::Float(f) => f as i64,
                _ => -1,
            };
            let byte_v = match read_value(val_h) {
                LingVal::Int(i) => i & 0xFF,
                LingVal::Float(f) => (f as i64) & 0xFF,
                _ => 0,
            };
            let mut ok = false;
            if target_h > 0 && idx >= 0 {
                RT_CTX.with(|cell| {
                    if let Some(ctx) = cell.borrow_mut().as_mut() {
                        if let Some(LingVal::List(items)) = ctx.heap.get_mut(target_h as usize) {
                            if (idx as u64) < (items.len() as u64) {
                                items[idx as usize] = LingVal::Int(byte_v);
                                ok = true;
                            }
                        }
                    }
                });
            }
            return if ok { HANDLE_TRUE } else { HANDLE_FALSE };
        }
        return HANDLE_FALSE;
    }

    let args: Vec<LingVal> = staged.iter().map(|&h| read_value(h)).collect();

    match name {
        "打印" => {
            let line = args
                .iter()
                .map(|a| a.to_display_string())
                .collect::<Vec<_>>()
                .join(" ");
            println!("{}", line);
            alloc_value(LingVal::str(line))
        }
        "长度" => {
            let len = match args.first() {
                Some(LingVal::Str(s)) => {
                    if s.is_ascii() {
                        s.len() as i64
                    } else {
                        s.chars().count() as i64
                    }
                }
                Some(LingVal::List(l)) => l.len() as i64,
                Some(LingVal::Map(m)) => m.len() as i64,
                _ => 0,
            };
            alloc_value(LingVal::Int(len))
        }
        "转文本" => {
            let val = match args.first() {
                Some(LingVal::Str(s)) => LingVal::Str(s.clone()),
                Some(v) => LingVal::str(v.to_display_string()),
                None => LingVal::str(""),
            };
            alloc_value(val)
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
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed("\n"));
            let out = match args.first() {
                Some(LingVal::List(items)) => items
                    .iter()
                    .map(|x| x.to_display_string())
                    .collect::<Vec<_>>()
                    .join(sep.as_ref()),
                Some(other) => other.to_display_string(),
                None => String::new(),
            };
            alloc_value(LingVal::str(out))
        }
        "包含" => {
            let ok = match (args.first(), args.get(1)) {
                (Some(LingVal::Str(s)), Some(sub)) => s.contains(sub.as_str_cow().as_ref()),
                (Some(LingVal::List(l)), Some(item)) => l.contains(item),
                (Some(LingVal::Map(m)), Some(k)) => m.contains_key(k.as_str_cow().as_ref()),
                _ => false,
            };
            alloc_value(LingVal::Bool(ok))
        }
        "分割" => {
            let src = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            let sep = args
                .get(1)
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(","));
            let items: SharedVec<LingVal> = src
                .split(sep.as_ref())
                .map(LingVal::str)
                .collect();
            alloc_value(LingVal::List(items))
        }
        "替换" => {
            let src = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            let from = args
                .get(1)
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            let to = args
                .get(2)
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            alloc_value(LingVal::str(src.replace(from.as_ref(), to.as_ref())))
        }
        "去空白" => {
            let src = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            alloc_value(LingVal::str(src.trim()))
        }
        "读文件" => {
            let path = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            match std::fs::read_to_string(&path) {
                Ok(c) => alloc_value(LingVal::str(c)),
                Err(e) => {
                    record_runtime_error(format!("读取文件 '{}' 失败: {}", path, e));
                    0
                }
            }
        }
        "写文件" => {
            let path = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let content = args
                .get(1)
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            match std::fs::write(&path, content.as_ref()) {
                Ok(()) => alloc_value(LingVal::Bool(true)),
                Err(e) => {
                    record_runtime_error(format!("写入文件 '{}' 失败: {}", path, e));
                    alloc_value(LingVal::Bool(false))
                }
            }
        }
        "反序列化" => {
            let raw = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            match serde_json::from_str::<Value>(raw.as_ref()) {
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
            alloc_value(LingVal::str(s))
        }
        "当前时间" => {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            alloc_value(LingVal::str(secs.to_string()))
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
            let count = end.saturating_sub(start).clamp(0, 1_000_000) as usize;
            let items: SharedVec<LingVal> = (0..count).map(|k| LingVal::Int(start + k as i64)).collect();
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
                            .map(|k| LingVal::str(k.as_str()))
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
                            .map(|k| LingVal::str(k.as_str()))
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
            alloc_value(LingVal::map(resp_map))
        }
        "网络获取" => {
            let url = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let headers = args.get(1);
            let resp = builtin_http_request("GET", &url, None, headers);
            if let Some(LingVal::Str(err)) = resp.get("错误") {
                if !err.is_empty() {
                    record_runtime_error(err.to_string());
                    return 0;
                }
            }
            alloc_value(resp.get("正文").cloned().unwrap_or_else(|| LingVal::str("")))
        }
        "网络提交" => {
            let url = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let body = args.get(1);
            let headers = args.get(2);
            let resp = builtin_http_request("POST", &url, body, headers);
            if let Some(LingVal::Str(err)) = resp.get("错误") {
                if !err.is_empty() {
                    record_runtime_error(err.to_string());
                    return 0;
                }
            }
            alloc_value(resp.get("正文").cloned().unwrap_or_else(|| LingVal::str("")))
        }
        // ---- v0.4 标准库：文本与正则 ----
        "正则匹配" => {
            let text = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            let pat = args
                .get(1)
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            match cached_regex(pat.as_ref()) {
                Ok(re) => alloc_value(LingVal::Bool(re.is_match(text.as_ref()))),
                Err(e) => {
                    record_runtime_error(format!("正则表达式 '{}' 无效: {}", pat, e));
                    alloc_value(LingVal::Bool(false))
                }
            }
        }
        "正则提取" => {
            let text = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            let pat = args
                .get(1)
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            match cached_regex(pat.as_ref()) {
                Ok(re) => {
                    let items: SharedVec<LingVal> = re
                        .captures_iter(text.as_ref())
                        .filter_map(|cap| {
                            cap.get(1)
                                .or_else(|| cap.get(0))
                                .map(|m| LingVal::str(m.as_str()))
                        })
                        .collect();
                    alloc_value(LingVal::List(items))
                }
                Err(e) => {
                    record_runtime_error(format!("正则表达式 '{}' 无效: {}", pat, e));
                    alloc_value(LingVal::List(SharedVec::new()))
                }
            }
        }
        "截取" => {
            let text_cow = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            let text = text_cow.as_ref();
            let raw_start = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let raw_end_opt = match args.get(2) {
                Some(LingVal::Int(i)) => Some(*i),
                _ => None,
            };
            let out: &str = if text.is_ascii() {
                let len = text.len() as i64;
                let s = if raw_start < 0 {
                    (len + raw_start).max(0)
                } else {
                    raw_start.min(len)
                } as usize;
                let e = match raw_end_opt {
                    Some(re) if re < 0 => (len + re).max(0) as usize,
                    Some(re) => re.min(len) as usize,
                    None => text.len(),
                };
                if s <= e { &text[s..e] } else { "" }
            } else {
                let need_len = raw_start < 0 || matches!(raw_end_opt, Some(re) if re < 0);
                let (s_idx, e_opt) = if need_len {
                    let len = text.chars().count() as i64;
                    let s = if raw_start < 0 {
                        (len + raw_start).max(0)
                    } else {
                        raw_start.min(len)
                    } as usize;
                    let e = match raw_end_opt {
                        Some(re) if re < 0 => (len + re).max(0) as usize,
                        Some(re) => re.min(len) as usize,
                        None => len as usize,
                    };
                    (s, Some(e))
                } else {
                    (raw_start as usize, raw_end_opt.map(|re| re as usize))
                };
                if matches!(e_opt, Some(e) if e <= s_idx) {
                    ""
                } else {
                    let mut start_byte = text.len();
                    let mut end_byte = text.len();
                    let mut found_start = false;
                    for (ci, (bi, _)) in text.char_indices().enumerate() {
                        if ci == s_idx {
                            start_byte = bi;
                            found_start = true;
                            if e_opt.is_none() {
                                break;
                            }
                        }
                        if let Some(e) = e_opt {
                            if ci == e {
                                end_byte = bi;
                                break;
                            }
                        }
                    }
                    if found_start && start_byte <= end_byte {
                        &text[start_byte..end_byte]
                    } else {
                        ""
                    }
                }
            };
            alloc_value(LingVal::str(out))
        }
        "转大写" => {
            let s = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            alloc_value(LingVal::str(s.to_uppercase()))
        }
        "转小写" => {
            let s = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            alloc_value(LingVal::str(s.to_lowercase()))
        }
        "开头是" => {
            let s = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            let pre = args
                .get(1)
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            alloc_value(LingVal::Bool(s.starts_with(pre.as_ref())))
        }
        "结尾是" => {
            let s = args
                .first()
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            let suf = args
                .get(1)
                .map(|v| v.as_str_cow())
                .unwrap_or(std::borrow::Cow::Borrowed(""));
            alloc_value(LingVal::Bool(s.ends_with(suf.as_ref())))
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
                _ => SharedVec::new(),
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
            alloc_value(LingVal::list(out))
        }
        "切片" => {
            let items = match args.first() {
                Some(LingVal::List(l)) => l,
                _ => return alloc_value(LingVal::List(SharedVec::new())),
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
            alloc_value(LingVal::list(out))
        }
        "所有键" => match args.first() {
            Some(LingVal::Map(m) | LingVal::Struct { fields: m, .. }) => {
                let mut keys: Vec<String> = m.keys().cloned().collect();
                keys.sort();
                alloc_value(LingVal::List(keys.into_iter().map(LingVal::str).collect()))
            }
            _ => alloc_value(LingVal::List(SharedVec::new())),
        },
        "所有值" => match args.first() {
            Some(LingVal::Map(m) | LingVal::Struct { fields: m, .. }) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                let vals: SharedVec<LingVal> = keys.into_iter().filter_map(|k| m.get(k).cloned()).collect();
                alloc_value(LingVal::List(vals))
            }
            _ => alloc_value(LingVal::List(SharedVec::new())),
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
            (Some(LingVal::Struct { fields: a, .. }), Some(LingVal::Map(b))) => {
                let mut out = a.clone();
                for (k, v) in b {
                    out.insert(k.clone(), v.clone());
                }
                alloc_value(LingVal::Map(out))
            }
            (Some(LingVal::Map(a)), Some(LingVal::Struct { fields: b, .. })) => {
                let mut out = a.clone();
                for (k, v) in b {
                    out.insert(k.clone(), v.clone());
                }
                alloc_value(LingVal::Map(out))
            }
            (
                Some(LingVal::Struct { name, fields: a }),
                Some(LingVal::Struct { fields: b, .. }),
            ) => {
                let mut out = a.clone();
                for (k, v) in b {
                    out.insert(k.clone(), v.clone());
                }
                alloc_value(LingVal::Struct {
                    name: name.clone(),
                    fields: out,
                })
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
            Some(LingVal::Int(i)) => alloc_value(LingVal::Int(i.wrapping_abs())),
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
                    let span = (*hi as i128 - *lo as i128 + 1) as u128;
                    let offset = (r as u128) % span;
                    alloc_value(LingVal::Int((*lo as i128 + offset as i128) as i64))
                } else {
                    alloc_value(LingVal::Int(*lo))
                }
            } else {
                let f = (r >> 11) as f64 / ((1u64 << 53) as f64);
                alloc_value(LingVal::Float(f))
            }
        }
        "唯一标识" => alloc_value(LingVal::str(generate_uuid_v4())),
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
                    alloc_value(LingVal::List(names.into_iter().map(LingVal::str).collect()))
                }
                Err(e) => {
                    record_runtime_error(format!("读取目录 '{}' 失败: {}", dir, e));
                    alloc_value(LingVal::List(SharedVec::new()))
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
            alloc_value(LingVal::List(chunks.into_iter().map(LingVal::str).collect()))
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
                Ok(n) => alloc_value(LingVal::str(n)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::str(""))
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
                    items.into_iter().map(LingVal::map).collect(),
                )),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::List(SharedVec::new()))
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
                    tools.into_iter().map(LingVal::map).collect(),
                )),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::List(SharedVec::new()))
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
                Ok(out) => alloc_value(LingVal::str(out)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::str(""))
                }
            }
        }
        // ==================== 原生桌面 GUI 与应用状态（v0.6） ====================
        "建窗口" => {
            let title = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "灵语窗口".to_string());
            let w = as_int(args.get(1), 400);
            let h = as_int(args.get(2), 300);
            alloc_value(LingVal::Bool(gui::create_window(title, w, h)))
        }
        "加标签" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let text = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let x = as_int(args.get(2), 0);
            let y = as_int(args.get(3), 0);
            let w = as_int(args.get(4), 120);
            let h = as_int(args.get(5), 32);
            let style = args.get(6).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(gui::add_label(id, text, x, y, w, h, style)))
        }
        "加输入框" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let text = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let x = as_int(args.get(2), 0);
            let y = as_int(args.get(3), 0);
            let w = as_int(args.get(4), 200);
            let h = as_int(args.get(5), 32);
            alloc_value(LingVal::Bool(gui::add_input(id, text, x, y, w, h)))
        }
        "加按钮" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let label = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let x = as_int(args.get(2), 0);
            let y = as_int(args.get(3), 0);
            let w = as_int(args.get(4), 80);
            let h = as_int(args.get(5), 40);
            let cb = args.get(6).map(|v| v.to_display_string()).unwrap_or_default();
            let style = args.get(7).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(gui::add_button(id, label, x, y, w, h, cb, style)))
        }
        "设文本" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let text = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(gui::set_text(&id, text)))
        }
        "取文本" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::str(gui::get_text(&id)))
        }
        "设样式" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let style = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(gui::set_style(&id, style)))
        }
        "绑按键" => {
            let cb = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(gui::bind_key_callback(cb)))
        }
        "写剪贴板" => {
            let text = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(gui::copy_clipboard(&text)))
        }
        "弹提示" => {
            let title = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "提示".to_string());
            let msg = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(gui::show_alert(&title, &msg)))
        }
        "运行窗口" => alloc_value(LingVal::Bool(gui::run_window())),
        "设状态" => {
            let key = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let val = args.get(1).cloned().unwrap_or(LingVal::Null);
            APP_STATE_KV.with(|cell| {
                cell.borrow_mut().insert(key, val);
            });
            alloc_value(LingVal::Bool(true))
        }
        "取状态" => {
            let key = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let default_v = args.get(1).cloned().unwrap_or(LingVal::Null);
            let out = APP_STATE_KV.with(|cell| {
                cell.borrow().get(&key).cloned().unwrap_or(default_v)
            });
            alloc_value(out)
        }
        "清状态" => {
            let key_opt = args.first().and_then(|v| match v {
                LingVal::Null => None,
                other => Some(other.to_display_string()),
            });
            APP_STATE_KV.with(|cell| {
                let mut map = cell.borrow_mut();
                if let Some(k) = key_opt {
                    map.remove(&k);
                } else {
                    map.clear();
                }
            });
            alloc_value(LingVal::Bool(true))
        }
        // ==================== 增强桌面 GUI 控件与异步执行（v0.6） ====================
        "加多行框" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let text = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let x = as_int(args.get(2), 0);
            let y = as_int(args.get(3), 0);
            let w = as_int(args.get(4), 300);
            let h = as_int(args.get(5), 140);
            let readonly = args.get(6).is_some_and(|v| v.is_truthy());
            alloc_value(LingVal::Bool(gui::add_textarea(
                id, text, x, y, w, h, readonly,
            )))
        }
        "加下拉框" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let items = match args.get(1) {
                Some(LingVal::List(l)) => l.iter().map(|v| v.to_display_string()).collect(),
                _ => Vec::new(),
            };
            let x = as_int(args.get(2), 0);
            let y = as_int(args.get(3), 0);
            let w = as_int(args.get(4), 160);
            let h = as_int(args.get(5), 32);
            let sel = as_int(args.get(6), 0).max(0) as usize;
            alloc_value(LingVal::Bool(gui::add_combo(id, items, x, y, w, h, sel)))
        }
        "加列表框" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let items = match args.get(1) {
                Some(LingVal::List(l)) => l.iter().map(|v| v.to_display_string()).collect(),
                _ => Vec::new(),
            };
            let x = as_int(args.get(2), 0);
            let y = as_int(args.get(3), 0);
            let w = as_int(args.get(4), 200);
            let h = as_int(args.get(5), 160);
            let cb = args.get(6).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(gui::add_listbox(id, items, x, y, w, h, cb)))
        }
        "追加文本" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let chunk = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(gui::append_text(&id, chunk)))
        }
        "设列表" => {
            let id = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let items = match args.get(1) {
                Some(LingVal::List(l)) => l.iter().map(|v| v.to_display_string()).collect(),
                _ => Vec::new(),
            };
            alloc_value(LingVal::Bool(gui::set_list(&id, items)))
        }
        "选文件" => {
            let title = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let filter = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::str(gui::open_file_dialog(&title, &filter)))
        }
        "选保存文件" => {
            let title = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let def_name = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::str(gui::save_file_dialog(&title, &def_name)))
        }
        "关窗口" => alloc_value(LingVal::Bool(gui::close_window())),
        "异步执行" => {
            let target = args.first().cloned().unwrap_or(LingVal::Null);
            let arg = args.get(1).cloned();
            alloc_value(LingVal::Bool(gui::spawn_async_task(target, arg)))
        }
        // ==================== 终端交互输入 ====================
        "输入" => {
            if let Some(prompt) = args.first() {
                let p = prompt.to_display_string();
                if !p.is_empty() {
                    print!("{}", p);
                    let _ = io::stdout().flush();
                }
            }
            let mut line = String::new();
            let _ = io::stdin().read_line(&mut line);
            while line.ends_with('\n') || line.ends_with('\r') {
                line.pop();
            }
            if let Some(stripped) = line.strip_prefix('\u{feff}') {
                line = stripped.to_string();
            }
            alloc_value(LingVal::str(line))
        }
        // ==================== 零依赖内置 SQL 关系型数据库 ====================
        "开数据库" => {
            let path = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| ":memory:".to_string());
            match db::db_open(&path) {
                Ok(h) => alloc_value(LingVal::str(h)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::str(""))
                }
            }
        }
        "执行语句" => {
            let handle = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let sql = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let params: Vec<Value> = match args.get(2) {
                Some(LingVal::List(l)) => l.iter().map(ling_val_to_json).collect(),
                _ => Vec::new(),
            };
            match db::db_exec(&handle, &sql, &params) {
                Ok(affected) => alloc_value(LingVal::Int(affected)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Int(-1))
                }
            }
        }
        "查询语句" => {
            let handle = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            let sql = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let params: Vec<Value> = match args.get(2) {
                Some(LingVal::List(l)) => l.iter().map(ling_val_to_json).collect(),
                _ => Vec::new(),
            };
            match db::db_query(&handle, &sql, &params) {
                Ok(rows) => {
                    let list: SharedVec<LingVal> = rows
                        .into_iter()
                        .map(|r| {
                            let m: HashMap<String, LingVal> = r
                                .into_iter()
                                .map(|(k, v)| (k, LingVal::str(v)))
                                .collect();
                            LingVal::map(m)
                        })
                        .collect();
                    alloc_value(LingVal::List(list))
                }
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::List(SharedVec::new()))
                }
            }
        }
        "关数据库" => {
            let handle = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            alloc_value(LingVal::Bool(db::db_close(&handle)))
        }
        // ==================== 高阶集合函数（搭配闭包/匿名函数） ====================
        "过滤" => {
            let items = match args.first() {
                Some(LingVal::List(l)) => l.clone(),
                _ => SharedVec::new(),
            };
            let func = args.get(1).cloned().unwrap_or(LingVal::Null);
            let mut out = Vec::new();
            for item in items {
                match invoke_closure_val(&func, &[item.clone()]) {
                    Ok(v) if v.is_truthy() => out.push(item),
                    Ok(_) => {}
                    Err(e) => {
                        record_runtime_error(e);
                        break;
                    }
                }
            }
            alloc_value(LingVal::list(out))
        }
        "变换" => {
            let items = match args.first() {
                Some(LingVal::List(l)) => l.clone(),
                _ => SharedVec::new(),
            };
            let func = args.get(1).cloned().unwrap_or(LingVal::Null);
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match invoke_closure_val(&func, &[item]) {
                    Ok(v) => out.push(v),
                    Err(e) => {
                        record_runtime_error(e);
                        break;
                    }
                }
            }
            alloc_value(LingVal::list(out))
        }
        "归约" => {
            let items = match args.first() {
                Some(LingVal::List(l)) => l.clone(),
                _ => SharedVec::new(),
            };
            let mut acc = args.get(1).cloned().unwrap_or(LingVal::Null);
            let func = args.get(2).cloned().unwrap_or(LingVal::Null);
            for item in items {
                match invoke_closure_val(&func, &[acc.clone(), item]) {
                    Ok(v) => acc = v,
                    Err(e) => {
                        record_runtime_error(e);
                        break;
                    }
                }
            }
            alloc_value(acc)
        }
        "任一" => {
            let items = match args.first() {
                Some(LingVal::List(l)) => l.clone(),
                _ => SharedVec::new(),
            };
            let func = args.get(1).cloned().unwrap_or(LingVal::Null);
            let mut matched = false;
            for item in items {
                match invoke_closure_val(&func, &[item]) {
                    Ok(v) if v.is_truthy() => {
                        matched = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        record_runtime_error(e);
                        break;
                    }
                }
            }
            alloc_value(LingVal::Bool(matched))
        }
        "全部" => {
            let items = match args.first() {
                Some(LingVal::List(l)) => l.clone(),
                _ => SharedVec::new(),
            };
            let func = args.get(1).cloned().unwrap_or(LingVal::Null);
            let mut all_ok = true;
            for item in items {
                match invoke_closure_val(&func, &[item]) {
                    Ok(v) if !v.is_truthy() => {
                        all_ok = false;
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        record_runtime_error(e);
                        all_ok = false;
                        break;
                    }
                }
            }
            alloc_value(LingVal::Bool(all_ok))
        }
        // ==================== 原生 FFI 动态库调用与安全内存操作 ====================
        "加载动态库" => {
            let path = args.first().map(|v| v.to_display_string()).unwrap_or_default();
            match ffi::ffi_load_lib(&path) {
                Ok(h) => alloc_value(LingVal::Int(h)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Int(0))
                }
            }
        }
        "卸载动态库" => {
            let h = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(LingVal::Bool(ffi::ffi_free_lib(h)))
        }
        "取函数地址" => {
            let h = match args.first() {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Str(lib_name)) => ffi::ffi_load_lib(lib_name).unwrap_or(0),
                _ => 0,
            };
            let sym = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            match ffi::ffi_get_proc(h, &sym) {
                Ok(addr) => alloc_value(LingVal::Int(addr)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Int(0))
                }
            }
        }
        "调动态库" => {
            let lib_val = args.first().cloned().unwrap_or(LingVal::Null);
            let sym = args.get(1).map(|v| v.to_display_string()).unwrap_or_default();
            let ret_ty = args
                .get(2)
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "整数".to_string());
            let call_args: &[LingVal] = match args.get(3) {
                Some(LingVal::List(l)) => l.as_slice(),
                _ => &[],
            };
            let arg_tys: Option<Vec<String>> = match args.get(4) {
                Some(LingVal::List(l)) => {
                    Some(l.iter().map(|v| v.to_display_string()).collect())
                }
                _ => None,
            };
            match ffi::ffi_call_library(&lib_val, &sym, &ret_ty, call_args, arg_tys.as_deref()) {
                Ok(val) => alloc_value(val),
                Err(e) => {
                    record_runtime_error(e);
                    0
                }
            }
        }
        "调函数指针" => {
            let addr = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let ret_ty = args
                .get(1)
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "整数".to_string());
            let call_args: &[LingVal] = match args.get(2) {
                Some(LingVal::List(l)) => l.as_slice(),
                _ => &[],
            };
            let arg_tys: Option<Vec<String>> = match args.get(3) {
                Some(LingVal::List(l)) => {
                    Some(l.iter().map(|v| v.to_display_string()).collect())
                }
                _ => None,
            };
            match ffi::ffi_call_ptr(addr, &ret_ty, call_args, arg_tys.as_deref()) {
                Ok(val) => alloc_value(val),
                Err(e) => {
                    record_runtime_error(e);
                    0
                }
            }
        }
        "分配内存" => {
            let size = as_int(args.first(), 256).max(0) as usize;
            match ffi::mem_alloc(size) {
                Ok(addr) => alloc_value(LingVal::Int(addr)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Int(0))
                }
            }
        }
        "释放内存" => {
            let addr = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(LingVal::Bool(ffi::mem_free(addr)))
        }
        "读内存文本" => {
            let addr = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let is_wide = args.get(1).is_some_and(|v| v.is_truthy());
            let max_bytes = as_int(args.get(2), 4096).max(1) as usize;
            match ffi::mem_read_text(addr, is_wide, max_bytes) {
                Ok(s) => alloc_value(LingVal::str(s)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::str(""))
                }
            }
        }
        "读内存整数" => {
            let addr = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let offset = as_int(args.get(1), 0).max(0) as usize;
            let width = as_int(args.get(2), 4).max(1) as usize;
            match ffi::mem_read_int(addr, offset, width) {
                Ok(v) => alloc_value(LingVal::Int(v)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Int(0))
                }
            }
        }
        "写内存整数" => {
            let addr = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let offset = as_int(args.get(1), 0).max(0) as usize;
            let val = match args.get(2) {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Float(f)) => *f as i64,
                _ => 0,
            };
            let width = as_int(args.get(3), 4).max(1) as usize;
            match ffi::mem_write_int(addr, offset, val, width) {
                Ok(ok) => alloc_value(LingVal::Bool(ok)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Bool(false))
                }
            }
        }
        "写内存文本" => {
            let addr = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let offset = as_int(args.get(1), 0).max(0) as usize;
            let text = args.get(2).map(|v| v.to_display_string()).unwrap_or_default();
            let is_wide = args.get(3).is_some_and(|v| v.is_truthy());
            match ffi::mem_write_text(addr, offset, &text, is_wide) {
                Ok(n) => alloc_value(LingVal::Int(n)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Int(0))
                }
            }
        }
        "建回调" => {
            let callee = args.first().cloned().unwrap_or(LingVal::Null);
            match ffi::ffi_make_callback(callee) {
                Ok(ptr) => alloc_value(LingVal::Int(ptr)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Int(0))
                }
            }
        }
        // ==================== 运行期环境变量读取 ====================
        "__env_get" => {
            let key = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_default();
            let val = std::env::var(&key).unwrap_or_default();
            alloc_value(LingVal::str(val))
        }
        // ==================== P1 位运算与字节集原生原语 ====================
        "左移" => {
            let a = match args.first() {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Float(f)) => *f as i64,
                _ => 0,
            };
            let shift = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Float(f)) => *f as i64,
                _ => 0,
            };
            let out = if !(0..64).contains(&shift) {
                0
            } else {
                a.wrapping_shl(shift as u32)
            };
            alloc_value(LingVal::Int(out))
        }
        "右移" => {
            let a = match args.first() {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Float(f)) => *f as i64,
                _ => 0,
            };
            let shift = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Float(f)) => *f as i64,
                _ => 0,
            };
            let out = if shift < 0 {
                0
            } else if shift >= 64 {
                if a < 0 { -1 } else { 0 }
            } else {
                a.wrapping_shr(shift as u32)
            };
            alloc_value(LingVal::Int(out))
        }
        "位与" => {
            let a = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let b = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(LingVal::Int(a & b))
        }
        "位或" => {
            let a = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let b = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(LingVal::Int(a | b))
        }
        "位异或" => {
            let a = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let b = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(LingVal::Int(a ^ b))
        }
        "位非" => {
            let a = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(LingVal::Int(!a))
        }
        "建字节集" => {
            let raw_len = match args.first() {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Float(f)) => *f as i64,
                _ => 0,
            };
            let len = raw_len.clamp(0, 64 * 1024 * 1024) as usize;
            let fill = match args.get(1) {
                Some(LingVal::Int(i)) => *i & 0xFF,
                Some(LingVal::Float(f)) => (*f as i64) & 0xFF,
                _ => 0,
            };
            alloc_value(LingVal::List(SharedVec::from(vec![LingVal::Int(fill); len])))
        }
        "文本转字节" => {
            let s = args
                .first()
                .map(|v| v.to_display_string())
                .unwrap_or_default();
            let bytes: Vec<LingVal> = s
                .as_bytes()
                .iter()
                .map(|&b| LingVal::Int(b as i64))
                .collect();
            alloc_value(LingVal::List(SharedVec::from(bytes)))
        }
        "字节转文本" => {
            let raw: Vec<u8> = match args.first() {
                Some(LingVal::List(items)) => items
                    .iter()
                    .map(|v| match v {
                        LingVal::Int(i) => (*i & 0xFF) as u8,
                        _ => 0u8,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            alloc_value(LingVal::str(String::from_utf8_lossy(&raw).into_owned()))
        }
        "字节长度" => {
            let len = match args.first() {
                Some(LingVal::List(items)) => items.len() as i64,
                Some(LingVal::Str(s)) => s.len() as i64,
                _ => 0,
            };
            alloc_value(LingVal::Int(len))
        }
        "读字节" => {
            let idx = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Float(f)) => *f as i64,
                _ => -1,
            };
            let out = match args.first() {
                Some(LingVal::List(items)) if idx >= 0 && (idx as u64) < (items.len() as u64) => {
                    match &items[idx as usize] {
                        LingVal::Int(v) => *v & 0xFF,
                        _ => 0,
                    }
                }
                _ => -1,
            };
            alloc_value(LingVal::Int(out))
        }
        "字节切片" => {
            let out = match args.first() {
                Some(LingVal::List(items)) => {
                    let len = items.len() as i64;
                    let raw_s = match args.get(1) {
                        Some(LingVal::Int(i)) => *i,
                        Some(LingVal::Float(f)) => *f as i64,
                        _ => 0,
                    };
                    let raw_e = match args.get(2) {
                        Some(LingVal::Int(i)) => *i,
                        Some(LingVal::Float(f)) => *f as i64,
                        _ => len,
                    };
                    let norm_s = if raw_s < 0 { len + raw_s } else { raw_s }.clamp(0, len);
                    let norm_e = if raw_e < 0 { len + raw_e } else { raw_e }.clamp(norm_s, len);
                    LingVal::List(SharedVec::from(items[norm_s as usize..norm_e as usize].to_vec()))
                }
                _ => LingVal::List(SharedVec::new()),
            };
            alloc_value(out)
        }
        "字节拼接" => {
            let mut merged = Vec::new();
            for a in &args {
                if let LingVal::List(items) = a {
                    merged.extend(items.iter().cloned());
                }
            }
            alloc_value(LingVal::List(SharedVec::from(merged)))
        }
        // ==================== v0.7 内存管理与垃圾回收观测 ====================
        "内存回收" => {
            let stats = RT_CTX.with(|cell| {
                cell.borrow_mut()
                    .as_mut()
                    .map(|ctx| ctx.gc_collect())
                    .unwrap_or_default()
            });
            alloc_value(LingVal::map(stats))
        }
        "内存统计" => {
            let stats = get_gc_stats();
            alloc_value(LingVal::map(stats))
        }
        // ==================== v0.7 原生并发任务与安全通道 ====================
        "启动任务" => {
            let callee = args.first().cloned().unwrap_or(LingVal::Null);
            let task_args: Vec<LingVal> = match args.get(1) {
                Some(LingVal::List(l)) => l.as_slice().to_vec(),
                Some(other) => vec![other.clone()],
                None => Vec::new(),
            };
            match conc::spawn_task(callee, task_args) {
                Ok(id) => alloc_value(LingVal::Int(id)),
                Err(e) => {
                    record_runtime_error(e);
                    alloc_value(LingVal::Int(0))
                }
            }
        }
        "等待任务" => {
            let id = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            match conc::await_task(id) {
                Ok(v) => alloc_value(v),
                Err(e) => {
                    record_runtime_error(e);
                    0
                }
            }
        }
        "任务完成" => {
            let id = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(LingVal::Bool(conc::task_is_done(id)))
        }
        "创建通道" => {
            let cap = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(LingVal::Int(conc::channel_new(cap)))
        }
        "发送" => {
            let id = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let val = args.get(1).cloned().unwrap_or(LingVal::Null);
            alloc_value(LingVal::Bool(conc::channel_send(id, val)))
        }
        "接收" => {
            let id = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(conc::channel_recv(id))
        }
        "尝试接收" => {
            let id = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(conc::channel_try_recv(id))
        }
        "限时接收" => {
            let id = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            let timeout_ms = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Float(f)) => *f as i64,
                _ => 0,
            };
            alloc_value(conc::channel_recv_timeout(id, timeout_ms))
        }
        "选择通道" => {
            let ch_ids: Vec<i64> = match args.first() {
                Some(LingVal::List(items)) => items
                    .iter()
                    .filter_map(|v| match v {
                        LingVal::Int(i) => Some(*i),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let timeout_ms = match args.get(1) {
                Some(LingVal::Int(i)) => *i,
                Some(LingVal::Float(f)) => *f as i64,
                _ => -1,
            };
            alloc_value(conc::channel_select(&ch_ids, timeout_ms))
        }
        "关闭通道" => {
            let id = match args.first() {
                Some(LingVal::Int(i)) => *i,
                _ => 0,
            };
            alloc_value(LingVal::Bool(conc::channel_close(id)))
        }
        "取命令行参数" => {
            let list: Vec<LingVal> = std::env::args().map(LingVal::str).collect();
            alloc_value(LingVal::list(list))
        }
        "原生退出" => {
            let code = match args.first() {
                Some(LingVal::Int(i)) => *i as i32,
                _ => 0,
            };
            std::process::exit(code);
        }
        _ => 0,
    }
}

fn as_int(val: Option<&LingVal>, default: i32) -> i32 {
    match val {
        Some(LingVal::Int(i)) => *i as i32,
        Some(LingVal::Float(f)) => *f as i32,
        Some(LingVal::Str(s)) => s.trim().parse::<i32>().unwrap_or(default),
        _ => default,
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
        Some(LingVal::Str(s)) => Some(s.to_string()),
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
                        out.insert("状态码".into(), LingVal::str("0"));
                        out.insert("正文".into(), LingVal::str(""));
                        out.insert("错误".into(), LingVal::str(format!("HTTP 请求失败: {}", err)));
                    } else {
                        let raw = String::from_utf8_lossy(&output.stdout).to_string();
                        let (body_str, code_str) = match raw.rsplit_once(marker) {
                            Some((b, c)) => (b.to_string(), c.trim().to_string()),
                            None => (raw, "200".into()),
                        };
                        out.insert("状态码".into(), LingVal::str(code_str));
                        out.insert("正文".into(), LingVal::str(body_str));
                        out.insert("错误".into(), LingVal::str(""));
                    }
                }
                Err(e) => {
                    out.insert("状态码".into(), LingVal::str("0"));
                    out.insert("正文".into(), LingVal::str(""));
                    out.insert("错误".into(), LingVal::str(format!("等待 curl 失败: {}", e)));
                }
            }
        }
        Err(e) => {
            out.insert("状态码".into(), LingVal::str("0"));
            out.insert("正文".into(), LingVal::str(""));
            out.insert("错误".into(), LingVal::str(format!("启动 curl 失败: {}", e)));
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
                        (LingVal::str(k), v)
                    } else {
                        (LingVal::str(k), LingVal::Null)
                    }
                })
                .collect()
        }
        _ => Vec::new(),
    };

    if items.is_empty() {
        return alloc_value(LingVal::List(SharedVec::new()));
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

    alloc_value(LingVal::list(final_list))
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
            return (LingVal::str(summary), elapsed);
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
                    LingVal::str(raw_out)
                }
            }
        }
        _ => LingVal::str(raw_out),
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
        LingVal::Str(s) => Value::String(s.to_string()),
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
        LingVal::Enum {
            type_name,
            variant,
            fields,
        } => {
            let mut m = Map::new();
            m.insert("__枚举".into(), Value::String(type_name.to_string()));
            m.insert("变体".into(), Value::String(variant.to_string()));
            m.insert(
                "载荷".into(),
                Value::Array(fields.iter().map(ling_val_to_json).collect()),
            );
            Value::Object(m)
        }
        LingVal::Closure { .. } => Value::String("<函数>".into()),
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
        return vec![(None, LingVal::str(args_str))];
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
        TypeExpr::Map(_, _) | TypeExpr::Func { .. } => SapType::Text,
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
        TypeExpr::Named(name) | TypeExpr::Generic { name, .. } => {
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
        TypeExpr::EnumVariants(vars) => {
            SapType::Enum(vars.iter().map(|v| v.name.clone()).collect())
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
                    "灵语（Ling）v0.7.0 AOT 原生可执行程序\n\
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
    println!("  灵语（Ling）v0.7.0 原生程序  |  入口: {}", entry_name);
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
            } else if let Ok(f) = a.parse::<f64>() {
                alloc_value(LingVal::Float(f))
            } else {
                alloc_value(LingVal::str(a.as_str()))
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

#[cfg(test)]
mod gc_tests {
    use super::*;

    #[test]
    fn test_scoped_gc_reclaims_transient_handles_without_leak() {
        let empty_mir = MirModule {
            models: HashMap::new(),
            policies: HashMap::new(),
            structs: HashMap::new(),
            tasks: HashMap::new(),
            tools: HashMap::new(),
            functions: Vec::new(),
            tests: Vec::new(),
        };
        init_runtime(empty_mir, RuntimeConfig::default());
        let persistent = alloc_value(LingVal::Str("常驻对象".into()));

        // 模拟长驻服务 / GUI 连续执行 2000 次请求，每次分配 50 个临时对象
        for round in 0..2000 {
            let mark = gc_scope_enter();
            for j in 0..50 {
                let _ = alloc_value(LingVal::str(format!("req-{}-{}", round, j)));
            }
            let reclaimed = gc_scope_leave(mark);
            assert_eq!(reclaimed, 50);
        }

        // 常驻对象完好无损，且堆总槽位保持恒定（2 = Null + persistent）
        assert_eq!(read_value(persistent), LingVal::Str("常驻对象".into()));
        let stats = get_gc_stats();
        assert_eq!(stats.get("堆总槽位"), Some(&LingVal::Int(2)));
        assert_eq!(stats.get("活跃句柄"), Some(&LingVal::Int(1)));
        assert_eq!(stats.get("回收轮次"), Some(&LingVal::Int(2000)));
        assert_eq!(stats.get("累计回收"), Some(&LingVal::Int(100_000)));
    }
}
