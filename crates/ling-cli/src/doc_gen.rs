use ling_ast::*;
use ling_parser::parse;
use std::fs;
use std::path::{Path, PathBuf};

/// 自动扫描单个 `.ling` 文件或目录，提取 `###` 文档注释与结构/枚举/实现方法/任务/工具/流程签名，生成中文 Markdown 或 HTML 文档
pub fn generate_docs(input_path: &Path, html_mode: bool) -> Result<String, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    if input_path.is_file() {
        files.push(input_path.to_path_buf());
    } else if input_path.is_dir() {
        collect_ling_files(input_path, &mut files)?;
        files.sort();
    } else {
        return Err(format!("路径不存在: {}", input_path.display()));
    }

    if files.is_empty() {
        return Err(format!("在 '{}' 中未找到任何 .ling 文件", input_path.display()));
    }

    let mut md = String::new();
    let title = input_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("灵语 API 文档");
    md.push_str(&format!("# {} — 灵语（Ling）API 参考文档\n\n", title));
    md.push_str(&format!(
        "> 由 `ling doc` 自动生成（共收录 {} 个模块文件）\n\n",
        files.len()
    ));

    for file in &files {
        let src = fs::read_to_string(file)
            .map_err(|e| format!("读取 '{}' 失败: {}", file.display(), e))?;
        let prog = parse(&src).map_err(|diags| {
            let mut msg = format!("解析 '{}' 失败:\n", file.display());
            for d in diags {
                msg.push_str(&d.render(&file.display().to_string(), &src));
            }
            msg
        })?;

        let mod_name = file
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("模块");
        md.push_str(&format!("## 模块：`{}`\n\n", mod_name));

        let mut consts = Vec::new();
        let mut types = Vec::new();
        let mut traits = Vec::new();
        let mut structs = Vec::new();
        let mut impls = Vec::new();
        let mut tasks = Vec::new();
        let mut tools = Vec::new();
        let mut flows = Vec::new();

        for decl in &prog.decls {
            match decl {
                TopDecl::Const(c) if !c.is_private => consts.push(c),
                TopDecl::TypeAlias(t) if !t.is_private => types.push(t),
                TopDecl::Trait(tr) if !tr.is_private => traits.push(tr),
                TopDecl::Struct(s) if !s.is_private => structs.push(s),
                TopDecl::Impl(im) => impls.push(im),
                TopDecl::Task(t) if !t.is_private => tasks.push(t),
                TopDecl::Tool(t) if !t.is_private => tools.push(t),
                TopDecl::Flow(f) if !f.is_private => flows.push(f),
                _ => {}
            }
        }

        if !consts.is_empty() {
            md.push_str("### 常量\n\n");
            for c in consts {
                let ty_str = c
                    .ty
                    .as_ref()
                    .map(|t| format!("：{}", fmt_type(t)))
                    .unwrap_or_default();
                md.push_str(&format!("- `常量 {}{}`\n", c.name, ty_str));
            }
            md.push('\n');
        }

        if !types.is_empty() {
            md.push_str("### 类型与代数枚举\n\n");
            for t in types {
                let tp = fmt_type_params(&t.type_params);
                md.push_str(&format!(
                    "#### `类型 {}{} ＝ {}`\n\n",
                    t.name,
                    tp,
                    fmt_type(&t.ty)
                ));
                if let Some(ref doc) = t.doc {
                    md.push_str(&format!("{}\n\n", doc));
                }
            }
        }

        if !structs.is_empty() {
            md.push_str("### 结构体\n\n");
            for s in structs {
                let tp = fmt_type_params(&s.type_params);
                md.push_str(&format!("#### `结构 {}{}`\n\n", s.name, tp));
                if let Some(ref doc) = s.doc {
                    md.push_str(&format!("{}\n\n", doc));
                }
                if !s.fields.is_empty() {
                    md.push_str("| 字段 | 类型 | 说明 |\n| --- | --- | --- |\n");
                    for f in &s.fields {
                        let d = f.doc.as_deref().unwrap_or("—").replace('\n', " ");
                        md.push_str(&format!("| `{}` | `{}` | {} |\n", f.name, fmt_type(&f.ty), d));
                    }
                    md.push('\n');
                }
            }
        }

        if !traits.is_empty() {
            md.push_str("### 接口（`接口`）\n\n");
            for tr in traits {
                let tp = fmt_type_params(&tr.type_params);
                md.push_str(&format!("#### `接口 {}{}`\n\n", tr.name, tp));
                if let Some(ref doc) = tr.doc {
                    md.push_str(&format!("{}\n\n", doc));
                }
                for m in &tr.methods {
                    let suffix = if m.default_body.is_some() {
                        "（含默认实现）"
                    } else {
                        ""
                    };
                    md.push_str(&format!(
                        "- `函数 {}（{}）-》 {}`{}\n",
                        m.name,
                        fmt_params(&m.params),
                        fmt_type(&m.ret_ty),
                        suffix
                    ));
                    if let Some(ref doc) = m.doc {
                        md.push_str(&format!("  - {}\n", doc.replace('\n', " ")));
                    }
                }
                md.push('\n');
            }
        }

        if !impls.is_empty() {
            let mut rendered_impls = String::new();
            for im in impls {
                let pub_methods: Vec<_> = im.methods.iter().filter(|m| !m.is_private).collect();
                if pub_methods.is_empty() {
                    continue;
                }
                let tp = fmt_type_params(&im.type_params);
                if let Some(ref tr_name) = im.trait_name {
                    rendered_impls.push_str(&format!("#### `实现 {} 为 {}{}`\n\n", tr_name, im.target, tp));
                } else {
                    rendered_impls.push_str(&format!("#### `实现 {}{}`\n\n", im.target, tp));
                }
                for m in pub_methods {
                    rendered_impls.push_str(&format!(
                        "- `函数 {}{}（{}）-》 {}`\n",
                        m.name,
                        fmt_type_params(&m.type_params),
                        fmt_params(&m.params),
                        fmt_type(&m.ret_ty)
                    ));
                    if let Some(ref doc) = m.doc {
                        rendered_impls.push_str(&format!("  - {}\n", doc.replace('\n', " ")));
                    }
                }
                rendered_impls.push('\n');
            }
            if !rendered_impls.is_empty() {
                md.push_str("### 绑定方法（`实现`）\n\n");
                md.push_str(&rendered_impls);
            }
        }

        if !tools.is_empty() {
            md.push_str("### 外部工具\n\n");
            for t in tools {
                let rt = t
                    .ret_ty
                    .as_ref()
                    .map(fmt_type)
                    .unwrap_or_else(|| "文本".into());
                md.push_str(&format!(
                    "- `工具 {}（{}）-》 {}` 来自 `{}`\n",
                    t.name,
                    fmt_params(&t.params),
                    rt,
                    t.source
                ));
                if let Some(ref doc) = t.doc {
                    md.push_str(&format!("  - {}\n", doc.replace('\n', " ")));
                }
            }
            md.push('\n');
        }

        if !tasks.is_empty() {
            md.push_str("### AI 提示任务\n\n");
            for t in tasks {
                md.push_str(&format!(
                    "#### `任务 {}（{}）-》 {}`\n\n",
                    t.name,
                    fmt_params(&t.params),
                    fmt_type(&t.ret_ty)
                ));
                if let Some(ref doc) = t.doc {
                    md.push_str(&format!("{}\n\n", doc));
                }
            }
        }

        if !flows.is_empty() {
            md.push_str("### 函数与流程\n\n");
            for f in flows {
                md.push_str(&format!(
                    "#### `函数 {}{}（{}）-》 {}`\n\n",
                    f.name,
                    fmt_type_params(&f.type_params),
                    fmt_params(&f.params),
                    fmt_type(&f.ret_ty)
                ));
                if let Some(ref doc) = f.doc {
                    md.push_str(&format!("{}\n\n", doc));
                }
            }
        }
    }

    if html_mode {
        Ok(wrap_markdown_as_html(title, &md))
    } else {
        Ok(md)
    }
}

