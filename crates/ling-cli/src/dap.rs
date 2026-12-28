use ling_ast::*;
use ling_parser::parse_file_with_imports;
use ling_rt::LingVal;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// 零依赖标准 Debug Adapter Protocol (DAP) 调试适配器（支持 VS Code 断点、单步、栈帧、变量检查与表达式求值）
pub fn run_dap_server() {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut writer = stdout.lock();
    run_dap_loop(&mut reader, &mut writer);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepMode {
    Continue,
    StepIn,
    StepOver(usize),
    StepOut(usize),
}

#[derive(Debug, Clone)]
struct DebugFrame {
    id: usize,
    name: String,
    file: String,
    line: usize,
    locals: HashMap<String, LingVal>,
}

enum FlowSignal {
    None,
    Return(LingVal),
    Break,
    Continue,
    Throw(String),
    Terminated,
}

struct DapSession<'a, R: BufRead, W: Write> {
    reader: &'a mut R,
    writer: &'a mut W,
    seq: usize,
    program_path: String,
    source_text: String,
    flows: HashMap<String, FlowDecl>,
    methods: HashMap<(String, String), FlowDecl>,
    enum_variants: HashMap<String, String>,
    consts: HashMap<String, LingVal>,
    breakpoints: HashSet<usize>,
    stop_on_entry: bool,
    step_mode: StepMode,
    frames: Vec<DebugFrame>,
    next_frame_id: usize,
    terminated: bool,
}

impl<'a, R: BufRead, W: Write> DapSession<'a, R, W> {
    fn new(reader: &'a mut R, writer: &'a mut W) -> Self {
        Self {
            reader,
            writer,
            seq: 1,
            program_path: String::new(),
            source_text: String::new(),
            flows: HashMap::new(),
            methods: HashMap::new(),
            enum_variants: HashMap::new(),
            consts: HashMap::new(),
            breakpoints: HashSet::new(),
            stop_on_entry: false,
            step_mode: StepMode::Continue,
            frames: Vec::new(),
            next_frame_id: 1,
            terminated: false,
        }
    }

    fn send_msg(&mut self, mut msg: Value) {
        if let Some(obj) = msg.as_object_mut() {
            obj.insert("seq".into(), json!(self.seq));
            self.seq += 1;
        }
        let body = msg.to_string();
        let _ = write!(self.writer, "Content-Length: {}\r\n\r\n{}", body.len(), body);
        let _ = self.writer.flush();
    }

    fn send_response(&mut self, req: &Value, success: bool, body: Value, message: Option<&str>) {
        let mut resp = json!({
            "type": "response",
            "request_seq": req["seq"].as_u64().unwrap_or(0),
            "success": success,
            "command": req["command"].as_str().unwrap_or(""),
            "body": body,
        });
        if let Some(m) = message {
            resp["message"] = json!(m);
        }
        self.send_msg(resp);
    }

    fn send_event(&mut self, event: &str, body: Value) {
        self.send_msg(json!({
            "type": "event",
            "event": event,
            "body": body,
        }));
    }

    fn send_output(&mut self, text: &str) {
        self.send_event(
            "output",
            json!({
                "category": "stdout",
                "output": format!("{}\n", text),
            }),
        );
    }

    fn offset_to_line(&self, offset: usize) -> usize {
        let mut line = 1usize;
        let bound = offset.min(self.source_text.len());
        for &b in &self.source_text.as_bytes()[..bound] {
            if b == b'\n' {
                line += 1;
            }
        }
        line
    }

    fn load_program(&mut self, path_str: &str) -> Result<String, String> {
        let path = PathBuf::from(path_str);
        let (prog, src) = parse_file_with_imports(&path).map_err(|diags| {
            let mut s = String::new();
            for d in diags {
                s.push_str(&format!("[{}] {}\n", d.code, d.message));
            }
            s
        })?;
        self.program_path = path.to_string_lossy().to_string();
        self.source_text = src;
        self.flows.clear();
        self.methods.clear();
        self.enum_variants.clear();
        self.consts.clear();

        let mut first_flow: Option<String> = None;
        let mut main_flow: Option<String> = None;
        let mut pending_consts: Vec<ConstDecl> = Vec::new();
        let mut traits: HashMap<String, TraitDecl> = HashMap::new();
        let mut trait_impl_targets: Vec<(String, String)> = Vec::new();
        for decl in prog.decls {
            match decl {
                TopDecl::Flow(f) => {
                    if f.name == "主流程" {
                        main_flow = Some(f.name.clone());
                    }
                    if first_flow.is_none() && !f.name.starts_with("__") {
                        first_flow = Some(f.name.clone());
                    }
                    self.flows.insert(f.name.clone(), f);
                }
                TopDecl::Trait(tr) => {
                    traits.insert(tr.name.clone(), tr);
                }
                TopDecl::Impl(im) => {
                    if let Some(tr_name) = im.trait_name {
                        trait_impl_targets.push((im.target.clone(), tr_name));
                    }
                    for m in im.methods {
                        self.methods.insert((im.target.clone(), m.name.clone()), m);
                    }
                }
                TopDecl::TypeAlias(ta) => {
                    if let TypeExpr::EnumVariants(vars) = ta.ty {
                        for v in vars {
                            self.enum_variants.insert(v.name.clone(), ta.name.clone());
                            self.enum_variants
                                .insert(format!("{}.{}", ta.name, v.name), ta.name.clone());
                        }
                    }
                }
                TopDecl::Const(c) => {
                    pending_consts.push(c);
                }
                _ => {}
            }
        }
        // 为实现接口但未覆写的类型补充接口默认方法
        for (target, tr_name) in trait_impl_targets {
            if let Some(tr) = traits.get(&tr_name) {
                for tm in &tr.methods {
                    if let Some(ref def_body) = tm.default_body {
                        self.methods
                            .entry((target.clone(), tm.name.clone()))
                            .or_insert_with(|| FlowDecl {
                                name: tm.name.clone(),
                                type_params: Vec::new(),
                                type_bounds: Vec::new(),
                                is_private: false,
                                doc: tm.doc.clone(),
                                params: tm.params.clone(),
                                ret_ty: tm.ret_ty.clone(),
                                body: def_body.clone(),
                                span: tm.span,
                            });
                    }
                }
            }
        }
        for c in pending_consts {
            let val = self.eval_expr(&c.value);
            self.consts.insert(c.name, val);
        }
        main_flow
            .or(first_flow)
            .ok_or_else(|| "文件中没有可调试的 `流程` / `函数`".to_string())
    }

