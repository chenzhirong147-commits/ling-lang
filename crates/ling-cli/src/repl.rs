use ling_codegen_cranelift::CompiledProgram;
use ling_mir::lower;
use ling_parser::parse;
use ling_rt::{init_runtime, read_value, reset_heap_epoch, LingVal, RuntimeConfig};
use ling_sema::check;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

pub struct ReplSession {
    pub top_decls: Vec<String>,
    pub stmts: Vec<String>,
    pub config: RuntimeConfig,
}

impl ReplSession {
    pub fn new(config: RuntimeConfig) -> Self {
        Self {
            top_decls: Vec::new(),
            stmts: Vec::new(),
            config,
        }
    }

    pub fn eval_input(&mut self, raw: &str) -> Result<Option<LingVal>, String> {
        let code = raw.trim();
        if code.is_empty() {
            return Ok(None);
        }

        // 1. 顶层声明直接追加并校验
        if is_top_decl_start(code) {
            let mut trial_decls = self.top_decls.clone();
            trial_decls.push(code.to_string());
            let synthetic = build_synthetic_source(&trial_decls, &self.stmts, None);
            validate_only(&synthetic)?;
            self.top_decls = trial_decls;
            return Ok(None);
        }

        // 2. 先尝试作为表达式求值并返回结果
        let expr_src = build_synthetic_source(&self.top_decls, &self.stmts, Some(code));
        if let Ok(val) = compile_and_run_repl(&expr_src, &self.config) {
            return Ok(Some(val));
        }

        // 3. 否则作为持久化语句（赋值、常量、循环、结构体修改等）执行
        let mut trial_stmts = self.stmts.clone();
        trial_stmts.push(code.to_string());
        let stmt_src = build_synthetic_source(&self.top_decls, &trial_stmts, None);
        let val = compile_and_run_repl(&stmt_src, &self.config)?;
        self.stmts = trial_stmts;
        if matches!(val, LingVal::Null) {
            Ok(None)
        } else {
            Ok(Some(val))
        }
    }
}

pub fn run_repl(mock: bool, trace: bool, cache: bool) {
    println!("====================================================================");
    println!("  灵语（Ling）v0.7 交互式解释器 (Cranelift JIT REPL)");
    println!("  支持即时表达式、变量持久化、方法/泛型/ADT/并发与全套 104 个纯中文原语");
    println!("  命令: :help/:帮助 | :load <文件> | :vars/:变量 | :reset | :quit");
    println!("====================================================================");

    let mut session = ReplSession::new(RuntimeConfig {
        mock_mode: mock,
        trace,
        stream: false,
        use_cache: cache,
    });

    let stdin = io::stdin();
    let mut buffer = String::new();

    loop {
        if buffer.is_empty() {
            print!("灵语> ");
        } else {
            print!("...  ");
        }
        let _ = io::stdout().flush();

        let mut line = String::new();
        match stdin.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("读取输入失败: {}", e);
                break;
            }
        }

        let trimmed = line.trim();
        if buffer.is_empty() {
            match trimmed {
                "" => continue,
                ":quit" | ":exit" | ":q" | ":退出" => {
                    println!("再见！");
                    break;
                }
                ":help" | ":h" | ":帮助" => {
                    println!(
                        "REPL 快捷命令:\n  \
                         :help / :帮助          显示帮助\n  \
                         :vars / :变量          查看已加载的定义与语句历史\n  \
                         :load <路径.ling>      加载外部 .ling 文件定义到当前会话\n  \
                         :reset / :清空         清空当前会话状态\n  \
                         :quit / :退出          退出交互终端\n\n\
                         示例:\n  \
                         x = 10\n  \
                         x += 5\n  \
                         x % 4\n  \
                         排序（【3，1，2】）\n  \
                         唯一标识（）"
                    );
                    continue;
                }
                ":reset" | ":清空" => {
                    session.top_decls.clear();
                    session.stmts.clear();
                    println!("已清空当前 REPL 会话状态。");
                    continue;
                }
                ":vars" | ":变量" => {
                    println!("已定义顶层块 ({} 个):", session.top_decls.len());
                    for d in &session.top_decls {
                        println!("  {}", d.lines().next().unwrap_or(""));
                    }
                    println!("已执行语句 ({} 条):", session.stmts.len());
                    for s in &session.stmts {
                        println!("  {}", s);
                    }
                    continue;
                }
                _ if trimmed.starts_with(":load ") || trimmed.starts_with(":加载 ") => {
                    let path_str = trimmed
                        .trim_start_matches(":load ")
                        .trim_start_matches(":加载 ")
                        .trim()
                        .trim_matches('"');
                    match fs::read_to_string(Path::new(path_str)) {
                        Ok(src) => {
                            let mut trial = session.top_decls.clone();
                            trial.push(src);
                            let synthetic = build_synthetic_source(&trial, &session.stmts, None);
                            match validate_only(&synthetic) {
                                Ok(()) => {
                                    session.top_decls = trial;
                                    println!("已成功加载 '{}'", path_str);
                                }
                                Err(e) => eprintln!("加载失败:\n{}", e),
                            }
                        }
                        Err(e) => eprintln!("无法读取文件 '{}': {}", path_str, e),
                    }
                    continue;
                }
                _ => {}
            }
        }

        buffer.push_str(&line);
        if brace_balance(&buffer) > 0 {
            continue;
        }

        let input = std::mem::take(&mut buffer);
        match session.eval_input(&input) {
            Ok(Some(val)) => println!("=> {}", val.to_display_string()),
            Ok(None) => {}
            Err(err) => eprintln!("{}", err),
        }
    }
}

