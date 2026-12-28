use crate::fmt::{format_source, FmtStyle};
use ling_ast::*;
use ling_parser::{parse, parse_str_with_imports};
use ling_sema::check;
use ling_span::{Diagnostic, Level, Span};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;

/// 零依赖标准 LSP (Language Server Protocol) JSON-RPC 2.0 over stdio 服务器
/// 支持：实时红波浪线诊断、`对象.` / `对象。` 字段自动补全、悬停类型与文档提示、跳转定义
pub fn run_lsp_server() {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut writer = stdout.lock();

    let mut docs: HashMap<String, String> = HashMap::new();

    while let Some(msg) = read_lsp_message(&mut reader) {
        let method = msg["method"].as_str().unwrap_or("");
        let id = msg.get("id").cloned();

        match method {
            "initialize" => {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "capabilities": {
                            "textDocumentSync": 1,
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "referencesProvider": true,
                            "documentSymbolProvider": true,
                            "signatureHelpProvider": {
                                "triggerCharacters": ["（", "(", "，", ","]
                            },
                            "renameProvider": {
                                "prepareProvider": true
                            },
                            "codeActionProvider": true,
                            "documentFormattingProvider": true,
                            "completionProvider": {
                                "triggerCharacters": [".", "。", ":", "："]
                            }
                        },
                        "serverInfo": {
                            "name": "ling-lsp",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                });
                write_lsp_message(&mut writer, &resp);
            }
            "shutdown" => {
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": Value::Null });
                write_lsp_message(&mut writer, &resp);
            }
            "exit" => break,
            "textDocument/didOpen" => {
                if let (Some(uri), Some(text)) = (
                    msg["params"]["textDocument"]["uri"].as_str(),
                    msg["params"]["textDocument"]["text"].as_str(),
                ) {
                    docs.insert(uri.to_string(), text.to_string());
                    publish_diagnostics(&mut writer, uri, text);
                }
            }
            "textDocument/didChange" => {
                if let (Some(uri), Some(text)) = (
                    msg["params"]["textDocument"]["uri"].as_str(),
                    msg["params"]["contentChanges"][0]["text"].as_str(),
                ) {
                    docs.insert(uri.to_string(), text.to_string());
                    publish_diagnostics(&mut writer, uri, text);
                }
            }
            "textDocument/didSave" => {
                if let Some(uri) = msg["params"]["textDocument"]["uri"].as_str() {
                    if let Some(text) = docs.get(uri) {
                        publish_diagnostics(&mut writer, uri, text);
                    }
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = msg["params"]["textDocument"]["uri"].as_str() {
                    docs.remove(uri);
                    let notif = json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/publishDiagnostics",
                        "params": { "uri": uri, "diagnostics": [] }
                    });
                    write_lsp_message(&mut writer, &notif);
                }
            }
            "textDocument/completion" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let line = msg["params"]["position"]["line"].as_u64().unwrap_or(0) as usize;
                let col = msg["params"]["position"]["character"].as_u64().unwrap_or(0) as usize;
                let items = docs
                    .get(uri)
                    .map(|src| compute_completions(src, line, col))
                    .unwrap_or_default();
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "isIncomplete": false, "items": items }
                });
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/hover" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let line = msg["params"]["position"]["line"].as_u64().unwrap_or(0) as usize;
                let col = msg["params"]["position"]["character"].as_u64().unwrap_or(0) as usize;
                let hover = docs
                    .get(uri)
                    .and_then(|src| compute_hover(src, line, col))
                    .unwrap_or(Value::Null);
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": hover });
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/definition" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let line = msg["params"]["position"]["line"].as_u64().unwrap_or(0) as usize;
                let col = msg["params"]["position"]["character"].as_u64().unwrap_or(0) as usize;
                let def = docs
                    .get(uri)
                    .and_then(|src| compute_definition(uri, src, line, col))
                    .unwrap_or(Value::Null);
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": def });
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/formatting" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let edits = docs
                    .get(uri)
                    .map(|src| compute_formatting_edits(src))
                    .unwrap_or_else(|| json!([]));
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": edits });
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/references" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let line = msg["params"]["position"]["line"].as_u64().unwrap_or(0) as usize;
                let col = msg["params"]["position"]["character"].as_u64().unwrap_or(0) as usize;
                let refs = docs
                    .get(uri)
                    .map(|src| compute_references(uri, src, line, col))
                    .unwrap_or_else(|| json!([]));
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": refs });
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/prepareRename" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let line = msg["params"]["position"]["line"].as_u64().unwrap_or(0) as usize;
                let col = msg["params"]["position"]["character"].as_u64().unwrap_or(0) as usize;
                let prep = docs
                    .get(uri)
                    .and_then(|src| compute_prepare_rename(src, line, col))
                    .unwrap_or(Value::Null);
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": prep });
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/rename" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let line = msg["params"]["position"]["line"].as_u64().unwrap_or(0) as usize;
                let col = msg["params"]["position"]["character"].as_u64().unwrap_or(0) as usize;
                let new_name = msg["params"]["newName"].as_str().unwrap_or("");
                let edit = docs
                    .get(uri)
                    .and_then(|src| compute_rename(uri, src, line, col, new_name))
                    .unwrap_or(Value::Null);
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": edit });
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/codeAction" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let actions = docs
                    .get(uri)
                    .map(|src| compute_code_actions(uri, src, &msg["params"]["context"]["diagnostics"]))
                    .unwrap_or_else(|| json!([]));
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": actions });
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/documentSymbol" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let symbols = docs
                    .get(uri)
                    .map(|src| compute_document_symbols(src))
                    .unwrap_or_else(|| json!([]));
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": symbols });
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/signatureHelp" => {
                let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
                let line = msg["params"]["position"]["line"].as_u64().unwrap_or(0) as usize;
                let col = msg["params"]["position"]["character"].as_u64().unwrap_or(0) as usize;
                let sig = docs
                    .get(uri)
                    .and_then(|src| compute_signature_help(src, line, col))
                    .unwrap_or(Value::Null);
                let resp = json!({ "jsonrpc": "2.0", "id": id, "result": sig });
                write_lsp_message(&mut writer, &resp);
            }
            _ => {
                if id.is_some() {
                    let resp = json!({ "jsonrpc": "2.0", "id": id, "result": Value::Null });
                    write_lsp_message(&mut writer, &resp);
                }
            }
        }
    }
}

