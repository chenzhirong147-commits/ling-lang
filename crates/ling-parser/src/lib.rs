use ling_ast::*;
use ling_lexer::{tokenize, Token, TokenKind};
use ling_span::{Diagnostic, Span};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub fn parse(source: &str) -> Result<Program, Vec<Diagnostic>> {
    let tokens = tokenize(source)?;
    let mut parser = Parser::new(tokens);
    parser.parse_program()
}

/// 递归加载并合并所有 `引入 "xxx.ling"` 的多文件程序
pub fn parse_file_with_imports(file_path: &Path) -> Result<(Program, String), Vec<Diagnostic>> {
    let source = std::fs::read_to_string(file_path).map_err(|e| {
        vec![Diagnostic::error(
            "E1099",
            format!("无法读取文件 '{}': {}", file_path.display(), e),
            Span::default(),
        )]
    })?;
    let merged = parse_str_with_imports(&source, file_path)?;
    Ok((merged, source))
}

/// 解析内存源码并按 `virtual_file_path` 所在目录递归合并所有 `引入` 模块（供 LSP 实时诊断使用）
pub fn parse_str_with_imports(
    source: &str,
    virtual_file_path: &Path,
) -> Result<Program, Vec<Diagnostic>> {
    let mut visited = HashSet::new();
    let canon = virtual_file_path
        .canonicalize()
        .unwrap_or_else(|_| virtual_file_path.to_path_buf());
    visited.insert(canon.clone());
    let mut active_stack = vec![canon];

    let prog = parse(source)?;
    resolve_imports(prog, virtual_file_path, &mut visited, &mut active_stack)
}

fn resolve_import_path(base_dir: &Path, raw_path: &str) -> PathBuf {
    let try_with_ext = |p: PathBuf| -> Option<PathBuf> {
        if p.is_file() {
            return Some(p);
        }
        if p.extension().is_none() {
            let with_ext = p.with_extension("ling");
            if with_ext.is_file() {
                return Some(with_ext);
            }
        }
        None
    };

    // 1. 优先支持标准库快捷前缀：`引入 “标准/数学库”` 或 `引入 “stdlib/数学库”`
    let std_sub = raw_path
        .strip_prefix("标准/")
        .or_else(|| raw_path.strip_prefix("stdlib/"));
    if let Some(sub) = std_sub {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Ok(env_dir) = std::env::var("LING_STDLIB_DIR") {
            if !env_dir.trim().is_empty() {
                roots.push(PathBuf::from(env_dir));
            }
        }
        roots.push(base_dir.join("stdlib"));
        if let Some(parent) = base_dir.parent() {
            roots.push(parent.join("stdlib"));
        }
        if let Ok(cwd) = std::env::current_dir() {
            roots.push(cwd.join("stdlib"));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                roots.push(exe_dir.join("stdlib"));
            }
        }
        for root in roots {
            if let Some(found) = try_with_ext(root.join(sub)) {
                return found;
            }
        }
    }

    // 2. 常规相对路径
    let direct = base_dir.join(raw_path);
    if let Some(found) = try_with_ext(direct.clone()) {
        return found;
    }

    // 3. v0.7 包管理器依赖目录（向上查找 .ling_packages/<包名>/...）
    let mut pkg_roots: Vec<PathBuf> = Vec::new();
    let mut cur_opt: Option<&Path> = Some(base_dir);
    for _ in 0..8 {
        if let Some(dir) = cur_opt {
            let cand = dir.join(".ling_packages");
            if cand.is_dir() {
                pkg_roots.push(cand);
            }
            cur_opt = dir.parent();
        } else {
            break;
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let cand = cwd.join(".ling_packages");
        if cand.is_dir() && !pkg_roots.contains(&cand) {
            pkg_roots.push(cand);
        }
    }
    for pkg_root in pkg_roots {
        if let Some((pkg_name, sub_path)) = raw_path.split_once('/') {
            let pkg_dir = pkg_root.join(pkg_name);
            for candidate in [
                pkg_dir.join(sub_path),
                pkg_dir.join("src").join(sub_path),
            ] {
                if let Some(found) = try_with_ext(candidate) {
                    return found;
                }
            }
        } else {
            let pkg_dir = pkg_root.join(raw_path);
            for candidate in [
                pkg_root.join(raw_path),
                pkg_dir.join("lib.ling"),
                pkg_dir.join("mod.ling"),
                pkg_dir.join("main.ling"),
                pkg_dir.join("入口.ling"),
                pkg_dir.join(format!("{}.ling", raw_path)),
                pkg_dir.join("src").join("lib.ling"),
                pkg_dir.join("src").join("main.ling"),
            ] {
                if let Some(found) = try_with_ext(candidate) {
                    return found;
                }
            }
        }
    }

    direct
}

fn resolve_imports(
    program: Program,
    cur_file: &Path,
    visited: &mut HashSet<PathBuf>,
    active_stack: &mut Vec<PathBuf>,
) -> Result<Program, Vec<Diagnostic>> {
    let base_dir = cur_file.parent().unwrap_or_else(|| Path::new("."));
    let mut imported_non_flows = Vec::new();
    let mut imported_flows = Vec::new();
    let mut local_decls = Vec::new();
    for decl in program.decls {
        if let TopDecl::Import(imp) = decl {
            let target = resolve_import_path(base_dir, &imp.path);
            let canon = target.canonicalize().unwrap_or_else(|_| target.clone());
            // 防止带别名或无别名的循环引入引发栈溢出
            if active_stack.contains(&canon) {
                if imp.alias.is_some() {
                    return Err(vec![Diagnostic::error(
                        "E1097",
                        format!("检测到循环命名空间引入 '{}'", imp.path),
                        imp.span,
                    )]);
                }
                continue;
            }
            // 带别名的命名空间引入允许同一文件在不同别名下独立引入，无别名则防重复
            if imp.alias.is_none() && !visited.insert(canon.clone()) {
                continue;
            }
            let sub_src = std::fs::read_to_string(&target).map_err(|e| {
                vec![Diagnostic::error(
                    "E1098",
                    format!(
                        "引入模块 '{}' 失败（路径: {}）: {}",
                        imp.path,
                        target.display(),
                        e
                    ),
                    imp.span,
                )]
            })?;
            let sub_prog = parse(&sub_src)?;
            let mut sub_visited = visited.clone();
            sub_visited.insert(canon.clone());
            active_stack.push(canon);
            let resolved_res = resolve_imports(sub_prog, &target, &mut sub_visited, active_stack);
            active_stack.pop();
            let mut resolved_sub = resolved_res?;
            if let Some(alias) = &imp.alias {
                prefix_program_namespace(&mut resolved_sub, alias);
            } else {
                visited.extend(sub_visited);
            }
            for sd in resolved_sub.decls {
                if matches!(sd, TopDecl::Flow(_) | TopDecl::Test(_)) {
                    imported_flows.push(sd);
                } else {
                    imported_non_flows.push(sd);
                }
            }
        } else {
            local_decls.push(decl);
        }
    }
    // 顺序：导入的非流程声明（类型/常量/结构/模型等） -> 本文件全部声明（确保本文件首个流程为默认入口） -> 导入的流程/测试
    let mut merged_decls = Vec::with_capacity(
        imported_non_flows.len() + local_decls.len() + imported_flows.len(),
    );
    merged_decls.extend(imported_non_flows);
    merged_decls.extend(local_decls);
    merged_decls.extend(imported_flows);
    Ok(Program {
        decls: merged_decls,
    })
}

fn prefix_program_namespace(prog: &mut Program, alias: &str) {
    let mut locals = HashSet::new();
    for d in &prog.decls {
        match d {
            TopDecl::Model(m) => {
                locals.insert(m.name.clone());
            }
            TopDecl::Policy(p) => {
                locals.insert(p.name.clone());
            }
            TopDecl::Struct(s) => {
                locals.insert(s.name.clone());
            }
            TopDecl::TypeAlias(t) => {
                locals.insert(t.name.clone());
            }
            TopDecl::Const(c) => {
                locals.insert(c.name.clone());
            }
            TopDecl::Tool(t) => {
                locals.insert(t.name.clone());
            }
            TopDecl::Task(t) => {
                locals.insert(t.name.clone());
            }
            TopDecl::Flow(f) => {
                locals.insert(f.name.clone());
            }
            TopDecl::Trait(tr) => {
                locals.insert(tr.name.clone());
            }
            TopDecl::Impl(_) | TopDecl::Import(_) | TopDecl::Test(_) => {}
        }
    }

    let qual = |name: &str| format!("{}.{}", alias, name);
    let rewrite_name = |name: &mut String| {
        if locals.contains(name.as_str()) {
            *name = qual(name);
        }
    };

    for d in &mut prog.decls {
        match d {
            TopDecl::Model(m) => m.name = qual(&m.name),
            TopDecl::Policy(p) => {
                p.name = qual(&p.name);
                for kv in &mut p.props {
                    rewrite_expr_ns(&mut kv.value, &locals, alias);
                }
            }
            TopDecl::Struct(s) => {
                s.name = qual(&s.name);
                for (_, bound) in &mut s.type_bounds {
                    if locals.contains(bound.as_str()) {
                        *bound = qual(bound);
                    }
                }
                for f in &mut s.fields {
                    rewrite_type_ns(&mut f.ty, &locals, alias);
                }
            }
            TopDecl::TypeAlias(t) => {
                t.name = qual(&t.name);
                for (_, bound) in &mut t.type_bounds {
                    if locals.contains(bound.as_str()) {
                        *bound = qual(bound);
                    }
                }
                rewrite_type_ns(&mut t.ty, &locals, alias);
            }
            TopDecl::Const(c) => {
                c.name = qual(&c.name);
                if let Some(ty) = &mut c.ty {
                    rewrite_type_ns(ty, &locals, alias);
                }
                rewrite_expr_ns(&mut c.value, &locals, alias);
            }
            TopDecl::Tool(t) => {
                t.name = qual(&t.name);
                for p in &mut t.params {
                    rewrite_type_ns(&mut p.ty, &locals, alias);
                    if let Some(def) = &mut p.default {
                        rewrite_expr_ns(def, &locals, alias);
                    }
                }
                if let Some(rt) = &mut t.ret_ty {
                    rewrite_type_ns(rt, &locals, alias);
                }
            }
            TopDecl::Task(t) => {
                t.name = qual(&t.name);
                for p in &mut t.params {
                    rewrite_type_ns(&mut p.ty, &locals, alias);
                    if let Some(def) = &mut p.default {
                        rewrite_expr_ns(def, &locals, alias);
                    }
                }
                rewrite_type_ns(&mut t.ret_ty, &locals, alias);
                for kv in &mut t.props {
                    rewrite_expr_ns(&mut kv.value, &locals, alias);
                }
            }
            TopDecl::Flow(f) => {
                f.name = qual(&f.name);
                for (_, bound) in &mut f.type_bounds {
                    if locals.contains(bound.as_str()) {
                        *bound = qual(bound);
                    }
                }
                for p in &mut f.params {
                    rewrite_type_ns(&mut p.ty, &locals, alias);
                    if let Some(def) = &mut p.default {
                        rewrite_expr_ns(def, &locals, alias);
                    }
                }
                rewrite_type_ns(&mut f.ret_ty, &locals, alias);
                rewrite_stmts_ns(&mut f.body, &locals, alias);
            }
            TopDecl::Trait(tr) => {
                tr.name = qual(&tr.name);
                for (_, bound) in &mut tr.type_bounds {
                    if locals.contains(bound.as_str()) {
                        *bound = qual(bound);
                    }
                }
                for m in &mut tr.methods {
                    for p in &mut m.params {
                        rewrite_type_ns(&mut p.ty, &locals, alias);
                        if let Some(def) = &mut p.default {
                            rewrite_expr_ns(def, &locals, alias);
                        }
                    }
                    rewrite_type_ns(&mut m.ret_ty, &locals, alias);
                    if let Some(body) = &mut m.default_body {
                        rewrite_stmts_ns(body, &locals, alias);
                    }
                }
            }
            TopDecl::Impl(im) => {
                if let Some(tn) = &mut im.trait_name {
                    if locals.contains(tn.as_str()) {
                        *tn = qual(tn);
                    }
                }
                if locals.contains(im.target.as_str()) {
                    im.target = qual(&im.target);
                }
                for (_, bound) in &mut im.type_bounds {
                    if locals.contains(bound.as_str()) {
                        *bound = qual(bound);
                    }
                }
                for m in &mut im.methods {
                    for (_, bound) in &mut m.type_bounds {
                        if locals.contains(bound.as_str()) {
                            *bound = qual(bound);
                        }
                    }
                    for p in &mut m.params {
                        rewrite_type_ns(&mut p.ty, &locals, alias);
                        if let Some(def) = &mut p.default {
                            rewrite_expr_ns(def, &locals, alias);
                        }
                    }
                    rewrite_type_ns(&mut m.ret_ty, &locals, alias);
                    rewrite_stmts_ns(&mut m.body, &locals, alias);
                }
            }
            TopDecl::Test(t) => {
                t.name = format!("[{}] {}", alias, t.name);
                rewrite_expr_ns(&mut t.input, &locals, alias);
                for a in &mut t.assertions {
                    match a {
                        AssertStmt::Expr { expr, .. } => rewrite_expr_ns(expr, &locals, alias),
                        AssertStmt::Semantic { target, .. } => {
                            rewrite_expr_ns(target, &locals, alias)
                        }
                    }
                }
            }
            TopDecl::Import(_) => {}
        }
    }
    let _ = rewrite_name;
}

