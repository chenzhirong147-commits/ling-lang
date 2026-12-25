# 灵语（Ling）v0.8

> **专为中文开发者设计的纯中文强类型原生 AI 与通用编程语言（已完成 Stage-7 v2 全能力原生编译与 `Stage-A → Stage-B == Stage-C` 逐字节不动点自举，全栈编译器 / MIR / 10 大标准库 / 工程工具链 100% 纯 `.ling` 重写落地！）**  
> 彻底纯中文语法（39 个精简中文关键字 + 104 个纯中文内置原语 + 10 大纯 `.ling` 自举标准库 + 零键盘切换）+ 结构体/枚举方法（`实现` + `自身`）+ 泛型与代数枚举解构匹配（`结果《值，错》`）+ 原生多线程任务与安全通道（`启动任务`/`创建通道`）+ 作用域零泄漏 GC 与包管理器 + DAP/LSP/HTTP 服务/文档/SDK/评测压测 + **7 阶段全能力纯 `.ling` 自举编译器（含 72KB 0%-Rust `Stage-B == Stage-C` 不动点 Windows x64 原生编译器）**。
>
> 📖 **完整学习文档**：[《灵语语法手册与学习指南》](docs/语法手册.md) · [真 WASM 在线编译器 Playground](playground/index.html)

## 核心进化与全栈纯 `.ling` 重写总览（v0.8）

### 1. Stage-7 v2 全能力原生编译器 & 真·三阶段字节级不动点自举（`bootstrap/`）
- **0%-Rust / 0%-Cranelift / 0%-链接器全能力原生 PE32+ 后端**（[灵语Stage7全自举编译器.ling](bootstrap/灵语Stage7全自举编译器.ling)）：
  - **IEEE-754 64 位原生浮点（`小数`）**：SSE2 `addsd`/`subsd`/`mulsd`/`divsd`/`ucomisd`/`cvtsi2sd`/`cvttsd2si`、负号翻转与 `sprintf` 格式化。
  - **原生动态堆文本**：自动内嵌纯 `.ling` 运行时，支持 `文本 ＋ 文本`、`文本 ＝＝/！＝ 文本`、`文本切片`、`文本包含`、`转文本`/`整转文`/`浮点转文` 与 `.rdata` 去重常量池。
  - **原生开放寻址哈希映射（`映射《》`）**：FNV-1a 哈希、线性探测、2 倍自动扩容重哈希，`映射 ｛ 键：值 ｝`、`图【键】`读写、`长度`、`映射含键`、`映射删键`。
  - **一等环境捕获闭包**：自由变量自动分析、堆环境对象 `[code_ptr, env_ptr]`、高阶传递、嵌套闭包与闭包内状态修改。
  - **动态扩容列表与完整控制流**：`[len, cap, data_ptr]` + `追加` 自动 `realloc`、`遍历 项 在 列表`、`匹配`、堆结构体与 18 路 Win32/CRT PE32+ IAT 原生 FFI。
- **Ken Thompson 三阶段字节级不动点自举闭环**（[灵语自举内核.ling](bootstrap/灵语自举内核.ling)）：
  - **Stage-A**：宿主构建 `dist/ling_stage7_compiler.exe`（0% Rust / 0% Cranelift）。
  - **Stage-B**：`dist/ling_stage7_compiler.exe` 脱壳编译自身 66KB / 57 个函数源码 → `dist/ling_stageB_compiler.exe`（72,704 字节）。
  - **Stage-C**：`dist/ling_stageB_compiler.exe` 再次脱壳编译自身源码 → `dist/ling_stageC_compiler.exe`（72,704 字节）。
  - **逐字节不动点证明**：`SHA256(Stage-B) == SHA256(Stage-C)` 100% 逐字节完全一致，并已集成至 `ling test bootstrap/灵语Stage7全自举编译器.ling` 自动化验收（`S7-4`）。

