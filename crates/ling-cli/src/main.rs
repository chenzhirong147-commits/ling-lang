mod bench;
mod cache;
mod dap;
mod doc_gen;
mod eval;
mod fmt;
mod lsp;
mod manifest;
mod pkg;
mod registry;
mod repl;
mod sdk_gen;
mod serve;

use ling_codegen_cranelift::{compile_to_object, CompiledProgram};
use ling_mir::{lower, MirModule};
use ling_parser::parse_file_with_imports;
use ling_rt::{
    alloc_value, gc_scope_enter, gc_scope_leave, init_runtime, read_value, take_assertion_failures,
    LingVal, RuntimeConfig,
};
use ling_sema::check;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::Instant;

fn main() {
    // 为深度自举编译/字节码递归执行分配 32 MiB 栈，避免 Windows 默认 1 MiB 栈溢出
    let handle = std::thread::Builder::new()
        .name("ling-main".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(real_main)
        .expect("spawn ling-main thread");
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

fn real_main() {
    let raw_args: Vec<String> = env::args().collect();
    let env_selfhost = env::var("LING_SELFHOST").ok();
    let mut explicit_selfhost = env_selfhost
        .as_deref()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let mut force_rust = env_selfhost
        .as_deref()
        .map(|v| v == "0" || v.eq_ignore_ascii_case("false"))
        .unwrap_or(false);
    let mut args: Vec<String> = Vec::with_capacity(raw_args.len());
    if !raw_args.is_empty() {
        args.push(raw_args[0].clone());
    }
    for a in raw_args.iter().skip(1) {
        if a == "--selfhost" {
            explicit_selfhost = true;
            force_rust = false;
        } else if a == "--rust" || a == "--legacy-rust" {
            force_rust = true;
            explicit_selfhost = false;
        } else {
            args.push(a.clone());
        }
    }
    // v2.0 默认自举优先：当工作区/安装目录存在 bootstrap/ 纯灵语模块且未指定 --rust / LING_SELFHOST=0 时，默认走纯 .ling 自举工具链
    let selfhost = !force_rust
        && (explicit_selfhost || resolve_bootstrap_script("bootstrap/灵语类型检查器.ling").is_ok());
    if args.len() < 2 {
        print_usage();
        process::exit(1);
    }

    let cmd = args[1].as_str();
    match cmd {
        "-h" | "--help" | "help" => {
            print_usage();
            return;
        }
        "-V" | "--version" | "version" => {
            println!("ling {} (灵语纯中文原生 AI 与通用编程语言 / 全栈 0%-Rust 原生不动点快路径 + Stage-7 v5/ELF64/ARM64/WASM + 0%-Rust WASM游乐场 + 跨平台FFI标准库)", env!("CARGO_PKG_VERSION"));
            return;
        }
        "lsp" => {
            if selfhost {
                if let Some(res) = try_run_native_selfhost_stdio(&["lsp".to_string()]) {
                    match res {
                        Ok(code) => {
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生 LSP 启动失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn("bootstrap/灵语语言服务器.ling", "启动LSP标准输入输出服务", &[]) {
                    Ok(_) => return,
                    Err(e) => {
                        eprintln!("启动纯 .ling 自举 LSP 失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            lsp::run_lsp_server();
            return;
        }
        "debug" | "dap" => {
            if selfhost {
                if let Some(res) = try_run_native_selfhost_stdio(&["dap".to_string()]) {
                    match res {
                        Ok(code) => {
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生 DAP 启动失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn("bootstrap/灵语调试器.ling", "启动DAP标准输入输出服务", &[]) {
                    Ok(_) => return,
                    Err(e) => {
                        eprintln!("启动纯 .ling 自举 DAP 失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            dap::run_dap_server();
            return;
        }
        "repl" => {
            if selfhost {
                if let Some(res) = try_run_native_selfhost_stdio(&["repl".to_string()]) {
                    match res {
                        Ok(code) => {
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生 REPL 启动失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn("bootstrap/灵语服务与CLI.ling", "启动纯灵语REPLCLI", &[]) {
                    Ok(_) => return,
                    Err(e) => {
                        eprintln!("纯 .ling 自举 REPL 启动失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let mut mock = false;
            let mut trace = false;
            let mut cache = false;
            for a in args.iter().skip(2) {
                match a.as_str() {
                    "--mock" => mock = true,
                    "--trace" => trace = true,
                    "--cache" => cache = true,
                    _ => {}
                }
            }
            repl::run_repl(mock, trace, cache);
            return;
        }
        "init" => {
            let dir = args.get(2).map(|s| s.as_str()).unwrap_or("ling-demo");
            if selfhost {
                if let Some(res) = try_run_native_selfhost(&["init".to_string(), dir.to_string()]) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生初始化失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn("bootstrap/灵语包管理器.ling", "初始化项目CLI", &[dir.to_string()]) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【包管理失败】") {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举项目初始化失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            if let Err(e) = init_project(dir) {
                eprintln!("初始化项目失败: {}", e);
                process::exit(1);
            }
            return;
        }
        "cache" => {
            let sub = args.get(2).map(|s| s.as_str()).unwrap_or("status");
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if selfhost {
                let native_args = vec![
                    "cache".to_string(),
                    sub.to_string(),
                    "--cwd".to_string(),
                    cwd.to_string_lossy().to_string(),
                ];
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生缓存管理失败，回退至 Rust 路径: {}", e);
                        }
                    }
                }
            }
            match sub {
                "clean" | "clear" | "清理" => match cache::clean_cache(&cwd) {
                    Ok((cnt, bytes)) => {
                        println!(
                            "已清理增量编译缓存：移除 {} 项产物，释放 {:.2} KB",
                            cnt,
                            bytes as f64 / 1024.0
                        );
                    }
                    Err(e) => {
                        eprintln!("清理缓存失败: {}", e);
                        process::exit(1);
                    }
                },
                "status" | "stat" | "状态" => {
                    let st = cache::inspect_cache(&cwd);
                    println!("增量编译缓存目录: {}", st.cache_dir.display());
                    println!(
                        "已缓存构建产物: {} 项 | 总占用: {:.2} KB",
                        st.entry_count,
                        st.total_bytes as f64 / 1024.0
                    );
                    for (backend, cnt) in &st.by_backend {
                        println!("  - 后端 {:<12}: {} 项", backend, cnt);
                    }
                }
                other => {
                    eprintln!("未知 cache 子命令 '{}'，可用: status | clean", other);
                    process::exit(1);
                }
            }
            return;
        }
        "registry" => {
            if selfhost {
                let native_args: Vec<String> = args[1..].to_vec();
                if let Some(res) = try_run_native_selfhost_stdio(&native_args) {
                    match res {
                        Ok(code) => {
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生包注册中心启动失败，回退至 Rust 路径: {}", e);
                        }
                    }
                }
            }
            let sub = args.get(2).map(|s| s.as_str()).unwrap_or("serve");
            if sub != "serve" && sub != "启动" {
                eprintln!("用法: ling registry serve [--host 127.0.0.1] [--port 7878] [--data-dir .ling_registry] [--token <密钥>]");
                process::exit(1);
            }
            let mut host = "127.0.0.1".to_string();
            let mut port: u16 = 7878;
            let mut data_dir = PathBuf::from(".ling_registry");
            let mut token = env::var("LING_REGISTRY_TOKEN").ok().filter(|s| !s.is_empty());
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--host" if i + 1 < args.len() => {
                        host = args[i + 1].clone();
                        i += 1;
                    }
                    "--port" | "-p" if i + 1 < args.len() => {
                        port = args[i + 1].parse().unwrap_or(7878);
                        i += 1;
                    }
                    "--data-dir" | "-d" if i + 1 < args.len() => {
                        data_dir = PathBuf::from(&args[i + 1]);
                        i += 1;
                    }
                    "--token" if i + 1 < args.len() => {
                        token = Some(args[i + 1].clone());
                        i += 1;
                    }
                    _ => {}
                }
                i += 1;
            }
            let cfg = registry::RegistryServerConfig {
                host,
                port,
                data_dir,
                auth_token: token,
            };
            if let Err(e) = registry::run_registry_server(cfg) {
                eprintln!("启动包注册中心失败: {}", e);
                process::exit(1);
            }
            return;
        }
        "publish" => {
            if selfhost {
                let native_args: Vec<String> = args[1..].to_vec();
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生包发布失败，回退至 Rust 路径: {}", e);
                        }
                    }
                }
            }
            let mut reg_url = registry::default_registry_url();
            let mut token = env::var("LING_REGISTRY_TOKEN").ok().filter(|s| !s.is_empty());
            let mut pkg_dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let mut desc: Option<String> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--registry" | "-r" if i + 1 < args.len() => {
                        reg_url = args[i + 1].clone();
                        i += 1;
                    }
                    "--token" if i + 1 < args.len() => {
                        token = Some(args[i + 1].clone());
                        i += 1;
                    }
                    "--dir" if i + 1 < args.len() => {
                        pkg_dir = PathBuf::from(&args[i + 1]);
                        i += 1;
                    }
                    "--desc" | "--description" if i + 1 < args.len() => {
                        desc = Some(args[i + 1].clone());
                        i += 1;
                    }
                    _ => {}
                }
                i += 1;
            }
            if let Err(e) = registry::cmd_publish(&pkg_dir, &reg_url, token.as_deref(), desc.as_deref()) {
                eprintln!("{}", e);
                process::exit(1);
            }
            return;
        }
        "lint" => {
            let native_args: Vec<String> = args[1..].to_vec();
            if let Some(res) = try_run_native_selfhost(&native_args) {
                match res {
                    Ok((code, out)) => {
                        print_normalized_stdout(&out);
                        if code != 0 {
                            process::exit(code);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("0%-Rust 静态审查失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            eprintln!("错误：未找到 0%-Rust 驱动 dist/ling_full_native.exe，请先执行自举构建。");
            process::exit(1);
        }
        "watch" => {
            let native_args: Vec<String> = args[1..].to_vec();
            if let Some(res) = try_run_native_selfhost_stdio(&native_args) {
                match res {
                    Ok(code) => {
                        if code != 0 {
                            process::exit(code);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("0%-Rust 热监听启动失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            eprintln!("错误：未找到 0%-Rust 驱动 dist/ling_full_native.exe，请先执行自举构建。");
            process::exit(1);
        }
        "search" => {
            if selfhost {
                let native_args: Vec<String> = args[1..].to_vec();
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生包搜索失败，回退至 Rust 路径: {}", e);
                        }
                    }
                }
            }
            let mut reg_url = registry::default_registry_url();
            let mut kw = String::new();
            let mut i = 2;
            while i < args.len() {
                if (args[i] == "--registry" || args[i] == "-r") && i + 1 < args.len() {
                    reg_url = args[i + 1].clone();
                    i += 1;
                } else if !args[i].starts_with('-') && kw.is_empty() {
                    kw = args[i].clone();
                }
                i += 1;
            }
            if let Err(e) = registry::cmd_search(&reg_url, &kw) {
                eprintln!("{}", e);
                process::exit(1);
            }
            return;
        }
        "add" => {
            let Some(pkg_name) = args.get(2) else {
                eprintln!("用法: ling add <包名> <本地路径|Git地址|URL|registry:版本> [--rev <分支/标签>] [--registry <地址>]");
                process::exit(1);
            };
            let Some(src_arg) = args.get(3) else {
                eprintln!("用法: ling add <包名> <本地路径|Git地址|URL|registry:版本> [--rev <分支/标签>] [--registry <地址>]");
                process::exit(1);
            };
            let mut rev: Option<&str> = None;
            let mut reg_override: Option<&str> = None;
            let mut i = 4;
            while i < args.len() {
                if (args[i] == "--rev" || args[i] == "--branch" || args[i] == "--tag")
                    && i + 1 < args.len()
                {
                    rev = Some(args[i + 1].as_str());
                    i += 1;
                } else if (args[i] == "--registry" || args[i] == "-r") && i + 1 < args.len() {
                    reg_override = Some(args[i + 1].as_str());
                    i += 1;
                }
                i += 1;
            }
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if selfhost {
                let cwd_str = cwd.to_string_lossy().to_string();
                let mut native_args = vec![
                    "add".to_string(),
                    pkg_name.clone(),
                    src_arg.clone(),
                    "--cwd".to_string(),
                    cwd_str.clone(),
                ];
                if let Some(r) = rev {
                    native_args.push("--rev".to_string());
                    native_args.push(r.to_string());
                }
                if let Some(reg) = reg_override {
                    native_args.push("--registry".to_string());
                    native_args.push(reg.to_string());
                }
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生添加依赖失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn(
                    "bootstrap/灵语包管理器.ling",
                    "添加依赖带注册中心CLI",
                    &[
                        cwd_str,
                        pkg_name.clone(),
                        src_arg.clone(),
                        rev.unwrap_or("").to_string(),
                        reg_override.unwrap_or("").to_string(),
                    ],
                ) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【包管理失败】") {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举添加依赖失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            if let Err(e) = pkg::cmd_add_with_registry(&cwd, pkg_name, src_arg, rev, reg_override) {
                eprintln!("添加依赖失败: {}", e);
                process::exit(1);
            }
            return;
        }
        "install" => {
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if selfhost {
                let cwd_str = cwd.to_string_lossy().to_string();
                if let Some(res) = try_run_native_selfhost(&[
                    "install".to_string(),
                    "--cwd".to_string(),
                    cwd_str.clone(),
                ]) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生安装依赖失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn("bootstrap/灵语包管理器.ling", "安装依赖CLI", &[cwd_str]) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【包管理失败】") {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举安装依赖失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            if let Err(e) = pkg::cmd_install(&cwd) {
                eprintln!("安装依赖失败: {}", e);
                process::exit(1);
            }
            return;
        }
        "remove" => {
            let Some(pkg_name) = args.get(2) else {
                eprintln!("用法: ling remove <包名>");
                process::exit(1);
            };
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if selfhost {
                let cwd_str = cwd.to_string_lossy().to_string();
                if let Some(res) = try_run_native_selfhost(&[
                    "remove".to_string(),
                    pkg_name.clone(),
                    "--cwd".to_string(),
                    cwd_str.clone(),
                ]) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生移除依赖失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn("bootstrap/灵语包管理器.ling", "移除依赖CLI", &[cwd_str, pkg_name.clone()]) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【包管理失败】") {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举移除依赖失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            if let Err(e) = pkg::cmd_remove(&cwd, pkg_name) {
                eprintln!("移除依赖失败: {}", e);
                process::exit(1);
            }
            return;
        }
        "pkg" => {
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let sub = args.get(2).map(|s| s.as_str()).unwrap_or("list");
            if selfhost {
                let cwd_str = cwd.to_string_lossy().to_string();
                if let Some(res) = try_run_native_selfhost(&[
                    "pkg".to_string(),
                    sub.to_string(),
                    "--cwd".to_string(),
                    cwd_str.clone(),
                ]) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生包管理失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                let fn_name = match sub {
                    "list" | "ls" | "列表" => "列出依赖CLI",
                    "install" | "安装" => "安装依赖CLI",
                    other => {
                        eprintln!("未知子命令 '{}'，支持: list / install", other);
                        process::exit(1);
                    }
                };
                match run_selfhost_ling_fn("bootstrap/灵语包管理器.ling", fn_name, &[cwd_str]) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【包管理失败】") {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举包管理失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let res = match sub {
                "list" | "ls" | "列表" => pkg::cmd_list(&cwd),
                "install" | "安装" => pkg::cmd_install(&cwd),
                other => Err(format!("未知子命令 '{}'，支持: list / install", other)),
            };
            if let Err(e) = res {
                eprintln!("包管理操作失败: {}", e);
                process::exit(1);
            }
            return;
        }
        _ => {}
    }

    // 支持 ling.toml 自动识别入口文件（如在项目目录直接运行 `ling run` / `ling serve` / `ling check`）
    let manifest_opt = manifest::LingManifest::load_from_cwd();
    let (file_path_owned, rest_owned): (String, Vec<String>) = if args.len() >= 3
        && !args[2].starts_with('-')
    {
        (args[2].clone(), args[3..].to_vec())
    } else if let Some(ref m) = manifest_opt {
        (m.entry.clone(), args[2..].to_vec())
    } else {
        print_usage();
        process::exit(1);
    };

    let file_path = file_path_owned.as_str();
    let rest = rest_owned.as_slice();

    match cmd {
        "check" => {
            if selfhost {
                let sub = if Path::new(file_path).is_dir() { "check-dir" } else { "check" };
                if let Some(res) = try_run_native_selfhost(&[sub.to_string(), file_path.to_string()]) {
                    match res {
                        Ok((code, out)) => {
                            let trimmed = out.replace("\r\n", "\n");
                            print!("{}", trimmed);
                            if !trimmed.ends_with('\n') {
                                println!();
                            }
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生类型检查调用失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                let entry = if Path::new(file_path).is_dir() { "批量检查目录" } else { "检查文件" };
                match run_selfhost_ling_fn("bootstrap/灵语类型检查器.ling", entry, &[file_path.to_string()]) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【自举类型检查失败】")
                            || out.trim_start().starts_with("【目录存在语义错误】")
                        {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举类型检查失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let mir = compile_frontend_file(file_path);
            println!(
                "检查通过！({} 个模型, {} 个结构, {} 个任务, {} 个工具, {} 个流程, {} 个测试)",
                mir.models.len(),
                mir.structs.len(),
                mir.tasks.len(),
                mir.tools.len(),
                mir.functions
                    .iter()
                    .filter(|f| !f.name.starts_with("__test_") && !f.name.starts_with("__par_body_") && !f.name.starts_with("__closure_") && !f.name.starts_with("__方法_"))
                    .count(),
                mir.tests.len()
            );
        }
        "dump-ast" => {
            if selfhost {
                if let Some(res) = try_run_native_selfhost(&["dump-ast".to_string(), file_path.to_string()]) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生 AST 导出失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn("bootstrap/灵语服务与CLI.ling", "导出AST文本CLI", &[file_path.to_string()]) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【自举AST导出失败】") {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举 AST 导出失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let (ast, _) = parse_file_with_imports(Path::new(file_path)).unwrap_or_else(|diags| {
                let src = fs::read_to_string(file_path).unwrap_or_default();
                for d in diags {
                    eprint!("{}", d.render(file_path, &src));
                }
                process::exit(1);
            });
            println!("{}", serde_json::to_string_pretty(&ast).unwrap());
        }
        "dump-ir" => {
            if selfhost {
                if let Some(res) = try_run_native_selfhost(&["dump-ir".to_string(), file_path.to_string()]) {
                    match res {
                        Ok((code, out)) => {
                            print!("{}", out.replace("\r\n", "\n"));
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生 MIR 导出失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn("bootstrap/灵语中间表示.ling", "生成文件MIR文本", &[file_path.to_string()]) {
                    Ok(out) => {
                        println!("{}", out);
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举 MIR 降级失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let mir = compile_frontend_file(file_path);
            println!("{}", mir);
        }
        "dump-clif" => {
            let mir = compile_frontend_file(file_path);
            let compiled = CompiledProgram::compile(&mir).unwrap_or_else(|e| {
                eprintln!("Cranelift 编译失败: {}", e);
                process::exit(1);
            });
            println!("{}", compiled.clif_ir);
        }
        "fmt" => {
            let source = fs::read_to_string(file_path).unwrap_or_else(|e| {
                eprintln!("无法读取文件 '{}': {}", file_path, e);
                process::exit(1);
            });
            let mut style = fmt::FmtStyle::Zh;
            let mut write_in_place = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--style" | "-s" if i + 1 < rest.len() => {
                        style = match rest[i + 1].to_lowercase().as_str() {
                            "keep" | "保持" => fmt::FmtStyle::Keep,
                            _ => fmt::FmtStyle::Zh,
                        };
                        i += 1;
                    }
                    "-w" | "--write" => write_in_place = true,
                    _ => {}
                }
                i += 1;
            }
            if selfhost {
                let mut native_args = vec!["fmt".to_string(), file_path.to_string()];
                if write_in_place {
                    native_args.push("-w".to_string());
                }
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            if code != 0 {
                                eprint!("{}", out.replace("\r\n", "\n"));
                                process::exit(code);
                            }
                            if write_in_place {
                                println!("已格式化: {}", file_path);
                            } else {
                                print!("{}", out.replace("\r\n", "\n"));
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生格式化失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
            }
            let formatted = if selfhost {
                run_selfhost_ling_fn("bootstrap/灵语格式化器.ling", "格式化源码", &[source.clone()])
                    .unwrap_or_else(|e| {
                        eprintln!("纯 .ling 自举格式化失败: {}", e);
                        process::exit(1);
                    })
            } else {
                fmt::format_source(&source, style)
            };
            if write_in_place {
                fs::write(file_path, &formatted).unwrap_or_else(|e| {
                    eprintln!("写回文件 '{}' 失败: {}", file_path, e);
                    process::exit(1);
                });
                println!("已格式化: {}", file_path);
            } else {
                print!("{}", formatted);
            }
        }
        "serve" => {
            if selfhost {
                let mut host = manifest_opt
                    .as_ref()
                    .map(|m| m.serve_host.clone())
                    .unwrap_or_else(|| "127.0.0.1".to_string());
                let mut port: u16 = manifest_opt.as_ref().map(|m| m.serve_port).unwrap_or(8080);
                let mut entry = manifest_opt
                    .as_ref()
                    .and_then(|m| m.default_flow.clone())
                    .unwrap_or_default();
                let mut api_key = String::new();
                let mut watch = manifest_opt.as_ref().map(|m| m.serve_watch).unwrap_or(false);
                let mut sessions_dir = manifest_opt
                    .as_ref()
                    .and_then(|m| m.serve_sessions_dir.clone())
                    .unwrap_or_default();
                let mut i = 0;
                while i < rest.len() {
                    match rest[i].as_str() {
                        "--host" if i + 1 < rest.len() => {
                            host = rest[i + 1].clone();
                            i += 1;
                        }
                        "--port" | "-p" if i + 1 < rest.len() => {
                            port = rest[i + 1].parse::<u16>().unwrap_or(8080);
                            i += 1;
                        }
                        "--entry" | "-e" if i + 1 < rest.len() => {
                            entry = rest[i + 1].clone();
                            i += 1;
                        }
                        "--api-key" | "-k" if i + 1 < rest.len() => {
                            api_key = rest[i + 1].clone();
                            i += 1;
                        }
                        "--watch" | "-w" => watch = true,
                        "--sessions-dir" if i + 1 < rest.len() => {
                            sessions_dir = rest[i + 1].clone();
                            i += 1;
                        }
                        _ => {}
                    }
                    i += 1;
                }
                let src = fs::read_to_string(file_path).unwrap_or_else(|e| {
                    eprintln!("无法读取文件 '{}': {}", file_path, e);
                    process::exit(1);
                });
                let watch_path = if watch { file_path.to_string() } else { String::new() };
                let mut native_args = vec![
                    "serve".to_string(),
                    file_path.to_string(),
                    "--host".to_string(),
                    host.clone(),
                    "-p".to_string(),
                    port.to_string(),
                ];
                if !entry.is_empty() {
                    native_args.push("--entry".to_string());
                    native_args.push(entry.clone());
                }
                if !api_key.is_empty() {
                    native_args.push("--api-key".to_string());
                    native_args.push(api_key.clone());
                }
                if watch {
                    native_args.push("--watch".to_string());
                }
                if !sessions_dir.is_empty() {
                    native_args.push("--sessions-dir".to_string());
                    native_args.push(sessions_dir.clone());
                }
                if let Some(res) = try_run_native_selfhost_stdio(&native_args) {
                    match res {
                        Ok(code) => {
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生 HTTP 服务启动失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn(
                    "bootstrap/灵语服务与CLI.ling",
                    "启动纯灵语HTTP服务CLI",
                    &[src, entry, api_key, port.to_string(), host, watch_path, sessions_dir],
                ) {
                    Ok(out) => {
                        println!("{}", out);
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举 HTTP 服务启动失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let mut host = manifest_opt
                .as_ref()
                .map(|m| m.serve_host.clone())
                .unwrap_or_else(|| "127.0.0.1".to_string());
            let mut port: u16 = manifest_opt.as_ref().map(|m| m.serve_port).unwrap_or(8080);
            let mut entry: Option<String> = manifest_opt
                .as_ref()
                .and_then(|m| m.default_flow.clone());
            let mut api_key: Option<String> = None;
            let mut cors_origin = "*".to_string();
            let mut mock = false;
            let mut trace = false;
            let mut cache = manifest_opt.as_ref().map(|m| m.serve_cache).unwrap_or(false);
            let mut watch = manifest_opt.as_ref().map(|m| m.serve_watch).unwrap_or(false);
            let mut sessions_dir: Option<PathBuf> = manifest_opt
                .as_ref()
                .and_then(|m| m.serve_sessions_dir.as_ref())
                .map(PathBuf::from);
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--host" if i + 1 < rest.len() => {
                        host = rest[i + 1].clone();
                        i += 1;
                    }
                    "--port" | "-p" if i + 1 < rest.len() => {
                        port = rest[i + 1].parse::<u16>().unwrap_or_else(|_| {
                            eprintln!("错误：无效端口号 '{}'", rest[i + 1]);
                            process::exit(1);
                        });
                        i += 1;
                    }
                    "--entry" | "-e" if i + 1 < rest.len() => {
                        entry = Some(rest[i + 1].clone());
                        i += 1;
                    }
                    "--api-key" | "-k" if i + 1 < rest.len() => {
                        api_key = Some(rest[i + 1].clone());
                        i += 1;
                    }
                    "--cors" if i + 1 < rest.len() => {
                        cors_origin = rest[i + 1].clone();
                        i += 1;
                    }
                    "--sessions-dir" if i + 1 < rest.len() => {
                        sessions_dir = Some(PathBuf::from(&rest[i + 1]));
                        i += 1;
                    }
                    "--mock" => mock = true,
                    "--trace" => trace = true,
                    "--cache" => cache = true,
                    "--watch" | "-w" => watch = true,
                    _ => {}
                }
                i += 1;
            }
            let opts = serve::ServeOptions {
                file_path: PathBuf::from(file_path),
                host,
                port,
                entry,
                api_key,
                cors_origin,
                mock,
                trace,
                cache,
                watch,
                sessions_dir,
            };
            if let Err(e) = serve::run_serve(opts) {
                eprintln!("启动灵语 API 服务失败:\n{}", e);
                process::exit(1);
            }
        }
        "doc" => {
            let mut out_file: Option<PathBuf> = None;
            let mut html = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "-o" | "--output" if i + 1 < rest.len() => {
                        out_file = Some(PathBuf::from(&rest[i + 1]));
                        i += 1;
                    }
                    "--html" => html = true,
                    _ => {}
                }
                i += 1;
            }
            if let Some(ref p) = out_file {
                if p.extension().and_then(|e| e.to_str()) == Some("html") {
                    html = true;
                }
            }
            if selfhost {
                let mut native_args = vec!["doc".to_string(), file_path.to_string()];
                if html {
                    native_args.push("--html".to_string());
                }
                if let Some(ref out) = out_file {
                    native_args.push("-o".to_string());
                    native_args.push(out.to_string_lossy().to_string());
                }
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            if code != 0 {
                                eprint!("{}", out.replace("\r\n", "\n"));
                                process::exit(code);
                            }
                            print_normalized_stdout(&out);
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生文档生成失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
            }
            let doc_res = if selfhost {
                let src = fs::read_to_string(file_path).map_err(|e| format!("无法读取文件: {}", e));
                src.and_then(|s| {
                    let mod_name = Path::new(file_path)
                        .file_stem()
                        .and_then(|n| n.to_str())
                        .unwrap_or("模块")
                        .to_string();
                    let entry_fn = if html { "生成HTML文档" } else { "生成Markdown文档" };
                    run_selfhost_ling_fn("bootstrap/灵语文档生成器.ling", entry_fn, &[mod_name, s])
                })
            } else {
                doc_gen::generate_docs(Path::new(file_path), html)
            };
            match doc_res {
                Ok(content) => {
                    if let Some(out) = out_file {
                        if let Some(parent) = out.parent() {
                            if !parent.as_os_str().is_empty() {
                                let _ = fs::create_dir_all(parent);
                            }
                        }
                        fs::write(&out, &content).unwrap_or_else(|e| {
                            eprintln!("写入文档 '{}' 失败: {}", out.display(), e);
                            process::exit(1);
                        });
                        println!(
                            "已生成中文 API 文档 -> {} ({} 字节)",
                            out.display(),
                            content.len()
                        );
                    } else {
                        println!("{}", content);
                    }
                }
                Err(e) => {
                    eprintln!("生成文档失败:\n{}", e);
                    process::exit(1);
                }
            }
        }
        "bench" => {
            let mut entry: Option<String> = None;
            let mut iters: usize = 500;
            let mut warmup: usize = 20;
            let mut mock = false;
            let mut bench_args: Vec<String> = Vec::new();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--entry" | "-e" if i + 1 < rest.len() => {
                        entry = Some(rest[i + 1].clone());
                        i += 1;
                    }
                    "--iters" | "-n" if i + 1 < rest.len() => {
                        iters = rest[i + 1].parse().unwrap_or(500);
                        i += 1;
                    }
                    "--warmup" | "-w" if i + 1 < rest.len() => {
                        warmup = rest[i + 1].parse().unwrap_or(20);
                        i += 1;
                    }
                    "--arg" if i + 1 < rest.len() => {
                        bench_args.push(rest[i + 1].clone());
                        i += 1;
                    }
                    "--mock" => mock = true,
                    other if !other.starts_with('-') => bench_args.push(other.to_string()),
                    _ => {}
                }
                i += 1;
            }
            if selfhost {
                let mut native_args = vec![
                    "bench".to_string(),
                    file_path.to_string(),
                    "-n".to_string(),
                    iters.to_string(),
                    "-w".to_string(),
                    warmup.to_string(),
                ];
                if let Some(ref e) = entry {
                    native_args.push("--entry".to_string());
                    native_args.push(e.clone());
                }
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生压测失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn(
                    "bootstrap/灵语评测与压测.ling",
                    "运行微基准CLI",
                    &[
                        file_path.to_string(),
                        entry.unwrap_or_default(),
                        iters.to_string(),
                        warmup.to_string(),
                    ],
                ) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【自举压测失败】") {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举压测失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let mir = compile_frontend_file(file_path);
            let opts = bench::BenchOptions {
                entry,
                iters,
                warmup,
                args: bench_args,
                mock,
            };
            if let Err(e) = bench::run_bench(mir, opts) {
                eprintln!("基准测试失败: {}", e);
                process::exit(1);
            }
        }
        "eval" => {
            let mut dataset = String::new();
            let mut entry: Option<String> = None;
            let mut mock = false;
            let mut cache = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--dataset" | "-d" if i + 1 < rest.len() => {
                        dataset = rest[i + 1].clone();
                        i += 1;
                    }
                    "--entry" | "-e" if i + 1 < rest.len() => {
                        entry = Some(rest[i + 1].clone());
                        i += 1;
                    }
                    "--mock" => mock = true,
                    "--cache" => cache = true,
                    _ => {}
                }
                i += 1;
            }
            if dataset.is_empty() {
                eprintln!("错误：请通过 `--dataset <评测集.jsonl>` 指定数据集路径");
                process::exit(1);
            }
            if selfhost {
                let mut native_args = vec![
                    "eval".to_string(),
                    file_path.to_string(),
                    "--dataset".to_string(),
                    dataset.clone(),
                ];
                if let Some(ref e) = entry {
                    native_args.push("--entry".to_string());
                    native_args.push(e.clone());
                }
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生评测失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                let src = fs::read_to_string(file_path).unwrap_or_else(|e| {
                    eprintln!("无法读取文件 '{}': {}", file_path, e);
                    process::exit(1);
                });
                let ds = fs::read_to_string(&dataset).unwrap_or_else(|e| {
                    eprintln!("无法读取评测集 '{}': {}", dataset, e);
                    process::exit(1);
                });
                let entry_name = entry.unwrap_or_else(|| detect_first_flow_name(&src));
                match run_selfhost_ling_fn(
                    "bootstrap/灵语评测与压测.ling",
                    "运行数据集评测摘要",
                    &[src, entry_name, ds],
                ) {
                    Ok(out) => {
                        println!("{}", out);
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举评测失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let mir = compile_frontend_file(file_path);
            let entry_name = entry.unwrap_or_else(|| {
                mir.functions
                    .iter()
                    .find(|f| !f.name.starts_with("__test_") && !f.name.starts_with("__par_body_") && !f.name.starts_with("__closure_") && !f.name.starts_with("__方法_"))
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| {
                        eprintln!("错误：文件中没有可评测的 `流程` 入口");
                        process::exit(1);
                    })
            });
            if let Err(e) = eval::run_eval(mir, &entry_name, &dataset, mock, cache) {
                eprintln!("评测未全部通过: {}", e);
                process::exit(1);
            }
        }
        "gen" => {
            let mut target = "python".to_string();
            let mut out_file: Option<PathBuf> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--target" | "-t" if i + 1 < rest.len() => {
                        target = rest[i + 1].to_lowercase();
                        i += 1;
                    }
                    "-o" | "--output" if i + 1 < rest.len() => {
                        out_file = Some(PathBuf::from(&rest[i + 1]));
                        i += 1;
                    }
                    _ => {}
                }
                i += 1;
            }
            if selfhost {
                let mut native_args = vec![
                    "gen".to_string(),
                    file_path.to_string(),
                    "--target".to_string(),
                    target.clone(),
                ];
                if let Some(ref path) = out_file {
                    native_args.push("-o".to_string());
                    native_args.push(path.to_string_lossy().to_string());
                }
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            if code != 0 {
                                eprint!("{}", out.replace("\r\n", "\n"));
                                process::exit(code);
                            }
                            print_normalized_stdout(&out);
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生 SDK 生成失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
            }
            let code = if selfhost {
                let src = fs::read_to_string(file_path).unwrap_or_else(|e| {
                    eprintln!("无法读取文件 '{}': {}", file_path, e);
                    process::exit(1);
                });
                let entry_fn = match target.as_str() {
                    "python" | "py" => "生成PythonSDK",
                    "ts" | "typescript" => "生成TypeScriptSDK",
                    other => {
                        eprintln!("不支持的生成目标 '{}'（支持 python / ts）", other);
                        process::exit(1);
                    }
                };
                run_selfhost_ling_fn("bootstrap/灵语SDK生成器.ling", entry_fn, &[src])
                    .unwrap_or_else(|e| {
                        eprintln!("纯 .ling 自举 SDK 生成失败: {}", e);
                        process::exit(1);
                    })
            } else {
                let mir = compile_frontend_file(file_path);
                match target.as_str() {
                    "python" | "py" => sdk_gen::generate_python(&mir),
                    "ts" | "typescript" => sdk_gen::generate_typescript(&mir),
                    other => {
                        eprintln!("不支持的生成目标 '{}'（支持 python / ts）", other);
                        process::exit(1);
                    }
                }
            };
            if let Some(path) = out_file {
                if let Some(p) = path.parent() {
                    if !p.as_os_str().is_empty() {
                        let _ = fs::create_dir_all(p);
                    }
                }
                fs::write(&path, &code).unwrap_or_else(|e| {
                    eprintln!("写入生成文件 '{}' 失败: {}", path.display(), e);
                    process::exit(1);
                });
                println!("已生成 {} SDK -> {} ({} 字节)", target, path.display(), code.len());
            } else {
                println!("{}", code);
            }
        }
        "run" => {
            let opts = parse_run_opts(rest);
            if selfhost || opts.fast || opts.vm {
                let mut native_args = vec!["run".to_string(), file_path.to_string()];
                if opts.fast {
                    native_args.push("--fast".to_string());
                }
                if opts.vm {
                    native_args.push("--vm".to_string());
                }
                if opts.no_cache {
                    native_args.push("--no-cache".to_string());
                }
                if opts.verbose {
                    native_args.push("--verbose".to_string());
                }
                if opts.mock {
                    native_args.push("--mock".to_string());
                }
                if opts.trace {
                    native_args.push("--trace".to_string());
                }
                if opts.stream {
                    native_args.push("--stream".to_string());
                }
                if opts.cache {
                    native_args.push("--cache".to_string());
                }
                if let Some(ref e) = opts.entry {
                    native_args.push("--entry".to_string());
                    native_args.push(e.clone());
                }
                for a in &opts.args {
                    native_args.push("--arg".to_string());
                    native_args.push(a.clone());
                }
                if opts.fast {
                    if let Some(res) = try_run_native_selfhost_stdio(&native_args) {
                        match res {
                            Ok(code) => {
                                if code != 0 {
                                    process::exit(code);
                                }
                                return;
                            }
                            Err(e) => {
                                eprintln!("0%-Rust 缓存直跑失败，回退至解释执行: {}", e);
                            }
                        }
                    }
                } else if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生运行失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                let args_json = serde_json::to_string(&opts.args).unwrap_or_else(|_| "[]".to_string());
                match run_selfhost_ling_fn(
                    "bootstrap/灵语服务与CLI.ling",
                    "运行文件CLI",
                    &[file_path.to_string(), opts.entry.unwrap_or_default(), args_json],
                ) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【自举运行失败】") {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举运行失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let mir = compile_frontend_file(file_path);
            let entry = opts.entry.unwrap_or_else(|| {
                mir.functions
                    .iter()
                    .find(|f| !f.name.starts_with("__test_") && !f.name.starts_with("__par_body_") && !f.name.starts_with("__closure_") && !f.name.starts_with("__方法_"))
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| {
                        eprintln!("错误：文件中没有可执行的 `流程` 入口");
                        process::exit(1);
                    })
            });

            let compiled = CompiledProgram::compile(&mir).unwrap_or_else(|e| {
                eprintln!("Cranelift JIT 编译失败: {}", e);
                process::exit(1);
            });

            init_runtime(
                mir,
                RuntimeConfig {
                    mock_mode: opts.mock,
                    trace: opts.trace,
                    stream: opts.stream,
                    use_cache: opts.cache,
                },
            );

            let arg_handles: Vec<i64> = opts
                .args
                .into_iter()
                .map(|a| {
                    if let Ok(i) = a.parse::<i64>() {
                        alloc_value(LingVal::Int(i))
                    } else if let Ok(f) = a.parse::<f64>() {
                        alloc_value(LingVal::Float(f))
                    } else {
                        alloc_value(LingVal::str(a))
                    }
                })
                .collect();

            match compiled.call_native(&entry, &arg_handles) {
                Ok(ret_handle) => {
                    let val = read_value(ret_handle);
                    println!("\n=> 返回值: {}", val.to_display_string());
                }
                Err(e) => {
                    eprintln!("原生执行失败: {}", e);
                    process::exit(1);
                }
            }
        }
        "build" => {
            let started = Instant::now();
            let opts = parse_build_opts(file_path, rest);
            let is_wasm = opts.backend.eq_ignore_ascii_case("wasm");
            let is_elf = opts.backend.eq_ignore_ascii_case("elf") || opts.backend.eq_ignore_ascii_case("elf64");
            let is_arm64 = opts.backend.eq_ignore_ascii_case("arm64")
                || opts.backend.eq_ignore_ascii_case("macho-arm64")
                || opts.backend.eq_ignore_ascii_case("elf-arm64");
            let explicit_cranelift = opts.backend.eq_ignore_ascii_case("cranelift");
            let use_stage7 = !is_wasm
                && !is_elf
                && !is_arm64
                && ((!explicit_cranelift && selfhost)
                    || opts.backend.eq_ignore_ascii_case("stage7")
                    || opts.backend.eq_ignore_ascii_case("stage7-mir")
                    || opts.backend.eq_ignore_ascii_case("stage7-ast"));
            let cache_backend = if is_wasm {
                "wasm"
            } else if is_elf {
                "elf64"
            } else if is_arm64 {
                if opts.backend.eq_ignore_ascii_case("elf-arm64") {
                    "elf-arm64"
                } else {
                    "macho-arm64"
                }
            } else if use_stage7 {
                if opts.backend.eq_ignore_ascii_case("stage7-ast") {
                    "stage7-ast"
                } else {
                    "stage7-mir"
                }
            } else if opts.emit_obj_only {
                "cranelift-obj"
            } else {
                "cranelift-exe"
            };
            let cache_target_path = if !is_wasm && !is_elf && !is_arm64 && !use_stage7 && opts.emit_obj_only {
                opts.output.with_extension("obj")
            } else {
                opts.output.clone()
            };
            let cache_entry_key = opts.entry.clone().unwrap_or_default();
            let cache_extra = format!("gui={:?}", opts.gui);
            let native_selfhost_available = selfhost && resolve_native_selfhost_driver().is_some();
            let build_cache_lookup = if !opts.no_cache && !native_selfhost_available {
                cache::prepare_build_cache(Path::new(file_path), cache_backend, &cache_entry_key, &cache_extra).ok()
            } else {
                None
            };
            if let Some(ref lookup) = build_cache_lookup {
                if let Some(meta) = cache::try_restore_cached_artifact(lookup, &cache_target_path) {
                    println!(
                        "【增量缓存命中】{} -> {} [后端={}, 指纹={}, 依赖 {} 个文件, {} 字节, 耗时 {}ms]",
                        file_path,
                        cache_target_path.display(),
                        cache_backend,
                        &meta.fingerprint[..12.min(meta.fingerprint.len())],
                        meta.dep_count,
                        meta.size_bytes,
                        started.elapsed().as_millis()
                    );
                    return;
                }
            }
            if is_wasm || is_elf || is_arm64 {
                if let Some(parent) = opts.output.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = fs::create_dir_all(parent);
                    }
                }
                let out_str = opts.output.to_string_lossy().to_string();
                let mut native_args = vec![
                    "build".to_string(),
                    file_path.to_string(),
                    "--backend".to_string(),
                    opts.backend.clone(),
                    "-o".to_string(),
                    out_str.clone(),
                ];
                if let Some(ref e) = opts.entry {
                    native_args.push("--entry".to_string());
                    native_args.push(e.clone());
                }
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            let msg = out.replace("\r\n", "\n");
                            let trimmed = msg.trim_end();
                            println!("{} (耗时 {}ms, 0%-Rust原生快路径)", trimmed, started.elapsed().as_millis());
                            if code != 0 || trimmed.contains("失败") {
                                process::exit(if code != 0 { code } else { 1 });
                            }
                            if let Some(ref lookup) = build_cache_lookup {
                                let _ = cache::store_cached_artifact(lookup, Path::new(file_path), cache_backend, &cache_entry_key, &opts.output);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生多后端构建失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                let src = fs::read_to_string(file_path).unwrap_or_else(|e| {
                    eprintln!("无法读取文件 '{}': {}", file_path, e);
                    process::exit(1);
                });
                let (script, fn_name, call_args) = if is_wasm {
                    ("bootstrap/灵语WASM后端.ling", "写出WASM文件CLI", vec![src, out_str])
                } else if is_elf {
                    ("bootstrap/灵语ELF后端.ling", "写出ELF64文件CLI", vec![src, out_str, opts.entry.clone().unwrap_or_default()])
                } else {
                    let fmt = if opts.backend.eq_ignore_ascii_case("elf-arm64") {
                        "elf-arm64".to_string()
                    } else {
                        "macho-arm64".to_string()
                    };
                    ("bootstrap/灵语ARM64后端.ling", "写出ARM64文件CLI", vec![src, out_str, fmt])
                };
                let res = run_selfhost_ling_fn(script, fn_name, &call_args).unwrap_or_else(|e| {
                    eprintln!("{} 纯 .ling 后端编译失败: {}", opts.backend, e);
                    process::exit(1);
                });
                println!("{} (耗时 {}ms)", res, started.elapsed().as_millis());
                if res.contains("失败") {
                    process::exit(1);
                }
                if let Some(ref lookup) = build_cache_lookup {
                    let _ = cache::store_cached_artifact(lookup, Path::new(file_path), cache_backend, &cache_entry_key, &opts.output);
                }
                return;
            }
            if use_stage7 {
                if let Some(parent) = opts.output.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = fs::create_dir_all(parent);
                    }
                }
                let src = fs::read_to_string(file_path).unwrap_or_else(|e| {
                    eprintln!("无法读取文件 '{}': {}", file_path, e);
                    process::exit(1);
                });
                let out_str = opts.output.to_string_lossy().to_string();
                let entry_arg = opts.entry.clone().unwrap_or_default();
                let is_ast_backend = opts.backend.eq_ignore_ascii_case("stage7-ast");
                {
                    let mut native_args = vec![
                        "build".to_string(),
                        file_path.to_string(),
                        "-o".to_string(),
                        out_str.clone(),
                    ];
                    if is_ast_backend {
                        native_args.push("--backend".to_string());
                        native_args.push("stage7-ast".to_string());
                    }
                    if !entry_arg.is_empty() {
                        native_args.push("--entry".to_string());
                        native_args.push(entry_arg.clone());
                    }
                    if let Some(is_gui) = opts.gui {
                        native_args.push(if is_gui { "--gui".to_string() } else { "--console".to_string() });
                    }
                    if opts.no_cache {
                        native_args.push("--no-cache".to_string());
                    }
                    if let Some(res) = try_run_native_selfhost(&native_args) {
                        match res {
                            Ok((code, out)) => {
                                let msg = out.replace("\r\n", "\n");
                                let trimmed = msg.trim_end();
                                println!("{} (耗时 {}ms, 0%-Rust原生快路径)", trimmed, started.elapsed().as_millis());
                                if code != 0 || trimmed.contains("失败") {
                                    process::exit(if code != 0 { code } else { 1 });
                                }
                                if let Some(ref lookup) = build_cache_lookup {
                                    let _ = cache::store_cached_artifact(lookup, Path::new(file_path), cache_backend, &cache_entry_key, &opts.output);
                                }
                                return;
                            }
                            Err(e) => {
                                eprintln!("0%-Rust 原生构建调用失败，回退至自举解释路径: {}", e);
                            }
                        }
                    }
                }
                let base_dir = Path::new(file_path)
                    .parent()
                    .and_then(|p| if p.as_os_str().is_empty() { None } else { p.to_str() })
                    .unwrap_or(".")
                    .to_string();
                let (fn_name, call_args): (&str, Vec<String>) = if is_ast_backend {
                    ("生成Stage7可执行文件", vec![src, out_str.clone(), entry_arg])
                } else {
                    ("生成Stage7MIR可执行文件CLI", vec![src, out_str.clone(), entry_arg, base_dir])
                };
                let res = run_selfhost_ling_fn(
                    "bootstrap/灵语Stage7全自举编译器.ling",
                    fn_name,
                    &call_args,
                )
                .unwrap_or_else(|e| {
                    eprintln!("Stage-7 纯 .ling 原生编译失败: {}", e);
                    process::exit(1);
                });
                println!("{} (耗时 {}ms)", res, started.elapsed().as_millis());
                if res.contains("失败") {
                    process::exit(1);
                }
                if let Some(ref lookup) = build_cache_lookup {
                    let _ = cache::store_cached_artifact(lookup, Path::new(file_path), cache_backend, &cache_entry_key, &opts.output);
                }
                return;
            }
            let mir = compile_frontend_file(file_path);
            let entry = opts.entry.unwrap_or_else(|| {
                mir.functions
                    .iter()
                    .find(|f| !f.name.starts_with("__test_") && !f.name.starts_with("__par_body_") && !f.name.starts_with("__closure_") && !f.name.starts_with("__方法_"))
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| {
                        eprintln!("错误：文件中没有可编译的 `流程` 入口");
                        process::exit(1);
                    })
            });

            let (obj_bytes, _clif) = compile_to_object(&mir, &entry).unwrap_or_else(|e| {
                eprintln!("Cranelift AOT 编译失败: {}", e);
                process::exit(1);
            });

            let obj_path = opts.output.with_extension("obj");
            if let Some(parent) = obj_path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            fs::write(&obj_path, &obj_bytes).unwrap_or_else(|e| {
                eprintln!("写入目标文件 '{}' 失败: {}", obj_path.display(), e);
                process::exit(1);
            });

            if opts.emit_obj_only {
                if let Some(ref lookup) = build_cache_lookup {
                    let _ = cache::store_cached_artifact(lookup, Path::new(file_path), cache_backend, &cache_entry_key, &obj_path);
                }
                println!(
                    "已生成原生目标文件: {} ({} 字节, 耗时 {}ms)",
                    obj_path.display(),
                    obj_bytes.len(),
                    started.elapsed().as_millis()
                );
                return;
            }

            let rt_lib = find_or_build_rt_staticlib().unwrap_or_else(|e| {
                eprintln!("定位静态运行时 libling_rt 失败: {}", e);
                process::exit(1);
            });

            // 自动检测是否调用了原生桌面 GUI（如 建窗口/运行窗口），或尊重用户显式 --gui / --console
            let uses_gui = mir.functions.iter().any(|f| {
                f.blocks.iter().any(|b| {
                    b.insts.iter().any(|inst| {
                        matches!(
                            inst,
                            ling_mir::MirInst::CallBuiltin { name, .. }
                                if name == "建窗口" || name == "运行窗口"
                        )
                    })
                })
            });
            let is_gui = opts.gui.unwrap_or(uses_gui);

            link_native_executable(&obj_path, &rt_lib, &opts.output, is_gui).unwrap_or_else(|e| {
                eprintln!("原生链接失败: {}", e);
                process::exit(1);
            });

            if !opts.keep_obj {
                let _ = fs::remove_file(&obj_path);
            }
            if let Some(ref lookup) = build_cache_lookup {
                let _ = cache::store_cached_artifact(lookup, Path::new(file_path), cache_backend, &cache_entry_key, &opts.output);
            }

            let exe_size = fs::metadata(&opts.output).map(|m| m.len()).unwrap_or(0);
            println!(
                "AOT 编译成功！\n  入口流程: {}\n  运行模式: {}\n  目标产物: {} ({:.2} MB)\n  总耗时:   {}ms",
                entry,
                if is_gui { "Windows 原生桌面窗口（无黑框）" } else { "控制台命令行" },
                opts.output.display(),
                exe_size as f64 / (1024.0 * 1024.0),
                started.elapsed().as_millis()
            );
        }
        "test" => {
            let opts = parse_run_opts(rest);
            if selfhost {
                let mut native_args = vec!["test".to_string(), file_path.to_string()];
                if opts.vm {
                    native_args.push("--vm".to_string());
                }
                if opts.mock {
                    native_args.push("--mock".to_string());
                }
                if opts.trace {
                    native_args.push("--trace".to_string());
                }
                if opts.stream {
                    native_args.push("--stream".to_string());
                }
                if opts.cache {
                    native_args.push("--cache".to_string());
                }
                if let Some(res) = try_run_native_selfhost(&native_args) {
                    match res {
                        Ok((code, out)) => {
                            print_normalized_stdout(&out);
                            if code != 0 {
                                process::exit(code);
                            }
                            return;
                        }
                        Err(e) => {
                            eprintln!("0%-Rust 原生测试失败，回退至自举解释路径: {}", e);
                        }
                    }
                }
                match run_selfhost_ling_fn("bootstrap/灵语服务与CLI.ling", "测试文件CLI", &[file_path.to_string()]) {
                    Ok(out) => {
                        println!("{}", out);
                        if out.trim_start().starts_with("【自举测试失败】") {
                            process::exit(1);
                        }
                        return;
                    }
                    Err(e) => {
                        eprintln!("纯 .ling 自举测试失败: {}", e);
                        process::exit(1);
                    }
                }
            }
            let mir = compile_frontend_file(file_path);
            if mir.tests.is_empty() {
                println!("未发现任何 `测试` 块。");
                return;
            }
            let tests = mir.tests.clone();
            let compiled = CompiledProgram::compile(&mir).unwrap_or_else(|e| {
                eprintln!("Cranelift JIT 编译失败: {}", e);
                process::exit(1);
            });

            init_runtime(
                mir,
                RuntimeConfig {
                    mock_mode: opts.mock,
                    trace: opts.trace,
                    stream: opts.stream,
                    use_cache: opts.cache,
                },
            );

            let mut passed = 0usize;
            let mut failed = 0usize;
            for t in &tests {
                let _ = take_assertion_failures();
                let gc_mark = gc_scope_enter();
                match compiled.call_native(&t.func_name, &[]) {
                    Ok(_) => {
                        let errs = take_assertion_failures();
                        if errs.is_empty() {
                            passed += 1;
                            println!("  [通过] {}", t.name);
                        } else {
                            failed += 1;
                            println!("  [失败] {}", t.name);
                            for err in errs {
                                println!("         -> {}", err);
                            }
                        }
                    }
                    Err(e) => {
                        failed += 1;
                        println!("  [崩溃] {} -> {}", t.name, e);
                    }
                }
                gc_scope_leave(gc_mark);
            }
            println!(
                "\n测试汇总: {} 通过, {} 失败 (共 {} 项)",
                passed,
                failed,
                passed + failed
            );
            if failed > 0 {
                process::exit(1);
            }
        }
        _ => {
            eprintln!("未知子命令 '{}'\n", cmd);
            print_usage();
            process::exit(1);
        }
    }
}

fn compile_frontend_file(file_path: &str) -> MirModule {
    let (ast, source) = match parse_file_with_imports(Path::new(file_path)) {
        Ok(res) => res,
        Err(diags) => {
            let src = fs::read_to_string(file_path).unwrap_or_default();
            for d in diags {
                eprint!("{}", d.render(file_path, &src));
            }
            process::exit(1);
        }
    };
    let sema = match check(&ast) {
        Ok(info) => info,
        Err(diags) => {
            for d in diags {
                eprint!("{}", d.render(file_path, &source));
            }
            process::exit(1);
        }
    };
    lower(&ast, &sema)
}

struct RunOpts {
    entry: Option<String>,
    args: Vec<String>,
    mock: bool,
    trace: bool,
    stream: bool,
    cache: bool,
    fast: bool,
    vm: bool,
    no_cache: bool,
    verbose: bool,
}

fn parse_run_opts(rest: &[String]) -> RunOpts {
    let mut opts = RunOpts {
        entry: None,
        args: Vec::new(),
        mock: false,
        trace: false,
        stream: false,
        cache: false,
        fast: false,
        vm: false,
        no_cache: false,
        verbose: false,
    };
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--mock" => opts.mock = true,
            "--trace" => opts.trace = true,
            "--stream" => opts.stream = true,
            "--cache" => opts.cache = true,
            "--fast" | "-f" => opts.fast = true,
            "--vm" => opts.vm = true,
            "--no-cache" => opts.no_cache = true,
            "--verbose" | "-v" => opts.verbose = true,
            "--entry" => {
                if i + 1 < rest.len() {
                    opts.entry = Some(rest[i + 1].clone());
                    i += 1;
                }
            }
            "--arg" => {
                if i + 1 < rest.len() {
                    opts.args.push(rest[i + 1].clone());
                    i += 1;
                }
            }
            other => {
                opts.args.push(other.to_string());
            }
        }
        i += 1;
    }
    opts
}

struct BuildOpts {
    output: PathBuf,
    entry: Option<String>,
    emit_obj_only: bool,
    keep_obj: bool,
    gui: Option<bool>,
    backend: String,
    no_cache: bool,
}

fn parse_build_opts(file_path: &str, rest: &[String]) -> BuildOpts {
    let stem = Path::new(file_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ling_out");
    let default_out = if cfg!(target_os = "windows") {
        PathBuf::from(format!("{}.exe", stem))
    } else {
        PathBuf::from(stem)
    };

    let mut opts = BuildOpts {
        output: default_out,
        entry: None,
        emit_obj_only: false,
        keep_obj: false,
        gui: None,
        backend: String::new(),
        no_cache: false,
    };
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "-o" | "--output" => {
                if i + 1 < rest.len() {
                    opts.output = PathBuf::from(&rest[i + 1]);
                    i += 1;
                }
            }
            "--entry" => {
                if i + 1 < rest.len() {
                    opts.entry = Some(rest[i + 1].clone());
                    i += 1;
                }
            }
            "--backend" | "-b" => {
                if i + 1 < rest.len() {
                    opts.backend = rest[i + 1].clone();
                    i += 1;
                }
            }
            "--emit-obj" => opts.emit_obj_only = true,
            "--keep-obj" => opts.keep_obj = true,
            "--gui" => opts.gui = Some(true),
            "--console" => opts.gui = Some(false),
            "--no-cache" => opts.no_cache = true,
            _ => {}
        }
        i += 1;
    }
    opts
}

fn resolve_bootstrap_script(rel: &str) -> Result<PathBuf, String> {
    let direct = PathBuf::from(rel);
    if direct.exists() {
        return Ok(direct);
    }
    if let Ok(exe) = env::current_exe() {
        let mut cur = exe.parent();
        while let Some(dir) = cur {
            let cand = dir.join(rel);
            if cand.exists() {
                return Ok(cand);
            }
            cur = dir.parent();
        }
    }
    Err(format!("未找到纯 .ling 自举模块: {}", rel))
}

fn resolve_native_selfhost_driver() -> Option<PathBuf> {
    if let Ok(v) = env::var("LING_NO_NATIVE_CACHE") {
        if v == "1" || v.eq_ignore_ascii_case("true") {
            return None;
        }
    }
    let bin_name = if cfg!(windows) {
        "ling_full_native.exe"
    } else {
        "ling_full_native"
    };
    let mut found: Option<PathBuf> = None;
    let direct = PathBuf::from("dist").join(bin_name);
    if direct.exists() {
        found = Some(direct);
    } else if let Ok(exe) = env::current_exe() {
        let mut cur = exe.parent();
        while let Some(dir) = cur {
            let cand_same = dir.join(bin_name);
            if cand_same.exists() {
                found = Some(cand_same);
                break;
            }
            let cand_dist = dir.join("dist").join(bin_name);
            if cand_dist.exists() {
                found = Some(cand_dist);
                break;
            }
            cur = dir.parent();
        }
    }
    let bin_path = found?;
    let bin_mtime = fs::metadata(&bin_path).ok()?.modified().ok()?;
    let core_sources = [
        "bootstrap/灵语词法器.ling",
        "bootstrap/灵语AST解析器.ling",
        "bootstrap/灵语中间表示.ling",
        "bootstrap/灵语机器码基元.ling",
        "bootstrap/灵语Stage7全自举编译器.ling",
        "bootstrap/灵语ELF后端.ling",
        "bootstrap/灵语WASM后端.ling",
        "bootstrap/灵语ARM64后端.ling",
        "bootstrap/灵语类型检查器.ling",
        "bootstrap/灵语格式化器.ling",
        "bootstrap/灵语文档生成器.ling",
        "bootstrap/灵语SDK生成器.ling",
        "bootstrap/灵语包管理器.ling",
        "bootstrap/灵语增量缓存.ling",
        "bootstrap/灵语包注册中心.ling",
        "bootstrap/灵语字节码虚拟机.ling",
        "bootstrap/灵语静态审查器.ling",
        "bootstrap/灵语热监听.ling",
        "bootstrap/灵语解释器.ling",
        "bootstrap/灵语服务与CLI.ling",
        "bootstrap/灵语评测与压测.ling",
        "bootstrap/灵语语言服务器.ling",
        "bootstrap/灵语调试器.ling",
        "bootstrap/灵语全量自举驱动.ling",
        "stdlib/结构解析.ling",
        "stdlib/网络库.ling",
        "stdlib/正则库.ling",
        "stdlib/数学库.ling",
        "stdlib/集合库.ling",
        "stdlib/文本库.ling",
        "stdlib/数据表.ling",
    ];
    for rel in core_sources {
        if let Ok(src_path) = resolve_bootstrap_script(rel) {
            if let Ok(src_mtime) = fs::metadata(src_path).and_then(|m| m.modified()) {
                if src_mtime > bin_mtime {
                    return None;
                }
            }
        }
    }
    Some(bin_path)
}

fn print_normalized_stdout(out: &str) {
    let trimmed = out.replace("\r\n", "\n");
    print!("{}", trimmed);
    if !trimmed.is_empty() && !trimmed.ends_with('\n') {
        println!();
    }
}

fn try_run_native_selfhost(args: &[String]) -> Option<Result<(i32, String), String>> {
    let bin = resolve_native_selfhost_driver()?;
    let res = Command::new(&bin)
        .args(args)
        .output()
        .map_err(|e| format!("无法执行 {}: {}", bin.display(), e))
        .map(|out| {
            let code = out.status.code().unwrap_or(1);
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            (code, stdout)
        });
    Some(res)
}

fn try_run_native_selfhost_stdio(args: &[String]) -> Option<Result<i32, String>> {
    let bin = resolve_native_selfhost_driver()?;
    let res = Command::new(&bin)
        .args(args)
        .status()
        .map_err(|e| format!("无法执行 {}: {}", bin.display(), e))
        .map(|status| status.code().unwrap_or(1));
    Some(res)
}

fn run_selfhost_ling_fn(script_rel: &str, entry: &str, str_args: &[String]) -> Result<String, String> {
    let script_path = resolve_bootstrap_script(script_rel)?;
    let (ast, source) = parse_file_with_imports(&script_path).map_err(|diags| {
        let mut out = String::new();
        for d in diags {
            out.push_str(&d.render(&script_path.to_string_lossy(), &source_fallback(&script_path)));
        }
        out
    })?;
    let sema = check(&ast).map_err(|diags| {
        let mut out = String::new();
        for d in diags {
            out.push_str(&d.render(&script_path.to_string_lossy(), &source));
        }
        out
    })?;
    let mir = lower(&ast, &sema);
    let compiled = CompiledProgram::compile(&mir)?;
    init_runtime(
        mir,
        RuntimeConfig {
            mock_mode: false,
            trace: false,
            stream: false,
            use_cache: false,
        },
    );
    let arg_handles: Vec<i64> = str_args
        .iter()
        .map(|a| alloc_value(LingVal::str(a.as_str())))
        .collect();
    let ret_handle = compiled.call_native(entry, &arg_handles)?;
    Ok(read_value(ret_handle).to_display_string())
}

fn source_fallback(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn detect_first_flow_name(src: &str) -> String {
    for line in src.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("流程").or_else(|| t.strip_prefix("函数")) {
            let name: String = rest
                .trim_start()
                .chars()
                .take_while(|c| !matches!(c, '（' | '(' | '《' | '<' | ' ' | '\t'))
                .collect();
            if !name.is_empty() {
                return name;
            }
        }
    }
    "主".to_string()
}

fn find_or_build_rt_staticlib() -> Result<PathBuf, String> {
    let lib_name = "libling_rt.a";
    let mut candidates = vec![
        PathBuf::from("target/release").join(lib_name),
        PathBuf::from("target/debug").join(lib_name),
    ];
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(lib_name));
            candidates.push(dir.join("deps").join(lib_name));
        }
    }

    // 选取已存在且修改时间最新的 libling_rt.a，避免误链旧版缓存
    let freshest = candidates
        .into_iter()
        .filter(|p| p.exists())
        .max_by_key(|p| {
            fs::metadata(p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
        });
    if let Some(best) = freshest {
        return Ok(best);
    }

    // 若尚未构建静态库，自动调用 cargo build -p ling-rt
    let status = Command::new("cargo")
        .args(["build", "-p", "ling-rt"])
        .status()
        .map_err(|e| format!("无法自动构建 libling_rt.a: {}", e))?;
    if !status.success() {
        return Err("cargo build -p ling-rt 执行失败".into());
    }
    let debug_lib = PathBuf::from("target/debug").join(lib_name);
    if debug_lib.exists() {
        Ok(debug_lib)
    } else {
        Err("构建完成但未找到 target/debug/libling_rt.a".into())
    }
}

fn link_native_executable(
    obj_path: &Path,
    rt_lib: &Path,
    out_path: &Path,
    is_gui: bool,
) -> Result<(), String> {
    if cfg!(target_os = "windows") {
        let (lld, self_lib) = detect_windows_linker_and_libs()?;

        let mut cmd = Command::new(&lld);
        cmd.args([
            "-flavor",
            "gnu",
            "-m",
            "i386pep",
            "--subsystem",
            if is_gui { "windows" } else { "console" },
            "--gc-sections",
            "-s",
        ]);
        cmd.arg("-o").arg(out_path);

        let crt2 = self_lib.join("crt2.o");
        if crt2.exists() {
            cmd.arg(&crt2);
        }
        let rsbegin = self_lib.join("rsbegin.o");
        if rsbegin.exists() {
            cmd.arg(&rsbegin);
        }

        cmd.arg(obj_path);
        cmd.arg(rt_lib);
        cmd.arg("-L").arg(&self_lib);

        cmd.args([
            "--start-group",
            "-lmingw32",
            "-lgcc",
            "-lgcc_eh",
            "-lmoldname",
            "-lmingwex",
            "-lmsvcrt",
            "-lkernel32",
            "-luser32",
            "-lgdi32",
            "-ladvapi32",
            "-luserenv",
            "-lws2_32",
            "-lntdll",
            "-lbcrypt",
            "-lsynchronization",
            "--end-group",
        ]);

        let rsend = self_lib.join("rsend.o");
        if rsend.exists() {
            cmd.arg(&rsend);
        }

        let output = cmd
            .output()
            .map_err(|e| format!("调用 rust-lld 失败: {}", e))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("rust-lld 链接报错:\n{}", stderr));
        }
        Ok(())
    } else {
        let output = Command::new("cc")
            .arg(obj_path)
            .arg(rt_lib)
            .arg("-o")
            .arg(out_path)
            .args(["-lpthread", "-ldl", "-lm"])
            .output()
            .map_err(|e| format!("调用系统链接器 cc 失败: {}", e))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        Ok(())
    }
}

fn detect_windows_linker_and_libs() -> Result<(PathBuf, PathBuf), String> {
    // 1. 优先使用绿色发布包自带的 <ling.exe 目录>/toolchain/（彻底免装 Rust！）
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let tc = dir.join("toolchain");
            let bundled_lld = tc.join("rust-lld.exe");
            let bundled_lib = tc.join("lib");
            if bundled_lld.exists() && bundled_lib.exists() {
                return Ok((bundled_lld, bundled_lib));
            }
        }
    }

    // 2. 回退到本机 Rust 工具链自带的 rust-lld 与 self-contained 库
    let sysroot = detect_rust_sysroot()?;
    let target_dir = sysroot
        .join("lib")
        .join("rustlib")
        .join("x86_64-pc-windows-gnu");
    let lld = target_dir.join("bin").join("rust-lld.exe");
    let self_lib = target_dir.join("lib").join("self-contained");
    if !lld.exists() {
        return Err(format!("未找到链接器 '{}'", lld.display()));
    }
    Ok((lld, self_lib))
}

fn init_project(dir_name: &str) -> Result<(), String> {
    let root = PathBuf::from(dir_name);
    fs::create_dir_all(&root).map_err(|e| format!("创建目录 '{}' 失败: {}", root.display(), e))?;

    let main_ling = root.join("main.ling");
    if !main_ling.exists() {
        let tpl = r#"# 灵语（Ling）快速起步项目（纯中文模式）

结构 情绪分析 ｛
    ### 情绪分类
    情绪：“积极”、“中性”、“消极”
    ### 强度评分：1 很弱，5 非常强烈
    强度：1。。5
    ### 一句话总结核心诉求
    摘要：文本
｝

任务 分析反馈（内容：文本）-》 情绪分析 ｛
    角色：“你是专业产品经理，精准分析用户反馈并提取结构化信息。”
    提示：《《
        请分析以下用户反馈：
        【【内容】】
    》》
｝

流程 主流程（用户输入：文本）-》 文本 ｛
    分析 ＝ 用户输入 -》 分析反馈
    打印（“结构化解析结果：”，分析）
    若 分析。强度 》＝ 4 ｛
        返回 “【重点关注】” ＋ 分析。情绪 ＋ “：” ＋ 分析。摘要
    ｝
    返回 “【常规记录】” ＋ 分析。情绪 ＋ “：” ＋ 分析。摘要
｝
"#;
        fs::write(&main_ling, tpl).map_err(|e| format!("写入 main.ling 失败: {}", e))?;
    }

    let manifest_file = root.join("ling.toml");
    if !manifest_file.exists() {
        let proj_name = root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("ling-demo");
        fs::write(&manifest_file, manifest::LingManifest::default_template(proj_name))
            .map_err(|e| format!("写入 ling.toml 失败: {}", e))?;
    }

    let env_example = root.join(".env.example");
    if !env_example.exists() {
        let env_tpl = "# 复制为 .env 并填写任意 OpenAI 兼容接口密钥\n\
LING_API_KEY=\n\
LING_BASE_URL=https://api.deepseek.com/v1\n\
LING_MODEL=deepseek-chat\n";
        fs::write(&env_example, env_tpl).map_err(|e| format!("写入 .env.example 失败: {}", e))?;
    }

    println!(
        "灵语项目已创建: {}（含 main.ling、ling.toml、.env.example）\n\n\
         下一步:\n\
           cd {}\n\
           ling check\n\
           ling run --mock --trace --arg \"这个产品太好用了！\"\n\
           ling serve --mock\n\
           ling build -o app.exe",
        root.display(),
        dir_name
    );
    Ok(())
}

fn detect_rust_sysroot() -> Result<PathBuf, String> {
    if let Ok(out) = Command::new("rustc").args(["--print", "sysroot"]).output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Ok(PathBuf::from(s));
            }
        }
    }
    if let Ok(home) = env::var("USERPROFILE") {
        let fallback = PathBuf::from(home)
            .join(".rustup")
            .join("toolchains")
            .join("stable-x86_64-pc-windows-gnu");
        if fallback.exists() {
            return Ok(fallback);
        }
    }
    Err("无法自动定位 Rust sysroot（请确保 rustc 在 PATH 中）".into())
}

fn print_usage() {
    eprintln!(
        "灵语（Ling）v2.3 原生 AI 与通用编程语言编译器 (全栈 0%-Rust 原生不动点快路径 + Stage-7 v5/ELF64/ARM64/WASM + 0%-Rust WASM游乐场)\n\n\
         全局开关:\n\
           默认模式                                      全部工具链命令（init/add/install/remove/pkg/repl/check/fmt/doc/gen/dump-ast/dump-ir/bench/eval/build/lsp/dap/serve）直连 0%-Rust 全量自举原生引擎\n\
           --selfhost / LING_SELFHOST=1                  连同 run/test 也切换至 0%-Rust 原生自举解释器\n\
           --rust / LING_SELFHOST=0                      显式回退至传统 Rust 编译工具链\n\n\
         用法:\n\
           ling init [项目目录]                          创建灵语起步项目模板（含 ling.toml）\n\
           ling add <包名> <路径|Git|URL|registry:版本> [--rev 分支] [--registry 地址]  添加纯 .ling 依赖并写入 ling.toml / ling.lock\n\
           ling install / remove <包名> / pkg list       还原锁定依赖 / 移除依赖 / 查看依赖清单\n\
           ling registry serve [-p 7878] [--token 密钥]  启动私有/公共纯 .ling 包注册中心 HTTP 服务\n\
           ling publish [--registry 地址] [--token 密钥] 打包发布当前灵语模块至包注册中心\n\
           ling search [关键词] [--registry 地址]        搜索包注册中心已发布模块\n\
           ling cache status|clean                       查看或清理内容寻址增量编译缓存 (.ling_cache)\n\
           ling repl [--mock] [--cache]                  启动交互式中文 REPL 解释终端\n\
           ling check [文件.ling]                        词法/语法/深度静态类型检查\n\
           ling fmt <文件.ling> [-w]                     统一缩进并自动转换为纯中文符号\n\
           ling doc <文件或目录> [-o 文档.md|--html]     自动提取 ### 注释生成中文 API 文档\n\
           ling bench <文件.ling> [-n 500] [--entry 名]  微基准性能测试（含 P95/P99）\n\
           ling eval <文件.ling> --dataset <数据.jsonl>  批量数据集评测（通过率/延迟/Token）\n\
           ling lsp / ling debug                         启动纯 .ling LSP 语言服务器 / DAP 交互式调试器 (stdio)\n\
           ling gen <文件.ling> --target python|ts [-o]  生成强类型 Python / TS SDK\n\
           ling run [文件.ling] [选项]                   运行灵语程序\n\
           ling serve [文件.ling] [-p 8080] [--watch] [--sessions-dir 目录]  启动 REST/OpenAI/SSE API 服务\n\
           ling build [文件.ling] [--backend stage7|wasm|elf|arm64|macho-arm64|elf-arm64|cranelift] [--no-cache] [-o 产物]\n\
           ling test [文件.ling] [--mock] [--cache]      运行内置测试块\n\
           ling dump-ast / dump-ir / dump-clif <文件>    查看 AST / MIR / Cranelift IR\n\
           ling --version                                查看版本号"
    );
}
