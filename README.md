# 灵语（Ling）v3.5（100% 0%-Rust 纯灵语全栈自举）

> **专为中文开发者设计的纯中文强类型原生 AI 与通用编程语言（已完成 v3.5 `@派生` 编译期注解、语言级 `异步`/`等待` 与原生事件循环、DWARF v4 / MSF 7.00 PDB 源码级调试信息、XMM/NEON 浮点物理寄存器着色与 SIMD 向量加速、以及 Linux/macOS 动态链接 FFI 与跨平台桌面 GUI 全面平权！）**  
> 彻底纯中文语法（兼容 v3.2+ 双轨标点输入 + 精简中文关键字 + 130+ 纯中文内置原语 + 25 个纯 `.ling` 自举标准库）+ `@派生（相等，调试，克隆，序列化）` + `异步 函数`/`等待`/`异步全部`/`异步竞速` + `接口` / `动态 接口`（Trait Object 虚表动态派发）+ `公开`/`私有` 可见性 + 结构体/枚举方法（`实现` + `自身`）+ 泛型接口约束与代数枚举穷尽匹配 + 一等函数类型与闭包 + 原生多线程任务/`并行 遍历`/安全通道/`选择` + 精确根栈 Mark-Sweep & Arena GC + 带中文源行号的堆栈回溯（`取调用栈()` / `取异常调用栈()` / 顶层未捕获崩溃回溯）+ 原生源码级调试信息（`ling build --debug` / `-g`）+ 零链接器原生共享库导出（`ling build --lib` 直出 `.dll`/`.so`/`.dylib`/`.wasm` + C 结构体 ABI `.h` + `python-ctypes`/`go-cgo`/`.mjs`）+ SemVer 2.0 约束求解与多包工作区（`[workspace]`）+ 真步进 DAP / 完整 IDE LSP + 跨平台 Win64 PE32+ / Linux ELF64 / macOS & Linux ARM64 / WebAssembly 1.0 & WASI Preview 1 原生后端。
>
> 📖 **完整学习文档**：[《灵语语法手册与学习指南》](docs/语法手册.md) · [0%-Rust 纯灵语全功能 WASM 在线编译器 Playground](playground/index.html)

## 核心里程碑（v3.5.0 · `@派生` + `异步/等待` + DWARF/PDB + XMM/NEON SIMD + Linux/macOS 动态链接 FFI）

### -4. v3.5.0 语言表达力、原生性能与跨平台能力全面收口
- **编译期派生注解 `@派生（相等，调试，克隆，序列化）`（[examples/32_编译期派生注解.ling](examples/32_编译期派生注解.ling)）**：支持中英文双轨括号，编译期 AST 自动脱糖为 `等于`（递归深度比较）、`调试文本`、`克隆`（嵌套结构/列表/映射深拷贝）与 `转JSON` 方法，解释器 / 字节码 VM / 原生三引擎 `--diff` 100% 一致。
- **语言级 `异步 函数` / `等待` 与原生协作式事件循环（[examples/33_异步等待与事件循环.ling](examples/33_异步等待与事件循环.ling)）**：全链路打通 `异步 函数`、`异步 流程`、异步闭包、`等待`、`异步全部`、`异步竞速`、`协同让出`、`设为非阻塞` 与 `套接字轮询`（Win64 纤程 + `WSAPoll`、Linux `ctx_swap` + `epoll`、macOS ARM64 `kqueue`），并支持顶层 `常量 映射 ｛｝` 全局保活槽在三引擎透明共享。
- **原生二进制源码级调试信息（`ling build --debug` / `-g`）**：
  - Win64 PE32+（[bootstrap/灵语Stage7机器码与PE.ling](bootstrap/灵语Stage7机器码与PE.ling)）发射标准 `IMAGE_DEBUG_DIRECTORY`（CodeView RSDS）并同步产出 MSF 7.00 `.pdb`（7 流，含 `S_PUB32` 符号与 C13 `DEBUG_S_LINES`）与 `.sym` 映射；
  - Linux x86-64 / ARM64（[bootstrap/灵语ELF后端.ling](bootstrap/灵语ELF后端.ling)、[bootstrap/灵语ARM64后端.ling](bootstrap/灵语ARM64后端.ling)）发射标准 `.symtab` / `.strtab` 与 DWARF v4 `.debug_line` 源行号节。
