use ling_span::{Diagnostic, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // 顶层与流程关键字（共 39 个精简保留字）
    KwImport,     // 引入
    KwModel,      // 模型
    KwPolicy,     // 策略
    KwStruct,     // 结构
    KwType,       // 类型（类型别名/命名枚举）
    KwConst,      // 常量
    KwTool,       // 工具
    KwTask,       // 任务
    KwFlow,       // 流程 / 函数
    KwTest,       // 测试
    KwIf,         // 若
    KwElse,       // 否则
    KwSemanticIf, // 若语义
    KwParallel,   // 并行
    KwFor,        // 遍历
    KwIn,         // 在
    KwLoop,       // 循环
    KwBreak,      // 跳出
    KwContinue,   // 继续
    KwCall,       // 调用
    KwReturn,     // 返回
    KwTry,        // 尝试
    KwCatch,      // 捕获
    KwThrow,      // 抛出
    KwMatch,      // 匹配
    KwAssert,     // 断言
    KwAssertSem,  // 断言语义
    KwFrom,       // 来自
    KwEnv,        // 环境
    KwTrue,       // 真
    KwFalse,      // 假
    KwNull,       // 无

    // 内置类型关键字
    TyText,  // 文本
    TyInt,   // 整数
    TyFloat, // 小数
    TyBool,  // 布尔
    TyImage, // 图片
    TyFile,  // 文件

    // 标识符与字面量
    Ident(String),
    Int(i64),
    Float(f64),
    String(String),
    DocComment(String),

    // 标点与运算符（原生双支持中英文符号）
    LBrace,   // { / ｛
    RBrace,   // } / ｝
    LParen,   // ( / （
    RParen,   // ) / ）
    LBracket, // [ / 【
    RBracket, // ] / 】
    Colon,    // : / ：
    Comma,    // , / ，
    Semi,     // ; / ；
    Dot,      // . / 。
    DotDot,   // .. / 。。 / ……
    DotDotEq, // ..= / 。。＝ / ……＝
    Arrow,            // -> / -》 / —》 / →
    Question,         // ? / ？
    QuestionQuestion, // ?? / ？？
    QuestionDot,      // ?. / ？。
    Pipe,             // | / 、
    FullPipe,         // ｜（按位或）
    Amp,              // & / ＆（按位与）
    Caret,            // ^ / ＾（按位异或）
    Tilde,            // ~ / ～（按位取反）
    Plus,             // + / ＋
    PlusEq,           // += / ＋=
    Minus,            // - / －
    MinusEq,          // -= / －=
    Star,             // * / ×
    StarStar,         // ** / ××（幂运算）
    StarEq,           // *= / ×=
    Slash,            // / / ÷
    SlashEq,          // /= / ÷=
    Percent,          // % / ％
    PercentEq,        // %= / ％=
    Eq,               // = / ＝
    EqEq,     // == / ＝＝
    Bang,     // ! / ！
    BangEq,   // != / ！= / ！＝ / ≠
    Lt,       // < / 《
    LtEq,     // <= / 《= / 《＝ / ≤
    Gt,       // > / 》
    GtEq,     // >= / 》= / 》＝ / ≥
    AndAnd,   // &&
    OrOr,     // || / 、、

    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn tokenize(source: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let mut lexer = Lexer::new(source);
    lexer.lex_all()
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            diagnostics: Vec::new(),
        }
    }

    fn peek_char(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek_second_char(&self) -> Option<char> {
        let mut it = self.src[self.pos..].chars();
        it.next()?;
        it.next()
    }

    fn advance_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn starts_with(&self, s: &str) -> bool {
        self.src[self.pos..].starts_with(s)
    }

    fn lex_all(&mut self) -> Result<Vec<Token>, Vec<Diagnostic>> {
        let mut tokens = Vec::new();
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace() || ch == '\u{3000}' {
                self.advance_char();
                continue;
            }

            // ### / ＃＃＃ 文档注释（纯中文模式禁止 ///）
            if self.starts_with("###") || self.starts_with("＃＃＃") {
                let start = self.pos;
                let prefix_len = if self.starts_with("###") { 3 } else { "＃＃＃".len() };
                self.pos += prefix_len;
                let content_start = self.pos;
                while let Some(c) = self.peek_char() {
                    if c == '\n' {
                        break;
                    }
                    self.advance_char();
                }
                let text = self.src[content_start..self.pos].trim().to_string();
                tokens.push(Token {
                    kind: TokenKind::DocComment(text),
                    span: Span::new(start, self.pos),
                });
                continue;
            }

            if self.starts_with("///") || self.starts_with("//") {
                let start = self.pos;
                while let Some(c) = self.peek_char() {
                    if c == '\n' {
                        break;
                    }
                    self.advance_char();
                }
                self.diagnostics.push(Diagnostic::error(
                    "E0010",
                    "纯中文模式不支持英文注释 '//' 或 '///'，请改用 '#'（行注释）或 '###'（文档注释）",
                    Span::new(start, self.pos),
                ));
                continue;
            }

            // # / ＃ 单行注释
            if ch == '#' || ch == '＃' {
                while let Some(c) = self.peek_char() {
                    if c == '\n' {
                        break;
                    }
                    self.advance_char();
                }
                continue;
            }

            // 禁用英文三引号 """
            if self.starts_with("\"\"\"") {
                let start = self.pos;
                self.pos += 3;
                self.diagnostics.push(Diagnostic::error(
                    "E0010",
                    "纯中文模式不支持英文三引号 \"\"\"，多行提示词请改用 《《...》》 或 『...』",
                    Span::new(start, self.pos),
                ));
                continue;
            }

            // 多行提示词块：《《...》》 或 『...』
            if self.starts_with("《《") {
                if let Some(tok) = self.lex_delimited_multiline("《《", "》》") {
                    tokens.push(tok);
                }
                continue;
            }
            if self.starts_with("『") {
                if let Some(tok) = self.lex_delimited_multiline("『", "』") {
                    tokens.push(tok);
                }
                continue;
            }

            // 单行字符串（仅允许中文双引号 “...”）
            if ch == '“' {
                if let Some(tok) = self.lex_string(ch) {
                    tokens.push(tok);
                }
                continue;
            }
            if ch == '"' {
                let start = self.pos;
                self.advance_char();
                self.diagnostics.push(Diagnostic::error(
                    "E0010",
                    "纯中文模式不支持英文双引号 '\"'，请改用中文引号 “...”",
                    Span::new(start, self.pos),
                ));
                continue;
            }

            // 数字字面量（支持 30秒、3次）
            if ch.is_ascii_digit() {
                tokens.push(self.lex_number());
                continue;
            }

            // 标识符与 39 个精简关键字
            if is_ident_start(ch) {
                tokens.push(self.lex_ident_or_keyword());
                continue;
            }

            // 标点与运算符（彻底纯中文模式：强制中文标点，禁用英文标点符号）
            let start = self.pos;
            let tok = match ch {
                '｛' => {
                    self.advance_char();
                    Some(TokenKind::LBrace)
                }
                '｝' => {
                    self.advance_char();
                    Some(TokenKind::RBrace)
                }
                '（' => {
                    self.advance_char();
                    Some(TokenKind::LParen)
                }
                '）' => {
                    self.advance_char();
                    Some(TokenKind::RParen)
                }
                '【' => {
                    self.advance_char();
                    Some(TokenKind::LBracket)
                }
                '】' => {
                    self.advance_char();
                    Some(TokenKind::RBracket)
                }
                '：' => {
                    self.advance_char();
                    Some(TokenKind::Colon)
                }
                '，' => {
                    self.advance_char();
                    Some(TokenKind::Comma)
                }
                '；' => {
                    self.advance_char();
                    Some(TokenKind::Semi)
                }
                '？' => {
                    self.advance_char();
                    if self.peek_char() == Some('？') {
                        self.advance_char();
                        Some(TokenKind::QuestionQuestion)
                    } else if self.peek_char() == Some('。') {
                        self.advance_char();
                        Some(TokenKind::QuestionDot)
                    } else {
                        Some(TokenKind::Question)
                    }
                }
                '→' => {
                    self.advance_char();
                    Some(TokenKind::Arrow)
                }
                '、' => {
                    self.advance_char();
                    if self.peek_char() == Some('、') {
                        self.advance_char();
                        Some(TokenKind::OrOr)
                    } else {
                        Some(TokenKind::Pipe)
                    }
                }
                '…' => {
                    self.advance_char();
                    if self.peek_char() == Some('…') {
                        self.advance_char();
                    }
                    if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::DotDotEq)
                    } else {
                        Some(TokenKind::DotDot)
                    }
                }
                '。' => {
                    self.advance_char();
                    if self.peek_char() == Some('。') {
                        self.advance_char();
                        if matches!(self.peek_char(), Some('=') | Some('＝')) {
                            self.advance_char();
                            Some(TokenKind::DotDotEq)
                        } else {
                            Some(TokenKind::DotDot)
                        }
                    } else {
                        Some(TokenKind::Dot)
                    }
                }
                '-' | '－' | '—' => {
                    self.advance_char();
                    if self.peek_char() == Some('》') {
                        self.advance_char();
                        Some(TokenKind::Arrow)
                    } else if self.peek_char() == Some('>') {
                        self.advance_char();
                        self.diagnostics.push(Diagnostic::error(
                            "E0010",
                            "纯中文模式不支持英文箭头 '->'，请改用 '—》'、'-》' 或 '→'",
                            Span::new(start, self.pos),
                        ));
                        None
                    } else if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::MinusEq)
                    } else {
                        Some(TokenKind::Minus)
                    }
                }
                '+' | '＋' => {
                    self.advance_char();
                    if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::PlusEq)
                    } else {
                        Some(TokenKind::Plus)
                    }
                }
                '*' | '×' => {
                    self.advance_char();
                    if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::StarEq)
                    } else if matches!(self.peek_char(), Some('*') | Some('×')) {
                        self.advance_char();
                        Some(TokenKind::StarStar)
                    } else {
                        Some(TokenKind::Star)
                    }
                }
                '/' | '÷' => {
                    self.advance_char();
                    if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::SlashEq)
                    } else {
                        Some(TokenKind::Slash)
                    }
                }
                '%' | '％' => {
                    self.advance_char();
                    if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::PercentEq)
                    } else {
                        Some(TokenKind::Percent)
                    }
                }
                '=' | '＝' => {
                    self.advance_char();
                    if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::EqEq)
                    } else {
                        Some(TokenKind::Eq)
                    }
                }
                '！' => {
                    self.advance_char();
                    if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::BangEq)
                    } else {
                        Some(TokenKind::Bang)
                    }
                }
                '≠' => {
                    self.advance_char();
                    Some(TokenKind::BangEq)
                }
                '≤' => {
                    self.advance_char();
                    Some(TokenKind::LtEq)
                }
                '≥' => {
                    self.advance_char();
                    Some(TokenKind::GtEq)
                }
                '《' => {
                    self.advance_char();
                    if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::LtEq)
                    } else {
                        Some(TokenKind::Lt)
                    }
                }
                '》' => {
                    self.advance_char();
                    if matches!(self.peek_char(), Some('=') | Some('＝')) {
                        self.advance_char();
                        Some(TokenKind::GtEq)
                    } else {
                        Some(TokenKind::Gt)
                    }
                }
                '&' | '＆' => {
                    self.advance_char();
                    if matches!(self.peek_char(), Some('&') | Some('＆')) {
                        self.advance_char();
                        Some(TokenKind::AndAnd)
                    } else {
                        Some(TokenKind::Amp)
                    }
                }
                '｜' => {
                    self.advance_char();
                    Some(TokenKind::FullPipe)
                }
                '^' | '＾' => {
                    self.advance_char();
                    Some(TokenKind::Caret)
                }
                '~' | '～' => {
                    self.advance_char();
                    Some(TokenKind::Tilde)
                }
                '{' | '}' | '(' | ')' | '[' | ']' | ':' | ',' | ';' | '.' | '?' | '!' | '<' | '>' | '|' => {
                    self.advance_char();
                    let hint = match ch {
                        '{' | '}' => "请使用中文花括号 ｛ ｝",
                        '(' | ')' => "请使用中文括号 （ ）",
                        '[' | ']' => "请使用中文方括号 【 】",
                        ':' => "请使用中文冒号 ：",
                        ',' => "请使用中文逗号 ，",
                        ';' => "请使用中文分号 ；",
                        '.' => "字段访问请使用中文句号 。，区间请使用 。。 或 ……",
                        '?' => "请使用中文问号 ？ / ？？ / ？。",
                        '!' => "请使用中文感叹号 ！ / ！＝ / ≠",
                        '<' | '>' => "请使用中文书名号 《 》 / 《＝ / 》＝ / ≤ / ≥",
                        '|' => "枚举分隔请使用顿号 、，逻辑或请使用 、、",
                        _ => "请使用对应的中文符号",
                    };
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0010",
                            format!("纯中文模式不支持英文标点 '{}'，{}", ch, hint),
                            Span::new(start, self.pos),
                        )
                        .with_hint("提示：可使用 `ling fmt <文件> -w` 一键把旧代码转换为纯中文符号"),
                    );
                    None
                }
                _ => {
                    self.advance_char();
                    self.diagnostics.push(Diagnostic::error(
                        "E0002",
                        format!("无法识别的字符 '{}'", ch),
                        Span::new(start, self.pos),
                    ));
                    None
                }
            };
            if let Some(kind) = tok {
                tokens.push(Token {
                    kind,
                    span: Span::new(start, self.pos),
                });
            }
        }

        tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(self.pos, self.pos),
        });

        if self.diagnostics.is_empty() {
            Ok(tokens)
        } else {
            Err(std::mem::take(&mut self.diagnostics))
        }
    }

    fn lex_delimited_multiline(&mut self, open: &str, close: &str) -> Option<Token> {
        let start = self.pos;
        self.pos += open.len();
        let content_start = self.pos;
        while self.pos < self.bytes.len() {
            if self.starts_with(close) {
                let raw = &self.src[content_start..self.pos];
                self.pos += close.len();
                let cleaned = dedent_multiline(raw);
                return Some(Token {
                    kind: TokenKind::String(cleaned),
                    span: Span::new(start, self.pos),
                });
            }
            self.advance_char();
        }
        self.diagnostics.push(Diagnostic::error(
            "E0003",
            format!("多行提示词未闭合，缺少结尾的 {}", close),
            Span::new(start, self.pos),
        ));
        None
    }

    fn lex_string(&mut self, open: char) -> Option<Token> {
        let start = self.pos;
        self.advance_char();
        let close = if open == '“' { '”' } else { '"' };
        let mut buf = String::new();
        while let Some(ch) = self.advance_char() {
            if ch == close {
                return Some(Token {
                    kind: TokenKind::String(buf),
                    span: Span::new(start, self.pos),
                });
            }
            if ch == '\\' {
                if let Some(esc) = self.advance_char() {
                    match esc {
                        'n' => buf.push('\n'),
                        'r' => buf.push('\r'),
                        't' => buf.push('\t'),
                        '0' => buf.push('\0'),
                        '\\' => buf.push('\\'),
                        '"' => buf.push('"'),
                        '”' => buf.push('”'),
                        'x' => {
                            let mut hex = String::new();
                            for _ in 0..2 {
                                if let Some(h) = self.peek_char() {
                                    if h.is_ascii_hexdigit() {
                                        hex.push(h);
                                        self.advance_char();
                                    } else {
                                        break;
                                    }
                                }
                            }
                            if hex.len() == 2 {
                                if let Ok(b) = u8::from_str_radix(&hex, 16) {
                                    buf.push(b as char);
                                }
                            } else {
                                self.diagnostics.push(Diagnostic::error(
                                    "E0006",
                                    format!(
                                        "十六进制转义 '\\x{}' 无效，需要恰好 2 位十六进制数字",
                                        hex
                                    ),
                                    Span::new(start, self.pos),
                                ));
                            }
                        }
                        'u' => {
                            if matches!(self.peek_char(), Some('{') | Some('｛')) {
                                self.advance_char();
                                let mut hex = String::new();
                                let mut closed = false;
                                let mut has_invalid = false;
                                while let Some(h) = self.peek_char() {
                                    if matches!(h, '}' | '｝') {
                                        self.advance_char();
                                        closed = true;
                                        break;
                                    }
                                    if h == '\n' || h == close {
                                        break;
                                    }
                                    if h.is_ascii_hexdigit() {
                                        hex.push(h);
                                    } else {
                                        has_invalid = true;
                                    }
                                    self.advance_char();
                                }
                                if !closed || has_invalid || hex.is_empty() || hex.len() > 6 {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E0006",
                                        format!(
                                            "Unicode 转义 '\\u{{{}}}' 格式无效（需 1~6 位合法十六进制码点并闭合）",
                                            hex
                                        ),
                                        Span::new(start, self.pos),
                                    ));
                                } else {
                                    match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                                    {
                                        Some(uc) => buf.push(uc),
                                        None => {
                                            self.diagnostics.push(Diagnostic::error(
                                                "E0006",
                                                format!(
                                                    "Unicode 码点 '\\u{{{}}}' 超出合法标量值范围或为代理项",
                                                    hex
                                                ),
                                                Span::new(start, self.pos),
                                            ));
                                        }
                                    }
                                }
                            } else {
                                self.diagnostics.push(Diagnostic::error(
                                    "E0006",
                                    "Unicode 转义缺少花括号，正确写法为 '\\u{HHHH}'",
                                    Span::new(start, self.pos),
                                ));
                            }
                        }
                        other => {
                            buf.push('\\');
                            buf.push(other);
                        }
                    }
                }
                continue;
            }
            if ch == '\n' {
                self.diagnostics.push(Diagnostic::error(
                    "E0004",
                    "单行字符串中不能直接换行，多行文本请使用 《《...》》 或 『...』",
                    Span::new(start, self.pos),
                ));
                return None;
            }
            buf.push(ch);
        }
        self.diagnostics.push(Diagnostic::error(
            "E0005",
            format!("字符串未闭合，缺少结尾的 '{}'", close),
            Span::new(start, self.pos),
        ));
        None
    }

    fn lex_number(&mut self) -> Token {
        let start = self.pos;
        if self.peek_char() == Some('0') {
            if let Some(prefix) = self.peek_second_char() {
                let radix = match prefix {
                    'x' | 'X' => Some(16),
                    'b' | 'B' => Some(2),
                    'o' | 'O' => Some(8),
                    _ => None,
                };
                if let Some(r) = radix {
                    self.advance_char();
                    self.advance_char();
                    let digits_start = self.pos;
                    let mut has_bad_digit = false;
                    while let Some(ch) = self.peek_char() {
                        if ch == '_' || ch.is_digit(r) {
                            self.advance_char();
                        } else if ch.is_ascii_alphanumeric() {
                            has_bad_digit = true;
                            self.advance_char();
                        } else {
                            break;
                        }
                    }
                    let clean: String = self.src[digits_start..self.pos]
                        .chars()
                        .filter(|&c| c != '_')
                        .collect();
                    let span = Span::new(start, self.pos);
                    let kind = if has_bad_digit || clean.is_empty() {
                        self.diagnostics.push(Diagnostic::error(
                            "E0003",
                            format!(
                                "进制整数字面量 '{}' 包含非法数字或缺少数字",
                                &self.src[start..self.pos]
                            ),
                            span,
                        ));
                        TokenKind::Int(0)
                    } else {
                        match i64::from_str_radix(&clean, r) {
                            Ok(v) => TokenKind::Int(v),
                            Err(_) => {
                                self.diagnostics.push(Diagnostic::error(
                                    "E0003",
                                    format!(
                                        "进制整数字面量 '{}' 无效或超出 64 位范围",
                                        &self.src[start..self.pos]
                                    ),
                                    span,
                                ));
                                TokenKind::Int(0)
                            }
                        }
                    };
                    return Token { kind, span };
                }
            }
        }

        let mut is_float = false;
        let mut has_dot = false;
        let mut has_exponent = false;
        let mut bad_number = false;
        while let Some(ch) = self.peek_char() {
            if ch.is_ascii_digit() || ch == '_' {
                self.advance_char();
            } else if ch == '.' && self.peek_second_char().is_some_and(|c| c.is_ascii_digit()) {
                if has_dot || has_exponent {
                    break;
                }
                has_dot = true;
                is_float = true;
                self.advance_char();
            } else if ch == 'e' || ch == 'E' {
                if has_exponent {
                    bad_number = true;
                    self.advance_char();
                    if matches!(self.peek_char(), Some('+') | Some('-')) {
                        self.advance_char();
                    }
                    continue;
                }
                let next = self.peek_second_char();
                let valid_exp_start = next.is_some_and(|c| c.is_ascii_digit() || c == '_');
                let signed_exp = next.is_some_and(|c| c == '+' || c == '-');
                if valid_exp_start || signed_exp {
                    has_exponent = true;
                    is_float = true;
                    self.advance_char();
                    if matches!(self.peek_char(), Some('+') | Some('-')) {
                        self.advance_char();
                    }
                    let exp_start = self.pos;
                    let mut exp_digits = 0usize;
                    while let Some(ec) = self.peek_char() {
                        if ec.is_ascii_digit() {
                            exp_digits += 1;
                            self.advance_char();
                        } else if ec == '_' {
                            self.advance_char();
                        } else {
                            break;
                        }
                    }
                    if exp_digits == 0 || self.pos == exp_start {
                        bad_number = true;
                    }
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        let text = &self.src[start..self.pos];
        let clean: String = text.chars().filter(|&c| c != '_').collect();
        if !is_float && (self.peek_char() == Some('秒') || self.peek_char() == Some('次')) {
            self.advance_char();
        }
        let span = Span::new(start, self.pos);
        let kind = if bad_number {
            self.diagnostics.push(Diagnostic::error(
                "E0003",
                format!("科学计数法数字字面量 '{}' 格式无效", text),
                span,
            ));
            TokenKind::Float(0.0)
        } else if is_float {
            match clean.parse::<f64>() {
                Ok(v) if v.is_finite() => TokenKind::Float(v),
                _ => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0003",
                        format!("小数字面量 '{}' 超出 64 位浮点数范围", text),
                        span,
                    ));
                    TokenKind::Float(0.0)
                }
            }
        } else {
            match clean.parse::<i64>() {
                Ok(v) => TokenKind::Int(v),
                Err(_) => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0003",
                        format!("整数字面量 '{}' 超出 64 位有符号整数范围", text),
                        span,
                    ));
                    TokenKind::Int(0)
                }
            }
        };
        Token { kind, span }
    }

    fn lex_ident_or_keyword(&mut self) -> Token {
        let start = self.pos;
        while let Some(ch) = self.peek_char() {
            if is_ident_continue(ch) {
                self.advance_char();
            } else {
                break;
            }
        }
        let text = &self.src[start..self.pos];
        let kind = match text {
            // 顶层声明（11）
            "引入" => TokenKind::KwImport,
            "模型" => TokenKind::KwModel,
            "策略" => TokenKind::KwPolicy,
            "结构" => TokenKind::KwStruct,
            "类型" => TokenKind::KwType,
            "常量" => TokenKind::KwConst,
            "工具" => TokenKind::KwTool,
            "任务" => TokenKind::KwTask,
            "流程" | "函数" => TokenKind::KwFlow,
            "测试" => TokenKind::KwTest,
            // 控制流与测试（17）
            "若" => TokenKind::KwIf,
            "否则" => TokenKind::KwElse,
            "若语义" => TokenKind::KwSemanticIf,
            "并行" => TokenKind::KwParallel,
            "遍历" => TokenKind::KwFor,
            "在" => TokenKind::KwIn,
            "循环" => TokenKind::KwLoop,
            "跳出" => TokenKind::KwBreak,
            "继续" => TokenKind::KwContinue,
            "调用" => TokenKind::KwCall,
            "返回" => TokenKind::KwReturn,
            "尝试" => TokenKind::KwTry,
            "捕获" => TokenKind::KwCatch,
            "抛出" => TokenKind::KwThrow,
            "匹配" => TokenKind::KwMatch,
            "断言" => TokenKind::KwAssert,
            "断言语义" => TokenKind::KwAssertSem,
            // 常量与来源（5）
            "来自" => TokenKind::KwFrom,
            "环境" => TokenKind::KwEnv,
            "真" => TokenKind::KwTrue,
            "假" => TokenKind::KwFalse,
            "无" => TokenKind::KwNull,
            // 内置类型（6）
            "文本" => TokenKind::TyText,
            "整数" => TokenKind::TyInt,
            "小数" => TokenKind::TyFloat,
            "布尔" => TokenKind::TyBool,
            "图片" => TokenKind::TyImage,
            "文件" => TokenKind::TyFile,
            _ => TokenKind::Ident(text.to_string()),
        };
        Token {
            kind,
            span: Span::new(start, self.pos),
        }
    }
}

