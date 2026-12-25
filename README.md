# 灵语（Ling）v2.2

> **专为中文开发者设计的纯中文强类型原生 AI 与通用编程语言（已完成 v2.2 全面脱壳自举与跨平台加固：默认全栈自举主路径 + 0%-Rust Stage-7 v5 原生编译器与多模块二进制 + 三阶段逐字节不动点原生驱动 + 0%-Rust 纯灵语全功能 WASM 游乐场 + Linux ELF64 / ARM64 Mach-O & ELF64 / WebAssembly 1.0 多后端 + 15 个跨平台纯 `.ling` 标准库！）**  
> 彻底纯中文语法（39 个精简中文关键字 + 109 个纯中文内置原语 + 15 个纯 `.ling` 自举标准库 + 零键盘切换）+ 结构体/枚举方法（`实现` + `自身`）+ 泛型与代数枚举解构匹配 + 原生多线程任务/`并行 遍历`/安全通道 + 精确根栈 Mark-Sweep & Arena GC + 跨函数异常栈展开 + 原生 AI `任务` + 包管理器 + 真步进 DAP / 标准 JSON LSP + 跨平台 Win64 PE32+ / Linux ELF64 / macOS & Linux ARM64 / WebAssembly 1.0 原生后端。
>
> 📖 **完整学习文档**：[《灵语语法手册与学习指南》](docs/语法手册.md) · [0%-Rust 纯灵语全功能 WASM 在线编译器 Playground](playground/index.html)

## 核心自举里程碑（v2.2.0）

### 1. 默认全栈自举主路径与全仓工具链（`bootstrap/`，26 个纯 `.ling` 模块）
- **默认自举优先**：`ling check|fmt|doc|gen|dump-ast|dump-ir|init|add|install|remove|pkg|eval|bench|lsp|dap|repl|serve|build` 均**默认直连纯 `.ling` 自举引擎**（`--selfhost` 连同 `run`/`test` 切至纯 `.ling` 解释器，`--rust` / `LING_SELFHOST=0` 可按需回退 Rust）。
- **VS Code 插件默认自举**（[editors/vscode-ling](editors/vscode-ling/package.json) v2.2.0）：`ling.useSelfhostLsp` 与 `ling.useSelfhostDap` 默认启用跨平台（Win32 / POSIX libc）纯 `.ling` 语言服务器与真步进调试器。
- **纯 `.ling` 构建打包器**（[灵语构建打包器.ling](bootstrap/灵语构建打包器.ling)）：内置 RFC4648 Base64 编码器、WASM 离线 JS Bundle 打包器与发行清单生成器，取代 PowerShell 打包脚本。

### 2. Stage-7 v5 0%-Rust 全语言原生运行时 + 多模块独立二进制
- **Stage-7 v5 0%-Rust 运行时**（[灵语Stage7全自举编译器.ling](bootstrap/灵语Stage7全自举编译器.ling) + [灵语中间表示.ling](bootstrap/灵语中间表示.ling)）：
  - 完整支持 UTF-8 字符级 `长度`/`截取`、大小写转换、集合 `排序`/`去重`/`合并`/`删除`、映射 `所有键`/`所有值`/`合并`、高阶闭包 `过滤`/`变换`/`归约`/`任一`/`全部`、`唯一标识(UUID)`/`当前时间`/`随机数`/`输入`、原生 JSON `序列化`/`反序列化`、动态 FFI + RWX 回调蹦床、文件系统、多线程 `并行 遍历` 与原生 AI `任务` 直编译！
  - [灵语全功能原生入口.ling](bootstrap/灵语全功能原生入口.ling) 跨模块引入 `标准/文本库` + `标准/数学库`，经 Stage-7 直接编译为 116 KB 0%-Rust 独立可执行文件并实跑通过。

### 3. 0%-Rust 多文件脱壳主驱动 & 三阶段字节级不动点
- **0%-Rust 独立脱壳主驱动 v2.0**（[灵语脱壳主驱动.ling](bootstrap/灵语脱壳主驱动.ling)）：支持递归多文件 `引入` 展开、顶层 `常量` 折叠与完整 `build`/`run`/`test`/`bench`/`check`/`fmt`/`doc`/`gen`/`pkg`/`init`/`dump-ir`/`version` 子命令，`Stage-1 → Stage-2 == Stage-3` 逐字节 SHA256 100% 一致。