- **浮点物理寄存器着色与 SIMD 向量加速（[examples/34_浮点着色与SIMD向量加速.ling](examples/34_浮点着色与SIMD向量加速.ling)）**：MIR 线性扫描着色扩展至 `XMM6..XMM15`（x86-64）与 `D8..D15`（ARM64），并在 Stage-7 / ELF64 / ARM64 中对 `向量点积` 与 RAG `相似度` 热循环发射原生 SSE2 128 位（`mulpd`/`addpd`/`unpckhpd`）与 ARM64 NEON 2D（`fmul.2d`/`fadd.2d`/`faddp.2d`）指令核。
- **Linux / macOS 按需动态链接 FFI 与跨平台桌面 GUI（[examples/35_跨平台动态链接与GUI结构.ling](examples/35_跨平台动态链接与GUI结构.ling)）**：ELF64 / ELF-ARM64 检测到动态库或 GUI 原语时自动切换 `ET_EXEC` + `PT_INTERP` + `GOT/PLT`（`dlopen`/`dlsym`/`dlclose` + `mprotect` 可执行回调蹦床），macOS ARM64 发射 `LC_DYLD_INFO_ONLY` + `__DATA,__got` + `__TEXT,__stubs` + 每页 SHA-256 签名，并补齐 [stdlib/窗口库.ling](stdlib/窗口库.ling) GTK3 / AppKit FFI 桥接；全套二进制结构由 [scripts/verify_binary_features.py](scripts/verify_binary_features.py) 7 项离线解析器自动验收。

### -3. v3.3 ~ v3.4 生产级编译器与多语言互操作跃迁
- **零链接器全平台原生共享库导出与多语言绑定（[bootstrap/灵语原生库导出.ling](bootstrap/灵语原生库导出.ling)、[examples/30_原生共享库导出.ling](examples/30_原生共享库导出.ling)）**：
  - `ling build <文件.ling> --lib [--backend stage7|elf64|macho-arm64|elf-arm64|wasm] [--header 路径] [--prefix 前缀]` 零外部链接器直出 Windows `.dll`（PE32+ Export Directory + Win64 C ABI 蹦床 + ASLR）、Linux x86-64 / ARM64 `.so`（ELF64 `ET_DYN` + SysV `.hash` + 9 节头）、macOS Apple Silicon `.dylib`（`MH_DYLIB` + ULEB128 Exports Trie + 每页 SHA-256 签名）及多函数 WASM 共享库（`.wasm` + 自动 ESM `.mjs` 胶水）。
  - 自动导出二进制兼容的 8 字节槽 C 结构体布局 `typedef struct` 至 `.h` 头文件，并新增 `ling gen --target python-ctypes` 与 `ling gen --target go-cgo` 一键生成开箱即用的 Python / Go 强类型 FFI 绑定代码。
- **MIR 编译器优化深化（[bootstrap/灵语中间表示.ling](bootstrap/灵语中间表示.ling)）**：
  - **Pass 0 调用图 Tree-Shaking**：从入口/导出符号根集合出发 BFS 裁剪全部不可达运行时与死函数（覆盖 Stage-7 / ELF64 / ARM64 / WASM），实测共享库与独立可执行文件体积骤降 **56%~98%**（`.dll`/`.so` 从 ~300 KB 降至 **17~21 KB**，旗舰知识库助手 `.exe` 从 336 KB 降至 **146 KB**），日常编译与自举提速 ~1.9×。
  - **Pass 1c/7 2 次幂强度削减与自然循环不变量外提（LICM）**：自动将 `x × 2^k` 强度削减为原生位左移 `左移(x, k)`，补全位运算/取模恒等化简，并将单前置头自然循环内的纯整数不变量自动外提至前置头。
- **三引擎统一中文源行号堆栈回溯与布尔文本化（[examples/31_堆栈回溯与布尔一致.ling](examples/31_堆栈回溯与布尔一致.ling)）**：
  - 新增零额外开销的 `取调用栈()` 与 `取异常调用栈()`（仅在模块使用异常/回溯时按需插桩），统一解释器 / 字节码 VM / Win64 Stage-7 / Linux ELF64 / macOS & Linux ARM64 输出精确函数名与 `.ling` 源码行号；顶层未捕获异常自动向 `stderr` 打印 `【未捕获异常】` + 完整中文调用栈并返回退出码 `1`。
  - 三引擎彻底统一 `转文本(布尔)` 与 `打印(布尔)` 输出 `"真"` / `"假"`；补齐 ELF64 与 ARM64 后端原生 `调函数指针` 间接调用机器码。
- **接口对象动态派发（`动态 接口`，[examples/29_接口对象动态派发.ling](examples/29_接口对象动态派发.ling)）**：支持异构类型装入同一集合（`动态 接口名【】`）并经胖指针虚表（vtable）在三引擎零误差动态派发。
- **WASM Playground 双轨标点同步与通用 WASI Preview 1（[bootstrap/灵语WASM后端.ling](bootstrap/灵语WASM后端.ling)）**：移除在线 WASM 检查器旧版 `E0010` 英文标点误报，同步 v3.4 双轨语法；新增 `--backend wasi` 将任意含递归/`打印` 的灵语程序编译为标准 `wasi_snapshot_preview1.fd_write` + `_start` WASI 模块。
- **包管理器 SemVer 2.0 约束求解与多包工作区（[bootstrap/灵语包管理器.ling](bootstrap/灵语包管理器.ling)）**：支持 `^` / `~` / `>=` / `<` / 通配符区间约束解析、多依赖交集最高版本求解与精确冲突诊断；支持 `[workspace]` / `[工作区]` 多包清单、循环依赖检测与 `ling install` / `ling pkg workspace` 统一锁定安装。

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
