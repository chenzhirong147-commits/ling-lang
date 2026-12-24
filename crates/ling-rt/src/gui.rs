//! 灵语（Ling）通用原生桌面 GUI 标准库（零第三方依赖）
//!
//! 完整支持纯 `.ling` 编写 Windows 原生桌面软件：
//! - 窗口与基础控件：`建窗口`、`加标签`、`加输入框`、`加按钮`、`运行窗口`、`关窗口`
//! - 增强控件：`加多行框`、`加下拉框`、`加列表框`
//! - 动态操作：`设文本`、`取文本`、`追加文本`、`设样式`、`设列表`
//! - 系统交互：`绑按键`、`写剪贴板`、`弹提示`、`选文件`、`选保存文件`
//! - 后台并发：`异步执行`（后台线程执行灵语函数/闭包，通过 PostMessage 安全刷新 UI）

use crate::{call_registered_fn, clone_runtime_snapshot, init_runtime_from_snapshot, LingVal};
use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug)]
struct LabelWidget {
    id: String,
    text: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    style: String,
}

#[derive(Clone, Debug)]
struct ButtonWidget {
    id: String,
    label: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    callback: String,
    style: String,
}

#[derive(Clone, Debug)]
struct InputWidget {
    id: String,
    text: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    multiline: bool,
    readonly: bool,
    #[cfg(target_os = "windows")]
    hwnd: usize,
}

#[derive(Clone, Debug)]
struct ComboWidget {
    id: String,
    items: Vec<String>,
    selected: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    #[cfg(target_os = "windows")]
    hwnd: usize,
}

#[derive(Clone, Debug)]
struct ListBoxWidget {
    id: String,
    items: Vec<String>,
    callback: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    #[cfg(target_os = "windows")]
    ctrl_id: usize,
    #[cfg(target_os = "windows")]
    hwnd: usize,
}

struct GuiWindowState {
    title: String,
    width: i32,
    height: i32,
    labels: Vec<LabelWidget>,
    buttons: Vec<ButtonWidget>,
    inputs: Vec<InputWidget>,
    combos: Vec<ComboWidget>,
    listboxes: Vec<ListBoxWidget>,
    key_callback: Option<String>,
    hover_btn: Option<usize>,
    pressed_btn: Option<usize>,
    dpi_scale: f32,
    #[cfg(target_os = "windows")]
    hwnd: usize,
}

impl Default for GuiWindowState {
    fn default() -> Self {
        Self {
            title: "灵语窗口".to_string(),
            width: 400,
            height: 300,
            labels: Vec::new(),
            buttons: Vec::new(),
            inputs: Vec::new(),
            combos: Vec::new(),
            listboxes: Vec::new(),
            key_callback: None,
            hover_btn: None,
            pressed_btn: None,
            dpi_scale: 1.0,
            #[cfg(target_os = "windows")]
            hwnd: 0,
        }
    }
}

enum UiOp {
    SetText(String, String),
    AppendText(String, String),
    SetStyle(String, String),
    SetList(String, Vec<String>),
    Alert(String, String),
    Close,
}

static MAIN_HWND: AtomicUsize = AtomicUsize::new(0);
static UI_THREAD_ID: AtomicUsize = AtomicUsize::new(0);
static UI_QUEUE: OnceLock<Mutex<Vec<UiOp>>> = OnceLock::new();

fn ui_queue() -> &'static Mutex<Vec<UiOp>> {
    UI_QUEUE.get_or_init(|| Mutex::new(Vec::new()))
}

fn current_thread_tag() -> usize {
    #[cfg(target_os = "windows")]
    {
        win_backend::current_thread_id() as usize
    }
    #[cfg(not(target_os = "windows"))]
    {
        1
    }
}

fn is_background_ui_call() -> bool {
    let main_tid = UI_THREAD_ID.load(Ordering::Relaxed);
    let main_hwnd = MAIN_HWND.load(Ordering::Relaxed);
    main_tid != 0 && main_hwnd != 0 && current_thread_tag() != main_tid
}

fn enqueue_ui_op(op: UiOp) {
    if let Ok(mut q) = ui_queue().lock() {
        q.push(op);
    }
    #[cfg(target_os = "windows")]
    {
        let hwnd = MAIN_HWND.load(Ordering::Relaxed);
        if hwnd != 0 {
            win_backend::post_sync_message(hwnd);
        }
    }
}

fn drain_ui_queue() {
    let ops: Vec<UiOp> = {
        match ui_queue().lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => return,
        }
    };
    for op in ops {
        match op {
            UiOp::SetText(id, text) => {
                set_text(&id, text);
            }
            UiOp::AppendText(id, text) => {
                append_text(&id, text);
            }
            UiOp::SetStyle(id, style) => {
                set_style(&id, style);
            }
            UiOp::SetList(id, items) => {
                set_list(&id, items);
            }
            UiOp::Alert(title, msg) => {
                show_alert(&title, &msg);
            }
            UiOp::Close => {
                close_window();
            }
        }
    }
}

thread_local! {
    static GUI_STATE: RefCell<GuiWindowState> = RefCell::new(GuiWindowState::default());
}

pub fn create_window(title: String, width: i32, height: i32) -> bool {
    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        *st = GuiWindowState {
            title,
            width: width.max(180),
            height: height.max(120),
            ..Default::default()
        };
    });
    true
}

pub fn add_label(id: String, text: String, x: i32, y: i32, w: i32, h: i32, style: String) -> bool {
    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if let Some(existing) = st.labels.iter_mut().find(|l| l.id == id) {
            existing.text = text;
            existing.x = x;
            existing.y = y;
            existing.w = w;
            existing.h = h;
            existing.style = style;
        } else {
            st.labels.push(LabelWidget {
                id,
                text,
                x,
                y,
                w,
                h,
                style,
            });
        }
    });
    request_repaint();
    true
}

pub fn add_input(id: String, text: String, x: i32, y: i32, w: i32, h: i32) -> bool {
    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.inputs.push(InputWidget {
            id,
            text,
            x,
            y,
            w,
            h,
            multiline: false,
            readonly: false,
            #[cfg(target_os = "windows")]
            hwnd: 0,
        });
    });
    true
}

#[allow(clippy::too_many_arguments)]
pub fn add_textarea(
    id: String,
    text: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    readonly: bool,
) -> bool {
    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.inputs.push(InputWidget {
            id,
            text,
            x,
            y,
            w,
            h,
            multiline: true,
            readonly,
            #[cfg(target_os = "windows")]
            hwnd: 0,
        });
    });
    true
}

#[allow(clippy::too_many_arguments)]
pub fn add_combo(
    id: String,
    items: Vec<String>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    selected: usize,
) -> bool {
    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let sel = if items.is_empty() {
            0
        } else {
            selected.min(items.len() - 1)
        };
        st.combos.push(ComboWidget {
            id,
            items,
            selected: sel,
            x,
            y,
            w,
            h,
            #[cfg(target_os = "windows")]
            hwnd: 0,
        });
    });
    true
}

