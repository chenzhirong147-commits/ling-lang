use serde::{Deserialize, Serialize};
use std::fmt;

/// 源码中的字节跨度 [start, end)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub fn merge(self, other: Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

/// 诊断级别
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
}

/// 编译器诊断信息（中文友好）
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub level: Level,
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub hint: Option<String>,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            level: Level::Error,
            code,
            message: message.into(),
            span,
            hint: None,
        }
    }

    pub fn warning(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            level: Level::Warning,
            code,
            message: message.into(),
            span,
            hint: None,
        }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// 渲染为带行号和波浪线的中文诊断片段
    pub fn render(&self, file_name: &str, source: &str) -> String {
        let (line_no, col_no, line_text, byte_col) = locate_line(source, self.span.start);
        let level_tag = match self.level {
            Level::Error => "错误",
            Level::Warning => "警告",
        };
        let mut out = String::new();
        out.push_str(&format!(
            "{}[{}]: {}\n",
            level_tag, self.code, self.message
        ));
        out.push_str(&format!("  --> {}:{}:{}\n", file_name, line_no, col_no));
        let line_num_str = line_no.to_string();
        let pad = " ".repeat(line_num_str.len());
        out.push_str(&format!("{} |\n", pad));
        out.push_str(&format!("{} | {}\n", line_num_str, line_text));

        // 计算视觉对齐宽度（中文字符占 2 列）
        let prefix = &line_text[..byte_col.min(line_text.len())];
        let visual_offset = display_width(prefix);
        let span_len_bytes = self.span.end.saturating_sub(self.span.start);
        let rest = &line_text[byte_col.min(line_text.len())..];
        let highlight_slice = if span_len_bytes == 0 {
            ""
        } else {
            let mut take = 0;
            for ch in rest.chars() {
                if take + ch.len_utf8() > span_len_bytes {
                    break;
                }
                take += ch.len_utf8();
            }
            &rest[..take]
        };
        let caret_width = display_width(highlight_slice).max(1);
        out.push_str(&format!(
            "{} | {}{}\n",
            pad,
            " ".repeat(visual_offset),
            "^".repeat(caret_width)
        ));
        if let Some(hint) = &self.hint {
            out.push_str(&format!("{} = 提示: {}\n", pad, hint));
        }
        out
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

/// 根据字节偏移定位 1-based 行号、字符列号、整行文本与行内字节偏移
pub fn locate_line(source: &str, offset: usize) -> (usize, usize, &str, usize) {
    let clamped = offset.min(source.len());
    let mut line_start = 0;
    let mut line_no = 1;
    for (idx, ch) in source.char_indices() {
        if idx >= clamped {
            break;
        }
        if ch == '\n' {
            line_no += 1;
            line_start = idx + 1;
        }
    }
    let line_end = source[line_start..]
        .find('\n')
        .map(|rel| line_start + rel)
        .unwrap_or(source.len());
    let line_text = source[line_start..line_end].trim_end_matches('\r');
    let mut byte_col = clamped.saturating_sub(line_start).min(line_text.len());
    while byte_col > 0 && !line_text.is_char_boundary(byte_col) {
        byte_col -= 1;
    }
    let col_no = line_text[..byte_col].chars().count() + 1;
    (line_no, col_no, line_text, byte_col)
}

fn display_width(s: &str) -> usize {
    s.chars()
        .map(|c| {
            if c.is_ascii() {
                1
            } else {
                2
            }
        })
        .sum()
}