    fn wait_while_paused(&mut self, reason: &str, line: usize) {
        self.send_event(
            "stopped",
            json!({
                "reason": reason,
                "threadId": 1,
                "allThreadsStopped": true,
                "description": format!("暂停在第 {} 行 ({})", line, reason),
            }),
        );

        while let Some(req) = read_dap_message(self.reader) {
            let cmd = req["command"].as_str().unwrap_or("");
            match cmd {
                "threads" => {
                    self.send_response(
                        &req,
                        true,
                        json!({ "threads": [{ "id": 1, "name": "灵语主线程" }] }),
                        None,
                    );
                }
                "stackTrace" => {
                    let sf: Vec<Value> = self
                        .frames
                        .iter()
                        .rev()
                        .map(|f| {
                            json!({
                                "id": f.id,
                                "name": f.name,
                                "line": f.line,
                                "column": 1,
                                "source": {
                                    "name": Path::new(&f.file).file_name().and_then(|s| s.to_str()).unwrap_or("main.ling"),
                                    "path": f.file,
                                }
                            })
                        })
                        .collect();
                    let total = sf.len();
                    self.send_response(
                        &req,
                        true,
                        json!({ "stackFrames": sf, "totalFrames": total }),
                        None,
                    );
                }
                "scopes" => {
                    let frame_id = req["arguments"]["frameId"].as_u64().unwrap_or(1) as usize;
                    self.send_response(
                        &req,
                        true,
                        json!({
                            "scopes": [{
                                "name": "局部变量",
                                "variablesReference": frame_id,
                                "expensive": false
                            }]
                        }),
                        None,
                    );
                }
                "variables" => {
                    let var_ref =
                        req["arguments"]["variablesReference"].as_u64().unwrap_or(1) as usize;
                    let mut vars_json = Vec::new();
                    if let Some(frame) = self.frames.iter().find(|f| f.id == var_ref) {
                        let mut keys: Vec<&String> = frame.locals.keys().collect();
                        keys.sort();
                        for k in keys {
                            let val = &frame.locals[k];
                            vars_json.push(json!({
                                "name": k,
                                "value": val.to_display_string(),
                                "type": ling_val_type_zh(val),
                                "variablesReference": 0,
                            }));
                        }
                    }
                    self.send_response(&req, true, json!({ "variables": vars_json }), None);
                }
                "evaluate" => {
                    let expr_str = req["arguments"]["expression"].as_str().unwrap_or("");
                    let result = self.eval_debug_expression(expr_str);
                    self.send_response(
                        &req,
                        true,
                        json!({
                            "result": result.to_display_string(),
                            "type": ling_val_type_zh(&result),
                            "variablesReference": 0,
                        }),
                        None,
                    );
                }
                "setBreakpoints" => {
                    self.handle_set_breakpoints(&req);
                }
                "continue" => {
                    self.step_mode = StepMode::Continue;
                    self.send_response(&req, true, json!({ "allThreadsContinued": true }), None);
                    break;
                }
                "next" => {
                    self.step_mode = StepMode::StepOver(self.frames.len());
                    self.send_response(&req, true, json!({}), None);
                    break;
                }
                "stepIn" => {
                    self.step_mode = StepMode::StepIn;
                    self.send_response(&req, true, json!({}), None);
                    break;
                }
                "stepOut" => {
                    self.step_mode = StepMode::StepOut(self.frames.len().saturating_sub(1));
                    self.send_response(&req, true, json!({}), None);
                    break;
                }
                "disconnect" | "terminate" => {
                    self.terminated = true;
                    self.send_response(&req, true, json!({}), None);
                    break;
                }
                _ => {
                    self.send_response(&req, true, json!({}), None);
                }
            }
        }
    }

    fn handle_set_breakpoints(&mut self, req: &Value) {
        let req_path = req["arguments"]["source"]["path"].as_str().unwrap_or("");
        let matches_program = req_path.is_empty()
            || self.program_path.is_empty()
            || normalize_path_cmp(req_path) == normalize_path_cmp(&self.program_path);
        let mut verified = Vec::new();
        if matches_program {
            self.breakpoints.clear();
            if let Some(arr) = req["arguments"]["breakpoints"].as_array() {
                for bp in arr {
                    if let Some(line) = bp["line"].as_u64() {
                        self.breakpoints.insert(line as usize);
                        verified.push(json!({ "verified": true, "line": line }));
                    }
                }
            }
        } else if let Some(arr) = req["arguments"]["breakpoints"].as_array() {
            for bp in arr {
                if let Some(line) = bp["line"].as_u64() {
                    verified.push(json!({ "verified": false, "line": line }));
                }
            }
        }
        self.send_response(&req, true, json!({ "breakpoints": verified }), None);
    }

    fn maybe_pause_at(&mut self, span_start: usize) {
        if self.terminated {
            return;
        }
        let line = self.offset_to_line(span_start);
        if let Some(top) = self.frames.last_mut() {
            top.line = line;
        }
        let depth = self.frames.len();
        let reason = if self.stop_on_entry {
            self.stop_on_entry = false;
            Some("entry")
        } else if self.breakpoints.contains(&line) {
            Some("breakpoint")
        } else {
            match self.step_mode {
                StepMode::StepIn => Some("step"),
                StepMode::StepOver(d) if depth <= d => Some("step"),
                StepMode::StepOut(d) if depth <= d => Some("step"),
                _ => None,
            }
        };
        if let Some(r) = reason {
            self.wait_while_paused(r, line);
        }
    }

    fn eval_debug_expression(&mut self, expr_str: &str) -> LingVal {
        let trimmed = expr_str.trim();
        if let Some(top) = self.frames.last() {
            if let Some(v) = top.locals.get(trimmed) {
                return v.clone();
            }
        }
        let wrapped = format!("流程 __dbg（）｛ 返回 {} ｝", trimmed);
        if let Ok(prog) = ling_parser::parse(&wrapped) {
            if let Some(TopDecl::Flow(f)) = prog.decls.first() {
                if let Some(Stmt::Return { value: Some(e), .. }) = f.body.first() {
                    return self.eval_expr(e);
                }
            }
        }
        LingVal::str(format!("<无法求值: {}>", trimmed))
    }

    fn call_flow(&mut self, name: &str, args: Vec<LingVal>) -> LingVal {
        let Some(fdecl) = self.flows.get(name).cloned() else {
            return LingVal::Null;
        };
        self.call_flow_decl(&fdecl, args)
    }

    fn call_flow_decl(&mut self, fdecl: &FlowDecl, args: Vec<LingVal>) -> LingVal {
        let mut locals = self.consts.clone();
        for (idx, p) in fdecl.params.iter().enumerate() {
            let val = if let Some(v) = args.get(idx) {
                v.clone()
            } else if let Some(def) = &p.default {
                self.eval_expr(def)
            } else {
                LingVal::Null
            };
            locals.insert(p.name.clone(), val);
        }
        let fid = self.next_frame_id;
        self.next_frame_id += 1;
        let line = self.offset_to_line(fdecl.span.start);
        self.frames.push(DebugFrame {
            id: fid,
            name: fdecl.name.clone(),
            file: self.program_path.clone(),
            line,
            locals,
        });

        let sig = self.exec_stmts(&fdecl.body);
        self.frames.pop();
        match sig {
            FlowSignal::Return(v) => v,
            _ => LingVal::Null,
        }
    }