#[allow(clippy::too_many_arguments)]
pub fn add_listbox(
    id: String,
    items: Vec<String>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    callback: String,
) -> bool {
    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        let ctrl_id = 3000 + st.listboxes.len();
        st.listboxes.push(ListBoxWidget {
            id,
            items,
            callback,
            x,
            y,
            w,
            h,
            #[cfg(target_os = "windows")]
            ctrl_id,
            #[cfg(target_os = "windows")]
            hwnd: 0,
        });
    });
    true
}

#[allow(clippy::too_many_arguments)]
pub fn add_button(
    id: String,
    label: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    callback: String,
    style: String,
) -> bool {
    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.buttons.push(ButtonWidget {
            id,
            label,
            x,
            y,
            w,
            h,
            callback,
            style,
        });
    });
    request_repaint();
    true
}

pub fn set_text(id: &str, text: String) -> bool {
    if is_background_ui_call() {
        enqueue_ui_op(UiOp::SetText(id.to_string(), text));
        return true;
    }

    let mut found = false;
    #[cfg(target_os = "windows")]
    let mut input_hwnd: usize = 0;
    #[cfg(target_os = "windows")]
    let mut is_multiline = false;
    #[cfg(target_os = "windows")]
    let mut combo_select: Option<(usize, usize)> = None;

    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if let Some(lbl) = st.labels.iter_mut().find(|l| l.id == id) {
            lbl.text = text.clone();
            found = true;
        } else if let Some(btn) = st.buttons.iter_mut().find(|b| b.id == id) {
            btn.label = text.clone();
            found = true;
        } else if let Some(inp) = st.inputs.iter_mut().find(|i| i.id == id) {
            inp.text = text.clone();
            #[cfg(target_os = "windows")]
            {
                input_hwnd = inp.hwnd;
                is_multiline = inp.multiline;
            }
            found = true;
        } else if let Some(cb) = st.combos.iter_mut().find(|c| c.id == id) {
            if let Some(idx) = cb.items.iter().position(|it| it == &text) {
                cb.selected = idx;
                #[cfg(target_os = "windows")]
                if cb.hwnd != 0 {
                    combo_select = Some((cb.hwnd, idx));
                }
            }
            found = true;
        }
    });

    #[cfg(target_os = "windows")]
    {
        if input_hwnd != 0 {
            let win_text = if is_multiline {
                normalize_crlf(&text)
            } else {
                text.clone()
            };
            win_backend::set_native_control_text(input_hwnd, &win_text);
        }
        if let Some((hwnd, idx)) = combo_select {
            win_backend::combo_set_cursel(hwnd, idx);
        }
    }

    if found {
        request_repaint();
    }
    found
}

pub fn append_text(id: &str, chunk: String) -> bool {
    if is_background_ui_call() {
        enqueue_ui_op(UiOp::AppendText(id.to_string(), chunk));
        return true;
    }

    let cur = get_text(id);
    let next = format!("{}{}", cur, chunk);
    let ok = set_text(id, next);

    #[cfg(target_os = "windows")]
    {
        let input_hwnd = GUI_STATE.with(|cell| {
            cell.borrow()
                .inputs
                .iter()
                .find(|i| i.id == id && i.multiline)
                .map(|i| i.hwnd)
                .unwrap_or(0)
        });
        if input_hwnd != 0 {
            win_backend::scroll_edit_to_bottom(input_hwnd);
        }
    }
    ok
}

pub fn set_list(id: &str, items: Vec<String>) -> bool {
    if is_background_ui_call() {
        enqueue_ui_op(UiOp::SetList(id.to_string(), items));
        return true;
    }

    #[cfg(target_os = "windows")]
    let mut combo_hwnd: usize = 0;
    #[cfg(target_os = "windows")]
    let mut lb_hwnd: usize = 0;
    let mut found = false;

    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if let Some(cb) = st.combos.iter_mut().find(|c| c.id == id) {
            cb.items = items.clone();
            cb.selected = 0;
            #[cfg(target_os = "windows")]
            {
                combo_hwnd = cb.hwnd;
            }
            found = true;
        } else if let Some(lb) = st.listboxes.iter_mut().find(|l| l.id == id) {
            lb.items = items.clone();
            #[cfg(target_os = "windows")]
            {
                lb_hwnd = lb.hwnd;
            }
            found = true;
        }
    });

    #[cfg(target_os = "windows")]
    {
        if combo_hwnd != 0 {
            win_backend::combo_reset_items(combo_hwnd, &items, 0);
        }
        if lb_hwnd != 0 {
            win_backend::listbox_reset_items(lb_hwnd, &items);
        }
    }
    found
}

pub fn set_style(id: &str, style: String) -> bool {
    if is_background_ui_call() {
        enqueue_ui_op(UiOp::SetStyle(id.to_string(), style));
        return true;
    }

    let mut found = false;
    GUI_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if let Some(lbl) = st.labels.iter_mut().find(|l| l.id == id) {
            lbl.style = style.clone();
            found = true;
        } else if let Some(btn) = st.buttons.iter_mut().find(|b| b.id == id) {
            btn.style = style.clone();
            found = true;
        }
    });
    if found {
        request_repaint();
    }
    found
}

pub fn get_text(id: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        let input_hwnd = GUI_STATE.with(|cell| {
            cell.borrow()
                .inputs
                .iter()
                .find(|i| i.id == id)
                .map(|i| i.hwnd)
                .unwrap_or(0)
        });
        if input_hwnd != 0 {
            return win_backend::get_native_control_text(input_hwnd).replace("\r\n", "\n");
        }
        let combo_info = GUI_STATE.with(|cell| {
            cell.borrow()
                .combos
                .iter()
                .find(|c| c.id == id)
                .map(|c| (c.hwnd, c.items.clone(), c.selected))
        });
        if let Some((hwnd, items, sel)) = combo_info {
            if hwnd != 0 {
                if let Some(idx) = win_backend::combo_get_cursel(hwnd) {
                    return items.get(idx).cloned().unwrap_or_default();
                }
            }
            return items.get(sel).cloned().unwrap_or_default();
        }
        let lb_info = GUI_STATE.with(|cell| {
            cell.borrow()
                .listboxes
                .iter()
                .find(|l| l.id == id)
                .map(|l| (l.hwnd, l.items.clone()))
        });
        if let Some((hwnd, items)) = lb_info {
            if hwnd != 0 {
                if let Some(idx) = win_backend::listbox_get_cursel(hwnd) {
                    return items.get(idx).cloned().unwrap_or_default();
                }
            }
            return String::new();
        }
    }

    GUI_STATE.with(|cell| {
        let st = cell.borrow();
        if let Some(lbl) = st.labels.iter().find(|l| l.id == id) {
            return lbl.text.clone();
        }
        if let Some(btn) = st.buttons.iter().find(|b| b.id == id) {
            return btn.label.clone();
        }
        if let Some(inp) = st.inputs.iter().find(|i| i.id == id) {
            return inp.text.clone();
        }
        if let Some(cb) = st.combos.iter().find(|c| c.id == id) {
            return cb.items.get(cb.selected).cloned().unwrap_or_default();
        }
        String::new()
    })
}