fn collect_ling_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("读取目录 '{}' 失败: {}", dir.display(), e))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !matches!(name, ".git" | "target" | ".ling_packages" | "node_modules") {
                collect_ling_files(&p, out)?;
            }
        } else if p.extension().and_then(|s| s.to_str()) == Some("ling") {
            out.push(p);
        }
    }
    Ok(())
}

fn fmt_type_params(tps: &[String]) -> String {
    if tps.is_empty() {
        String::new()
    } else {
        format!("《{}》", tps.join("，"))
    }
}

fn fmt_params(params: &[Param]) -> String {
    params
        .iter()
        .map(|p| {
            let def = if p.default.is_some() { " ＝ ..." } else { "" };
            format!("{}：{}{}", p.name, fmt_type(&p.ty), def)
        })
        .collect::<Vec<_>>()
        .join("，")
}

fn fmt_type(ty: &TypeExpr) -> String {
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
            args.iter().map(fmt_type).collect::<Vec<_>>().join("，")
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
                        v.fields.iter().map(fmt_type).collect::<Vec<_>>().join("，")
                    )
                }
            })
            .collect::<Vec<_>>()
            .join(" 、 "),
        TypeExpr::Literal(s) => format!("“{}”", s),
        TypeExpr::IntRange { min, max } => format!("{}。。{}", min, max),
        TypeExpr::List(inner) => format!("{}【】", fmt_type(inner)),
        TypeExpr::Map(k, v) => format!("映射《{}，{}》", fmt_type(k), fmt_type(v)),
        TypeExpr::Optional(inner) => format!("{}？", fmt_type(inner)),
        TypeExpr::Union(items) => items.iter().map(fmt_type).collect::<Vec<_>>().join(" 、 "),
        TypeExpr::Func { params, ret } => format!(
            "函数（{}）-》 {}",
            params.iter().map(fmt_type).collect::<Vec<_>>().join("，"),
            fmt_type(ret)
        ),
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_inline_md(s: &str) -> String {
    let escaped = escape_html(s);
    let mut out = String::with_capacity(escaped.len() + 16);
    let mut in_code = false;
    for ch in escaped.chars() {
        if ch == '`' {
            out.push_str(if in_code { "</code>" } else { "<code>" });
            in_code = !in_code;
        } else {
            out.push(ch);
        }
    }
    if in_code {
        out.push_str("</code>");
    }
    out
}