fn is_ident_start(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphabetic() || is_cjk(ch)
}

fn is_ident_continue(ch: char) -> bool {
    is_ident_start(ch) || ch.is_ascii_digit()
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF
    )
}

fn dedent_multiline(raw: &str) -> String {
    let trimmed = raw
        .strip_prefix("\r\n")
        .or_else(|| raw.strip_prefix('\n'))
        .unwrap_or(raw);
    let lines: Vec<&str> = trimmed.lines().collect();
    let min_indent = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.chars().take_while(|c| *c == ' ' || *c == '\t').count())
        .min()
        .unwrap_or(0);
    lines
        .into_iter()
        .map(|l| {
            if l.trim().is_empty() {
                ""
            } else {
                let mut idx = 0;
                for (count, (byte_i, _)) in l.char_indices().enumerate() {
                    if count == min_indent {
                        idx = byte_i;
                        break;
                    }
                    idx = l.len();
                }
                if min_indent == 0 {
                    l
                } else {
                    &l[idx..]
                }
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_native_chinese_symbols_with_concise_keywords() {
        let src = r#"
        结构 工单分析 ｛
            ### 分类说明
            分类：“退款”、“物流异常”
            情绪分：1。。5
        ｝

        函数 哈哈哈（值：整数）-》 整数 ｛
            开始 = 值 * 2 + 1
            若 开始 》= 5 && ！假 ｛
                返回 开始
            ｝
            返回 0
        ｝
        "#;
        let tokens = tokenize(src).expect("native Chinese symbols should lex cleanly");
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Pipe));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::DotDot));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::GtEq));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Arrow));
        // 确认 `开始` 已归还给普通变量名，不再占用关键字！
        assert!(tokens
            .iter()
            .any(|t| matches!(&t.kind, TokenKind::Ident(s) if s == "开始")));

        // 确认纯中文模式拒绝英文标点符号并返回 E0010
        let errs = tokenize("函数 测(x: 整数) -> 整数 { 返回 x }").unwrap_err();
        assert!(errs.iter().any(|e| e.code == "E0010"));
    }
}