pub fn bind_key_callback(callback: String) -> bool {
    GUI_STATE.with(|cell| {
        cell.borrow_mut().key_callback = if callback.is_empty() {
            None
        } else {
            Some(callback)
        };
    });
    true
}

pub fn copy_clipboard(text: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        return win_backend::copy_clipboard(text);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = text;
        false
    }
}

pub fn show_alert(title: &str, message: &str) -> bool {
    if is_background_ui_call() {
        enqueue_ui_op(UiOp::Alert(title.to_string(), message.to_string()));
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        win_backend::show_alert(title, message);
        true
    }
    #[cfg(not(target_os = "windows"))]
    {
        println!("[{}] {}", title, message);
        true
    }
}

pub fn open_file_dialog(title: &str, filter: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        win_backend::open_file_dialog(title, filter)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, filter);
        String::new()
    }
}

pub fn save_file_dialog(title: &str, default_name: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        win_backend::save_file_dialog(title, default_name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, default_name);
        String::new()
    }
}

pub fn close_window() -> bool {
    if is_background_ui_call() {
        enqueue_ui_op(UiOp::Close);
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        let hwnd = MAIN_HWND.load(Ordering::Relaxed);
        if hwnd != 0 {
            win_backend::post_close(hwnd);
            return true;
        }
    }
    false
}

/// 在后台线程异步执行灵语函数名或闭包，避免阻塞桌面界面
pub fn spawn_async_task(target: LingVal, arg: Option<LingVal>) -> bool {
    let snapshot = clone_runtime_snapshot();
    let app_kv = crate::export_app_state();
    std::thread::spawn(move || {
        if let Some(snap) = snapshot {
            init_runtime_from_snapshot(snap);
        }
        crate::import_app_state(app_kv);
        let arg_slice: Vec<LingVal> = arg.into_iter().collect();
        match target {
            LingVal::Str(fn_name) => {
                if let Err(e) = call_registered_fn(&fn_name, &arg_slice) {
                    eprintln!("[灵语异步执行错误] {}: {}", fn_name, e);
                }
            }
            LingVal::Closure { .. } => {
                if let Err(e) = crate::invoke_closure_val(&target, &arg_slice) {
                    eprintln!("[灵语异步闭包错误] {}", e);
                }
            }
            _ => {}
        }
    });
    true
}

pub fn run_window() -> bool {
    #[cfg(target_os = "windows")]
    {
        win_backend::run_event_loop()
    }
    #[cfg(not(target_os = "windows"))]
    {
        eprintln!("[灵语 GUI] 当前操作系统暂未启用原生桌面窗口后端（当前已支持 Windows 原生 Win32 GUI）。");
        false
    }
}

#[cfg(target_os = "windows")]
fn normalize_crlf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn request_repaint() {
    #[cfg(target_os = "windows")]
    {
        let hwnd = GUI_STATE.with(|cell| cell.borrow().hwnd);
        if hwnd != 0 {
            win_backend::invalidate(hwnd);
        }
    }
}

fn invoke_ling_callback(callback: &str, arg: &str) {
    if callback.is_empty() {
        return;
    }
    if let Err(err) = call_registered_fn(callback, &[LingVal::Str(arg.to_string())]) {
        eprintln!("[灵语 GUI 回调错误] {}: {}", callback, err);
    }
}

// ============================================================
// Windows 原生 Win32 现代双缓冲 GUI 后端
// ============================================================

#[cfg(target_os = "windows")]
mod win_backend {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    type HWND = *mut c_void;
    type HDC = *mut c_void;
    type HINSTANCE = *mut c_void;
    type HICON = *mut c_void;
    type HCURSOR = *mut c_void;
    type HBRUSH = *mut c_void;
    type HPEN = *mut c_void;
    type HFONT = *mut c_void;
    type HBITMAP = *mut c_void;
    type HGDIOBJ = *mut c_void;
    type HMENU = *mut c_void;
    type HGLOBAL = *mut c_void;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;
    type UINT = u32;
    type DWORD = u32;
    type WORD = u16;
    type BOOL = i32;
    type COLORREF = u32;

    const WS_OVERLAPPED: DWORD = 0x00000000;
    const WS_CAPTION: DWORD = 0x00C00000;
    const WS_SYSMENU: DWORD = 0x00080000;
    const WS_MINIMIZEBOX: DWORD = 0x00020000;
    const WS_VISIBLE: DWORD = 0x10000000;
    const WS_CHILD: DWORD = 0x40000000;
    const WS_BORDER: DWORD = 0x00800000;
    const WS_VSCROLL: DWORD = 0x00200000;
    const WS_TABSTOP: DWORD = 0x00010000;

    const ES_MULTILINE: DWORD = 0x0004;
    const ES_AUTOVSCROLL: DWORD = 0x0040;
    const ES_AUTOHSCROLL: DWORD = 0x0080;
    const ES_READONLY: DWORD = 0x0800;
    const ES_WANTRETURN: DWORD = 0x1000;
    const EM_SETSEL: UINT = 0x00B1;
    const EM_SCROLLCARET: UINT = 0x00B7;

    const CBS_DROPDOWNLIST: DWORD = 0x0003;
    const CB_ADDSTRING: UINT = 0x0143;
    const CB_RESETCONTENT: UINT = 0x014B;
    const CB_GETCURSEL: UINT = 0x0147;
    const CB_SETCURSEL: UINT = 0x014E;

    const LBS_NOTIFY: DWORD = 0x0001;
    const LB_ADDSTRING: UINT = 0x0180;
    const LB_RESETCONTENT: UINT = 0x0184;
    const LB_GETCURSEL: UINT = 0x0188;
    const LBN_SELCHANGE: usize = 1;

    const WS_STYLE_MAIN: DWORD =
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE;

    const CS_HREDRAW: UINT = 0x0002;
    const CS_VREDRAW: UINT = 0x0001;

    const WM_DESTROY: UINT = 0x0002;
    const WM_CLOSE: UINT = 0x0010;
    const WM_PAINT: UINT = 0x000F;
    const WM_ERASEBKGND: UINT = 0x0014;
    const WM_SETFONT: UINT = 0x0030;
    const WM_COMMAND: UINT = 0x0111;
    const WM_KEYDOWN: UINT = 0x0100;
    const WM_CHAR: UINT = 0x0102;
    const WM_MOUSEMOVE: UINT = 0x0200;
    const WM_LBUTTONDOWN: UINT = 0x0201;
    const WM_LBUTTONUP: UINT = 0x0202;
    const WM_MOUSELEAVE: UINT = 0x02A3;
    const WM_APP_SYNC: UINT = 0x8001;