fn render_markdown_body(md: &str) -> String {
    let mut html = String::new();
    let mut in_code_block = false;
    let mut in_table = false;
    let mut table_header_done = false;

    for line in md.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_table {
                html.push_str("</tbody></table>\n");
                in_table = false;
                table_header_done = false;
            }
            if in_code_block {
                html.push_str("</code></pre>\n");
            } else {
                html.push_str("<pre><code>");
            }
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block {
            html.push_str(&escape_html(line));
            html.push('\n');
            continue;
        }
        if trimmed.starts_with('|') && trimmed.ends_with('|') && trimmed.len() >= 2 {
            let cells: Vec<&str> = trimmed[1..trimmed.len() - 1].split('|').map(|c| c.trim()).collect();
            let is_sep = cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' '));
            if is_sep {
                continue;
            }
            if !in_table {
                html.push_str("<table><thead><tr>");
                for c in cells {
                    html.push_str(&format!("<th>{}</th>", render_inline_md(c)));
                }
                html.push_str("</tr></thead><tbody>\n");
                in_table = true;
                table_header_done = true;
            } else {
                let _ = table_header_done;
                html.push_str("<tr>");
                for c in cells {
                    html.push_str(&format!("<td>{}</td>", render_inline_md(c)));
                }
                html.push_str("</tr>\n");
            }
            continue;
        } else if in_table {
            html.push_str("</tbody></table>\n");
            in_table = false;
            table_header_done = false;
        }

        if let Some(rest) = trimmed.strip_prefix("### ") {
            html.push_str(&format!("<h3>{}</h3>\n", render_inline_md(rest)));
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            html.push_str(&format!("<h2>{}</h2>\n", render_inline_md(rest)));
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            html.push_str(&format!("<h1>{}</h1>\n", render_inline_md(rest)));
        } else if let Some(rest) = trimmed.strip_prefix("> ") {
            html.push_str(&format!("<blockquote>{}</blockquote>\n", render_inline_md(rest)));
        } else if trimmed == "---" {
            html.push_str("<hr />\n");
        } else if !trimmed.is_empty() {
            html.push_str(&format!("<p>{}</p>\n", render_inline_md(trimmed)));
        }
    }
    if in_code_block {
        html.push_str("</code></pre>\n");
    }
    if in_table {
        html.push_str("</tbody></table>\n");
    }
    html
}

