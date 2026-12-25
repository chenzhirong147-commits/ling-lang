use ling_ast::*;
use ling_span::{Diagnostic, Span};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default)]
pub struct SemaInfo {
    pub models: HashSet<String>,
    pub policies: HashSet<String>,
    pub structs: HashMap<String, StructDecl>,
    pub type_aliases: HashMap<String, TypeExpr>,
    pub enum_defs: HashMap<String, Vec<EnumVariantDef>>,
    pub enum_variants: HashMap<String, (String, Vec<TypeExpr>)>,
    pub impl_methods: HashMap<(String, String), FlowDecl>,
    pub consts: HashMap<String, ConstDecl>,
    pub tools: HashMap<String, ToolDecl>,
    pub tasks: HashMap<String, TaskDecl>,
    pub flows: HashMap<String, FlowDecl>,
}

impl SemaInfo {
    /// 递归展开类型别名（防循环），供语义检查与 MIR/SAP 统一使用
    pub fn resolve_type(&self, ty: &TypeExpr) -> TypeExpr {
        self.resolve_type_inner(ty, 0)
    }

    fn resolve_type_inner(&self, ty: &TypeExpr, depth: usize) -> TypeExpr {
        if depth > 16 {
            return ty.clone();
        }
        match ty {
            TypeExpr::Named(n) => {
                if let Some(target) = self.type_aliases.get(n) {
                    if matches!(target, TypeExpr::EnumVariants(_)) {
                        ty.clone()
                    } else {
                        self.resolve_type_inner(target, depth + 1)
                    }
                } else {
                    ty.clone()
                }
            }
            TypeExpr::Generic { name, args } => TypeExpr::Generic {
                name: name.clone(),
                args: args
                    .iter()
                    .map(|a| self.resolve_type_inner(a, depth + 1))
                    .collect(),
            },
            TypeExpr::List(inner) => TypeExpr::List(Box::new(self.resolve_type_inner(inner, depth + 1))),
            TypeExpr::Optional(inner) => {
                TypeExpr::Optional(Box::new(self.resolve_type_inner(inner, depth + 1)))
            }
            TypeExpr::Map(k, v) => TypeExpr::Map(
                Box::new(self.resolve_type_inner(k, depth + 1)),
                Box::new(self.resolve_type_inner(v, depth + 1)),
            ),
            TypeExpr::Union(items) => TypeExpr::Union(
                items
                    .iter()
                    .map(|it| self.resolve_type_inner(it, depth + 1))
                    .collect(),
            ),
            _ => ty.clone(),
        }
    }
}

/// 静态类型推导表示
#[derive(Debug, Clone, PartialEq, Eq)]
enum InferredTy {
    Void,
    Text,
    Int,
    Float,
    Bool,
    Image,
    File,
    Null,
    Struct(String),
    Adt(String),
    Enum(Vec<String>),
    List(Box<InferredTy>),
    Map(Box<InferredTy>, Box<InferredTy>),
    Optional(Box<InferredTy>),
    Unknown,
}

impl InferredTy {
    fn from_ast(ty: &TypeExpr, info: &SemaInfo) -> Self {
        let resolved = info.resolve_type(ty);
        match resolved {
            TypeExpr::Void => InferredTy::Void,
            TypeExpr::Text | TypeExpr::Literal(_) => InferredTy::Text,
            TypeExpr::Int | TypeExpr::IntRange { .. } => InferredTy::Int,
            TypeExpr::Float => InferredTy::Float,
            TypeExpr::Bool => InferredTy::Bool,
            TypeExpr::Image => InferredTy::Image,
            TypeExpr::File => InferredTy::File,
            TypeExpr::Named(n) => {
                if info.enum_defs.contains_key(&n) {
                    InferredTy::Adt(n)
                } else if info.structs.contains_key(&n) {
                    InferredTy::Struct(n)
                } else {
                    InferredTy::Unknown
                }
            }
            TypeExpr::Generic { name, .. } => {
                if info.enum_defs.contains_key(&name) {
                    InferredTy::Adt(name)
                } else if info.structs.contains_key(&name) {
                    InferredTy::Struct(name)
                } else {
                    InferredTy::Unknown
                }
            }
            TypeExpr::EnumVariants(_) => InferredTy::Unknown,
            TypeExpr::List(inner) => InferredTy::List(Box::new(Self::from_ast(&inner, info))),
            TypeExpr::Map(k, v) => InferredTy::Map(
                Box::new(Self::from_ast(&k, info)),
                Box::new(Self::from_ast(&v, info)),
            ),
            TypeExpr::Optional(inner) => {
                InferredTy::Optional(Box::new(Self::from_ast(&inner, info)))
            }
            TypeExpr::Union(items) => {
                if items.iter().all(|i| matches!(i, TypeExpr::Literal(_))) {
                    let lits: Vec<String> = items
                        .iter()
                        .filter_map(|i| match i {
                            TypeExpr::Literal(s) => Some(s.clone()),
                            _ => None,
                        })
                        .collect();
                    InferredTy::Enum(lits)
                } else {
                    InferredTy::Unknown
                }
            }
        }
    }

    fn is_compatible_with(&self, expected: &InferredTy) -> bool {
        if matches!(self, InferredTy::Unknown) || matches!(expected, InferredTy::Unknown) {
            return true;
        }
        match (self, expected) {
            (a, b) if a == b => true,
            (InferredTy::Null, InferredTy::Void) | (InferredTy::Void, InferredTy::Null) => true,
            (InferredTy::Enum(_), InferredTy::Text) | (InferredTy::Text, InferredTy::Enum(_)) => {
                true
            }
            (InferredTy::Null, InferredTy::Optional(_)) => true,
            (a, InferredTy::Optional(inner)) => a.is_compatible_with(inner),
            (InferredTy::Optional(inner), b) => inner.is_compatible_with(b),
            (InferredTy::Int, InferredTy::Float) => true,
            (InferredTy::Text, InferredTy::Image | InferredTy::File) => true,
            (InferredTy::List(a), InferredTy::List(b)) => a.is_compatible_with(b),
            (InferredTy::Map(ka, va), InferredTy::Map(kb, vb)) => {
                ka.is_compatible_with(kb) && va.is_compatible_with(vb)
            }
            _ => false,
        }
    }

    fn display_zh(&self) -> String {
        match self {
            InferredTy::Void => "无".into(),
            InferredTy::Text => "文本".into(),
            InferredTy::Int => "整数".into(),
            InferredTy::Float => "小数".into(),
            InferredTy::Bool => "布尔".into(),
            InferredTy::Image => "图片".into(),
            InferredTy::File => "文件".into(),
            InferredTy::Null => "无".into(),
            InferredTy::Struct(n) => format!("结构<{}>", n),
            InferredTy::Adt(n) => format!("枚举<{}>", n),
            InferredTy::Enum(opts) => opts.join(" | "),
            InferredTy::List(inner) => format!("{}[]", inner.display_zh()),
            InferredTy::Map(k, v) => format!("映射<{}, {}>", k.display_zh(), v.display_zh()),
            InferredTy::Optional(inner) => format!("{}?", inner.display_zh()),
            InferredTy::Unknown => "任意".into(),
        }
    }
}

