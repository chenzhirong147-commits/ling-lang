use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// SAP 期望的目标类型契约（独立于编译器前端，可单独作为 crate 复用）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SapType {
    Text,
    Int,
    IntRange { min: i64, max: i64 },
    Float,
    Bool,
    Enum(Vec<String>),
    List(Box<SapType>),
    Optional(Box<SapType>),
    Struct(SapStruct),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SapStruct {
    pub name: String,
    pub fields: Vec<SapField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SapField {
    pub name: String,
    pub doc: Option<String>,
    pub ty: SapType,
}

#[derive(Debug, Clone)]
pub struct SapOutput {
    pub value: Value,
    pub thinking: Option<String>,
    pub repaired_json: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SapError {
    pub message: String,
    pub raw_candidate: String,
}

impl std::fmt::Display for SapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

/// 中文增强型 SAP 5 级自愈解析入口
pub fn parse_and_align(raw: &str, schema: &SapType) -> Result<SapOutput, SapError> {
    let mut warnings = Vec::new();

    // 1. 剥离推理模型的 <think>...</think> 思考过程
    let (thinking, without_think) = strip_think_blocks(raw);

    // 若目标就是纯文本，直接返回清理后的内容
    if matches!(schema, SapType::Text) {
        return Ok(SapOutput {
            value: Value::String(without_think.trim().to_string()),
            thinking,
            repaired_json: without_think.trim().to_string(),
            warnings,
        });
    }

    // 2. 剥离 Markdown 代码围栏并提取外层 JSON 候选片段
    let unfenced = strip_markdown_fence(&without_think);
    let candidate = extract_json_candidate(&unfenced).unwrap_or_else(|| unfenced.trim().to_string());

    // 3. 修复中文大模型常见破损 JSON（中文引号、全角冒号/逗号、尾逗号、未转义换行、截断括号）
    let repaired = repair_chinese_json(&candidate, &mut warnings);

    let parsed: Value = serde_json::from_str(&repaired).map_err(|e| SapError {
        message: format!("SAP JSON 容错修复后仍无法解析: {}", e),
        raw_candidate: repaired.clone(),
    })?;

    // 4. Schema 柔性对齐与约束校验
    let aligned = align_value(&parsed, schema, "$", &mut warnings).map_err(|msg| SapError {
        message: msg,
        raw_candidate: repaired.clone(),
    })?;

    Ok(SapOutput {
        value: aligned,
        thinking,
        repaired_json: repaired,
        warnings,
    })
}

/// 流式部分对象解析（Streaming Partial Object SAP）：
/// 在 SSE Token 流式生成过程中容忍未闭合 JSON 与缺失字段，尽可能增量还原已有字段
pub fn parse_partial(raw: &str, schema: &SapType) -> Option<Value> {
    let (_, without_think) = strip_think_blocks(raw);
    if matches!(schema, SapType::Text) {
        let t = without_think.trim();
        return if t.is_empty() {
            None
        } else {
            Some(Value::String(t.to_string()))
        };
    }
    let unfenced = strip_markdown_fence(&without_think);
    let candidate = extract_json_candidate(&unfenced)?;
    let mut warnings = Vec::new();
    let repaired = repair_chinese_json(&candidate, &mut warnings);
    serde_json::from_str::<Value>(&repaired).ok()
}

/// 生成给大模型的精简中文 Schema 约束提示
pub fn render_schema_hint(schema: &SapType) -> String {
    match schema {
        SapType::Text => "请直接输出纯文本内容，不要使用 JSON 或代码块包裹。".into(),
        SapType::Struct(s) => {
            let mut out = format!("请严格仅输出一个符合以下结构的 JSON 对象（{}）：\n{{\n", s.name);
            for f in &s.fields {
                let desc = f
                    .doc
                    .as_deref()
                    .map(|d| format!(" // {}", d))
                    .unwrap_or_default();
                out.push_str(&format!("  \"{}\": {},{}\n", f.name, describe_type(&f.ty), desc));
            }
            out.push('}');
            out
        }
        other => format!("请严格返回符合类型 {} 的 JSON 值。", describe_type(other)),
    }
}

fn describe_type(ty: &SapType) -> String {
    match ty {
        SapType::Text => "字符串".into(),
        SapType::Int => "整数".into(),
        SapType::IntRange { min, max } => format!("整数({}..{})", min, max),
        SapType::Float => "小数".into(),
        SapType::Bool => "true 或 false".into(),
        SapType::Enum(opts) => opts
            .iter()
            .map(|o| format!("\"{}\"", o))
            .collect::<Vec<_>>()
            .join(" | "),
        SapType::List(inner) => format!("[{}]", describe_type(inner)),
        SapType::Optional(inner) => format!("{} 或 null", describe_type(inner)),
        SapType::Struct(s) => format!("对象<{}>", s.name),
    }
}

fn strip_think_blocks(raw: &str) -> (Option<String>, String) {
    let mut thinking_parts = Vec::new();
    let mut rest = raw.to_string();
    while let Some(start) = rest.find("<think>") {
        if let Some(end_rel) = rest[start..].find("</think>") {
            let end = start + end_rel + "</think>".len();
            let inner = rest[start + "<think>".len()..start + end_rel].trim().to_string();
            if !inner.is_empty() {
                thinking_parts.push(inner);
            }
            rest.replace_range(start..end, "");
        } else {
            break;
        }
    }
    let thinking = if thinking_parts.is_empty() {
        None
    } else {
        Some(thinking_parts.join("\n"))
    };
    (thinking, rest)
}

fn strip_markdown_fence(input: &str) -> String {
    let trimmed = input.trim();
    if let Some(fence_start) = trimmed.find("```") {
        let after = &trimmed[fence_start + 3..];
        let body_start = after.find('\n').map(|i| i + 1).unwrap_or(0);
        let body = &after[body_start..];
        if let Some(fence_end) = body.rfind("```") {
            return body[..fence_end].trim().to_string();
        }
        return body.trim().to_string();
    }
    trimmed.to_string()
}

fn extract_json_candidate(input: &str) -> Option<String> {
    let start_obj = input.find('{');
    let start_arr = input.find('[');
    let (start, open, close) = match (start_obj, start_arr) {
        (Some(o), Some(a)) if o < a => (o, '{', '}'),
        (Some(_), Some(a)) => (a, '[', ']'),
        (Some(o), None) => (o, '{', '}'),
        (None, Some(a)) => (a, '[', ']'),
        (None, None) => return None,
    };

    let slice = &input[start..];
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    let mut end_idx = None;
    for (idx, ch) in slice.char_indices() {
        if in_str {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' || ch == '”' {
                in_str = false;
            }
            continue;
        }
        if ch == '"' || ch == '“' {
            in_str = true;
            continue;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                end_idx = Some(idx + ch.len_utf8());
                break;
            }
        }
    }

    Some(match end_idx {
        Some(end) => slice[..end].to_string(),
        None => slice.to_string(), // 截断 JSON，交由下一步自动补全闭合括号
    })
}

