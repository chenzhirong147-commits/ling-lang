#[path = "../../ling-cli/src/fmt.rs"]
mod fmt_engine;

use ling_ast::{StructDecl, TopDecl, TypeExpr};
use ling_lexer::tokenize;
use ling_mir::lower;
use ling_parser::parse;
use ling_sap::{parse_and_align, render_schema_hint, SapField, SapStruct, SapType};
use ling_sema::check;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;

static RESULT_BUF: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn set_result_str(s: String) -> usize {
    let bytes = s.into_bytes();
    let len = bytes.len();
    if let Ok(mut guard) = RESULT_BUF.lock() {
        *guard = bytes;
    }
    len
}

#[no_mangle]
pub extern "C" fn ling_wasm_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[no_mangle]
pub extern "C" fn ling_wasm_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        unsafe {
            let _ = Vec::from_raw_parts(ptr, 0, len);
        }
    }
}

#[no_mangle]
pub extern "C" fn ling_wasm_result_ptr() -> *const u8 {
    RESULT_BUF
        .lock()
        .map(|g| g.as_ptr())
        .unwrap_or(std::ptr::null())
}

#[no_mangle]
pub extern "C" fn ling_wasm_result_len() -> usize {
    RESULT_BUF.lock().map(|g| g.len()).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn ling_wasm_version() -> usize {
    set_result_str("2.0.0".to_string())
}

unsafe fn read_utf8<'a>(ptr: *const u8, len: usize) -> &'a str {
    if ptr.is_null() || len == 0 {
        return "";
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    std::str::from_utf8(slice).unwrap_or("")
}

/// 真实运行灵语全套前端编译器（词法 -> 语法 -> 语义静态检查 -> MIR 降级）
#[no_mangle]
pub extern "C" fn ling_wasm_check(ptr: *const u8, len: usize) -> i32 {
    let source = unsafe { read_utf8(ptr, len) };
    let out = check_source_json(source);
    let ok = out["ok"].as_bool().unwrap_or(false);
    set_result_str(out.to_string());
    if ok { 1 } else { 0 }
}

/// 导出中文 MIR 中间表示文本（供 Playground 中文 MIR 标签页直调）
#[no_mangle]
pub extern "C" fn ling_wasm_dump_ir(ptr: *const u8, len: usize) -> i32 {
    let source = unsafe { read_utf8(ptr, len) };
    let out = check_source_json(source);
    if out["ok"].as_bool().unwrap_or(false) {
        let mir_text = out["mir"].as_str().unwrap_or("").to_string();
        set_result_str(mir_text);
        1
    } else {
        set_result_str("【MIR 导出失败】请先修复源码语法或语义错误。".to_string());
        0
    }
}

/// 真实运行纯中文格式化引擎
#[no_mangle]
pub extern "C" fn ling_wasm_fmt(ptr: *const u8, len: usize) -> i32 {
    let source = unsafe { read_utf8(ptr, len) };
    let formatted = fmt_engine::format_source(source, fmt_engine::FmtStyle::Zh);
    set_result_str(formatted);
    1
}

/// 从源码提取第一个 `结构` 定义并用真实 Rust `ling-sap` 引擎对大模型原始输出执行 5 阶段容错修复
#[no_mangle]
pub extern "C" fn ling_wasm_sap_parse(
    src_ptr: *const u8,
    src_len: usize,
    raw_ptr: *const u8,
    raw_len: usize,
) -> i32 {
    let source = unsafe { read_utf8(src_ptr, src_len) };
    let raw_llm = unsafe { read_utf8(raw_ptr, raw_len) };
    let out = sap_parse_json(source, raw_llm);
    let ok = out["ok"].as_bool().unwrap_or(false);
    set_result_str(out.to_string());
    if ok { 1 } else { 0 }
}

pub fn check_source_json(source: &str) -> Value {
    let token_count = tokenize(source).map(|t| t.len()).unwrap_or(0);

    let program = match parse(source) {
        Ok(p) => p,
        Err(diags) => {
            let rendered_list: Vec<Value> = diags
                .iter()
                .map(|d| {
                    json!({
                        "code": d.code,
                        "message": d.message,
                        "hint": d.hint,
                        "rendered": d.render("main.ling", source)
                    })
                })
                .collect();
            return json!({
                "ok": false,
                "stage": "lex_or_parse",
                "token_count": token_count,
                "diagnostics": rendered_list,
                "mir": ""
            });
        }
    };

    let sema = match check(&program) {
        Ok(s) => s,
        Err(diags) => {
            let rendered_list: Vec<Value> = diags
                .iter()
                .map(|d| {
                    json!({
                        "code": d.code,
                        "message": d.message,
                        "hint": d.hint,
                        "rendered": d.render("main.ling", source)
                    })
                })
                .collect();
            return json!({
                "ok": false,
                "stage": "sema",
                "token_count": token_count,
                "diagnostics": rendered_list,
                "mir": ""
            });
        }
    };

    let mir = lower(&program, &sema);
    let flow_count = mir
        .functions
        .iter()
        .filter(|f| {
            !f.name.starts_with("__test_")
                && !f.name.starts_with("__par_body_")
                && !f.name.starts_with("__closure_")
                && !f.name.starts_with("__方法_")
        })
        .count();

    json!({
        "ok": true,
        "stage": "mir",
        "token_count": token_count,
        "summary": {
            "models": mir.models.len(),
            "structs": mir.structs.len(),
            "tasks": mir.tasks.len(),
            "tools": mir.tools.len(),
            "flows": flow_count,
            "tests": mir.tests.len()
        },
        "diagnostics": [],
        "mir": mir.to_string()
    })
}

pub fn sap_parse_json(source: &str, raw_llm: &str) -> Value {
    let (struct_name, schema) = extract_first_struct_schema(source).unwrap_or_else(|| {
        (
            "工单分析（默认演示）".to_string(),
            SapType::Struct(SapStruct {
                name: "工单分析".into(),
                fields: vec![
                    SapField {
                        name: "分类".into(),
                        doc: Some("用户核心诉求分类".into()),
                        ty: SapType::Enum(vec![
                            "退款".into(),
                            "物流异常".into(),
                            "商品破损".into(),
                            "普通咨询".into(),
                        ]),
                    },
                    SapField {
                        name: "情绪分".into(),
                        doc: Some("情绪激烈程度：1 平静，5 极度愤怒".into()),
                        ty: SapType::IntRange { min: 1, max: 5 },
                    },
                    SapField {
                        name: "订单号".into(),
                        doc: None,
                        ty: SapType::Optional(Box::new(SapType::Text)),
                    },
                    SapField {
                        name: "风险点".into(),
                        doc: None,
                        ty: SapType::List(Box::new(SapType::Text)),
                    },
                ],
            }),
        )
    });

    let schema_hint = render_schema_hint(&schema);
    match parse_and_align(raw_llm, &schema) {
        Ok(res) => json!({
            "ok": true,
            "struct_name": struct_name,
            "schema_hint": schema_hint,
            "thinking": res.thinking,
            "warnings": res.warnings,
            "value": res.value,
            "error": Value::Null
        }),
        Err(err) => json!({
            "ok": false,
            "struct_name": struct_name,
            "schema_hint": schema_hint,
            "thinking": Value::Null,
            "warnings": [],
            "value": Value::Null,
            "error": err.message
        }),
    }
}

fn extract_first_struct_schema(source: &str) -> Option<(String, SapType)> {
    let prog = parse(source).ok()?;
    let mut structs: HashMap<String, &StructDecl> = HashMap::new();
    let mut first_name: Option<String> = None;
    for d in &prog.decls {
        if let TopDecl::Struct(s) = d {
            if first_name.is_none() {
                first_name = Some(s.name.clone());
            }
            structs.insert(s.name.clone(), s);
        }
    }
    let name = first_name?;
    let s = structs.get(&name)?;
    Some((name, struct_to_sap(s, &structs)))
}

fn struct_to_sap(s: &StructDecl, all: &HashMap<String, &StructDecl>) -> SapType {
    SapType::Struct(SapStruct {
        name: s.name.clone(),
        fields: s
            .fields
            .iter()
            .map(|f| SapField {
                name: f.name.clone(),
                doc: f.doc.clone(),
                ty: type_expr_to_sap(&f.ty, all),
            })
            .collect(),
    })
}

fn type_expr_to_sap(ty: &TypeExpr, all: &HashMap<String, &StructDecl>) -> SapType {
    match ty {
        TypeExpr::Void => SapType::Optional(Box::new(SapType::Text)),
        TypeExpr::Text | TypeExpr::Image | TypeExpr::File | TypeExpr::Map(_, _) | TypeExpr::Func { .. } => SapType::Text,
        TypeExpr::Int => SapType::Int,
        TypeExpr::Float => SapType::Float,
        TypeExpr::Bool => SapType::Bool,
        TypeExpr::IntRange { min, max } => SapType::IntRange {
            min: *min,
            max: *max,
        },
        TypeExpr::Literal(s) => SapType::Enum(vec![s.clone()]),
        TypeExpr::List(inner) => SapType::List(Box::new(type_expr_to_sap(inner, all))),
        TypeExpr::Optional(inner) => SapType::Optional(Box::new(type_expr_to_sap(inner, all))),
        TypeExpr::Union(items) => {
            let lits: Vec<String> = items
                .iter()
                .filter_map(|it| match it {
                    TypeExpr::Literal(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            if lits.is_empty() {
                SapType::Text
            } else {
                SapType::Enum(lits)
            }
        }
        TypeExpr::Named(n) | TypeExpr::Generic { name: n, .. } => all
            .get(n)
            .map(|s| struct_to_sap(s, all))
            .unwrap_or(SapType::Text),
        TypeExpr::EnumVariants(vars) => {
            SapType::Enum(vars.iter().map(|v| v.name.clone()).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wasm_check_and_sap() {
        let src = r#"
结构 工单分析 ｛
    分类：“退款”、“物流异常”
    情绪分：1。。5
｝
流程 入口（话：文本）-》 文本 ｛
    返回 话
｝
"#;
        let res = check_source_json(src);
        assert_eq!(res["ok"], true);
        assert_eq!(res["summary"]["structs"], 1);
        assert!(res["mir"].as_str().unwrap().contains("fn 入口"));

        let sap = sap_parse_json(
            src,
            "<think>判断</think>\n```json\n{“分类”：“申请退款”，“情绪分”：“5分”，}\n```",
        );
        assert_eq!(sap["ok"], true);
        assert_eq!(sap["value"]["分类"], "退款");
        assert_eq!(sap["value"]["情绪分"], 5);
        assert_eq!(ling_wasm_version(), "2.0.0".len());
        let ver_str = unsafe { read_utf8(ling_wasm_result_ptr(), ling_wasm_result_len()) };
        assert_eq!(ver_str, "2.0.0");
        let with_impl = "结构 盒 ｛ 值：整数 ｝\n实现 盒 ｛ 函数 取（自身）-》 整数 ｛ 返回 自身。值 ｝ ｝\n流程 主（）-》 整数 ｛ 返回 1 ｝\n";
        let impl_res = check_source_json(with_impl);
        assert_eq!(impl_res["ok"], true);
        assert_eq!(impl_res["summary"]["flows"], 1);
    }
}