    const VK_BACK: WPARAM = 0x08;
    const VK_RETURN: WPARAM = 0x0D;
    const VK_ESCAPE: WPARAM = 0x1B;
    const VK_DELETE: WPARAM = 0x2E;
    const VK_CONTROL: i32 = 0x11;

    const IDC_ARROW: usize = 32512;
    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const LOGPIXELSX: i32 = 88;
    const TRANSPARENT: i32 = 1;
    const PS_SOLID: i32 = 0;
    const SRCCOPY: DWORD = 0x00CC0020;

    const DT_LEFT: UINT = 0x0000;
    const DT_CENTER: UINT = 0x0001;
    const DT_RIGHT: UINT = 0x0002;
    const DT_VCENTER: UINT = 0x0004;
    const DT_SINGLELINE: UINT = 0x0020;
    const DT_NOPREFIX: UINT = 0x0800;
    const DT_END_ELLIPSIS: UINT = 0x00008000;

    const TME_LEAVE: DWORD = 0x00000002;
    const CF_UNICODETEXT: UINT = 13;
    const GMEM_MOVEABLE: UINT = 0x0002;

    const OFN_PATHMUSTEXIST: DWORD = 0x00000800;
    const OFN_FILEMUSTEXIST: DWORD = 0x00001000;
    const OFN_OVERWRITEPROMPT: DWORD = 0x00000002;
    const OFN_NOCHANGEDIR: DWORD = 0x00000008;

