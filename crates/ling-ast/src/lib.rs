use ling_span::Span;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Program {
    pub decls: Vec<TopDecl>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TopDecl {
    Import(ImportDecl),
    Model(ModelDecl),
    Policy(PolicyDecl),
    Struct(StructDecl),
    TypeAlias(TypeAliasDecl),
    Const(ConstDecl),
    Tool(ToolDecl),
    Task(TaskDecl),
    Flow(FlowDecl),
    Trait(TraitDecl),
    Impl(ImplDecl),
    Test(TestDecl),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraitDecl {
    pub name: String,
    #[serde(default)]
    pub type_params: Vec<String>,
    #[serde(default)]
    pub type_bounds: Vec<(String, String)>,
    #[serde(default)]
    pub is_private: bool,
    pub doc: Option<String>,
    pub methods: Vec<TraitMethodDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraitMethodDecl {
    pub name: String,
    pub doc: Option<String>,
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    #[serde(default)]
    pub default_body: Option<Vec<Stmt>>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImplDecl {
    #[serde(default)]
    pub trait_name: Option<String>,
    pub target: String,
    #[serde(default)]
    pub type_params: Vec<String>,
    #[serde(default)]
    pub type_bounds: Vec<(String, String)>,
    pub methods: Vec<FlowDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportDecl {
    pub path: String,
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeAliasDecl {
    pub name: String,
    #[serde(default)]
    pub type_params: Vec<String>,
    #[serde(default)]
    pub type_bounds: Vec<(String, String)>,
    #[serde(default)]
    pub is_private: bool,
    pub doc: Option<String>,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstDecl {
    pub name: String,
    #[serde(default)]
    pub is_private: bool,
    pub ty: Option<TypeExpr>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelDecl {
    pub name: String,
    pub props: Vec<KeyValue>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyDecl {
    pub name: String,
    pub props: Vec<KeyValue>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyValue {
    pub key: String,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructDecl {
    pub name: String,
    #[serde(default)]
    pub type_params: Vec<String>,
    #[serde(default)]
    pub type_bounds: Vec<(String, String)>,
    #[serde(default)]
    pub is_private: bool,
    pub doc: Option<String>,
    pub fields: Vec<FieldDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDecl {
    pub name: String,
    pub doc: Option<String>,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDecl {
    pub name: String,
    #[serde(default)]
    pub is_private: bool,
    pub doc: Option<String>,
    pub params: Vec<Param>,
    pub ret_ty: Option<TypeExpr>,
    pub source: String,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskDecl {
    pub name: String,
    #[serde(default)]
    pub is_private: bool,
    pub doc: Option<String>,
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    pub props: Vec<KeyValue>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowDecl {
    pub name: String,
    #[serde(default)]
    pub type_params: Vec<String>,
    #[serde(default)]
    pub type_bounds: Vec<(String, String)>,
    #[serde(default)]
    pub is_private: bool,
    pub doc: Option<String>,
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestDecl {
    pub name: String,
    pub input: Expr,
    pub assertions: Vec<AssertStmt>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AssertStmt {
    Expr {
        expr: Expr,
        span: Span,
    },
    Semantic {
        target: Expr,
        condition: String,
        span: Span,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Param {
    pub name: String,
    pub ty: TypeExpr,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumVariantDef {
    pub name: String,
    pub fields: Vec<TypeExpr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TypeExpr {
    Void,
    Text,
    Int,
    Float,
    Bool,
    Image,
    File,
    Named(String),
    Generic {
        name: String,
        args: Vec<TypeExpr>,
    },
    EnumVariants(Vec<EnumVariantDef>),
    Literal(String),
    IntRange { min: i64, max: i64 },
    List(Box<TypeExpr>),
    Map(Box<TypeExpr>, Box<TypeExpr>),
    Optional(Box<TypeExpr>),
    Union(Vec<TypeExpr>),
    Func {
        params: Vec<TypeExpr>,
        ret: Box<TypeExpr>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Stmt {
    Const {
        name: String,
        value: Expr,
        span: Span,
    },
    Assign {
        name: String,
        value: Expr,
        span: Span,
    },
    FieldAssign {
        target: Expr,
        field: String,
        value: Expr,
        span: Span,
    },
    IndexAssign {
        target: Expr,
        index: Expr,
        value: Expr,
        span: Span,
    },
    Throw {
        value: Expr,
        span: Span,
    },
    TryCatch {
        try_body: Vec<Stmt>,
        err_var: String,
        catch_body: Vec<Stmt>,
        span: Span,
    },
    Match {
        target: Expr,
        arms: Vec<MatchArm>,
        span: Span,
    },
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    SemanticIf {
        target: Expr,
        condition: String,
        then_body: Vec<Stmt>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    ForIn {
        item: String,
        val_item: Option<String>,
        iterable: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    While {
        cond: Expr,
        max_iters: Option<i64>,
        body: Vec<Stmt>,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Parallel {
        bindings: Vec<(String, Expr, Span)>,
        span: Span,
    },
    Return {
        value: Option<Expr>,
        span: Span,
    },
    Expr {
        expr: Expr,
        span: Span,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchArm {
    /// None 表示 `默认` 分支
    pub pattern: Option<Expr>,
    /// 或模式追加分支（如 `1 、 2 、 3` 中的 `2`, `3`）
    #[serde(default)]
    pub or_patterns: Vec<Expr>,
    /// 可选守卫条件（如 `分支 若 条件 ｛ ... ｝`）
    #[serde(default)]
    pub guard: Option<Expr>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Null,
    String(String),
    Ident(String),
    List(Vec<Expr>),
    MapInit(Vec<(Expr, Expr)>),
    StructInit {
        name: String,
        fields: Vec<(String, Expr)>,
    },
    Env {
        key: String,
    },
    FieldAccess {
        object: Box<Expr>,
        field: String,
    },
    OptionalFieldAccess {
        object: Box<Expr>,
        field: String,
    },
    TryPropagate {
        expr: Box<Expr>,
    },
    Range {
        start: Box<Expr>,
        end: Box<Expr>,
        #[serde(default)]
        inclusive: bool,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Call {
        callee: String,
        args: Vec<CallArg>,
        is_tool: bool,
    },
    MethodCall {
        object: Box<Expr>,
        method: String,
        args: Vec<CallArg>,
    },
    Pipe {
        input: Box<Expr>,
        callee: String,
        extra_args: Vec<CallArg>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    ParallelFor {
        item: String,
        val_item: Option<String>,
        iterable: Box<Expr>,
        concurrency: Option<Box<Expr>>,
        body: Vec<Stmt>,
    },
    /// 一等公民匿名函数 / 闭包：`函数（甲：整数，乙）-》 表达式` 或 `函数（甲：整数）-》 整数 ｛ ... ｝`
    Lambda {
        params: Vec<String>,
        #[serde(default)]
        param_types: Vec<Option<TypeExpr>>,
        #[serde(default)]
        ret_ty: Option<TypeExpr>,
        body: Vec<Stmt>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallArg {
    pub name: Option<String>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    BitAnd,
    BitOr,
    BitXor,
    Coalesce,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}
