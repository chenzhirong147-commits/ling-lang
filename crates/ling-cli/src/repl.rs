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
        "引入 ", "模型 ", "策略 ", "结构 ", "类型 ", "常量 ", "工具 ", "任务 ", "流程 ", "函数 ",
        "实现 ", "测试 ", "结构｛",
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
}
