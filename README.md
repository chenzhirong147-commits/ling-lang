# 灵语（Ling）v3.0（100% 0%-Rust 纯灵语全栈自举）

> **专为中文开发者设计的纯中文强类型原生 AI 与通用编程语言（已完成 v3.0 彻底去 Rust 全栈脱壳：单一 0%-Rust 原生 `ling` 主程序、33 项 `E20xx` 语义检查 100% 对齐、Stage-7 `WINDOWS_GUI/CONSOLE` 双子系统、纯 `.ling` `--mock`/`--trace`/`--stream`/`--cache`/`--cors` 运行时、跨平台 `--fast` 缓存直跑、纯灵语跨平台发行打包器、0%-Rust Playground 与自举种子链 CI/Release！）**  
> 彻底纯中文语法（39 个精简中文关键字 + 125 个纯中文内置原语 + 24 个纯 `.ling` 自举标准库 + 零键盘切换）+ `接口`（Trait 与默认方法）+ `公开`/`私有` 模块与方法可见性 + 结构体/枚举方法（`实现` + `自身`）+ 泛型接口约束与代数枚举解构/守卫匹配 + 一等函数类型与闭包 + 原生多线程任务/`并行 遍历`/安全通道/多路复用 `选择` 与 `限时接收` + 精确根栈 Mark-Sweep & Arena GC + 跨函数异常栈展开 + 原生 AI `任务` + 增量编译缓存（`.ling_cache`）+ 私有/公共包注册中心（`ling registry serve` / `ling publish` / `ling search`）+ 真步进 DAP / 完整 IDE LSP（含 `documentSymbol` 层级大纲与 `signatureHelp` 实时签名提示）+ 跨平台 Win64 PE32+ / Linux ELF64 / macOS & Linux ARM64 / WebAssembly 1.0 原生后端。
>
> 📖 **完整学习文档**：[《灵语语法手册与学习指南》](docs/语法手册.md) · [0%-Rust 纯灵语全功能 WASM 在线编译器 Playground](playground/index.html)

## 核心里程碑（v3.2.0 · 三平台 AI/TLS/SQLite/RAG/MCP 真平权 + 原生 `tool_calls` 智能体 + `ling serve --mcp` + 双轨标点 + 安全 JSON + 模块化 Stage-7）