pub fn check(program: &Program) -> Result<SemaInfo, Vec<Diagnostic>> {
    let mut info = SemaInfo::default();
    let mut diags = Vec::new();

    // 第一遍：收集顶层符号并检测重名
    for decl in &program.decls {
        match decl {
            TopDecl::Model(m) => {
                if !info.models.insert(m.name.clone()) {
                    diags.push(Diagnostic::error(
                        "E2001",
                        format!("模型 '{}' 重复定义", m.name),
                        m.span,
                    ));
                }
            }
            TopDecl::Policy(p) => {
                if !info.policies.insert(p.name.clone()) {
                    diags.push(Diagnostic::error(
                        "E2002",
                        format!("策略 '{}' 重复定义", p.name),
                        p.span,
                    ));
                }
            }
            TopDecl::Struct(s) => {
                if info.structs.insert(s.name.clone(), s.clone()).is_some() {
                    diags.push(Diagnostic::error(
                        "E2003",
                        format!("结构 '{}' 重复定义", s.name),
                        s.span,
                    ));
                }
            }
            TopDecl::TypeAlias(ta) => {
                if info
                    .type_aliases
                    .insert(ta.name.clone(), ta.ty.clone())
                    .is_some()
                {
                    diags.push(Diagnostic::error(
                        "E2003",
                        format!("类型别名 '{}' 重复定义", ta.name),
                        ta.span,
                    ));
                }
                if let TypeExpr::EnumVariants(variants) = &ta.ty {
                    info.enum_defs.insert(ta.name.clone(), variants.clone());
                    for v in variants {
                        info.enum_variants.insert(
                            v.name.clone(),
                            (ta.name.clone(), v.fields.clone()),
                        );
                        info.enum_variants.insert(
                            format!("{}.{}", ta.name, v.name),
                            (ta.name.clone(), v.fields.clone()),
                        );
                    }
                }
            }
            TopDecl::Const(c) => {
                if info.consts.insert(c.name.clone(), c.clone()).is_some() {
                    diags.push(Diagnostic::error(
                        "E2030",
                        format!("常量 '{}' 重复定义", c.name),
                        c.span,
                    ));
                }
            }
            TopDecl::Tool(t) => {
                if info.tools.insert(t.name.clone(), t.clone()).is_some() {
                    diags.push(Diagnostic::error(
                        "E2004",
                        format!("工具 '{}' 重复定义", t.name),
                        t.span,
                    ));
                }
            }
            TopDecl::Task(t) => {
                if info.tasks.insert(t.name.clone(), t.clone()).is_some() {
                    diags.push(Diagnostic::error(
                        "E2005",
                        format!("任务 '{}' 重复定义", t.name),
                        t.span,
                    ));
                }
            }
            TopDecl::Flow(f) => {
                if info.flows.insert(f.name.clone(), f.clone()).is_some() {
                    diags.push(Diagnostic::error(
                        "E2006",
                        format!("流程 '{}' 重复定义", f.name),
                        f.span,
                    ));
                }
            }
            TopDecl::Impl(im) => {
                for m in &im.methods {
                    let key = (im.target.clone(), m.name.clone());
                    if info.impl_methods.insert(key, m.clone()).is_some() {
                        diags.push(Diagnostic::error(
                            "E2006",
                            format!("类型 '{}' 的方法 '{}' 重复定义", im.target, m.name),
                            m.span,
                        ));
                    }
                }
            }
            TopDecl::Import(_) | TopDecl::Test(_) => {}
        }
    }

    // 预先推导所有顶层常量类型
    let mut global_env: HashMap<String, InferredTy> = HashMap::new();
    let mut global_consts: HashSet<String> = HashSet::new();
    for decl in &program.decls {
        if let TopDecl::Const(c) = decl {
            let inferred = infer_expr(&c.value, &global_env, &info, &mut diags);
            let final_ty = if let Some(ty) = &c.ty {
                validate_type(ty, c.span, &info, &mut diags);
                let expected = InferredTy::from_ast(ty, &info);
                if !inferred.is_compatible_with(&expected) {
                    diags.push(Diagnostic::error(
                        "E2022",
                        format!(
                            "常量 '{}' 声明类型为 {}，但初值类型为 {}",
                            c.name,
                            expected.display_zh(),
                            inferred.display_zh()
                        ),
                        c.value.span,
                    ));
                }
                expected
            } else {
                inferred
            };
            global_env.insert(c.name.clone(), final_ty);
            global_consts.insert(c.name.clone());
        }
    }

    // 第二遍：校验结构体、任务、流程（含深度表达式类型与字段存在性检查）
    for decl in &program.decls {
        match decl {
            TopDecl::TypeAlias(ta) => {
                validate_type_with_params(&ta.ty, ta.span, &info, &ta.type_params, &mut diags);
            }
            TopDecl::Struct(s) => {
                let mut seen_fields = HashSet::new();
                for f in &s.fields {
                    if !seen_fields.insert(&f.name) {
                        diags.push(Diagnostic::error(
                            "E2007",
                            format!("结构 '{}' 中字段 '{}' 重复定义", s.name, f.name),
                            f.span,
                        ));
                    }
                    validate_type_with_params(&f.ty, f.span, &info, &s.type_params, &mut diags);
                }
            }
            TopDecl::Tool(t) => {
                for p in &t.params {
                    validate_type(&p.ty, p.span, &info, &mut diags);
                }
                if let Some(rt) = &t.ret_ty {
                    validate_type(rt, t.span, &info, &mut diags);
                }
            }
            TopDecl::Task(t) => {
                for p in &t.params {
                    validate_type(&p.ty, p.span, &info, &mut diags);
                }
                validate_type(&t.ret_ty, t.span, &info, &mut diags);
                let mut has_prompt = false;
                for kv in &t.props {
                    if kv.key == "提示" {
                        has_prompt = true;
                    }
                    if kv.key == "使用" {
                        if let ExprKind::Ident(ref name) = kv.value.kind {
                            if !info.models.contains(name) && !info.policies.contains(name) {
                                diags.push(Diagnostic::error(
                                    "E2008",
                                    format!("任务 '{}' 引用了未定义的模型或策略 '{}'", t.name, name),
                                    kv.value.span,
                                ));
                            }
                        }
                    }
                    if kv.key == "允许工具" {
                        if let ExprKind::List(items) = &kv.value.kind {
                            for it in items {
                                if let ExprKind::Ident(ref tn) = it.kind {
                                    if !info.tools.contains_key(tn) {
                                        diags.push(Diagnostic::error(
                                            "E2019",
                                            format!(
                                                "任务 '{}' 的 允许工具 中引用了未声明的工具 '{}'",
                                                t.name, tn
                                            ),
                                            it.span,
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                if !has_prompt {
                    diags.push(Diagnostic::error(
                        "E2009",
                        format!("任务 '{}' 缺少必需属性 '提示:'", t.name),
                        t.span,
                    ));
                }
            }
            TopDecl::Flow(f) => {
                for p in &f.params {
                    validate_type_with_params(&p.ty, p.span, &info, &f.type_params, &mut diags);
                    if let Some(def) = &p.default {
                        let dt = infer_expr(def, &global_env, &info, &mut diags);
                        let expected = InferredTy::from_ast(&p.ty, &info);
                        if !dt.is_compatible_with(&expected) {
                            diags.push(Diagnostic::error(
                                "E2022",
                                format!(
                                    "参数 '{}' 默认值类型不匹配：期望 {}，实际为 {}",
                                    p.name,
                                    expected.display_zh(),
                                    dt.display_zh()
                                ),
                                def.span,
                            ));
                        }
                    }
                }
                validate_type_with_params(&f.ret_ty, f.span, &info, &f.type_params, &mut diags);
                let mut env: HashMap<String, InferredTy> = global_env.clone();
                let mut const_names = global_consts.clone();
                for p in &f.params {
                    env.insert(p.name.clone(), InferredTy::from_ast(&p.ty, &info));
                }
                let expected_ret = if f.name == "__repl_main" {
                    InferredTy::Unknown
                } else {
                    InferredTy::from_ast(&f.ret_ty, &info)
                };
                check_stmts(
                    &f.body,
                    &mut env,
                    &mut const_names,
                    &expected_ret,
                    0,
                    &info,
                    &mut diags,
                );
            }
            TopDecl::Impl(im) => {
                if !info.structs.contains_key(&im.target) && !info.enum_defs.contains_key(&im.target)
                {
                    diags.push(Diagnostic::error(
                        "E2010",
                        format!("实现块指向了未定义的结构或枚举 '{}'", im.target),
                        im.span,
                    ));
                }
                for m in &im.methods {
                    for p in &m.params {
                        validate_type_with_params(&p.ty, p.span, &info, &m.type_params, &mut diags);
                        if let Some(def) = &p.default {
                            let dt = infer_expr(def, &global_env, &info, &mut diags);
                            let expected = InferredTy::from_ast(&p.ty, &info);
                            if !dt.is_compatible_with(&expected) {
                                diags.push(Diagnostic::error(
                                    "E2022",
                                    format!(
                                        "方法 '{}' 参数 '{}' 默认值类型不匹配",
                                        m.name, p.name
                                    ),
                                    def.span,
                                ));
                            }
                        }
                    }
                    validate_type_with_params(&m.ret_ty, m.span, &info, &m.type_params, &mut diags);
                    let mut env = global_env.clone();
                    let mut const_names = global_consts.clone();
                    for p in &m.params {
                        env.insert(p.name.clone(), InferredTy::from_ast(&p.ty, &info));
                    }
                    let expected_ret = InferredTy::from_ast(&m.ret_ty, &info);
                    check_stmts(
                        &m.body,
                        &mut env,
                        &mut const_names,
                        &expected_ret,
                        0,
                        &info,
                        &mut diags,
                    );
                }
            }
            TopDecl::Test(t) => {
                let mut env = global_env.clone();
                let res_ty = infer_expr(&t.input, &env, &info, &mut diags);
                env.insert("结果".to_string(), res_ty);
                for a in &t.assertions {
                    match a {
                        AssertStmt::Expr { expr, .. } => {
                            infer_expr(expr, &env, &info, &mut diags);
                        }
                        AssertStmt::Semantic { target, .. } => {
                            infer_expr(target, &env, &info, &mut diags);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if diags.is_empty() {
        Ok(info)
    } else {
        Err(diags)
    }
}

fn validate_type(ty: &TypeExpr, span: Span, info: &SemaInfo, diags: &mut Vec<Diagnostic>) {
    validate_type_with_params(ty, span, info, &[], diags);
}

fn validate_type_with_params(
    ty: &TypeExpr,
    span: Span,
    info: &SemaInfo,
    type_params: &[String],
    diags: &mut Vec<Diagnostic>,
) {
    match ty {
        TypeExpr::Named(n) => {
            if !type_params.iter().any(|tp| tp == n)
                && !info.structs.contains_key(n)
                && !info.type_aliases.contains_key(n)
            {
                diags.push(
                    Diagnostic::error("E2010", format!("未定义的结构或类型别名 '{}'", n), span)
                        .with_hint("请检查拼写，或先用 `结构 名称 ｛ ... ｝` / `类型 名称 ＝ ...` 定义"),
                );
            }
        }
        TypeExpr::Generic { name, args } => {
            if !info.structs.contains_key(name) && !info.type_aliases.contains_key(name) {
                diags.push(
                    Diagnostic::error("E2010", format!("未定义的泛型结构或类型 '{}'", name), span),
                );
            }
            for a in args {
                validate_type_with_params(a, span, info, type_params, diags);
            }
        }
        TypeExpr::EnumVariants(variants) => {
            for v in variants {
                for f in &v.fields {
                    validate_type_with_params(f, span, info, type_params, diags);
                }
            }
        }
        TypeExpr::IntRange { min, max } => {
            if min > max {
                diags.push(Diagnostic::error(
                    "E2011",
                    format!("整数范围 {}..{} 无效，下界不能大于上界", min, max),
                    span,
                ));
            }
        }
        TypeExpr::List(inner) | TypeExpr::Optional(inner) => {
            validate_type_with_params(inner, span, info, type_params, diags);
        }
        TypeExpr::Map(k, v) => {
            validate_type_with_params(k, span, info, type_params, diags);
            validate_type_with_params(v, span, info, type_params, diags);
        }
        TypeExpr::Union(items) => {
            for it in items {
                validate_type_with_params(it, span, info, type_params, diags);
            }
        }
        _ => {}
    }
}

fn check_stmts(
    stmts: &[Stmt],
    env: &mut HashMap<String, InferredTy>,
    const_names: &mut HashSet<String>,
    expected_ret: &InferredTy,
    loop_depth: usize,
    info: &SemaInfo,
    diags: &mut Vec<Diagnostic>,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Const { name, value, span } => {
                if const_names.contains(name) {
                    diags.push(Diagnostic::error(
                        "E2031",
                        format!("不能重复定义或修改常量 '{}'", name),
                        *span,
                    ));
                }
                let ty = infer_expr_with_consts(value, env, const_names, info, diags);
                env.insert(name.clone(), ty);
                const_names.insert(name.clone());
            }
            Stmt::Assign { name, value, span } => {
                if const_names.contains(name) {
                    diags.push(Diagnostic::error(
                        "E2031",
                        format!("不能修改常量 '{}' 的值", name),
                        *span,
                    ));
                }
                let ty = infer_expr_with_consts(value, env, const_names, info, diags);
                env.insert(name.clone(), ty);
            }
            Stmt::FieldAssign {
                target,
                field,
                value,
                span,
            } => {
                if let Some(root_name) = extract_root_ident(target) {
                    if const_names.contains(root_name) {
                        diags.push(Diagnostic::error(
                            "E2031",
                            format!("不能修改常量 '{}' 的字段 '{}'", root_name, field),
                            *span,
                        ));
                    }
                }
                let obj_ty = infer_expr_with_consts(target, env, const_names, info, diags);
                let val_ty = infer_expr_with_consts(value, env, const_names, info, diags);
                let struct_name = match &obj_ty {
                    InferredTy::Struct(n) => Some(n.as_str()),
                    InferredTy::Optional(inner) => match inner.as_ref() {
                        InferredTy::Struct(n) => Some(n.as_str()),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(sname) = struct_name {
                    if let Some(sdecl) = info.structs.get(sname) {
                        if let Some(fdecl) = sdecl.fields.iter().find(|f| &f.name == field) {
                            let expected = InferredTy::from_ast(&fdecl.ty, info);
                            if !val_ty.is_compatible_with(&expected) {
                                diags.push(Diagnostic::error(
                                    "E2022",
                                    format!(
                                        "结构 '{}' 字段 '{}' 期望类型 {}，但赋值了 {}",
                                        sname,
                                        field,
                                        expected.display_zh(),
                                        val_ty.display_zh()
                                    ),
                                    value.span,
                                ));
                            }
                        } else {
                            diags.push(Diagnostic::error(
                                "E2020",
                                format!("结构 '{}' 不存在字段 '{}'", sname, field),
                                *span,
                            ));
                        }
                    }
                }
            }
            Stmt::IndexAssign {
                target,
                index,
                value,
                span,
            } => {
                if let ExprKind::Ident(root_name) = &target.kind {
                    if const_names.contains(root_name) {
                        diags.push(Diagnostic::error(
                            "E2031",
                            format!("不能通过下标修改常量 '{}' 的内容", root_name),
                            *span,
                        ));
                    }
                }
                let tgt_ty = infer_expr(target, env, info, diags);
                let idx_ty = infer_expr(index, env, info, diags);
                let val_ty = infer_expr(value, env, info, diags);
                match tgt_ty {
                    InferredTy::List(elem_ty) => {
                        if !idx_ty.is_compatible_with(&InferredTy::Int) {
                            diags.push(Diagnostic::error(
                                "E2027",
                                format!("列表下标必须为整数，但得到了 {}", idx_ty.display_zh()),
                                index.span,
                            ));
                        }
                        if !val_ty.is_compatible_with(&elem_ty) {
                            diags.push(Diagnostic::error(
                                "E2022",
                                format!(
                                    "列表元素类型不匹配：期望 {}，但赋值了 {}",
                                    elem_ty.display_zh(),
                                    val_ty.display_zh()
                                ),
                                value.span,
                            ));
                        }
                    }
                    InferredTy::Map(kty, vty) => {
                        if !idx_ty.is_compatible_with(&kty) {
                            diags.push(Diagnostic::error(
                                "E2027",
                                format!(
                                    "映射键类型不匹配：期望 {}，但得到了 {}",
                                    kty.display_zh(),
                                    idx_ty.display_zh()
                                ),
                                index.span,
                            ));
                        }
                        if !val_ty.is_compatible_with(&vty) {
                            diags.push(Diagnostic::error(
                                "E2022",
                                format!(
                                    "映射值类型不匹配：期望 {}，但赋值了 {}",
                                    vty.display_zh(),
                                    val_ty.display_zh()
                                ),
                                value.span,
                            ));
                        }
                    }
                    InferredTy::Unknown => {}
                    other => {
                        diags.push(Diagnostic::error(
                            "E2032",
                            format!(
                                "无法对 {} 类型执行下标赋值，仅支持列表与映射",
                                other.display_zh()
                            ),
                            *span,
                        ));
                    }
                }
            }
            Stmt::Throw { value, .. } => {
                infer_expr(value, env, info, diags);
            }
            Stmt::TryCatch {
                try_body,
                err_var,
                catch_body,
                ..
            } => {
                let mut try_env = env.clone();
                let mut try_consts = const_names.clone();
                check_stmts(
                    try_body,
                    &mut try_env,
                    &mut try_consts,
                    expected_ret,
                    loop_depth,
                    info,
                    diags,
                );
                let mut catch_env = env.clone();
                let mut catch_consts = const_names.clone();
                catch_env.insert(err_var.clone(), InferredTy::Text);
                check_stmts(
                    catch_body,
                    &mut catch_env,
                    &mut catch_consts,
                    expected_ret,
                    loop_depth,
                    info,
                    diags,
                );
                // 将 try 与 catch 共同定义（或唯一未提前退出的分支定义）的变量合并回外层作用域
                merge_branch_envs(
                    env,
                    &[
                        (&try_env, stmts_always_exit(try_body)),
                        (&catch_env, stmts_always_exit(catch_body)),
                    ],
                    Some(err_var.as_str()),
                );
            }
            Stmt::Match { target, arms, span } => {
                let tgt_ty = infer_expr(target, env, info, diags);
                let mut has_default = false;
                let mut covered_lits = HashSet::new();
                let mut covered_variants = HashSet::new();
                let mut arm_results: Vec<(HashMap<String, InferredTy>, bool)> = Vec::new();
                for arm in arms {
                    let mut arm_env = env.clone();
                    let mut arm_consts = const_names.clone();
                    match &arm.pattern {
                        None => has_default = true,
                        Some(pat) => {
                            if let Some((vname, bindings)) =
                                extract_adt_match_pattern(pat, info)
                            {
                                covered_variants.insert(vname);
                                for (bname, bty) in bindings {
                                    if bname != "_" {
                                        arm_env.insert(bname, bty);
                                    }
                                }
                            } else {
                                infer_expr(pat, env, info, diags);
                                if let ExprKind::String(s) = &pat.kind {
                                    covered_lits.insert(s.clone());
                                }
                            }
                        }
                    }
                    check_stmts(
                        &arm.body,
                        &mut arm_env,
                        &mut arm_consts,
                        expected_ret,
                        loop_depth,
                        info,
                        diags,
                    );
                    arm_results.push((arm_env, stmts_always_exit(&arm.body)));
                }
                // 枚举穷尽性检查：字面量枚举与代数枚举（ADT）均检查覆盖率
                let mut is_exhaustive = has_default;
                if !has_default {
                    if let InferredTy::Enum(opts) = tgt_ty {
                        let missing: Vec<&String> =
                            opts.iter().filter(|o| !covered_lits.contains(*o)).collect();
                        if !missing.is_empty() {
                            diags.push(
                                Diagnostic::error(
                                    "E2029",
                                    format!(
                                        "`匹配` 未穷尽所有枚举分支，缺少: {:?}",
                                        missing
                                    ),
                                    *span,
                                )
                                .with_hint("请补全上述枚举分支，或添加 `默认：｛ ... ｝` 兜底分支"),
                            );
                        } else {
                            is_exhaustive = true;
                        }
                    } else if let InferredTy::Adt(ref ename) = tgt_ty {
                        if let Some(vars) = info.enum_defs.get(ename) {
                            let missing: Vec<&str> = vars
                                .iter()
                                .filter(|v| !covered_variants.contains(&v.name))
                                .map(|v| v.name.as_str())
                                .collect();
                            if !missing.is_empty() {
                                diags.push(
                                    Diagnostic::error(
                                        "E2029",
                                        format!(
                                            "`匹配` 代数枚举 '{}' 未穷尽全部变体，缺少: {:?}",
                                            ename, missing
                                        ),
                                        *span,
                                    )
                                    .with_hint("请补全缺失变体分支，或添加 `默认：｛ ... ｝` 兜底分支"),
                                );
                            } else {
                                is_exhaustive = true;
                            }
                        }
                    }
                }
                if is_exhaustive && !arm_results.is_empty() {
                    let refs: Vec<(&HashMap<String, InferredTy>, bool)> =
                        arm_results.iter().map(|(e, ex)| (e, *ex)).collect();
                    merge_branch_envs(env, &refs, None);
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                infer_expr(cond, env, info, diags);
                let mut then_env = env.clone();
                let mut then_consts = const_names.clone();
                check_stmts(
                    then_body,
                    &mut then_env,
                    &mut then_consts,
                    expected_ret,
                    loop_depth,
                    info,
                    diags,
                );
                if let Some(eb) = else_body {
                    let mut else_env = env.clone();
                    let mut else_consts = const_names.clone();
                    check_stmts(
                        eb,
                        &mut else_env,
                        &mut else_consts,
                        expected_ret,
                        loop_depth,
                        info,
                        diags,
                    );
                    merge_branch_envs(
                        env,
                        &[
                            (&then_env, stmts_always_exit(then_body)),
                            (&else_env, stmts_always_exit(eb)),
                        ],
                        None,
                    );
                }
            }
            Stmt::SemanticIf {
                target,
                then_body,
                else_body,
                ..
            } => {
                infer_expr(target, env, info, diags);
                let mut then_env = env.clone();
                let mut then_consts = const_names.clone();
                check_stmts(
                    then_body,
                    &mut then_env,
                    &mut then_consts,
                    expected_ret,
                    loop_depth,
                    info,
                    diags,
                );
                if let Some(eb) = else_body {
                    let mut else_env = env.clone();
                    let mut else_consts = const_names.clone();
                    check_stmts(
                        eb,
                        &mut else_env,
                        &mut else_consts,
                        expected_ret,
                        loop_depth,
                        info,
                        diags,
                    );
                    merge_branch_envs(
                        env,
                        &[
                            (&then_env, stmts_always_exit(then_body)),
                            (&else_env, stmts_always_exit(eb)),
                        ],
                        None,
                    );
                }
            }
            Stmt::ForIn {
                item,
                val_item,
                iterable,
                body,
                ..
            } => {
                let iter_ty = infer_expr(iterable, env, info, diags);
                let (k_ty, v_ty) = match iter_ty {
                    InferredTy::List(inner) => {
                        if val_item.is_some() {
                            (InferredTy::Int, *inner)
                        } else {
                            (*inner, InferredTy::Unknown)
                        }
                    }
                    InferredTy::Map(k, v) => (*k, *v),
                    InferredTy::Unknown => (InferredTy::Unknown, InferredTy::Unknown),
                    other => {
                        diags.push(Diagnostic::error(
                            "E2023",
                            format!(
                                "`遍历` 目标必须是列表、区间或映射类型，但得到了 {}",
                                other.display_zh()
                            ),
                            iterable.span,
                        ));
                        (InferredTy::Unknown, InferredTy::Unknown)
                    }
                };
                let mut body_env = env.clone();
                let mut body_consts = const_names.clone();
                body_env.insert(item.clone(), k_ty);
                if let Some(vname) = val_item {
                    body_env.insert(vname.clone(), v_ty);
                }
                check_stmts(
                    body,
                    &mut body_env,
                    &mut body_consts,
                    expected_ret,
                    loop_depth + 1,
                    info,
                    diags,
                );
            }
            Stmt::While { cond, body, .. } => {
                infer_expr(cond, env, info, diags);
                let mut body_env = env.clone();
                let mut body_consts = const_names.clone();
                check_stmts(
                    body,
                    &mut body_env,
                    &mut body_consts,
                    expected_ret,
                    loop_depth + 1,
                    info,
                    diags,
                );
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                if loop_depth == 0 {
                    diags.push(Diagnostic::error(
                        "E2024",
                        "`跳出` 或 `继续` 只能出现在 `遍历` / `循环` 语句块内部",
                        *span,
                    ));
                }
            }
            Stmt::Parallel { bindings, .. } => {
                let mut new_types = Vec::new();
                for (name, expr, _) in bindings {
                    let ty = infer_expr(expr, env, info, diags);
                    new_types.push((name.clone(), ty));
                }
                for (name, ty) in new_types {
                    env.insert(name, ty);
                }
            }
            Stmt::Return { value, span } => {
                let actual = match value {
                    Some(v) => infer_expr_with_consts(v, env, const_names, info, diags),
                    None => InferredTy::Void,
                };
                if !actual.is_compatible_with(expected_ret) {
                    diags.push(Diagnostic::error(
                        "E2025",
                        format!(
                            "返回值类型不匹配：流程声明返回 {}，但实际返回 {}",
                            expected_ret.display_zh(),
                            actual.display_zh()
                        ),
                        *span,
                    ));
                }
            }
            Stmt::Expr { expr, .. } => {
                infer_expr_with_consts(expr, env, const_names, info, diags);
            }
        }
    }
}

fn stmts_always_exit(stmts: &[Stmt]) -> bool {
    for st in stmts {
        match st {
            Stmt::Return { .. } | Stmt::Throw { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {
                return true;
            }
            Stmt::If {
                then_body,
                else_body: Some(eb),
                ..
            }
            | Stmt::SemanticIf {
                then_body,
                else_body: Some(eb),
                ..
            } => {
                if stmts_always_exit(then_body) && stmts_always_exit(eb) {
                    return true;
                }
            }
            Stmt::Match { arms, .. } => {
                let has_default = arms.iter().any(|a| a.pattern.is_none());
                if has_default && arms.iter().all(|a| stmts_always_exit(&a.body)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// 将所有“可继续向下执行”的分支中共同赋值的变量合并回外层作用域
fn merge_branch_envs(
    base: &mut HashMap<String, InferredTy>,
    branches: &[(&HashMap<String, InferredTy>, bool)],
    exclude_name: Option<&str>,
) {
    let live: Vec<&HashMap<String, InferredTy>> = branches
        .iter()
        .filter(|(_, exits)| !*exits)
        .map(|(env, _)| *env)
        .collect();
    if live.is_empty() {
        return;
    }
    let first = live[0];
    for (name, first_ty) in first {
        if base.contains_key(name) || exclude_name == Some(name.as_str()) {
            continue;
        }
        if live[1..].iter().all(|e| e.contains_key(name)) {
            let merged_ty = if live[1..].iter().all(|e| e.get(name) == Some(first_ty)) {
                first_ty.clone()
            } else {
                InferredTy::Unknown
            };
            base.insert(name.clone(), merged_ty);
        }
    }
}

fn extract_root_ident(expr: &Expr) -> Option<&str> {
    match &expr.kind {
        ExprKind::Ident(n) => Some(n.as_str()),
        ExprKind::FieldAccess { object, .. }
        | ExprKind::OptionalFieldAccess { object, .. } => extract_root_ident(object),
        ExprKind::Index { target, .. } => extract_root_ident(target),
        _ => None,
    }
}

fn infer_expr(
    expr: &Expr,
    env: &HashMap<String, InferredTy>,
    info: &SemaInfo,
    diags: &mut Vec<Diagnostic>,
) -> InferredTy {
    let empty_consts = HashSet::new();
    infer_expr_with_consts(expr, env, &empty_consts, info, diags)
}

fn infer_expr_with_consts(
    expr: &Expr,
    env: &HashMap<String, InferredTy>,
    const_names: &HashSet<String>,
    info: &SemaInfo,
    diags: &mut Vec<Diagnostic>,
) -> InferredTy {
    match &expr.kind {
        ExprKind::Int(_) => InferredTy::Int,
        ExprKind::Float(_) => InferredTy::Float,
        ExprKind::Bool(_) => InferredTy::Bool,
        ExprKind::Null => InferredTy::Null,
        ExprKind::String(_) | ExprKind::Env { .. } => InferredTy::Text,
        ExprKind::Ident(name) => {
            if let Some(ty) = env.get(name) {
                ty.clone()
            } else if let Some((enum_name, fields)) = info.enum_variants.get(name) {
                if fields.is_empty() {
                    InferredTy::Adt(enum_name.clone())
                } else {
                    InferredTy::Unknown
                }
            } else if info.models.contains(name)
                || info.policies.contains(name)
                || info.flows.contains_key(name)
                || is_builtin(name)
            {
                InferredTy::Unknown
            } else {
                diags.push(Diagnostic::error(
                    "E2012",
                    format!("使用了未定义的变量 '{}'", name),
                    expr.span,
                ));
                InferredTy::Unknown
            }
        }
        ExprKind::List(items) => {
            let mut elem_ty = InferredTy::Unknown;
            for it in items {
                let t = infer_expr(it, env, info, diags);
                if matches!(elem_ty, InferredTy::Unknown) {
                    elem_ty = t;
                }
            }
            InferredTy::List(Box::new(elem_ty))
        }
        ExprKind::MapInit(pairs) => {
            let mut kty = InferredTy::Unknown;
            let mut vty = InferredTy::Unknown;
            for (k, v) in pairs {
                let kt = infer_expr(k, env, info, diags);
                let vt = infer_expr(v, env, info, diags);
                if matches!(kty, InferredTy::Unknown) {
                    kty = kt;
                }
                if matches!(vty, InferredTy::Unknown) {
                    vty = vt;
                }
            }
            InferredTy::Map(Box::new(kty), Box::new(vty))
        }
        ExprKind::StructInit { name, fields } => {
            let Some(sdecl) = info.structs.get(name) else {
                diags.push(Diagnostic::error(
                    "E2010",
                    format!("构造了未定义的结构类型 '{}'", name),
                    expr.span,
                ));
                return InferredTy::Unknown;
            };
            let mut provided = HashSet::new();
            for (fname, fexpr) in fields {
                provided.insert(fname.as_str());
                let val_ty = infer_expr(fexpr, env, info, diags);
                if let Some(fdecl) = sdecl.fields.iter().find(|f| &f.name == fname) {
                    let expected = InferredTy::from_ast(&fdecl.ty, info);
                    if !val_ty.is_compatible_with(&expected) {
                        diags.push(Diagnostic::error(
                            "E2022",
                            format!(
                                "结构 '{}' 字段 '{}' 期望类型 {}，但传入了 {}",
                                name,
                                fname,
                                expected.display_zh(),
                                val_ty.display_zh()
                            ),
                            fexpr.span,
                        ));
                    }
                } else {
                    diags.push(Diagnostic::error(
                        "E2020",
                        format!("结构 '{}' 不存在字段 '{}'", name, fname),
                        fexpr.span,
                    ));
                }
            }
            for fdecl in &sdecl.fields {
                if !provided.contains(fdecl.name.as_str())
                    && !matches!(fdecl.ty, TypeExpr::Optional(_) | TypeExpr::List(_))
                {
                    diags.push(Diagnostic::error(
                        "E2026",
                        format!("构造结构 '{}' 时缺少必填字段 '{}'", name, fdecl.name),
                        expr.span,
                    ));
                }
            }
            InferredTy::Struct(name.clone())
        }
        ExprKind::FieldAccess { object, field } => {
            if let ExprKind::Ident(mod_name) = &object.kind {
                if !env.contains_key(mod_name) {
                    let qual = format!("{}.{}", mod_name, field);
                    if let Some(ty) = env.get(&qual) {
                        return ty.clone();
                    }
                    if let Some((enum_name, fields)) = info.enum_variants.get(&qual) {
                        if fields.is_empty() {
                            return InferredTy::Adt(enum_name.clone());
                        }
                    }
                }
            }
            let obj_ty = infer_expr(object, env, info, diags);
            let struct_name = match &obj_ty {
                InferredTy::Struct(n) => Some(n.as_str()),
                InferredTy::Optional(inner) => match inner.as_ref() {
                    InferredTy::Struct(n) => Some(n.as_str()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(sname) = struct_name {
                if let Some(sdecl) = info.structs.get(sname) {
                    if let Some(fdecl) = sdecl.fields.iter().find(|f| &f.name == field) {
                        return InferredTy::from_ast(&fdecl.ty, info);
                    } else {
                        let available: Vec<&str> =
                            sdecl.fields.iter().map(|f| f.name.as_str()).collect();
                        diags.push(
                            Diagnostic::error(
                                "E2020",
                                format!("结构 '{}' 不存在字段 '{}'", sname, field),
                                expr.span,
                            )
                            .with_hint(format!("可用字段: {}", available.join(", "))),
                        );
                        return InferredTy::Unknown;
                    }
                }
            }
            InferredTy::Unknown
        }
        ExprKind::OptionalFieldAccess { object, field } => {
            let obj_ty = infer_expr(object, env, info, diags);
            let struct_name = match &obj_ty {
                InferredTy::Struct(n) => Some(n.as_str()),
                InferredTy::Optional(inner) => match inner.as_ref() {
                    InferredTy::Struct(n) => Some(n.as_str()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(sname) = struct_name {
                if let Some(sdecl) = info.structs.get(sname) {
                    if let Some(fdecl) = sdecl.fields.iter().find(|f| &f.name == field) {
                        let inner = InferredTy::from_ast(&fdecl.ty, info);
                        return match inner {
                            InferredTy::Optional(_) => inner,
                            other => InferredTy::Optional(Box::new(other)),
                        };
                    } else {
                        diags.push(Diagnostic::error(
                            "E2020",
                            format!("结构 '{}' 不存在字段 '{}'", sname, field),
                            expr.span,
                        ));
                        return InferredTy::Unknown;
                    }
                }
            }
            InferredTy::Optional(Box::new(InferredTy::Unknown))
        }
        ExprKind::Range { start, end } => {
            let st = infer_expr(start, env, info, diags);
            let et = infer_expr(end, env, info, diags);
            if !st.is_compatible_with(&InferredTy::Int) || !et.is_compatible_with(&InferredTy::Int)
            {
                diags.push(Diagnostic::error(
                    "E2028",
                    format!(
                        "区间 '..' 两端必须为整数，但得到了 {} 与 {}",
                        st.display_zh(),
                        et.display_zh()
                    ),
                    expr.span,
                ));
            }
            InferredTy::List(Box::new(InferredTy::Int))
        }
        ExprKind::Index { target, index } => {
            let tgt_ty = infer_expr(target, env, info, diags);
            let idx_ty = infer_expr(index, env, info, diags);
            match tgt_ty {
                InferredTy::Map(kty, vty) => {
                    if !idx_ty.is_compatible_with(&kty) {
                        diags.push(Diagnostic::error(
                            "E2027",
                            format!(
                                "映射键类型不匹配：期望 {}，但得到了 {}",
                                kty.display_zh(),
                                idx_ty.display_zh()
                            ),
                            index.span,
                        ));
                    }
                    *vty
                }
                InferredTy::List(inner) => {
                    if !idx_ty.is_compatible_with(&InferredTy::Int) {
                        diags.push(Diagnostic::error(
                            "E2027",
                            format!("列表下标必须为整数，但得到了 {}", idx_ty.display_zh()),
                            index.span,
                        ));
                    }
                    *inner
                }
                InferredTy::Text => InferredTy::Text,
                _ => InferredTy::Unknown,
            }
        }
        ExprKind::Call {
            callee,
            args,
            is_tool,
        } => infer_call_with_consts(callee, args, *is_tool, expr.span, env, const_names, info, diags),
        ExprKind::MethodCall {
            object,
            method,
            args,
        } => {
            let obj_ty = infer_expr_with_consts(object, env, const_names, info, diags);
            let arg_types: Vec<(Option<&str>, InferredTy, Span)> = args
                .iter()
                .map(|a| {
                    (
                        a.name.as_deref(),
                        infer_expr_with_consts(&a.value, env, const_names, info, diags),
                        a.span,
                    )
                })
                .collect();
            infer_method_call(&obj_ty, method, &arg_types, expr.span, info, diags)
        }
        ExprKind::Pipe {
            input,
            callee,
            extra_args,
        } => {
            let mut all = vec![CallArg {
                name: None,
                value: (**input).clone(),
                span: input.span,
            }];
            all.extend(extra_args.iter().cloned());
            infer_call(callee, &all, false, expr.span, env, info, diags)
        }
        ExprKind::Unary { op, expr: inner } => {
            let t = infer_expr(inner, env, info, diags);
            match op {
                UnaryOp::Not => InferredTy::Bool,
                UnaryOp::Neg => t,
            }
        }
        ExprKind::Binary { op, left, right } => {
            let lt = infer_expr(left, env, info, diags);
            let rt = infer_expr(right, env, info, diags);
            match op {
                BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::And
                | BinOp::Or => InferredTy::Bool,
                BinOp::Add => {
                    if matches!(lt, InferredTy::Text | InferredTy::Enum(_))
                        || matches!(rt, InferredTy::Text | InferredTy::Enum(_))
                    {
                        InferredTy::Text
                    } else if matches!(lt, InferredTy::Float) || matches!(rt, InferredTy::Float) {
                        InferredTy::Float
                    } else if matches!(lt, InferredTy::Int) && matches!(rt, InferredTy::Int) {
                        InferredTy::Int
                    } else if matches!(lt, InferredTy::Bool) || matches!(rt, InferredTy::Bool) {
                        diags.push(Diagnostic::error(
                            "E2028",
                            format!("不能对 {} 与 {} 执行 '+' 运算", lt.display_zh(), rt.display_zh()),
                            expr.span,
                        ));
                        InferredTy::Unknown
                    } else {
                        InferredTy::Unknown
                    }
                }
                BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    if matches!(lt, InferredTy::Float) || matches!(rt, InferredTy::Float) {
                        InferredTy::Float
                    } else {
                        InferredTy::Int
                    }
                }
                BinOp::Coalesce => match lt {
                    InferredTy::Optional(inner) => *inner,
                    InferredTy::Null => rt,
                    other => other,
                },
            }
        }
        ExprKind::ParallelFor {
            item,
            val_item,
            iterable,
            concurrency,
            body,
        } => {
            let iter_ty = infer_expr(iterable, env, info, diags);
            let (k_ty, v_ty) = match iter_ty {
                InferredTy::List(inner) => {
                    if val_item.is_some() {
                        (InferredTy::Int, *inner)
                    } else {
                        (*inner, InferredTy::Unknown)
                    }
                }
                InferredTy::Map(k, v) => (*k, *v),
                InferredTy::Unknown => (InferredTy::Unknown, InferredTy::Unknown),
                other => {
                    diags.push(Diagnostic::error(
                        "E2023",
                        format!(
                            "`并行 遍历` 目标必须是列表、区间或映射类型，但得到了 {}",
                            other.display_zh()
                        ),
                        iterable.span,
                    ));
                    (InferredTy::Unknown, InferredTy::Unknown)
                }
            };
            if let Some(conc_expr) = concurrency {
                let c_ty = infer_expr(conc_expr, env, info, diags);
                if !c_ty.is_compatible_with(&InferredTy::Int) {
                    diags.push(Diagnostic::error(
                        "E2022",
                        format!(
                            "`并行 遍历` 限流参数必须为整数，但得到了 {}",
                            c_ty.display_zh()
                        ),
                        conc_expr.span,
                    ));
                }
            }
            let mut body_env = env.clone();
            let mut body_consts = const_names.clone();
            body_consts.remove(item);
            body_env.insert(item.clone(), k_ty);
            if let Some(vname) = val_item {
                body_consts.remove(vname);
                body_env.insert(vname.clone(), v_ty);
            }
            check_stmts(
                body,
                &mut body_env,
                &mut body_consts,
                &InferredTy::Unknown,
                0,
                info,
                diags,
            );
            // 推断单次迭代产出类型（优先取体内显式 `返回`，其次末条表达式）
            let mut item_ret = InferredTy::Unknown;
            for st in body {
                if let Stmt::Return { value: Some(v), .. } = st {
                    let mut tmp = Vec::new();
                    item_ret = infer_expr(v, &body_env, info, &mut tmp);
                    break;
                }
            }
            if matches!(item_ret, InferredTy::Unknown) {
                if let Some(Stmt::Expr { expr: last_e, .. }) = body.last() {
                    let mut tmp = Vec::new();
                    item_ret = infer_expr(last_e, &body_env, info, &mut tmp);
                }
            }
            InferredTy::List(Box::new(item_ret))
        }
        ExprKind::Lambda { params, body } => {
            let mut body_env = env.clone();
            let mut body_consts = const_names.clone();
            for p in params {
                body_consts.remove(p);
                body_env.insert(p.clone(), InferredTy::Unknown);
            }
            check_stmts(
                body,
                &mut body_env,
                &mut body_consts,
                &InferredTy::Unknown,
                0,
                info,
                diags,
            );
            InferredTy::Unknown
        }
    }
}

fn infer_call(
    callee: &str,
    args: &[CallArg],
    is_tool: bool,
    span: Span,
    env: &HashMap<String, InferredTy>,
    info: &SemaInfo,
    diags: &mut Vec<Diagnostic>,
) -> InferredTy {
    let empty_consts = HashSet::new();
    infer_call_with_consts(callee, args, is_tool, span, env, &empty_consts, info, diags)
}

#[allow(clippy::too_many_arguments)]
fn infer_call_with_consts(
    callee: &str,
    args: &[CallArg],
    is_tool: bool,
    span: Span,
    env: &HashMap<String, InferredTy>,
    const_names: &HashSet<String>,
    info: &SemaInfo,
    diags: &mut Vec<Diagnostic>,
) -> InferredTy {
    let arg_types: Vec<(Option<&str>, InferredTy, Span)> = args
        .iter()
        .map(|a| {
            (
                a.name.as_deref(),
                infer_expr_with_consts(&a.value, env, const_names, info, diags),
                a.span,
            )
        })
        .collect();

    if is_tool || info.tools.contains_key(callee) {
        let Some(tool) = info.tools.get(callee) else {
            diags.push(Diagnostic::error(
                "E2013",
                format!("调用了未声明的工具 '{}'", callee),
                span,
            ));
            return InferredTy::Unknown;
        };
        check_param_match(callee, &tool.params, &arg_types, span, info, diags);
        return tool
            .ret_ty
            .as_ref()
            .map(|t| InferredTy::from_ast(t, info))
            .unwrap_or(InferredTy::Text);
    }

    if let Some(task) = info.tasks.get(callee) {
        check_param_match(callee, &task.params, &arg_types, span, info, diags);
        return InferredTy::from_ast(&task.ret_ty, info);
    }

    if let Some(flow) = info.flows.get(callee) {
        check_param_match(callee, &flow.params, &arg_types, span, info, diags);
        return InferredTy::from_ast(&flow.ret_ty, info);
    }

    if let Some((enum_name, field_tys)) = info.enum_variants.get(callee) {
        if arg_types.len() != field_tys.len() {
            diags.push(Diagnostic::error(
                "E2021",
                format!(
                    "枚举变体 '{}' 期望 {} 个载荷参数，实际传入 {} 个",
                    callee,
                    field_tys.len(),
                    arg_types.len()
                ),
                span,
            ));
        } else {
            for (idx, (_, actual, aspan)) in arg_types.iter().enumerate() {
                let expected = InferredTy::from_ast(&field_tys[idx], info);
                if !actual.is_compatible_with(&expected) {
                    diags.push(Diagnostic::error(
                        "E2022",
                        format!(
                            "枚举变体 '{}' 第 {} 个参数类型不匹配：期望 {}，实际传入 {}",
                            callee,
                            idx + 1,
                            expected.display_zh(),
                            actual.display_zh()
                        ),
                        *aspan,
                    ));
                }
            }
        }
        return InferredTy::Adt(enum_name.clone());
    }

    if let Some((recv_name, method_name)) = callee.split_once('.') {
        if let Some(recv_ty) = env.get(recv_name) {
            return infer_method_call(recv_ty, method_name, &arg_types, span, info, diags);
        }
    }

    // 支持直接调用保存在局部变量中的闭包/匿名函数（例如：放大器（5））
    if env.contains_key(callee) {
        return InferredTy::Unknown;
    }

    if is_builtin(callee) {
        return match callee {
            "长度" | "转整数" | "取整" | "入库" | "执行语句"
            | "加载动态库" | "取函数地址" | "分配内存" | "读内存整数"
            | "写内存文本" | "建回调" | "启动任务" | "创建通道" | "原生退出" => InferredTy::Int,
            "转小数" | "相似度" => InferredTy::Float,
            "包含" | "正则匹配" | "开头是" | "结尾是" | "删除" | "文件存在" | "写文件"
            | "清空会话" | "清知识库"
            | "建窗口" | "加标签" | "加输入框" | "加多行框" | "加下拉框" | "加列表框"
            | "加按钮" | "设文本" | "追加文本" | "设样式" | "设列表" | "绑按键" | "写剪贴板"
            | "弹提示" | "运行窗口" | "关窗口" | "异步执行" | "设状态" | "清状态"
            | "关数据库" | "任一" | "全部"
            | "卸载动态库" | "释放内存" | "写内存整数"
            | "任务完成" | "发送" | "关闭通道" => InferredTy::Bool,
            "转文本" | "打印" | "拼接" | "替换" | "去空白" | "读文件" | "序列化" | "当前时间"
            | "网络获取" | "网络提交" | "截取" | "转大写" | "转小写" | "唯一标识" | "建知识库"
            | "调用工具" | "取文本" | "选文件" | "选保存文件" | "输入" | "开数据库"
            | "读内存文本" => {
                InferredTy::Text
            }
            "取状态" => arg_types
                .get(1)
                .map(|(_, ty, _)| ty.clone())
                .unwrap_or(InferredTy::Unknown),
            "分割" | "正则提取" | "所有键" | "列目录" | "分块" | "取命令行参数" => {
                InferredTy::List(Box::new(InferredTy::Text))
            }
            "嵌入" => InferredTy::List(Box::new(InferredTy::Float)),
            "检索" | "工具列表" | "查询语句" => InferredTy::List(Box::new(InferredTy::Map(
                Box::new(InferredTy::Text),
                Box::new(InferredTy::Text),
            ))),
            "过滤" => arg_types
                .first()
                .map(|(_, ty, _)| ty.clone())
                .unwrap_or(InferredTy::List(Box::new(InferredTy::Unknown))),
            "变换" => InferredTy::List(Box::new(InferredTy::Unknown)),
            "归约" => arg_types
                .get(1)
                .map(|(_, ty, _)| ty.clone())
                .unwrap_or(InferredTy::Unknown),
            "网络请求" => InferredTy::Map(Box::new(InferredTy::Text), Box::new(InferredTy::Text)),
            "内存回收" | "内存统计" => {
                InferredTy::Map(Box::new(InferredTy::Text), Box::new(InferredTy::Int))
            }
            "追加" | "排序" | "去重" | "切片" | "所有值" => {
                InferredTy::List(Box::new(InferredTy::Unknown))
            }
            "最大" | "最小" | "绝对值" | "随机数" | "合并" | "反序列化" | "休眠" => {
                InferredTy::Unknown
            }
            _ => InferredTy::Unknown,
        };
    }

    diags.push(Diagnostic::error(
        "E2014",
        format!("调用了未定义的任务、流程或内置函数 '{}'", callee),
        span,
    ));
    InferredTy::Unknown
}

fn check_param_match(
    callee: &str,
    params: &[Param],
    args: &[(Option<&str>, InferredTy, Span)],
    span: Span,
    info: &SemaInfo,
    diags: &mut Vec<Diagnostic>,
) {
    if args.len() > params.len() {
        diags.push(Diagnostic::error(
            "E2021",
            format!(
                "调用 '{}' 参数过多：最多接受 {} 个参数，实际传入 {} 个",
                callee,
                params.len(),
                args.len()
            ),
            span,
        ));
    }
    let required_count = params.iter().filter(|p| p.default.is_none()).count();
    if args.len() < required_count {
        diags.push(Diagnostic::error(
            "E2021",
            format!(
                "调用 '{}' 参数不足：至少需要 {} 个必填参数，实际传入 {} 个",
                callee,
                required_count,
                args.len()
            ),
            span,
        ));
    }
    for (idx, (name_opt, actual, aspan)) in args.iter().enumerate() {
        let target_param = if let Some(n) = name_opt {
            params.iter().find(|p| p.name == *n)
        } else {
            params.get(idx)
        };
        if let Some(p) = target_param {
            let expected = InferredTy::from_ast(&p.ty, info);
            if !actual.is_compatible_with(&expected) {
                diags.push(Diagnostic::error(
                    "E2022",
                    format!(
                        "调用 '{}' 参数 '{}' 类型不匹配：期望 {}，实际传入 {}",
                        callee,
                        p.name,
                        expected.display_zh(),
                        actual.display_zh()
                    ),
                    *aspan,
                ));
            }
        }
    }
}

fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        // 原有 15 个核心内置
        "打印"
            | "长度"
            | "转文本"
            | "追加"
            | "拼接"
            | "包含"
            | "分割"
            | "替换"
            | "去空白"
            | "读文件"
            | "写文件"
            | "反序列化"
            | "序列化"
            | "当前时间"
            | "清空会话"
            // v0.4 纯中文标准库函数（共 40 个）
            | "网络请求"
            | "网络获取"
            | "网络提交"
            | "正则匹配"
            | "正则提取"
            | "截取"
            | "转大写"
            | "转小写"
            | "开头是"
            | "结尾是"
            | "转整数"
            | "转小数"
            | "删除"
            | "排序"
            | "去重"
            | "切片"
            | "所有键"
            | "所有值"
            | "合并"
            | "最大"
            | "最小"
            | "绝对值"
            | "取整"
            | "随机数"
            | "唯一标识"
            | "休眠"
            | "文件存在"
            | "列目录"
            // v0.5 RAG 向量检索与知识库 + 标准 MCP 客户端内置函数（共 9 个）
            | "嵌入"
            | "相似度"
            | "分块"
            | "建知识库"
            | "入库"
            | "检索"
            | "清知识库"
            | "工具列表"
            | "调用工具"
            // v0.6 原生桌面 GUI、应用状态、SQL 数据库、终端输入与高阶函数（共 33 个）
            | "建窗口"
            | "加标签"
            | "加输入框"
            | "加多行框"
            | "加下拉框"
            | "加列表框"
            | "加按钮"
            | "设文本"
            | "追加文本"
            | "取文本"
            | "设样式"
            | "设列表"
            | "绑按键"
            | "写剪贴板"
            | "弹提示"
            | "选文件"
            | "选保存文件"
            | "运行窗口"
            | "关窗口"
            | "异步执行"
            | "设状态"
            | "取状态"
            | "清状态"
            | "输入"
            | "开数据库"
            | "执行语句"
            | "查询语句"
            | "关数据库"
            | "过滤"
            | "变换"
            | "归约"
            | "任一"
            | "全部"
            // v0.6 原生 FFI 动态库调用与安全内存操作（共 10 个）
            | "加载动态库"
            | "卸载动态库"
            | "取函数地址"
            | "调动态库"
            | "调函数指针"
            | "分配内存"
            | "释放内存"
            | "读内存文本"
            | "读内存整数"
            | "写内存整数"
            | "写内存文本"
            | "建回调"
            // v0.7 内存回收与观测 + 原生并发与安全通道
            | "内存回收"
            | "内存统计"
            | "启动任务"
            | "等待任务"
            | "任务完成"
            | "创建通道"
            | "发送"
            | "接收"
            | "尝试接收"
            | "关闭通道"
            // v2.1 原生 CLI 命令行参数与进程退出
            | "取命令行参数"
            | "原生退出"
    )
}

fn extract_adt_match_pattern(
    pat: &Expr,
    info: &SemaInfo,
) -> Option<(String, Vec<(String, InferredTy)>)> {
    match &pat.kind {
        ExprKind::Call { callee, args, .. } => {
            let (_, field_tys) = info.enum_variants.get(callee)?;
            let short_v = callee
                .rsplit_once('.')
                .map(|(_, v)| v)
                .unwrap_or(callee)
                .to_string();
            let mut bindings = Vec::new();
            for (idx, a) in args.iter().enumerate() {
                if let ExprKind::Ident(bname) = &a.value.kind {
                    let ty = field_tys
                        .get(idx)
                        .map(|t| InferredTy::from_ast(t, info))
                        .unwrap_or(InferredTy::Unknown);
                    bindings.push((bname.clone(), ty));
                }
            }
            Some((short_v, bindings))
        }
        ExprKind::Ident(vname) => {
            if info.enum_variants.contains_key(vname) {
                Some((vname.clone(), Vec::new()))
            } else {
                None
            }
        }
        ExprKind::FieldAccess { object, field } => {
            if let ExprKind::Ident(ename) = &object.kind {
                let qual = format!("{}.{}", ename, field);
                if info.enum_variants.contains_key(&qual) {
                    return Some((field.clone(), Vec::new()));
                }
            }
            None
        }
        _ => None,
    }
}

fn infer_method_call(
    recv_ty: &InferredTy,
    method: &str,
    arg_types: &[(Option<&str>, InferredTy, Span)],
    span: Span,
    info: &SemaInfo,
    diags: &mut Vec<Diagnostic>,
) -> InferredTy {
    let type_name_opt = match recv_ty {
        InferredTy::Struct(n) | InferredTy::Adt(n) => Some(n.as_str()),
        InferredTy::Optional(inner) => match inner.as_ref() {
            InferredTy::Struct(n) | InferredTy::Adt(n) => Some(n.as_str()),
            _ => None,
        },
        _ => None,
    };
    if let Some(tname) = type_name_opt {
        if let Some(mdecl) = info
            .impl_methods
            .get(&(tname.to_string(), method.to_string()))
        {
            let non_self_params: Vec<Param> = mdecl
                .params
                .iter()
                .enumerate()
                .filter(|(i, p)| !(*i == 0 && p.name == "自身"))
                .map(|(_, p)| p.clone())
                .collect();
            let full_name = format!("{}.{}", tname, method);
            check_param_match(&full_name, &non_self_params, arg_types, span, info, diags);
            return InferredTy::from_ast(&mdecl.ret_ty, info);
        }
        diags.push(Diagnostic::error(
            "E2014",
            format!("类型 '{}' 未定义方法 '{}'", tname, method),
            span,
        ));
        return InferredTy::Unknown;
    }

    match (recv_ty, method) {
        (InferredTy::Text | InferredTy::List(_) | InferredTy::Map(_, _), "长度") => InferredTy::Int,
        (InferredTy::Text, "转大写" | "转小写" | "去空白") => InferredTy::Text,
        (InferredTy::Text, "包含") => InferredTy::Bool,
        (InferredTy::Text, "分割") => InferredTy::List(Box::new(InferredTy::Text)),
        (InferredTy::List(_), "追加") => recv_ty.clone(),
        (InferredTy::List(_), "拼接") => InferredTy::Text,
        (InferredTy::Map(_, _), "所有键") => InferredTy::List(Box::new(InferredTy::Text)),
        (InferredTy::Map(_, v), "所有值") => InferredTy::List(v.clone()),
        (InferredTy::Unknown, _) => InferredTy::Unknown,
        _ => {
            diags.push(Diagnostic::error(
                "E2014",
                format!("类型 {} 未定义方法 '{}'", recv_ty.display_zh(), method),
                span,
            ));
            InferredTy::Unknown
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_catch_nonexistent_struct_field_and_return_mismatch() {
        let s = StructDecl {
            name: "工单".into(),
            type_params: Vec::new(),
            doc: None,
            fields: vec![FieldDecl {
                name: "分类".into(),
                doc: None,
                ty: TypeExpr::Text,
                span: Span::default(),
            }],
            span: Span::default(),
        };
        let f = FlowDecl {
            name: "测试".into(),
            type_params: Vec::new(),
            doc: None,
            params: vec![Param {
                name: "x".into(),
                ty: TypeExpr::Named("工单".into()),
                default: None,
                span: Span::default(),
            }],
            ret_ty: TypeExpr::Int,
            body: vec![Stmt::Return {
                value: Some(Expr {
                    kind: ExprKind::FieldAccess {
                        object: Box::new(Expr {
                            kind: ExprKind::Ident("x".into()),
                            span: Span::default(),
                        }),
                        field: "不存在".into(),
                    },
                    span: Span::default(),
                }),
                span: Span::default(),
            }],
            span: Span::default(),
        };
        let prog = Program {
            decls: vec![TopDecl::Struct(s), TopDecl::Flow(f)],
        };
        let errs = check(&prog).unwrap_err();
        assert!(errs.iter().any(|e| e.code == "E2020"));
    }
}
