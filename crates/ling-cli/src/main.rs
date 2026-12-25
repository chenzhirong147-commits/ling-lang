mod bench;
mod dap;
mod doc_gen;
mod eval;
mod fmt;
mod lsp;
mod manifest;
mod pkg;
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
    let args: Vec<String> = env::args().collect();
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
            println!("ling 0.7.0 (灵语纯中文原生 AI 与通用编程语言 / Rust + Cranelift + 方法/泛型/ADT/并发 + GC + 包管理 + DAP/LSP + 7阶段自举)");
            return;
        }
        "lsp" => {
            lsp::run_lsp_server();
            return;
        }
        "debug" | "dap" => {
            dap::run_dap_server();
            return;
        }
        "repl" => {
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
            if let Err(e) = init_project(dir) {
                eprintln!("初始化项目失败: {}", e);
                process::exit(1);
            }
            return;
        }
        "add" => {
            let Some(pkg_name) = args.get(2) else {
                eprintln!("用法: ling add <包名> <本地路径|Git地址|URL> [--rev <分支/标签>]");
                process::exit(1);
            };
            let Some(src_arg) = args.get(3) else {
                eprintln!("用法: ling add <包名> <本地路径|Git地址|URL> [--rev <分支/标签>]");
                process::exit(1);
            };
            let mut rev: Option<&str> = None;
            let mut i = 4;
            while i < args.len() {
                if (args[i] == "--rev" || args[i] == "--branch" || args[i] == "--tag")
                    && i + 1 < args.len()
                {
                    rev = Some(args[i + 1].as_str());
                    i += 1;
                }
                i += 1;
            }
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if let Err(e) = pkg::cmd_add(&cwd, pkg_name, src_arg, rev) {
                eprintln!("添加依赖失败: {}", e);
                process::exit(1);
            }
            return;
        }
        "install" => {
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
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
            if let Err(e) = pkg::cmd_remove(&cwd, pkg_name) {
                eprintln!("移除依赖失败: {}", e);
                process::exit(1);
            }
            return;
        }
        "pkg" => {
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let sub = args.get(2).map(|s| s.as_str()).unwrap_or("list");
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
            let formatted = fmt::format_source(&source, style);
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
            match doc_gen::generate_docs(Path::new(file_path), html) {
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
            let mir = compile_frontend_file(file_path);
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
            let mir = compile_frontend_file(file_path);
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
            let mir = compile_frontend_file(file_path);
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
            let code = match target.as_str() {
                "python" | "py" => sdk_gen::generate_python(&mir),
                "ts" | "typescript" => sdk_gen::generate_typescript(&mir),
                other => {
                    eprintln!("不支持的生成目标 '{}'（支持 python / ts）", other);
                    process::exit(1);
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
                        alloc_value(LingVal::Str(a))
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
}

fn parse_run_opts(rest: &[String]) -> RunOpts {
    let mut opts = RunOpts {
        entry: None,
        args: Vec::new(),
        mock: false,
        trace: false,
        stream: false,
        cache: false,
    };
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--mock" => opts.mock = true,
            "--trace" => opts.trace = true,
            "--stream" => opts.stream = true,
            "--cache" => opts.cache = true,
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
            "--emit-obj" => opts.emit_obj_only = true,
            "--keep-obj" => opts.keep_obj = true,
            "--gui" => opts.gui = Some(true),
            "--console" => opts.gui = Some(false),
            _ => {}
        }
        i += 1;
    }
    opts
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
        "灵语（Ling）v0.7 原生 AI 与通用编程语言编译器 (Rust + Cranelift + 方法/泛型/ADT/并发 + GC + 包管理 + DAP/LSP + 7阶段自举)\n\n\
         用法:\n\
           ling init [项目目录]                          创建灵语起步项目模板（含 ling.toml）\n\
           ling add <包名> <路径|Git|URL> [--rev 分支]   添加纯 .ling 依赖并写入 ling.toml / ling.lock\n\
           ling install / remove <包名> / pkg list       还原锁定依赖 / 移除依赖 / 查看依赖清单\n\
           ling repl [--mock] [--cache]                  启动交互式中文 REPL 解释终端\n\
           ling check [文件.ling]                        词法/语法/深度静态类型检查\n\
           ling fmt <文件.ling> [-w]                     统一缩进并自动转换为纯中文符号\n\
           ling doc <文件或目录> [-o 文档.md|--html]     自动提取 ### 注释生成中文 API 文档\n\
           ling bench <文件.ling> [-n 500] [--entry 名]  原生 JIT 微基准性能测试（含 P95/P99 与 GC 统计）\n\
           ling eval <文件.ling> --dataset <数据.jsonl>  批量数据集评测（通过率/延迟/Token）\n\
           ling lsp / ling debug                         启动标准 LSP 语言服务器 / DAP 交互式调试器 (stdio)\n\
           ling gen <文件.ling> --target python|ts [-o]  生成强类型 Python / TS SDK\n\
           ling run [文件.ling] [选项]                   编译为原生机器码并 JIT 运行\n\
           ling serve [文件.ling] [-p 8080] [--watch] [--sessions-dir 目录]  启动 REST/OpenAI API 服务\n\
           ling build [文件.ling] [-o 产物.exe]          AOT 编译并链接为独立原生可执行文件\n\
           ling test [文件.ling] [--mock] [--cache]      运行内置测试块\n\
           ling dump-ast / dump-ir / dump-clif <文件>    查看 AST / MIR / Cranelift IR\n\
           ling --version                                查看版本号"
    );
}