fn wrap_markdown_as_html(title: &str, md: &str) -> String {
    let safe_title = escape_html(title);
    let body = render_markdown_body(md);
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<title>{safe_title} - 灵语 API 文档</title>
<style>
  body {{ font-family: "Microsoft YaHei", "PingFang SC", system-ui, sans-serif; max-width: 960px; margin: 2rem auto; padding: 0 1.5rem; line-height: 1.75; color: #1f2937; background: #f9fafb; }}
  h1, h2, h3 {{ color: #111827; margin-top: 1.6rem; }}
  h2 {{ border-bottom: 1px solid #e5e7eb; padding-bottom: 0.35rem; }}
  pre {{ background: #111827; color: #f3f4f6; border-radius: 8px; padding: 1rem 1.25rem; overflow-x: auto; font-family: "JetBrains Mono", Consolas, monospace; font-size: 13.5px; }}
  code {{ background: #e5e7eb; color: #111827; padding: 0.1rem 0.35rem; border-radius: 4px; font-family: "JetBrains Mono", Consolas, monospace; font-size: 0.92em; }}
  pre code {{ background: transparent; color: inherit; padding: 0; }}
  table {{ border-collapse: collapse; width: 100%; margin: 1rem 0; background: #ffffff; }}
  th, td {{ border: 1px solid #e5e7eb; padding: 0.55rem 0.75rem; text-align: left; }}
  th {{ background: #f3f4f6; font-weight: 600; }}
  blockquote {{ border-left: 4px solid #6366f1; margin: 1rem 0; padding: 0.25rem 1rem; color: #4b5563; background: #eef2ff; border-radius: 0 6px 6px 0; }}
</style>
</head>
<body>
{body}
</body>
</html>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_doc_gen_filters_private_decls_and_documents_traits() {
        let tmp_dir = std::env::temp_dir().join("ling_doc_gen_vis_test");
        let _ = fs::create_dir_all(&tmp_dir);
        let file = tmp_dir.join("示例模块.ling");
        let src = r#"
### 公开接口说明
接口 可展示 ｛
    函数 名称（自身）-》 文本
    函数 标题（自身）-》 文本 ｛ 返回 自身。名称（） ｝
｝
私有 接口 内部接口 ｛
    函数 隐秘（自身）-》 整数
｝
结构 卡片 ｛ 值：整数 ｝
私有 结构 内部态 ｛ 密：整数 ｝
实现 可展示 为 卡片 ｛
    函数 名称（自身）-》 文本 ｛ 返回 “卡” ｝
｝
实现 卡片 ｛
    私有 函数 内部算（自身）-》 整数 ｛ 返回 自身。值 ｝
    公开 函数 公开算（自身）-》 整数 ｛ 返回 自身。值 ＋ 1 ｝
｝
私有 常量 秘钥 ＝ 99
公开 常量 版本 ＝ 23
私有 函数 内部辅（）-》 整数 ｛ 返回 1 ｝
函数 公开口（）-》 整数 ｛ 返回 2 ｝
"#;
        fs::write(&file, src).expect("write test ling file");
        let md = generate_docs(&file, false).expect("generate docs");
        let _ = fs::remove_dir_all(&tmp_dir);

        assert!(md.contains("接口 可展示"), "应包含公开接口");
        assert!(md.contains("（含默认实现）"), "应标注默认实现");
        assert!(md.contains("结构 卡片"), "应包含公开结构");
        assert!(md.contains("函数 公开算"), "应包含公开方法");
        assert!(md.contains("常量 版本"), "应包含公开常量");
        assert!(md.contains("函数 公开口"), "应包含公开函数");

        assert!(!md.contains("内部接口"), "不应暴露私有接口");
        assert!(!md.contains("内部态"), "不应暴露私有结构");
        assert!(!md.contains("内部算"), "不应暴露私有方法");
        assert!(!md.contains("秘钥"), "不应暴露私有常量");
        assert!(!md.contains("内部辅"), "不应暴露私有函数");
    }
}