fn rewrite_type_ns(ty: &mut TypeExpr, locals: &HashSet<String>, alias: &str) {
    match ty {
        TypeExpr::Named(n) => {
            if locals.contains(n.as_str()) {
                *n = format!("{}.{}", alias, n);
            }
        }
        TypeExpr::Generic { name, args } => {
            if locals.contains(name.as_str()) {
                *name = format!("{}.{}", alias, name);
            }
            for a in args {
                rewrite_type_ns(a, locals, alias);
            }
        }
        TypeExpr::EnumVariants(vars) => {
            for v in vars {
                for f in &mut v.fields {
                    rewrite_type_ns(f, locals, alias);
                }
            }
        }
        TypeExpr::List(inner) | TypeExpr::Optional(inner) => rewrite_type_ns(inner, locals, alias),
        TypeExpr::Map(k, v) => {
            rewrite_type_ns(k, locals, alias);
            rewrite_type_ns(v, locals, alias);
        }
        TypeExpr::Union(items) => {
            for it in items {
                rewrite_type_ns(it, locals, alias);
            }
        }
        TypeExpr::Func { params, ret } => {
            for p in params {
                rewrite_type_ns(p, locals, alias);
            }
            rewrite_type_ns(ret, locals, alias);
        }
        _ => {}
    }
}

