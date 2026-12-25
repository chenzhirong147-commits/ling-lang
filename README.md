# 灵语（Ling）v0.9

> **专为中文开发者设计的纯中文强类型原生 AI 与通用编程语言（已完成 v2 五阶段全栈自进化收敛：统一纯 `.ling` AST + MIR 单中端与线性扫描寄存器分配 + 安全原生 GC/无SEH异常/Win32并发 + 单轨三阶段不动点原生驱动 + Linux ELF64 & WebAssembly 1.0 原生后端 + `--selfhost` 全工具链接管 + 纯 `.ling` WinSock2/WinHTTP 原生网络/AI 自进化引擎！）**  
> 彻底纯中文语法（39 个精简中文关键字 + 107 个纯中文内置原语 + 13 大纯 `.ling` 自举标准库 + 零键盘切换）+ 结构体/枚举方法（`实现` + `自身`）+ 泛型单态化与代数枚举解构匹配 + 原生多线程任务与安全通道 + 作用域 Arena/安全 GC + 包管理器 + 真步进 DAP/标准 JSON LSP + 跨平台 PE32+/ELF64/WASM 原生后端。
>
> 📖 **完整学习文档**：[《灵语语法手册与学习指南》](docs/语法手册.md) · [真 WASM v0.9 在线编译器 Playground](playground/index.html)

## 核心自进化总览（v0.9）

### 1. 前端收敛与真·深度工程工具链（`bootstrap/`，共 22 个纯 `.ling` 模块）
- **唯一公共纯 `.ling` 前端**（[灵语AST解析器.ling](bootstrap/灵语AST解析器.ling)）：彻底断开对解释器与虚拟机的耦合，统一输出含起止行列元数据的 AST 节点池，供类型检查器、格式化器、解释器、字节码 VM、MIR、LSP、DAP 共享。
- **107 内置原语全对齐与全仓自举检查**（[灵语类型检查器.ling](bootstrap/灵语类型检查器.ling)）：全仓库 `bootstrap/`、`stdlib/`、`examples/` 100% 0 错误自检通过。
- **Stage-5 字节码虚拟机同步 v0.8/v0.9**（[灵语字节码虚拟机.ling](bootstrap/灵语字节码虚拟机.ling)）：新增 ADT、方法、并发通道与内存回收字节码指令，直接跑通 `examples/18`。
- **真执行步 DAP 与标准 JSON LSP**（[灵语调试器.ling](bootstrap/灵语调试器.ling)、[灵语语言服务器.ling](bootstrap/灵语语言服务器.ling)）：废除字符串模拟，挂钩解释器真实执行步游标（非重放、循环/递归多帧调用栈、跨帧变量求值）；LSP 产出标准 JSON 诊断与作用域感知定义跳转，均已配备 `kernel32.dll` stdio `Content-Length` JSON-RPC 真实主循环。

### 2. 统一 MIR 单中端 + 线性扫描寄存器分配 + 安全原生运行时 v3
- **零解释器依赖 MIR 与 4 遍优化**（[灵语中间表示.ling](bootstrap/灵语中间表示.ling) + [灵语机器码基元.ling](bootstrap/灵语机器码基元.ling)）：
  - 统一降级多文件 `引入`、`实现` 方法脱糖、ADT 构造与解构、泛型单态化、`?.`/`??` 空安全、无 SEH 线程局部错误槽异常展开与原生并发原语。
  - 4 遍优化：跨块常量/复制传播、CSE + 多轮 DCE、小叶子函数内联、含循环回边扩展的 **Linear Scan 物理寄存器分配**（Win64 callee-saved `r12`..`r15`/`rsi`/`rdi`）。
- **Stage-7 v3 原生 PE32+ 后端与安全运行时**（[灵语Stage7全自举编译器.ling](bootstrap/灵语Stage7全自举编译器.ling)）：
  - 27 路 Win32/CRT PE32+ IAT 原生导出 + **作用域 Arena 默认回收 + `alloc_set` 地址表校验安全 GC**（30,000 轮循环压测活跃对象回落零崩溃）+ **无 SEH TLS 异常槽**（零 `longjmp` SEH 崩溃）+ **Win32 原生多线程与安全通道**。