    const CLEARTYPE_QUALITY: DWORD = 5;
    const DEFAULT_CHARSET: DWORD = 1;
    const OUT_TT_PRECIS: DWORD = 4;
    const CLIP_DEFAULT_PRECIS: DWORD = 0;
    const DEFAULT_PITCH: DWORD = 0;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct POINT {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct PAINTSTRUCT {
        hdc: HDC,
        f_erase: BOOL,
        rc_paint: RECT,
        f_restore: BOOL,
        f_inc_update: BOOL,
        rgb_reserved: [u8; 32],
    }

    #[repr(C)]
    struct MSG {
        hwnd: HWND,
        message: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
        time: DWORD,
        pt: POINT,
    }

    #[repr(C)]
    struct WNDCLASSEXW {
        cb_size: UINT,
        style: UINT,
        lpfn_wnd_proc: extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: HINSTANCE,
        h_icon: HICON,
        h_cursor: HCURSOR,
        hbr_background: HBRUSH,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: HICON,
    }

    #[repr(C)]
    struct TRACKMOUSEEVENT {
        cb_size: DWORD,
        dw_flags: DWORD,
        hwnd_track: HWND,
        dw_hover_time: DWORD,
    }

    #[repr(C)]
    struct OPENFILENAMEW {
        l_struct_size: DWORD,
        hwnd_owner: HWND,
        h_instance: HINSTANCE,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: DWORD,
        n_filter_index: DWORD,
        lpstr_file: *mut u16,
        n_max_file: DWORD,
        lpstr_file_title: *mut u16,
        n_max_file_title: DWORD,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: DWORD,
        n_file_offset: WORD,
        n_file_extension: WORD,
        lpstr_def_ext: *const u16,
        l_cust_data: LPARAM,
        lpfn_hook: *const c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: DWORD,
        flags_ex: DWORD,
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDPIAware() -> BOOL;
        fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: DWORD,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: DWORD,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: HWND,
            h_menu: HMENU,
            h_instance: HINSTANCE,
            lp_param: *mut c_void,
        ) -> HWND;
        fn AdjustWindowRectEx(
            lp_rect: *mut RECT,
            dw_style: DWORD,
            b_menu: BOOL,
            dw_ex_style: DWORD,
        ) -> BOOL;
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn GetMessageW(
            lp_msg: *mut MSG,
            h_wnd: HWND,
            w_msg_filter_min: UINT,
            w_msg_filter_max: UINT,
        ) -> BOOL;
        fn TranslateMessage(lp_msg: *const MSG) -> BOOL;
        fn DispatchMessageW(lp_msg: *const MSG) -> LRESULT;
        fn DefWindowProcW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
        fn PostQuitMessage(n_exit_code: i32);
        fn PostMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> BOOL;
        fn LoadCursorW(h_instance: HINSTANCE, lp_cursor_name: *const u16) -> HCURSOR;
        fn BeginPaint(h_wnd: HWND, lp_paint: *mut PAINTSTRUCT) -> HDC;
        fn EndPaint(h_wnd: HWND, lp_paint: *const PAINTSTRUCT) -> BOOL;
        fn GetClientRect(h_wnd: HWND, lp_rect: *mut RECT) -> BOOL;
        fn InvalidateRect(h_wnd: HWND, lp_rect: *const RECT, b_erase: BOOL) -> BOOL;
        fn FillRect(hdc: HDC, lprc: *const RECT, hbr: HBRUSH) -> i32;
        fn DrawTextW(
            hdc: HDC,
            lpch_text: *const u16,
            cch_text: i32,
            lprc: *mut RECT,
            format: UINT,
        ) -> i32;
        fn GetDC(h_wnd: HWND) -> HDC;
        fn ReleaseDC(h_wnd: HWND, hdc: HDC) -> i32;
        fn TrackMouseEvent(lp_event_track: *mut TRACKMOUSEEVENT) -> BOOL;
        fn GetKeyState(n_virt_key: i32) -> i16;
        fn MessageBoxW(
            h_wnd: HWND,
            lp_text: *const u16,
            lp_caption: *const u16,
            u_type: UINT,
        ) -> i32;
        fn OpenClipboard(h_wnd_new_owner: HWND) -> BOOL;
        fn EmptyClipboard() -> BOOL;
        fn SetClipboardData(u_format: UINT, h_mem: HGLOBAL) -> HGLOBAL;
        fn CloseClipboard() -> BOOL;
        fn SetWindowTextW(h_wnd: HWND, lp_string: *const u16) -> BOOL;
        fn GetWindowTextLengthW(h_wnd: HWND) -> i32;
        fn GetWindowTextW(h_wnd: HWND, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn SendMessageW(h_wnd: HWND, msg: UINT, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn GetDeviceCaps(hdc: HDC, index: i32) -> i32;
        fn CreateCompatibleDC(hdc: HDC) -> HDC;
        fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
        fn DeleteDC(hdc: HDC) -> BOOL;
        fn BitBlt(
            hdc: HDC,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            hdc_src: HDC,
            x1: i32,
            y1: i32,
            rop: DWORD,
        ) -> BOOL;
        fn CreateSolidBrush(color: COLORREF) -> HBRUSH;
        fn CreatePen(i_style: i32, c_width: i32, color: COLORREF) -> HPEN;
        fn RoundRect(
            hdc: HDC,
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
            width: i32,
            height: i32,
        ) -> BOOL;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
        fn SetBkMode(hdc: HDC, mode: i32) -> i32;
        fn SetTextColor(hdc: HDC, color: COLORREF) -> COLORREF;
        fn CreateFontW(
            c_height: i32,
            c_width: i32,
            c_escapement: i32,
            c_orientation: i32,
            c_weight: i32,
            b_italic: DWORD,
            b_underline: DWORD,
            b_strike_out: DWORD,
            i_char_set: DWORD,
            i_out_precision: DWORD,
            i_clip_precision: DWORD,
            i_quality: DWORD,
            i_pitch_and_family: DWORD,
            psz_face_name: *const u16,
        ) -> HFONT;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> HINSTANCE;
        fn GetCurrentThreadId() -> DWORD;
        fn GlobalAlloc(u_flags: UINT, dw_bytes: usize) -> HGLOBAL;
        fn GlobalLock(h_mem: HGLOBAL) -> *mut c_void;
        fn GlobalUnlock(h_mem: HGLOBAL) -> BOOL;
        fn LoadLibraryA(lp_lib_file_name: *const u8) -> HINSTANCE;
        fn GetProcAddress(h_module: HINSTANCE, lp_proc_name: *const u8) -> *const c_void;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    fn sc(v: i32, scale: f32) -> i32 {
        (v as f32 * scale).round() as i32
    }

    pub fn current_thread_id() -> u32 {
        unsafe { GetCurrentThreadId() }
    }

    pub fn post_sync_message(hwnd: usize) {
        unsafe {
            PostMessageW(hwnd as HWND, WM_APP_SYNC, 0, 0);
        }
    }

    pub fn post_close(hwnd: usize) {
        unsafe {
            PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
        }
    }

    pub fn invalidate(hwnd: usize) {
        unsafe {
            InvalidateRect(hwnd as HWND, null(), 0);
        }
    }

    pub fn set_native_control_text(hwnd: usize, text: &str) {
        unsafe {
            let w = to_wide(text);
            SetWindowTextW(hwnd as HWND, w.as_ptr());
        }
    }

    pub fn scroll_edit_to_bottom(hwnd: usize) {
        unsafe {
            let h = hwnd as HWND;
            let len = GetWindowTextLengthW(h).max(0) as usize;
            SendMessageW(h, EM_SETSEL, len, len as LPARAM);
            SendMessageW(h, EM_SCROLLCARET, 0, 0);
        }
    }

    pub fn get_native_control_text(hwnd: usize) -> String {
        unsafe {
            let h = hwnd as HWND;
            let len = GetWindowTextLengthW(h);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let got = GetWindowTextW(h, buf.as_mut_ptr(), len + 1);
            String::from_utf16_lossy(&buf[..got.max(0) as usize])
        }
    }

    pub fn combo_reset_items(hwnd: usize, items: &[String], selected: usize) {
        unsafe {
            let h = hwnd as HWND;
            SendMessageW(h, CB_RESETCONTENT, 0, 0);
            for it in items {
                let w = to_wide(it);
                SendMessageW(h, CB_ADDSTRING, 0, w.as_ptr() as LPARAM);
            }
            if !items.is_empty() {
                let idx = selected.min(items.len() - 1);
                SendMessageW(h, CB_SETCURSEL, idx, 0);
            }
        }
    }

    pub fn combo_set_cursel(hwnd: usize, idx: usize) {
        unsafe {
            SendMessageW(hwnd as HWND, CB_SETCURSEL, idx, 0);
        }
    }

    pub fn combo_get_cursel(hwnd: usize) -> Option<usize> {
        unsafe {
            let idx = SendMessageW(hwnd as HWND, CB_GETCURSEL, 0, 0);
            if idx >= 0 {
                Some(idx as usize)
            } else {
                None
            }
        }
    }

    pub fn listbox_reset_items(hwnd: usize, items: &[String]) {
        unsafe {
            let h = hwnd as HWND;
            SendMessageW(h, LB_RESETCONTENT, 0, 0);
            for it in items {
                let w = to_wide(it);
                SendMessageW(h, LB_ADDSTRING, 0, w.as_ptr() as LPARAM);
            }
        }
    }

    pub fn listbox_get_cursel(hwnd: usize) -> Option<usize> {
        unsafe {
            let idx = SendMessageW(hwnd as HWND, LB_GETCURSEL, 0, 0);
            if idx >= 0 {
                Some(idx as usize)
            } else {
                None
            }
        }
    }

    pub fn copy_clipboard(text: &str) -> bool {
        unsafe {
            let hwnd = MAIN_HWND.load(Ordering::Relaxed) as HWND;
            if OpenClipboard(hwnd) == 0 {
                return false;
            }
            EmptyClipboard();
            let wide = to_wide(text);
            let bytes = wide.len() * 2;
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            let ok = if !hmem.is_null() {
                let ptr = GlobalLock(hmem) as *mut u16;
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                    GlobalUnlock(hmem);
                    !SetClipboardData(CF_UNICODETEXT, hmem).is_null()
                } else {
                    false
                }
            } else {
                false
            };
            CloseClipboard();
            ok
        }
    }

    pub fn show_alert(title: &str, message: &str) {
        unsafe {
            let hwnd = MAIN_HWND.load(Ordering::Relaxed) as HWND;
            let t = to_wide(title);
            let m = to_wide(message);
            MessageBoxW(hwnd, m.as_ptr(), t.as_ptr(), 0x40);
        }
    }

    fn build_filter_wide(filter: &str) -> Vec<u16> {
        // 支持 "文本文件|*.txt;*.md|所有文件|*.*" 格式，未传时默认所有文件
        let spec = if filter.trim().is_empty() {
            "所有文件 (*.*)|*.*"
        } else {
            filter
        };
        let mut out: Vec<u16> = Vec::new();
        for part in spec.split('|') {
            out.extend(part.encode_utf16());
            out.push(0);
        }
        out.push(0);
        out
    }

    pub fn open_file_dialog(title: &str, filter: &str) -> String {
        unsafe {
            let lib = LoadLibraryA(b"comdlg32.dll\0".as_ptr());
            if lib.is_null() {
                return String::new();
            }
            let sym = GetProcAddress(lib, b"GetOpenFileNameW\0".as_ptr());
            if sym.is_null() {
                return String::new();
            }
            let func: extern "system" fn(*mut OPENFILENAMEW) -> BOOL = std::mem::transmute(sym);
            let mut file_buf = vec![0u16; 2048];
            let title_w = to_wide(if title.is_empty() { "选择文件" } else { title });
            let filter_w = build_filter_wide(filter);
            let mut ofn: OPENFILENAMEW = std::mem::zeroed();
            ofn.l_struct_size = std::mem::size_of::<OPENFILENAMEW>() as DWORD;
            ofn.hwnd_owner = MAIN_HWND.load(Ordering::Relaxed) as HWND;
            ofn.lpstr_filter = filter_w.as_ptr();
            ofn.n_filter_index = 1;
            ofn.lpstr_file = file_buf.as_mut_ptr();
            ofn.n_max_file = file_buf.len() as DWORD;
            ofn.lpstr_title = title_w.as_ptr();
            ofn.flags = OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR;
            if func(&mut ofn) != 0 {
                let end = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
                String::from_utf16_lossy(&file_buf[..end])
            } else {
                String::new()
            }
        }
    }

    pub fn save_file_dialog(title: &str, default_name: &str) -> String {
        unsafe {
            let lib = LoadLibraryA(b"comdlg32.dll\0".as_ptr());
            if lib.is_null() {
                return String::new();
            }
            let sym = GetProcAddress(lib, b"GetSaveFileNameW\0".as_ptr());
            if sym.is_null() {
                return String::new();
            }
            let func: extern "system" fn(*mut OPENFILENAMEW) -> BOOL = std::mem::transmute(sym);
            let mut file_buf = vec![0u16; 2048];
            if !default_name.is_empty() {
                let init: Vec<u16> = default_name.encode_utf16().collect();
                let n = init.len().min(file_buf.len() - 1);
                file_buf[..n].copy_from_slice(&init[..n]);
            }
            let title_w = to_wide(if title.is_empty() { "保存文件" } else { title });
            let filter_w = build_filter_wide("所有文件 (*.*)|*.*");
            let mut ofn: OPENFILENAMEW = std::mem::zeroed();
            ofn.l_struct_size = std::mem::size_of::<OPENFILENAMEW>() as DWORD;
            ofn.hwnd_owner = MAIN_HWND.load(Ordering::Relaxed) as HWND;
            ofn.lpstr_filter = filter_w.as_ptr();
            ofn.n_filter_index = 1;
            ofn.lpstr_file = file_buf.as_mut_ptr();
            ofn.n_max_file = file_buf.len() as DWORD;
            ofn.lpstr_title = title_w.as_ptr();
            ofn.flags = OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR;
            if func(&mut ofn) != 0 {
                let end = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
                String::from_utf16_lossy(&file_buf[..end])
            } else {
                String::new()
            }
        }
    }

    unsafe fn make_font(px: i32, weight: i32, face: &str) -> HFONT {
        let face_w = to_wide(face);
        CreateFontW(
            -px,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_TT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH,
            face_w.as_ptr(),
        )
    }

    unsafe fn draw_rounded_box(
        hdc: HDC,
        r: RECT,
        radius: i32,
        fill: COLORREF,
        border: COLORREF,
    ) {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_b = SelectObject(hdc, brush as HGDIOBJ);
        let old_p = SelectObject(hdc, pen as HGDIOBJ);
        RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius, radius);
        SelectObject(hdc, old_b);
        SelectObject(hdc, old_p);
        DeleteObject(brush as HGDIOBJ);
        DeleteObject(pen as HGDIOBJ);
    }

    unsafe fn draw_text_line(
        hdc: HDC,
        text: &str,
        mut rect: RECT,
        font: HFONT,
        color: COLORREF,
        flags: UINT,
    ) {
        let old_f = SelectObject(hdc, font as HGDIOBJ);
        SetTextColor(hdc, color);
        let wide = to_wide(text);
        DrawTextW(hdc, wide.as_ptr(), (wide.len() - 1) as i32, &mut rect, flags);
        SelectObject(hdc, old_f);
    }

    fn hit_test_button(st: &GuiWindowState, x: i32, y: i32) -> Option<usize> {
        let s = st.dpi_scale;
        for (i, b) in st.buttons.iter().enumerate() {
            let l = sc(b.x, s);
            let t = sc(b.y, s);
            let r = l + sc(b.w, s);
            let bt = t + sc(b.h, s);
            if x >= l && x < r && y >= t && y < bt {
                return Some(i);
            }
        }
        None
    }

    unsafe fn paint_window(hwnd: HWND, st: &GuiWindowState) {
        let mut ps = std::mem::zeroed::<PAINTSTRUCT>();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client);
        let w = client.right - client.left;
        let h = client.bottom - client.top;

        let mem_dc = CreateCompatibleDC(hdc);
        let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, mem_bmp as HGDIOBJ);
        SetBkMode(mem_dc, TRANSPARENT);