fn rewrite_stmts_ns(stmts: &mut [Stmt], locals: &HashSet<String>, alias: &str) {
    for st in stmts {
        match st {
            Stmt::Const { value, .. } | Stmt::Assign { value, .. } | Stmt::Throw { value, .. } => {
                rewrite_expr_ns(value, locals, alias);
            }
            Stmt::FieldAssign { target, value, .. } => {
                rewrite_expr_ns(target, locals, alias);
                rewrite_expr_ns(value, locals, alias);
            }
            Stmt::IndexAssign {
                target,
                index,
                value,
                ..
            } => {
                rewrite_expr_ns(target, locals, alias);
                rewrite_expr_ns(index, locals, alias);
                rewrite_expr_ns(value, locals, alias);
            }
            Stmt::TryCatch {
                try_body,
                catch_body,
                ..
            } => {
                rewrite_stmts_ns(try_body, locals, alias);
                rewrite_stmts_ns(catch_body, locals, alias);
            }
            Stmt::Match { target, arms, .. } => {
                rewrite_expr_ns(target, locals, alias);
                for arm in arms {
                    if let Some(pat) = &mut arm.pattern {
                        rewrite_expr_ns(pat, locals, alias);
                    }
                    for op in &mut arm.or_patterns {
                        rewrite_expr_ns(op, locals, alias);
                    }
                    if let Some(g) = &mut arm.guard {
                        rewrite_expr_ns(g, locals, alias);
                    }
                    rewrite_stmts_ns(&mut arm.body, locals, alias);
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                rewrite_expr_ns(cond, locals, alias);
                rewrite_stmts_ns(then_body, locals, alias);
                if let Some(eb) = else_body {
                    rewrite_stmts_ns(eb, locals, alias);
                }
            }
            Stmt::SemanticIf {
                target,
                then_body,
                else_body,
                ..
            } => {
                rewrite_expr_ns(target, locals, alias);
                rewrite_stmts_ns(then_body, locals, alias);
                if let Some(eb) = else_body {
                    rewrite_stmts_ns(eb, locals, alias);
                }
            }
            Stmt::ForIn { iterable, body, .. } => {
                rewrite_expr_ns(iterable, locals, alias);
                rewrite_stmts_ns(body, locals, alias);
            }
            Stmt::While { cond, body, .. } => {
                rewrite_expr_ns(cond, locals, alias);
                rewrite_stmts_ns(body, locals, alias);
            }
            Stmt::Parallel { bindings, .. } => {
                for (_, val, _) in bindings {
                    rewrite_expr_ns(val, locals, alias);
                }
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    rewrite_expr_ns(v, locals, alias);
                }
            }
            Stmt::Expr { expr, .. } => rewrite_expr_ns(expr, locals, alias),
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

fn rewrite_expr_ns(expr: &mut Expr, locals: &HashSet<String>, alias: &str) {
    match &mut expr.kind {
        ExprKind::Ident(n) => {
            if locals.contains(n.as_str()) {
                *n = format!("{}.{}", alias, n);
            }
        }
        ExprKind::StructInit { name, fields } => {
            if locals.contains(name.as_str()) {
                *name = format!("{}.{}", alias, name);
            }
            for (_, v) in fields {
                rewrite_expr_ns(v, locals, alias);
            }
        }
        ExprKind::Call { callee, args, .. } => {
            if locals.contains(callee.as_str()) {
                *callee = format!("{}.{}", alias, callee);
            }
            for a in args {
                rewrite_expr_ns(&mut a.value, locals, alias);
            }
        }
        ExprKind::MethodCall { object, args, .. } => {
            rewrite_expr_ns(object, locals, alias);
            for a in args {
                rewrite_expr_ns(&mut a.value, locals, alias);
            }
        }
        ExprKind::Pipe {
            input,
            callee,
            extra_args,
        } => {
            rewrite_expr_ns(input, locals, alias);
            if locals.contains(callee.as_str()) {
                *callee = format!("{}.{}", alias, callee);
            }
            for a in extra_args {
                rewrite_expr_ns(&mut a.value, locals, alias);
            }
        }
        ExprKind::List(items) => {
            for it in items {
                rewrite_expr_ns(it, locals, alias);
            }
        }
        ExprKind::MapInit(pairs) => {
            for (k, v) in pairs {
                rewrite_expr_ns(k, locals, alias);
                rewrite_expr_ns(v, locals, alias);
            }
        }
        ExprKind::FieldAccess { object, .. } | ExprKind::OptionalFieldAccess { object, .. } => {
            rewrite_expr_ns(object, locals, alias);
        }
        ExprKind::TryPropagate { expr } => {
            rewrite_expr_ns(expr, locals, alias);
        }
        ExprKind::Index { target, index } => {
            rewrite_expr_ns(target, locals, alias);
            rewrite_expr_ns(index, locals, alias);
        }
        ExprKind::ParallelFor {
            iterable,
            concurrency,
            body,
            ..
        } => {
            rewrite_expr_ns(iterable, locals, alias);
            if let Some(c) = concurrency {
                rewrite_expr_ns(c, locals, alias);
            }
            rewrite_stmts_ns(body, locals, alias);
        }
        ExprKind::Lambda {
            param_types,
            ret_ty,
            body,
            ..
        } => {
            for pt in param_types.iter_mut().flatten() {
                rewrite_type_ns(pt, locals, alias);
            }
            if let Some(rt) = ret_ty {
                rewrite_type_ns(rt, locals, alias);
            }
            rewrite_stmts_ns(body, locals, alias);
        }
        ExprKind::Range { start, end, .. } => {
            rewrite_expr_ns(start, locals, alias);
            rewrite_expr_ns(end, locals, alias);
        }
        ExprKind::Unary { expr: inner, .. } => rewrite_expr_ns(inner, locals, alias),
        ExprKind::Binary { left, right, .. } => {
            rewrite_expr_ns(left, locals, alias);
            rewrite_expr_ns(right, locals, alias);
        }
        _ => {}
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            diagnostics: Vec::new(),
        }
    }

    fn current(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> Token {
        let tok = self.current().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn check(&self, kind: &TokenKind) -> bool {
        &self.current().kind == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, expected_desc: &str) -> Result<Token, ()> {
        if self.check(kind) {
            Ok(self.advance())
        } else {
            let tok = self.current().clone();
            self.diagnostics.push(Diagnostic::error(
                "E1001",
                format!("期望 {}，但遇到了 {:?}", expected_desc, tok.kind),
                tok.span,
            ));
            Err(())
        }
    }

    fn expect_ident(&mut self, desc: &str) -> Result<(String, Span), ()> {
        match &self.current().kind {
            TokenKind::Ident(name) => {
                let name = name.clone();
                let span = self.advance().span;
                Ok((name, span))
            }
            _ => {
                let tok = self.current().clone();
                self.diagnostics.push(Diagnostic::error(
                    "E1002",
                    format!("期望{}（标识符），但遇到了 {:?}", desc, tok.kind),
                    tok.span,
                ));
                Err(())
            }
        }
    }

    fn expect_key_name(&mut self) -> Result<(String, Span), ()> {
        let tok = self.current().clone();
        let name = match &tok.kind {
            TokenKind::Ident(s) => Some(s.clone()),
            TokenKind::KwModel => Some("模型".into()),
            TokenKind::KwPolicy => Some("策略".into()),
            TokenKind::KwTool => Some("工具".into()),
            TokenKind::KwTask => Some("任务".into()),
            TokenKind::KwTest => Some("测试".into()),
            _ => None,
        };
        if let Some(n) = name {
            self.advance();
            Ok((n, tok.span))
        } else {
            let mut diag = Diagnostic::error(
                "E1003",
                format!("期望属性名，但遇到了 {:?}", tok.kind),
                tok.span,
            );
            if matches!(
                tok.kind,
                TokenKind::KwReturn | TokenKind::KwIf | TokenKind::KwFor | TokenKind::KwLoop
            ) {
                diag = diag.with_hint(
                    "`任务` 块专用于大模型提示词配置（如 `提示：《《...》》`），纯代码逻辑请改用 `函数` 或 `流程`",
                );
            }
            self.diagnostics.push(diag);
            Err(())
        }
    }

    fn expect_string(&mut self, desc: &str) -> Result<(String, Span), ()> {
        match &self.current().kind {
            TokenKind::String(s) => {
                let s = s.clone();
                let span = self.advance().span;
                Ok((s, span))
            }
            _ => {
                let tok = self.current().clone();
                self.diagnostics.push(Diagnostic::error(
                    "E1004",
                    format!("期望{}（字符串），但遇到了 {:?}", desc, tok.kind),
                    tok.span,
                ));
                Err(())
            }
        }
    }

    fn collect_doc_comments(&mut self) -> Option<String> {
        let mut docs = Vec::new();
        while let TokenKind::DocComment(text) = &self.current().kind {
            docs.push(text.clone());
            self.advance();
        }
        if docs.is_empty() {
            None
        } else {
            Some(docs.join("\n"))
        }
    }

    fn parse_program(&mut self) -> Result<Program, Vec<Diagnostic>> {
        let mut decls = Vec::new();
        while !self.check(&TokenKind::Eof) {
            self.eat(&TokenKind::Semi);
            if self.check(&TokenKind::Eof) {
                break;
            }
            let doc = self.collect_doc_comments();
            if self.check(&TokenKind::Eof) {
                break;
            }
            match self.parse_top_decl(doc) {
                Ok(decl) => decls.push(decl),
                Err(()) => self.synchronize_top(),
            }
        }
        if self.diagnostics.is_empty() {
            Ok(Program { decls })
        } else {
            Err(std::mem::take(&mut self.diagnostics))
        }
    }

    fn synchronize_top(&mut self) {
        while !self.check(&TokenKind::Eof) {
            match self.current().kind {
                TokenKind::KwImport
                | TokenKind::KwModel
                | TokenKind::KwPolicy
                | TokenKind::KwStruct
                | TokenKind::KwType
                | TokenKind::KwConst
                | TokenKind::KwTool
                | TokenKind::KwTask
                | TokenKind::KwFlow
                | TokenKind::KwTest => break,
                TokenKind::Ident(ref s) if s == "实现" || s == "接口" || s == "私有" || s == "公开" => break,
                _ => {
                    self.advance();
                }
            }
        }
    }

    fn parse_top_decl(&mut self, doc: Option<String>) -> Result<TopDecl, ()> {
        let mut is_private = false;
        if let TokenKind::Ident(ref s) = self.current().kind {
            if s == "私有" {
                is_private = true;
                self.advance();
            } else if s == "公开" {
                self.advance();
            }
        }
        match self.current().kind {
            TokenKind::KwImport => Ok(TopDecl::Import(self.parse_import_decl()?)),
            TokenKind::KwModel => Ok(TopDecl::Model(self.parse_model_decl()?)),
            TokenKind::KwPolicy => Ok(TopDecl::Policy(self.parse_policy_decl()?)),
            TokenKind::KwStruct => {
                let mut s = self.parse_struct_decl(doc)?;
                s.is_private = is_private;
                Ok(TopDecl::Struct(s))
            }
            TokenKind::KwType => {
                let mut t = self.parse_type_alias_decl(doc)?;
                t.is_private = is_private;
                Ok(TopDecl::TypeAlias(t))
            }
            TokenKind::KwConst => {
                let mut c = self.parse_const_decl()?;
                c.is_private = is_private;
                Ok(TopDecl::Const(c))
            }
            TokenKind::KwTool => {
                let mut t = self.parse_tool_decl(doc)?;
                t.is_private = is_private;
                Ok(TopDecl::Tool(t))
            }
            TokenKind::KwTask => {
                let mut t = self.parse_task_decl(doc)?;
                t.is_private = is_private;
                Ok(TopDecl::Task(t))
            }
            TokenKind::KwFlow => {
                let mut f = self.parse_flow_decl(doc)?;
                f.is_private = is_private;
                Ok(TopDecl::Flow(f))
            }
            TokenKind::KwTest => Ok(TopDecl::Test(self.parse_test_decl()?)),
            TokenKind::Ident(ref s) if s == "接口" => {
                let mut tr = self.parse_trait_decl(doc)?;
                tr.is_private = is_private;
                Ok(TopDecl::Trait(tr))
            }
            TokenKind::Ident(ref s) if s == "实现" => Ok(TopDecl::Impl(self.parse_impl_decl()?)),
            _ => {
                let tok = self.current().clone();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1005",
                        format!("顶层不支持以 {:?} 开头", tok.kind),
                        tok.span,
                    )
                    .with_hint("顶层声明必须以 引入 / 模型 / 策略 / 结构 / 类型 / 常量 / 工具 / 任务 / 流程 / 函数 / 接口 / 实现 / 测试 开头"),
                );
                self.advance();
                Err(())
            }
        }
    }

    fn parse_import_decl(&mut self) -> Result<ImportDecl, ()> {
        let start = self.expect(&TokenKind::KwImport, "'引入'")?.span;
        let (path, mut end) = self.expect_string("模块文件路径")?;
        let alias = if matches!(&self.current().kind, TokenKind::Ident(s) if s == "作为") {
            self.advance();
            let (a, aspan) = self.expect_ident("模块别名")?;
            end = aspan;
            Some(a)
        } else {
            None
        };
        Ok(ImportDecl {
            path,
            alias,
            span: start.merge(end),
        })
    }

    fn parse_opt_type_params_with_bounds(&mut self) -> Result<(Vec<String>, Vec<(String, String)>), ()> {
        if !self.eat(&TokenKind::Lt) {
            return Ok((Vec::new(), Vec::new()));
        }
        let mut params = Vec::new();
        let mut bounds = Vec::new();
        while !self.check(&TokenKind::Gt) && !self.check(&TokenKind::Eof) {
            let (tp, _) = self.expect_ident("泛型类型参数名")?;
            if self.eat(&TokenKind::Colon) {
                loop {
                    let (mut bname, _) = self.expect_ident("泛型约束接口名")?;
                    if self.eat(&TokenKind::Dot) {
                        let (member, _) = self.expect_ident("模块内接口名")?;
                        bname = format!("{}.{}", bname, member);
                    }
                    bounds.push((tp.clone(), bname));
                    if !self.eat(&TokenKind::Plus) {
                        break;
                    }
                }
            }
            params.push(tp);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::Gt, "'》'")?;
        Ok((params, bounds))
    }

    fn parse_opt_type_params(&mut self) -> Result<Vec<String>, ()> {
        Ok(self.parse_opt_type_params_with_bounds()?.0)
    }

    fn parse_trait_decl(&mut self, doc: Option<String>) -> Result<TraitDecl, ()> {
        let start = self.advance().span; // 消耗 `接口`
        let (name, _) = self.expect_ident("接口名称")?;
        let (type_params, type_bounds) = self.parse_opt_type_params_with_bounds()?;
        self.expect(&TokenKind::LBrace, "'｛'")?;
        let mut methods = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            self.eat(&TokenKind::Semi);
            if self.check(&TokenKind::RBrace) {
                break;
            }
            let mdoc = self.collect_doc_comments();
            if self.check(&TokenKind::RBrace) {
                break;
            }
            let mstart = self.expect(&TokenKind::KwFlow, "'函数'")?.span;
            let (mname, _) = self.expect_ident("接口方法名")?;
            let _ = self.parse_opt_type_params()?;
            let params = self.parse_param_list_with_self(Some(&name))?;
            let (ret_ty, mut mend) = if self.eat(&TokenKind::Arrow) {
                self.parse_type_expr()?
            } else {
                (TypeExpr::Void, self.tokens[self.pos.saturating_sub(1)].span)
            };
            let default_body = if self.check(&TokenKind::LBrace) {
                let (body, bend) = self.parse_stmt_block()?;
                mend = bend;
                Some(body)
            } else {
                None
            };
            methods.push(TraitMethodDecl {
                name: mname,
                doc: mdoc,
                params,
                ret_ty,
                default_body,
                span: mstart.merge(mend),
            });
            self.eat(&TokenKind::Semi);
        }
        let end = self.expect(&TokenKind::RBrace, "'｝'")?.span;
        Ok(TraitDecl {
            name,
            type_params,
            type_bounds,
            is_private: false,
            doc,
            methods,
            span: start.merge(end),
        })
    }

    fn is_adt_enum_rhs(&self) -> bool {
        if matches!(self.current().kind, TokenKind::Ident(_))
            && self.peek(1).kind == TokenKind::LParen
        {
            return true;
        }
        let mut idx = 0usize;
        let mut arm_count = 0usize;
        let mut all_ident_or_ctor = true;
        let mut has_ctor = false;
        loop {
            let k = &self.peek(idx).kind;
            match k {
                TokenKind::Ident(n) if n != "映射" => {
                    arm_count += 1;
                    idx += 1;
                    if self.peek(idx).kind == TokenKind::LParen {
                        has_ctor = true;
                        let mut depth = 1usize;
                        idx += 1;
                        while depth > 0 && self.peek(idx).kind != TokenKind::Eof {
                            match self.peek(idx).kind {
                                TokenKind::LParen => depth += 1,
                                TokenKind::RParen => depth -= 1,
                                _ => {}
                            }
                            idx += 1;
                        }
                    }
                }
                _ => {
                    all_ident_or_ctor = false;
                    break;
                }
            }
            if self.peek(idx).kind == TokenKind::Pipe {
                idx += 1;
            } else {
                break;
            }
        }
        all_ident_or_ctor && (has_ctor || arm_count >= 2)
    }

    fn parse_type_alias_decl(&mut self, doc: Option<String>) -> Result<TypeAliasDecl, ()> {
        let start = self.expect(&TokenKind::KwType, "'类型'")?.span;
        let (name, _) = self.expect_ident("类型别名名称")?;
        let (type_params, type_bounds) = self.parse_opt_type_params_with_bounds()?;
        self.expect(&TokenKind::Eq, "'='")?;
        if self.is_adt_enum_rhs() {
            let mut variants = Vec::new();
            let mut end;
            loop {
                let (vname, vspan) = self.expect_ident("枚举变体名")?;
                end = vspan;
                let mut fields = Vec::new();
                if self.eat(&TokenKind::LParen) {
                    while !self.check(&TokenKind::RParen) && !self.check(&TokenKind::Eof) {
                        let (fty, _) = self.parse_type_expr()?;
                        fields.push(fty);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    end = self.expect(&TokenKind::RParen, "')'")?.span;
                }
                variants.push(EnumVariantDef {
                    name: vname,
                    fields,
                });
                if !self.eat(&TokenKind::Pipe) {
                    break;
                }
            }
            Ok(TypeAliasDecl {
                name,
                type_params,
                type_bounds,
                is_private: false,
                doc,
                ty: TypeExpr::EnumVariants(variants),
                span: start.merge(end),
            })
        } else {
            let (ty, end) = self.parse_type_expr()?;
            Ok(TypeAliasDecl {
                name,
                type_params,
                type_bounds,
                is_private: false,
                doc,
                ty,
                span: start.merge(end),
            })
        }
    }

    fn parse_impl_decl(&mut self) -> Result<ImplDecl, ()> {
        let start = self.advance().span;
        let (mut first_name, _) = self.expect_ident("实现目标结构/接口名")?;
        if self.eat(&TokenKind::Dot) {
            let (member, _) = self.expect_ident("模块内结构/接口名")?;
            first_name = format!("{}.{}", first_name, member);
        }
        let (mut type_params, mut type_bounds) = self.parse_opt_type_params_with_bounds()?;
        let (trait_name, target) = if matches!(&self.current().kind, TokenKind::Ident(s) if s == "为")
        {
            self.advance();
            let (mut tgt, _) = self.expect_ident("接口实现目标类型名")?;
            if self.eat(&TokenKind::Dot) {
                let (member, _) = self.expect_ident("模块内类型名")?;
                tgt = format!("{}.{}", tgt, member);
            }
            let (tp2, tb2) = self.parse_opt_type_params_with_bounds()?;
            for tp in tp2 {
                if !type_params.contains(&tp) {
                    type_params.push(tp);
                }
            }
            type_bounds.extend(tb2);
            (Some(first_name), tgt)
        } else {
            (None, first_name)
        };
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut methods = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            self.eat(&TokenKind::Semi);
            if self.check(&TokenKind::RBrace) {
                break;
            }
            let mdoc = self.collect_doc_comments();
            if self.check(&TokenKind::RBrace) {
                break;
            }
            let mut m_private = false;
            if matches!(&self.current().kind, TokenKind::Ident(s) if s == "私有" || s == "公开") {
                if let TokenKind::Ident(s) = &self.current().kind {
                    m_private = s == "私有";
                }
                self.advance();
            }
            let mut m = self.parse_method_decl(mdoc, &target)?;
            m.is_private = m_private;
            for tp in &type_params {
                if !m.type_params.contains(tp) {
                    m.type_params.push(tp.clone());
                }
            }
            for tb in &type_bounds {
                if !m.type_bounds.contains(tb) {
                    m.type_bounds.push(tb.clone());
                }
            }
            methods.push(m);
            self.eat(&TokenKind::Semi);
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(ImplDecl {
            trait_name,
            target,
            type_params,
            type_bounds,
            methods,
            span: start.merge(end),
        })
    }

    fn parse_method_decl(&mut self, doc: Option<String>, target_type: &str) -> Result<FlowDecl, ()> {
        let start = self.expect(&TokenKind::KwFlow, "'函数'")?.span;
        let (name, _) = self.expect_ident("方法名称")?;
        let (type_params, type_bounds) = self.parse_opt_type_params_with_bounds()?;
        let params = self.parse_param_list_with_self(Some(target_type))?;
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            self.parse_type_expr()?.0
        } else {
            TypeExpr::Void
        };
        let (body, end) = self.parse_stmt_block()?;
        Ok(FlowDecl {
            name,
            type_params,
            type_bounds,
            is_private: false,
            doc,
            params,
            ret_ty,
            body,
            span: start.merge(end),
        })
    }

    fn parse_const_decl(&mut self) -> Result<ConstDecl, ()> {
        let start = self.expect(&TokenKind::KwConst, "'常量'")?.span;
        let (name, _) = self.expect_ident("常量名")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type_expr()?.0)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "'='")?;
        let value = self.parse_expr()?;
        let end = value.span;
        Ok(ConstDecl {
            name,
            is_private: false,
            ty,
            value,
            span: start.merge(end),
        })
    }

    fn parse_model_decl(&mut self) -> Result<ModelDecl, ()> {
        let start = self.expect(&TokenKind::KwModel, "'模型'")?.span;
        let (name, _) = self.expect_ident("模型名称")?;
        let (props, end) = self.parse_kv_block()?;
        Ok(ModelDecl {
            name,
            props,
            span: start.merge(end),
        })
    }

    fn parse_policy_decl(&mut self) -> Result<PolicyDecl, ()> {
        let start = self.expect(&TokenKind::KwPolicy, "'策略'")?.span;
        let (name, _) = self.expect_ident("策略名称")?;
        let (props, end) = self.parse_kv_block()?;
        Ok(PolicyDecl {
            name,
            props,
            span: start.merge(end),
        })
    }

    fn parse_kv_block(&mut self) -> Result<(Vec<KeyValue>, Span), ()> {
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut props = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let (key, kspan) = self.expect_key_name()?;
            self.expect(&TokenKind::Colon, "':'")?;
            let value = self.parse_expr()?;
            let span = kspan.merge(value.span);
            props.push(KeyValue { key, value, span });
            self.eat(&TokenKind::Comma);
            self.eat(&TokenKind::Semi);
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok((props, end))
    }

    fn parse_struct_decl(&mut self, doc: Option<String>) -> Result<StructDecl, ()> {
        let start = self.expect(&TokenKind::KwStruct, "'结构'")?.span;
        let (name, _) = self.expect_ident("结构名称")?;
        let (type_params, type_bounds) = self.parse_opt_type_params_with_bounds()?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut fields = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let fdoc = self.collect_doc_comments();
            if self.check(&TokenKind::RBrace) {
                break;
            }
            let (fname, fspan) = self.expect_ident("字段名称")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let (ty, tspan) = self.parse_type_expr()?;
            fields.push(FieldDecl {
                name: fname,
                doc: fdoc,
                ty,
                span: fspan.merge(tspan),
            });
            self.eat(&TokenKind::Comma);
            self.eat(&TokenKind::Semi);
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(StructDecl {
            name,
            type_params,
            type_bounds,
            is_private: false,
            doc,
            fields,
            span: start.merge(end),
        })
    }

    fn parse_tool_decl(&mut self, doc: Option<String>) -> Result<ToolDecl, ()> {
        let start = self.expect(&TokenKind::KwTool, "'工具'")?.span;
        let (name, _) = self.expect_ident("工具名称")?;
        let params = self.parse_param_list()?;
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type_expr()?.0)
        } else {
            None
        };
        self.expect(&TokenKind::KwFrom, "'来自'")?;
        let (source, end) = self.expect_string("工具来源路径")?;
        Ok(ToolDecl {
            name,
            is_private: false,
            doc,
            params,
            ret_ty,
            source,
            span: start.merge(end),
        })
    }

    fn parse_task_decl(&mut self, doc: Option<String>) -> Result<TaskDecl, ()> {
        let start = self.expect(&TokenKind::KwTask, "'任务'")?.span;
        let (name, _) = self.expect_ident("任务名称")?;
        let params = self.parse_param_list()?;
        self.expect(&TokenKind::Arrow, "'->'")?;
        let (ret_ty, _) = self.parse_type_expr()?;
        let (props, end) = self.parse_kv_block()?;
        Ok(TaskDecl {
            name,
            is_private: false,
            doc,
            params,
            ret_ty,
            props,
            span: start.merge(end),
        })
    }

    fn parse_flow_decl(&mut self, doc: Option<String>) -> Result<FlowDecl, ()> {
        let start = self.expect(&TokenKind::KwFlow, "'流程'")?.span;
        let (name, _) = self.expect_ident("流程名称")?;
        let (type_params, type_bounds) = self.parse_opt_type_params_with_bounds()?;
        let params = self.parse_param_list()?;
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            self.parse_type_expr()?.0
        } else {
            TypeExpr::Void
        };
        let (body, end) = self.parse_stmt_block()?;
        Ok(FlowDecl {
            name,
            type_params,
            type_bounds,
            is_private: false,
            doc,
            params,
            ret_ty,
            body,
            span: start.merge(end),
        })
    }

    fn parse_test_decl(&mut self) -> Result<TestDecl, ()> {
        let start = self.expect(&TokenKind::KwTest, "'测试'")?.span;
        let (name, _) = self.expect_string("测试名称")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let (k, kspan) = self.expect_ident("'输入'")?;
        if k != "输入" {
            self.diagnostics.push(Diagnostic::error(
                "E1006",
                format!("测试块第一项必须为 '输入:'，但遇到了 '{}'", k),
                kspan,
            ));
            return Err(());
        }
        self.expect(&TokenKind::Colon, "':'")?;
        let input = self.parse_expr()?;
        self.eat(&TokenKind::Semi);

        let mut assertions = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            if self.check(&TokenKind::KwAssert) {
                let astart = self.advance().span;
                let expr = self.parse_expr()?;
                let span = astart.merge(expr.span);
                assertions.push(AssertStmt::Expr { expr, span });
            } else if self.check(&TokenKind::KwAssertSem) {
                let astart = self.advance().span;
                self.expect(&TokenKind::LParen, "'('")?;
                let target = self.parse_expr()?;
                self.expect(&TokenKind::Comma, "','")?;
                let (condition, _) = self.expect_string("语义断言描述")?;
                let aend = self.expect(&TokenKind::RParen, "')'")?.span;
                assertions.push(AssertStmt::Semantic {
                    target,
                    condition,
                    span: astart.merge(aend),
                });
            } else {
                let tok = self.current().clone();
                self.diagnostics.push(Diagnostic::error(
                    "E1007",
                    format!("测试块中期望 '断言' 或 '断言语义'，但遇到了 {:?}", tok.kind),
                    tok.span,
                ));
                return Err(());
            }
            self.eat(&TokenKind::Semi);
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(TestDecl {
            name,
            input,
            assertions,
            span: start.merge(end),
        })
    }

    fn parse_param_list(&mut self) -> Result<Vec<Param>, ()> {
        self.parse_param_list_with_self(None)
    }

    fn parse_param_list_with_self(&mut self, self_type: Option<&str>) -> Result<Vec<Param>, ()> {
        self.expect(&TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        while !self.check(&TokenKind::RParen) && !self.check(&TokenKind::Eof) {
            let (name, nspan) = self.expect_ident("参数名")?;
            let (ty, mut end_span) = if self.eat(&TokenKind::Colon) {
                self.parse_type_expr()?
            } else if name == "自身" {
                if let Some(st) = self_type {
                    (TypeExpr::Named(st.to_string()), nspan)
                } else {
                    self.expect(&TokenKind::Colon, "':'")?;
                    self.parse_type_expr()?
                }
            } else {
                self.expect(&TokenKind::Colon, "':'")?;
                self.parse_type_expr()?
            };
            let default = if self.eat(&TokenKind::Eq) {
                let def_expr = self.parse_expr()?;
                end_span = def_expr.span;
                Some(def_expr)
            } else {
                None
            };
            params.push(Param {
                name,
                ty,
                default,
                span: nspan.merge(end_span),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "')'")?;
        Ok(params)
    }

    fn parse_type_expr(&mut self) -> Result<(TypeExpr, Span), ()> {
        let (first, mut span) = self.parse_primary_type()?;
        let mut ty = if self.check(&TokenKind::Pipe) {
            let mut items = vec![first];
            while self.eat(&TokenKind::Pipe) {
                let (next, nspan) = self.parse_primary_type()?;
                span = span.merge(nspan);
                items.push(next);
            }
            TypeExpr::Union(items)
        } else {
            first
        };

        if self.eat(&TokenKind::Question) {
            let qspan = self.tokens[self.pos - 1].span;
            span = span.merge(qspan);
            ty = TypeExpr::Optional(Box::new(ty));
        }
        Ok((ty, span))
    }

    fn parse_primary_type(&mut self) -> Result<(TypeExpr, Span), ()> {
        let tok = self.current().clone();
        let (mut ty, mut span) = match &tok.kind {
            TokenKind::TyText => {
                self.advance();
                (TypeExpr::Text, tok.span)
            }
            TokenKind::TyInt => {
                self.advance();
                (TypeExpr::Int, tok.span)
            }
            TokenKind::TyFloat => {
                self.advance();
                (TypeExpr::Float, tok.span)
            }
            TokenKind::TyBool => {
                self.advance();
                (TypeExpr::Bool, tok.span)
            }
            TokenKind::TyImage => {
                self.advance();
                (TypeExpr::Image, tok.span)
            }
            TokenKind::TyFile => {
                self.advance();
                (TypeExpr::File, tok.span)
            }
            TokenKind::Ident(name) if name == "映射" => {
                self.advance();
                if self.eat(&TokenKind::Lt) {
                    let (kty, _) = self.parse_type_expr()?;
                    self.expect(&TokenKind::Comma, "','")?;
                    let (vty, _) = self.parse_type_expr()?;
                    let end = self.expect(&TokenKind::Gt, "'>'")?.span;
                    (
                        TypeExpr::Map(Box::new(kty), Box::new(vty)),
                        tok.span.merge(end),
                    )
                } else {
                    (
                        TypeExpr::Map(Box::new(TypeExpr::Text), Box::new(TypeExpr::Text)),
                        tok.span,
                    )
                }
            }
            TokenKind::KwFlow => {
                // 一等函数类型：`函数（整数，文本）-》 布尔` 或 `函数（整数）`
                self.advance();
                self.expect(&TokenKind::LParen, "'（'")?;
                let mut params = Vec::new();
                while !self.check(&TokenKind::RParen) && !self.check(&TokenKind::Eof) {
                    let (pt, _) = self.parse_type_expr()?;
                    params.push(pt);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let mut end = self.expect(&TokenKind::RParen, "'）'")?.span;
                let ret = if self.eat(&TokenKind::Arrow) {
                    let (rt, rspan) = self.parse_type_expr()?;
                    end = rspan;
                    rt
                } else {
                    TypeExpr::Void
                };
                (
                    TypeExpr::Func {
                        params,
                        ret: Box::new(ret),
                    },
                    tok.span.merge(end),
                )
            }
            TokenKind::KwNull => {
                self.advance();
                (TypeExpr::Void, tok.span)
            }
            TokenKind::Ident(name) => {
                let mut name = name.clone();
                let mut end_span = tok.span;
                self.advance();
                if self.eat(&TokenKind::Dot) {
                    let (member, mspan) = self.expect_ident("模块内类型名")?;
                    name = format!("{}.{}", name, member);
                    end_span = tok.span.merge(mspan);
                }
                if self.eat(&TokenKind::Lt) {
                    let mut args = Vec::new();
                    while !self.check(&TokenKind::Gt) && !self.check(&TokenKind::Eof) {
                        let (arg_ty, _) = self.parse_type_expr()?;
                        args.push(arg_ty);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let gt_span = self.expect(&TokenKind::Gt, "'》'")?.span;
                    (
                        TypeExpr::Generic { name, args },
                        tok.span.merge(gt_span),
                    )
                } else {
                    (TypeExpr::Named(name), end_span)
                }
            }
            TokenKind::String(s) => {
                let s = s.clone();
                self.advance();
                (TypeExpr::Literal(s), tok.span)
            }
            TokenKind::Int(min) => {
                let min = *min;
                self.advance();
                self.expect(&TokenKind::DotDot, "'..'")?;
                let max_tok = self.current().clone();
                if let TokenKind::Int(max) = max_tok.kind {
                    self.advance();
                    (
                        TypeExpr::IntRange { min, max },
                        tok.span.merge(max_tok.span),
                    )
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "E1008",
                        "整数范围 '。。' 右侧必须为整数",
                        max_tok.span,
                    ));
                    return Err(());
                }
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E1009",
                    format!("期望类型表达式，但遇到了 {:?}", tok.kind),
                    tok.span,
                ));
                return Err(());
            }
        };

        while self.eat(&TokenKind::LBracket) {
            let end = self.expect(&TokenKind::RBracket, "']'")?.span;
            span = span.merge(end);
            ty = TypeExpr::List(Box::new(ty));
        }

        Ok((ty, span))
    }

    fn parse_stmt_block(&mut self) -> Result<(Vec<Stmt>, Span), ()> {
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut stmts = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            self.eat(&TokenKind::Semi);
            if self.check(&TokenKind::RBrace) {
                break;
            }
            stmts.push(self.parse_stmt()?);
            self.eat(&TokenKind::Semi);
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok((stmts, end))
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        match self.current().kind {
            TokenKind::KwIf => {
                let start = self.advance().span;
                let cond = self.parse_expr()?;
                let (then_body, mut end) = self.parse_stmt_block()?;
                let else_body = if self.eat(&TokenKind::KwElse) {
                    if self.check(&TokenKind::KwIf) {
                        let elif = self.parse_stmt()?;
                        end = stmt_span(&elif);
                        Some(vec![elif])
                    } else {
                        let (eb, eend) = self.parse_stmt_block()?;
                        end = eend;
                        Some(eb)
                    }
                } else {
                    None
                };
                Ok(Stmt::If {
                    cond,
                    then_body,
                    else_body,
                    span: start.merge(end),
                })
            }
            TokenKind::KwTry => {
                let start = self.advance().span;
                let (try_body, _) = self.parse_stmt_block()?;
                self.expect(&TokenKind::KwCatch, "'捕获'")?;
                let (err_var, _) = self.expect_ident("错误变量名")?;
                let (catch_body, end) = self.parse_stmt_block()?;
                Ok(Stmt::TryCatch {
                    try_body,
                    err_var,
                    catch_body,
                    span: start.merge(end),
                })
            }
            TokenKind::KwMatch => {
                let start = self.advance().span;
                let target = self.parse_expr()?;
                self.expect(&TokenKind::LBrace, "'{'")?;
                let mut arms = Vec::new();
                while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
                    let arm_start = self.current().span;
                    let (pattern, mut or_patterns) =
                        if matches!(&self.current().kind, TokenKind::Ident(s) if s == "默认" || s == "_")
                        {
                            self.advance();
                            (None, Vec::new())
                        } else {
                            let first = self.parse_or()?;
                            let mut alts = Vec::new();
                            while self.eat(&TokenKind::Pipe) {
                                alts.push(self.parse_or()?);
                            }
                            (Some(first), alts)
                        };
                    let guard = if self.eat(&TokenKind::KwIf) {
                        Some(self.parse_or()?)
                    } else {
                        None
                    };
                    if !self.eat(&TokenKind::Colon)
                        && !self.eat(&TokenKind::Arrow)
                        && !self.check(&TokenKind::LBrace)
                    {
                        self.expect(&TokenKind::Colon, "':' 或 '-》'")?;
                    }
                    let (body, arm_end) = if self.check(&TokenKind::LBrace) {
                        self.parse_stmt_block()?
                    } else {
                        let single = self.parse_stmt()?;
                        let sp = stmt_span(&single);
                        (vec![single], sp)
                    };
                    if pattern.is_none() {
                        or_patterns.clear();
                    }
                    arms.push(MatchArm {
                        pattern,
                        or_patterns,
                        guard,
                        body,
                        span: arm_start.merge(arm_end),
                    });
                    self.eat(&TokenKind::Comma);
                    self.eat(&TokenKind::Semi);
                }
                let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
                Ok(Stmt::Match {
                    target,
                    arms,
                    span: start.merge(end),
                })
            }
            TokenKind::KwSemanticIf => {
                let start = self.advance().span;
                self.expect(&TokenKind::LParen, "'('")?;
                let target = self.parse_expr()?;
                self.expect(&TokenKind::Comma, "','")?;
                let (condition, _) = self.expect_string("语义判断条件")?;
                self.expect(&TokenKind::RParen, "')'")?;
                let (then_body, mut end) = self.parse_stmt_block()?;
                let else_body = if self.eat(&TokenKind::KwElse) {
                    let (eb, eend) = self.parse_stmt_block()?;
                    end = eend;
                    Some(eb)
                } else {
                    None
                };
                Ok(Stmt::SemanticIf {
                    target,
                    condition,
                    then_body,
                    else_body,
                    span: start.merge(end),
                })
            }
            TokenKind::KwConst => {
                let start = self.advance().span;
                let (name, _) = self.expect_ident("常量名")?;
                self.expect(&TokenKind::Eq, "'='")?;
                let value = self.parse_expr()?;
                let span = start.merge(value.span);
                Ok(Stmt::Const { name, value, span })
            }
            TokenKind::KwThrow => {
                let start = self.advance().span;
                let value = self.parse_expr()?;
                let span = start.merge(value.span);
                Ok(Stmt::Throw { value, span })
            }
            TokenKind::KwFor => {
                // 支持 `遍历 项 在 列表 { ... }`、`遍历 i 在 0..10 { ... }`、`遍历 键, 值 在 字典 { ... }`
                let start = self.advance().span;
                let (item, _) = self.expect_ident("遍历元素变量名")?;
                let val_item = if self.eat(&TokenKind::Comma) {
                    let (v, _) = self.expect_ident("遍历值变量名")?;
                    Some(v)
                } else {
                    None
                };
                self.expect(&TokenKind::KwIn, "'在'")?;
                let iterable = self.parse_expr()?;
                let (body, end) = self.parse_stmt_block()?;
                Ok(Stmt::ForIn {
                    item,
                    val_item,
                    iterable,
                    body,
                    span: start.merge(end),
                })
            }
            TokenKind::KwLoop => {
                // 支持 `循环 条件 { ... }` 或 `循环 最多 3次 { ... }`
                let start = self.advance().span;
                let (cond, max_iters) = if matches!(&self.current().kind, TokenKind::Ident(s) if s == "最多")
                {
                    self.advance();
                    let n_tok = self.current().clone();
                    if let TokenKind::Int(n) = n_tok.kind {
                        self.advance();
                        (
                            Expr {
                                kind: ExprKind::Bool(true),
                                span: n_tok.span,
                            },
                            Some(n),
                        )
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E1011",
                            "期望最大循环次数（如 `循环 最多 3次`）",
                            n_tok.span,
                        ));
                        return Err(());
                    }
                } else if self.check(&TokenKind::LBrace) {
                    (
                        Expr {
                            kind: ExprKind::Bool(true),
                            span: start,
                        },
                        Some(100),
                    )
                } else {
                    (self.parse_expr()?, None)
                };
                let (body, end) = self.parse_stmt_block()?;
                Ok(Stmt::While {
                    cond,
                    max_iters,
                    body,
                    span: start.merge(end),
                })
            }
            TokenKind::KwBreak => {
                let span = self.advance().span;
                Ok(Stmt::Break { span })
            }
            TokenKind::KwContinue => {
                let span = self.advance().span;
                Ok(Stmt::Continue { span })
            }
            TokenKind::Ident(ref s) if s == "选择" && self.peek(1).kind == TokenKind::LBrace => {
                self.parse_select_stmt()
            }
            TokenKind::KwParallel => {
                if self.peek(1).kind == TokenKind::KwFor {
                    let expr = self.parse_parallel_for_expr()?;
                    let span = expr.span;
                    return Ok(Stmt::Expr { expr, span });
                }
                let start = self.advance().span;
                self.expect(&TokenKind::LBrace, "'{'")?;
                let mut bindings = Vec::new();
                while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
                    let (name, nspan) = self.expect_ident("并行绑定变量名")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    let value = self.parse_expr()?;
                    let span = nspan.merge(value.span);
                    bindings.push((name, value, span));
                    self.eat(&TokenKind::Comma);
                    self.eat(&TokenKind::Semi);
                }
                let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
                Ok(Stmt::Parallel {
                    bindings,
                    span: start.merge(end),
                })
            }
            TokenKind::KwReturn => {
                let start = self.advance().span;
                if matches!(
                    self.current().kind,
                    TokenKind::RBrace | TokenKind::Semi | TokenKind::Eof
                ) {
                    Ok(Stmt::Return {
                        value: None,
                        span: start,
                    })
                } else {
                    let value = self.parse_expr()?;
                    let span = start.merge(value.span);
                    Ok(Stmt::Return {
                        value: Some(value),
                        span,
                    })
                }
            }
            _ => {
                let expr = self.parse_expr()?;
                let compound_op = match self.current().kind {
                    TokenKind::Eq => Some(None),
                    TokenKind::PlusEq => Some(Some(BinOp::Add)),
                    TokenKind::MinusEq => Some(Some(BinOp::Sub)),
                    TokenKind::StarEq => Some(Some(BinOp::Mul)),
                    TokenKind::SlashEq => Some(Some(BinOp::Div)),
                    TokenKind::PercentEq => Some(Some(BinOp::Mod)),
                    _ => None,
                };
                if let Some(op_opt) = compound_op {
                    self.advance();
                    let rhs = self.parse_expr()?;
                    let span = expr.span.merge(rhs.span);
                    let final_val = if let Some(op) = op_opt {
                        Expr {
                            kind: ExprKind::Binary {
                                op,
                                left: Box::new(expr.clone()),
                                right: Box::new(rhs),
                            },
                            span,
                        }
                    } else {
                        rhs
                    };
                    match expr.kind {
                        ExprKind::Ident(name) => Ok(Stmt::Assign {
                            name,
                            value: final_val,
                            span,
                        }),
                        ExprKind::FieldAccess { object, field } => Ok(Stmt::FieldAssign {
                            target: *object,
                            field,
                            value: final_val,
                            span,
                        }),
                        ExprKind::Index { target, index } => Ok(Stmt::IndexAssign {
                            target: *target,
                            index: *index,
                            value: final_val,
                            span,
                        }),
                        _ => {
                            self.diagnostics.push(Diagnostic::error(
                                "E1012",
                                "赋值左侧只能是变量名、结构体字段（如 `对象。字段 ＝ 值`）或下标表达式（如 `表【键】 ＝ 值`）",
                                expr.span,
                            ));
                            Err(())
                        }
                    }
                } else {
                    let span = expr.span;
                    Ok(Stmt::Expr { expr, span })
                }
            }
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, ()> {
        let mut expr = self.parse_or()?;
        while self.eat(&TokenKind::Arrow) {
            let (mut callee, mut cspan) = self.expect_ident("管道目标函数/任务名")?;
            if self.eat(&TokenKind::Dot) {
                let (member, mspan) = self.expect_ident("模块内函数/任务名")?;
                callee = format!("{}.{}", callee, member);
                cspan = cspan.merge(mspan);
            }
            let (extra_args, end) = if self.check(&TokenKind::LParen) {
                self.parse_call_args()?
            } else {
                (Vec::new(), cspan)
            };
            let span = expr.span.merge(end);
            expr = Expr {
                kind: ExprKind::Pipe {
                    input: Box::new(expr),
                    callee,
                    extra_args,
                },
                span,
            };
        }
        Ok(expr)
    }

    fn parse_or(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_and()?;
        while self.eat(&TokenKind::OrOr) {
            let right = self.parse_and()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Or,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_equality()?;
        while self.eat(&TokenKind::AndAnd) {
            let right = self.parse_equality()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::And,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = match self.current().kind {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::BangEq => BinOp::Ne,
                _ => break,
            };
            self.advance();
            let right = self.parse_comparison()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_coalesce()?;
        loop {
            let op = match self.current().kind {
                TokenKind::Lt => BinOp::Lt,
                TokenKind::LtEq => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::GtEq => BinOp::Ge,
                _ => break,
            };
            self.advance();
            let right = self.parse_coalesce()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_coalesce(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_range()?;
        while self.eat(&TokenKind::QuestionQuestion) {
            let right = self.parse_range()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Coalesce,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_range(&mut self) -> Result<Expr, ()> {
        let left = self.parse_bitor()?;
        if self.eat(&TokenKind::DotDot) {
            let right = self.parse_bitor()?;
            let span = left.span.merge(right.span);
            return Ok(Expr {
                kind: ExprKind::Range {
                    start: Box::new(left),
                    end: Box::new(right),
                    inclusive: false,
                },
                span,
            });
        }
        if self.eat(&TokenKind::DotDotEq) {
            let right = self.parse_bitor()?;
            let span = left.span.merge(right.span);
            return Ok(Expr {
                kind: ExprKind::Range {
                    start: Box::new(left),
                    end: Box::new(right),
                    inclusive: true,
                },
                span,
            });
        }
        Ok(left)
    }

    fn parse_bitor(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_bitxor()?;
        while self.eat(&TokenKind::FullPipe) {
            let right = self.parse_bitxor()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitOr,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_bitxor(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_bitand()?;
        while self.eat(&TokenKind::Caret) {
            let right = self.parse_bitand()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitXor,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_bitand(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_term()?;
        while self.eat(&TokenKind::Amp) {
            let right = self.parse_term()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitAnd,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_factor()?;
        loop {
            let op = match self.current().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_factor()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_factor(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.current().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_unary()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<Expr, ()> {
        let left = self.parse_postfix()?;
        if self.eat(&TokenKind::StarStar) {
            let right = self.parse_unary()?;
            let span = left.span.merge(right.span);
            return Ok(Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Pow,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            });
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, ()> {
        match self.current().kind {
            TokenKind::Minus => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Bang => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Tilde => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::BitNot,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            _ => self.parse_power(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, ()> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat(&TokenKind::Dot) {
                let (field, fspan) = self.expect_ident("字段名")?;
                // 支持命名空间限定调用 `模块.函数(...)` 与命名空间结构体构造 `模块.结构 { ... }`
                if let ExprKind::Ident(ref mod_name) = expr.kind {
                    let qual_name = format!("{}.{}", mod_name, field);
                    let is_qual_struct_init = self.check(&TokenKind::LBrace)
                        && (self.peek(1).kind == TokenKind::RBrace
                            || (matches!(self.peek(1).kind, TokenKind::Ident(_))
                                && self.peek(2).kind == TokenKind::Colon));
                    if is_qual_struct_init {
                        self.advance(); // '{'
                        let mut fields = Vec::new();
                        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
                            let (fname, _) = self.expect_ident("字段名")?;
                            self.expect(&TokenKind::Colon, "':'")?;
                            let val = self.parse_expr()?;
                            fields.push((fname, val));
                            self.eat(&TokenKind::Comma);
                            self.eat(&TokenKind::Semi);
                        }
                        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
                        expr = Expr {
                            kind: ExprKind::StructInit {
                                name: qual_name,
                                fields,
                            },
                            span: expr.span.merge(end),
                        };
                        continue;
                    } else if self.check(&TokenKind::LParen) {
                        let (args, end) = self.parse_call_args()?;
                        expr = Expr {
                            kind: ExprKind::Call {
                                callee: qual_name,
                                args,
                                is_tool: false,
                            },
                            span: expr.span.merge(end),
                        };
                        continue;
                    }
                } else if self.check(&TokenKind::LParen) {
                    let (args, end) = self.parse_call_args()?;
                    let span = expr.span.merge(end);
                    expr = Expr {
                        kind: ExprKind::MethodCall {
                            object: Box::new(expr),
                            method: field,
                            args,
                        },
                        span,
                    };
                    continue;
                }
                let span = expr.span.merge(fspan);
                expr = Expr {
                    kind: ExprKind::FieldAccess {
                        object: Box::new(expr),
                        field,
                    },
                    span,
                };
            } else if self.eat(&TokenKind::QuestionDot) {
                let (field, fspan) = self.expect_ident("字段名")?;
                let span = expr.span.merge(fspan);
                expr = Expr {
                    kind: ExprKind::OptionalFieldAccess {
                        object: Box::new(expr),
                        field,
                    },
                    span,
                };
            } else if self.eat(&TokenKind::LBracket) {
                let index = self.parse_expr()?;
                let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                let span = expr.span.merge(end);
                expr = Expr {
                    kind: ExprKind::Index {
                        target: Box::new(expr),
                        index: Box::new(index),
                    },
                    span,
                };
            } else if self.check(&TokenKind::Question) {
                let qspan = self.advance().span;
                let span = expr.span.merge(qspan);
                expr = Expr {
                    kind: ExprKind::TryPropagate {
                        expr: Box::new(expr),
                    },
                    span,
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn desugar_interpolated_string(&mut self, raw: &str, span: Span) -> Result<Expr, ()> {
        let chars: Vec<char> = raw.chars().collect();
        let total = chars.len();
        let mut parts: Vec<Expr> = Vec::new();
        let mut buf = String::new();
        let mut i = 0usize;
        while i < total {
            if i + 1 < total && chars[i] == '￥' && chars[i + 1] == '｛' {
                let mut probe = i + 2;
                let mut depth = 1i32;
                let mut in_str = false;
                while probe < total && depth > 0 {
                    let c = chars[probe];
                    if c == '"' {
                        in_str = !in_str;
                    } else if !in_str {
                        if c == '｛' {
                            depth += 1;
                        } else if c == '｝' {
                            depth -= 1;
                        }
                    }
                    if depth > 0 {
                        probe += 1;
                    }
                }
                if depth == 0 {
                    if !buf.is_empty() {
                        parts.push(Expr {
                            kind: ExprKind::String(std::mem::take(&mut buf)),
                            span,
                        });
                    }
                    let sub_src: String = chars[i + 2..probe].iter().collect();
                    let sub_trim = sub_src.trim();
                    if !sub_trim.is_empty() {
                        let sub_tokens = match ling_lexer::tokenize(sub_trim) {
                            Ok(t) => t,
                            Err(ds) => {
                                self.diagnostics.extend(ds);
                                return Err(());
                            }
                        };
                        let mut sub_parser = Parser::new(sub_tokens);
                        let sub_expr = sub_parser.parse_expr()?;
                        self.diagnostics.extend(sub_parser.diagnostics);
                        parts.push(Expr {
                            kind: ExprKind::Call {
                                callee: "转文本".to_string(),
                                args: vec![CallArg {
                                    name: None,
                                    value: sub_expr,
                                    span,
                                }],
                                is_tool: false,
                            },
                            span,
                        });
                    }
                    i = probe + 1;
                    continue;
                }
            }
            buf.push(chars[i]);
            i += 1;
        }
        if !buf.is_empty() {
            parts.push(Expr {
                kind: ExprKind::String(buf),
                span,
            });
        }
        if parts.is_empty() {
            return Ok(Expr {
                kind: ExprKind::String(String::new()),
                span,
            });
        }
        let mut iter = parts.into_iter();
        let mut acc = iter.next().unwrap();
        for p in iter {
            acc = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Add,
                    left: Box::new(acc),
                    right: Box::new(p),
                },
                span,
            };
        }
        Ok(acc)
    }

    fn parse_primary(&mut self) -> Result<Expr, ()> {
        let tok = self.current().clone();
        match &tok.kind {
            TokenKind::Int(v) => {
                let v = *v;
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Int(v),
                    span: tok.span,
                })
            }
            TokenKind::Float(v) => {
                let v = *v;
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Float(v),
                    span: tok.span,
                })
            }
            TokenKind::KwTrue => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Bool(true),
                    span: tok.span,
                })
            }
            TokenKind::KwFalse => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Bool(false),
                    span: tok.span,
                })
            }
            TokenKind::KwNull => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Null,
                    span: tok.span,
                })
            }
            TokenKind::String(s) => {
                let s = s.clone();
                self.advance();
                if s.contains("￥｛") {
                    return self.desugar_interpolated_string(&s, tok.span);
                }
                Ok(Expr {
                    kind: ExprKind::String(s),
                    span: tok.span,
                })
            }
            TokenKind::KwEnv => {
                let start = self.advance().span;
                self.expect(&TokenKind::LParen, "'('")?;
                let (key, _) = self.expect_string("环境变量名")?;
                let end = self.expect(&TokenKind::RParen, "')'")?.span;
                Ok(Expr {
                    kind: ExprKind::Env { key },
                    span: start.merge(end),
                })
            }
            TokenKind::KwParallel if self.peek(1).kind == TokenKind::KwFor => {
                self.parse_parallel_for_expr()
            }
            TokenKind::KwCall => {
                let start = self.advance().span;
                let (mut callee, _) = self.expect_ident("工具名称")?;
                if self.eat(&TokenKind::Dot) {
                    let (member, _) = self.expect_ident("模块内工具名")?;
                    callee = format!("{}.{}", callee, member);
                }
                let (args, end) = self.parse_call_args()?;
                Ok(Expr {
                    kind: ExprKind::Call {
                        callee,
                        args,
                        is_tool: true,
                    },
                    span: start.merge(end),
                })
            }
            TokenKind::Ident(name) if name == "映射" && self.peek(1).kind == TokenKind::LBrace => {
                self.advance(); // 映射
                self.advance(); // '{'
                let mut pairs = Vec::new();
                while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
                    let k = self.parse_expr()?;
                    self.expect(&TokenKind::Colon, "':'")?;
                    let v = self.parse_expr()?;
                    pairs.push((k, v));
                    self.eat(&TokenKind::Comma);
                    self.eat(&TokenKind::Semi);
                }
                let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
                Ok(Expr {
                    kind: ExprKind::MapInit(pairs),
                    span: tok.span.merge(end),
                })
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.advance();
                if self.check(&TokenKind::Lt) && self.looks_like_generic_args_before_call_or_init() {
                    let _ = self.skip_generic_type_args();
                }
                let is_struct_init = self.check(&TokenKind::LBrace)
                    && (self.peek(1).kind == TokenKind::RBrace
                        || (matches!(self.peek(1).kind, TokenKind::Ident(_))
                            && self.peek(2).kind == TokenKind::Colon));
                if is_struct_init {
                    self.advance(); // '{'
                    let mut fields = Vec::new();
                    while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
                        let (fname, _) = self.expect_ident("字段名")?;
                        self.expect(&TokenKind::Colon, "':'")?;
                        let val = self.parse_expr()?;
                        fields.push((fname, val));
                        self.eat(&TokenKind::Comma);
                        self.eat(&TokenKind::Semi);
                    }
                    let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
                    Ok(Expr {
                        kind: ExprKind::StructInit { name, fields },
                        span: tok.span.merge(end),
                    })
                } else if self.check(&TokenKind::LParen) {
                    let (args, end) = self.parse_call_args()?;
                    Ok(Expr {
                        kind: ExprKind::Call {
                            callee: name,
                            args,
                            is_tool: false,
                        },
                        span: tok.span.merge(end),
                    })
                } else {
                    Ok(Expr {
                        kind: ExprKind::Ident(name),
                        span: tok.span,
                    })
                }
            }
            TokenKind::LBracket => {
                let start = self.advance().span;
                let mut items = Vec::new();
                while !self.check(&TokenKind::RBracket) && !self.check(&TokenKind::Eof) {
                    items.push(self.parse_expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                Ok(Expr {
                    kind: ExprKind::List(items),
                    span: start.merge(end),
                })
            }
            TokenKind::LParen => {
                let start = self.advance().span;
                let inner = self.parse_expr()?;
                let end = self.expect(&TokenKind::RParen, "')'")?.span;
                Ok(Expr {
                    kind: inner.kind,
                    span: start.merge(end),
                })
            }
            TokenKind::KwFlow => self.parse_lambda_expr(),
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E1010",
                    format!("期望表达式，但遇到了 {:?}", tok.kind),
                    tok.span,
                ));
                Err(())
            }
        }
    }

    fn looks_like_generic_args_before_call_or_init(&self) -> bool {
        if !self.check(&TokenKind::Lt) {
            return false;
        }
        let mut depth = 0usize;
        let mut idx = 0usize;
        loop {
            match &self.peek(idx).kind {
                TokenKind::Lt => depth += 1,
                TokenKind::Gt => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                    if depth == 0 {
                        let next = &self.peek(idx + 1).kind;
                        return matches!(next, TokenKind::LParen | TokenKind::LBrace);
                    }
                }
                TokenKind::Ident(_)
                | TokenKind::TyText
                | TokenKind::TyInt
                | TokenKind::TyFloat
                | TokenKind::TyBool
                | TokenKind::TyImage
                | TokenKind::TyFile
                | TokenKind::KwNull
                | TokenKind::Comma
                | TokenKind::Dot
                | TokenKind::LBracket
                | TokenKind::RBracket
                | TokenKind::Question => {}
                _ => return false,
            }
            idx += 1;
            if idx > 64 {
                return false;
            }
        }
    }

    fn skip_generic_type_args(&mut self) -> Result<Vec<TypeExpr>, ()> {
        self.expect(&TokenKind::Lt, "'《'")?;
        let mut args = Vec::new();
        while !self.check(&TokenKind::Gt) && !self.check(&TokenKind::Eof) {
            let (ty, _) = self.parse_type_expr()?;
            args.push(ty);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::Gt, "'》'")?;
        Ok(args)
    }

    fn parse_call_args(&mut self) -> Result<(Vec<CallArg>, Span), ()> {
        self.expect(&TokenKind::LParen, "'('")?;
        let mut args = Vec::new();
        while !self.check(&TokenKind::RParen) && !self.check(&TokenKind::Eof) {
            if matches!(self.current().kind, TokenKind::Ident(_))
                && self.peek(1).kind == TokenKind::Eq
            {
                let (name, nspan) = self.expect_ident("具名参数名")?;
                self.advance();
                let value = self.parse_expr()?;
                let span = nspan.merge(value.span);
                args.push(CallArg {
                    name: Some(name),
                    value,
                    span,
                });
            } else {
                let value = self.parse_expr()?;
                let span = value.span;
                args.push(CallArg {
                    name: None,
                    value,
                    span,
                });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.expect(&TokenKind::RParen, "')'")?.span;
        Ok((args, end))
    }

    /// 解析动态并发批处理：`并行 遍历 项 在 列表 [限流 N] ｛ ... ｝`
    /// 同时支持双变量 `并行 遍历 键，值 在 列表或映射 [限流 N] ｛ ... ｝`
    fn parse_select_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.advance().span; // 消耗上下文关键字 `选择`
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut recv_arms: Vec<(Expr, Option<String>, Vec<Stmt>, Span)> = Vec::new();
        let mut timeout_arm: Option<(Expr, Vec<Stmt>, Span)> = None;
        let mut default_arm: Option<(Vec<Stmt>, Span)> = None;
        let mut closed_arm: Option<(Vec<Stmt>, Span)> = None;

        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            self.eat(&TokenKind::Semi);
            self.eat(&TokenKind::Comma);
            if self.check(&TokenKind::RBrace) {
                break;
            }
            let arm_start = self.current().span;
            enum ArmKind {
                Recv(Expr, Option<String>),
                Timeout(Expr),
                Default,
                Closed,
            }
            let kind = match &self.current().kind {
                TokenKind::Ident(s) if s == "接收" => {
                    self.advance();
                    self.expect(&TokenKind::LParen, "'('")?;
                    let ch_expr = self.parse_expr()?;
                    self.expect(&TokenKind::RParen, "')'")?;
                    let bind = if matches!(&self.current().kind, TokenKind::Ident(w) if w == "作为") {
                        self.advance();
                        let (bname, _) = self.expect_ident("接收消息绑定变量名")?;
                        Some(bname)
                    } else {
                        None
                    };
                    ArmKind::Recv(ch_expr, bind)
                }
                TokenKind::Ident(s) if s == "超时" => {
                    self.advance();
                    self.expect(&TokenKind::LParen, "'('")?;
                    let ms_expr = self.parse_expr()?;
                    self.expect(&TokenKind::RParen, "')'")?;
                    ArmKind::Timeout(ms_expr)
                }
                TokenKind::Ident(s) if s == "已关闭" => {
                    self.advance();
                    ArmKind::Closed
                }
                TokenKind::Ident(s) if s == "默认" => {
                    self.advance();
                    ArmKind::Default
                }
                _ => {
                    let sp = self.current().span;
                    self.diagnostics.push(Diagnostic::error(
                        "E1016",
                        "选择分支期望 '接收（通道）[作为 变量]'、'超时（毫秒）'、'已关闭' 或 '默认'",
                        sp,
                    ));
                    return Err(());
                }
            };

            if !self.eat(&TokenKind::Arrow) {
                self.expect(&TokenKind::Colon, "':' 或 '->'")?;
            }
            let (body, arm_end) = if self.check(&TokenKind::LBrace) {
                self.parse_stmt_block()?
            } else {
                let st = self.parse_stmt()?;
                let sp = stmt_span(&st);
                (vec![st], sp)
            };
            let arm_span = arm_start.merge(arm_end);
            match kind {
                ArmKind::Recv(ch, bind) => recv_arms.push((ch, bind, body, arm_span)),
                ArmKind::Timeout(ms) => timeout_arm = Some((ms, body, arm_span)),
                ArmKind::Default => default_arm = Some((body, arm_span)),
                ArmKind::Closed => closed_arm = Some((body, arm_span)),
            }
            self.eat(&TokenKind::Comma);
            self.eat(&TokenKind::Semi);
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        let full_span = start.merge(end);

        // 脱糖为：
        //   __选果_<off> ＝ 选择通道（【通0，通1，...】，超时毫秒）
        //   __选索_<off> ＝ __选果_<off>【“索引”】
        //   若 __选索_<off> ＝＝ 0 ｛ ... ｝ 否则 若 ... 否则 ｛ ... ｝
        let suffix = start.start;
        let res_var = format!("__选果_{}", suffix);
        let idx_var = format!("__选索_{}", suffix);

        let ch_list = Expr {
            kind: ExprKind::List(recv_arms.iter().map(|(c, _, _, _)| c.clone()).collect()),
            span: full_span,
        };
        let timeout_expr = if default_arm.is_some() {
            Expr {
                kind: ExprKind::Int(0),
                span: full_span,
            }
        } else if let Some((ref ms, _, _)) = timeout_arm {
            ms.clone()
        } else {
            Expr {
                kind: ExprKind::Int(-1),
                span: full_span,
            }
        };

        let call_select = Expr {
            kind: ExprKind::Call {
                callee: "选择通道".to_string(),
                args: vec![
                    CallArg {
                        name: None,
                        value: ch_list,
                        span: full_span,
                    },
                    CallArg {
                        name: None,
                        value: timeout_expr,
                        span: full_span,
                    },
                ],
                is_tool: false,
            },
            span: full_span,
        };

        let res_ident = || Expr {
            kind: ExprKind::Ident(res_var.clone()),
            span: full_span,
        };
        let idx_ident = || Expr {
            kind: ExprKind::Ident(idx_var.clone()),
            span: full_span,
        };

        // 构造尾部兜底（超时 / 默认 / 已关闭）
        let fallback_body: Option<Vec<Stmt>> = match (closed_arm, default_arm.or_else(|| timeout_arm.map(|(_, b, s)| (b, s)))) {
            (Some((cb, _)), Some((tb, _))) => Some(vec![Stmt::If {
                cond: Expr {
                    kind: ExprKind::Binary {
                        op: BinOp::Eq,
                        left: Box::new(Expr {
                            kind: ExprKind::Index {
                                target: Box::new(res_ident()),
                                index: Box::new(Expr {
                                    kind: ExprKind::String("状态".to_string()),
                                    span: full_span,
                                }),
                            },
                            span: full_span,
                        }),
                        right: Box::new(Expr {
                            kind: ExprKind::String("已关闭".to_string()),
                            span: full_span,
                        }),
                    },
                    span: full_span,
                },
                then_body: cb,
                else_body: Some(tb),
                span: full_span,
            }]),
            (Some((cb, _)), None) => Some(vec![Stmt::If {
                cond: Expr {
                    kind: ExprKind::Binary {
                        op: BinOp::Eq,
                        left: Box::new(Expr {
                            kind: ExprKind::Index {
                                target: Box::new(res_ident()),
                                index: Box::new(Expr {
                                    kind: ExprKind::String("状态".to_string()),
                                    span: full_span,
                                }),
                            },
                            span: full_span,
                        }),
                        right: Box::new(Expr {
                            kind: ExprKind::String("已关闭".to_string()),
                            span: full_span,
                        }),
                    },
                    span: full_span,
                },
                then_body: cb,
                else_body: None,
                span: full_span,
            }]),
            (None, Some((tb, _))) => Some(tb),
            (None, None) => None,
        };

        let mut dispatch: Option<Vec<Stmt>> = fallback_body;
        for (i, (_, bind_opt, mut body, arm_sp)) in recv_arms.into_iter().enumerate().rev() {
            if let Some(bname) = bind_opt {
                body.insert(
                    0,
                    Stmt::Assign {
                        name: bname,
                        value: Expr {
                            kind: ExprKind::Index {
                                target: Box::new(res_ident()),
                                index: Box::new(Expr {
                                    kind: ExprKind::String("值".to_string()),
                                    span: arm_sp,
                                }),
                            },
                            span: arm_sp,
                        },
                        span: arm_sp,
                    },
                );
            }
            let branch = Stmt::If {
                cond: Expr {
                    kind: ExprKind::Binary {
                        op: BinOp::Eq,
                        left: Box::new(idx_ident()),
                        right: Box::new(Expr {
                            kind: ExprKind::Int(i as i64),
                            span: arm_sp,
                        }),
                    },
                    span: arm_sp,
                },
                then_body: body,
                else_body: dispatch,
                span: arm_sp,
            };
            dispatch = Some(vec![branch]);
        }

        let mut stmts = vec![
            Stmt::Assign {
                name: res_var.clone(),
                value: call_select,
                span: full_span,
            },
            Stmt::Assign {
                name: idx_var.clone(),
                value: Expr {
                    kind: ExprKind::Index {
                        target: Box::new(res_ident()),
                        index: Box::new(Expr {
                            kind: ExprKind::String("索引".to_string()),
                            span: full_span,
                        }),
                    },
                    span: full_span,
                },
                span: full_span,
            },
        ];
        if let Some(d) = dispatch {
            stmts.extend(d);
        }

        Ok(Stmt::If {
            cond: Expr {
                kind: ExprKind::Bool(true),
                span: full_span,
            },
            then_body: stmts,
            else_body: None,
            span: full_span,
        })
    }

    fn parse_parallel_for_expr(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::KwParallel, "'并行'")?.span;
        self.expect(&TokenKind::KwFor, "'遍历'")?;
        let (item, _) = self.expect_ident("并发遍历元素变量名")?;
        let val_item = if self.eat(&TokenKind::Comma) {
            let (v, _) = self.expect_ident("并发遍历值变量名")?;
            Some(v)
        } else {
            None
        };
        self.expect(&TokenKind::KwIn, "'在'")?;
        let iterable = self.parse_expr()?;
        let concurrency =
            if matches!(&self.current().kind, TokenKind::Ident(s) if s == "限流" || s == "并发")
            {
                self.advance();
                Some(Box::new(self.parse_expr()?))
            } else {
                None
            };
        let (body, end) = self.parse_stmt_block()?;
        Ok(Expr {
            kind: ExprKind::ParallelFor {
                item,
                val_item,
                iterable: Box::new(iterable),
                concurrency,
                body,
            },
            span: start.merge(end),
        })
    }

    fn is_typed_lambda_block(&self) -> bool {
        // 排除直接以 `映射 ｛ ... ｝` / `并行 遍历 ... ｛ ... ｝` 开头的单表达式 Lambda
        if matches!(self.peek(0).kind, TokenKind::KwParallel) {
            return false;
        }
        if matches!(&self.peek(0).kind, TokenKind::Ident(s) if s == "映射")
            && matches!(self.peek(1).kind, TokenKind::LBrace)
        {
            return false;
        }
        let mut idx = 0usize;
        let mut angle_depth = 0usize;
        let mut paren_depth = 0usize;
        while idx < 32 {
            match self.peek(idx).kind {
                TokenKind::LBrace if angle_depth == 0 && paren_depth == 0 => {
                    if idx == 0 {
                        return false;
                    }
                    // 若前面仅是 `结构名` 或 `模块.结构名` 且花括号内是 `{}` 或 `{ 字段: ... }`，则应解析为结构体构造表达式而非带返回类型的代码块闭包
                    let is_plain_ident_or_qual = (idx == 1
                        && matches!(self.peek(0).kind, TokenKind::Ident(_)))
                        || (idx == 3
                            && matches!(self.peek(0).kind, TokenKind::Ident(_))
                            && matches!(self.peek(1).kind, TokenKind::Dot)
                            && matches!(self.peek(2).kind, TokenKind::Ident(_)));
                    if is_plain_ident_or_qual {
                        let next1 = &self.peek(idx + 1).kind;
                        let next2 = &self.peek(idx + 2).kind;
                        if matches!(next1, TokenKind::RBrace)
                            || (matches!(next1, TokenKind::Ident(_))
                                && matches!(next2, TokenKind::Colon))
                        {
                            return false;
                        }
                    }
                    return true;
                }
                TokenKind::Ident(_)
                | TokenKind::TyText
                | TokenKind::TyInt
                | TokenKind::TyFloat
                | TokenKind::TyBool
                | TokenKind::TyImage
                | TokenKind::TyFile
                | TokenKind::KwNull
                | TokenKind::KwFlow
                | TokenKind::Dot
                | TokenKind::LBracket
                | TokenKind::RBracket
                | TokenKind::Question
                | TokenKind::Pipe
                | TokenKind::Arrow => {}
                TokenKind::Comma if angle_depth > 0 || paren_depth > 0 => {}
                TokenKind::Lt => angle_depth += 1,
                TokenKind::Gt if angle_depth > 0 => angle_depth -= 1,
                TokenKind::LParen => paren_depth += 1,
                TokenKind::RParen if paren_depth > 0 => paren_depth -= 1,
                _ => return false,
            }
            idx += 1;
        }
        false
    }

    fn parse_lambda_expr(&mut self) -> Result<Expr, ()> {
        let start = self.advance().span; // 消耗 `函数` / `流程`
        self.expect(&TokenKind::LParen, "'（'")?;
        let mut params = Vec::new();
        let mut param_types = Vec::new();
        while !self.check(&TokenKind::RParen) && !self.check(&TokenKind::Eof) {
            let (pname, _) = self.expect_ident("闭包参数名")?;
            let pty = if self.eat(&TokenKind::Colon) {
                Some(self.parse_type_expr()?.0)
            } else {
                None
            };
            params.push(pname);
            param_types.push(pty);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "'）'")?;
        // 写法 1：带显式返回类型的代码块闭包 `函数（项：整数）-》 整数 ｛ ... ｝`
        // 或单表达式简写 `函数（项）-》 表达式`
        if self.eat(&TokenKind::Arrow) {
            if self.is_typed_lambda_block() {
                let (ret_ty, _) = self.parse_type_expr()?;
                let (body, end) = self.parse_stmt_block()?;
                return Ok(Expr {
                    kind: ExprKind::Lambda {
                        params,
                        param_types,
                        ret_ty: Some(ret_ty),
                        body,
                    },
                    span: start.merge(end),
                });
            }
            let body_expr = self.parse_expr()?;
            let end = body_expr.span;
            return Ok(Expr {
                kind: ExprKind::Lambda {
                    params,
                    param_types,
                    ret_ty: None,
                    body: vec![Stmt::Return {
                        value: Some(body_expr),
                        span: end,
                    }],
                },
                span: start.merge(end),
            });
        }
        // 写法 2：代码块闭包 `函数（项）｛ ... ｝`
        let (body, end) = self.parse_stmt_block()?;
        Ok(Expr {
            kind: ExprKind::Lambda {
                params,
                param_types,
                ret_ty: None,
                body,
            },
            span: start.merge(end),
        })
    }
}

