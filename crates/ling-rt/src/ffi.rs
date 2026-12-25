//! 灵语（Ling）原生 FFI 引擎与安全内存缓冲库（零第三方依赖）
//!
//! 让 `.ling` 代码可以直接加载并调用操作系统 DLL / 动态库（如 Windows 下的
//! `user32.dll`、`kernel32.dll`、`gdi32.dll`、`shell32.dll`、`msvcrt.dll` 或任意第三方 C/Rust DLL）：
//! - 动态库管理：`加载动态库`、`卸载动态库`、`取函数地址`
//! - 外部函数调用：`调动态库`（自动缓存库句柄与符号，支持 0~8 参及浮点签名）、`调函数指针`
//! - 安全原生内存与 C 结构体读写：`分配内存`、`释放内存`、`读内存文本`、`读内存整数`、`写内存整数`

use crate::LingVal;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

struct AllocBlock {
    len: usize,
    _buf: Box<[u8]>,
}

static LIB_CACHE: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
static SYM_CACHE: OnceLock<Mutex<HashMap<(usize, String), usize>>> = OnceLock::new();
static ALLOC_TABLE: OnceLock<Mutex<HashMap<usize, AllocBlock>>> = OnceLock::new();
static CALLBACK_SLOTS: OnceLock<Mutex<Vec<Option<LingVal>>>> = OnceLock::new();

fn callback_slots() -> &'static Mutex<Vec<Option<LingVal>>> {
    CALLBACK_SLOTS.get_or_init(|| Mutex::new(vec![None; 16]))
}

fn dispatch_c_callback(slot: usize, a0: usize, a1: usize, a2: usize, a3: usize) -> isize {
    let target = callback_slots()
        .lock()
        .ok()
        .and_then(|slots| slots.get(slot).cloned().flatten());
    let Some(callee) = target else {
        return 0;
    };
    let args = [
        LingVal::Int(a0 as i64),
        LingVal::Int(a1 as i64),
        LingVal::Int(a2 as i64),
        LingVal::Int(a3 as i64),
    ];
    match crate::invoke_closure_val(&callee, &args) {
        Ok(LingVal::Int(v)) => v as isize,
        Ok(LingVal::Bool(b)) => isize::from(b),
        Ok(LingVal::Float(f)) => f as isize,
        Ok(_) => 0,
        Err(e) => {
            eprintln!("[灵语 FFI 回调错误] {}", e);
            0
        }
    }
}

macro_rules! define_cb_trampolines {
    ($($idx:literal => $fn_name:ident),* $(,)?) => {
        $(
            extern "system" fn $fn_name(a0: usize, a1: usize, a2: usize, a3: usize) -> isize {
                dispatch_c_callback($idx, a0, a1, a2, a3)
            }
        )*
        const CB_TRAMPOLINES: [extern "system" fn(usize, usize, usize, usize) -> isize; 16] = [
            $($fn_name),*
        ];
    };
}

define_cb_trampolines!(
    0 => cb_trampoline_0,
    1 => cb_trampoline_1,
    2 => cb_trampoline_2,
    3 => cb_trampoline_3,
    4 => cb_trampoline_4,
    5 => cb_trampoline_5,
    6 => cb_trampoline_6,
    7 => cb_trampoline_7,
    8 => cb_trampoline_8,
    9 => cb_trampoline_9,
    10 => cb_trampoline_10,
    11 => cb_trampoline_11,
    12 => cb_trampoline_12,
    13 => cb_trampoline_13,
    14 => cb_trampoline_14,
    15 => cb_trampoline_15,
);

/// 为灵语函数名或闭包分配一条原生 C 回调跳板指针（支持 Win32 WndProc 等 4 参原生回调）
pub fn ffi_make_callback(callee: LingVal) -> Result<i64, String> {
    if !matches!(callee, LingVal::Str(_) | LingVal::Closure { .. }) {
        return Err("建回调需要传入函数名或闭包".into());
    }
    let mut slots = callback_slots()
        .lock()
        .map_err(|_| "回调槽位锁异常".to_string())?;
    for (idx, slot) in slots.iter_mut().enumerate() {
        if slot.is_none() {
            *slot = Some(callee);
            return Ok(CB_TRAMPOLINES[idx] as usize as i64);
        }
    }
    // 若 16 个槽位已满，循环复用最后槽位避免报错阻断
    slots[15] = Some(callee);
    Ok(CB_TRAMPOLINES[15] as usize as i64)
}

