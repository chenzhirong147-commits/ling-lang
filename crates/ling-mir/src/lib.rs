use ling_ast::*;
use ling_sema::SemaInfo;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MirModule {
    pub models: HashMap<String, ModelMeta>,
    pub policies: HashMap<String, PolicyMeta>,
    pub structs: HashMap<String, StructMeta>,
    pub tasks: HashMap<String, TaskMeta>,
    pub tools: HashMap<String, ToolMeta>,
    pub functions: Vec<MirFunc>,
    pub tests: Vec<TestMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelMeta {
    pub name: String,
    pub driver: String,
    pub base_url: String,
    pub model_name: String,
    pub api_key_env: Option<String>,
    pub api_key_literal: Option<String>,
    pub temperature: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyMeta {
    pub name: String,
    pub order: Vec<String>,
    pub retries: u32,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructMeta {
    pub name: String,
    pub doc: Option<String>,
    pub fields: Vec<FieldMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldMeta {
    pub name: String,
    pub doc: Option<String>,
    pub ty: TypeExpr,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolMeta {
    pub name: String,
    pub doc: Option<String>,
    pub params: Vec<String>,
    pub param_types: Vec<TypeExpr>,
    pub ret_ty: Option<TypeExpr>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskMeta {
    pub name: String,
    pub params: Vec<String>,
    pub param_types: Vec<TypeExpr>,
    pub ret_ty: TypeExpr,
    pub use_target: Option<String>,
    pub role: Option<String>,
    pub prompt: String,
    pub allowed_tools: Vec<String>,
    pub confirm_tools: Vec<String>,
    pub max_steps: u32,
    pub max_tokens: Option<u64>,
    pub session_window: usize,
    pub stream: bool,
    pub session: bool,
    pub retries: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestMeta {
    pub name: String,
    pub func_name: String,
}

pub type Reg = u32;
pub type BlockId = u32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MirFunc {
    pub name: String,
    pub params: Vec<String>,
    pub num_regs: u32,
    pub blocks: Vec<BasicBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BasicBlock {
    pub id: BlockId,
    pub insts: Vec<MirInst>,
    pub terminator: Terminator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParallelKind {
    Task,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParallelItem {
    pub dst: Reg,
    pub kind: ParallelKind,
    pub name: String,
    pub args: Vec<(Option<String>, Reg)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MirInst {
    ConstInt { dst: Reg, value: i64 },
    ConstFloat { dst: Reg, value: f64 },
    ConstBool { dst: Reg, value: bool },
    ConstNull { dst: Reg },
    ConstStr { dst: Reg, value: String },
    Copy { dst: Reg, src: Reg },
    ListNew { dst: Reg, items: Vec<Reg> },
    MapNew { dst: Reg, pairs: Vec<(Reg, Reg)> },
    StructNew {
        dst: Reg,
        name: String,
        fields: Vec<(String, Reg)>,
    },
    EnumNew {
        dst: Reg,
        type_name: String,
        variant: String,
        fields: Vec<Reg>,
    },
    EnumIsVariant {
        dst: Reg,
        value: Reg,
        variant: String,
    },
    EnumField {
        dst: Reg,
        value: Reg,
        index: usize,
    },
    CallMethod {
        dst: Reg,
        object: Reg,
        method: String,
        args: Vec<Reg>,
    },
    IndexGet { dst: Reg, target: Reg, index: Reg },
    IndexSet { target: Reg, index: Reg, value: Reg },
    FieldSet {
        object: Reg,
        field: String,
        value: Reg,
    },
    Throw { value: Reg },
    TryEnter,
    TryExit,
    TryTakeErr { dst: Reg },
    TryHasErr { dst: Reg },
    Unary { dst: Reg, op: UnaryOp, src: Reg },
    Binary {
        dst: Reg,
        op: BinOp,
        left: Reg,
        right: Reg,
    },
    FieldGet {
        dst: Reg,
        object: Reg,
        field: String,
    },
    InvokeTask {
        dst: Reg,
        task_name: String,
        args: Vec<(Option<String>, Reg)>,
    },
    CallFlow {
        dst: Reg,
        flow_name: String,
        args: Vec<Reg>,
    },
    CallTool {
        dst: Reg,
        tool_name: String,
        args: Vec<(Option<String>, Reg)>,
    },
    CallBuiltin {
        dst: Reg,
        name: String,
        args: Vec<Reg>,
    },
    ParallelInvoke {
        items: Vec<ParallelItem>,
    },
    ParallelMap {
        dst: Reg,
        func_name: String,
        iterable: Reg,
        concurrency: Reg,
        captures: Vec<Reg>,
        has_kv: bool,
    },
    MakeClosure {
        dst: Reg,
        func_name: String,
        param_count: usize,
        captures: Vec<Reg>,
        has_captures: bool,
    },
    CallClosure {
        dst: Reg,
        callee: Reg,
        args: Vec<Reg>,
    },
    SemanticCheck {
        dst: Reg,
        target: Reg,
        condition: String,
    },
    Assert {
        cond: Reg,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Terminator {
    Jump { target: BlockId },
    Branch {
        cond: Reg,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    Return { value: Reg },
}

pub fn lower(program: &Program, sema: &SemaInfo) -> MirModule {
    let mut module = MirModule {
        models: HashMap::new(),
        policies: HashMap::new(),
        structs: HashMap::new(),
        tasks: HashMap::new(),
        tools: HashMap::new(),
        functions: Vec::new(),
        tests: Vec::new(),
    };

    let top_consts: Vec<&ConstDecl> = program
        .decls
        .iter()
        .filter_map(|d| match d {
            TopDecl::Const(c) => Some(c),
            _ => None,
        })
        .collect();
    let mut extra_funcs: Vec<MirFunc> = Vec::new();
    let mut par_counter: usize = 0;
    let mut emitted_methods: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();
    let mut deferred_trait_defaults: Vec<(String, TraitMethodDecl)> = Vec::new();

    for decl in &program.decls {
        match decl {
            TopDecl::Import(_) | TopDecl::TypeAlias(_) | TopDecl::Const(_) => {}
            TopDecl::Model(m) => {
                let mut meta = ModelMeta {
                    name: m.name.clone(),
                    driver: "openai-compatible".into(),
                    base_url: "https://api.deepseek.com/v1".into(),
                    model_name: "deepseek-chat".into(),
                    api_key_env: None,
                    api_key_literal: None,
                    temperature: None,
                };
                for kv in &m.props {
                    match kv.key.as_str() {
                        "驱动" => {
                            if let ExprKind::String(s) = &kv.value.kind {
                                meta.driver = s.clone();
                            }
                        }
                        "地址" => {
                            if let ExprKind::String(s) = &kv.value.kind {
                                meta.base_url = s.clone();
                            }
                        }
                        "名称" => {
                            if let ExprKind::String(s) = &kv.value.kind {
                                meta.model_name = s.clone();
                            }
                        }
                        "密钥" => match &kv.value.kind {
                            ExprKind::Env { key } => meta.api_key_env = Some(key.clone()),
                            ExprKind::String(s) => meta.api_key_literal = Some(s.clone()),
                            _ => {}
                        },
                        "温度" => match &kv.value.kind {
                            ExprKind::Float(f) => meta.temperature = Some(*f),
                            ExprKind::Int(i) => meta.temperature = Some(*i as f64),
                            _ => {}
                        },
                        _ => {}
                    }
                }
                module.models.insert(meta.name.clone(), meta);
            }
            TopDecl::Policy(p) => {
                let mut meta = PolicyMeta {
                    name: p.name.clone(),
                    order: Vec::new(),
                    retries: 2,
                    timeout_secs: 30,
                };
                for kv in &p.props {
                    match kv.key.as_str() {
                        "顺序" => {
                            if let ExprKind::List(items) = &kv.value.kind {
                                for it in items {
                                    if let ExprKind::Ident(n) = &it.kind {
                                        meta.order.push(n.clone());
                                    }
                                }
                            }
                        }
                        "重试" => {
                            if let ExprKind::Int(i) = &kv.value.kind {
                                meta.retries = (*i).max(0) as u32;
                            }
                        }
                        "超时" => {
                            if let ExprKind::Int(i) = &kv.value.kind {
                                meta.timeout_secs = (*i).max(1) as u64;
                            }
                        }
                        _ => {}
                    }
                }
                module.policies.insert(meta.name.clone(), meta);
            }
            TopDecl::Struct(s) => {
                module.structs.insert(
                    s.name.clone(),
                    StructMeta {
                        name: s.name.clone(),
                        doc: s.doc.clone(),
                        fields: s
                            .fields
                            .iter()
                            .map(|f| FieldMeta {
                                name: f.name.clone(),
                                doc: f.doc.clone(),
                                ty: sema.resolve_type(&f.ty),
                            })
                            .collect(),
                    },
                );
            }
            TopDecl::Tool(t) => {
                module.tools.insert(
                    t.name.clone(),
                    ToolMeta {
                        name: t.name.clone(),
                        doc: t.doc.clone(),
                        params: t.params.iter().map(|p| p.name.clone()).collect(),
                        param_types: t.params.iter().map(|p| sema.resolve_type(&p.ty)).collect(),
                        ret_ty: t.ret_ty.as_ref().map(|rt| sema.resolve_type(rt)),
                        source: t.source.clone(),
                    },
                );
            }
            TopDecl::Task(t) => {
                let mut meta = TaskMeta {
                    name: t.name.clone(),
                    params: t.params.iter().map(|p| p.name.clone()).collect(),
                    param_types: t.params.iter().map(|p| sema.resolve_type(&p.ty)).collect(),
                    ret_ty: sema.resolve_type(&t.ret_ty),
                    use_target: None,
                    role: None,
                    prompt: String::new(),
                    allowed_tools: Vec::new(),
                    confirm_tools: Vec::new(),
                    max_steps: 5,
                    max_tokens: None,
                    session_window: 12,
                    stream: false,
                    session: false,
                    retries: 2,
                };
                for kv in &t.props {
                    match kv.key.as_str() {
                        "使用" => {
                            if let ExprKind::Ident(s) = &kv.value.kind {
                                meta.use_target = Some(s.clone());
                            }
                        }
                        "角色" => {
                            if let ExprKind::String(s) = &kv.value.kind {
                                meta.role = Some(s.clone());
                            }
                        }
                        "提示" => {
                            if let ExprKind::String(s) = &kv.value.kind {
                                meta.prompt = s.clone();
                            }
                        }
                        "允许工具" => {
                            if let ExprKind::List(items) = &kv.value.kind {
                                for it in items {
                                    if let ExprKind::Ident(tn) = &it.kind {
                                        meta.allowed_tools.push(tn.clone());
                                    }
                                }
                            }
                        }
                        "需确认工具" => {
                            if let ExprKind::List(items) = &kv.value.kind {
                                for it in items {
                                    if let ExprKind::Ident(tn) = &it.kind {
                                        meta.confirm_tools.push(tn.clone());
                                    }
                                }
                            }
                        }
                        "最大步数" => {
                            if let ExprKind::Int(i) = kv.value.kind {
                                meta.max_steps = i.max(1) as u32;
                            }
                        }
                        "预算" => {
                            if let ExprKind::Int(i) = kv.value.kind {
                                meta.max_tokens = Some(i.max(1) as u64);
                            }
                        }
                        "会话窗口" => {
                            if let ExprKind::Int(i) = kv.value.kind {
                                meta.session_window = i.max(1) as usize;
                            }
                        }
                        "流式" => {
                            if let ExprKind::Bool(b) = kv.value.kind {
                                meta.stream = b;
                            }
                        }
                        "会话" => {
                            if let ExprKind::Bool(b) = kv.value.kind {
                                meta.session = b;
                            }
                        }
                        "重试" => {
                            if let ExprKind::Int(i) = &kv.value.kind {
                                meta.retries = (*i).max(0) as u32;
                            }
                        }
                        _ => {}
                    }
                }
                module.tasks.insert(meta.name.clone(), meta);
            }
            TopDecl::Flow(f) => {
                let mut builder = FuncBuilder::new(
                    f.name.clone(),
                    f.params.iter().map(|p| p.name.clone()).collect(),
                    sema,
                    &mut extra_funcs,
                    &mut par_counter,
                );
                builder.record_param_types(&f.params);
                builder.init_top_consts(&top_consts);
                builder.lower_stmts(&f.body);
                module.functions.push(builder.finish());
            }
            TopDecl::Trait(_) => {}
            TopDecl::Impl(im) => {
                for m in &im.methods {
                    if !emitted_methods.insert((im.target.clone(), m.name.clone())) {
                        continue;
                    }
                    let mangled = format!("__方法_{}_{}", im.target, m.name);
                    let mut builder = FuncBuilder::new(
                        mangled,
                        m.params.iter().map(|p| p.name.clone()).collect(),
                        sema,
                        &mut extra_funcs,
                        &mut par_counter,
                    );
                    builder.record_param_types(&m.params);
                    builder.init_top_consts(&top_consts);
                    builder.lower_stmts(&m.body);
                    module.functions.push(builder.finish());
                }
                // 延迟生成接口自带默认方法，确保跨 Impl 块的固有实现/显式覆盖始终优先且绝不重复定义
                if let Some(ref tr_name) = im.trait_name {
                    if let Some(tr_decl) = sema.traits.get(tr_name) {
                        for tm in &tr_decl.methods {
                            if tm.default_body.is_some() {
                                deferred_trait_defaults.push((im.target.clone(), tm.clone()));
                            }
                        }
                    }
                }
            }
            TopDecl::Test(t) => {
                let func_name = format!("__test_{}", module.tests.len());
                let mut builder = FuncBuilder::new(
                    func_name.clone(),
                    Vec::new(),
                    sema,
                    &mut extra_funcs,
                    &mut par_counter,
                );
                builder.init_top_consts(&top_consts);
                let result_reg = builder.lower_expr(&t.input);
                builder.vars.insert("结果".to_string(), result_reg);
                for (idx, a) in t.assertions.iter().enumerate() {
                    match a {
                        AssertStmt::Expr { expr, .. } => {
                            let cond = builder.lower_expr(expr);
                            builder.emit(MirInst::Assert {
                                cond,
                                message: format!("测试 '{}' 第 {} 条断言失败", t.name, idx + 1),
                            });
                        }
                        AssertStmt::Semantic {
                            target, condition, ..
                        } => {
                            let tgt = builder.lower_expr(target);
                            let cond = builder.alloc_reg();
                            builder.emit(MirInst::SemanticCheck {
                                dst: cond,
                                target: tgt,
                                condition: condition.clone(),
                            });
                            builder.emit(MirInst::Assert {
                                cond,
                                message: format!(
                                    "测试 '{}' 第 {} 条语义断言失败（条件: {}）",
                                    t.name,
                                    idx + 1,
                                    condition
                                ),
                            });
                        }
                    }
                }
                let ok_reg = builder.alloc_reg();
                builder.emit(MirInst::ConstBool {
                    dst: ok_reg,
                    value: true,
                });
                builder.terminate(Terminator::Return { value: ok_reg });
                module.functions.push(builder.finish());
                module.tests.push(TestMeta {
                    name: t.name.clone(),
                    func_name,
                });
            }
        }
    }

    for (target, tm) in deferred_trait_defaults {
        if !emitted_methods.insert((target.clone(), tm.name.clone())) {
            continue;
        }
        if let Some(ref def_body) = tm.default_body {
            let mangled = format!("__方法_{}_{}", target, tm.name);
            let mut params = tm.params.clone();
            if let Some(first) = params.first_mut() {
                if first.name == "自身" {
                    first.ty = TypeExpr::Named(target.clone());
                }
            }
            let mut builder = FuncBuilder::new(
                mangled,
                params.iter().map(|p| p.name.clone()).collect(),
                sema,
                &mut extra_funcs,
                &mut par_counter,
            );
            builder.record_param_types(&params);
            builder.init_top_consts(&top_consts);
            builder.lower_stmts(def_body);
            module.functions.push(builder.finish());
        }
    }

    module.functions.extend(extra_funcs);
    module
}

struct LoopTargets {
    continue_bb: BlockId,
    break_bb: BlockId,
    try_depth: usize,
}

struct FuncBuilder<'a> {
    name: String,
    params: Vec<String>,
    next_reg: Reg,
    vars: HashMap<String, Reg>,
    var_types: HashMap<String, String>,
    blocks: Vec<BasicBlock>,
    cur_bb: BlockId,
    terminated: bool,
    loop_stack: Vec<LoopTargets>,
    try_stack: Vec<BlockId>,
    sema: &'a SemaInfo,
    extra_funcs: &'a mut Vec<MirFunc>,
    par_counter: &'a mut usize,
}

impl<'a> FuncBuilder<'a> {
    fn new(
        name: String,
        params: Vec<String>,
        sema: &'a SemaInfo,
        extra_funcs: &'a mut Vec<MirFunc>,
        par_counter: &'a mut usize,
    ) -> Self {
        let mut vars = HashMap::new();
        let mut next_reg = 0;
        for p in &params {
            vars.insert(p.clone(), next_reg);
            next_reg += 1;
        }
        let entry = BasicBlock {
            id: 0,
            insts: Vec::new(),
            terminator: Terminator::Return { value: 0 },
        };
        Self {
            name,
            params,
            next_reg,
            vars,
            var_types: HashMap::new(),
            blocks: vec![entry],
            cur_bb: 0,
            terminated: false,
            loop_stack: Vec::new(),
            try_stack: Vec::new(),
            sema,
            extra_funcs,
            par_counter,
        }
    }

    fn record_param_types(&mut self, params: &[Param]) {
        for p in params {
            if let Some(tn) = self.type_expr_nominal_name(&p.ty) {
                self.var_types.insert(p.name.clone(), tn);
            }
        }
    }

    fn type_expr_nominal_name(&self, ty: &TypeExpr) -> Option<String> {
        let resolved = self.sema.resolve_type(ty);
        match resolved {
            TypeExpr::Named(n) | TypeExpr::Generic { name: n, .. } => Some(n),
            TypeExpr::Optional(inner) => self.type_expr_nominal_name(&inner),
            _ => None,
        }
    }

    fn infer_expr_nominal_type(&self, expr: &Expr) -> Option<String> {
        match &expr.kind {
            ExprKind::StructInit { name, .. } => Some(name.clone()),
            ExprKind::Ident(n) => {
                if let Some(tn) = self.var_types.get(n) {
                    return Some(tn.clone());
                }
                if let Some((en, _)) = self.sema.enum_variants.get(n) {
                    return Some(en.clone());
                }
                None
            }
            ExprKind::Call { callee, .. } | ExprKind::Pipe { callee, .. } => {
                if let Some(f) = self.sema.flows.get(callee) {
                    return self.type_expr_nominal_name(&f.ret_ty);
                }
                if let Some(t) = self.sema.tasks.get(callee) {
                    return self.type_expr_nominal_name(&t.ret_ty);
                }
                if let Some((en, _)) = self.sema.enum_variants.get(callee) {
                    return Some(en.clone());
                }
                if let Some((recv, mname)) = callee.split_once('.') {
                    if let Some(rtn) = self.var_types.get(recv) {
                        if let Some(md) = self.sema.impl_methods.get(&(rtn.clone(), mname.to_string())) {
                            return self.type_expr_nominal_name(&md.ret_ty);
                        }
                    }
                }
                None
            }
            ExprKind::MethodCall { object, method, .. } => {
                if let Some(rtn) = self.infer_expr_nominal_type(object) {
                    if let Some(md) = self.sema.impl_methods.get(&(rtn, method.clone())) {
                        return self.type_expr_nominal_name(&md.ret_ty);
                    }
                }
                None
            }
            ExprKind::FieldAccess { object, field }
            | ExprKind::OptionalFieldAccess { object, field } => {
                if let ExprKind::Ident(en) = &object.kind {
                    let qual = format!("{}.{}", en, field);
                    if let Some((ename, _)) = self.sema.enum_variants.get(&qual) {
                        return Some(ename.clone());
                    }
                }
                if let Some(sname) = self.infer_expr_nominal_type(object) {
                    if let Some(sdecl) = self.sema.structs.get(&sname) {
                        if let Some(fdecl) = sdecl.fields.iter().find(|f| &f.name == field) {
                            return self.type_expr_nominal_name(&fdecl.ty);
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn resolve_method_args(
        &mut self,
        recv_type_opt: Option<&str>,
        method_name: &str,
        lowered_args: &[(Option<String>, Reg)],
    ) -> Vec<Reg> {
        let mdecl_opt = recv_type_opt
            .and_then(|tn| {
                self.sema
                    .impl_methods
                    .get(&(tn.to_string(), method_name.to_string()))
            })
            .or_else(|| {
                let mut matches = self
                    .sema
                    .impl_methods
                    .iter()
                    .filter(|((_, mn), _)| mn == method_name)
                    .map(|(_, d)| d);
                let first = matches.next()?;
                if matches.next().is_none() {
                    Some(first)
                } else {
                    None
                }
            });
        if let Some(mdecl) = mdecl_opt {
            let non_self: Vec<Param> = mdecl
                .params
                .iter()
                .enumerate()
                .filter(|(i, p)| !(*i == 0 && p.name == "自身"))
                .map(|(_, p)| p.clone())
                .collect();
            self.resolve_flow_args(&non_self, lowered_args)
        } else {
            lowered_args.iter().map(|(_, r)| *r).collect()
        }
    }

    fn alloc_reg(&mut self) -> Reg {
        let r = self.next_reg;
        self.next_reg += 1;
        r
    }

    fn new_block(&mut self) -> BlockId {
        let id = self.blocks.len() as BlockId;
        self.blocks.push(BasicBlock {
            id,
            insts: Vec::new(),
            terminator: Terminator::Return { value: 0 },
        });
        id
    }

    fn switch_to(&mut self, bb: BlockId) {
        self.cur_bb = bb;
        self.terminated = false;
    }

    fn emit(&mut self, inst: MirInst) {
        if !self.terminated {
            self.blocks[self.cur_bb as usize].insts.push(inst);
        }
    }

    fn terminate(&mut self, term: Terminator) {
        if !self.terminated {
            self.blocks[self.cur_bb as usize].terminator = term;
            self.terminated = true;
        }
    }

    fn init_top_consts(&mut self, consts: &[&ConstDecl]) {
        for c in consts {
            if !self.vars.contains_key(&c.name) {
                let v = self.lower_expr(&c.value);
                let slot = self.alloc_reg();
                self.emit(MirInst::Copy { dst: slot, src: v });
                self.vars.insert(c.name.clone(), slot);
            }
        }
    }

    fn lower_stmts(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            if self.terminated {
                break;
            }
            match stmt {
                Stmt::Const { name, value, .. } | Stmt::Assign { name, value, .. } => {
                    let v = self.lower_expr(value);
                    if let Some(tn) = self.infer_expr_nominal_type(value) {
                        self.var_types.insert(name.clone(), tn);
                    }
                    if let Some(&existing) = self.vars.get(name) {
                        self.emit(MirInst::Copy {
                            dst: existing,
                            src: v,
                        });
                    } else {
                        let slot = self.alloc_reg();
                        self.emit(MirInst::Copy { dst: slot, src: v });
                        self.vars.insert(name.clone(), slot);
                    }
                }
                Stmt::FieldAssign {
                    target,
                    field,
                    value,
                    ..
                } => {
                    let obj = self.lower_expr(target);
                    let val = self.lower_expr(value);
                    self.emit(MirInst::FieldSet {
                        object: obj,
                        field: field.clone(),
                        value: val,
                    });
                }
                Stmt::IndexAssign {
                    target,
                    index,
                    value,
                    ..
                } => {
                    let t = self.lower_expr(target);
                    let i = self.lower_expr(index);
                    let v = self.lower_expr(value);
                    self.emit(MirInst::IndexSet {
                        target: t,
                        index: i,
                        value: v,
                    });
                    self.emit_unwind_check();
                }
                Stmt::Throw { value, .. } => {
                    let v = self.lower_expr(value);
                    self.emit(MirInst::Throw { value: v });
                    // 若处于 `尝试` 块内，立即中止当前 try 块并跳到异常检查/捕获块；
                    // 否则立即提前返回以触发调用栈向上展开
                    if let Some(&check_bb) = self.try_stack.last() {
                        self.terminate(Terminator::Jump { target: check_bb });
                    } else {
                        let null_r = self.alloc_reg();
                        self.emit(MirInst::ConstNull { dst: null_r });
                        self.terminate(Terminator::Return { value: null_r });
                    }
                }
                Stmt::TryCatch {
                    try_body,
                    err_var,
                    catch_body,
                    ..
                } => {
                    let check_bb = self.new_block();
                    let catch_bb = self.new_block();
                    let merge_bb = self.new_block();

                    self.emit(MirInst::TryEnter);
                    self.try_stack.push(check_bb);
                    self.lower_stmts(try_body);
                    self.try_stack.pop();
                    if !self.terminated {
                        self.terminate(Terminator::Jump { target: check_bb });
                    }

                    // 统一异常检查块：取出错误并退出 try 深度
                    self.switch_to(check_bb);
                    let err_reg = self.alloc_reg();
                    self.emit(MirInst::TryTakeErr { dst: err_reg });
                    self.emit(MirInst::TryExit);
                    self.terminate(Terminator::Branch {
                        cond: err_reg,
                        then_bb: catch_bb,
                        else_bb: merge_bb,
                    });

                    // 捕获分支
                    self.switch_to(catch_bb);
                    let err_slot = if let Some(&existing) = self.vars.get(err_var) {
                        existing
                    } else {
                        let r = self.alloc_reg();
                        self.vars.insert(err_var.clone(), r);
                        r
                    };
                    self.emit(MirInst::Copy {
                        dst: err_slot,
                        src: err_reg,
                    });
                    self.lower_stmts(catch_body);
                    if !self.terminated {
                        self.terminate(Terminator::Jump { target: merge_bb });
                    }

                    self.switch_to(merge_bb);
                }
                Stmt::Match { target, arms, .. } => {
                    let tgt_reg = self.lower_expr(target);
                    if arms.is_empty() {
                        continue;
                    }
                    let merge_bb = self.new_block();
                    let mut any_falls = false;

                    for (idx, arm) in arms.iter().enumerate() {
                        let is_last = idx + 1 == arms.len();
                        if let Some(pat) = &arm.pattern {
                            let arm_bb = self.new_block();
                            let next_bb = if is_last { merge_bb } else { self.new_block() };

                            let mut all_pats: Vec<&Expr> = vec![pat];
                            all_pats.extend(arm.or_patterns.iter());

                            if all_pats.len() == 1 {
                                let mut bindings: Vec<(String, Reg)> = Vec::new();
                                self.lower_match_pattern(
                                    tgt_reg,
                                    pat,
                                    false,
                                    next_bb,
                                    &mut bindings,
                                );
                                // 将模式绑定写入变量表以供守卫与分支体使用
                                let mut saved_vars = Vec::new();
                                for (bname, breg) in bindings {
                                    let prev = self.vars.insert(bname.clone(), breg);
                                    saved_vars.push((bname, prev));
                                }
                                if let Some(ref g) = arm.guard {
                                    let g_reg = self.lower_expr(g);
                                    self.terminate(Terminator::Branch {
                                        cond: g_reg,
                                        then_bb: arm_bb,
                                        else_bb: next_bb,
                                    });
                                } else {
                                    self.terminate(Terminator::Jump { target: arm_bb });
                                }
                                self.switch_to(arm_bb);
                                self.lower_stmts(&arm.body);
                                for (bname, prev) in saved_vars {
                                    if let Some(old_r) = prev {
                                        self.vars.insert(bname, old_r);
                                    } else {
                                        self.vars.remove(&bname);
                                    }
                                }
                            } else {
                                // 或模式 `pat1 、 pat2 、 ...`：各备选分支将同名 ADT 绑定汇聚至同一寄存器供守卫与分支体使用
                                let guard_bb = if arm.guard.is_some() {
                                    self.new_block()
                                } else {
                                    arm_bb
                                };
                                let mut shared_bindings: HashMap<String, Reg> = HashMap::new();
                                for (pidx, p) in all_pats.iter().enumerate() {
                                    let alt_fail_bb = if pidx + 1 == all_pats.len() {
                                        next_bb
                                    } else {
                                        self.new_block()
                                    };
                                    let mut alt_bindings = Vec::new();
                                    self.lower_match_pattern(
                                        tgt_reg,
                                        p,
                                        false,
                                        alt_fail_bb,
                                        &mut alt_bindings,
                                    );
                                    for (bname, breg) in alt_bindings {
                                        let shared = *shared_bindings
                                            .entry(bname)
                                            .or_insert_with(|| self.alloc_reg());
                                        self.emit(MirInst::Copy {
                                            dst: shared,
                                            src: breg,
                                        });
                                    }
                                    self.terminate(Terminator::Jump { target: guard_bb });
                                    if pidx + 1 < all_pats.len() {
                                        self.switch_to(alt_fail_bb);
                                    }
                                }
                                let mut saved_vars = Vec::new();
                                for (bname, sreg) in shared_bindings {
                                    let prev = self.vars.insert(bname.clone(), sreg);
                                    saved_vars.push((bname, prev));
                                }
                                if let Some(ref g) = arm.guard {
                                    self.switch_to(guard_bb);
                                    let g_reg = self.lower_expr(g);
                                    self.terminate(Terminator::Branch {
                                        cond: g_reg,
                                        then_bb: arm_bb,
                                        else_bb: next_bb,
                                    });
                                }
                                self.switch_to(arm_bb);
                                self.lower_stmts(&arm.body);
                                for (bname, prev) in saved_vars {
                                    if let Some(old_r) = prev {
                                        self.vars.insert(bname, old_r);
                                    } else {
                                        self.vars.remove(&bname);
                                    }
                                }
                            }

                            if !self.terminated {
                                any_falls = true;
                                self.terminate(Terminator::Jump { target: merge_bb });
                            }
                            if !is_last {
                                self.switch_to(next_bb);
                            } else {
                                any_falls = true;
                            }
                        } else {
                            // `默认` 分支（同样支持可选守卫）
                            if let Some(ref g) = arm.guard {
                                let g_reg = self.lower_expr(g);
                                let arm_bb = self.new_block();
                                let next_bb = if is_last { merge_bb } else { self.new_block() };
                                self.terminate(Terminator::Branch {
                                    cond: g_reg,
                                    then_bb: arm_bb,
                                    else_bb: next_bb,
                                });
                                self.switch_to(arm_bb);
                                self.lower_stmts(&arm.body);
                                if !self.terminated {
                                    any_falls = true;
                                    self.terminate(Terminator::Jump { target: merge_bb });
                                }
                                if !is_last {
                                    self.switch_to(next_bb);
                                } else {
                                    any_falls = true;
                                }
                            } else {
                                self.lower_stmts(&arm.body);
                                if !self.terminated {
                                    any_falls = true;
                                    self.terminate(Terminator::Jump { target: merge_bb });
                                }
                                break;
                            }
                        }
                    }

                    self.switch_to(merge_bb);
                    if !any_falls {
                        let null_r = self.alloc_reg();
                        self.emit(MirInst::ConstNull { dst: null_r });
                        self.terminate(Terminator::Return { value: null_r });
                    }
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    let cond_reg = self.lower_expr(cond);
                    let then_bb = self.new_block();
                    let else_bb = self.new_block();
                    let merge_bb = self.new_block();
                    self.terminate(Terminator::Branch {
                        cond: cond_reg,
                        then_bb,
                        else_bb,
                    });

                    self.switch_to(then_bb);
                    self.lower_stmts(then_body);
                    let then_falls = !self.terminated;
                    if then_falls {
                        self.terminate(Terminator::Jump { target: merge_bb });
                    }

                    self.switch_to(else_bb);
                    if let Some(eb) = else_body {
                        self.lower_stmts(eb);
                    }
                    let else_falls = !self.terminated;
                    if else_falls {
                        self.terminate(Terminator::Jump { target: merge_bb });
                    }

                    self.switch_to(merge_bb);
                    if !then_falls && !else_falls {
                        let null_r = self.alloc_reg();
                        self.emit(MirInst::ConstNull { dst: null_r });
                        self.terminate(Terminator::Return { value: null_r });
                    }
                }
                Stmt::SemanticIf {
                    target,
                    condition,
                    then_body,
                    else_body,
                    ..
                } => {
                    let target_reg = self.lower_expr(target);
                    let cond_reg = self.alloc_reg();
                    self.emit(MirInst::SemanticCheck {
                        dst: cond_reg,
                        target: target_reg,
                        condition: condition.clone(),
                    });

                    let then_bb = self.new_block();
                    let else_bb = self.new_block();
                    let merge_bb = self.new_block();
                    self.terminate(Terminator::Branch {
                        cond: cond_reg,
                        then_bb,
                        else_bb,
                    });

                    self.switch_to(then_bb);
                    self.lower_stmts(then_body);
                    let then_falls = !self.terminated;
                    if then_falls {
                        self.terminate(Terminator::Jump { target: merge_bb });
                    }

                    self.switch_to(else_bb);
                    if let Some(eb) = else_body {
                        self.lower_stmts(eb);
                    }
                    let else_falls = !self.terminated;
                    if else_falls {
                        self.terminate(Terminator::Jump { target: merge_bb });
                    }

                    self.switch_to(merge_bb);
                    if !then_falls && !else_falls {
                        let null_r = self.alloc_reg();
                        self.emit(MirInst::ConstNull { dst: null_r });
                        self.terminate(Terminator::Return { value: null_r });
                    }
                }
                Stmt::ForIn {
                    item,
                    val_item,
                    iterable,
                    body,
                    ..
                } => {
                    // 支持列表、区间(0..10)、映射字典遍历（单变量 / 双变量 键,值）
                    let list_reg = self.lower_expr(iterable);
                    let len_reg = self.alloc_reg();
                    self.emit(MirInst::CallBuiltin {
                        dst: len_reg,
                        name: "长度".into(),
                        args: vec![list_reg],
                    });
                    let idx_reg = self.alloc_reg();
                    self.emit(MirInst::ConstInt {
                        dst: idx_reg,
                        value: 0,
                    });
                    let one_reg = self.alloc_reg();
                    self.emit(MirInst::ConstInt {
                        dst: one_reg,
                        value: 1,
                    });
                    let item_slot = if let Some(&existing) = self.vars.get(item) {
                        existing
                    } else {
                        let r = self.alloc_reg();
                        self.vars.insert(item.clone(), r);
                        r
                    };
                    let val_slot = val_item.as_ref().map(|vn| {
                        if let Some(&existing) = self.vars.get(vn) {
                            existing
                        } else {
                            let r = self.alloc_reg();
                            self.vars.insert(vn.clone(), r);
                            r
                        }
                    });

                    let header_bb = self.new_block();
                    let body_bb = self.new_block();
                    let step_bb = self.new_block();
                    let exit_bb = self.new_block();

                    self.terminate(Terminator::Jump { target: header_bb });

                    // header: cmp = idx < len
                    self.switch_to(header_bb);
                    let cmp_reg = self.alloc_reg();
                    self.emit(MirInst::Binary {
                        dst: cmp_reg,
                        op: BinOp::Lt,
                        left: idx_reg,
                        right: len_reg,
                    });
                    self.terminate(Terminator::Branch {
                        cond: cmp_reg,
                        then_bb: body_bb,
                        else_bb: exit_bb,
                    });

                    // body
                    self.switch_to(body_bb);
                    if let Some(vs) = val_slot {
                        let k_reg = self.alloc_reg();
                        self.emit(MirInst::CallBuiltin {
                            dst: k_reg,
                            name: "__iter_key".into(),
                            args: vec![list_reg, idx_reg],
                        });
                        self.emit(MirInst::Copy {
                            dst: item_slot,
                            src: k_reg,
                        });
                        let v_reg = self.alloc_reg();
                        self.emit(MirInst::CallBuiltin {
                            dst: v_reg,
                            name: "__iter_val".into(),
                            args: vec![list_reg, idx_reg],
                        });
                        self.emit(MirInst::Copy {
                            dst: vs,
                            src: v_reg,
                        });
                    } else {
                        let elem_reg = self.alloc_reg();
                        self.emit(MirInst::CallBuiltin {
                            dst: elem_reg,
                            name: "__iter_item".into(),
                            args: vec![list_reg, idx_reg],
                        });
                        self.emit(MirInst::Copy {
                            dst: item_slot,
                            src: elem_reg,
                        });
                    }
                    self.loop_stack.push(LoopTargets {
                        continue_bb: step_bb,
                        break_bb: exit_bb,
                        try_depth: self.try_stack.len(),
                    });
                    self.lower_stmts(body);
                    self.loop_stack.pop();
                    if !self.terminated {
                        self.terminate(Terminator::Jump { target: step_bb });
                    }

                    // step: idx = idx + 1 -> header
                    self.switch_to(step_bb);
                    let next_idx = self.alloc_reg();
                    self.emit(MirInst::Binary {
                        dst: next_idx,
                        op: BinOp::Add,
                        left: idx_reg,
                        right: one_reg,
                    });
                    self.emit(MirInst::Copy {
                        dst: idx_reg,
                        src: next_idx,
                    });
                    self.terminate(Terminator::Jump { target: header_bb });

                    self.switch_to(exit_bb);
                }
                Stmt::While {
                    cond,
                    max_iters,
                    body,
                    ..
                } => {
                    let counter_reg = self.alloc_reg();
                    self.emit(MirInst::ConstInt {
                        dst: counter_reg,
                        value: 0,
                    });
                    let one_reg = self.alloc_reg();
                    self.emit(MirInst::ConstInt {
                        dst: one_reg,
                        value: 1,
                    });
                    let limit_reg = max_iters.map(|n| {
                        let r = self.alloc_reg();
                        self.emit(MirInst::ConstInt { dst: r, value: n });
                        r
                    });

                    let header_bb = self.new_block();
                    let body_bb = self.new_block();
                    let step_bb = self.new_block();
                    let exit_bb = self.new_block();

                    self.terminate(Terminator::Jump { target: header_bb });

                    self.switch_to(header_bb);
                    let cond_reg = if let Some(lim) = limit_reg {
                        let bound_ok = self.alloc_reg();
                        self.emit(MirInst::Binary {
                            dst: bound_ok,
                            op: BinOp::Lt,
                            left: counter_reg,
                            right: lim,
                        });
                        let user_cond = self.lower_expr(cond);
                        let both = self.alloc_reg();
                        self.emit(MirInst::Binary {
                            dst: both,
                            op: BinOp::And,
                            left: bound_ok,
                            right: user_cond,
                        });
                        both
                    } else {
                        self.lower_expr(cond)
                    };
                    self.terminate(Terminator::Branch {
                        cond: cond_reg,
                        then_bb: body_bb,
                        else_bb: exit_bb,
                    });

                    self.switch_to(body_bb);
                    self.loop_stack.push(LoopTargets {
                        continue_bb: step_bb,
                        break_bb: exit_bb,
                        try_depth: self.try_stack.len(),
                    });
                    self.lower_stmts(body);
                    self.loop_stack.pop();
                    if !self.terminated {
                        self.terminate(Terminator::Jump { target: step_bb });
                    }

                    self.switch_to(step_bb);
                    let next_c = self.alloc_reg();
                    self.emit(MirInst::Binary {
                        dst: next_c,
                        op: BinOp::Add,
                        left: counter_reg,
                        right: one_reg,
                    });
                    self.emit(MirInst::Copy {
                        dst: counter_reg,
                        src: next_c,
                    });
                    self.terminate(Terminator::Jump { target: header_bb });

                    self.switch_to(exit_bb);
                }
                Stmt::Break { .. } => {
                    if let Some(t) = self.loop_stack.last().map(|l| (l.break_bb, l.try_depth)) {
                        for _ in 0..self.try_stack.len().saturating_sub(t.1) {
                            self.emit(MirInst::TryExit);
                        }
                        self.terminate(Terminator::Jump { target: t.0 });
                    }
                }
                Stmt::Continue { .. } => {
                    if let Some(t) = self.loop_stack.last().map(|l| (l.continue_bb, l.try_depth)) {
                        for _ in 0..self.try_stack.len().saturating_sub(t.1) {
                            self.emit(MirInst::TryExit);
                        }
                        self.terminate(Terminator::Jump { target: t.0 });
                    }
                }
                Stmt::Parallel { bindings, .. } => {
                    let mut par_items = Vec::new();
                    let mut fallback_bindings = Vec::new();

                    for (name, expr, _) in bindings {
                        let slot = if let Some(&existing) = self.vars.get(name) {
                            existing
                        } else {
                            let r = self.alloc_reg();
                            self.vars.insert(name.clone(), r);
                            r
                        };

                        if let Some((kind, callee, raw_args)) = self.extract_parallel_call(expr) {
                            let mut lowered_args = Vec::with_capacity(raw_args.len());
                            for a in raw_args {
                                let r = self.lower_expr(&a.value);
                                lowered_args.push((a.name, r));
                            }
                            par_items.push(ParallelItem {
                                dst: slot,
                                kind,
                                name: callee,
                                args: lowered_args,
                            });
                        } else {
                            fallback_bindings.push((slot, expr));
                        }
                    }

                    if !par_items.is_empty() {
                        self.emit(MirInst::ParallelInvoke { items: par_items });
                    }
                    for (slot, expr) in fallback_bindings {
                        let v = self.lower_expr(expr);
                        self.emit(MirInst::Copy { dst: slot, src: v });
                    }
                }
                Stmt::Return { value, .. } => {
                    let v = match value {
                        Some(expr) => self.lower_expr(expr),
                        None => {
                            let r = self.alloc_reg();
                            self.emit(MirInst::ConstNull { dst: r });
                            r
                        }
                    };
                    // 若在 `尝试` 块内提前返回，退出所有未闭合的 try 深度，防止运行时 try_depth 泄漏
                    for _ in 0..self.try_stack.len() {
                        self.emit(MirInst::TryExit);
                    }
                    self.terminate(Terminator::Return { value: v });
                }
                Stmt::Expr { expr, .. } => {
                    self.lower_expr(expr);
                }
            }
        }
    }

    fn lower_expr(&mut self, expr: &Expr) -> Reg {
        match &expr.kind {
            ExprKind::Int(v) => {
                let dst = self.alloc_reg();
                self.emit(MirInst::ConstInt { dst, value: *v });
                dst
            }
            ExprKind::Float(v) => {
                let dst = self.alloc_reg();
                self.emit(MirInst::ConstFloat { dst, value: *v });
                dst
            }
            ExprKind::Bool(v) => {
                let dst = self.alloc_reg();
                self.emit(MirInst::ConstBool { dst, value: *v });
                dst
            }
            ExprKind::Null => {
                let dst = self.alloc_reg();
                self.emit(MirInst::ConstNull { dst });
                dst
            }
            ExprKind::String(s) => self.lower_interpolated_string(s),
            ExprKind::Ident(name) => {
                if let Some(&r) = self.vars.get(name) {
                    r
                } else if let Some((enum_name, fields)) = self.sema.enum_variants.get(name) {
                    if fields.is_empty() {
                        let dst = self.alloc_reg();
                        self.emit(MirInst::EnumNew {
                            dst,
                            type_name: enum_name.clone(),
                            variant: name.clone(),
                            fields: Vec::new(),
                        });
                        dst
                    } else {
                        let dst = self.alloc_reg();
                        self.emit(MirInst::ConstNull { dst });
                        dst
                    }
                } else if let Some(fdecl) = self.sema.flows.get(name) {
                    let dst = self.alloc_reg();
                    self.emit(MirInst::MakeClosure {
                        dst,
                        func_name: name.clone(),
                        param_count: fdecl.params.len(),
                        captures: Vec::new(),
                        has_captures: false,
                    });
                    dst
                } else {
                    let dst = self.alloc_reg();
                    self.emit(MirInst::ConstNull { dst });
                    dst
                }
            }
            ExprKind::List(items) => {
                let item_regs: Vec<Reg> = items.iter().map(|e| self.lower_expr(e)).collect();
                let dst = self.alloc_reg();
                self.emit(MirInst::ListNew {
                    dst,
                    items: item_regs,
                });
                dst
            }
            ExprKind::MapInit(pairs) => {
                let lowered: Vec<(Reg, Reg)> = pairs
                    .iter()
                    .map(|(k, v)| (self.lower_expr(k), self.lower_expr(v)))
                    .collect();
                let dst = self.alloc_reg();
                self.emit(MirInst::MapNew {
                    dst,
                    pairs: lowered,
                });
                dst
            }
            ExprKind::StructInit { name, fields } => {
                let lowered: Vec<(String, Reg)> = fields
                    .iter()
                    .map(|(k, v)| (k.clone(), self.lower_expr(v)))
                    .collect();
                let dst = self.alloc_reg();
                self.emit(MirInst::StructNew {
                    dst,
                    name: name.clone(),
                    fields: lowered,
                });
                dst
            }
            ExprKind::Index { target, index } => {
                let t = self.lower_expr(target);
                let i = self.lower_expr(index);
                let dst = self.alloc_reg();
                self.emit(MirInst::IndexGet {
                    dst,
                    target: t,
                    index: i,
                });
                dst
            }
            ExprKind::FieldAccess { object, field } => {
                // 支持命名空间常量访问 `模块.常量名` 及代数枚举无参变体 `枚举名.变体名`
                if let ExprKind::Ident(mod_name) = &object.kind {
                    let qual = format!("{}.{}", mod_name, field);
                    if let Some(&r) = self.vars.get(&qual) {
                        return r;
                    }
                    if !self.vars.contains_key(mod_name) {
                        if let Some((enum_name, fields)) = self.sema.enum_variants.get(&qual) {
                            if fields.is_empty() {
                                let dst = self.alloc_reg();
                                self.emit(MirInst::EnumNew {
                                    dst,
                                    type_name: enum_name.clone(),
                                    variant: field.clone(),
                                    fields: Vec::new(),
                                });
                                return dst;
                            }
                        }
                    }
                }
                let obj = self.lower_expr(object);
                let dst = self.alloc_reg();
                self.emit(MirInst::FieldGet {
                    dst,
                    object: obj,
                    field: field.clone(),
                });
                dst
            }
            ExprKind::OptionalFieldAccess { object, field } => {
                let obj = self.lower_expr(object);
                let dst = self.alloc_reg();
                self.emit(MirInst::FieldGet {
                    dst,
                    object: obj,
                    field: field.clone(),
                });
                dst
            }
            ExprKind::TryPropagate { expr: inner } => {
                let val = self.lower_expr(inner);
                let dst = self.alloc_reg();
                // 1. 若值为 无 -> 立即提前返回 无
                let null_r = self.alloc_reg();
                self.emit(MirInst::ConstNull { dst: null_r });
                let is_null = self.alloc_reg();
                self.emit(MirInst::Binary {
                    dst: is_null,
                    op: BinOp::Eq,
                    left: val,
                    right: null_r,
                });
                let null_ret_bb = self.new_block();
                let non_null_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: is_null,
                    then_bb: null_ret_bb,
                    else_bb: non_null_bb,
                });
                self.switch_to(null_ret_bb);
                self.terminate(Terminator::Return { value: val });

                // 2. 若值为 失败(...) -> 立即提前返回 失败(...)
                self.switch_to(non_null_bb);
                let is_err = self.alloc_reg();
                self.emit(MirInst::EnumIsVariant {
                    dst: is_err,
                    value: val,
                    variant: "失败".to_string(),
                });
                let err_ret_bb = self.new_block();
                let ok_check_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: is_err,
                    then_bb: err_ret_bb,
                    else_bb: ok_check_bb,
                });
                self.switch_to(err_ret_bb);
                self.terminate(Terminator::Return { value: val });

                // 3. 若值为 成功(v) -> 解包字段 0；否则透传原值
                self.switch_to(ok_check_bb);
                let is_ok = self.alloc_reg();
                self.emit(MirInst::EnumIsVariant {
                    dst: is_ok,
                    value: val,
                    variant: "成功".to_string(),
                });
                let unwrap_bb = self.new_block();
                let pass_bb = self.new_block();
                let merge_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: is_ok,
                    then_bb: unwrap_bb,
                    else_bb: pass_bb,
                });
                self.switch_to(unwrap_bb);
                let payload = self.alloc_reg();
                self.emit(MirInst::EnumField {
                    dst: payload,
                    value: val,
                    index: 0,
                });
                self.emit(MirInst::Copy { dst, src: payload });
                self.terminate(Terminator::Jump { target: merge_bb });

                self.switch_to(pass_bb);
                self.emit(MirInst::Copy { dst, src: val });
                self.terminate(Terminator::Jump { target: merge_bb });

                self.switch_to(merge_bb);
                dst
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s = self.lower_expr(start);
                let mut e = self.lower_expr(end);
                if *inclusive {
                    let one = self.alloc_reg();
                    self.emit(MirInst::ConstInt { dst: one, value: 1 });
                    let inc = self.alloc_reg();
                    self.emit(MirInst::Binary {
                        dst: inc,
                        op: BinOp::Add,
                        left: e,
                        right: one,
                    });
                    e = inc;
                }
                let dst = self.alloc_reg();
                self.emit(MirInst::CallBuiltin {
                    dst,
                    name: "__range".into(),
                    args: vec![s, e],
                });
                dst
            }
            ExprKind::Unary { op, expr: inner } => {
                let src = self.lower_expr(inner);
                let dst = self.alloc_reg();
                self.emit(MirInst::Unary { dst, op: *op, src });
                dst
            }
            ExprKind::Binary { op, left, right } => match op {
                // 真短路求值：`假 ＆＆ 右` 不求值右侧；`真 、、 右` 不求值右侧；`非无 ？？ 右` 不求值右侧
                BinOp::And => {
                    let l = self.lower_expr(left);
                    let res = self.alloc_reg();
                    self.emit(MirInst::ConstBool {
                        dst: res,
                        value: false,
                    });
                    let rhs_bb = self.new_block();
                    let merge_bb = self.new_block();
                    self.terminate(Terminator::Branch {
                        cond: l,
                        then_bb: rhs_bb,
                        else_bb: merge_bb,
                    });
                    self.switch_to(rhs_bb);
                    let r = self.lower_expr(right);
                    let both = self.alloc_reg();
                    self.emit(MirInst::Binary {
                        dst: both,
                        op: BinOp::And,
                        left: l,
                        right: r,
                    });
                    self.emit(MirInst::Copy {
                        dst: res,
                        src: both,
                    });
                    if !self.terminated {
                        self.terminate(Terminator::Jump { target: merge_bb });
                    }
                    self.switch_to(merge_bb);
                    res
                }
                BinOp::Or => {
                    let l = self.lower_expr(left);
                    let res = self.alloc_reg();
                    self.emit(MirInst::ConstBool {
                        dst: res,
                        value: true,
                    });
                    let rhs_bb = self.new_block();
                    let merge_bb = self.new_block();
                    self.terminate(Terminator::Branch {
                        cond: l,
                        then_bb: merge_bb,
                        else_bb: rhs_bb,
                    });
                    self.switch_to(rhs_bb);
                    let r = self.lower_expr(right);
                    let either = self.alloc_reg();
                    self.emit(MirInst::Binary {
                        dst: either,
                        op: BinOp::Or,
                        left: l,
                        right: r,
                    });
                    self.emit(MirInst::Copy {
                        dst: res,
                        src: either,
                    });
                    if !self.terminated {
                        self.terminate(Terminator::Jump { target: merge_bb });
                    }
                    self.switch_to(merge_bb);
                    res
                }
                BinOp::Coalesce => {
                    let l = self.lower_expr(left);
                    let res = self.alloc_reg();
                    self.emit(MirInst::Copy { dst: res, src: l });
                    let null_r = self.alloc_reg();
                    self.emit(MirInst::ConstNull { dst: null_r });
                    let is_null = self.alloc_reg();
                    self.emit(MirInst::Binary {
                        dst: is_null,
                        op: BinOp::Eq,
                        left: l,
                        right: null_r,
                    });
                    let rhs_bb = self.new_block();
                    let merge_bb = self.new_block();
                    self.terminate(Terminator::Branch {
                        cond: is_null,
                        then_bb: rhs_bb,
                        else_bb: merge_bb,
                    });
                    self.switch_to(rhs_bb);
                    let r = self.lower_expr(right);
                    self.emit(MirInst::Copy { dst: res, src: r });
                    if !self.terminated {
                        self.terminate(Terminator::Jump { target: merge_bb });
                    }
                    self.switch_to(merge_bb);
                    res
                }
                _ => {
                    let l = self.lower_expr(left);
                    let r = self.lower_expr(right);
                    let dst = self.alloc_reg();
                    self.emit(MirInst::Binary {
                        dst,
                        op: *op,
                        left: l,
                        right: r,
                    });
                    if matches!(op, BinOp::Div | BinOp::Mod) {
                        self.emit_unwind_check();
                    }
                    dst
                }
            },
            ExprKind::Call {
                callee,
                args,
                is_tool,
            } => self.lower_call(callee, args, *is_tool),
            ExprKind::MethodCall {
                object,
                method,
                args,
            } => {
                let recv_type = self.infer_expr_nominal_type(object);
                let obj = self.lower_expr(object);
                let lowered_args: Vec<(Option<String>, Reg)> = args
                    .iter()
                    .map(|a| (a.name.clone(), self.lower_expr(&a.value)))
                    .collect();
                let arg_regs =
                    self.resolve_method_args(recv_type.as_deref(), method, &lowered_args);
                let dst = self.alloc_reg();
                self.emit(MirInst::CallMethod {
                    dst,
                    object: obj,
                    method: method.clone(),
                    args: arg_regs,
                });
                self.emit_unwind_check();
                dst
            }
            ExprKind::Pipe {
                input,
                callee,
                extra_args,
            } => {
                let first_arg = CallArg {
                    name: None,
                    value: (**input).clone(),
                    span: input.span,
                };
                let mut all_args = vec![first_arg];
                all_args.extend(extra_args.iter().cloned());
                self.lower_call(callee, &all_args, false)
            }
            ExprKind::Env { key } => {
                let key_reg = self.alloc_reg();
                self.emit(MirInst::ConstStr {
                    dst: key_reg,
                    value: key.clone(),
                });
                let dst = self.alloc_reg();
                self.emit(MirInst::CallBuiltin {
                    dst,
                    name: "__env_get".into(),
                    args: vec![key_reg],
                });
                dst
            }
            ExprKind::ParallelFor {
                item,
                val_item,
                iterable,
                concurrency,
                body,
            } => {
                let iter_reg = self.lower_expr(iterable);
                let conc_reg = match concurrency {
                    Some(c) => self.lower_expr(c),
                    None => {
                        let r = self.alloc_reg();
                        self.emit(MirInst::ConstInt { dst: r, value: 4 });
                        r
                    }
                };

                // 按字典序捕获外层作用域全部可读变量（打包进列表传给并发体函数）
                let mut cap_pairs: Vec<(String, Reg)> = self
                    .vars
                    .iter()
                    .filter(|(k, _)| {
                        k.as_str() != item.as_str()
                            && val_item.as_deref() != Some(k.as_str())
                    })
                    .map(|(k, &r)| (k.clone(), r))
                    .collect();
                cap_pairs.sort_by(|a, b| a.0.cmp(&b.0));

                let helper_id = *self.par_counter;
                *self.par_counter += 1;
                let helper_name = format!("__par_body_{}", helper_id);

                let val_param = val_item
                    .clone()
                    .unwrap_or_else(|| "__par_unused_val".to_string());
                let caps_param = "__par_caps".to_string();

                let mut sub = FuncBuilder::new(
                    helper_name.clone(),
                    vec![item.clone(), val_param, caps_param.clone()],
                    self.sema,
                    self.extra_funcs,
                    self.par_counter,
                );
                let caps_reg = sub.vars[&caps_param];
                for (idx, (cap_name, _)) in cap_pairs.iter().enumerate() {
                    let idx_r = sub.alloc_reg();
                    sub.emit(MirInst::ConstInt {
                        dst: idx_r,
                        value: idx as i64,
                    });
                    let slot = sub.alloc_reg();
                    sub.emit(MirInst::IndexGet {
                        dst: slot,
                        target: caps_reg,
                        index: idx_r,
                    });
                    sub.vars.insert(cap_name.clone(), slot);
                }

                // 若末条语句为纯表达式且未显式返回，自动将其值作为本项产出
                if let Some((Stmt::Expr { expr: tail_e, .. }, init_stmts)) = body.split_last() {
                    sub.lower_stmts(init_stmts);
                    if !sub.terminated {
                        let tail_r = sub.lower_expr(tail_e);
                        sub.terminate(Terminator::Return { value: tail_r });
                    }
                } else {
                    sub.lower_stmts(body);
                }

                let finished = sub.finish();
                self.extra_funcs.push(finished);

                let dst = self.alloc_reg();
                self.emit(MirInst::ParallelMap {
                    dst,
                    func_name: helper_name,
                    iterable: iter_reg,
                    concurrency: conc_reg,
                    captures: cap_pairs.into_iter().map(|(_, r)| r).collect(),
                    has_kv: val_item.is_some(),
                });
                dst
            }
            ExprKind::Lambda { params, body, .. } => {
                // 捕获外层作用域中不与参数同名的全部变量
                let mut cap_pairs: Vec<(String, Reg)> = self
                    .vars
                    .iter()
                    .filter(|(k, _)| !params.iter().any(|p| p == *k))
                    .map(|(k, &r)| (k.clone(), r))
                    .collect();
                cap_pairs.sort_by(|a, b| a.0.cmp(&b.0));

                let helper_id = *self.par_counter;
                *self.par_counter += 1;
                let helper_name = format!("__closure_{}", helper_id);
                let caps_param = "__closure_caps".to_string();

                let mut fn_params = params.clone();
                fn_params.push(caps_param.clone());

                let mut sub = FuncBuilder::new(
                    helper_name.clone(),
                    fn_params,
                    self.sema,
                    self.extra_funcs,
                    self.par_counter,
                );
                let caps_reg = sub.vars[&caps_param];
                for (idx, (cap_name, _)) in cap_pairs.iter().enumerate() {
                    let idx_r = sub.alloc_reg();
                    sub.emit(MirInst::ConstInt {
                        dst: idx_r,
                        value: idx as i64,
                    });
                    let slot = sub.alloc_reg();
                    sub.emit(MirInst::IndexGet {
                        dst: slot,
                        target: caps_reg,
                        index: idx_r,
                    });
                    sub.vars.insert(cap_name.clone(), slot);
                }

                if let Some((Stmt::Expr { expr: tail_e, .. }, init_stmts)) = body.split_last() {
                    sub.lower_stmts(init_stmts);
                    if !sub.terminated {
                        let tail_r = sub.lower_expr(tail_e);
                        sub.terminate(Terminator::Return { value: tail_r });
                    }
                } else {
                    sub.lower_stmts(body);
                }

                let finished = sub.finish();
                self.extra_funcs.push(finished);

                let dst = self.alloc_reg();
                self.emit(MirInst::MakeClosure {
                    dst,
                    func_name: helper_name,
                    param_count: params.len(),
                    captures: cap_pairs.into_iter().map(|(_, r)| r).collect(),
                    has_captures: true,
                });
                dst
            }
        }
    }

    /// 普通流程字符串自动插值（支持 {{变量}}、{{对象.字段}}、【【变量】】、【【对象。字段】】）
    fn lower_interpolated_string(&mut self, raw: &str) -> Reg {
        let mut parts: Vec<Reg> = Vec::new();
        let mut rest = raw;
        let mut any_interp = false;

        while !rest.is_empty() {
            let next_b = rest.find("【【").map(|i| (i, "【【", "】】"));
            let next_c = rest.find("｛｛").map(|i| (i, "｛｛", "｝｝"));
            let chosen = [next_b, next_c]
                .into_iter()
                .flatten()
                .min_by_key(|(i, _, _)| *i);

            let Some((start, open, close)) = chosen else {
                let r = self.alloc_reg();
                self.emit(MirInst::ConstStr {
                    dst: r,
                    value: rest.to_string(),
                });
                parts.push(r);
                break;
            };

            let after_open = &rest[start + open.len()..];
            let Some(end_rel) = after_open.find(close) else {
                let r = self.alloc_reg();
                self.emit(MirInst::ConstStr {
                    dst: r,
                    value: rest.to_string(),
                });
                parts.push(r);
                break;
            };

            let expr_str = after_open[..end_rel].trim();
            // 解析 `变量` 或 `变量.字段` / `变量。字段`
            let segments: Vec<&str> = expr_str
                .split(['.', '。'])
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();

            // 优先支持命名空间常量插值 `【【模块。常量】】` 或 `【【模块。常量。字段】】`
            let resolved_root: Option<(Reg, usize)> = if segments.len() >= 2 {
                let qual = format!("{}.{}", segments[0], segments[1]);
                if let Some(&r) = self.vars.get(&qual) {
                    Some((r, 2))
                } else {
                    self.vars.get(segments[0]).copied().map(|r| (r, 1))
                }
            } else {
                segments
                    .first()
                    .and_then(|s| self.vars.get(*s).copied().map(|r| (r, 1)))
            };

            if let Some((base_reg, field_start)) = resolved_root {
                any_interp = true;
                if start > 0 {
                    let pre = self.alloc_reg();
                    self.emit(MirInst::ConstStr {
                        dst: pre,
                        value: rest[..start].to_string(),
                    });
                    parts.push(pre);
                }
                let mut cur_reg = base_reg;
                for &field in &segments[field_start..] {
                    let next_reg = self.alloc_reg();
                    self.emit(MirInst::FieldGet {
                        dst: next_reg,
                        object: cur_reg,
                        field: field.to_string(),
                    });
                    cur_reg = next_reg;
                }
                let str_reg = self.alloc_reg();
                self.emit(MirInst::CallBuiltin {
                    dst: str_reg,
                    name: "转文本".into(),
                    args: vec![cur_reg],
                });
                parts.push(str_reg);
                rest = &after_open[end_rel + close.len()..];
                continue;
            }

            // 未命中局部变量时保持原字面量
            let literal_end = start + open.len() + end_rel + close.len();
            let pre = self.alloc_reg();
            self.emit(MirInst::ConstStr {
                dst: pre,
                value: rest[..literal_end].to_string(),
            });
            parts.push(pre);
            rest = &rest[literal_end..];
        }

        if !any_interp || parts.is_empty() {
            let dst = self.alloc_reg();
            self.emit(MirInst::ConstStr {
                dst,
                value: raw.to_string(),
            });
            return dst;
        }

        let mut acc = parts[0];
        for &p in &parts[1..] {
            let next = self.alloc_reg();
            self.emit(MirInst::Binary {
                dst: next,
                op: BinOp::Add,
                left: acc,
                right: p,
            });
            acc = next;
        }
        acc
    }

    fn extract_parallel_call(
        &self,
        expr: &Expr,
    ) -> Option<(ParallelKind, String, Vec<CallArg>)> {
        match &expr.kind {
            ExprKind::Call {
                callee,
                args,
                is_tool,
            } => {
                if *is_tool || self.sema.tools.contains_key(callee) {
                    Some((ParallelKind::Tool, callee.clone(), args.clone()))
                } else if self.sema.tasks.contains_key(callee) {
                    Some((ParallelKind::Task, callee.clone(), args.clone()))
                } else {
                    None
                }
            }
            ExprKind::Pipe {
                input,
                callee,
                extra_args,
            } => {
                let kind = if self.sema.tools.contains_key(callee) {
                    ParallelKind::Tool
                } else if self.sema.tasks.contains_key(callee) {
                    ParallelKind::Task
                } else {
                    return None;
                };
                let mut all = vec![CallArg {
                    name: None,
                    value: (**input).clone(),
                    span: input.span,
                }];
                all.extend(extra_args.iter().cloned());
                Some((kind, callee.clone(), all))
            }
            _ => None,
        }
    }

    fn lower_call(&mut self, callee: &str, args: &[CallArg], is_tool: bool) -> Reg {
        let mut lowered_args = Vec::with_capacity(args.len());
        for a in args {
            let r = self.lower_expr(&a.value);
            lowered_args.push((a.name.clone(), r));
        }
        let dst = self.alloc_reg();
        if is_tool || self.sema.tools.contains_key(callee) {
            if let Some(tdecl) = self.sema.tools.get(callee) {
                self.fill_default_named_args(&tdecl.params, &mut lowered_args);
            }
            self.emit(MirInst::CallTool {
                dst,
                tool_name: callee.to_string(),
                args: lowered_args,
            });
        } else if self.sema.tasks.contains_key(callee) {
            if let Some(tdecl) = self.sema.tasks.get(callee) {
                self.fill_default_named_args(&tdecl.params, &mut lowered_args);
            }
            self.emit(MirInst::InvokeTask {
                dst,
                task_name: callee.to_string(),
                args: lowered_args,
            });
        } else if let Some(fdecl) = self.sema.flows.get(callee) {
            let pos_args = self.resolve_flow_args(&fdecl.params, &lowered_args);
            self.emit(MirInst::CallFlow {
                dst,
                flow_name: callee.to_string(),
                args: pos_args,
            });
        } else if let Some((enum_name, _)) = self.sema.enum_variants.get(callee) {
            let short_v = callee
                .rsplit_once('.')
                .map(|(_, v)| v)
                .unwrap_or(callee)
                .to_string();
            let field_regs = lowered_args.into_iter().map(|(_, r)| r).collect();
            self.emit(MirInst::EnumNew {
                dst,
                type_name: enum_name.clone(),
                variant: short_v,
                fields: field_regs,
            });
        } else if let Some((recv_name, method_name)) = callee.split_once('.') {
            if let Some(&recv_reg) = self.vars.get(recv_name) {
                let recv_type = self.var_types.get(recv_name).cloned();
                let pos_args =
                    self.resolve_method_args(recv_type.as_deref(), method_name, &lowered_args);
                self.emit(MirInst::CallMethod {
                    dst,
                    object: recv_reg,
                    method: method_name.to_string(),
                    args: pos_args,
                });
            } else {
                let pos_args = lowered_args.into_iter().map(|(_, r)| r).collect();
                self.emit(MirInst::CallBuiltin {
                    dst,
                    name: callee.to_string(),
                    args: pos_args,
                });
            }
        } else if let Some(&callee_reg) = self.vars.get(callee) {
            let pos_args = lowered_args.into_iter().map(|(_, r)| r).collect();
            self.emit(MirInst::CallClosure {
                dst,
                callee: callee_reg,
                args: pos_args,
            });
        } else {
            let pos_args = lowered_args.into_iter().map(|(_, r)| r).collect();
            self.emit(MirInst::CallBuiltin {
                dst,
                name: callee.to_string(),
                args: pos_args,
            });
        }
        if !matches!(
            callee,
            "__iter_item" | "__iter_key" | "__iter_val" | "__env_get" | "长度" | "转文本"
        ) && !self.sema.enum_variants.contains_key(callee)
        {
            self.emit_unwind_check();
        }
        dst
    }

    fn emit_unwind_check(&mut self) {
        if self.terminated {
            return;
        }
        let has_err = self.alloc_reg();
        self.emit(MirInst::TryHasErr { dst: has_err });
        let cont_bb = self.new_block();
        if let Some(&check_bb) = self.try_stack.last() {
            self.terminate(Terminator::Branch {
                cond: has_err,
                then_bb: check_bb,
                else_bb: cont_bb,
            });
        } else {
            let unwind_bb = self.new_block();
            self.terminate(Terminator::Branch {
                cond: has_err,
                then_bb: unwind_bb,
                else_bb: cont_bb,
            });
            self.switch_to(unwind_bb);
            let null_r = self.alloc_reg();
            self.emit(MirInst::ConstNull { dst: null_r });
            self.terminate(Terminator::Return { value: null_r });
        }
        self.switch_to(cont_bb);
    }

    /// 递归降级嵌套模式（支持多层 ADT 解构、字面量/变量子模式、范围模式 `a..b` / `a..=b`）
    fn lower_match_pattern(
        &mut self,
        val_reg: Reg,
        pat: &Expr,
        in_subpattern: bool,
        fail_bb: BlockId,
        bindings: &mut Vec<(String, Reg)>,
    ) {
        match &pat.kind {
            ExprKind::Ident(name) if name == "_" => {}
            ExprKind::Ident(name) if self.sema.enum_variants.contains_key(name) => {
                let eq = self.alloc_reg();
                self.emit(MirInst::EnumIsVariant {
                    dst: eq,
                    value: val_reg,
                    variant: name.clone(),
                });
                let ok_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: eq,
                    then_bb: ok_bb,
                    else_bb: fail_bb,
                });
                self.switch_to(ok_bb);
            }
            ExprKind::Ident(name) if in_subpattern => {
                bindings.push((name.clone(), val_reg));
            }
            ExprKind::FieldAccess { object, field } => {
                if let ExprKind::Ident(ename) = &object.kind {
                    let qual = format!("{}.{}", ename, field);
                    if self.sema.enum_variants.contains_key(&qual) {
                        let eq = self.alloc_reg();
                        self.emit(MirInst::EnumIsVariant {
                            dst: eq,
                            value: val_reg,
                            variant: field.clone(),
                        });
                        let ok_bb = self.new_block();
                        self.terminate(Terminator::Branch {
                            cond: eq,
                            then_bb: ok_bb,
                            else_bb: fail_bb,
                        });
                        self.switch_to(ok_bb);
                        return;
                    }
                }
                let pat_reg = self.lower_expr(pat);
                let eq = self.alloc_reg();
                self.emit(MirInst::Binary {
                    dst: eq,
                    op: BinOp::Eq,
                    left: val_reg,
                    right: pat_reg,
                });
                let ok_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: eq,
                    then_bb: ok_bb,
                    else_bb: fail_bb,
                });
                self.switch_to(ok_bb);
            }
            ExprKind::Call { callee, args, .. }
                if self.sema.enum_variants.contains_key(callee) =>
            {
                let short_v = callee
                    .rsplit_once('.')
                    .map(|(_, v)| v)
                    .unwrap_or(callee)
                    .to_string();
                let eq = self.alloc_reg();
                self.emit(MirInst::EnumIsVariant {
                    dst: eq,
                    value: val_reg,
                    variant: short_v,
                });
                let ok_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: eq,
                    then_bb: ok_bb,
                    else_bb: fail_bb,
                });
                self.switch_to(ok_bb);
                for (fidx, a) in args.iter().enumerate() {
                    let freg = self.alloc_reg();
                    self.emit(MirInst::EnumField {
                        dst: freg,
                        value: val_reg,
                        index: fidx,
                    });
                    self.lower_match_pattern(freg, &a.value, true, fail_bb, bindings);
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s_reg = self.lower_expr(start);
                let e_reg = self.lower_expr(end);
                let ge_reg = self.alloc_reg();
                self.emit(MirInst::Binary {
                    dst: ge_reg,
                    op: BinOp::Ge,
                    left: val_reg,
                    right: s_reg,
                });
                let check_hi_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: ge_reg,
                    then_bb: check_hi_bb,
                    else_bb: fail_bb,
                });
                self.switch_to(check_hi_bb);
                let hi_reg = self.alloc_reg();
                self.emit(MirInst::Binary {
                    dst: hi_reg,
                    op: if *inclusive { BinOp::Le } else { BinOp::Lt },
                    left: val_reg,
                    right: e_reg,
                });
                let ok_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: hi_reg,
                    then_bb: ok_bb,
                    else_bb: fail_bb,
                });
                self.switch_to(ok_bb);
            }
            _ => {
                let pat_reg = self.lower_expr(pat);
                let eq = self.alloc_reg();
                self.emit(MirInst::Binary {
                    dst: eq,
                    op: BinOp::Eq,
                    left: val_reg,
                    right: pat_reg,
                });
                let ok_bb = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: eq,
                    then_bb: ok_bb,
                    else_bb: fail_bb,
                });
                self.switch_to(ok_bb);
            }
        }
    }

    #[allow(dead_code)]
    fn extract_adt_match_pattern(&self, pat: &Expr) -> Option<(String, Vec<String>)> {
        match &pat.kind {
            ExprKind::Call { callee, args, .. } => {
                if self.sema.enum_variants.contains_key(callee) {
                    let short_v = callee
                        .rsplit_once('.')
                        .map(|(_, v)| v)
                        .unwrap_or(callee)
                        .to_string();
                    let bindings = args
                        .iter()
                        .map(|a| match &a.value.kind {
                            ExprKind::Ident(n) => n.clone(),
                            _ => "_".to_string(),
                        })
                        .collect();
                    return Some((short_v, bindings));
                }
                None
            }
            ExprKind::Ident(vname) => {
                if self.sema.enum_variants.contains_key(vname) {
                    Some((vname.clone(), Vec::new()))
                } else {
                    None
                }
            }
            ExprKind::FieldAccess { object, field } => {
                if let ExprKind::Ident(ename) = &object.kind {
                    let qual = format!("{}.{}", ename, field);
                    if self.sema.enum_variants.contains_key(&qual) {
                        return Some((field.clone(), Vec::new()));
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn fill_default_named_args(
        &mut self,
        params: &[Param],
        lowered_args: &mut Vec<(Option<String>, Reg)>,
    ) {
        for (idx, p) in params.iter().enumerate() {
            let provided_by_name = lowered_args
                .iter()
                .any(|(n, _)| n.as_deref() == Some(p.name.as_str()));
            let provided_by_pos = idx < lowered_args.len() && lowered_args[idx].0.is_none();
            if !provided_by_name && !provided_by_pos {
                if let Some(def) = &p.default {
                    let r = self.lower_expr(def);
                    lowered_args.push((Some(p.name.clone()), r));
                }
            }
        }
    }

    fn resolve_flow_args(
        &mut self,
        params: &[Param],
        lowered_args: &[(Option<String>, Reg)],
    ) -> Vec<Reg> {
        let mut out = Vec::with_capacity(params.len());
        for (idx, p) in params.iter().enumerate() {
            if let Some((_, r)) = lowered_args
                .iter()
                .find(|(n, _)| n.as_deref() == Some(p.name.as_str()))
            {
                out.push(*r);
            } else if idx < lowered_args.len() && lowered_args[idx].0.is_none() {
                out.push(lowered_args[idx].1);
            } else if let Some(def) = &p.default {
                out.push(self.lower_expr(def));
            } else {
                let r = self.alloc_reg();
                self.emit(MirInst::ConstNull { dst: r });
                out.push(r);
            }
        }
        out
    }

    fn finish(mut self) -> MirFunc {
        if !self.terminated {
            let null_r = self.alloc_reg();
            self.emit(MirInst::ConstNull { dst: null_r });
            self.terminate(Terminator::Return { value: null_r });
        }
        MirFunc {
            name: self.name,
            params: self.params,
            num_regs: self.next_reg,
            blocks: self.blocks,
        }
    }
}

impl fmt::Display for MirModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "=== Ling-MIR v2.2 模块 ===")?;
        writeln!(
            f,
            "元数据: {} 个模型, {} 个策略, {} 个结构, {} 个任务, {} 个工具, {} 个流程, {} 个测试\n",
            self.models.len(),
            self.policies.len(),
            self.structs.len(),
            self.tasks.len(),
            self.tools.len(),
            self.functions.len().saturating_sub(self.tests.len()),
            self.tests.len()
        )?;
        for func in &self.functions {
            writeln!(f, "fn {}({}) {{", func.name, func.params.join(", "))?;
            for bb in &func.blocks {
                writeln!(f, "  bb{}:", bb.id)?;
                for inst in &bb.insts {
                    writeln!(f, "    {:?}", inst)?;
                }
                writeln!(f, "    {:?}", bb.terminator)?;
            }
            writeln!(f, "}}\n")?;
        }
        Ok(())
    }
}