fn read_lsp_message<R: BufRead>(reader: &mut R) -> Option<Value> {
    let mut content_len: usize = 0;
    loop {
        let mut header = String::new();
        let n = reader.read_line(&mut header).ok()?;
        if n == 0 {
            return None;
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(v) = trimmed.strip_prefix("Content-Length:") {
            content_len = v.trim().parse::<usize>().unwrap_or(0);
        }
    }
    if content_len == 0 {
        return None;
    }
    let mut body = vec![0u8; content_len];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn write_lsp_message<W: Write>(writer: &mut W, msg: &Value) {
    let body = msg.to_string();
    let _ = write!(
        writer,
        "Content-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = writer.flush();
}

fn publish_diagnostics<W: Write>(writer: &mut W, uri: &str, source: &str) {
    let mut diags: Vec<Diagnostic> = Vec::new();
    let parse_res = if let Some(path) = uri_to_path(uri) {
        parse_str_with_imports(source, &path)
    } else {
        parse(source)
    };
    match parse_res {
        Ok(ast) => {
            if let Err(sema_errs) = check(&ast) {
                diags.extend(sema_errs);
            }
        }
        Err(parse_errs) => {
            diags.extend(parse_errs);
        }
    }

    let lsp_diags: Vec<Value> = diags
        .into_iter()
        .map(|d| {
            let start_off = clamp_char_boundary(source, d.span.start);
            let raw_end = if d.span.end > start_off {
                clamp_char_boundary(source, d.span.end)
            } else {
                next_char_boundary(source, start_off)
            };
            let (sl, sc) = offset_to_lsp_pos(source, start_off);
            let (el, ec) = offset_to_lsp_pos(source, raw_end);
            let mut full_msg = format!("[{}] {}", d.code, d.message);
            if let Some(hint) = d.hint {
                full_msg.push_str(&format!("\n提示: {}", hint));
            }
            json!({
                "range": {
                    "start": { "line": sl, "character": sc },
                    "end": { "line": el, "character": ec }
                },
                "severity": if d.level == Level::Error { 1 } else { 2 },
                "source": "ling",
                "message": full_msg
            })
        })
        .collect();

    let notif = json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {
            "uri": uri,
            "diagnostics": lsp_diags
        }
    });
    write_lsp_message(writer, &notif);
}

fn compute_formatting_edits(source: &str) -> Value {
    let formatted = format_source(source, FmtStyle::Zh);
    if formatted == source {
        return json!([]);
    }
    let (end_line, end_col) = offset_to_lsp_pos(source, source.len());
    json!([
        {
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": end_line, "character": end_col }
            },
            "newText": formatted
        }
    ])
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode_uri(rest);
    // Windows URI 形如 file:///c%3A/Users/... -> 去掉前导 '/'
    let bytes = decoded.as_bytes();
    let cleaned = if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
    {
        &decoded[1..]
    } else {
        decoded.as_str()
    };
    Some(PathBuf::from(cleaned))
}

