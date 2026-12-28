/// 灵语代码格式化工具：统一 4 空格缩进并将旧英文标点无损迁移为纯中文符号
/// 严格保护双引号字符串（含转义引号）、单行/多行《《...》》/『...』内容以及行尾注释不被误改
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FmtStyle {
    Keep,
    Zh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StrMode {
    None,
    QuotedAscii, // "..."
    QuotedZh,    // “...”
    AnglePair,   // 《《...》》
    Corner,      // 『...』
    Triple,      // """..."""
}

pub fn format_source(source: &str, style: FmtStyle) -> String {
    let mut out = Vec::new();
    let mut indent: usize = 0;
    let mut in_multiline: Option<&'static str> = None;

    for raw_line in source.lines() {
        let trimmed = raw_line.trim();

        // 多行提示词内部保持原内容，仅规范闭合行缩进与占位符
        if let Some(close_delim) = in_multiline {
            if trimmed == close_delim || trimmed.ends_with(close_delim) {
                let converted_close = match (style, close_delim) {
                    (FmtStyle::Zh, "\"\"\"") => "》》",
                    _ => close_delim,
                };
                if trimmed == close_delim {
                    out.push(format!("{}{}", "    ".repeat(indent), converted_close));
                } else {
                    let raw_body = trimmed.trim_end_matches(close_delim);
                    let body = if style == FmtStyle::Zh {
                        raw_body.replace("{{", "【【").replace("}}", "】】")
                    } else {
                        raw_body.to_string()
                    };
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

        let (styled, unclosed_multiline) = convert_line_style(trimmed, style);
        out.push(format!("{}{}", "    ".repeat(indent), styled));

        if let Some(close_delim) = unclosed_multiline {
            in_multiline = Some(close_delim);
            continue;
        }

        // 统计代码区大括号净增量（严格忽略字符串与行尾注释）
        let opens = count_outside_strings(trimmed, &['{', '｛']);
        let closes = count_outside_strings(trimmed, &['}', '｝']);
        if trimmed.starts_with('}') || trimmed.starts_with('｝') {
            indent = indent
                .saturating_add(opens)
                .saturating_sub(closes.saturating_sub(1));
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

fn convert_line_style(line: &str, style: FmtStyle) -> (String, Option<&'static str>) {
    if style == FmtStyle::Keep {
        let unclosed = detect_unclosed_multiline(line);
        return (line.to_string(), unclosed);
    }
    if line.starts_with("///")
        || line.starts_with("###")
        || line.starts_with('#')
        || line.starts_with('＃')
        || line.starts_with("//")
    {
        let converted = if let Some(rest) = line.strip_prefix("///") {
            format!("###{}", rest)
        } else if let Some(rest) = line.strip_prefix("//") {
            format!("#{}", rest)
        } else {
            line.to_string()
        };
        return (converted, None);
    }

    let mut out = String::with_capacity(line.len() + 8);
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut mode = StrMode::None;

    while i < chars.len() {
        let ch = chars[i];

        match mode {
            StrMode::QuotedAscii | StrMode::QuotedZh => {
                // 处理转义字符（例如 \"、\”、\\、\n），避免提前退出字符串
                if ch == '\\' && i + 1 < chars.len() {
                    out.push(ch);
                    out.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                let is_close = (mode == StrMode::QuotedAscii && ch == '"')
                    || (mode == StrMode::QuotedZh && ch == '”');
                if is_close {
                    mode = StrMode::None;
                    out.push('”');
                } else if ch == '{' && i + 1 < chars.len() && chars[i + 1] == '{' {
                    out.push_str("【【");
                    i += 2;
                    continue;
                } else if ch == '}' && i + 1 < chars.len() && chars[i + 1] == '}' {
                    out.push_str("】】");
                    i += 2;
                    continue;
                } else {
                    out.push(ch);
                }
                i += 1;
                continue;
            }
            StrMode::AnglePair => {
                if ch == '》' && i + 1 < chars.len() && chars[i + 1] == '》' {
                    mode = StrMode::None;
                    out.push_str("》》");
                    i += 2;
                    continue;
                }
                if ch == '{' && i + 1 < chars.len() && chars[i + 1] == '{' {
                    out.push_str("【【");
                    i += 2;
                    continue;
                }
                if ch == '}' && i + 1 < chars.len() && chars[i + 1] == '}' {
                    out.push_str("】】");
                    i += 2;
                    continue;
                }
                out.push(ch);
                i += 1;
                continue;
            }
            StrMode::Corner => {
                if ch == '』' {
                    mode = StrMode::None;
                    out.push('』');
                } else if ch == '{' && i + 1 < chars.len() && chars[i + 1] == '{' {
                    out.push_str("【【");
                    i += 2;
                    continue;
                } else if ch == '}' && i + 1 < chars.len() && chars[i + 1] == '}' {
                    out.push_str("】】");
                    i += 2;
                    continue;
                } else {
                    out.push(ch);
                }
                i += 1;
                continue;
            }
            StrMode::Triple => {
                if i + 2 < chars.len() && ch == '"' && chars[i + 1] == '"' && chars[i + 2] == '"' {
                    mode = StrMode::None;
                    out.push_str("》》");
                    i += 3;
                    continue;
                }
                if ch == '{' && i + 1 < chars.len() && chars[i + 1] == '{' {
                    out.push_str("【【");
                    i += 2;
                    continue;
                }
                if ch == '}' && i + 1 < chars.len() && chars[i + 1] == '}' {
                    out.push_str("】】");
                    i += 2;
                    continue;
                }
                out.push(ch);
                i += 1;
                continue;
            }
            StrMode::None => {}
        }

        // 行尾注释：字符串外的 # / ＃ / // 原样保留后续全部内容
        if ch == '#' || ch == '＃' {
            let rest: String = chars[i..].iter().collect();
            out.push_str(&rest);
            break;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            if i + 2 < chars.len() && chars[i + 2] == '/' {
                out.push_str("###");
                let rest: String = chars[i + 3..].iter().collect();
                out.push_str(&rest);
            } else {
                out.push('#');
                let rest: String = chars[i + 2..].iter().collect();
                out.push_str(&rest);
            }
            break;
        }

        // 多行 / 定界字符串起始（完整保护单行内如 《《https://...》》 的内容）
        if i + 2 < chars.len() && ch == '"' && chars[i + 1] == '"' && chars[i + 2] == '"' {
            out.push_str("《《");
            mode = StrMode::Triple;
            i += 3;
            continue;
        }
        if i + 1 < chars.len() && ch == '《' && chars[i + 1] == '《' {
            out.push_str("《《");
            mode = StrMode::AnglePair;
            i += 2;
            continue;
        }
        if ch == '『' {
            out.push('『');
            mode = StrMode::Corner;
            i += 1;
            continue;
        }
        if ch == '"' {
            mode = StrMode::QuotedAscii;
            out.push('“');
            i += 1;
            continue;
        }
        if ch == '“' {
            mode = StrMode::QuotedZh;
            out.push('“');
            i += 1;
            continue;
        }

        // 三字符组合符号（闭区间 ..= / 。。＝ / ……＝）
        if i + 2 < chars.len() {
            let next = chars[i + 1];
            let next2 = chars[i + 2];
            if ((ch == '.' && next == '.') || (ch == '。' && next == '。') || (ch == '…' && next == '…'))
                && (next2 == '=' || next2 == '＝')
            {
                out.push_str("。。＝");
                i += 3;
                continue;
            }
        }

        // 双字符组合符号
        if i + 1 < chars.len() {
            let next = chars[i + 1];
            if (ch == '-' && (next == '>' || next == '》')) || (ch == '—' && next == '》') {
                out.push_str("-》");
                i += 2;
                continue;
            }
            if (ch == '*' && next == '*') || (ch == '×' && next == '×') {
                out.push_str("××");
                i += 2;
                continue;
            }
            if ch == '&' && next == '&' {
                out.push_str("&&");
                i += 2;
                continue;
            }
            if ch == '＆' && next == '＆' {
                out.push_str("＆＆");
                i += 2;
                continue;
            }
            if (ch == '.' && next == '.') || (ch == '。' && next == '。') {
                out.push_str("。。");
                i += 2;
                continue;
            }
            if (ch == '>' || ch == '》') && (next == '=' || next == '＝') {
                out.push_str("》＝");
                i += 2;
                continue;
            }
            if (ch == '<' || ch == '《') && (next == '=' || next == '＝') {
                out.push_str("《＝");
                i += 2;
                continue;
            }
            if (ch == '!' || ch == '！') && (next == '=' || next == '＝') {
                out.push_str("！＝");
                i += 2;
                continue;
            }
            if (ch == '=' || ch == '＝') && (next == '=' || next == '＝') {
                out.push_str("＝＝");
                i += 2;
                continue;
            }
            if (ch == '|' && next == '|') || (ch == '、' && next == '、') {
                out.push_str("、、");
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

        let mapped = match ch {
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
            '&' => '＆',
            '^' => '＾',
            '~' => '～',
            other => other,
        };
        out.push(mapped);
        i += 1;
    }

    let unclosed = match mode {
        StrMode::AnglePair => Some("》》"),
        StrMode::Corner => Some("』"),
        StrMode::Triple => Some("\"\"\""),
        _ => None,
    };
    (out, unclosed)
}

fn detect_unclosed_multiline(line: &str) -> Option<&'static str> {
    let (_, unclosed) = convert_line_style(line, FmtStyle::Zh);
    unclosed
}

fn count_outside_strings(line: &str, targets: &[char]) -> usize {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut mode = StrMode::None;
    let mut count = 0;
    while i < chars.len() {
        let ch = chars[i];
        match mode {
            StrMode::QuotedAscii | StrMode::QuotedZh => {
                if ch == '\\' && i + 1 < chars.len() {
                    i += 2;
                    continue;
                }
                if (mode == StrMode::QuotedAscii && ch == '"')
                    || (mode == StrMode::QuotedZh && ch == '”')
                {
                    mode = StrMode::None;
                }
                i += 1;
                continue;
            }
            StrMode::AnglePair => {
                if ch == '》' && i + 1 < chars.len() && chars[i + 1] == '》' {
                    mode = StrMode::None;
                    i += 2;
                    continue;
                }
                i += 1;
                continue;
            }
            StrMode::Corner => {
                if ch == '』' {
                    mode = StrMode::None;
                }
                i += 1;
                continue;
            }
            StrMode::Triple => {
                if i + 2 < chars.len() && ch == '"' && chars[i + 1] == '"' && chars[i + 2] == '"' {
                    mode = StrMode::None;
                    i += 3;
                    continue;
                }
                i += 1;
                continue;
            }
            StrMode::None => {}
        }

        if ch == '#' || ch == '＃' || (ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/') {
            break;
        }
        if i + 2 < chars.len() && ch == '"' && chars[i + 1] == '"' && chars[i + 2] == '"' {
            mode = StrMode::Triple;
            i += 3;
            continue;
        }
        if i + 1 < chars.len() && ch == '《' && chars[i + 1] == '《' {
            mode = StrMode::AnglePair;
            i += 2;
            continue;
        }
        if ch == '『' {
            mode = StrMode::Corner;
            i += 1;
            continue;
        }
        if ch == '"' {
            mode = StrMode::QuotedAscii;
            i += 1;
            continue;
        }
        if ch == '“' {
            mode = StrMode::QuotedZh;
            i += 1;
            continue;
        }
        if targets.contains(&ch) {
            count += 1;
        }
        i += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fmt_preserves_multiline_url_inline_comment_and_escapes() {
        let src = "流程 主流程(x: 整数) -> 文本 {\n地址 = 《《https://example.com/a:b》》 # note: x, y\n话 = \"他说: \\\"ok:1\\\"\"\n若 x >= 1 && x != 2 {\n返回 地址\n}\n返回 话\n}\n";
        let out = format_source(src, FmtStyle::Zh);
        assert!(out.contains("《《https://example.com/a:b》》 # note: x, y"), "{}", out);
        assert!(out.contains("“他说: \\\"ok:1\\\"”"), "{}", out);
        assert!(out.contains("若 x 》＝ 1 && x ！＝ 2 ｛"), "{}", out);
    }

    #[test]
    fn test_fmt_chinese_quote_with_ascii_double_quote_and_keep_style() {
        let src = "流程 测（）-》 文本 ｛\n    话 ＝ “他说 \"hi:1\" 很好”\n    返回 话\n｝\n";
        let out = format_source(src, FmtStyle::Zh);
        assert!(out.contains("话 ＝ “他说 \"hi:1\" 很好”"), "{}", out);

        let keep_src = "任务 测(a: 文本) -> 文本 {\n提示: \"\"\"\n{{a}} ok\n\"\"\"\n}\n";
        let keep_out = format_source(keep_src, FmtStyle::Keep);
        assert!(keep_out.contains("{{a}} ok"), "{}", keep_out);
        assert!(keep_out.contains("\"\"\""), "{}", keep_out);
    }

    #[test]
    fn test_fmt_v23_range_pow_and_bitwise() {
        let src = "函数 测(a: 整数) -> 整数 {\n遍历 i 在 1..=5 {\n值 = (a ** 2) & 15 ｜ (~i ^ 1)\n}\n返回 a\n}\n";
        let out = format_source(src, FmtStyle::Zh);
        assert!(out.contains("1。。＝5"), "{}", out);
        assert!(out.contains("a ×× 2"), "{}", out);
        assert!(out.contains("＆ 15 ｜ （～i ＾ 1）"), "{}", out);
    }
}