fn repair_chinese_json(input: &str, warnings: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let mut in_str = false;
    let mut escape = false;
    let mut stack: Vec<char> = Vec::new();
    let mut repaired_any = false;

    for ch in input.chars() {
        if in_str {
            if escape {
                out.push(ch);
                escape = false;
            } else if ch == '\\' {
                out.push(ch);
                escape = true;
            } else if ch == '"' {
                out.push('"');
                in_str = false;
            } else if ch == '”' {
                out.push('"');
                in_str = false;
                repaired_any = true;
            } else if ch == '\n' {
                out.push_str("\\n");
                repaired_any = true;
            } else if ch == '\r' {
                // ignore CR inside string
            } else {
                out.push(ch);
            }
            continue;
        }

        match ch {
            '"' => {
                out.push('"');
                in_str = true;
            }
            '“' => {
                out.push('"');
                in_str = true;
                repaired_any = true;
            }
            '：' => {
                out.push(':');
                repaired_any = true;
            }
            '，' => {
                out.push(',');
                repaired_any = true;
            }
            '{' => {
                stack.push('}');
                out.push('{');
            }
            '[' => {
                stack.push(']');
                out.push('[');
            }
            '}' | ']' => {
                // 去除紧贴闭合括号前的尾逗号
                let trimmed_len = out.trim_end().len();
                if out[..trimmed_len].ends_with(',') {
                    out.truncate(trimmed_len - 1);
                    repaired_any = true;
                }
                if stack.last() == Some(&ch) {
                    stack.pop();
                }
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }

    if in_str {
        out.push('"');
        repaired_any = true;
    }

    // 去除末尾孤立逗号并补齐截断括号
    let trimmed_len = out.trim_end().len();
    if out[..trimmed_len].ends_with(',') {
        out.truncate(trimmed_len - 1);
        repaired_any = true;
    }
    while let Some(closing) = stack.pop() {
        out.push(closing);
        repaired_any = true;
    }

    if repaired_any {
        warnings.push("SAP 已自动修复模型输出的中文标点/尾逗号/截断 JSON 瑕疵".into());
    }
    out
}

fn align_value(
    val: &Value,
    schema: &SapType,
    path: &str,
    warnings: &mut Vec<String>,
) -> Result<Value, String> {
    match schema {
        SapType::Optional(inner) => {
            if val.is_null() {
                return Ok(Value::Null);
            }
            if let Some(s) = val.as_str() {
                let t = s.trim();
                if t.is_empty() || t.eq_ignore_ascii_case("null") || t == "无" || t == "空" {
                    return Ok(Value::Null);
                }
            }
            align_value(val, inner, path, warnings)
        }
        SapType::Text => match val {
            Value::String(s) => Ok(Value::String(s.clone())),
            Value::Number(n) => Ok(Value::String(n.to_string())),
            Value::Bool(b) => Ok(Value::String(b.to_string())),
            _ => Err(format!("字段 {} 期望文本，但得到 {}", path, val)),
        },
        SapType::Int => coerce_int(val, path, warnings).map(|n| Value::Number(n.into())),
        SapType::IntRange { min, max } => {
            let n = coerce_int(val, path, warnings)?;
            if n < *min || n > *max {
                return Err(format!(
                    "字段 {} 数值 {} 超出允许范围 {}..{}",
                    path, n, min, max
                ));
            }
            Ok(Value::Number(n.into()))
        }
        SapType::Float => match val {
            Value::Number(n) => Ok(Value::Number(n.clone())),
            Value::String(s) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| format!("字段 {} 无法将 '{}' 转为小数", path, s)),
            _ => Err(format!("字段 {} 期望小数，但得到 {}", path, val)),
        },
        SapType::Bool => match val {
            Value::Bool(b) => Ok(Value::Bool(*b)),
            Value::String(s) => match s.trim().to_lowercase().as_str() {
                "true" | "真" | "是" | "1" | "yes" => {
                    warnings.push(format!("字段 {} 已将字符串 '{}' 柔性转为布尔 true", path, s));
                    Ok(Value::Bool(true))
                }
                "false" | "假" | "否" | "0" | "no" => {
                    warnings.push(format!("字段 {} 已将字符串 '{}' 柔性转为布尔 false", path, s));
                    Ok(Value::Bool(false))
                }
                _ => Err(format!("字段 {} 无法将 '{}' 转为布尔值", path, s)),
            },
            _ => Err(format!("字段 {} 期望布尔值，但得到 {}", path, val)),
        },
        SapType::Enum(options) => {
            let s = val
                .as_str()
                .ok_or_else(|| format!("字段 {} 期望枚举文本，但得到 {}", path, val))?
                .trim();
            if options.iter().any(|o| o == s) {
                return Ok(Value::String(s.to_string()));
            }
            // 唯一子串柔性对齐（例如模型输出 "申请退款" -> 唯一命中枚举 "退款"）
            let matches: Vec<&String> = options
                .iter()
                .filter(|o| s.contains(o.as_str()) || o.contains(s))
                .collect();
            if matches.len() == 1 {
                warnings.push(format!(
                    "字段 {} 已将 '{}' 模糊对齐到枚举 '{}'",
                    path, s, matches[0]
                ));
                return Ok(Value::String(matches[0].clone()));
            }
            Err(format!(
                "字段 {} 值 '{}' 不在允许枚举 {:?} 中",
                path, s, options
            ))
        }
        SapType::List(inner) => match val {
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    out.push(align_value(
                        item,
                        inner,
                        &format!("{}[{}]", path, i),
                        warnings,
                    )?);
                }
                Ok(Value::Array(out))
            }
            Value::Null => Ok(Value::Array(Vec::new())),
            _ => Err(format!("字段 {} 期望列表，但得到 {}", path, val)),
        },
        SapType::Struct(s) => {
            let obj = val
                .as_object()
                .ok_or_else(|| format!("字段 {} 期望对象 <{}>，但得到 {}", path, s.name, val))?;
            let mut out = Map::new();
            for f in &s.fields {
                let fpath = format!("{}.{}", path, f.name);
                match obj.get(&f.name) {
                    Some(v) => {
                        let aligned = align_value(v, &f.ty, &fpath, warnings)?;
                        out.insert(f.name.clone(), aligned);
                    }
                    None => match &f.ty {
                        SapType::Optional(_) => {
                            out.insert(f.name.clone(), Value::Null);
                        }
                        SapType::List(_) => {
                            out.insert(f.name.clone(), Value::Array(Vec::new()));
                        }
                        _ => {
                            return Err(format!("结构 <{}> 缺少必填字段 '{}'", s.name, f.name));
                        }
                    },
                }
            }
            Ok(Value::Object(out))
        }
    }
}