### 3. 单轨三阶段不动点原生驱动 & `--selfhost` 主入口接管
- **0%-Rust 单轨原生主驱动**（[灵语脱壳主驱动.ling](bootstrap/灵语脱壳主驱动.ling)）：内置 `version`/`check`/`fmt`/`dump-ir`/`build`，已验证 `Stage-1 → Stage-2 == Stage-3` 逐字节不动点（`SHA256(ling_native_s2.exe) == SHA256(ling_native_s3.exe)`），同时保留 72KB `Stage-B == Stage-C` 快速回归不动点。
- **主 CLI 与 VS Code 一键切换自举**：
  - `ling --selfhost check|fmt|doc|gen|dump-ir|eval|build|lsp|dap|serve`（或环境变量 `LING_SELFHOST=1`）直调纯 `.ling` 自举引擎；
  - `ling build <文件> --backend stage7` 直调纯 `.ling` MIR+RegAlloc 零链接器原生后端；
  - VS Code 插件（`editors/vscode-ling` v0.9.0）新增 `ling.useSelfhostLsp` 与 `ling.useSelfhostDap`。

### 4. 跨平台多后端（Linux ELF64 + WebAssembly 1.0）与 Playground v0.9
- **Linux x86-64 ELF64 零链接器后端**（[灵语ELF后端.ling](bootstrap/灵语ELF后端.ling)）：消费统一 MIR，支持 System V AMD64 ABI 与 Linux `syscall`（`sys_write`/`sys_exit` 等），直出标准静态 ELF64 可执行文件。
- **WebAssembly 1.0 纯 `.ling` 二进制编码器**（[灵语WASM后端.ling](bootstrap/灵语WASM后端.ling)）：消费统一 MIR，手写 LEB128/SLEB128 与全部 Section 编码，经 Node.js `WebAssembly.validate()` 与 `WebAssembly.instantiate()` 实跑递归/循环/浮点/线性内存验真。
- **Playground v0.9**（[playground/index.html](playground/index.html)）：`crates/ling-wasm` 新增导出 `ling_wasm_dump_ir`，重编 `playground/ling_wasm.wasm`，升级中文 MIR 视图与 v0.9 综合示例。

### 5. 13 大纯 `.ling` 标准库：原生 WinSock2/WinHTTP 网络、AI 编排与零改语法自进化引擎
- 原有 10 大库：`数学库`、`集合库`、`文本库`、`系统库`、`数据表`、`窗口库`、`结构解析`、`知识库`、`关系数据库`、`模型协议`。
- **新增 3 大原生底座与自进化标准库（`stdlib/`）**：
  - [标准/网络库](stdlib/网络库.ling)：FFI 封装 `ws2_32.dll` 真实并发 TCP 监听与 `winhttp.dll` 原生 HTTPS/SSE 客户端，并已接入 [灵语服务与CLI.ling](bootstrap/灵语服务与CLI.ling) 实现真实本地 TCP HTTP 服务。
  - [标准/人工智能库](stdlib/人工智能库.ling)：纯 `.ling` 组合网络库 + SAP + RAG + MCP，实现多模型容灾降级重试、SSE 流式聚合、缓存、Trace 与离线 `--mock` 注入。
  - [标准/自进化引擎](stdlib/自进化引擎.ling)：零语法改动实现「失败诊断/评测低分采样 → 候选补丁生成 → 隔离沙盒校验（词法+语义+格式化+单测+评测+bootstrap 不动点守门）→ 达标采纳 / 坏补丁自动回滚」完整闭环。

## 快速开始

```bash
# 1. 查看版本与体验 --selfhost 纯 .ling 自举工具链
ling --version
ling --selfhost check examples/18_v07方法泛型代数枚举与并发.ling
ling --selfhost dump-ir examples/19_s7_sample.ling
ling build examples/19_s7_sample.ling --backend stage7 -o dist/cli_stage7_sample.exe

# 2. 体验 Stage-7 v3（MIR 寄存器分配 + 安全 GC + 无 SEH 异常 + Win32 并发 + 三阶段不动点）
ling test bootstrap/灵语Stage7全自举编译器.ling

# 3. 体验跨平台 Linux ELF64 与 WebAssembly 1.0 纯 .ling 原生后端
ling test bootstrap/灵语ELF后端.ling
ling test bootstrap/灵语WASM后端.ling

# 4. 体验纯 .ling WinSock2/WinHTTP 原生网络、AI 编排、真实 TCP 服务与自进化闭环
ling test stdlib/网络库.ling
ling test stdlib/人工智能库.ling
ling test stdlib/自进化引擎.ling
ling test bootstrap/灵语服务与CLI.ling
```

## 开源协议

[Apache-2.0](LICENSE)