        let scale = st.dpi_scale;

        let bg = CreateSolidBrush(rgb(243, 243, 243));
        FillRect(mem_dc, &client, bg);
        DeleteObject(bg as HGDIOBJ);

        for lbl in &st.labels {
            let r = RECT {
                left: sc(lbl.x, scale),
                top: sc(lbl.y, scale),
                right: sc(lbl.x + lbl.w, scale),
                bottom: sc(lbl.y + lbl.h, scale),
            };
            if lbl.style.contains("卡片") {
                draw_rounded_box(
                    mem_dc,
                    r,
                    sc(12, scale),
                    rgb(255, 255, 255),
                    rgb(226, 226, 226),
                );
            }
            if lbl.text.is_empty() {
                continue;
            }
            let char_len = lbl.text.chars().count();
            let px = if lbl.style.contains("自适应") {
                if lbl.style.contains("红字") {
                    sc(21, scale)
                } else if char_len <= 11 {
                    sc(38, scale)
                } else if char_len <= 15 {
                    sc(30, scale)
                } else if char_len <= 20 {
                    sc(24, scale)
                } else {
                    sc(19, scale)
                }
            } else if lbl.style.contains("特大字") {
                sc(36, scale)
            } else if lbl.style.contains("大字") {
                sc(28, scale)
            } else if lbl.style.contains("中字") {
                sc(15, scale)
            } else if lbl.style.contains("小字") {
                sc(11, scale)
            } else {
                sc(14, scale)
            };

            let weight = if lbl.style.contains("粗体")
                || lbl.style.contains("自适应")
                || lbl.style.contains("特大字")
            {
                600
            } else {
                400
            };
            let face = if lbl.style.contains("数字") && !lbl.style.contains("红字") {
                "Segoe UI"
            } else {
                "Microsoft YaHei UI"
            };
            let color = if lbl.style.contains("红字") {
                rgb(196, 43, 28)
            } else if lbl.style.contains("淡灰") {
                rgb(138, 144, 154)
            } else if lbl.style.contains("次灰") {
                rgb(108, 114, 124)
            } else {
                rgb(26, 26, 26)
            };
            let align = if lbl.style.contains("右对齐") {
                DT_RIGHT
            } else if lbl.style.contains("居中") {
                DT_CENTER
            } else {
                DT_LEFT
            };
            let pad = if lbl.style.contains("卡片") {
                sc(14, scale)
            } else {
                sc(4, scale)
            };
            let text_rect = RECT {
                left: r.left + pad,
                top: r.top,
                right: r.right - pad,
                bottom: r.bottom,
            };
            let font = make_font(px, weight, face);
            draw_text_line(
                mem_dc,
                &lbl.text,
                text_rect,
                font,
                color,
                align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            DeleteObject(font as HGDIOBJ);
        }

        let radius = sc(10, scale);
        for (i, btn) in st.buttons.iter().enumerate() {
            let r = RECT {
                left: sc(btn.x, scale),
                top: sc(btn.y, scale),
                right: sc(btn.x + btn.w, scale),
                bottom: sc(btn.y + btn.h, scale),
            };
            let is_hover = st.hover_btn == Some(i);
            let is_pressed = st.pressed_btn == Some(i);

            let (fill, border, text_color, weight) = if btn.style.contains("主色") {
                let f = if is_pressed {
                    rgb(0, 90, 158)
                } else if is_hover {
                    rgb(24, 117, 197)
                } else {
                    rgb(0, 103, 192)
                };
                (f, rgb(0, 90, 158), rgb(255, 255, 255), 600)
            } else if btn.style.contains("危险") {
                let f = if is_pressed {
                    rgb(230, 230, 230)
                } else if is_hover {
                    rgb(241, 241, 241)
                } else {
                    rgb(249, 249, 249)
                };
                (f, rgb(225, 225, 225), rgb(196, 43, 28), 600)
            } else if btn.style.contains("功能") {
                let f = if is_pressed {
                    rgb(230, 230, 230)
                } else if is_hover {
                    rgb(241, 241, 241)
                } else {
                    rgb(249, 249, 249)
                };
                (f, rgb(225, 225, 225), rgb(32, 32, 32), 500)
            } else {
                let f = if is_pressed {
                    rgb(236, 236, 236)
                } else if is_hover {
                    rgb(248, 248, 248)
                } else {
                    rgb(255, 255, 255)
                };
                (f, rgb(228, 228, 228), rgb(26, 26, 26), 600)
            };

            let font_px = if btn.label.chars().count() <= 2 {
                sc(22, scale)
            } else {
                sc(14, scale)
            };
            let face = if btn.label.chars().count() <= 2 {
                "Segoe UI"
            } else {
                "Microsoft YaHei UI"
            };
            let font = make_font(font_px, weight, face);
            draw_rounded_box(mem_dc, r, radius, fill, border);
            draw_text_line(
                mem_dc,
                &btn.label,
                r,
                font,
                text_color,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            DeleteObject(font as HGDIOBJ);
        }

        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(mem_bmp as HGDIOBJ);
        DeleteDC(mem_dc);
        EndPaint(hwnd, &ps);
    }

    extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        unsafe {
            match msg {
                WM_ERASEBKGND => 1,
                WM_APP_SYNC => {
                    drain_ui_queue();
                    0
                }
                WM_PAINT => {
                    GUI_STATE.with(|cell| {
                        let st = cell.borrow();
                        paint_window(hwnd, &st);
                    });
                    0
                }
                WM_COMMAND => {
                    let ctrl_id = w_param & 0xFFFF;
                    let code = (w_param >> 16) & 0xFFFF;
                    if code == LBN_SELCHANGE {
                        let triggered = GUI_STATE.with(|cell| {
                            let st = cell.borrow();
                            st.listboxes
                                .iter()
                                .find(|lb| lb.ctrl_id == ctrl_id)
                                .and_then(|lb| {
                                    let idx = listbox_get_cursel(lb.hwnd)?;
                                    let val = lb.items.get(idx)?.clone();
                                    Some((lb.callback.clone(), val))
                                })
                        });
                        if let Some((cb, val)) = triggered {
                            invoke_ling_callback(&cb, &val);
                        }
                    }
                    0
                }
                WM_MOUSEMOVE => {
                    let x = (l_param & 0xFFFF) as i16 as i32;
                    let y = ((l_param >> 16) & 0xFFFF) as i16 as i32;
                    let mut tme = TRACKMOUSEEVENT {
                        cb_size: std::mem::size_of::<TRACKMOUSEEVENT>() as DWORD,
                        dw_flags: TME_LEAVE,
                        hwnd_track: hwnd,
                        dw_hover_time: 0,
                    };
                    TrackMouseEvent(&mut tme);

                    let changed = GUI_STATE.with(|cell| {
                        let mut st = cell.borrow_mut();
                        let nh = hit_test_button(&st, x, y);
                        if nh != st.hover_btn {
                            st.hover_btn = nh;
                            true
                        } else {
                            false
                        }
                    });
                    if changed {
                        InvalidateRect(hwnd, null(), 0);
                    }
                    0
                }
                WM_MOUSELEAVE => {
                    let changed = GUI_STATE.with(|cell| {
                        let mut st = cell.borrow_mut();
                        if st.hover_btn.is_some() || st.pressed_btn.is_some() {
                            st.hover_btn = None;
                            st.pressed_btn = None;
                            true
                        } else {
                            false
                        }
                    });
                    if changed {
                        InvalidateRect(hwnd, null(), 0);
                    }
                    0
                }
                WM_LBUTTONDOWN => {
                    let x = (l_param & 0xFFFF) as i16 as i32;
                    let y = ((l_param >> 16) & 0xFFFF) as i16 as i32;
                    GUI_STATE.with(|cell| {
                        let mut st = cell.borrow_mut();
                        st.pressed_btn = hit_test_button(&st, x, y);
                    });
                    InvalidateRect(hwnd, null(), 0);
                    0
                }
                WM_LBUTTONUP => {
                    let x = (l_param & 0xFFFF) as i16 as i32;
                    let y = ((l_param >> 16) & 0xFFFF) as i16 as i32;
                    let triggered: Option<(String, String)> = GUI_STATE.with(|cell| {
                        let mut st = cell.borrow_mut();
                        let hit = hit_test_button(&st, x, y);
                        let pressed = st.pressed_btn.take();
                        if let (Some(h), Some(p)) = (hit, pressed) {
                            if h == p {
                                let b = &st.buttons[h];
                                return Some((b.callback.clone(), b.id.clone()));
                            }
                        }
                        None
                    });
                    if let Some((cb, id)) = triggered {
                        invoke_ling_callback(&cb, &id);
                    }
                    InvalidateRect(hwnd, null(), 0);
                    0
                }
                WM_KEYDOWN => {
                    let ctrl = (GetKeyState(VK_CONTROL) as u16 & 0x8000) != 0;
                    let key_name: Option<&str> = if ctrl && w_param == ('C' as usize) {
                        Some("Ctrl+C")
                    } else {
                        match w_param {
                            VK_RETURN => Some("Enter"),
                            VK_BACK => Some("Backspace"),
                            VK_ESCAPE => Some("Escape"),
                            VK_DELETE => Some("Delete"),
                            _ => None,
                        }
                    };
                    if let Some(k) = key_name {
                        let cb = GUI_STATE.with(|c| c.borrow().key_callback.clone());
                        if let Some(cb_name) = cb {
                            invoke_ling_callback(&cb_name, k);
                            InvalidateRect(hwnd, null(), 0);
                        }
                    }
                    0
                }
                WM_CHAR => {
                    let ch = char::from_u32(w_param as u32).unwrap_or('\0');
                    if !ch.is_control() {
                        let cb = GUI_STATE.with(|c| c.borrow().key_callback.clone());
                        if let Some(cb_name) = cb {
                            let s = ch.to_string();
                            invoke_ling_callback(&cb_name, &s);
                            InvalidateRect(hwnd, null(), 0);
                        }
                    }
                    0
                }
                WM_DESTROY => {
                    MAIN_HWND.store(0, Ordering::Relaxed);
                    UI_THREAD_ID.store(0, Ordering::Relaxed);
                    GUI_STATE.with(|c| c.borrow_mut().hwnd = 0);
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, w_param, l_param),
            }
        }
    }