fn stmt_span(stmt: &Stmt) -> Span {
    match stmt {
        Stmt::Const { span, .. }
        | Stmt::Assign { span, .. }
        | Stmt::FieldAssign { span, .. }
        | Stmt::IndexAssign { span, .. }
        | Stmt::Throw { span, .. }
        | Stmt::TryCatch { span, .. }
        | Stmt::Match { span, .. }
        | Stmt::If { span, .. }
        | Stmt::SemanticIf { span, .. }
        | Stmt::ForIn { span, .. }
        | Stmt::While { span, .. }
        | Stmt::Break { span }
        | Stmt::Continue { span }
        | Stmt::Parallel { span, .. }
        | Stmt::Return { span, .. }
        | Stmt::Expr { span, .. } => *span,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_v02_constructs() {
        let src = r#"
        结构 项 ｛ 名称：文本，分数：整数 ｝
        流程 测试流程（列表：项【】）-》 文本 ｛
            样例 ＝ 项 ｛ 名称：“甲”，分数：10 ｝
            首项 ＝ 列表【0】
            总分 ＝ 0
            遍历 元素 在 列表 ｛
                总分 ＝ 总分 ＋ 元素。分数
                若 总分 》 50 ｛ 跳出 ｝
            ｝
            循环 最多 3次 ｛
                总分 ＝ 总分 ＋ 1
            ｝
            返回 样例。名称 ＋ 首项。名称
        ｝
        "#;
        let prog = parse(src).expect("pure Chinese syntax should parse cleanly");
        assert_eq!(prog.decls.len(), 2);
    }
}