### -2. v3.2 Phase 4 跨平台生产补齐 + Phase 3 AI 智能体与 MCP + Phase 2 开发体验 + Phase 1 清债与地基
- **Linux x86-64 / macOS ARM64 / Linux ARM64 生产运行时真平权（Phase 4）**：[bootstrap/灵语跨平台运行时扩展.ling](bootstrap/灵语跨平台运行时扩展.ling)、[bootstrap/灵语ELF后端.ling](bootstrap/灵语ELF后端.ling) 与 [bootstrap/灵语ARM64后端.ling](bootstrap/灵语ARM64后端.ling) 统一补齐零 shell 注入 POSIX 管道子进程捕获（`pipe`/`fork`/`dup2`/`execve`/`wait4`）、真实 TLS 1.3 HTTPS/HTTP 客户端（`网络请求`/`网络获取`/`网络提交`）、原生 OpenAI/DeepSeek/Ollama `调模型` 与 MCP 客户端（HTTP/HTTPS + POSIX Stdio）、参数化防注入 SQLite 引擎（`:memory:` 生命周期隔离 + `sqlite3` 主通道与 `python3` stdlib 兜底）、纯进程内 128 维中文单字+Bigram 向量 RAG（与 Stage-7 算法/精度 100% 一致）、ARM64 动态扩容哈希映射与 `envp`/XNU Carry 标志精确对齐、POSIX 套接字 FFI 桥接及 `__LING_EOF__` 行读协议，实现旗舰应用 [apps/本地知识库助手](apps/本地知识库助手/主程序.ling) 与 [examples/28_跨平台AI全栈运行时.ling](examples/28_跨平台AI全栈运行时.ling) 在 Win64 / Linux / macOS 三平台 100% 真平权与三平台 CI 端到端回归。
- **原生 `tool_calls` 自主 ReAct 智能体循环（[stdlib/智能体库.ling](stdlib/智能体库.ling)）**：提供 OpenAI / DeepSeek / Ollama 兼容的 `tools` + `tool_calls` 多轮自主循环（`创建智能体` / `注册工具` / `挂载远程MCP工具` / `运行智能体`），支持单轮多工具派发、工具异常捕获回灌模型自愈、最大步数防死循环护栏与离线模拟序列三引擎 `--diff` 验收；同步修复 MIR 中 `环境("...")` 未降级到 `取环境变量` 的跨后端缺陷。
- **开箱即用 MCP 服务端（`ling serve <文件> --mcp [--stdio | -p 8080]`）**：[bootstrap/灵语服务与CLI.ling](bootstrap/灵语服务与CLI.ling) 与 [bootstrap/灵语全量自举驱动.ling](bootstrap/灵语全量自举驱动.ling) 新增标准 MCP JSON-RPC 2.0 服务端（`initialize` / `notifications/initialized` / `ping` / `tools/list` / `tools/call`），自动从当前文件顶层函数与 `###` 文档注释生成 `inputSchema`，支持 `--stdio` 零噪声直连 Claude Desktop / Cursor / Antigravity 及 HTTP `POST /mcp` + `GET /mcp/tools` 双传输；同步修复 Stage-7 重复 `__rt_输入` 导致的管道 EOF 死循环与缓冲未刷新问题。
- **旗舰零依赖实战应用（[apps/本地知识库助手](apps/本地知识库助手/README.md)）**：[主程序.ling](apps/本地知识库助手/主程序.ling) 完整整合本地持久化 SQLite（`winsqlite3.dll`）+ 128 维中文向量 RAG + 多轮 `tool_calls` ReAct 智能体 + MCP 工具服务，可直编为 **336 KB 零依赖单文件原生 `.exe`**，且三引擎 `--diff` 100% 逐字节一致。
- **双轨标点「宽进严出」（中英文无感输入 + `ling fmt` 全角规范化输出）**：[bootstrap/灵语词法器.ling](bootstrap/灵语词法器.ling)、[bootstrap/灵语AST解析器.ling](bootstrap/灵语AST解析器.ling) 与 [bootstrap/灵语语法器.ling](bootstrap/灵语语法器.ling) 全面放行英文半角标点与字符串（`(){}[]:,;.?!"<>|`、`"""..."""`、`//`/`///`、`->`、`..`/`..=`、`?.`/`??`、`||`、`&&`、`==`/`!=`/`<=`/`>=`），取消编译阻断 `E0010`；[bootstrap/灵语静态审查器.ling](bootstrap/灵语静态审查器.ling) 与 [bootstrap/灵语语言服务器.ling](bootstrap/灵语语言服务器.ling) 改为非阻断式风格提示 `W303` 并保留一键 Quick-Fix，配合 `ling fmt` 100% 幂等规范化输出为标准全角中文风格。
- **跨三引擎安全嵌套 JSON 路径与强类型取值原语（7 大原语）**：在类型检查器、解释器、字节码 VM、MIR、Stage-7 原生运行时与跨平台 ELF64/ARM64 运行时统一实现 `JSON取路径`、`JSON有路径`、`JSON取文本`、`JSON取整数`、`JSON取小数`、`JSON取布尔`、`JSON取列表`（支持 `a.b[0].c` / `a.b.0.c` 混合路径、`\uXXXX` Unicode 解转义、缺键/`null`/非法数值安全默认值兜底及 `tool_calls` 嵌套对象数组零崩溃遍历，见 [examples/27_双轨标点与安全JSON路径.ling](examples/27_双轨标点与安全JSON路径.ling)）。
- **Stage-7 519 KB 巨石拆分为 6 个高内聚子模块**：将原单文件解耦为 [灵语Stage7机器码与PE.ling](bootstrap/灵语Stage7机器码与PE.ling)（23 KB）、[灵语Stage7基础运行时.ling](bootstrap/灵语Stage7基础运行时.ling)（117 KB）、[灵语Stage7扩展运行时.ling](bootstrap/灵语Stage7扩展运行时.ling)（122 KB）、[灵语Stage7AST编译器.ling](bootstrap/灵语Stage7AST编译器.ling)（107 KB）、[灵语Stage7MIR后端.ling](bootstrap/灵语Stage7MIR后端.ling)（100 KB）与轻量公开门面 [灵语Stage7全自举编译器.ling](bootstrap/灵语Stage7全自举编译器.ling)（52 KB，瘦身 90%），保持三阶段字节级不动点 100% 通过。
- **三引擎差分一致性测试（`ling test --diff`）与跨引擎语义对齐**：新增 `ling test <文件> --diff`，自动在「解释器 / 字节码 VM / 原生机器码」三套引擎上同步运行全部测试块与 `主()` 并逐字节比对标准输出（见 [examples/26_三引擎差分一致性验收.ling](examples/26_三引擎差分一致性验收.ling)）；同步修复三大原生后端（Stage-7 / ELF64 / ARM64）中 `文本 < <= > >=` 退化为指针比较与 `捕获 错` 后 `转文本(错)` 输出地址数字的语义漂移。
- **原生直编测试模式（`ling test --native`）**：[bootstrap/灵语全量自举驱动.ling](bootstrap/灵语全量自举驱动.ling) 与 [bootstrap/灵语中间表示.ling](bootstrap/灵语中间表示.ling) 新增原生 `断言` 降级与 `--native`/`-n`（支持 `-k`/`--filter` 过滤与 `.ling_cache` 增量缓存），突破解释器 50 万步上限，支持在 Win64 / Linux / macOS 秒级直编实跑 `灵语中间表示`（7/7）、`灵语WASM后端`（7/7）、`灵语ELF后端`（6/6）、`灵语ARM64后端`（5/5）等重型自举测试套件。
- **全栈元组与多值解构**：词法/AST/语法/类型检查/解释器/VM/MIR/全平台原生后端统一支持元组字面量与类型 `（整数，文本）`、数字字段访问 `对。0`/`对。1`、嵌套解构 `（号，（名，分））＝ ...`、通配符 `_`、同步交换 `（甲，乙）＝ （乙，甲）`、常量解构 `常量 （甲，乙）＝ ...`、列表解构 `【一，二】＝ ...` 与 `遍历 （键，值） 在 列表` 解构循环（见 [examples/25_元组解构与原生测试.ling](examples/25_元组解构与原生测试.ling)）。
- **闭包精确类型传播与作用域 Arena 逃逸保护**：修复 MIR 中闭包形参/返回类型退化及 `调闭包` 硬编码返回 `整数` 导致的跨容器崩溃（`ARM64-5` 原生实跑通过）；[bootstrap/灵语Stage7全自举编译器.ling](bootstrap/灵语Stage7全自举编译器.ling) 新增 `提升对象`/`逃逸保留` 递归降深原语，并使 `离开作用域` 自动保护 `保活根` 及其可达子堆块，杜绝作用域退出 UAF。

