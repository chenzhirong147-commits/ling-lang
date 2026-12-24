/// 灵语代码格式化工具：统一 4 空格缩进并将旧英文标点无损迁移为纯中文符号
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FmtStyle {
    Keep,
    Zh,
}

pub fn format_source(source: &str, style: FmtStyle) -> String {
    let mut out = Vec::new();
    let mut indent: usize = 0;
    let mut in_multiline: Option<&'static str> = None;

    for raw_line in source.lines() {
        let trimmed = raw_line.trim();

        // 多行提示词内部保持原内容，仅规范闭合行缩进
        if let Some(close_delim) = in_multiline {
            if trimmed == close_delim || trimmed.ends_with(close_delim) {
                let converted_close = match (style, close_delim) {
                    (FmtStyle::Zh, "\"\"\"") => "》》",
                    _ => close_delim,
                };
                if trimmed == close_delim {
                    out.push(format!("{}{}", "    ".repeat(indent), converted_close));
                } else {
                    let body = trimmed
                        .trim_end_matches(close_delim)
                        .replace("{{", "【【")
                        .replace("}}", "】】");
                    out.push(format!(
                        "{}{}{}",
                        "    ".repeat(indent + 1),
                        body,
                        converted_close
                    ));
                }
                in_multiline = None;
            } else {
                let body = if style == FmtStyle::Zh {
                    trimmed.replace("{{", "【【").replace("}}", "】】")
                } else {
                    trimmed.to_string()
                };
                out.push(format!("{}{}", "    ".repeat(indent + 1), body));
            }
            continue;
        }

        if trimmed.is_empty() {
            if !out.last().is_some_and(|l: &String| l.is_empty()) {
                out.push(String::new());
            }
            continue;
        }

        // 以 } / ｝ 开头的行先减缩进
        if trimmed.starts_with('}') || trimmed.starts_with('｝') {
            indent = indent.saturating_sub(1);
        }

        let styled = convert_line_style(trimmed, style);
        out.push(format!("{}{}", "    ".repeat(indent), styled));

        // 检测是否进入多行提示词块
        if trimmed.ends_with("\"\"\"") && trimmed.matches("\"\"\"").count() == 1 {
            in_multiline = Some("\"\"\"");
        } else if trimmed.ends_with("《《") && !trimmed.contains("》》") {
            in_multiline = Some("》》");
        } else if trimmed.ends_with('『') && !trimmed.contains('』') {
            in_multiline = Some("』");
        }

        // 统计代码区大括号净增量
        let opens = count_outside_strings(trimmed, &['{', '｛']);
        let closes = count_outside_strings(trimmed, &['}', '｝']);
        if trimmed.starts_with('}') || trimmed.starts_with('｝') {
            // 已提前减过 1 个，补回剩余差值
            indent = indent.saturating_add(opens).saturating_sub(closes.saturating_sub(1));
        } else {
            indent = indent.saturating_add(opens).saturating_sub(closes);
        }
    }

    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

fn convert_line_style(line: &str, style: FmtStyle) -> String {
    if style == FmtStyle::Keep {
        return line.to_string();
    }
    if line.starts_with("///") || line.starts_with("###") || line.starts_with('#') || line.starts_with("//") {
        return match style {
            FmtStyle::Zh => {
                if let Some(rest) = line.strip_prefix("///") {
                    format!("###{}", rest)
                } else if let Some(rest) = line.strip_prefix("//") {
                    format!("#{}", rest)
                } else {
                    line.to_string()
                }
            }
            FmtStyle::Keep => line.to_string(),
        };
    }

    let mut out = String::with_capacity(line.len() + 8);
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut in_str = false;

    while i < chars.len() {
        let ch = chars[i];
        // 三引号 / 《《 转换
        if !in_str && i + 2 < chars.len() && ch == '"' && chars[i + 1] == '"' && chars[i + 2] == '"'
        {
            match style {
                FmtStyle::Zh => out.push_str("《《"),
                FmtStyle::Keep => out.push_str("\"\"\""),
            }
            i += 3;
            continue;
        }
        if !in_str && i + 1 < chars.len() && ch == '《' && chars[i + 1] == '《' {
            out.push_str("《《");
            i += 2;
            continue;
        }

        if in_str {
            if ch == '"' || ch == '”' {
                in_str = false;
                out.push(match style {
                    FmtStyle::Zh => '”',
                    _ => '"',
                });
            } else if style == FmtStyle::Zh && ch == '{' && i + 1 < chars.len() && chars[i + 1] == '{' {
                out.push_str("【【");
                i += 2;
                continue;
            } else if style == FmtStyle::Zh && ch == '}' && i + 1 < chars.len() && chars[i + 1] == '}' {
                out.push_str("】】");
                i += 2;
                continue;
            } else {
                out.push(ch);
            }
            i += 1;
            continue;
        }

        if ch == '"' || ch == '“' {
            in_str = true;
            out.push(match style {
                FmtStyle::Zh => '“',
                _ => '"',
            });
            i += 1;
            continue;
        }

        // 双字符组合符号
        if i + 1 < chars.len() {
            let next = chars[i + 1];
            if (ch == '-' && (next == '>' || next == '》')) || (ch == '—' && next == '》') {
                out.push_str(match style {
                    FmtStyle::Zh => "-》",
                    _ => "->",
                });
                i += 2;
                continue;
            }
            if (ch == '.' && next == '.') || (ch == '。' && next == '。') {
                out.push_str(match style {
                    FmtStyle::Zh => "。。",
                    _ => "..",
                });
                i += 2;
                continue;
            }
            if (ch == '>' || ch == '》') && (next == '=' || next == '＝') {
                out.push_str(match style {
                    FmtStyle::Zh => "》=",
                    _ => ">=",
                });
                i += 2;
                continue;
            }
            if (ch == '<' || ch == '《') && (next == '=' || next == '＝') {
                out.push_str(match style {
                    FmtStyle::Zh => "《=",
                    _ => "<=",
                });
                i += 2;
                continue;
            }
            if (ch == '!' || ch == '！') && (next == '=' || next == '＝') {
                out.push_str(match style {
                    FmtStyle::Zh => "！=",
                    _ => "!=",
                });
                i += 2;
                continue;
            }
            if (ch == '|' && next == '|') || (ch == '、' && next == '、') {
                out.push_str(match style {
                    FmtStyle::Zh => "、、",
                    _ => "||",
                });
                i += 2;
                continue;
            }
            if (ch == '?' || ch == '？') && (next == '?' || next == '？') {
                out.push_str("？？");
                i += 2;
                continue;
            }
            if (ch == '?' || ch == '？') && (next == '.' || next == '。') {
                out.push_str("？。");
                i += 2;
                continue;
            }
        }

        // 保留小数点（如 0.2），其他 `.` 转为 `。`
        let is_float_dot = ch == '.'
            && i > 0
            && chars[i - 1].is_ascii_digit()
            && i + 1 < chars.len()
            && chars[i + 1].is_ascii_digit();

        let mapped = match style {
            FmtStyle::Zh => match ch {
                '{' => '｛',
                '}' => '｝',
                '(' => '（',
                ')' => '）',
                '[' => '【',
                ']' => '】',
                ':' => '：',
                ',' => '，',
                ';' => '；',
                '?' => '？',
                '!' => '！',
                '|' => '、',
                '.' if !is_float_dot => '。',
                '<' => '《',
                '>' => '》',
                other => other,
            },
            FmtStyle::Keep => ch,
        };
        out.push(mapped);
        i += 1;
    }
    out
}

fn count_outside_strings(line: &str, targets: &[char]) -> usize {
    let mut in_str = false;
    let mut count = 0;
    for ch in line.chars() {
        if ch == '"' || ch == '“' || ch == '”' {
            in_str = !in_str;
            continue;
        }
        if !in_str && targets.contains(&ch) {
            count += 1;
        }
    }
    count
}