    pub fn run_event_loop() -> bool {
        unsafe {
            SetProcessDPIAware();
            let screen_dc = GetDC(null_mut());
            let dpi = if !screen_dc.is_null() {
                let d = GetDeviceCaps(screen_dc, LOGPIXELSX);
                ReleaseDC(null_mut(), screen_dc);
                if d > 0 { d } else { 96 }
            } else {
                96
            };
            let scale = dpi as f32 / 96.0;

            let (title_str, base_w, base_h) = GUI_STATE.with(|cell| {
                let mut st = cell.borrow_mut();
                st.dpi_scale = scale;
                (st.title.clone(), st.width, st.height)
            });

            let h_instance = GetModuleHandleW(null());
            let class_name = to_wide("LingNativeGuiWindow");
            let title_w = to_wide(&title_str);

            let wc = WNDCLASSEXW {
                cb_size: std::mem::size_of::<WNDCLASSEXW>() as UINT,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfn_wnd_proc: wnd_proc,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance,
                h_icon: null_mut(),
                h_cursor: LoadCursorW(null_mut(), IDC_ARROW as *const u16),
                hbr_background: null_mut(),
                lpsz_menu_name: null(),
                lpsz_class_name: class_name.as_ptr(),
                h_icon_sm: null_mut(),
            };
            RegisterClassExW(&wc);

            let mut rc = RECT {
                left: 0,
                top: 0,
                right: sc(base_w, scale),
                bottom: sc(base_h, scale),
            };
            AdjustWindowRectEx(&mut rc, WS_STYLE_MAIN, 0, 0);
            let win_w = rc.right - rc.left;
            let win_h = rc.bottom - rc.top;
            let sx = GetSystemMetrics(SM_CXSCREEN);
            let sy = GetSystemMetrics(SM_CYSCREEN);
            let pos_x = (sx - win_w) / 2;
            let pos_y = (sy - win_h) / 2;

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title_w.as_ptr(),
                WS_STYLE_MAIN,
                pos_x,
                pos_y,
                win_w,
                win_h,
                null_mut(),
                null_mut(),
                h_instance,
                null_mut(),
            );
            if hwnd.is_null() {
                return false;
            }

            UI_THREAD_ID.store(GetCurrentThreadId() as usize, Ordering::Relaxed);
            MAIN_HWND.store(hwnd as usize, Ordering::Relaxed);
            GUI_STATE.with(|c| c.borrow_mut().hwnd = hwnd as usize);

            let edit_cls = to_wide("EDIT");
            let combo_cls = to_wide("COMBOBOX");
            let list_cls = to_wide("LISTBOX");
            let ctrl_font = make_font(sc(15, scale), 400, "Microsoft YaHei UI");

            GUI_STATE.with(|cell| {
                let mut st = cell.borrow_mut();

                // 1. 单行/多行文本框
                for inp in &mut st.inputs {
                    let style = if inp.multiline {
                        let mut s = WS_CHILD
                            | WS_VISIBLE
                            | WS_BORDER
                            | WS_VSCROLL
                            | WS_TABSTOP
                            | ES_MULTILINE
                            | ES_AUTOVSCROLL
                            | ES_WANTRETURN;
                        if inp.readonly {
                            s |= ES_READONLY;
                        }
                        s
                    } else {
                        WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL
                    };
                    let init_text = if inp.multiline {
                        normalize_crlf(&inp.text)
                    } else {
                        inp.text.clone()
                    };
                    let init_w = to_wide(&init_text);
                    let child = CreateWindowExW(
                        0,
                        edit_cls.as_ptr(),
                        init_w.as_ptr(),
                        style,
                        sc(inp.x, scale),
                        sc(inp.y, scale),
                        sc(inp.w, scale),
                        sc(inp.h, scale),
                        hwnd,
                        null_mut(),
                        h_instance,
                        null_mut(),
                    );
                    if !child.is_null() {
                        SendMessageW(child, WM_SETFONT, ctrl_font as WPARAM, 1);
                        inp.hwnd = child as usize;
                    }
                }

                // 2. 下拉选择框
                for cb in &mut st.combos {
                    let drop_h = (cb.h.max(32) + 180).min(300);
                    let child = CreateWindowExW(
                        0,
                        combo_cls.as_ptr(),
                        null(),
                        WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_TABSTOP | CBS_DROPDOWNLIST,
                        sc(cb.x, scale),
                        sc(cb.y, scale),
                        sc(cb.w, scale),
                        sc(drop_h, scale),
                        hwnd,
                        null_mut(),
                        h_instance,
                        null_mut(),
                    );
                    if !child.is_null() {
                        SendMessageW(child, WM_SETFONT, ctrl_font as WPARAM, 1);
                        combo_reset_items(child as usize, &cb.items, cb.selected);
                        cb.hwnd = child as usize;
                    }
                }

                // 3. 列表框
                for lb in &mut st.listboxes {
                    let child = CreateWindowExW(
                        0,
                        list_cls.as_ptr(),
                        null(),
                        WS_CHILD | WS_VISIBLE | WS_BORDER | WS_VSCROLL | WS_TABSTOP | LBS_NOTIFY,
                        sc(lb.x, scale),
                        sc(lb.y, scale),
                        sc(lb.w, scale),
                        sc(lb.h, scale),
                        hwnd,
                        lb.ctrl_id as HMENU,
                        h_instance,
                        null_mut(),
                    );
                    if !child.is_null() {
                        SendMessageW(child, WM_SETFONT, ctrl_font as WPARAM, 1);
                        listbox_reset_items(child as usize, &lb.items);
                        lb.hwnd = child as usize;
                    }
                }
            });

            let mut msg = std::mem::zeroed::<MSG>();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            DeleteObject(ctrl_font as HGDIOBJ);
            true
        }
    }
}