fn percent_decode_uri(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn utf16_col_to_char_idx(line_text: &str, utf16_col: usize) -> usize {
    let mut cur_utf16 = 0usize;
    let mut char_idx = 0usize;
    for ch in line_text.chars() {
        if cur_utf16 >= utf16_col {
            break;
        }
        cur_utf16 += ch.len_utf16();
        char_idx += 1;
    }
    char_idx
}

fn compute_completions(source: &str, line: usize, col: usize) -> Vec<Value> {
    let line_text = source.lines().nth(line).unwrap_or("");
    let char_col = utf16_col_to_char_idx(line_text, col);
    let prefix: String = line_text.chars().take(char_col).collect();
    let ast = parse(source).ok().or_else(|| {
        // 用户刚敲下 `变量.` / `变量。` 时当前行未写完，临时补占位标识符以便仍能解析出完整符号表
        let patched: String = source
            .lines()
            .enumerate()
            .map(|(i, l)| {
                if i == line {
                    let chars: Vec<char> = l.chars().collect();
                    let split = char_col.min(chars.len());
                    let left: String = chars[..split].iter().collect();
                    let right: String = chars[split..].iter().collect();
                    format!("{}__ling_complete__{}", left, right)
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        parse(&patched).ok()
    });

    // 1. 字段与绑定方法补全：触发在 `变量.` 或 `变量。` 之后
    if let Some(before_dot) = prefix
        .strip_suffix('.')
        .or_else(|| prefix.strip_suffix('。'))
    {
        let var_name: String = before_dot
            .chars()
            .rev()
            .take_while(|c| is_word_char(*c))
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Some(prog) = &ast {
            if let Some(struct_decl) = resolve_var_struct(prog, &var_name) {
                let mut dot_items: Vec<Value> = struct_decl
                    .fields
                    .iter()
                    .map(|f| {
                        json!({
                            "label": f.name,
                            "kind": 5, // Field
                            "detail": format_type_expr(&f.ty),
                            "documentation": f.doc.clone().unwrap_or_default()
                        })
                    })
                    .collect();
                for d in &prog.decls {
                    if let TopDecl::Impl(im) = d {
                        if im.target == struct_decl.name {
                            for m in &im.methods {
                                let params: Vec<String> = m
                                    .params
                                    .iter()
                                    .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                                    .collect();
                                dot_items.push(json!({
                                    "label": m.name,
                                    "kind": 2, // Method
                                    "detail": format!("方法（{}）-》 {}", params.join("，"), format_type_expr(&m.ret_ty)),
                                    "documentation": m.doc.clone().unwrap_or_default()
                                }));
                            }
                        }
                    }
                }
                return dot_items;
            }
        }
    }

    // 2. 通用补全：关键字 + 内置函数 + 当前文件声明的结构/任务/流程/工具
    let mut items = Vec::new();
    for kw in [
        "结构", "类型", "接口", "实现", "自身", "私有", "公开", "常量", "任务", "流程", "函数",
        "工具", "模型", "策略", "测试", "引入", "作为", "若", "否则", "若语义", "匹配", "默认",
        "尝试", "捕获", "抛出", "并行", "遍历", "在", "循环", "跳出", "继续", "返回", "调用",
        "断言", "断言语义", "文本", "整数", "小数", "布尔", "图片", "文件", "映射", "真", "假",
        "无",
    ] {
        items.push(json!({ "label": kw, "kind": 14, "detail": "灵语关键字" }));
    }
    for bi in [
        ("打印", "打印（a，…）-》 文本"),
        ("长度", "长度（列表或文本）-》 整数"),
        ("转文本", "转文本（任意）-》 文本"),
        ("追加", "追加（列表，元素）"),
        ("拼接", "拼接（列表，分隔符）-》 文本"),
        ("包含", "包含（目标，子项）-》 布尔"),
        ("分割", "分割（文本，分隔符）-》 文本【】"),
        ("替换", "替换（文本，旧，新）-》 文本"),
        ("去空白", "去空白（文本）-》 文本"),
        ("读文件", "读文件（路径）-》 文本"),
        ("写文件", "写文件（路径，内容）-》 布尔"),
        ("反序列化", "反序列化（文本）-》 对象"),
        ("序列化", "序列化（值）-》 文本"),
        ("当前时间", "当前时间（）-》 文本"),
        ("清空会话", "清空会话（任务名？）-》 布尔"),
        ("网络请求", "网络请求（方法，地址，请求体？，请求头？）-》 映射《文本，文本》"),
        ("网络获取", "网络获取（地址，请求头？）-》 文本"),
        ("网络提交", "网络提交（地址，请求体，请求头？）-》 文本"),
        ("正则匹配", "正则匹配（文本，模式）-》 布尔"),
        ("正则提取", "正则提取（文本，模式）-》 文本【】"),
        ("截取", "截取（文本，起始，结束？）-》 文本"),
        ("转大写", "转大写（文本）-》 文本"),
        ("转小写", "转小写（文本）-》 文本"),
        ("开头是", "开头是（文本，前缀）-》 布尔"),
        ("结尾是", "结尾是（文本，后缀）-》 布尔"),
        ("转整数", "转整数（值）-》 整数"),
        ("转小数", "转小数（值）-》 小数"),
        ("删除", "删除（列表或映射，下标或键）-》 布尔"),
        ("排序", "排序（列表，降序？）-》 列表"),
        ("去重", "去重（列表）-》 列表"),
        ("切片", "切片（列表，起始，结束？）-》 列表"),
        ("所有键", "所有键（映射）-》 文本【】"),
        ("所有值", "所有值（映射）-》 列表"),
        ("合并", "合并（目标，来源）-》 列表或映射"),
        ("最大", "最大（a，b）"),
        ("最小", "最小（a，b）"),
        ("绝对值", "绝对值（x）"),
        ("取整", "取整（x）-》 整数"),
        ("随机数", "随机数（最小？，最大？）"),
        ("唯一标识", "唯一标识（）-》 文本"),
        ("休眠", "休眠（毫秒）-》 布尔"),
        ("文件存在", "文件存在（路径）-》 布尔"),
        ("列目录", "列目录（路径）-》 文本【】"),
        ("嵌入", "嵌入（文本，模型？，地址？，密钥环境变量？）-》 小数【】"),
        ("相似度", "相似度（向量甲，向量乙）-》 小数"),
        ("分块", "分块（文本，块大小？，重叠？）-》 文本【】"),
        ("建知识库", "建知识库（名称，持久化路径？）-》 文本"),
        ("入库", "入库（库名，文本或文本列表，标签？）-》 整数"),
        ("检索", "检索（库名，问题，条数？）-》 映射《文本，文本》【】"),
        ("清知识库", "清知识库（库名）-》 布尔"),
        ("工具列表", "工具列表（MCP服务地址）-》 映射《文本，文本》【】"),
        ("调用工具", "调用工具（MCP服务地址，工具名，参数映射？）-》 文本"),
        ("过滤", "过滤（列表，判断函数）-》 列表"),
        ("变换", "变换（列表，映射函数）-》 列表"),
        ("归约", "归约（列表，初值，归约函数）-》 任意"),
        ("任一", "任一（列表，判断函数）-》 布尔"),
        ("全部", "全部（列表，判断函数）-》 布尔"),
        ("输入", "输入（提示词？）-》 文本"),
        ("开数据库", "开数据库（路径或:memory:）-》 文本"),
        ("执行语句", "执行语句（库柄，SQL，参数表？）-》 整数"),
        ("查询语句", "查询语句（库柄，SQL，参数表？）-》 映射《文本，文本》【】"),
        ("关数据库", "关数据库（库柄）-》 布尔"),
        ("建窗口", "建窗口（标题，宽，高）-》 布尔"),
        ("加标签", "加标签（标识，文本，横，纵，宽，高）-》 布尔"),
        ("加输入框", "加输入框（标识，初值，横，纵，宽，高）-》 布尔"),
        ("加多行框", "加多行框（标识，初值，横，纵，宽，高，只读？）-》 布尔"),
        ("加下拉框", "加下拉框（标识，选项表，横，纵，宽，高，默选？）-》 布尔"),
        ("加列表框", "加列表框（标识，项表，横，纵，宽，高，回调名？）-》 布尔"),
        ("加按钮", "加按钮（标识，文本，横，纵，宽，高，回调名）-》 布尔"),
        ("设文本", "设文本（标识，文本）-》 布尔"),
        ("取文本", "取文本（标识）-》 文本"),
        ("追加文本", "追加文本（标识，文本）-》 布尔"),
        ("设样式", "设样式（标识，样式映射）-》 布尔"),
        ("设列表", "设列表（标识，文本表）-》 布尔"),
        ("绑按键", "绑按键（回调名）-》 布尔"),
        ("写剪贴板", "写剪贴板（内容）-》 布尔"),
        ("弹提示", "弹提示（标题，内容）-》 布尔"),
        ("选文件", "选文件（标题？）-》 文本"),
        ("选保存文件", "选保存文件（标题？）-》 文本"),
        ("运行窗口", "运行窗口（）-》 布尔"),
        ("关窗口", "关窗口（）-》 布尔"),
        ("异步执行", "异步执行（闭包，入参？）-》 布尔"),
        ("设状态", "设状态（键，值）-》 布尔"),
        ("取状态", "取状态（键）-》 任意"),
        ("清状态", "清状态（键？）-》 布尔"),
        ("加载动态库", "加载动态库（库路径）-》 整数"),
        ("卸载动态库", "卸载动态库（库柄）-》 布尔"),
        ("取函数地址", "取函数地址（库柄，符号名）-》 整数"),
        ("调动态库", "调动态库（库名，函数名，返型，参数表？，类型表？）-》 任意"),
        ("调函数指针", "调函数指针（地址，返型，参数表？，类型表？）-》 任意"),
        ("分配内存", "分配内存（字节数）-》 整数"),
        ("释放内存", "释放内存（指针）-》 布尔"),
        ("读内存文本", "读内存文本（指针，宽字符？，最大字节？）-》 文本"),
        ("读内存整数", "读内存整数（指针，偏移，字节宽）-》 整数"),
        ("写内存整数", "写内存整数（指针，偏移，值，字节宽）-》 布尔"),
        ("写内存文本", "写内存文本（指针，偏移，文本，宽字符？）-》 整数"),
        ("建回调", "建回调（函数名）-》 整数"),
        ("内存回收", "内存回收（）-》 映射《文本，整数》"),
        ("内存统计", "内存统计（）-》 映射《文本，整数》"),
        ("启动任务", "启动任务（闭包或函数名，参数表？）-》 整数"),
        ("等待任务", "等待任务（任务句柄）-》 任意"),
        ("任务完成", "任务完成（任务句柄）-》 布尔"),
        ("创建通道", "创建通道（容量？）-》 整数"),
        ("发送", "发送（通道句柄，值）-》 布尔"),
        ("接收", "接收（通道句柄）-》 任意"),
        ("尝试接收", "尝试接收（通道句柄）-》 任意"),
        ("限时接收", "限时接收（通道句柄，超时毫秒）-》 任意"),
        ("选择通道", "选择通道（通道列表，超时毫秒？）-》 映射《文本，任意》"),
        ("关闭通道", "关闭通道（通道句柄）-》 布尔"),
        ("左移", "左移（整数，位数）-》 整数"),
        ("右移", "右移（整数，位数）-》 整数"),
        ("位与", "位与（甲，乙）-》 整数"),
        ("位或", "位或（甲，乙）-》 整数"),
        ("位异或", "位异或（甲，乙）-》 整数"),
        ("位非", "位非（甲）-》 整数"),
        ("建字节集", "建字节集（长度或字节表）-》 整数【】"),
        ("文本转字节", "文本转字节（文本）-》 整数【】"),
        ("字节转文本", "字节转文本（字节集）-》 文本"),
        ("字节长度", "字节长度（字节集）-》 整数"),
        ("读字节", "读字节（字节集，下标）-》 整数"),
        ("写字节", "写字节（字节集，下标，字节值）-》 布尔"),
        ("字节切片", "字节切片（字节集，起始，结束？）-》 整数【】"),
        ("字节拼接", "字节拼接（甲，乙）-》 整数【】"),
    ] {
        items.push(json!({ "label": bi.0, "kind": 3, "detail": bi.1 }));
    }

    if let Some(prog) = &ast {
        for decl in &prog.decls {
            match decl {
                TopDecl::Struct(s) => items.push(json!({
                    "label": s.name,
                    "kind": 22,
                    "detail": format!("结构 ({} 个字段)", s.fields.len()),
                    "documentation": s.doc.clone().unwrap_or_default()
                })),
                TopDecl::Trait(tr) => items.push(json!({
                    "label": tr.name,
                    "kind": 8,
                    "detail": format!("接口 ({} 个方法)", tr.methods.len()),
                    "documentation": tr.doc.clone().unwrap_or_default()
                })),
                TopDecl::TypeAlias(ta) => items.push(json!({
                    "label": ta.name,
                    "kind": 22,
                    "detail": format!("类型别名 = {}", format_type_expr(&ta.ty)),
                    "documentation": ta.doc.clone().unwrap_or_default()
                })),
                TopDecl::Const(c) => items.push(json!({
                    "label": c.name,
                    "kind": 21,
                    "detail": "常量"
                })),
                TopDecl::Task(t) => items.push(json!({
                    "label": t.name,
                    "kind": 3,
                    "detail": format!("任务 -> {}", format_type_expr(&t.ret_ty))
                })),
                TopDecl::Flow(f) => items.push(json!({
                    "label": f.name,
                    "kind": 3,
                    "detail": format!("流程 -> {}", format_type_expr(&f.ret_ty))
                })),
                TopDecl::Tool(t) => items.push(json!({
                    "label": t.name,
                    "kind": 2,
                    "detail": format!("工具 ({})", t.source),
                    "documentation": t.doc.clone().unwrap_or_default()
                })),
                _ => {}
            }
        }
    }
    items
}

fn compute_hover(source: &str, line: usize, col: usize) -> Option<Value> {
    let word = word_at_position(source, line, col)?;
    let prog = parse(source).ok()?;

    for decl in &prog.decls {
        match decl {
            TopDecl::Struct(s) if s.name == word => {
                let mut md = format!("**结构 `{}`**\n\n```ling\n", s.name);
                for f in &s.fields {
                    if let Some(doc) = &f.doc {
                        md.push_str(&format!("### {}\n", doc));
                    }
                    md.push_str(&format!("{}：{}\n", f.name, format_type_expr(&f.ty)));
                }
                md.push_str("```");
                return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
            }
            TopDecl::Trait(tr) => {
                if tr.name == word {
                    let mut md = format!("**接口 `{}`**\n\n```ling\n", tr.name);
                    for m in &tr.methods {
                        let ps: Vec<String> = m
                            .params
                            .iter()
                            .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                            .collect();
                        let def_mark = if m.default_body.is_some() { "  # 含默认实现" } else { "" };
                        md.push_str(&format!(
                            "函数 {}（{}）-》 {}{}\n",
                            m.name,
                            ps.join("，"),
                            format_type_expr(&m.ret_ty),
                            def_mark
                        ));
                    }
                    md.push_str("```");
                    return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
                }
                if let Some(m) = tr.methods.iter().find(|m| m.name == word) {
                    let ps: Vec<String> = m
                        .params
                        .iter()
                        .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                        .collect();
                    let md = format!(
                        "**接口 `{}` 方法**\n```ling\n函数 {}（{}）-》 {}\n```",
                        tr.name,
                        m.name,
                        ps.join("，"),
                        format_type_expr(&m.ret_ty)
                    );
                    return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
                }
            }
            TopDecl::Task(t) if t.name == word => {
                let params: Vec<String> = t
                    .params
                    .iter()
                    .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                    .collect();
                let md = format!(
                    "**AI 任务**\n```ling\n任务 {}（{}）-》 {}\n```",
                    t.name,
                    params.join("，"),
                    format_type_expr(&t.ret_ty)
                );
                return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
            }
            TopDecl::Flow(f) if f.name == word => {
                let params: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                    .collect();
                let md = format!(
                    "**流程 / 函数**\n```ling\n流程 {}（{}）-》 {}\n```",
                    f.name,
                    params.join("，"),
                    format_type_expr(&f.ret_ty)
                );
                return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
            }
            TopDecl::TypeAlias(ta) if ta.name == word => {
                let md = format!(
                    "**类型 / 代数枚举 `{}`**\n```ling\n类型 {} ＝ {}\n```",
                    ta.name,
                    ta.name,
                    format_type_expr(&ta.ty)
                );
                return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
            }
            TopDecl::Const(c) if c.name == word => {
                let ty_s = c
                    .ty
                    .as_ref()
                    .map(|t| format!("：{}", format_type_expr(t)))
                    .unwrap_or_default();
                let md = format!("**常量**\n```ling\n常量 {}{}\n```", c.name, ty_s);
                return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
            }
            TopDecl::Impl(im) => {
                if let Some(m) = im.methods.iter().find(|m| m.name == word) {
                    let params: Vec<String> = m
                        .params
                        .iter()
                        .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                        .collect();
                    let md = format!(
                        "**`{}` 绑定方法**\n```ling\n函数 {}（{}）-》 {}\n```",
                        im.target,
                        m.name,
                        params.join("，"),
                        format_type_expr(&m.ret_ty)
                    );
                    return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
                }
            }
            TopDecl::Tool(t) if t.name == word => {
                let md = format!(
                    "**外部工具 `{}`**\n- 来源: `{}`\n- 说明: {}",
                    t.name,
                    t.source,
                    t.doc.as_deref().unwrap_or("无")
                );
                return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
            }
            _ => {}
        }
    }

    // 悬停在局部变量上时展示其推导出的结构类型
    if let Some(s) = resolve_var_struct(&prog, &word) {
        let fields: Vec<String> = s
            .fields
            .iter()
            .map(|f| format!("- `{}`: `{}`", f.name, format_type_expr(&f.ty)))
            .collect();
        let md = format!("变量 **`{}`**: `结构<{}>`\n\n{}", word, s.name, fields.join("\n"));
        return Some(json!({ "contents": { "kind": "markdown", "value": md } }));
    }

    None
}

fn compute_definition(uri: &str, source: &str, line: usize, col: usize) -> Option<Value> {
    let word = word_at_position(source, line, col)?;
    let prog = parse(source).ok()?;
    let target_span: Option<Span> = prog.decls.iter().find_map(|d| match d {
        TopDecl::Struct(s) if s.name == word => Some(s.span),
        TopDecl::Trait(tr) if tr.name == word => Some(tr.span),
        TopDecl::Trait(tr) => tr.methods.iter().find(|m| m.name == word).map(|m| m.span),
        TopDecl::TypeAlias(ta) if ta.name == word => Some(ta.span),
        TopDecl::Const(c) if c.name == word => Some(c.span),
        TopDecl::Task(t) if t.name == word => Some(t.span),
        TopDecl::Flow(f) if f.name == word => Some(f.span),
        TopDecl::Tool(t) if t.name == word => Some(t.span),
        TopDecl::Model(m) if m.name == word => Some(m.span),
        TopDecl::Policy(p) if p.name == word => Some(p.span),
        TopDecl::Impl(im) => im.methods.iter().find(|m| m.name == word).map(|m| m.span),
        _ => None,
    });
    let span = target_span?;
    let (sl, sc) = offset_to_lsp_pos(source, span.start);
    Some(json!({
        "uri": uri,
        "range": {
            "start": { "line": sl, "character": sc },
            "end": { "line": sl, "character": sc + word.chars().count() }
        }
    }))
}

fn resolve_var_struct<'a>(prog: &'a Program, var_name: &str) -> Option<&'a StructDecl> {
    let mut structs = HashMap::new();
    let mut ret_types: HashMap<&str, &TypeExpr> = HashMap::new();
    for d in &prog.decls {
        match d {
            TopDecl::Struct(s) => {
                structs.insert(s.name.as_str(), s);
            }
            TopDecl::Task(t) => {
                ret_types.insert(t.name.as_str(), &t.ret_ty);
            }
            TopDecl::Flow(f) => {
                ret_types.insert(f.name.as_str(), &f.ret_ty);
            }
            TopDecl::Tool(t) => {
                if let Some(rt) = &t.ret_ty {
                    ret_types.insert(t.name.as_str(), rt);
                }
            }
            _ => {}
        }
    }

    for d in &prog.decls {
        if let TopDecl::Flow(f) = d {
            for p in &f.params {
                if p.name == var_name {
                    if let TypeExpr::Named(sn) = &p.ty {
                        return structs.get(sn.as_str()).copied();
                    }
                }
            }
            if let Some(sn) = find_assigned_struct_in_stmts(&f.body, var_name, &ret_types) {
                return structs.get(sn.as_str()).copied();
            }
        }
    }
    None
}

fn find_assigned_struct_in_stmts(
    stmts: &[Stmt],
    var_name: &str,
    ret_types: &HashMap<&str, &TypeExpr>,
) -> Option<String> {
    for st in stmts {
        match st {
            Stmt::Assign { name, value, .. } if name == var_name => {
                return infer_struct_name(value, ret_types);
            }
            Stmt::Parallel { bindings, .. } => {
                for (name, value, _) in bindings {
                    if name == var_name {
                        return infer_struct_name(value, ret_types);
                    }
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            }
            | Stmt::SemanticIf {
                then_body,
                else_body,
                ..
            } => {
                if let Some(s) = find_assigned_struct_in_stmts(then_body, var_name, ret_types) {
                    return Some(s);
                }
                if let Some(eb) = else_body {
                    if let Some(s) = find_assigned_struct_in_stmts(eb, var_name, ret_types) {
                        return Some(s);
                    }
                }
            }
            Stmt::TryCatch {
                try_body,
                catch_body,
                ..
            } => {
                if let Some(s) = find_assigned_struct_in_stmts(try_body, var_name, ret_types) {
                    return Some(s);
                }
                if let Some(s) = find_assigned_struct_in_stmts(catch_body, var_name, ret_types) {
                    return Some(s);
                }
            }
            _ => {}
        }
    }
    None
}

fn infer_struct_name(expr: &Expr, ret_types: &HashMap<&str, &TypeExpr>) -> Option<String> {
    match &expr.kind {
        ExprKind::StructInit { name, .. } => Some(name.clone()),
        ExprKind::Call { callee, .. } | ExprKind::Pipe { callee, .. } => {
            if let Some(TypeExpr::Named(sn)) = ret_types.get(callee.as_str()) {
                Some(sn.clone())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn word_at_position(source: &str, line: usize, col: usize) -> Option<String> {
    let line_text = source.lines().nth(line)?;
    let chars: Vec<char> = line_text.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let char_col = utf16_col_to_char_idx(line_text, col);
    let idx = char_col.min(chars.len().saturating_sub(1));
    if !is_word_char(chars[idx]) {
        return None;
    }
    let mut start = idx;
    while start > 0 && is_word_char(chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx;
    while end + 1 < chars.len() && is_word_char(chars[end + 1]) {
        end += 1;
    }
    Some(chars[start..=end].iter().collect())
}

fn is_word_char(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric() || matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

fn clamp_char_boundary(s: &str, mut off: usize) -> usize {
    if off >= s.len() {
        return s.len();
    }
    while off > 0 && !s.is_char_boundary(off) {
        off -= 1;
    }
    off
}

fn compute_document_symbols(source: &str) -> Value {
    let Ok(prog) = parse(source) else {
        return json!([]);
    };
    let mut syms = Vec::new();
    for decl in &prog.decls {
        match decl {
            TopDecl::Trait(tr) => {
                let children: Vec<Value> = tr
                    .methods
                    .iter()
                    .map(|m| {
                        let r = span_to_lsp_range(source, m.span);
                        json!({
                            "name": m.name,
                            "detail": format!("-> {}", format_type_expr(&m.ret_ty)),
                            "kind": 6,
                            "range": r,
                            "selectionRange": r
                        })
                    })
                    .collect();
                let r = span_to_lsp_range(source, tr.span);
                syms.push(json!({
                    "name": tr.name,
                    "detail": "接口",
                    "kind": 11,
                    "range": r,
                    "selectionRange": r,
                    "children": children
                }));
            }
            TopDecl::Struct(s) => {
                let mut children: Vec<Value> = s
                    .fields
                    .iter()
                    .map(|f| {
                        let r = span_to_lsp_range(source, f.span);
                        json!({
                            "name": f.name,
                            "detail": format_type_expr(&f.ty),
                            "kind": 8,
                            "range": r,
                            "selectionRange": r
                        })
                    })
                    .collect();
                for d2 in &prog.decls {
                    if let TopDecl::Impl(im) = d2 {
                        if im.target == s.name {
                            for m in &im.methods {
                                let r = span_to_lsp_range(source, m.span);
                                children.push(json!({
                                    "name": m.name,
                                    "detail": format!("-> {}", format_type_expr(&m.ret_ty)),
                                    "kind": 6,
                                    "range": r,
                                    "selectionRange": r
                                }));
                            }
                        }
                    }
                }
                let r = span_to_lsp_range(source, s.span);
                syms.push(json!({
                    "name": s.name,
                    "detail": "结构",
                    "kind": 23,
                    "range": r,
                    "selectionRange": r,
                    "children": children
                }));
            }
            TopDecl::TypeAlias(ta) => {
                let r = span_to_lsp_range(source, ta.span);
                syms.push(json!({
                    "name": ta.name,
                    "detail": format_type_expr(&ta.ty),
                    "kind": 10,
                    "range": r,
                    "selectionRange": r
                }));
            }
            TopDecl::Const(c) => {
                let r = span_to_lsp_range(source, c.span);
                syms.push(json!({
                    "name": c.name,
                    "detail": "常量",
                    "kind": 14,
                    "range": r,
                    "selectionRange": r
                }));
            }
            TopDecl::Task(t) => {
                let r = span_to_lsp_range(source, t.span);
                syms.push(json!({
                    "name": t.name,
                    "detail": format!("任务 -> {}", format_type_expr(&t.ret_ty)),
                    "kind": 12,
                    "range": r,
                    "selectionRange": r
                }));
            }
            TopDecl::Flow(f) => {
                let r = span_to_lsp_range(source, f.span);
                syms.push(json!({
                    "name": f.name,
                    "detail": format!("-> {}", format_type_expr(&f.ret_ty)),
                    "kind": 12,
                    "range": r,
                    "selectionRange": r
                }));
            }
            TopDecl::Tool(t) => {
                let r = span_to_lsp_range(source, t.span);
                syms.push(json!({
                    "name": t.name,
                    "detail": format!("工具 ({})", t.source),
                    "kind": 6,
                    "range": r,
                    "selectionRange": r
                }));
            }
            TopDecl::Model(m) => {
                let r = span_to_lsp_range(source, m.span);
                syms.push(json!({
                    "name": m.name,
                    "detail": "模型",
                    "kind": 2,
                    "range": r,
                    "selectionRange": r
                }));
            }
            TopDecl::Policy(p) => {
                let r = span_to_lsp_range(source, p.span);
                syms.push(json!({
                    "name": p.name,
                    "detail": "策略",
                    "kind": 19,
                    "range": r,
                    "selectionRange": r
                }));
            }
            _ => {}
        }
    }
    json!(syms)
}

fn find_enclosing_call(source: &str, line: usize, col: usize) -> Option<(String, usize)> {
    let off = lsp_pos_to_offset(source, line, col);
    let prefix = &source[..off.min(source.len())];
    let chars: Vec<char> = prefix.chars().collect();
    let mut depth = 0i32;
    let mut commas = 0usize;
    let mut open_idx = None;
    for i in (0..chars.len()).rev() {
        match chars[i] {
            ')' | '）' => depth += 1,
            '(' | '（' => {
                if depth == 0 {
                    open_idx = Some(i);
                    break;
                }
                depth -= 1;
            }
            ',' | '，' if depth == 0 => commas += 1,
            _ => {}
        }
    }
    let mut end = open_idx?;
    while end > 0 && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && is_word_char(chars[start - 1]) {
        start -= 1;
    }
    if start == end {
        return None;
    }
    let callee: String = chars[start..end].iter().collect();
    Some((callee, commas))
}

fn compute_signature_help(source: &str, line: usize, col: usize) -> Option<Value> {
    let (callee, active_param) = find_enclosing_call(source, line, col)?;
    let mut signatures: Vec<Value> = Vec::new();

    // 尝试解析完整源码，若光标在未闭合调用处导致语法错误则截断当前行后再试
    let prog = parse(source).ok().or_else(|| {
        let mut lines: Vec<&str> = source.lines().collect();
        if line < lines.len() {
            lines[line] = "";
            parse(&lines.join("\n")).ok()
        } else {
            None
        }
    });

    if let Some(prog) = prog {
        let mut push_fn_sig = |label: String, params: &[ling_ast::Param], doc: Option<&str>| {
            let param_infos: Vec<Value> = params
                .iter()
                .map(|p| json!({ "label": format!("{}：{}", p.name, format_type_expr(&p.ty)) }))
                .collect();
            signatures.push(json!({
                "label": label,
                "documentation": doc.unwrap_or(""),
                "parameters": param_infos
            }));
        };
        for decl in &prog.decls {
            match decl {
                TopDecl::Flow(f) if f.name == callee => {
                    let ps: Vec<String> = f
                        .params
                        .iter()
                        .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                        .collect();
                    push_fn_sig(
                        format!("函数 {}（{}）-》 {}", f.name, ps.join("，"), format_type_expr(&f.ret_ty)),
                        &f.params,
                        f.doc.as_deref(),
                    );
                }
                TopDecl::Task(t) if t.name == callee => {
                    let ps: Vec<String> = t
                        .params
                        .iter()
                        .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                        .collect();
                    push_fn_sig(
                        format!("任务 {}（{}）-》 {}", t.name, ps.join("，"), format_type_expr(&t.ret_ty)),
                        &t.params,
                        t.doc.as_deref(),
                    );
                }
                TopDecl::Tool(t) if t.name == callee => {
                    let ps: Vec<String> = t
                        .params
                        .iter()
                        .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                        .collect();
                    let rt = t.ret_ty.as_ref().map(format_type_expr).unwrap_or_else(|| "文本".into());
                    push_fn_sig(
                        format!("工具 {}（{}）-》 {}", t.name, ps.join("，"), rt),
                        &t.params,
                        t.doc.as_deref(),
                    );
                }
                TopDecl::Impl(im) => {
                    for m in &im.methods {
                        if m.name == callee {
                            let visible_params: Vec<ling_ast::Param> = m
                                .params
                                .iter()
                                .filter(|p| p.name != "自身" && p.name != "本身")
                                .cloned()
                                .collect();
                            let ps: Vec<String> = visible_params
                                .iter()
                                .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                                .collect();
                            push_fn_sig(
                                format!("{}.{}（{}）-》 {}", im.target, m.name, ps.join("，"), format_type_expr(&m.ret_ty)),
                                &visible_params,
                                m.doc.as_deref(),
                            );
                        }
                    }
                }
                TopDecl::Trait(tr) => {
                    for m in &tr.methods {
                        if m.name == callee {
                            let visible_params: Vec<ling_ast::Param> = m
                                .params
                                .iter()
                                .filter(|p| p.name != "自身" && p.name != "本身")
                                .cloned()
                                .collect();
                            let ps: Vec<String> = visible_params
                                .iter()
                                .map(|p| format!("{}：{}", p.name, format_type_expr(&p.ty)))
                                .collect();
                            push_fn_sig(
                                format!("接口 {}.{}（{}）-》 {}", tr.name, m.name, ps.join("，"), format_type_expr(&m.ret_ty)),
                                &visible_params,
                                m.doc.as_deref(),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if signatures.is_empty() {
        let builtins: &[(&str, &str)] = &[
            ("长度", "长度（值）-》 整数"),
            ("追加", "追加（列表，元素）-》 无"),
            ("包含", "包含（文本或列表，目标）-》 布尔"),
            ("分割", "分割（文本，分隔符）-》 文本【】"),
            ("拼接", "拼接（列表，分隔符）-》 文本"),
            ("替换", "替换（文本，旧串，新串）-》 文本"),
            ("截取", "截取（文本，起始，结束）-》 文本"),
            ("位与", "位与（甲：整数，乙：整数）-》 整数"),
            ("位或", "位或（甲：整数，乙：整数）-》 整数"),
            ("位异或", "位异或（甲：整数，乙：整数）-》 整数"),
            ("位非", "位非（甲：整数）-》 整数"),
            ("左移", "左移（甲：整数，位数：整数）-》 整数"),
            ("右移", "右移（甲：整数，位数：整数）-》 整数"),
            ("无符号右移", "无符号右移（甲：整数，位数：整数）-》 整数"),
            ("文本转字节", "文本转字节（文本）-》 整数【】"),
            ("字节转文本", "字节转文本（字节表：整数【】）-》 文本"),
            ("限时接收", "限时接收（通道句柄：整数，超时毫秒：整数）-》 任意"),
            ("选择通道", "选择通道（通道列表：整数【】，超时毫秒：整数？）-》 映射《文本，任意》"),
            ("读文件", "读文件（路径：文本）-》 文本"),
            ("写文件", "写文件（路径：文本，内容：文本）-》 布尔"),
            ("正则匹配", "正则匹配（文本，模式）-》 布尔"),
            ("序列化", "序列化（值）-》 文本"),
            ("反序列化", "反序列化（JSON文本）-》 任意"),
            ("格式化", "格式化（模板，实参...）-》 文本"),
        ];
        if let Some((_, sig_label)) = builtins.iter().find(|(n, _)| *n == callee) {
            signatures.push(json!({
                "label": sig_label,
                "documentation": "灵语内置函数"
            }));
        }
    }

    if signatures.is_empty() {
        return None;
    }
    Some(json!({
        "signatures": signatures,
        "activeSignature": 0,
        "activeParameter": active_param
    }))
}

fn next_char_boundary(s: &str, off: usize) -> usize {
    let start = clamp_char_boundary(s, off);
    if start >= s.len() {
        return s.len();
    }
    let ch = s[start..].chars().next();
    match ch {
        Some(c) => start + c.len_utf8(),
        None => s.len(),
    }
}

/// 将 UTF-8 字节偏移转为 LSP 规范要求的 (0-based line, 0-based UTF-16 code unit column)
fn offset_to_lsp_pos(source: &str, offset: usize) -> (usize, usize) {
    let clamped = clamp_char_boundary(source, offset);
    let prefix = &source[..clamped];
    let mut line = 0usize;
    let mut col_utf16 = 0usize;
    for ch in prefix.chars() {
        if ch == '\n' {
            line += 1;
            col_utf16 = 0;
        } else if ch != '\r' {
            col_utf16 += ch.len_utf16();
        }
    }
    (line, col_utf16)
}

fn format_type_expr(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Void => "无".into(),
        TypeExpr::Text => "文本".into(),
        TypeExpr::Int => "整数".into(),
        TypeExpr::Float => "小数".into(),
        TypeExpr::Bool => "布尔".into(),
        TypeExpr::Image => "图片".into(),
        TypeExpr::File => "文件".into(),
        TypeExpr::Named(n) => n.clone(),
        TypeExpr::Generic { name, args } => format!(
            "{}《{}》",
            name,
            args.iter()
                .map(format_type_expr)
                .collect::<Vec<_>>()
                .join("，")
        ),
        TypeExpr::EnumVariants(vars) => vars
            .iter()
            .map(|v| {
                if v.fields.is_empty() {
                    v.name.clone()
                } else {
                    format!(
                        "{}（{}）",
                        v.name,
                        v.fields
                            .iter()
                            .map(format_type_expr)
                            .collect::<Vec<_>>()
                            .join("，")
                    )
                }
            })
            .collect::<Vec<_>>()
            .join(" 、 "),
        TypeExpr::Literal(s) => format!("“{}”", s),
        TypeExpr::IntRange { min, max } => format!("{}。。{}", min, max),
        TypeExpr::List(inner) => format!("{}【】", format_type_expr(inner)),
        TypeExpr::Map(k, v) => format!("映射《{}，{}》", format_type_expr(k), format_type_expr(v)),
        TypeExpr::Optional(inner) => format!("{}？", format_type_expr(inner)),
        TypeExpr::Union(items) => items
            .iter()
            .map(format_type_expr)
            .collect::<Vec<_>>()
            .join("、"),
        TypeExpr::Func { params, ret } => format!(
            "函数（{}）-》 {}",
            params
                .iter()
                .map(format_type_expr)
                .collect::<Vec<_>>()
                .join("，"),
            format_type_expr(ret)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lsp_formatting_and_utf16_offset() {
        let raw = "流程 测(x: 整数) -> 整数 {\n返回 x + 1\n}\n";
        let edits = compute_formatting_edits(raw);
        let arr = edits.as_array().expect("edits array");
        assert_eq!(arr.len(), 1);
        let new_text = arr[0]["newText"].as_str().unwrap();
        assert!(new_text.contains("流程 测（x： 整数） -》 整数 ｛"));
        assert!(new_text.contains("    返回 x + 1"));

        // UTF-16: 含 4 字节 Emoji ⚡(1) / 🎉(2 UTF-16 code units)
        let line = "a🎉b";
        let b_offset = line.find('b').unwrap();
        let (ln, col) = offset_to_lsp_pos(line, b_offset);
        assert_eq!((ln, col), (0, 3)); // 'a'(1) + '🎉'(2) = 3
    }

    #[test]
    fn test_lsp_references_rename_and_code_action_quickfix() {
        let src = "流程 算（原：整数）-》 整数 ｛\n    结果 ＝ 原 ＋ 1\n    返回 结果\n｝\n";
        let uri = "file:///demo.ling";
        let refs = compute_references(uri, src, 1, 5);
        assert_eq!(refs.as_array().unwrap().len(), 2);

        let rename = compute_rename(uri, src, 1, 5, "总和").expect("rename edit");
        let edits = rename["changes"][uri].as_array().unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0]["newText"], "总和");

        let bad_src = "流程 测(x: 整数) -> 整数 {\n    返回 x\n}\n";
        let diags = json!([{ "message": "[E0010] 纯中文模式不支持英文符号 '('" }]);
        let actions = compute_code_actions(uri, bad_src, &diags);
        let arr = actions.as_array().unwrap();
        assert!(!arr.is_empty());
        assert!(arr[0]["title"].as_str().unwrap().contains("E0010"));
    }

    #[test]
    fn test_lsp_utf16_word_impl_dot_completion_and_definition() {
        // UTF-16: '🎉' 占 2 个 UTF-16 code units，后面紧跟的标识符应按 UTF-16 列号精准命中
        let emoji_line = "话 ＝ “🎉” ＋ 计数";
        // '话'(1) ' '(1) '＝'(1) ' '(1) '“'(1) '🎉'(2) '”'(1) ' '(1) '＋'(1) ' '(1) -> '计' 在 col 11
        assert_eq!(word_at_position(emoji_line, 0, 11).as_deref(), Some("计数"));

        let src = "常量 税率 ＝ 0.1\n\
                   类型 编号 ＝ 整数\n\
                   结构 盒 ｛ 值：整数 ｝\n\
                   实现 盒 ｛\n\
                   \x20\x20\x20\x20函数 翻倍（自身）-》 整数 ｛ 返回 自身。值 × 2 ｝\n\
                   ｝\n\
                   流程 测（）-》 整数 ｛\n\
                   \x20\x20\x20\x20甲 ＝ 盒 ｛ 值：1 ｝\n\
                   \x20\x20\x20\x20返回 甲。\n\
                   ｝\n";
        let comps = compute_completions(src, 8, 10);
        let labels: Vec<&str> = comps
            .iter()
            .filter_map(|c| c["label"].as_str())
            .collect();
        assert!(labels.contains(&"值"), "应补全结构字段: {:?}", labels);
        assert!(labels.contains(&"翻倍"), "应补全实现方法: {:?}", labels);

        let valid_src = "常量 税率 ＝ 0.1\n\
                         类型 编号 ＝ 整数\n\
                         结构 盒 ｛ 值：整数 ｝\n\
                         实现 盒 ｛\n\
                         \x20\x20\x20\x20函数 翻倍（自身）-》 整数 ｛ 返回 自身。值 × 2 ｝\n\
                         ｝\n\
                         流程 测（）-》 整数 ｛\n\
                         \x20\x20\x20\x20甲 ＝ 盒 ｛ 值：1 ｝\n\
                         \x20\x20\x20\x20返回 甲。翻倍（）\n\
                         ｝\n";
        let uri = "file:///demo.ling";
        assert!(compute_definition(uri, valid_src, 0, 3).is_some());
        assert!(compute_definition(uri, valid_src, 1, 3).is_some());
        assert!(compute_definition(uri, valid_src, 4, 8).is_some());
        assert!(compute_hover(valid_src, 4, 8).is_some());
    }

    #[test]
    fn test_lsp_document_symbols_signature_help_and_trait_support() {
        let src = "接口 可算 ｛\n\
                   \x20\x20\x20\x20函数 求值（自身，倍率：整数）-》 整数\n\
                   ｝\n\
                   结构 盒 ｛ 值：整数 ｝\n\
                   实现 可算 为 盒 ｛\n\
                   \x20\x20\x20\x20函数 求值（自身，倍率：整数）-》 整数 ｛ 返回 自身。值 × 倍率 ｝\n\
                   ｝\n\
                   函数 加和（甲：整数，乙：整数）-》 整数 ｛\n\
                   \x20\x20\x20\x20返回 甲 ＋ 乙\n\
                   ｝\n\
                   流程 主（）-》 整数 ｛\n\
                   \x20\x20\x20\x20返回 加和（10，20）\n\
                   ｝\n";
        let uri = "file:///sym.ling";
        let syms = compute_document_symbols(src);
        let arr = syms.as_array().expect("symbols array");
        let names: Vec<&str> = arr.iter().filter_map(|s| s["name"].as_str()).collect();
        assert!(names.contains(&"可算"), "应包含接口符号: {:?}", names);
        assert!(names.contains(&"盒"), "应包含结构符号: {:?}", names);
        assert!(names.contains(&"加和"), "应包含函数符号: {:?}", names);
        assert!(names.contains(&"主"), "应包含流程符号: {:?}", names);

        // 接口悬停与定义跳转
        let tr_hover = compute_hover(src, 0, 4).expect("trait hover");
        assert!(tr_hover["contents"]["value"].as_str().unwrap().contains("接口 `可算`"));
        assert!(compute_definition(uri, src, 4, 4).is_some());

        // 签名提示：在 `加和（10，20）` 的第 2 个参数处
        let sig_src = "函数 加和（甲：整数，乙：整数）-》 整数 ｛ 返回 甲 ＋ 乙 ｝\n\
                       流程 主（）-》 整数 ｛\n\
                       \x20\x20\x20\x20返回 加和（10，\n\
                       ｝\n";
        let sig = compute_signature_help(sig_src, 2, 13).expect("signature help");
        assert_eq!(sig["activeParameter"].as_u64(), Some(1));
        assert!(sig["signatures"][0]["label"].as_str().unwrap().contains("加和"));
    }
}

fn find_ident_spans(source: &str, target: &str) -> Vec<Span> {
    if let Ok(tokens) = ling_lexer::tokenize(source) {
        return tokens
            .into_iter()
            .filter_map(|t| match t.kind {
                ling_lexer::TokenKind::Ident(ref n) if n == target => Some(t.span),
                _ => None,
            })
            .collect();
    }
    // 词法有 E0010 错误时回退到标识符边界扫描（跳过注释与引号）
    let mut spans = Vec::new();
    let mut idx = 0usize;
    let bytes = source.as_bytes();
    while idx < bytes.len() {
        if let Some(ch) = source[idx..].chars().next() {
            if ch == '#' || ch == '＃' {
                while idx < bytes.len() && bytes[idx] != b'\n' {
                    idx += 1;
                }
                continue;
            }
            if ch == '“' || ch == '"' {
                let close = if ch == '“' { '”' } else { '"' };
                idx += ch.len_utf8();
                while let Some(c) = source[idx..].chars().next() {
                    idx += c.len_utf8();
                    if c == close {
                        break;
                    }
                }
                continue;
            }
            if is_word_char(ch) {
                let start = idx;
                while let Some(c) = source[idx..].chars().next() {
                    if !is_word_char(c) {
                        break;
                    }
                    idx += c.len_utf8();
                }
                if &source[start..idx] == target {
                    spans.push(Span::new(start, idx));
                }
                continue;
            }
            idx += ch.len_utf8();
        } else {
            break;
        }
    }
    spans
}

fn span_to_lsp_range(source: &str, span: Span) -> Value {
    let s = clamp_char_boundary(source, span.start);
    let e = clamp_char_boundary(source, span.end);
    let (sl, sc) = offset_to_lsp_pos(source, s);
    let (el, ec) = offset_to_lsp_pos(source, e);
    json!({
        "start": { "line": sl, "character": sc },
        "end": { "line": el, "character": ec }
    })
}

fn compute_references(uri: &str, source: &str, line: usize, col: usize) -> Value {
    let Some(word) = word_at_position(source, line, col) else {
        return json!([]);
    };
    let locs: Vec<Value> = find_ident_spans(source, &word)
        .into_iter()
        .map(|sp| {
            json!({
                "uri": uri,
                "range": span_to_lsp_range(source, sp)
            })
        })
        .collect();
    json!(locs)
}

fn compute_prepare_rename(source: &str, line: usize, col: usize) -> Option<Value> {
    let word = word_at_position(source, line, col)?;
    let spans = find_ident_spans(source, &word);
    if spans.is_empty() {
        return None;
    }
    let cursor_off = lsp_pos_to_offset(source, line, col);
    let target_sp = spans
        .into_iter()
        .find(|sp| cursor_off >= sp.start && cursor_off <= sp.end)?;
    Some(json!({
        "range": span_to_lsp_range(source, target_sp),
        "placeholder": word
    }))
}

fn compute_rename(
    uri: &str,
    source: &str,
    line: usize,
    col: usize,
    new_name: &str,
) -> Option<Value> {
    if new_name.trim().is_empty() {
        return None;
    }
    let word = word_at_position(source, line, col)?;
    let spans = find_ident_spans(source, &word);
    if spans.is_empty() {
        return None;
    }
    let text_edits: Vec<Value> = spans
        .into_iter()
        .map(|sp| {
            json!({
                "range": span_to_lsp_range(source, sp),
                "newText": new_name
            })
        })
        .collect();
    Some(json!({
        "changes": {
            uri: text_edits
        }
    }))
}

fn compute_code_actions(uri: &str, source: &str, diagnostics: &Value) -> Value {
    let mut actions = Vec::new();
    let has_e0010 = diagnostics
        .as_array()
        .map(|arr| {
            arr.iter().any(|d| {
                d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("E0010") || m.contains("纯中文模式"))
            })
        })
        .unwrap_or(false);

    let formatted = format_source(source, FmtStyle::Zh);
    if formatted != source {
        let title = if has_e0010 {
            "一键修复 [E0010]：将英文符号与注释规范为纯中文格式 (ling fmt)"
        } else {
            "规范化灵语中文符号与缩进 (ling fmt)"
        };
        let edits = compute_formatting_edits(source);
        actions.push(json!({
            "title": title,
            "kind": "quickfix",
            "isPreferred": has_e0010,
            "edit": {
                "changes": {
                    uri: edits
                }
            }
        }));
    }
    json!(actions)
}

fn lsp_pos_to_offset(source: &str, target_line: usize, target_utf16_col: usize) -> usize {
    let mut cur_line = 0usize;
    let mut line_start = 0usize;
    for (idx, ch) in source.char_indices() {
        if cur_line == target_line {
            break;
        }
        if ch == '\n' {
            cur_line += 1;
            line_start = idx + 1;
        }
    }
    let mut utf16_col = 0usize;
    let mut off = line_start;
    for ch in source[line_start..].chars() {
        if ch == '\n' || utf16_col >= target_utf16_col {
            break;
        }
        utf16_col += ch.len_utf16();
        off += ch.len_utf8();
    }
    off
}
