# Ling-Lang v4.0 清洁架构说明（Clean Layered Architecture）

`ling-lang`（灵语）是一个 100% 0%-Rust 纯灵语全栈自举的中文编程语言，支持 Win64 PE32+ / Linux ELF64 / macOS & Linux ARM64 / WebAssembly 1.0 & WASI 多原生后端与三阶段字节级不动点自举（`Stage-2 SHA256 == Stage-3 SHA256`）。

自 v4.0 起，核心编译器从早期扁平的 38 文件 `bootstrap/` 结构重构为 **严格 6 层单向依赖 DAG（`compiler/00_core` ~ `06_tooling`）**，并由 CI 自动化架构守护脚本（[scripts/check_arch_layers.py](../scripts/check_arch_layers.py)）强制保证零逆向依赖与零循环引入。

## 一、六层单向依赖拓扑

```mermaid
flowchart TB
    L6["Layer 6 · compiler/06_tooling\nCLI / LSP(4模块) / DAP / Pkg / Cache / Formatter / Linter / MCP / Packager"]
    L5["Layer 5 · compiler/05_engines\n共享 Value+Heap / 共享 125+ Builtins / AI Host / 解释器 / DAP步进 / 独立字节码VM"]
    L4["Layer 4 · compiler/04_backend\n正交分层: isa(x86_64/arm64/wasm) x obj(PE32+/PDB/ELF64/Mach-O/DWARF) + NativeLib + Playground"]
    L3["Layer 3 · compiler/03_runtime\nwin64 / pal(linux_x64, arm64_unix, wasm) / portable(unix_ext) · 编译期 嵌入文本 内联"]
    L2["Layer 2 · compiler/02_middle\nMIR定义 / AST降级 / 寄存器分配 / 标量与内联优化 / Tree-Shaking与追踪 / MIR驱动"]
    L1["Layer 1 · compiler/01_frontend\n词法器 / AST定义 / 表达式与语句解析 / @派生脱糖 / 语法解析 / 类型检查 / 递归目录检查"]
    L0["Layer 0 · compiler/00_core\n诊断与位置 / 统一路径规范与引入解析 / ★内置原语单一事实源(SSOT) / 通用编解码"]

    L6 --> L5
    L6 --> L4
    L6 --> L2
    L6 --> L1
    L5 --> L1
    L4 --> L3
    L4 --> L2
    L2 --> L1
    L1 --> L0
    L3 --> L0
    L4 --> L0
    L5 --> L0
```

## 二、核心架构原则与硬性约束

1. **严格单向分层 DAG**：低层严禁反向引入高层；`05_engines`（解释器/VM）与 `02_middle`/`03_runtime`/`04_backend` 互相隔离；`compiler/` 内任何模块严禁反向引入 `bootstrap/`。
2. **字节码 VM 与解释器彻底解耦**：`bytecode_compiler.ling` 与 `bytecode_vm.ling` 仅依赖共享基座 `value_heap.ling` 与 `builtins_host.ling`，严禁依赖 `interpreter_*` 或 `dap_stepper_api`。
3. **内置原语单一事实源（SSOT）**：135+ 纯中文内置原语的返回类型表、扩展运行时触发关键字、MIR Pass 0 Tree-Shaking（Stage-7 / 跨平台）依赖表与 LSP 智能补全/悬停文档表统一沉淀在 [compiler/00_core/内置原语注册表.ling](../compiler/00_core/内置原语注册表.ling)，一处注册、四处消费。
4. **编译期 `嵌入文本` 零外部依赖单二进制模型**：原生运行时源码拆分为 `compiler/03_runtime/{win64,pal,portable,wasm}/*.ling.inc` 独立文件，通过解析期 `嵌入文本("...")` 内联为只读字符串常量，使编译出的 `ling` 可执行文件在脱离源码仓库的任意路径下依然 100% 独立运行；`incremental_cache.ling` 自动追踪 `嵌入文本` 依赖，确保改运行时即自动失效构建缓存。
5. **全平台三阶段字节级不动点与向后兼容入口**：`bootstrap/灵语全量自举驱动.ling` 作为薄门面转发至 `compiler/06_tooling/cli_driver.ling`，`bootstrap/seed/` 保存四平台零依赖自举种子（Win64 PE32+ / Linux x64 ELF64 / macOS ARM64 Mach-O / Linux ARM64 ELF64），确保所有既有 CI、脚本与用户命令 100% 向后兼容。

## 三、目录职责速查

| 目录 | 定位 | 关键模块 |
|---|---|---|
| `compiler/00_core/` | 零依赖基座 | `诊断与位置`, `模块路径与会话`, `内置原语注册表`, `通用编解码` |
| `compiler/01_frontend/` | 前端管线 | `词法器`, `AST定义`, `表达式与语句解析`, `派生脱糖器`, `语法解析器`, `类型检查器`, `目录检查器` |
| `compiler/02_middle/` | 统一 MIR 中端 | `MIR定义与工具`, `AST降级MIR`, `寄存器分配器`, `优化_标量与内联`, `优化_裁剪与追踪`, `MIR模块驱动` |
| `compiler/03_runtime/` | 分层原生运行时 | `win64_runtime`, `unix_runtime`, `wasm_runtime` + `win64/`, `pal/`, `portable/`, `wasm/` |
| `compiler/04_backend/` | 正交多目标后端 | `isa/(x86_64_enc/x86_64_common/x86_64_win64/x86_64_elf/arm64/wasm)` + `obj/(debug_info/pe32plus_pdb/elf64_format/macho64_elf_arm64)` + `win64_driver`, `native_lib`, `wasm_playground` |
| `compiler/05_engines/` | 托管执行引擎 | `value_heap`, `builtins_host`, `ai_host`, `interpreter_eval`, `interpreter_driver`, `dap_stepper_api`, `bytecode_compiler`, `bytecode_vm` |
| `compiler/06_tooling/` | 开发者工具链 | `cli_driver`, `service_cli`, `mcp_http_server`, `incremental_cache`, `formatter`, `linter`, `doc_gen`, `sdk_gen`, `pkg_manager`, `pkg_registry`, `dap_server`, `watch_dev`, `bench_eval`, `release_packager`, `lsp/(protocol,index,features,server)` |
| `bootstrap/` | 稳定自举入口与种子 | `seed/`（四平台自举种子）+ `灵语全量自举驱动.ling`（2 行转发入口）+ `灵语全功能原生入口.ling` |
| `tests/unit/` | 核心编译器单元测试 | 25 个独立测试套件（156 项单元测试，覆盖前端/MIR/四大后端/解释器/VM/LSP/DAP/Pkg/CLI） |
| `stdlib/` | 25 个纯 `.ling` 标准库 | 数学/集合/文本/正则/结构解析/数据表/SQL/加密/时间/路径/配置/日志/路由/模板/容错/包注册/系统/网络/窗口/知识库/模型/智能体 |

## 四、架构验收命令

```powershell
# 1. 架构分层与零循环静态守护（秒级）
python scripts/check_arch_layers.py

# 2. 日常快速验收（全仓递归 check-dir + 定向 --diff/--native）
powershell -ExecutionPolicy Bypass -File scripts\verify.ps1 -Fast

# 3. 里程碑全量验收（三阶段不动点 + 12 组 --diff + 五大后端 + 7 项二进制结构）
powershell -ExecutionPolicy Bypass -File scripts\verify.ps1 -Full
```