### 4. 0%-Rust 纯灵语全功能 WASM 游乐场（53.8 KB 取代 757 KB Rust WASM）
- **5 大接口全自举**（[playground/ling_selfhost_checker.wasm](playground/ling_selfhost_checker.wasm) + [playground/index.html](playground/index.html)）：由纯 `.ling` [灵语WASM后端.ling](bootstrap/灵语WASM后端.ling) 直接编出，完整实现 `ling_wasm_version`、`ling_wasm_check`（含 E0010 / E2020 / E2029 语义诊断）、`ling_wasm_dump_ir`、`ling_wasm_fmt`（纯中文一键格式化）与 `ling_wasm_sap_parse`（5 阶段中文容错修复 + 模糊枚举对齐 + Schema 提示词生成），体积较 Rust WASM 缩小 14 倍，浏览器离线直开 0% Rust 依赖。

### 5. 五大原生后端全堆运行时（PE32+ / ELF64 / ARM64 Mach-O & ELF64 / WASM 1.0）
- **WASM 1.0 v2**（[灵语WASM后端.ling](bootstrap/灵语WASM后端.ling)）：线性内存堆 + 结构体/列表/哈希映射/ADT 枚举解构/闭包 `call_indirect` + Mark-Sweep 空闲链表复用 GC + 异常捕获。
- **Linux x86-64 ELF64 v2**（[灵语ELF后端.ling](bootstrap/灵语ELF后端.ling)）：零 glibc `sys_mmap` 堆 + 哈希映射 + ADT 解构 + Mark-Sweep 复用 GC + `sys_sched_yield`/`sys_clone` 并发通道。
- **ARM64 (AArch64) 原生后端**（[灵语ARM64后端.ling](bootstrap/灵语ARM64后端.ling)）：100% 纯 `.ling` ARMv8-A 机器码编码器，直出合法 **macOS Apple Silicon Mach-O 64** 与 **Linux AArch64 ELF64** 原生二进制。

### 6. 15 个跨平台纯 `.ling` 标准库（`stdlib/`）
- 包含：`数学库`、`集合库`、`文本库`、`正则库`（PikeVM 线性时间防灾难回溯）、`结构解析`（递归 JSON 编解码 + 5 阶段 SAP）、`系统库`（Windows/Linux/macOS 跨平台 FFI）、`网络库`（WinSock2/WinHTTP + Linux/macOS POSIX/libcurl FFI）、`窗口库`、`纯灵语窗口库`（Win32 + Linux GTK3/macOS AppKit FFI）、`数据表`、`关系数据库`、`知识库`、`模型协议`、`人工智能库`、`自进化引擎`。

## 快速开始

```bash
# 1. 查看版本与默认纯 .ling 自举工具链（无需 --selfhost，默认自举优先！）
ling --version
ling check examples/18_v07方法泛型代数枚举与并发.ling
ling dump-ir examples/19_s7_sample.ling

# 2. 一键编译为五大原生目标（默认 Stage-7 Win64 PE32+ / WASM / Linux ELF64 / macOS & Linux ARM64）
ling build bootstrap/灵语全功能原生入口.ling -o dist/ling_stage7_full.exe
ling build examples/19_s7_sample.ling --backend wasm -o dist/demo.wasm
ling build examples/19_s7_sample.ling --backend elf -o dist/demo_linux_x64.elf
ling build examples/19_s7_sample.ling --backend arm64 -o dist/demo_macos_arm64.macho
ling build examples/19_s7_sample.ling --backend elf-arm64 -o dist/demo_linux_arm64.elf

# 3. 运行核心自举测试矩阵
ling test bootstrap/灵语Stage7全自举编译器.ling
ling test bootstrap/灵语WASM后端.ling
ling test bootstrap/灵语ELF后端.ling
ling test bootstrap/灵语ARM64后端.ling
ling test bootstrap/灵语构建打包器.ling
```

## 开源协议

[Apache-2.0](LICENSE)