    fn exec_stmts(&mut self, stmts: &[Stmt]) -> FlowSignal {
        for stmt in stmts {
            if self.terminated {
                return FlowSignal::Terminated;
            }
            self.maybe_pause_at(stmt_start_offset(stmt));
            if self.terminated {
                return FlowSignal::Terminated;
            }
            match stmt {
                Stmt::Const { name, value, .. } | Stmt::Assign { name, value, .. } => {
                    let v = self.eval_expr(value);
                    if let Some(top) = self.frames.last_mut() {
                        top.locals.insert(name.clone(), v);
                    }
                }
                Stmt::FieldAssign {
                    target,
                    field,
                    value,
                    ..
                } => {
                    let v = self.eval_expr(value);
                    if let ExprKind::Ident(var) = &target.kind {
                        if let Some(top) = self.frames.last_mut() {
                            if let Some(LingVal::Struct { fields, .. }) = top.locals.get_mut(var) {
                                fields.insert(field.clone(), v);
                            }
                        }
                    }
                }
                Stmt::IndexAssign {
                    target,
                    index,
                    value,
                    ..
                } => {
                    let idx_v = self.eval_expr(index);
                    let val = self.eval_expr(value);
                    if let ExprKind::Ident(var) = &target.kind {
                        if let Some(top) = self.frames.last_mut() {
                            match (top.locals.get_mut(var), idx_v) {
                                (Some(LingVal::List(l)), LingVal::Int(i))
                                    if i >= 0 && (i as usize) < l.len() =>
                                {
                                    l[i as usize] = val;
                                }
                                (Some(LingVal::Map(m)), k) => {
                                    m.insert(k.to_display_string(), val);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    if self.eval_expr(cond).is_truthy() {
                        let s = self.exec_stmts(then_body);
                        if !matches!(s, FlowSignal::None) {
                            return s;
                        }
                    } else if let Some(eb) = else_body {
                        let s = self.exec_stmts(eb);
                        if !matches!(s, FlowSignal::None) {
                            return s;
                        }
                    }
                }
                Stmt::While {
                    cond,
                    max_iters,
                    body,
                    ..
                } => {
                    let mut count = 0i64;
                    while self.eval_expr(cond).is_truthy() {
                        if let Some(max) = max_iters {
                            if count >= *max {
                                break;
                            }
                        }
                        count += 1;
                        match self.exec_stmts(body) {
                            FlowSignal::None | FlowSignal::Continue => {}
                            FlowSignal::Break => break,
                            other => return other,
                        }
                    }
                }
                Stmt::ForIn {
                    item,
                    val_item,
                    iterable,
                    body,
                    ..
                } => {
                    let iter_v = self.eval_expr(iterable);
                    let pairs: Vec<(LingVal, Option<LingVal>)> = match iter_v {
                        LingVal::List(l) => l
                            .into_iter()
                            .enumerate()
                            .map(|(i, x)| {
                                if val_item.is_some() {
                                    (LingVal::Int(i as i64), Some(x))
                                } else {
                                    (x, None)
                                }
                            })
                            .collect(),
                        LingVal::Map(m) => m
                            .into_iter()
                            .map(|(k, v)| (LingVal::str(k), Some(v)))
                            .collect(),
                        _ => Vec::new(),
                    };
                    for (k, v_opt) in pairs {
                        if let Some(top) = self.frames.last_mut() {
                            top.locals.insert(item.clone(), k);
                            if let (Some(vn), Some(vv)) = (val_item, v_opt) {
                                top.locals.insert(vn.clone(), vv);
                            }
                        }
                        match self.exec_stmts(body) {
                            FlowSignal::None | FlowSignal::Continue => {}
                            FlowSignal::Break => break,
                            other => return other,
                        }
                    }
                }
                Stmt::Match { target, arms, .. } => {
                    let tgt = self.eval_expr(target);
                    for arm in arms {
                        let matched_binds: Option<Vec<(String, LingVal)>> = match &arm.pattern {
                            None => Some(Vec::new()),
                            Some(pat) => {
                                let mut found = None;
                                for p in std::iter::once(pat).chain(arm.or_patterns.iter()) {
                                    if let Some(binds) = self.try_match_pattern(&tgt, p, false) {
                                        found = Some(binds);
                                        break;
                                    }
                                }
                                found
                            }
                        };
                        if let Some(binds) = matched_binds {
                            let mut saved: Vec<(String, Option<LingVal>)> = Vec::new();
                            if let Some(top) = self.frames.last_mut() {
                                for (k, v) in binds {
                                    let prev = top.locals.insert(k.clone(), v);
                                    saved.push((k, prev));
                                }
                            }
                            let guard_ok = match &arm.guard {
                                Some(g) => self.eval_expr(g).is_truthy(),
                                None => true,
                            };
                            if !guard_ok {
                                if let Some(top) = self.frames.last_mut() {
                                    for (k, prev) in saved {
                                        if let Some(old_v) = prev {
                                            top.locals.insert(k, old_v);
                                        } else {
                                            top.locals.remove(&k);
                                        }
                                    }
                                }
                                continue;
                            }
                            let sig = self.exec_stmts(&arm.body);
                            if !matches!(sig, FlowSignal::None) {
                                return sig;
                            }
                            break;
                        }
                    }
                }
                Stmt::Throw { value, .. } => {
                    let v = self.eval_expr(value);
                    return FlowSignal::Throw(v.to_display_string());
                }
                Stmt::TryCatch {
                    try_body,
                    err_var,
                    catch_body,
                    ..
                } => match self.exec_stmts(try_body) {
                    FlowSignal::None => {}
                    FlowSignal::Throw(err) => {
                        if let Some(top) = self.frames.last_mut() {
                            top.locals.insert(err_var.clone(), LingVal::str(err));
                        }
                        let s = self.exec_stmts(catch_body);
                        if !matches!(s, FlowSignal::None) {
                            return s;
                        }
                    }
                    other => return other,
                },
                Stmt::Break { .. } => return FlowSignal::Break,
                Stmt::Continue { .. } => return FlowSignal::Continue,
                Stmt::Return { value, .. } => {
                    let v = value
                        .as_ref()
                        .map(|e| self.eval_expr(e))
                        .unwrap_or(LingVal::Null);
                    return FlowSignal::Return(v);
                }
                Stmt::Expr { expr, .. } => {
                    self.eval_expr(expr);
                }
                _ => {}
            }
        }
        FlowSignal::None
    }

    fn try_match_pattern(
        &mut self,
        tgt: &LingVal,
        pat: &Expr,
        allow_bind_ident: bool,
    ) -> Option<Vec<(String, LingVal)>> {
        // 1. 范围模式 `start。。end` / `start。。＝end`
        if let ExprKind::Range {
            start,
            end,
            inclusive,
        } = &pat.kind
        {
            let sv = self.eval_expr(start);
            let ev = self.eval_expr(end);
            if let (LingVal::Int(t), LingVal::Int(s), LingVal::Int(e)) = (tgt, sv, ev) {
                let ok = if *inclusive {
                    *t >= s && *t <= e
                } else {
                    *t >= s && *t < e
                };
                return if ok { Some(Vec::new()) } else { None };
            }
            return None;
        }
        // 2. ADT 带载荷变体递归解构（支持嵌套 ADT 与字面量）
        if let ExprKind::Call { callee, args, .. } = &pat.kind {
            if self.enum_variants.contains_key(callee) {
                let LingVal::Enum {
                    variant, fields, ..
                } = tgt
                else {
                    return None;
                };
                let short = callee.rsplit_once('.').map(|(_, v)| v).unwrap_or(callee);
                if short != variant {
                    return None;
                }
                let mut binds = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    let fval = fields.get(i).cloned().unwrap_or(LingVal::Null);
                    let sub = self.try_match_pattern(&fval, &a.value, true)?;
                    binds.extend(sub);
                }
                return Some(binds);
            }
        }
        // 3. 无载荷 ADT 变体或嵌套绑定变量/通配符
        if let ExprKind::Ident(v) = &pat.kind {
            if v == "_" {
                return Some(Vec::new());
            }
            if self.enum_variants.contains_key(v) {
                return match tgt {
                    LingVal::Enum { variant, .. } if variant == v => Some(Vec::new()),
                    _ => None,
                };
            }
            if allow_bind_ident {
                return Some(vec![(v.clone(), tgt.clone())]);
            }
        }
        if let ExprKind::FieldAccess { object, field } = &pat.kind {
            if let ExprKind::Ident(e) = &object.kind {
                let qual = format!("{}.{}", e, field);
                if self.enum_variants.contains_key(&qual) {
                    return match tgt {
                        LingVal::Enum { variant, .. } if variant == field => Some(Vec::new()),
                        _ => None,
                    };
                }
            }
        }
        // 4. 普通值/字面量相等匹配
        let pv = self.eval_expr(pat);
        if *tgt == pv {
            Some(Vec::new())
        } else {
            None
        }
    }

    fn eval_expr(&mut self, expr: &Expr) -> LingVal {
        match &expr.kind {
            ExprKind::Int(i) => LingVal::Int(*i),
            ExprKind::Float(f) => LingVal::Float(*f),
            ExprKind::Bool(b) => LingVal::Bool(*b),
            ExprKind::Null => LingVal::Null,
            ExprKind::String(s) => LingVal::str(s.as_str()),
            ExprKind::Ident(n) => {
                if let Some(top) = self.frames.last() {
                    if let Some(v) = top.locals.get(n) {
                        return v.clone();
                    }
                }
                if let Some(tname) = self.enum_variants.get(n) {
                    return LingVal::Enum {
                        type_name: tname.as_str().into(),
                        variant: n.as_str().into(),
                        fields: Default::default(),
                    };
                }
                LingVal::Null
            }
            ExprKind::List(items) => {
                LingVal::List(items.iter().map(|e| self.eval_expr(e)).collect())
            }
            ExprKind::MapInit(pairs) => {
                let mut m = HashMap::new();
                for (k, v) in pairs {
                    let kv = self.eval_expr(k).to_display_string();
                    let vv = self.eval_expr(v);
                    m.insert(kv, vv);
                }
                LingVal::map(m)
            }
            ExprKind::StructInit { name, fields } => {
                let mut map = HashMap::new();
                for (k, v) in fields {
                    map.insert(k.clone(), self.eval_expr(v));
                }
                LingVal::Struct {
                    name: name.as_str().into(),
                    fields: map.into(),
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s = match self.eval_expr(start) {
                    LingVal::Int(i) => i,
                    _ => 0,
                };
                let e = match self.eval_expr(end) {
                    LingVal::Int(i) => i,
                    _ => 0,
                };
                if *inclusive {
                    LingVal::List((s..=e).map(LingVal::Int).collect())
                } else {
                    LingVal::List((s..e).map(LingVal::Int).collect())
                }
            }
            ExprKind::FieldAccess { object, field }
            | ExprKind::OptionalFieldAccess { object, field } => {
                if let ExprKind::Ident(e) = &object.kind {
                    let qual = format!("{}.{}", e, field);
                    if let Some(tname) = self.enum_variants.get(&qual) {
                        return LingVal::Enum {
                            type_name: tname.as_str().into(),
                            variant: field.as_str().into(),
                            fields: Default::default(),
                        };
                    }
                }
                match self.eval_expr(object) {
                    LingVal::Struct { fields, .. } => {
                        fields.get(field).cloned().unwrap_or(LingVal::Null)
                    }
                    LingVal::Map(m) => m.get(field).cloned().unwrap_or(LingVal::Null),
                    _ => LingVal::Null,
                }
            }
            ExprKind::TryPropagate { expr: inner } => {
                let v = self.eval_expr(inner);
                match v {
                    LingVal::Enum { ref variant, ref fields, .. } if variant.as_ref() == "成功" => {
                        fields.first().cloned().unwrap_or(LingVal::Null)
                    }
                    other => other,
                }
            }
            ExprKind::Index { target, index } => {
                let tv = self.eval_expr(target);
                let iv = self.eval_expr(index);
                match (tv, iv) {
                    (LingVal::List(l), LingVal::Int(i)) => {
                        let norm = if i < 0 { l.len() as i64 + i } else { i };
                        if norm >= 0 {
                            l.get(norm as usize).cloned().unwrap_or(LingVal::Null)
                        } else {
                            LingVal::Null
                        }
                    }
                    (LingVal::Map(m), k) => m
                        .get(&k.to_display_string())
                        .cloned()
                        .unwrap_or(LingVal::Null),
                    _ => LingVal::Null,
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                let v = self.eval_expr(inner);
                match op {
                    UnaryOp::Neg => match v {
                        LingVal::Int(i) => LingVal::Int(-i),
                        LingVal::Float(f) => LingVal::Float(-f),
                        _ => LingVal::Null,
                    },
                    UnaryOp::Not => LingVal::Bool(!v.is_truthy()),
                    UnaryOp::BitNot => match v {
                        LingVal::Int(i) => LingVal::Int(!i),
                        _ => LingVal::Null,
                    },
                }
            }
            ExprKind::Binary { op, left, right } => {
                let l = self.eval_expr(left);
                match op {
                    BinOp::And => {
                        return if !l.is_truthy() {
                            LingVal::Bool(false)
                        } else {
                            LingVal::Bool(self.eval_expr(right).is_truthy())
                        };
                    }
                    BinOp::Or => {
                        return if l.is_truthy() {
                            LingVal::Bool(true)
                        } else {
                            LingVal::Bool(self.eval_expr(right).is_truthy())
                        };
                    }
                    BinOp::Coalesce => {
                        return if matches!(l, LingVal::Null) {
                            self.eval_expr(right)
                        } else {
                            l
                        };
                    }
                    _ => {}
                }
                let r = self.eval_expr(right);
                eval_binary_val(*op, l, r)
            }
            ExprKind::Call { callee, args, .. } => {
                if callee == "写字节" && args.len() >= 3 {
                    let idx = match self.eval_expr(&args[1].value) {
                        LingVal::Int(i) => i,
                        _ => -1,
                    };
                    let bv = match self.eval_expr(&args[2].value) {
                        LingVal::Int(i) => i & 0xFF,
                        _ => 0,
                    };
                    if let ExprKind::Ident(var_name) = &args[0].value.kind {
                        if let Some(top) = self.frames.last_mut() {
                            if let Some(LingVal::List(items)) = top.locals.get_mut(var_name) {
                                if idx >= 0 && (idx as u64) < (items.len() as u64) {
                                    items[idx as usize] = LingVal::Int(bv);
                                    return LingVal::Bool(true);
                                }
                            }
                        }
                        return LingVal::Bool(false);
                    }
                }
                let vals: Vec<LingVal> = args.iter().map(|a| self.eval_expr(&a.value)).collect();
                self.eval_call(callee, vals)
            }
            ExprKind::MethodCall {
                object,
                method,
                args,
            } => {
                let obj = self.eval_expr(object);
                let vals: Vec<LingVal> = args.iter().map(|a| self.eval_expr(&a.value)).collect();
                self.eval_method_call(obj, method, vals)
            }
            ExprKind::Pipe {
                input,
                callee,
                extra_args,
            } => {
                let mut vals = vec![self.eval_expr(input)];
                for a in extra_args {
                    vals.push(self.eval_expr(&a.value));
                }
                self.eval_call(callee, vals)
            }
            _ => LingVal::Null,
        }
    }

    fn eval_method_call(&mut self, obj: LingVal, method: &str, args: Vec<LingVal>) -> LingVal {
        let tname = match &obj {
            LingVal::Struct { name, .. } => Some(name.clone()),
            LingVal::Enum { type_name, .. } => Some(type_name.clone()),
            _ => None,
        };
        if let Some(tn) = tname {
            if let Some(mdecl) = self.methods.get(&(tn.to_string(), method.to_string())).cloned() {
                let mut full = Vec::with_capacity(1 + args.len());
                full.push(obj);
                full.extend(args);
                return self.call_flow_decl(&mdecl, full);
            }
        }
        match (obj, method) {
            (LingVal::Str(s), "长度") => LingVal::Int(s.chars().count() as i64),
            (LingVal::Str(s), "转大写") => LingVal::str(s.to_uppercase()),
            (LingVal::Str(s), "转小写") => LingVal::str(s.to_lowercase()),
            (LingVal::List(l), "长度") => LingVal::Int(l.len() as i64),
            _ => LingVal::Null,
        }
    }

    fn eval_call(&mut self, callee: &str, args: Vec<LingVal>) -> LingVal {
        if let Some(tname) = self.enum_variants.get(callee).cloned() {
            let short = callee
                .rsplit_once('.')
                .map(|(_, v)| v)
                .unwrap_or(callee)
                .to_string();
            return LingVal::Enum {
                type_name: tname.into(),
                variant: short.into(),
                fields: args.into(),
            };
        }
        if let Some((recv, method)) = callee.split_once('.') {
            if let Some(obj) = self.frames.last().and_then(|f| f.locals.get(recv)).cloned() {
                return self.eval_method_call(obj, method, args);
            }
        }
        if self.flows.contains_key(callee) {
            return self.call_flow(callee, args);
        }
        match callee {
            "打印" => {
                let msg = args
                    .iter()
                    .map(|a| a.to_display_string())
                    .collect::<Vec<_>>()
                    .join(" ");
                self.send_output(&msg);
                LingVal::str(msg)
            }
            "转文本" => LingVal::str(
                args.first()
                    .map(|v| v.to_display_string())
                    .unwrap_or_default(),
            ),
            "长度" => match args.first() {
                Some(LingVal::Str(s)) => LingVal::Int(s.chars().count() as i64),
                Some(LingVal::List(l)) => LingVal::Int(l.len() as i64),
                Some(LingVal::Map(m)) => LingVal::Int(m.len() as i64),
                _ => LingVal::Int(0),
            },
            "左移" => match (args.first(), args.get(1)) {
                (Some(LingVal::Int(a)), Some(LingVal::Int(b))) => {
                    if !(0..64).contains(b) {
                        LingVal::Int(0)
                    } else {
                        LingVal::Int(a.wrapping_shl(*b as u32))
                    }
                }
                _ => LingVal::Int(0),
            },
            "右移" => match (args.first(), args.get(1)) {
                (Some(LingVal::Int(a)), Some(LingVal::Int(b))) => {
                    if *b < 0 {
                        LingVal::Int(0)
                    } else if *b >= 64 {
                        LingVal::Int(if *a < 0 { -1 } else { 0 })
                    } else {
                        LingVal::Int(a.wrapping_shr(*b as u32))
                    }
                }
                _ => LingVal::Int(0),
            },
            "位与" => match (args.first(), args.get(1)) {
                (Some(LingVal::Int(a)), Some(LingVal::Int(b))) => LingVal::Int(a & b),
                _ => LingVal::Int(0),
            },
            "位或" => match (args.first(), args.get(1)) {
                (Some(LingVal::Int(a)), Some(LingVal::Int(b))) => LingVal::Int(a | b),
                _ => LingVal::Int(0),
            },
            "位异或" => match (args.first(), args.get(1)) {
                (Some(LingVal::Int(a)), Some(LingVal::Int(b))) => LingVal::Int(a ^ b),
                _ => LingVal::Int(0),
            },
            "位非" => match args.first() {
                Some(LingVal::Int(a)) => LingVal::Int(!a),
                _ => LingVal::Int(0),
            },
            "建字节集" => {
                let len = match args.first() {
                    Some(LingVal::Int(i)) => (*i).clamp(0, 64 * 1024 * 1024) as usize,
                    _ => 0,
                };
                let fill = match args.get(1) {
                    Some(LingVal::Int(i)) => *i & 0xFF,
                    _ => 0,
                };
                LingVal::List(vec![LingVal::Int(fill); len].into())
            }
            "文本转字节" => {
                let s = args
                    .first()
                    .map(|v| v.to_display_string())
                    .unwrap_or_default();
                LingVal::List(
                    s.as_bytes()
                        .iter()
                        .map(|&b| LingVal::Int(b as i64))
                        .collect(),
                )
            }
            "字节转文本" => {
                let raw: Vec<u8> = match args.first() {
                    Some(LingVal::List(items)) => items
                        .iter()
                        .map(|v| match v {
                            LingVal::Int(i) => (*i & 0xFF) as u8,
                            _ => 0,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                LingVal::str(String::from_utf8_lossy(&raw).into_owned())
            }
            "字节长度" => match args.first() {
                Some(LingVal::List(items)) => LingVal::Int(items.len() as i64),
                Some(LingVal::Str(s)) => LingVal::Int(s.len() as i64),
                _ => LingVal::Int(0),
            },
            "读字节" => match (args.first(), args.get(1)) {
                (Some(LingVal::List(items)), Some(LingVal::Int(idx)))
                    if *idx >= 0 && (*idx as u64) < (items.len() as u64) =>
                {
                    match &items[*idx as usize] {
                        LingVal::Int(v) => LingVal::Int(*v & 0xFF),
                        _ => LingVal::Int(0),
                    }
                }
                _ => LingVal::Int(-1),
            },
            "字节切片" => match args.first() {
                Some(LingVal::List(items)) => {
                    let len = items.len() as i64;
                    let raw_s = match args.get(1) {
                        Some(LingVal::Int(i)) => *i,
                        _ => 0,
                    };
                    let raw_e = match args.get(2) {
                        Some(LingVal::Int(i)) => *i,
                        _ => len,
                    };
                    let ns = if raw_s < 0 { len + raw_s } else { raw_s }.clamp(0, len);
                    let ne = if raw_e < 0 { len + raw_e } else { raw_e }.clamp(ns, len);
                    LingVal::List(items[ns as usize..ne as usize].to_vec().into())
                }
                _ => LingVal::List(Default::default()),
            },
            "字节拼接" => {
                let mut merged = Vec::new();
                for a in &args {
                    if let LingVal::List(items) = a {
                        merged.extend(items.iter().cloned());
                    }
                }
                LingVal::List(merged.into())
            }
            "创建通道" => {
                let cap = match args.first() {
                    Some(LingVal::Int(i)) => *i,
                    _ => 0,
                };
                LingVal::Int(ling_rt::conc::channel_new(cap))
            }
            "发送" => {
                let id = match args.first() {
                    Some(LingVal::Int(i)) => *i,
                    _ => 0,
                };
                let val = args.get(1).cloned().unwrap_or(LingVal::Null);
                LingVal::Bool(ling_rt::conc::channel_send(id, val))
            }
            "接收" => {
                let id = match args.first() {
                    Some(LingVal::Int(i)) => *i,
                    _ => 0,
                };
                ling_rt::conc::channel_recv(id)
            }
            "尝试接收" => {
                let id = match args.first() {
                    Some(LingVal::Int(i)) => *i,
                    _ => 0,
                };
                ling_rt::conc::channel_try_recv(id)
            }
            "限时接收" => {
                let id = match args.first() {
                    Some(LingVal::Int(i)) => *i,
                    _ => 0,
                };
                let ms = match args.get(1) {
                    Some(LingVal::Int(i)) => *i,
                    Some(LingVal::Float(f)) => *f as i64,
                    _ => 0,
                };
                ling_rt::conc::channel_recv_timeout(id, ms)
            }
            "选择通道" => {
                let ch_ids: Vec<i64> = match args.first() {
                    Some(LingVal::List(items)) => items
                        .iter()
                        .filter_map(|v| match v {
                            LingVal::Int(i) => Some(*i),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let ms = match args.get(1) {
                    Some(LingVal::Int(i)) => *i,
                    Some(LingVal::Float(f)) => *f as i64,
                    _ => -1,
                };
                ling_rt::conc::channel_select(&ch_ids, ms)
            }
            "关闭通道" => {
                let id = match args.first() {
                    Some(LingVal::Int(i)) => *i,
                    _ => 0,
                };
                LingVal::Bool(ling_rt::conc::channel_close(id))
            }
            _ => LingVal::Null,
        }
    }
}

fn eval_binary_val(op: BinOp, l: LingVal, r: LingVal) -> LingVal {
    match op {
        BinOp::Add => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a + b),
            (LingVal::Float(a), LingVal::Float(b)) => LingVal::Float(a + b),
            (LingVal::Int(a), LingVal::Float(b)) => LingVal::Float(a as f64 + b),
            (LingVal::Float(a), LingVal::Int(b)) => LingVal::Float(a + b as f64),
            (LingVal::Str(a), b) => LingVal::str(format!("{}{}", a, b.to_display_string())),
            (a, LingVal::Str(b)) => LingVal::str(format!("{}{}", a.to_display_string(), b)),
            _ => LingVal::Null,
        },
        BinOp::Sub => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a - b),
            (LingVal::Float(a), LingVal::Float(b)) => LingVal::Float(a - b),
            (LingVal::Int(a), LingVal::Float(b)) => LingVal::Float(a as f64 - b),
            (LingVal::Float(a), LingVal::Int(b)) => LingVal::Float(a - b as f64),
            _ => LingVal::Null,
        },
        BinOp::Mul => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a * b),
            (LingVal::Float(a), LingVal::Float(b)) => LingVal::Float(a * b),
            (LingVal::Int(a), LingVal::Float(b)) => LingVal::Float(a as f64 * b),
            (LingVal::Float(a), LingVal::Int(b)) => LingVal::Float(a * b as f64),
            _ => LingVal::Null,
        },
        BinOp::Div => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) if b != 0 => {
                a.checked_div(b).map(LingVal::Int).unwrap_or(LingVal::Null)
            }
            (LingVal::Float(a), LingVal::Float(b)) if b != 0.0 => LingVal::Float(a / b),
            (LingVal::Int(a), LingVal::Float(b)) if b != 0.0 => LingVal::Float(a as f64 / b),
            (LingVal::Float(a), LingVal::Int(b)) if b != 0 => LingVal::Float(a / b as f64),
            _ => LingVal::Null,
        },
        BinOp::Mod => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) if b != 0 => {
                a.checked_rem(b).map(LingVal::Int).unwrap_or(LingVal::Null)
            }
            (LingVal::Float(a), LingVal::Float(b)) if b != 0.0 => LingVal::Float(a % b),
            (LingVal::Int(a), LingVal::Float(b)) if b != 0.0 => LingVal::Float(a as f64 % b),
            (LingVal::Float(a), LingVal::Int(b)) if b != 0 => LingVal::Float(a % b as f64),
            _ => LingVal::Null,
        },
        BinOp::Pow => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) if b >= 0 && b <= u32::MAX as i64 => {
                LingVal::Int(a.wrapping_pow(b as u32))
            }
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(match a {
                1 => 1,
                -1 => if b % 2 == 0 { 1 } else { -1 },
                _ => 0,
            }),
            (LingVal::Float(a), LingVal::Float(b)) => LingVal::Float(a.powf(b)),
            (LingVal::Int(a), LingVal::Float(b)) => LingVal::Float((a as f64).powf(b)),
            (LingVal::Float(a), LingVal::Int(b)) => LingVal::Float(a.powf(b as f64)),
            _ => LingVal::Null,
        },
        BinOp::BitAnd => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a & b),
            _ => LingVal::Null,
        },
        BinOp::BitOr => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a | b),
            _ => LingVal::Null,
        },
        BinOp::BitXor => match (l, r) {
            (LingVal::Int(a), LingVal::Int(b)) => LingVal::Int(a ^ b),
            _ => LingVal::Null,
        },
        BinOp::Eq => LingVal::Bool(l == r),
        BinOp::Ne => LingVal::Bool(l != r),
        BinOp::Lt => LingVal::Bool(cmp_num(&l, &r).is_some_and(|o| o.is_lt())),
        BinOp::Le => LingVal::Bool(cmp_num(&l, &r).is_some_and(|o| o.is_le())),
        BinOp::Gt => LingVal::Bool(cmp_num(&l, &r).is_some_and(|o| o.is_gt())),
        BinOp::Ge => LingVal::Bool(cmp_num(&l, &r).is_some_and(|o| o.is_ge())),
        _ => LingVal::Null,
    }
}