### -1. v3.0 100% 0%-Rust 全栈脱壳闭环
- **全量语义检查与原生 GUI 子系统对齐**：[bootstrap/灵语类型检查器.ling](bootstrap/灵语类型检查器.ling) 补齐全部 33 项 `E20xx` 语义检查（`examples/` + `stdlib/` + `bootstrap/` 78 文件 0 错误吃狗粮通过）；[bootstrap/灵语Stage7全自举编译器.ling](bootstrap/灵语Stage7全自举编译器.ling) 新增 `--gui`（PE32+ `WINDOWS_GUI=2` 无黑框）与 `--console`（`CONSOLE=3`）子系统切换，彻底告别 `libling_rt.a` 与 `rust-lld`。
- **纯 `.ling` AI 运行时全参数打通**：[bootstrap/灵语解释器.ling](bootstrap/灵语解释器.ling)、[bootstrap/灵语服务与CLI.ling](bootstrap/灵语服务与CLI.ling) 与 [bootstrap/灵语全量自举驱动.ling](bootstrap/灵语全量自举驱动.ling) 完整支持 `--mock`（结构化 Schema 确定性合成）、`--trace`、`--stream`、`--cache`、真实 Chunked SSE 与 `--cors`，以及跨平台 `--fast` 自动原生后端缓存直跑。
- **单一 0%-Rust 主程序 + 四大平台自举种子 + 三平台 CI/Release**：`ling` 直接由三阶段字节级不动点自举的 0%-Rust 原生驱动交付；[bootstrap/seed/](bootstrap/seed/) 已内置 **Windows x64 PE32+ (`ling_win64.exe`)、Linux x86-64 ELF64 (`ling_linux_x64`)、macOS Apple Silicon ARM64 Mach-O (`ling_macos_arm64`) 与 Linux AArch64 ELF64 (`ling_linux_arm64`)** 四大零依赖自举种子；VS Code 扩展（v3.0.0）直连 `ling lsp` / `ling debug`；[bootstrap/灵语构建打包器.ling](bootstrap/灵语构建打包器.ling) 与 [scripts/install.sh](scripts/install.sh) 全程零 Rust 依赖，CI/Release 全面覆盖 Win64 / Linux x64 / macOS ARM64 三平台自动化自举与打包。