fn coerce_int(val: &Value, path: &str, warnings: &mut Vec<String>) -> Result<i64, String> {
    match val {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i)
            } else if let Some(f) = n.as_f64() {
                Ok(f.round() as i64)
            } else {
                Err(format!("字段 {} 数值无效", path))
            }
        }
        Value::String(s) => {
            let digits: String = s
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            let parsed = digits
                .parse::<i64>()
                .map_err(|_| format!("字段 {} 无法将 '{}' 转为整数", path, s))?;
            warnings.push(format!("字段 {} 已将字符串 '{}' 柔性转为整数 {}", path, s, parsed));
            Ok(parsed)
        }
        _ => Err(format!("字段 {} 期望整数，但得到 {}", path, val)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket_schema() -> SapType {
        SapType::Struct(SapStruct {
            name: "工单分析".into(),
            fields: vec![
                SapField {
                    name: "分类".into(),
                    doc: Some("核心诉求".into()),
                    ty: SapType::Enum(vec![
                        "退款".into(),
                        "物流异常".into(),
                        "商品破损".into(),
                        "普通咨询".into(),
                    ]),
                },
                SapField {
                    name: "情绪分".into(),
                    doc: Some("1到5分".into()),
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
        })
    }

    #[test]
    fn test_deepseek_r1_think_and_chinese_broken_json() {
        let raw = r#"
<think>
用户情绪很激动，提到了订单 20261223001，要求马上退款。
</think>
好的，为您提取结果如下：
```json
{
    “分类”： “申请退款”，
    “情绪分”： “5分”，
    “订单号”： “20261223001”，
    “风险点”： [“投诉升级风险”，],
}
```
希望能帮到您！
"#;
        let out = parse_and_align(raw, &ticket_schema()).expect("SAP should recover");
        assert!(out.thinking.is_some());
        assert_eq!(out.value["分类"], "退款");
        assert_eq!(out.value["情绪分"], 5);
        assert_eq!(out.value["订单号"], "20261223001");
        assert_eq!(out.value["风险点"][0], "投诉升级风险");
        assert!(!out.warnings.is_empty());
    }

    #[test]
    fn test_truncated_json_recovery() {
        let raw = r#"{"分类": "物流异常", "情绪分": 3, "订单号": "无", "风险点": ["超时未揽收""#;
        let out = parse_and_align(raw, &ticket_schema()).expect("should close truncated json");
        assert_eq!(out.value["分类"], "物流异常");
        assert!(out.value["订单号"].is_null());
        assert_eq!(out.value["风险点"][0], "超时未揽收");
    }

    #[test]
    fn test_range_violation_detected() {
        let raw = r#"{"分类": "退款", "情绪分": 9, "风险点": []}"#;
        let err = parse_and_align(raw, &ticket_schema()).unwrap_err();
        assert!(err.message.contains("超出允许范围"));
    }
}