fn cmp_num(l: &LingVal, r: &LingVal) -> Option<std::cmp::Ordering> {
    match (l, r) {
        (LingVal::Int(a), LingVal::Int(b)) => Some(a.cmp(b)),
        (LingVal::Float(a), LingVal::Float(b)) => a.partial_cmp(b),
        (LingVal::Int(a), LingVal::Float(b)) => (*a as f64).partial_cmp(b),
        (LingVal::Float(a), LingVal::Int(b)) => a.partial_cmp(&(*b as f64)),
        _ => None,
    }
}

fn normalize_path_cmp(p: &str) -> String {
    let s = Path::new(p)
        .canonicalize()
        .map(|cp| cp.to_string_lossy().to_string())
        .unwrap_or_else(|_| p.to_string());
    let norm = s.replace('\\', "/");
    if cfg!(windows) {
        norm.to_lowercase()
    } else {
        norm
    }
}

fn stmt_start_offset(s: &Stmt) -> usize {
    match s {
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
        | Stmt::Expr { span, .. } => span.start,
    }
}

fn ling_val_type_zh(v: &LingVal) -> &'static str {
    match v {
        LingVal::Null => "无",
        LingVal::Bool(_) => "布尔",
        LingVal::Int(_) => "整数",
        LingVal::Float(_) => "小数",
        LingVal::Str(_) => "文本",
        LingVal::List(_) => "列表",
        LingVal::Map(_) => "映射",
        LingVal::Struct { .. } => "结构",
        LingVal::Enum { .. } => "枚举",
        LingVal::Closure { .. } => "函数",
    }
}