fn is_top_decl_start(code: &str) -> bool {
    let prefixes = [
        "引入 ", "模型 ", "策略 ", "结构 ", "类型 ", "接口 ", "常量 ", "工具 ", "任务 ", "流程 ",
        "函数 ", "实现 ", "测试 ", "私有 ", "公开 ", "结构｛",
    ];
    prefixes.iter().any(|p| code.starts_with(p))
}

fn brace_balance(s: &str) -> i32 {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut depth = 0i32;
    let mut in_quote = false;
    let mut in_angle = false;
    let mut in_corner = false;
    let mut in_comment = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_comment {
            if ch == '\n' {
                in_comment = false;
            }
            i += 1;
            continue;
        }
        if in_quote {
            if ch == '\\' && i + 1 < chars.len() {
                i += 2;
                continue;
            }
            if ch == '"' || ch == '”' {
                in_quote = false;
            }
            i += 1;
            continue;
        }
        if in_angle {
            if ch == '》' && i + 1 < chars.len() && chars[i + 1] == '》' {
                in_angle = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_corner {
            if ch == '』' {
                in_corner = false;
            }
            i += 1;
            continue;
        }

        if ch == '#' || ch == '＃' {
            in_comment = true;
            i += 1;
            continue;
        }
        if ch == '《' && i + 1 < chars.len() && chars[i + 1] == '《' {
            in_angle = true;
            i += 2;
            continue;
        }
        if ch == '『' {
            in_corner = true;
            i += 1;
            continue;
        }
        if ch == '"' || ch == '“' {
            in_quote = true;
            i += 1;
            continue;
        }
        match ch {
            '{' | '｛' => depth += 1,
            '}' | '｝' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    depth
}

fn build_synthetic_source(
    top_decls: &[String],
    stmts: &[String],
    tail_expr: Option<&str>,
) -> String {
    let mut src = String::new();
    for d in top_decls {
        src.push_str(d);
        src.push('\n');
    }
    src.push_str("流程 __repl_main（）-》 文本？ ｛\n");
    for s in stmts {
        src.push_str("    ");
        src.push_str(s);
        src.push('\n');
    }
    if let Some(expr) = tail_expr {
        src.push_str("    __repl_val ＝ ");
        src.push_str(expr);
        src.push_str("\n    返回 __repl_val\n");
    } else {
        src.push_str("    返回 无\n");
    }
    src.push_str("｝\n");
    src
}

fn validate_only(source: &str) -> Result<(), String> {
    let ast = parse(source).map_err(|diags| {
        diags
            .into_iter()
            .map(|d| d.render("<repl>", source))
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    check(&ast).map_err(|diags| {
        diags
            .into_iter()
            .map(|d| d.render("<repl>", source))
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    Ok(())
}

static REPL_JIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn compile_and_run_repl(source: &str, config: &RuntimeConfig) -> Result<LingVal, String> {
    let ast = parse(source).map_err(|diags| {
        diags
            .into_iter()
            .map(|d| d.render("<repl>", source))
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    let sema = check(&ast).map_err(|diags| {
        diags
            .into_iter()
            .map(|d| d.render("<repl>", source))
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    let mir = lower(&ast, &sema);
    let _jit_guard = REPL_JIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let compiled = CompiledProgram::compile(&mir)?;
    init_runtime(mir, config.clone());
    let h = compiled.call_native("__repl_main", &[])?;
    let val = read_value(h);
    reset_heap_epoch();
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_repl_session_state_and_expressions() {
        let mut s = ReplSession::new(RuntimeConfig {
            mock_mode: true,
            ..Default::default()
        });
        assert!(s.eval_input("x = 10").unwrap().is_none());
        assert!(s.eval_input("x += 5").unwrap().is_none());
        let r = s.eval_input("x % 4").unwrap().unwrap();
        assert_eq!(r, LingVal::Int(3));

        s.eval_input("函数 翻倍（数：整数，倍数：整数 ＝ 2）-》 整数 ｛ 返回 数 × 倍数 ｝")
            .unwrap();
        let r2 = s.eval_input("翻倍（x）").unwrap().unwrap();
        assert_eq!(r2, LingVal::Int(30));
    }

    #[test]
    fn test_runtime_method_mutation_default_args_state_try_break_and_merge() {
        let mut s = ReplSession::new(RuntimeConfig {
            mock_mode: true,
            ..Default::default()
        });
        s.eval_input("结构 计数 ｛ 值：整数 ｝").unwrap();
        s.eval_input(
            "实现 计数 ｛\n\
             函数 增加（自身，步：整数 ＝ 1）-》 整数 ｛\n\
             自身。值 ＝ 自身。值 ＋ 步\n\
             返回 自身。值\n\
             ｝\n\
             ｝",
        )
        .unwrap();
        s.eval_input(
            "函数 测原地变更（）-》 整数【】 ｛\n\
             器 ＝ 计数 ｛ 值：10 ｝\n\
             甲 ＝ 器。增加（5）\n\
             乙 ＝ 器。增加（）\n\
             丙 ＝ 器。增加（步＝4）\n\
             返回 【甲，乙，丙，器。值】\n\
             ｝",
        )
        .unwrap();
        assert_eq!(
            s.eval_input("测原地变更（）").unwrap(),
            Some(LingVal::list(vec![
                LingVal::Int(15),
                LingVal::Int(16),
                LingVal::Int(20),
                LingVal::Int(20),
            ]))
        );

        // 清状态按单键删除，不清空其他键
        s.eval_input("设状态（“甲”，1）").unwrap();
        s.eval_input("设状态（“乙”，2）").unwrap();
        s.eval_input("清状态（“甲”）").unwrap();
        assert_eq!(s.eval_input("取状态（“甲”）").unwrap(), Some(LingVal::Null));
        assert_eq!(s.eval_input("取状态（“乙”）").unwrap(), Some(LingVal::Int(2)));
        s.eval_input("清状态（）").unwrap();

        // 尝试块内 跳出 不得泄漏 try_depth
        s.eval_input(
            "函数 测跳出（）-》 整数 ｛\n\
             遍历 位 在 0。。3 ｛\n\
             尝试 ｛ 跳出 ｝ 捕获 错 ｛｝\n\
             ｝\n\
             尝试 ｛ 抛出 “炸” ｝ 捕获 错 ｛ 返回 1 ｝\n\
             返回 0\n\
             ｝",
        )
        .unwrap();
        assert_eq!(s.eval_input("测跳出（）").unwrap(), Some(LingVal::Int(1)));

        // 合并 支持 Struct + Map（数据表重载后更新记录）
        let merged = s
            .eval_input("合并（计数 ｛ 值：1 ｝，映射 ｛ “值”：99 ｝）【“值”】")
            .unwrap();
        assert_eq!(merged, Some(LingVal::Int(99)));
    }

    #[test]
    fn test_p0_exception_unwinding_real_gc_runtime_env_and_const_safety() {
        let mut s = ReplSession::new(RuntimeConfig {
            mock_mode: true,
            ..Default::default()
        });

        // 1. 跨函数异常栈展开：被调函数抛出后必须立即中止被调函数和调用方 try 块后续语句
        s.eval_input(
            "函数 内层抛错（日志：文本【】）-》 整数 ｛\n\
             追加（日志，“进入内层”）\n\
             抛出 “深层故障”\n\
             追加（日志，“不应执行内层后续”）\n\
             返回 999\n\
             ｝",
        )
        .unwrap();
        s.eval_input(
            "函数 测栈展开（）-》 文本 ｛\n\
             日志 ＝ 【】\n\
             尝试 ｛\n\
             内层抛错（日志）\n\
             追加（日志，“不应执行外层后续”）\n\
             ｝ 捕获 错 ｛\n\
             追加（日志，“捕获：” ＋ 错）\n\
             ｝\n\
             返回 拼接（日志，“|”）\n\
             ｝",
        )
        .unwrap();
        assert_eq!(
            s.eval_input("测栈展开（）").unwrap(),
            Some(LingVal::str("进入内层|捕获：深层故障"))
        );

        // 2. 真实 Mark-Sweep GC：单函数紧密循环内分配大量临时字符串并触发回收，不泄漏且保活对象完好
        s.eval_input(
            "函数 测循环真GC（）-》 整数【】 ｛\n\
             常驻 ＝ “核心数据” ＋ “_保活”\n\
             遍历 位 在 0。。6000 ｛\n\
             临时 ＝ “短暂对象_” ＋ 转文本（位）\n\
             ｝\n\
             统计 ＝ 内存回收（）\n\
             若 常驻 ！＝ “核心数据_保活” ｛ 返回 【-1，0，0】 ｝\n\
             返回 【统计【“累计回收”】，统计【“活跃句柄”】，统计【“堆总槽位”】】\n\
             ｝",
        )
        .unwrap();
        let gc_res = s.eval_input("测循环真GC（）").unwrap();
        match gc_res {
            Some(LingVal::List(items)) => {
                let reclaimed = match items.first() {
                    Some(LingVal::Int(n)) => *n,
                    _ => 0,
                };
                let active = match items.get(1) {
                    Some(LingVal::Int(n)) => *n,
                    _ => 999999,
                };
                let total_slots = match items.get(2) {
                    Some(LingVal::Int(n)) => *n,
                    _ => 999999,
                };
                assert!(reclaimed >= 5000, "应回收至少 5000 个临时对象，实际 {}", reclaimed);
                assert!(active < 32, "回收后活跃句柄应极小，实际 {}", active);
                assert!(total_slots < 8500, "12000+ 次分配应被自动 GC 水位限制在 8500 槽位内，实际 {}", total_slots);
            }
            other => panic!("期望列表，得到 {:?}", other),
        }

        // 3. 运行期 环境() 读取（不是编译期固化）
        std::env::set_var("LING_P0_RUNTIME_ENV_TEST", "动态值A");
        s.eval_input("函数 读动态环境（）-》 文本 ｛ 返回 环境（“LING_P0_RUNTIME_ENV_TEST”） ｝")
            .unwrap();
        assert_eq!(
            s.eval_input("读动态环境（）").unwrap(),
            Some(LingVal::str("动态值A"))
        );
        std::env::set_var("LING_P0_RUNTIME_ENV_TEST", "动态值B");
        assert_eq!(
            s.eval_input("读动态环境（）").unwrap(),
            Some(LingVal::str("动态值B"))
        );
        std::env::remove_var("LING_P0_RUNTIME_ENV_TEST");

        // 4. 常量结构字段与闭包内常量修改必须报 E2031
        let bad_const_field = ling_parser::parse(
            "结构 盒 ｛ 值：整数 ｝\n函数 测（）-》 整数 ｛ 常量 器 ＝ 盒 ｛ 值：1 ｝\n 器。值 ＝ 2\n 返回 器。值 ｝",
        )
        .unwrap();
        let errs = ling_sema::check(&bad_const_field).unwrap_err();
        assert!(errs.iter().any(|d| d.code == "E2031"));

        let bad_const_lambda = ling_parser::parse(
            "函数 测（）-》 整数 ｛ 常量 限 ＝ 10\n 闭 ＝ 函数（甲）｛ 限 ＝ 甲\n 返回 限 ｝\n 返回 1 ｝",
        )
        .unwrap();
        let errs2 = ling_sema::check(&bad_const_lambda).unwrap_err();
        assert!(errs2.iter().any(|d| d.code == "E2031"));

        // 5. 整数字面量溢出必须报 E0003
        let overflow_err = ling_parser::parse("函数 测（）-》 整数 ｛ 返回 99999999999999999999999 ｝").unwrap_err();
        assert!(overflow_err.iter().any(|d| d.code == "E0003"));
    }

    #[test]
    fn test_p1_traits_generics_func_types_visibility_bitwise_bytes_and_match() {
        let mut s = ReplSession::new(RuntimeConfig {
            mock_mode: true,
            ..Default::default()
        });

        // 1. 接口（Trait）+ 默认方法 + 多态派发 + 泛型接口约束
        s.eval_input(
            "接口 可描述 ｛\n\
             函数 标题（自身）-》 文本\n\
             函数 标签（自身）-》 文本 ｛ 返回 “【” ＋ 自身。标题（） ＋ “】” ｝\n\
             ｝",
        )
        .unwrap();
        s.eval_input("结构 猫 ｛ 名：文本 ｝").unwrap();
        s.eval_input("结构 狗 ｛ 名：文本 ｝").unwrap();
        s.eval_input("结构 石头 ｛ 重：整数 ｝").unwrap();
        s.eval_input(
            "实现 可描述 为 猫 ｛\n\
             函数 标题（自身）-》 文本 ｛ 返回 “猫:” ＋ 自身。名 ｝\n\
             ｝",
        )
        .unwrap();
        s.eval_input(
            "实现 可描述 为 狗 ｛\n\
             函数 标题（自身）-》 文本 ｛ 返回 “狗:” ＋ 自身。名 ｝\n\
             ｝",
        )
        .unwrap();
        s.eval_input(
            "函数 输出描述（项：可描述）-》 文本 ｛ 返回 项。标签（） ｝",
        )
        .unwrap();
        s.eval_input(
            "函数 泛型描述《型：可描述》（项：型）-》 文本 ｛ 返回 项。标签（） ｝",
        )
        .unwrap();
        assert_eq!(
            s.eval_input("输出描述（猫 ｛ 名：“咪咪” ｝） ＋ “|” ＋ 泛型描述（狗 ｛ 名：“旺财” ｝）")
                .unwrap(),
            Some(LingVal::str("【猫:咪咪】|【狗:旺财】"))
        );

        // 2. 接口缺方法(E2041)、泛型约束违反(E2042)、泛型参数数量不匹配(E2043)、泛型字段精准类型替换(E2022)
        let missing_method = ling_parser::parse(
            "接口 需实现 ｛ 函数 跑（自身）-》 整数 ｝\n结构 车 ｛ 号：整数 ｝\n实现 需实现 为 车 ｛｝",
        )
        .unwrap();
        let e_missing = ling_sema::check(&missing_method).unwrap_err();
        assert!(e_missing.iter().any(|d| d.code == "E2041"));

        let bad_bound = ling_parser::parse(
            "接口 可印 ｛ 函数 印（自身）-》 文本 ｝\n结构 石 ｛ 重：整数 ｝\n函数 调《型：可印》（甲：型）-》 文本 ｛ 返回 “” ｝\n函数 主（）-》 文本 ｛ 返回 调（石 ｛ 重：1 ｝） ｝",
        )
        .unwrap();
        let e_bound = ling_sema::check(&bad_bound).unwrap_err();
        assert!(e_bound.iter().any(|d| d.code == "E2042"));

        let bad_arity = ling_parser::parse(
            "结构 盒《型》 ｛ 值：型 ｝\n函数 主（甲：盒《整数，文本》）-》 整数 ｛ 返回 0 ｝",
        )
        .unwrap();
        let e_arity = ling_sema::check(&bad_arity).unwrap_err();
        assert!(e_arity.iter().any(|d| d.code == "E2043"));

        let bad_generic_field = ling_parser::parse(
            "结构 盒《型》 ｛ 值：型 ｝\n函数 吃文本（文：文本）-》 整数 ｛ 返回 长度（文） ｝\n函数 主（）-》 整数 ｛ 器 ＝ 盒 ｛ 值：123 ｝\n 返回 吃文本（器。值） ｝",
        )
        .unwrap();
        let e_gfield = ling_sema::check(&bad_generic_field).unwrap_err();
        assert!(e_gfield.iter().any(|d| d.code == "E2022"));

        // 3. 一等函数类型（高阶函数参数与闭包返回类型校验 + 实际运行）
        s.eval_input(
            "函数 应用两次（值：整数，变换器：函数（整数）-》 整数）-》 整数 ｛\n\
             返回 变换器（变换器（值））\n\
             ｝",
        )
        .unwrap();
        assert_eq!(
            s.eval_input("应用两次（3，函数（甲：整数）-》 整数 ｛ 返回 甲 × 2 ｝）")
                .unwrap(),
            Some(LingVal::Int(12))
        );
        let bad_fn_call = ling_parser::parse(
            "函数 调（器：函数（整数）-》 整数）-》 整数 ｛ 返回 器（“错类型”） ｝",
        )
        .unwrap();
        let e_fn = ling_sema::check(&bad_fn_call).unwrap_err();
        assert!(e_fn.iter().any(|d| d.code == "E2022"));

        // 4. 跨模块私有可见性检查（E2045）
        let tmp_dir = std::env::temp_dir().join("ling_p1_vis_test");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let mod_file = tmp_dir.join("内库.ling");
        let main_file = tmp_dir.join("主入口.ling");
        std::fs::write(
            &mod_file,
            "私有 函数 机密（）-》 整数 ｛ 返回 7 ｝\n公开 函数 公开值（）-》 整数 ｛ 返回 机密（） ＋ 1 ｝\n",
        )
        .unwrap();
        std::fs::write(
            &main_file,
            "引入 “内库” 作为 内\n函数 主（）-》 整数 ｛ 返回 内。机密（） ｝\n",
        )
        .unwrap();
        let (vis_ast, _) = ling_parser::parse_file_with_imports(&main_file).unwrap();
        let e_vis = ling_sema::check(&vis_ast).unwrap_err();
        assert!(e_vis.iter().any(|d| d.code == "E2045"));
        let _ = std::fs::remove_dir_all(&tmp_dir);

        // 5. 位运算、幂运算、进制/下划线/科学计数法、闭区间 `。。＝`、转义与字节集
        assert_eq!(
            s.eval_input("（0x0F ＆ 0b1010） ＋ （0o10 ｜ 1） ＋ （5 ＾ 3） ＋ （2 ×× 4） ＋ 左移（1，5） ＋ 右移（64，2）")
                .unwrap(),
            Some(LingVal::Int(10 + 9 + 6 + 16 + 32 + 16))
        );
        assert_eq!(
            s.eval_input("长度（1。。＝5） ＋ 1_000 ＋ 取整（1.5e2）").unwrap(),
            Some(LingVal::Int(1155))
        );
        assert_eq!(
            s.eval_input("“\\x41\\u{4E2D}”").unwrap(),
            Some(LingVal::str("A中"))
        );
        s.eval_input(
            "函数 测字节集（）-》 文本 ｛\n\
             甲 ＝ 文本转字节（“AB”）\n\
             写字节（甲，1，67）\n\
             乙 ＝ 建字节集（1，68）\n\
             合 ＝ 字节拼接（甲，乙）\n\
             返回 字节转文本（字节切片（合，0，3）） ＋ “:” ＋ 转文本（字节长度（合）） ＋ “:” ＋ 转文本（读字节（合，2））\n\
             ｝",
        )
        .unwrap();
        assert_eq!(
            s.eval_input("测字节集（）").unwrap(),
            Some(LingVal::str("ACD:3:68"))
        );

        // 6. 增强模式匹配：嵌套 ADT 解构 + 或模式 + 范围模式 + 守卫 `若`
        s.eval_input("类型 内态 ＝ 数（整数）、空").unwrap();
        s.eval_input("类型 外包 ＝ 装（内态）、无包").unwrap();
        s.eval_input(
            "函数 测匹配（包：外包，分：整数）-》 文本 ｛\n\
             级 ＝ “”\n\
             匹配 分 ｛\n\
                 1 、 2 、 3：级 ＝ “低”\n\
                 4。。＝9：级 ＝ “中”\n\
                 默认：级 ＝ “高”\n\
             ｝\n\
             匹配 包 ｛\n\
                 装（数（值）） 若 值 》 100：返回 级 ＋ “:大:” ＋ 转文本（值）\n\
                 装（数（值））：返回 级 ＋ “:小:” ＋ 转文本（值）\n\
                 装（空）：返回 级 ＋ “:内空”\n\
                 无包：返回 级 ＋ “:无”\n\
             ｝\n\
             ｝",
        )
        .unwrap();
        assert_eq!(
            s.eval_input("测匹配（装（数（150）），2） ＋ “|” ＋ 测匹配（装（数（20）），6） ＋ “|” ＋ 测匹配（装（空），10）")
                .unwrap(),
            Some(LingVal::str("低:大:150|中:小:20|高:内空"))
        );
    }

    #[test]
    fn test_p1_static_diagnostics_for_traits_generics_visibility_and_func_types() {
        let check_codes = |src: &str| -> Vec<String> {
            let prog = ling_parser::parse(src).expect("should parse");
            match ling_sema::check(&prog) {
                Ok(_) => Vec::new(),
                Err(diags) => diags.into_iter().map(|d| d.code.to_string()).collect(),
            }
        };

        // E2040: 实现未定义接口
        let codes = check_codes(
            "结构 甲 ｛ 值：整数 ｝\n\
             实现 未知接口 为 甲 ｛ 函数 算（自身）-》 整数 ｛ 返回 1 ｝ ｝",
        );
        assert!(codes.iter().any(|c| c == "E2040"), "got: {:?}", codes);

        // E2041: 缺少接口必选方法
        let codes = check_codes(
            "接口 可算 ｛ 函数 算（自身）-》 整数 ｝\n\
             结构 甲 ｛ 值：整数 ｝\n\
             实现 可算 为 甲 ｛｝",
        );
        assert!(codes.iter().any(|c| c == "E2041"), "got: {:?}", codes);

        // E2042: 违反泛型接口约束
        let codes = check_codes(
            "接口 可展 ｛ 函数 展（自身）-》 文本 ｝\n\
             结构 狗 ｛ 名：文本 ｝\n\
             函数 打印展《型：可展》（物：型）-》 文本 ｛ 返回 物。展（） ｝\n\
             流程 主流程（）-》 文本 ｛ 返回 打印展（狗｛ 名：“旺财” ｝） ｝",
        );
        assert!(codes.iter().any(|c| c == "E2042"), "got: {:?}", codes);

        // E2043: 泛型类型参数个数不匹配
        let codes = check_codes(
            "结构 盒《型》 ｛ 值：型 ｝\n\
             函数 错用（甲：盒《整数，文本》）-》 整数 ｛ 返回 0 ｝",
        );
        assert!(codes.iter().any(|c| c == "E2043"), "got: {:?}", codes);

        // E2045: 真实跨文件模块引入下，模块内可访问私有函数，模块外禁止访问私有函数
        let tmp_dir = std::env::temp_dir().join(format!(
            "ling_p1_vis_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let lib_file = tmp_dir.join("工具库.ling");
        let ok_main = tmp_dir.join("主_合法.ling");
        let bad_main = tmp_dir.join("主_越权.ling");
        std::fs::write(
            &lib_file,
            "私有 函数 秘密（）-》 整数 ｛ 返回 42 ｝\n\
             公开 函数 公开口（）-》 整数 ｛ 返回 秘密（） ｝\n",
        )
        .unwrap();
        std::fs::write(
            &ok_main,
            "引入 “工具库.ling” 作为 工具库\n\
             流程 主（）-》 整数 ｛ 返回 工具库。公开口（） ｝\n",
        )
        .unwrap();
        std::fs::write(
            &bad_main,
            "引入 “工具库.ling” 作为 工具库\n\
             流程 主（）-》 整数 ｛ 返回 工具库。秘密（） ｝\n",
        )
        .unwrap();
        let ok_prog = ling_parser::parse_str_with_imports(
            &std::fs::read_to_string(&ok_main).unwrap(),
            &ok_main,
        )
        .expect("ok_main should parse");
        assert!(
            ling_sema::check(&ok_prog).is_ok(),
            "internal private call via public API should pass"
        );
        let bad_prog = ling_parser::parse_str_with_imports(
            &std::fs::read_to_string(&bad_main).unwrap(),
            &bad_main,
        )
        .expect("bad_main should parse");
        let codes: Vec<String> = ling_sema::check(&bad_prog)
            .unwrap_err()
            .into_iter()
            .map(|d| d.code.to_string())
            .collect();
        let _ = std::fs::remove_dir_all(&tmp_dir);
        assert!(codes.iter().any(|c| c == "E2045"), "got: {:?}", codes);

        // 函数类型实参不匹配检查
        let codes = check_codes(
            "函数 套用（值：整数，处理器：函数（整数）-》 整数）-》 整数 ｛ 返回 处理器（值） ｝\n\
             函数 转字（甲：整数）-》 文本 ｛ 返回 转文本（甲） ｝\n\
             流程 主（）-》 整数 ｛ 返回 套用（1，转字） ｝",
        );
        assert!(!codes.is_empty(), "expected function type mismatch error");
    }

    #[test]
    fn test_p1_bugfix_regressions() {
        // 1. 词法器严格拦截畸形转义与非法进制/科学计数法
        assert!(ling_lexer::tokenize("“\\x4G”").is_err());
        assert!(ling_lexer::tokenize("“\\u{D800}”").is_err());
        assert!(ling_lexer::tokenize("“\\u{110000}”").is_err());
        assert!(ling_lexer::tokenize("“\\u{4e2d”\n函数 甲（）｛ 返回 1 ｝").is_err());
        assert!(ling_lexer::tokenize("0b102").is_err());
        assert!(ling_lexer::tokenize("0x1g").is_err());
        assert!(ling_lexer::tokenize("1e2e3").is_err());

        let mut s = ReplSession::new(RuntimeConfig::default());

        // 2. 匹配守卫 `若 ... -》` 不再被管道运算符吞掉
        s.eval_input(
            "函数 测守卫箭头（甲：整数）-》 整数 ｛\n\
             匹配 甲 ｛\n\
                 1 若 甲 》 0 -》 返回 11\n\
                 默认 -》 返回 22\n\
             ｝\n\
             ｝",
        )
        .unwrap();
        assert_eq!(s.eval_input("测守卫箭头（1）").unwrap(), Some(LingVal::Int(11)));

        // 3. 单表达式 Lambda 返回结构体字面量与映射字面量不再被误判为块体 Lambda
        s.eval_input("结构 坐标 ｛ 横：整数，纵：整数 ｝").unwrap();
        s.eval_input("造 ＝ 函数（甲）-》 坐标 ｛ 横：甲，纵：甲 ＋ 1 ｝").unwrap();
        assert_eq!(s.eval_input("造（5）。纵").unwrap(), Some(LingVal::Int(6)));
        s.eval_input("造图 ＝ 函数（甲）-》 映射 ｛ “值”：甲 ｝").unwrap();
        assert_eq!(s.eval_input("造图（9）【“值”】").unwrap(), Some(LingVal::Int(9)));

        // 4. 或模式 ADT 绑定真正汇聚至分支体与守卫（不再静默返回 Null）
        s.eval_input("类型 图元 ＝ 圆（整数）、方（整数）").unwrap();
        s.eval_input(
            "函数 取图值（图：图元）-》 整数 ｛\n\
             匹配 图 ｛\n\
                 圆（值） 、 方（值） 若 值 》 10：返回 值 × 2\n\
                 圆（值） 、 方（值）：返回 值\n\
             ｝\n\
             ｝",
        )
        .unwrap();
        assert_eq!(
            s.eval_input("取图值（圆（21）） ＋ 取图值（方（5））").unwrap(),
            Some(LingVal::Int(47))
        );

        // 5. 固有 `实现` 覆盖 `接口` 默认方法不再重复定义函数，且接口多态支持常量与字段赋值
        s.eval_input(
            "接口 可标 ｛\n\
             函数 名（自身）-》 文本\n\
             函数 标（自身）-》 文本 ｛ 返回 “默:” ＋ 自身。名（） ｝\n\
             ｝",
        )
        .unwrap();
        s.eval_input("结构 鸟 ｛ 称：文本 ｝").unwrap();
        s.eval_input("实现 鸟 ｛ 函数 标（自身）-》 文本 ｛ 返回 “自:” ＋ 自身。称 ｝ ｝")
            .unwrap();
        s.eval_input("实现 可标 为 鸟 ｛ 函数 名（自身）-》 文本 ｛ 返回 自身。称 ｝ ｝")
            .unwrap();
        s.eval_input("结构 笼子 ｛ 宠：可标 ｝").unwrap();
        s.eval_input("常量 默认鸟：可标 ＝ 鸟 ｛ 称：“雀” ｝").unwrap();
        s.eval_input(
            "函数 测多态（）-》 文本 ｛\n\
             器 ＝ 笼子 ｛ 宠：默认鸟 ｝\n\
             器。宠 ＝ 鸟 ｛ 称：“燕” ｝\n\
             返回 器。宠。标（）\n\
             ｝",
        )
        .unwrap();
        assert_eq!(s.eval_input("测多态（）").unwrap(), Some(LingVal::str("自:燕")));

        // 6. 幂优先级 `-2 ** 2 == -4`、整数负幂声音一致、移位与 64 位字节下标边界安全
        assert_eq!(s.eval_input("-2 ** 2").unwrap(), Some(LingVal::Int(-4)));
        assert_eq!(s.eval_input("（-2） ** 2").unwrap(), Some(LingVal::Int(4)));
        assert_eq!(s.eval_input("2.0 ** -1").unwrap(), Some(LingVal::Float(0.5)));
        assert_eq!(s.eval_input("（2 ** -1） ＆ 1").unwrap(), Some(LingVal::Int(0)));
        assert_eq!(s.eval_input("左移（1，64）").unwrap(), Some(LingVal::Int(0)));
        assert_eq!(s.eval_input("左移（8，-1）").unwrap(), Some(LingVal::Int(0)));
        assert_eq!(s.eval_input("右移（-8，64）").unwrap(), Some(LingVal::Int(-1)));
        s.eval_input(
            "函数 测字节边界（）-》 文本 ｛\n\
             甲 ＝ 文本转字节（“ABCD”）\n\
             越读 ＝ 读字节（甲，4294967296）\n\
             越写 ＝ 写字节（甲，4294967296，90）\n\
             尾切 ＝ 字节转文本（字节切片（甲，-2））\n\
             返回 转文本（越读） ＋ “:” ＋ 转文本（越写） ＋ “:” ＋ 尾切 ＋ “:” ＋ 字节转文本（甲）\n\
             ｝",
        )
        .unwrap();
        assert_eq!(
            s.eval_input("测字节边界（）").unwrap(),
            Some(LingVal::str("-1:假:CD:ABCD"))
        );

        // 7. 静态检查补全回归：守卫默认不算穷尽、泛型字段赋值/边界、接口参数类型、跨模块私有工具/结构/模块内私有常量
        let check_codes = |src: &str| -> Vec<String> {
            let prog = ling_parser::parse(src).expect("should parse");
            match ling_sema::check(&prog) {
                Ok(_) => Vec::new(),
                Err(diags) => diags.into_iter().map(|d| d.code.to_string()).collect(),
            }
        };
        let c1 = check_codes(
            "类型 色 ＝ 红 、 蓝\n\
             函数 测（甲：色）-》 整数 ｛ 匹配 甲 ｛ 默认 若 假：返回 1 ｝\n 返回 0 ｝",
        );
        assert!(c1.iter().any(|c| c == "E2029"), "guarded default must not be exhaustive: {:?}", c1);

        let c2 = check_codes(
            "结构 盒《型》 ｛ 值：型 ｝\n\
             函数 测（）-》 整数 ｛ 器 ＝ 盒 ｛ 值：10 ｝\n 器。无域 ＝ 1\n 器。值 ＝ “错”\n 返回 0 ｝",
        );
        assert!(c2.iter().any(|c| c == "E2020") && c2.iter().any(|c| c == "E2022"), "got: {:?}", c2);

        let c3 = check_codes(
            "接口 可印 ｛ 函数 印（自身）-》 文本 ｝\n\
             结构 容《型：可印》 ｛ 项：型 ｝\n\
             函数 测（甲：容《整数》）-》 整数 ｛ 返回 0 ｝",
        );
        assert!(c3.iter().any(|c| c == "E2042"), "primitive must fail trait bound: {:?}", c3);

        let c4 = check_codes(
            "接口 加器 ｛ 函数 加（自身，步：整数）-》 整数 ｝\n\
             结构 器 ｛ 值：整数 ｝\n\
             实现 加器 为 器 ｛ 函数 加（自身，步：文本）-》 整数 ｛ 返回 长度（步） ｝ ｝",
        );
        assert!(c4.iter().any(|c| c == "E2041"), "trait impl param mismatch: {:?}", c4);

        // 跨文件：同模块私有常量互相访问合法，跨模块访问私有结构/工具被 E2045 拦截
        let tmp_dir = std::env::temp_dir().join(format!("ling_p1_bugfix_vis_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let mod_f = tmp_dir.join("内库.ling");
        let ok_f = tmp_dir.join("合.ling");
        let bad_f = tmp_dir.join("越.ling");
        std::fs::write(
            &mod_f,
            "私有 常量 密数 ＝ 40\n\
             公开 常量 明数 ＝ 密数 ＋ 2\n\
             私有 结构 密结 ｛ 值：整数 ｝\n\
             私有 工具 密具（）来自 “noop”\n",
        )
        .unwrap();
        std::fs::write(
            &ok_f,
            "引入 “内库.ling” 作为 内库\n\
             流程 主（）-》 整数 ｛ 返回 内库。明数 ｝\n",
        )
        .unwrap();
        std::fs::write(
            &bad_f,
            "引入 “内库.ling” 作为 内库\n\
             流程 主（甲：内库。密结）-》 文本 ｛ 返回 内库。密具（） ｝\n",
        )
        .unwrap();
        let ok_p = ling_parser::parse_str_with_imports(&std::fs::read_to_string(&ok_f).unwrap(), &ok_f).unwrap();
        assert!(ling_sema::check(&ok_p).is_ok(), "intra-module private const should pass");
        let bad_p = ling_parser::parse_str_with_imports(&std::fs::read_to_string(&bad_f).unwrap(), &bad_f).unwrap();
        let bad_codes: Vec<String> = ling_sema::check(&bad_p)
            .unwrap_err()
            .into_iter()
            .map(|d| d.code.to_string())
            .collect();
        let _ = std::fs::remove_dir_all(&tmp_dir);
        assert!(
            bad_codes.iter().filter(|c| c.as_str() == "E2045").count() >= 2,
            "expected E2045 for both private struct type & private tool call, got: {:?}",
            bad_codes
        );
    }
}