### 0. v2.3 语言核心跃升与全栈自举 100% 对齐
- **接口（Trait）与泛型约束**：支持 `接口 可评分 ｛ 函数 取分数（自身）-》 整数 ... ｝`（含默认方法继承）、`实现 接口 为 结构` 与泛型接口约束 `《项：可评分》`（编译期 E2040/E2041/E2042 精确校验）。
- **模块可见性与函数类型**：支持 `公开` / `私有` 顶层声明可见性控制（跨模块私有访问触发 E2045），以及一等函数类型 `函数（整数）-》 整数` 与带参数/返回类型标注的代码块闭包。
- **模式匹配、并发多路选择与表达式增强**：支持匹配或模式（`1 、 2`）、匹配守卫（`若 条件`）、并发多路复用 `选择 ｛ 接收（通道）作为 变量 -》 ... / 超时（毫秒）-》 ... / 已关闭 -》 ... / 默认 -》 ... ｝` 与 `限时接收`/`选择通道` 原语、闭区间（`1。。＝5`）、幂运算（`××`）、全套按位运算符（`＆`/`｜`/`＾`/`～`）及 14 个位运算与字节集原语（总内置原语达 **125 个**）。
- **Rust + 自举双栈完全对齐**：词法器、AST 解析器、类型检查器、解释器、字节码虚拟机、MIR、Stage-7 原生编译器、格式化器、文档生成器、LSP/DAP 与 VS Code 语法插件全栈同步支持 v2.3。

### 1. 默认全栈自举主路径与全仓工具链（`bootstrap/`，26 个纯 `.ling` 模块）
- **默认自举优先**：`ling check|fmt|doc|gen|dump-ast|dump-ir|init|add|install|remove|pkg|eval|bench|lsp|dap|repl|serve|build` 均**默认直连纯 `.ling` 自举引擎**（`--selfhost` 连同 `run`/`test` 切至纯 `.ling` 解释器，`--rust` / `LING_SELFHOST=0` 可按需回退 Rust）。
- **VS Code 插件默认自举**（[editors/vscode-ling](editors/vscode-ling/package.json) v2.3.0）：`ling.useSelfhostLsp` 与 `ling.useSelfhostDap` 默认启用跨平台（Win32 / POSIX libc）纯 `.ling` 语言服务器与真步进调试器。
- **纯 `.ling` 构建打包器**（[灵语构建打包器.ling](bootstrap/灵语构建打包器.ling)）：内置 RFC4648 Base64 编码器、WASM 离线 JS Bundle 打包器与发行清单生成器，取代 PowerShell 打包脚本。

### 2. Stage-7 v5 0%-Rust 全语言原生运行时 + 多模块独立二进制
- **Stage-7 v5 0%-Rust 运行时**（[灵语Stage7全自举编译器.ling](bootstrap/灵语Stage7全自举编译器.ling) + [灵语中间表示.ling](bootstrap/灵语中间表示.ling)）：
  - 完整支持 UTF-8 字符级 `长度`/`截取`、大小写转换、集合 `排序`/`去重`/`合并`/`删除`、映射 `所有键`/`所有值`/`合并`、高阶闭包 `过滤`/`变换`/`归约`/`任一`/`全部`、`唯一标识(UUID)`/`当前时间`/`随机数`/`输入`、原生 JSON `序列化`/`反序列化`、动态 FFI + RWX 回调蹦床、文件系统、多线程 `并行 遍历` 与原生 AI `任务` 直编译！
  - [灵语全功能原生入口.ling](bootstrap/灵语全功能原生入口.ling) 跨模块引入 `标准/文本库` + `标准/数学库`，经 Stage-7 直接编译为 116 KB 0%-Rust 独立可执行文件并实跑通过。

### 3. 0%-Rust 多文件脱壳主驱动 & 三阶段字节级不动点
- **0%-Rust 独立脱壳主驱动 v2.0**（[灵语脱壳主驱动.ling](bootstrap/灵语脱壳主驱动.ling)）：支持递归多文件 `引入` 展开、顶层 `常量` 折叠与完整 `build`/`run`/`test`/`bench`/`check`/`fmt`/`doc`/`gen`/`pkg`/`init`/`dump-ir`/`version` 子命令，`Stage-1 → Stage-2 == Stage-3` 逐字节 SHA256 100% 一致。