fn read_dap_message<R: BufRead>(reader: &mut R) -> Option<Value> {
    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).ok()?;
        if n == 0 {
            return None;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(v) = trimmed.strip_prefix("Content-Length:") {
            content_len = v.trim().parse().unwrap_or(0);
        }
    }
    if content_len == 0 {
        return None;
    }
    let mut buf = vec![0u8; content_len];
    reader.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

pub fn run_dap_loop<R: BufRead, W: Write>(reader: &mut R, writer: &mut W) {
    let mut sess = DapSession::new(reader, writer);
    let mut pending_entry: Option<String> = None;
    let mut launch_args: Vec<LingVal> = Vec::new();

    while let Some(req) = read_dap_message(sess.reader) {
        let cmd = req["command"].as_str().unwrap_or("");
        match cmd {
            "initialize" => {
                sess.send_response(
                    &req,
                    true,
                    json!({
                        "supportsConfigurationDoneRequest": true,
                        "supportsEvaluateForHovers": true,
                        "supportsTerminateRequest": true,
                        "supportsFunctionBreakpoints": false,
                    }),
                    None,
                );
                sess.send_event("initialized", json!({}));
            }
            "launch" => {
                let program = req["arguments"]["program"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let explicit_entry = req["arguments"]["entry"].as_str().map(|s| s.to_string());
                sess.stop_on_entry = req["arguments"]["stopOnEntry"].as_bool().unwrap_or(false);
                launch_args = req["arguments"]["args"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .map(|v| {
                                if let Some(i) = v.as_i64() {
                                    LingVal::Int(i)
                                } else {
                                    LingVal::str(v.as_str().unwrap_or(""))
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                match sess.load_program(&program) {
                    Ok(default_entry) => {
                        pending_entry = Some(explicit_entry.unwrap_or(default_entry));
                        sess.send_response(&req, true, json!({}), None);
                    }
                    Err(e) => {
                        sess.send_response(&req, false, json!({}), Some(&e));
                    }
                }
            }
            "setBreakpoints" => {
                sess.handle_set_breakpoints(&req);
            }
            "configurationDone" => {
                sess.send_response(&req, true, json!({}), None);
                if let Some(entry) = pending_entry.take() {
                    let ret = sess.call_flow(&entry, launch_args.clone());
                    sess.send_output(&format!("=> 调试结束，返回值: {}", ret.to_display_string()));
                }
                sess.send_event("terminated", json!({}));
            }
            "threads" => {
                sess.send_response(
                    &req,
                    true,
                    json!({ "threads": [{ "id": 1, "name": "灵语主线程" }] }),
                    None,
                );
            }
            "disconnect" | "terminate" => {
                sess.send_response(&req, true, json!({}), None);
                break;
            }
            _ => {
                sess.send_response(&req, true, json!({}), None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame_dap(v: Value) -> String {
        let s = v.to_string();
        format!("Content-Length: {}\r\n\r\n{}", s.len(), s)
    }

    #[test]
    fn test_dap_breakpoint_step_and_inspect_variables() {
        let tmp = std::env::temp_dir().join("ling_dap_unit_test.ling");
        std::fs::write(
            &tmp,
            "流程 主流程（）-》 整数 ｛\n    甲 ＝ 10\n    乙 ＝ 甲 ＋ 32\n    返回 乙\n｝\n",
        )
        .unwrap();

        let mut input = String::new();
        input.push_str(&frame_dap(json!({ "seq": 1, "type": "request", "command": "initialize" })));
        input.push_str(&frame_dap(json!({
            "seq": 2, "type": "request", "command": "launch",
            "arguments": { "program": tmp.to_string_lossy() }
        })));
        input.push_str(&frame_dap(json!({
            "seq": 3, "type": "request", "command": "setBreakpoints",
            "arguments": { "breakpoints": [{ "line": 3 }] }
        })));
        input.push_str(&frame_dap(json!({ "seq": 4, "type": "request", "command": "configurationDone" })));
        input.push_str(&frame_dap(json!({ "seq": 5, "type": "request", "command": "stackTrace" })));
        input.push_str(&frame_dap(json!({ "seq": 6, "type": "request", "command": "variables", "arguments": { "variablesReference": 1 } })));
        input.push_str(&frame_dap(json!({ "seq": 7, "type": "request", "command": "evaluate", "arguments": { "expression": "甲 ＋ 5" } })));
        input.push_str(&frame_dap(json!({ "seq": 8, "type": "request", "command": "continue" })));
        input.push_str(&frame_dap(json!({ "seq": 9, "type": "request", "command": "disconnect" })));

        let mut reader = Cursor::new(input.into_bytes());
        let mut out_bytes = Vec::new();
        run_dap_loop(&mut reader, &mut out_bytes);
        let _ = std::fs::remove_file(&tmp);

        let out_str = String::from_utf8(out_bytes).unwrap();
        assert!(out_str.contains("\"event\":\"stopped\""));
        assert!(out_str.contains("\"reason\":\"breakpoint\""));
        assert!(out_str.contains("\"name\":\"甲\""));
        assert!(out_str.contains("\"value\":\"10\""));
        assert!(out_str.contains("\"result\":\"15\""));
        assert!(out_str.contains("返回值: 42"));
        assert!(out_str.contains("\"event\":\"terminated\""));
    }

    #[test]
    fn test_dap_match_fallthrough_try_return_negative_index_and_other_file_bp() {
        let tmp = std::env::temp_dir().join("ling_dap_regression_test.ling");
        std::fs::write(
            &tmp,
            "函数 试返（）-》 整数 ｛\n\
             \x20\x20\x20\x20尝试 ｛\n\
             \x20\x20\x20\x20\x20\x20\x20\x20返回 7\n\
             \x20\x20\x20\x20｝ 捕获 错 ｛\n\
             \x20\x20\x20\x20\x20\x20\x20\x20返回 0\n\
             \x20\x20\x20\x20｝\n\
             \x20\x20\x20\x20返回 99\n\
             ｝\n\
             流程 主流程（）-》 整数 ｛\n\
             \x20\x20\x20\x20数 ＝ 0\n\
             \x20\x20\x20\x20匹配 “甲” ｛\n\
             \x20\x20\x20\x20\x20\x20\x20\x20“甲”：｛ 数 ＝ 10 ｝\n\
             \x20\x20\x20\x20\x20\x20\x20\x20默认：｛ 数 ＝ 1 ｝\n\
             \x20\x20\x20\x20｝\n\
             \x20\x20\x20\x20表 ＝ 【100，200，300】\n\
             \x20\x20\x20\x20返回 数 ＋ 试返（）＋ 表【-1】\n\
             ｝\n",
        )
        .unwrap();

        let mut input = String::new();
        input.push_str(&frame_dap(json!({ "seq": 1, "type": "request", "command": "initialize" })));
        input.push_str(&frame_dap(json!({
            "seq": 2, "type": "request", "command": "launch",
            "arguments": { "program": tmp.to_string_lossy() }
        })));
        // 先设主文件断点，再发其他文件的空断点表，主文件断点不应被清空
        input.push_str(&frame_dap(json!({
            "seq": 3, "type": "request", "command": "setBreakpoints",
            "arguments": { "source": { "path": tmp.to_string_lossy() }, "breakpoints": [{ "line": 16 }] }
        })));
        input.push_str(&frame_dap(json!({
            "seq": 4, "type": "request", "command": "setBreakpoints",
            "arguments": { "source": { "path": "other_unrelated_file.ling" }, "breakpoints": [] }
        })));
        input.push_str(&frame_dap(json!({ "seq": 5, "type": "request", "command": "configurationDone" })));
        input.push_str(&frame_dap(json!({ "seq": 6, "type": "request", "command": "continue" })));
        input.push_str(&frame_dap(json!({ "seq": 7, "type": "request", "command": "disconnect" })));

        let mut reader = Cursor::new(input.into_bytes());
        let mut out_bytes = Vec::new();
        run_dap_loop(&mut reader, &mut out_bytes);
        let _ = std::fs::remove_file(&tmp);

        let out_str = String::from_utf8(out_bytes).unwrap();
        assert!(out_str.contains("\"event\":\"stopped\""), "主文件断点不应被其他文件覆盖: {}", out_str);
        assert!(out_str.contains("返回值: 317"), "匹配后继续执行 + 尝试提前返回 + 负索引应得 317: {}", out_str);
    }

    #[test]
    fn test_dap_p1_bitwise_bytes_trait_default_and_enhanced_match() {
        let tmp = std::env::temp_dir().join("ling_dap_p1_test.ling");
        std::fs::write(
            &tmp,
            "接口 可读 ｛\n\
             \x20\x20\x20\x20函数 基（自身）-》 整数\n\
             \x20\x20\x20\x20函数 双倍（自身）-》 整数 ｛ 返回 自身。基（） × 2 ｝\n\
             ｝\n\
             结构 卡 ｛ 分：整数 ｝\n\
             实现 可读 为 卡 ｛ 函数 基（自身）-》 整数 ｛ 返回 自身。分 ｝ ｝\n\
             类型 内 ＝ 数（整数）、空\n\
             类型 外 ＝ 装（内）、无包\n\
             流程 主流程（）-》 整数 ｛\n\
             \x20\x20\x20\x20位 ＝ （2 ** 4） ｜ （3 ＆ 1）\n\
             \x20\x20\x20\x20字 ＝ 文本转字节（“AB”）\n\
             \x20\x20\x20\x20写字节（字，0，67）\n\
             \x20\x20\x20\x20首 ＝ 读字节（字，0）\n\
             \x20\x20\x20\x20卡实 ＝ 卡 ｛ 分：5 ｝\n\
             \x20\x20\x20\x20级 ＝ 0\n\
             \x20\x20\x20\x20匹配 6 ｛\n\
             \x20\x20\x20\x20\x20\x20\x20\x201 、 2：级 ＝ 1\n\
             \x20\x20\x20\x20\x20\x20\x20\x204。。＝9 若 真：级 ＝ 20\n\
             \x20\x20\x20\x20\x20\x20\x20\x20默认：级 ＝ 0\n\
             \x20\x20\x20\x20｝\n\
             \x20\x20\x20\x20包 ＝ 装（数（100））\n\
             \x20\x20\x20\x20解 ＝ 0\n\
             \x20\x20\x20\x20匹配 包 ｛\n\
             \x20\x20\x20\x20\x20\x20\x20\x20装（数（值）） 若 值 》 50：解 ＝ 值\n\
             \x20\x20\x20\x20\x20\x20\x20\x20默认：解 ＝ 0\n\
             \x20\x20\x20\x20｝\n\
             \x20\x20\x20\x20返回 位 ＋ 首 ＋ 卡实。双倍（） ＋ 级 ＋ 解\n\
             ｝\n",
        )
        .unwrap();

        let mut input = String::new();
        input.push_str(&frame_dap(json!({ "seq": 1, "type": "request", "command": "initialize" })));
        input.push_str(&frame_dap(json!({
            "seq": 2, "type": "request", "command": "launch",
            "arguments": { "program": tmp.to_string_lossy() }
        })));
        input.push_str(&frame_dap(json!({ "seq": 3, "type": "request", "command": "configurationDone" })));
        input.push_str(&frame_dap(json!({ "seq": 4, "type": "request", "command": "disconnect" })));

        let mut reader = Cursor::new(input.into_bytes());
        let mut out_bytes = Vec::new();
        run_dap_loop(&mut reader, &mut out_bytes);
        let _ = std::fs::remove_file(&tmp);

        let out_str = String::from_utf8(out_bytes).unwrap();
        // 位=17 + 首=67 + 双倍=10 + 级=20 + 解=100 = 214
        assert!(out_str.contains("返回值: 214"), "DAP P1 回归失败: {}", out_str);
    }
}