### 2. 纯 `.ling` 自举编译器全栈与 MIR 优化器（`bootstrap/`，共 17 个纯 `.ling` 模块）
- **Stage-1 ~ Stage-5 同步 v0.7/v0.8 全特性**：纯 `.ling` 词法器、语法器、并发隔离格式化器、并发隔离类型检查器、支持方法/泛型/ADT 解构/并发通道/GC 的元自举解释器（直接跑通 `examples/18`）、32+ 中文字节码虚拟机与 Stage-6 原生 JIT/PE32+/`.lingc`。
- **纯 `.ling` 三地址 CFG MIR 与优化器**（[灵语中间表示.ling](bootstrap/灵语中间表示.ling)）：替代 `ling-mir`，实现基本块划分、常量折叠/传播、代数化简、不可达代码裁剪、死临时变量消除（DCE）与中文 MIR 打印。
- **全套开发者工程工具链 100% 纯 `.ling` 重写**：
  - [灵语文档生成器.ling](bootstrap/灵语文档生成器.ling)（替代 `doc_gen.rs`：提取 `###` 注释生成 Markdown & HTML 文档）
  - [灵语SDK生成器.ling](bootstrap/灵语SDK生成器.ling)（替代 `sdk_gen.rs`：生成强类型 Python Pydantic v2 & TypeScript Zod SDK）
  - [灵语包管理器.ling](bootstrap/灵语包管理器.ling)（替代 `manifest.rs` + `pkg.rs`：`ling.toml`/`ling.lock` 往返、128 位 FNV-1a 校验和、路径穿越防御）
  - [灵语评测与压测.ling](bootstrap/灵语评测与压测.ling)（替代 `eval.rs` + `bench.rs`：JSONL 批量打分评测 + FFI `QueryPerformanceCounter` 亚微秒 P50/P95/P99 压测）
  - [灵语语言服务器.ling](bootstrap/灵语语言服务器.ling)（替代 `lsp.rs`：JSON-RPC 2.0 诊断、补全、定义、引用、词元级安全重命名、格式化与 E0010 一键 Quick-Fix）
  - [灵语调试器.ling](bootstrap/灵语调试器.ling)（替代 `dap.rs`：DAP 断点暂停、单步步过、调用栈、局部变量面板与即时表达式求值）
  - [灵语服务与CLI.ling](bootstrap/灵语服务与CLI.ling)（替代 `serve.rs` + `repl.rs` + `main.rs`：HTTP/1.1 & OpenAI `/v1/chat/completions` 路由、Bearer 鉴权与缓存、REPL 会话状态机、统一自举 CLI 调度器）

### 3. 10 大纯 `.ling` 自举标准库（`stdlib/`）
- 原有 6 大库：`标准/数学库`、`标准/集合库`、`标准/文本库`、`标准/系统库`、`标准/数据表`、`标准/窗口库`（Win32 FFI 原生桌面窗口）。
- 新增 4 大核心运行时纯 `.ling` 重写库：
  - [标准/结构解析](stdlib/结构解析.ling)（替代 `ling-sap`：剥离 `<think>`、代码围栏与中文破损 JSON 5 级自愈、纯 `.ling` JSON 解析器、流式部分解析与 Schema 对齐）
  - [标准/知识库](stdlib/知识库.ling)（替代 `ling-rt/src/rag.rs`：滑动分块、128 维中文单字+二元组 L2 归一化向量、余弦相似度与 Top-K 标签过滤检索）
  - [标准/关系数据库](stdlib/关系数据库.ling)（替代 `ling-rt/src/db.rs`：完整纯 `.ling` SQL 引擎，支持 `CREATE/DROP/INSERT(?)/SELECT(WHERE/LIKE/ORDER BY/LIMIT/COUNT/SUM/AVG/MAX/MIN)/UPDATE/DELETE` 与持久化）
  - [标准/模型协议](stdlib/模型协议.ling)（替代 `ling-rt/src/mcp.rs`：MCP JSON-RPC 2.0 `Content-Length` 编解码、客户端请求构造与本地工具服务端路由）

## 快速开始

```bash
# 1. 创建纯中文新项目 / 添加依赖包 / 静态检查
ling init my_ai_app
ling add 几何包 ./vendor/geo
ling check

# 2. 体验 v0.7/v0.8 结构体方法、泛型、代数枚举解构匹配、多线程通道与 GC
ling test examples/18_v07方法泛型代数枚举与并发.ling
ling doc examples/18_v07方法泛型代数枚举与并发.ling -o dist/api.md
ling bench examples/18_v07方法泛型代数枚举与并发.ling --entry 建矩形 --arg 3.0 --arg 4.0 -n 500

# 3. 体验 Stage-7 v2 全特性原生编译 + 真·三阶段字节级不动点自举（0% Rust / 0% Cranelift）
ling test bootstrap/灵语Stage7全自举编译器.ling
.\dist\灵语Stage7全特性闭环.exe
.\dist\ling_stageC_compiler.exe examples/19_s7_sample.ling dist/s7_stageC_sample.exe
.\dist\s7_stageC_sample.exe

# 4. 运行纯 .ling MIR 优化器、4 大新增运行时库与全套自举工具链测试
ling test bootstrap/灵语中间表示.ling
ling test stdlib/结构解析.ling
ling test stdlib/知识库.ling
ling test stdlib/关系数据库.ling
ling test stdlib/模型协议.ling
ling test bootstrap/灵语服务与CLI.ling
```

## 开源协议

[Apache-2.0](LICENSE)