### 4. 0%-Rust 纯灵语全功能 WASM 游乐场（143 KB 内置沙盒执行引擎，零后端离线直跑）
- **6 大接口全自举**（[playground/ling_selfhost_checker.wasm](playground/ling_selfhost_checker.wasm) + [playground/index.html](playground/index.html)）：由纯 `.ling` [灵语WASM后端.ling](bootstrap/灵语WASM后端.ling) + [灵语WASM沙盒执行器.ling](bootstrap/灵语WASM沙盒执行器.ling) 直接编出，完整实现 `ling_wasm_version`、`ling_wasm_check`（词法/E0010/E2020/E2029）、`ling_wasm_dump_ir`、`ling_wasm_fmt`、`ling_wasm_sap_parse`（5 阶段中文容错修复）与 **`ling_wasm_run`（浏览器内一键实时执行：递归/闭包/结构体与接口默认方法/ADT 模式匹配/文本插值/异常捕获/Mock AI 任务/内置 RAG/测试块运行器 + 防死循环安全护栏）**，浏览器离线双击 `file://` 即可编写并运行灵语代码。

### 5. 五大原生后端全堆运行时（PE32+ / ELF64 / ARM64 Mach-O & ELF64 / WASM 1.0）
- **WASM 1.0 v2**（[灵语WASM后端.ling](bootstrap/灵语WASM后端.ling)）：线性内存堆 + 结构体/列表/哈希映射/ADT 枚举解构/闭包 `call_indirect` + Mark-Sweep 空闲链表复用 GC + 异常捕获。
- **Linux x86-64 ELF64 v2**（[灵语ELF后端.ling](bootstrap/灵语ELF后端.ling)）：零 glibc `sys_mmap` 堆 + 哈希映射 + ADT 解构 + Mark-Sweep 复用 GC + `sys_sched_yield`/`sys_clone` 并发通道。
- **ARM64 (AArch64) 原生后端**（[灵语ARM64后端.ling](bootstrap/灵语ARM64后端.ling)）：100% 纯 `.ling` ARMv8-A 机器码编码器，直出合法 **macOS Apple Silicon Mach-O 64** 与 **Linux AArch64 ELF64** 原生二进制。

### 6. 24 个跨平台纯 `.ling` 标准库（`stdlib/`）
- **核心与数据**：`数学库`、`集合库`、`文本库`、`正则库`（PikeVM 线性时间防灾难回溯）、`结构解析`（递归 JSON 编解码 + 5 阶段 SAP）、`数据表`、`关系数据库`。
- **工程、Web、高可用与包生态（v2.3 新增 9 大模块）**：`加密编码库`（纯 `.ling` SHA-256 / HMAC-SHA256 / HS256 JWT / CRC32 / Base64 & Base64URL / Hex / URL 编解码）、`时间库`（公历精确日历/ISO-8601/时区换算/日期加减）、`路径文件库`（跨平台路径规范化/Glob 通配/递归遍历）、`配置解析库`（RFC-4180 CSV / `.env` / INI / CLI 命令行参数解析）、`日志库`（基于 v2.3 `接口` 的分级结构化文本 & NDJSON 日志器）、`路由框架库`（纯 `.ling` HTTP/1.1 报文解析、参数/通配路由、洋葱中间件、CORS/Bearer 鉴权与 405 检测）、`模板渲染库`（变量插值、管道过滤器、嵌套条件/循环、HTML 防 XSS 转义与 AI 提示词渲染）、`容错限流库`（令牌桶限流、三态熔断器、指数退避重试与 LRU+TTL 记忆缓存）、`包注册中心库`（纯 `.ling` REST 包发布/搜索/下载/SHA-256 校验与版本撤回引擎）。
- **系统、网络、GUI 与 AI**：`系统库`（Windows/Linux/macOS 跨平台 FFI）、`网络库`（WinSock2/WinHTTP + Linux/macOS POSIX/libcurl FFI）、`窗口库`、`纯灵语窗口库`（Win32 + Linux GTK3/macOS AppKit FFI）、`知识库`、`模型协议`、`人工智能库`、`自进化引擎`。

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

# 3. 运行核心自举测试矩阵（支持 --native 原生直编秒级实跑与 -k 过滤）
ling test examples/25_元组解构与原生测试.ling --native -v
ling test bootstrap/灵语中间表示.ling --native
ling test bootstrap/灵语WASM后端.ling --native
ling test bootstrap/灵语ELF后端.ling --native
ling test bootstrap/灵语ARM64后端.ling --native
ling test bootstrap/灵语构建打包器.ling
```

## 开源协议

[Apache-2.0](LICENSE)