fn lib_cache() -> &'static Mutex<HashMap<String, usize>> {
    LIB_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sym_cache() -> &'static Mutex<HashMap<(usize, String), usize>> {
    SYM_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn alloc_table() -> &'static Mutex<HashMap<usize, AllocBlock>> {
    ALLOC_TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

// ============================================================
// 一、平台动态库加载后端（Windows kernel32 / Unix libdl）
// ============================================================

#[cfg(target_os = "windows")]
mod os_dl {
    use super::*;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
        fn GetLastError() -> u32;
    }

    pub fn load_library(path: &str) -> Result<usize, String> {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let h = unsafe { LoadLibraryW(wide.as_ptr()) };
        if h.is_null() {
            let code = unsafe { GetLastError() };
            Err(format!("加载动态库 '{}' 失败（Windows 错误码 {}）", path, code))
        } else {
            Ok(h as usize)
        }
    }

    pub fn free_library(handle: usize) -> bool {
        if handle == 0 {
            return false;
        }
        unsafe { FreeLibrary(handle as *mut c_void) != 0 }
    }

    pub fn get_symbol(handle: usize, symbol: &str) -> Result<usize, String> {
        if handle == 0 {
            return Err("无效的动态库句柄（0）".into());
        }
        let mut cstr = symbol.as_bytes().to_vec();
        cstr.push(0);
        let p = unsafe { GetProcAddress(handle as *mut c_void, cstr.as_ptr()) };
        if p.is_null() {
            let code = unsafe { GetLastError() };
            Err(format!(
                "在动态库中找不到导出函数 '{}'（Windows 错误码 {}）",
                symbol, code
            ))
        } else {
            Ok(p as usize)
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod os_dl {
    use super::*;

    const RTLD_NOW: i32 = 2;

    extern "C" {
        fn dlopen(filename: *const u8, flags: i32) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> i32;
        fn dlsym(handle: *mut c_void, symbol: *const u8) -> *const c_void;
    }

    pub fn load_library(path: &str) -> Result<usize, String> {
        let mut cstr = path.as_bytes().to_vec();
        cstr.push(0);
        let h = unsafe { dlopen(cstr.as_ptr(), RTLD_NOW) };
        if h.is_null() {
            Err(format!("加载动态库 '{}' 失败", path))
        } else {
            Ok(h as usize)
        }
    }

    pub fn free_library(handle: usize) -> bool {
        if handle == 0 {
            return false;
        }
        unsafe { dlclose(handle as *mut c_void) == 0 }
    }

    pub fn get_symbol(handle: usize, symbol: &str) -> Result<usize, String> {
        if handle == 0 {
            return Err("无效的动态库句柄（0）".into());
        }
        let mut cstr = symbol.as_bytes().to_vec();
        cstr.push(0);
        let p = unsafe { dlsym(handle as *mut c_void, cstr.as_ptr()) };
        if p.is_null() {
            Err(format!("在动态库中找不到导出函数 '{}'", symbol))
        } else {
            Ok(p as usize)
        }
    }
}

// ============================================================
// 二、公开动态库操作 API
// ============================================================

pub fn ffi_load_lib(name_or_path: &str) -> Result<i64, String> {
    let key = name_or_path.trim();
    if key.is_empty() {
        return Err("动态库名称或路径不能为空".into());
    }
    if let Ok(cache) = lib_cache().lock() {
        if let Some(&h) = cache.get(key) {
            return Ok(h as i64);
        }
    }
    let h = os_dl::load_library(key)?;
    if let Ok(mut cache) = lib_cache().lock() {
        cache.insert(key.to_string(), h);
    }
    Ok(h as i64)
}

pub fn ffi_free_lib(handle: i64) -> bool {
    let h = handle as usize;
    if h == 0 {
        return false;
    }
    if let Ok(mut cache) = lib_cache().lock() {
        cache.retain(|_, v| *v != h);
    }
    if let Ok(mut scache) = sym_cache().lock() {
        scache.retain(|(lh, _), _| *lh != h);
    }
    os_dl::free_library(h)
}

pub fn ffi_get_proc(handle: i64, symbol: &str) -> Result<i64, String> {
    let h = handle as usize;
    let sym = symbol.trim();
    if sym.is_empty() {
        return Err("导出函数名不能为空".into());
    }
    if let Ok(scache) = sym_cache().lock() {
        if let Some(&addr) = scache.get(&(h, sym.to_string())) {
            return Ok(addr as i64);
        }
    }
    let addr = os_dl::get_symbol(h, sym)?;
    if let Ok(mut scache) = sym_cache().lock() {
        scache.insert((h, sym.to_string()), addr);
    }
    Ok(addr as i64)
}

// ============================================================
// 三、安全原生内存缓冲区分配与 C 结构体字段读写
// ============================================================

pub fn mem_alloc(size: usize) -> Result<i64, String> {
    if size == 0 || size > 64 * 1024 * 1024 {
        return Err(format!("内存分配大小无效：{} 字节（允许 1 ~ 64MB）", size));
    }
    let mut boxed = vec![0u8; size].into_boxed_slice();
    let addr = boxed.as_mut_ptr() as usize;
    let mut tbl = alloc_table().lock().map_err(|_| "内存表锁异常".to_string())?;
    tbl.insert(addr, AllocBlock { len: size, _buf: boxed });
    Ok(addr as i64)
}

pub fn mem_free(addr: i64) -> bool {
    let a = addr as usize;
    if a == 0 {
        return false;
    }
    alloc_table()
        .lock()
        .ok()
        .and_then(|mut tbl| tbl.remove(&a))
        .is_some()
}

/// 校验地址是否落在已分配的安全缓冲区内，返回可读/写的最大安全长度；
/// 若是外部 DLL 返回的只读指针（未在 ALLOC_TABLE 中），仅在读取文本时按最大上限谨慎读取。
fn check_managed_bounds(addr: usize, offset: usize, width: usize) -> Result<(), String> {
    if addr == 0 {
        return Err("空指针访问错误（地址为 0）".into());
    }
    let tbl = alloc_table().lock().map_err(|_| "内存表锁异常".to_string())?;
    for (&base, blk) in tbl.iter() {
        if addr >= base && addr < base + blk.len {
            let rel = (addr - base) + offset;
            if rel + width <= blk.len {
                return Ok(());
            }
            return Err(format!(
                "内存访问越界：偏移 {} + {} 字节超出缓冲区大小 {} 字节",
                rel, width, blk.len
            ));
        }
    }
    Ok(())
}

pub fn mem_read_text(addr: i64, is_wide: bool, max_bytes: usize) -> Result<String, String> {
    let a = addr as usize;
    if a == 0 {
        return Ok(String::new());
    }
    let limit = max_bytes.clamp(1, 1024 * 1024);
    if is_wide {
        let max_u16 = limit / 2;
        let ptr = a as *const u16;
        let mut units = Vec::new();
        for i in 0..max_u16 {
            let u = unsafe { *ptr.add(i) };
            if u == 0 {
                break;
            }
            units.push(u);
        }
        Ok(String::from_utf16_lossy(&units))
    } else {
        let ptr = a as *const u8;
        let mut bytes = Vec::new();
        for i in 0..limit {
            let b = unsafe { *ptr.add(i) };
            if b == 0 {
                break;
            }
            bytes.push(b);
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

pub fn mem_read_int(addr: i64, offset: usize, width: usize) -> Result<i64, String> {
    let a = addr as usize;
    if !matches!(width, 1 | 2 | 4 | 8) {
        return Err(format!("读内存整数仅支持 1/2/4/8 字节，当前为 {}", width));
    }
    check_managed_bounds(a, offset, width)?;
    let p = (a + offset) as *const u8;
    unsafe {
        let val = match width {
            1 => *(p as *const i8) as i64,
            2 => std::ptr::read_unaligned(p as *const i16) as i64,
            4 => std::ptr::read_unaligned(p as *const i32) as i64,
            8 => std::ptr::read_unaligned(p as *const i64),
            _ => 0,
        };
        Ok(val)
    }
}

pub fn mem_write_int(addr: i64, offset: usize, val: i64, width: usize) -> Result<bool, String> {
    let a = addr as usize;
    if !matches!(width, 1 | 2 | 4 | 8) {
        return Err(format!("写内存整数仅支持 1/2/4/8 字节，当前为 {}", width));
    }
    check_managed_bounds(a, offset, width)?;
    let p = (a + offset) as *mut u8;
    unsafe {
        match width {
            1 => *(p as *mut i8) = val as i8,
            2 => std::ptr::write_unaligned(p as *mut i16, val as i16),
            4 => std::ptr::write_unaligned(p as *mut i32, val as i32),
            8 => std::ptr::write_unaligned(p as *mut i64, val),
            _ => {}
        }
    }
    Ok(true)
}

pub fn mem_write_text(
    addr: i64,
    offset: usize,
    text: &str,
    is_wide: bool,
) -> Result<i64, String> {
    let a = addr as usize;
    if is_wide {
        let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = units.len() * 2;
        check_managed_bounds(a, offset, byte_len)?;
        let dst = (a + offset) as *mut u16;
        unsafe {
            std::ptr::copy_nonoverlapping(units.as_ptr(), dst, units.len());
        }
        Ok(byte_len as i64)
    } else {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        let byte_len = bytes.len();
        check_managed_bounds(a, offset, byte_len)?;
        let dst = (a + offset) as *mut u8;
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, byte_len);
        }
        Ok(byte_len as i64)
    }
}

// ============================================================
// 四、动态 FFI 调用派发器（支持 0~8 参原生 ABI 与浮点签名）
// ============================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum FfiType {
    Void,
    Int,
    Float,
    CStr,
    WStr,
    Bool,
}

fn parse_ffi_type(s: &str) -> FfiType {
    match s.trim().to_ascii_lowercase().as_str() {
        "无" | "空" | "void" | "" => FfiType::Void,
        "小数" | "浮点" | "f64" | "double" => FfiType::Float,
        "宽文本" | "宽串" | "wstr" | "lpcwstr" | "utf16" => FfiType::WStr,
        "文本" | "窄文本" | "cstr" | "lpcstr" | "utf8" => FfiType::CStr,
        "布尔" | "bool" => FfiType::Bool,
        _ => FfiType::Int, // 整数 / 指针 / 句柄 / i32 / u32 / i64 / u64 / ptr
    }
}

fn infer_ffi_type(v: &LingVal) -> FfiType {
    match v {
        LingVal::Float(_) => FfiType::Float,
        LingVal::Str(_) => FfiType::CStr,
        LingVal::Bool(_) => FfiType::Bool,
        _ => FfiType::Int,
    }
}

pub fn ffi_call_library(
    lib_val: &LingVal,
    symbol: &str,
    ret_type_str: &str,
    arg_vals: &[LingVal],
    arg_type_strs: Option<&[String]>,
) -> Result<LingVal, String> {
    let lib_handle = match lib_val {
        LingVal::Int(h) => *h,
        LingVal::Str(name) => ffi_load_lib(name)?,
        other => {
            return Err(format!(
                "调动态库第 1 参数必须为动态库名或句柄，但得到了 '{}'",
                other.to_display_string()
            ))
        }
    };
    let fn_addr = ffi_get_proc(lib_handle, symbol)?;
    ffi_call_ptr(fn_addr, ret_type_str, arg_vals, arg_type_strs)
}

pub fn ffi_call_ptr(
    fn_addr: i64,
    ret_type_str: &str,
    arg_vals: &[LingVal],
    arg_type_strs: Option<&[String]>,
) -> Result<LingVal, String> {
    let addr = fn_addr as usize;
    if addr == 0 {
        return Err("尝试调用空外部函数指针（地址为 0）".into());
    }
    if arg_vals.len() > 16 {
        return Err(format!(
            "FFI 单次调用最多支持 16 个参数，当前传入 {} 个",
            arg_vals.len()
        ));
    }

    let ret_ty = parse_ffi_type(ret_type_str);
    let mut arg_tys = Vec::with_capacity(arg_vals.len());
    for (i, v) in arg_vals.iter().enumerate() {
        let t = arg_type_strs
            .and_then(|list| list.get(i))
            .map(|s| parse_ffi_type(s))
            .unwrap_or_else(|| infer_ffi_type(v));
        arg_tys.push(t);
    }

    // 保留临时 C 字符串与 UTF-16 宽字符串直到调用结束（防止悬垂指针）
    let mut cstr_arena: Vec<Vec<u8>> = Vec::new();
    let mut wstr_arena: Vec<Vec<u16>> = Vec::new();

    // 优先处理纯双精度浮点签名（如 msvcrt.dll 的 sqrt/sin/cos/pow/fabs）
    let all_float_args = !arg_tys.is_empty() && arg_tys.iter().all(|&t| t == FfiType::Float);
    if ret_ty == FfiType::Float && (arg_tys.is_empty() || all_float_args) {
        let fargs: Vec<f64> = arg_vals.iter().map(val_to_f64).collect();
        let out_f = unsafe {
            match fargs.len() {
                0 => {
                    let f: extern "C" fn() -> f64 = std::mem::transmute(addr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(f64) -> f64 = std::mem::transmute(addr);
                    f(fargs[0])
                }
                2 => {
                    let f: extern "C" fn(f64, f64) -> f64 = std::mem::transmute(addr);
                    f(fargs[0], fargs[1])
                }
                3 => {
                    let f: extern "C" fn(f64, f64, f64) -> f64 = std::mem::transmute(addr);
                    f(fargs[0], fargs[1], fargs[2])
                }
                4 => {
                    let f: extern "C" fn(f64, f64, f64, f64) -> f64 = std::mem::transmute(addr);
                    f(fargs[0], fargs[1], fargs[2], fargs[3])
                }
                _ => return Err("纯浮点 FFI 调用当前最多支持 4 个浮点参数".into()),
            }
        };
        return Ok(LingVal::Float(out_f));
    }

    // 通用整数 / 指针 / 字符串 ABI（x64 下 Windows API 与 C 函数均可按 usize 槽位传入）
    let mut raw_args: Vec<usize> = Vec::with_capacity(arg_vals.len());
    for (v, ty) in arg_vals.iter().zip(arg_tys.iter()) {
        let slot: usize = match ty {
            FfiType::CStr => {
                if matches!(v, LingVal::Null) {
                    0
                } else {
                    let mut buf = v.to_display_string().into_bytes();
                    buf.push(0);
                    let ptr = buf.as_ptr() as usize;
                    cstr_arena.push(buf);
                    ptr
                }
            }
            FfiType::WStr => {
                if matches!(v, LingVal::Null) {
                    0
                } else {
                    let buf: Vec<u16> = v
                        .to_display_string()
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    let ptr = buf.as_ptr() as usize;
                    wstr_arena.push(buf);
                    ptr
                }
            }
            FfiType::Bool => usize::from(v.is_truthy()),
            FfiType::Float => val_to_f64(v).to_bits() as usize,
            FfiType::Int | FfiType::Void => val_to_usize(v),
        };
        raw_args.push(slot);
    }

    let raw_ret: usize = unsafe {
        match raw_args.len() {
            0 => {
                let f: extern "C" fn() -> usize = std::mem::transmute(addr);
                f()
            }
            1 => {
                let f: extern "C" fn(usize) -> usize = std::mem::transmute(addr);
                f(raw_args[0])
            }
            2 => {
                let f: extern "C" fn(usize, usize) -> usize = std::mem::transmute(addr);
                f(raw_args[0], raw_args[1])
            }
            3 => {
                let f: extern "C" fn(usize, usize, usize) -> usize = std::mem::transmute(addr);
                f(raw_args[0], raw_args[1], raw_args[2])
            }
            4 => {
                let f: extern "C" fn(usize, usize, usize, usize) -> usize =
                    std::mem::transmute(addr);
                f(raw_args[0], raw_args[1], raw_args[2], raw_args[3])
            }
            5 => {
                let f: extern "C" fn(usize, usize, usize, usize, usize) -> usize =
                    std::mem::transmute(addr);
                f(
                    raw_args[0],
                    raw_args[1],
                    raw_args[2],
                    raw_args[3],
                    raw_args[4],
                )
            }
            6 => {
                let f: extern "C" fn(usize, usize, usize, usize, usize, usize) -> usize =
                    std::mem::transmute(addr);
                f(
                    raw_args[0],
                    raw_args[1],
                    raw_args[2],
                    raw_args[3],
                    raw_args[4],
                    raw_args[5],
                )
            }
            7 => {
                let f: extern "C" fn(usize, usize, usize, usize, usize, usize, usize) -> usize =
                    std::mem::transmute(addr);
                f(
                    raw_args[0],
                    raw_args[1],
                    raw_args[2],
                    raw_args[3],
                    raw_args[4],
                    raw_args[5],
                    raw_args[6],
                )
            }
            8 => {
                let f: extern "C" fn(
                    usize, usize, usize, usize, usize, usize, usize, usize,
                ) -> usize = std::mem::transmute(addr);
                f(
                    raw_args[0], raw_args[1], raw_args[2], raw_args[3],
                    raw_args[4], raw_args[5], raw_args[6], raw_args[7],
                )
            }
            9 => {
                let f: extern "C" fn(
                    usize, usize, usize, usize, usize, usize, usize, usize, usize,
                ) -> usize = std::mem::transmute(addr);
                f(
                    raw_args[0], raw_args[1], raw_args[2], raw_args[3],
                    raw_args[4], raw_args[5], raw_args[6], raw_args[7],
                    raw_args[8],
                )
            }
            10 => {
                let f: extern "C" fn(
                    usize, usize, usize, usize, usize, usize, usize, usize, usize, usize,
                ) -> usize = std::mem::transmute(addr);
                f(
                    raw_args[0], raw_args[1], raw_args[2], raw_args[3],
                    raw_args[4], raw_args[5], raw_args[6], raw_args[7],
                    raw_args[8], raw_args[9],
                )
            }
            11 => {
                let f: extern "C" fn(
                    usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize,
                ) -> usize = std::mem::transmute(addr);
                f(
                    raw_args[0], raw_args[1], raw_args[2], raw_args[3],
                    raw_args[4], raw_args[5], raw_args[6], raw_args[7],
                    raw_args[8], raw_args[9], raw_args[10],
                )
            }
            12 => {
                let f: extern "C" fn(
                    usize, usize, usize, usize, usize, usize, usize, usize,
                    usize, usize, usize, usize,
                ) -> usize = std::mem::transmute(addr);
                f(
                    raw_args[0], raw_args[1], raw_args[2], raw_args[3],
                    raw_args[4], raw_args[5], raw_args[6], raw_args[7],
                    raw_args[8], raw_args[9], raw_args[10], raw_args[11],
                )
            }
            13 => {
                let f: extern "C" fn(
                    usize, usize, usize, usize, usize, usize, usize, usize,
                    usize, usize, usize, usize, usize,
                ) -> usize = std::mem::transmute(addr);
                f(
                    raw_args[0], raw_args[1], raw_args[2], raw_args[3],
                    raw_args[4], raw_args[5], raw_args[6], raw_args[7],
                    raw_args[8], raw_args[9], raw_args[10], raw_args[11],
                    raw_args[12],
                )
            }
            14 => {
                let f: extern "C" fn(
                    usize, usize, usize, usize, usize, usize, usize, usize,
                    usize, usize, usize, usize, usize, usize,
                ) -> usize = std::mem::transmute(addr);
                f(
                    raw_args[0], raw_args[1], raw_args[2], raw_args[3],
                    raw_args[4], raw_args[5], raw_args[6], raw_args[7],
                    raw_args[8], raw_args[9], raw_args[10], raw_args[11],
                    raw_args[12], raw_args[13],
                )
            }
            15 => {
                let f: extern "C" fn(
                    usize, usize, usize, usize, usize, usize, usize, usize,
                    usize, usize, usize, usize, usize, usize, usize,
                ) -> usize = std::mem::transmute(addr);
                f(
                    raw_args[0], raw_args[1], raw_args[2], raw_args[3],
                    raw_args[4], raw_args[5], raw_args[6], raw_args[7],
                    raw_args[8], raw_args[9], raw_args[10], raw_args[11],
                    raw_args[12], raw_args[13], raw_args[14],
                )
            }
            16 => {
                let f: extern "C" fn(
                    usize, usize, usize, usize, usize, usize, usize, usize,
                    usize, usize, usize, usize, usize, usize, usize, usize,
                ) -> usize = std::mem::transmute(addr);
                f(
                    raw_args[0], raw_args[1], raw_args[2], raw_args[3],
                    raw_args[4], raw_args[5], raw_args[6], raw_args[7],
                    raw_args[8], raw_args[9], raw_args[10], raw_args[11],
                    raw_args[12], raw_args[13], raw_args[14], raw_args[15],
                )
            }
            _ => unreachable!(),
        }
    };

    // 显式保持字符串缓冲区存活到外部调用完成后
    drop(cstr_arena);
    drop(wstr_arena);

    match ret_ty {
        FfiType::Void => Ok(LingVal::Null),
        FfiType::Bool => Ok(LingVal::Bool(raw_ret != 0)),
        FfiType::CStr => Ok(LingVal::str(mem_read_text(raw_ret as i64, false, 65536)?)),
        FfiType::WStr => Ok(LingVal::str(mem_read_text(raw_ret as i64, true, 65536)?)),
        FfiType::Float => Ok(LingVal::Float(f64::from_bits(raw_ret as u64))),
        FfiType::Int => Ok(LingVal::Int(raw_ret as i64)),
    }
}

fn val_to_usize(v: &LingVal) -> usize {
    match v {
        LingVal::Int(i) => *i as usize,
        LingVal::Float(f) => *f as i64 as usize,
        LingVal::Bool(b) => usize::from(*b),
        LingVal::Null => 0,
        LingVal::Str(s) => s.trim().parse::<i64>().unwrap_or(0) as usize,
        _ => 0,
    }
}

fn val_to_f64(v: &LingVal) -> f64 {
    match v {
        LingVal::Float(f) => *f,
        LingVal::Int(i) => *i as f64,
        LingVal::Str(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn test_windows_system_dll_ffi_and_memory() {
        // 1. kernel32.dll -> GetTickCount64
        let ticks = ffi_call_library(
            &LingVal::Str("kernel32.dll".into()),
            "GetTickCount64",
            "整数",
            &[],
            None,
        )
        .unwrap();
        match ticks {
            LingVal::Int(v) => assert!(v > 0),
            other => panic!("expected Int, got {:?}", other),
        }

        // 2. user32.dll -> GetSystemMetrics(0) 屏幕宽度
        let sw = ffi_call_library(
            &LingVal::Str("user32.dll".into()),
            "GetSystemMetrics",
            "整数",
            &[LingVal::Int(0)],
            Some(&["整数".into()]),
        )
        .unwrap();
        match sw {
            LingVal::Int(v) => assert!(v > 0),
            other => panic!("expected Int, got {:?}", other),
        }

        // 3. msvcrt.dll -> strlen + sqrt（浮点）
        let len = ffi_call_library(
            &LingVal::Str("msvcrt.dll".into()),
            "strlen",
            "整数",
            &[LingVal::Str("hello_ling".into())],
            Some(&["文本".into()]),
        )
        .unwrap();
        assert_eq!(len, LingVal::Int(10));

        let sq = ffi_call_library(
            &LingVal::Str("msvcrt.dll".into()),
            "sqrt",
            "小数",
            &[LingVal::Float(144.0)],
            Some(&["小数".into()]),
        )
        .unwrap();
        assert_eq!(sq, LingVal::Float(12.0));

        // 4. 原生缓冲区 + kernel32.dll GetComputerNameW（验证宽字符输出缓冲区 + 写/读内存整数）
        let name_buf = mem_alloc(512).unwrap();
        let len_buf = mem_alloc(8).unwrap();
        mem_write_int(len_buf, 0, 250, 4).unwrap();
        let ok = ffi_call_library(
            &LingVal::Str("kernel32.dll".into()),
            "GetComputerNameW",
            "布尔",
            &[LingVal::Int(name_buf), LingVal::Int(len_buf)],
            Some(&["指针".into(), "指针".into()]),
        )
        .unwrap();
        assert_eq!(ok, LingVal::Bool(true));
        let comp_name = mem_read_text(name_buf, true, 512).unwrap();
        let written_chars = mem_read_int(len_buf, 0, 4).unwrap();
        assert!(!comp_name.is_empty());
        assert_eq!(comp_name.chars().count() as i64, written_chars);
        assert!(mem_free(name_buf));
        assert!(mem_free(len_buf));
    }
}
