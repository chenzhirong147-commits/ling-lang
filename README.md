# 灵语（Ling）v0.6

> **专为中文开发者设计的纯中文强类型原生 AI 与通用编程语言（已完成 6 阶段全链路自举！）**  
> 彻底纯中文语法（39 个精简中文关键字 + 94 个纯中文内置原语 + 6 大纯 `.ling` 自举标准库 + 零键盘切换）+ Cranelift 原生机器码 JIT/AOT（含 Windows 无黑框 `--gui`）+ 一等公民闭包 + 零 C 依赖 SQL 数据库 + 原生系统 DLL FFI 与 C 回调 + **纯 `.ling` 六阶段全自举编译器（词法 → 语法 → 格式化 → 类型检查 → 解释器 → 字节码虚拟机 → 原生 x86-64 JIT 与 1.5KB 零链接器 PE32+ `.exe` 生成器）**。
>
> 📖 **完整学习文档**：[《灵语 v0.6 语法手册与学习指南》](docs/语法手册.md) · [真 WASM 在线编译器 Playground](playground/index.html)

## 核心特性（v0.6.0）

- **彻底纯中文语法 + 一等公民闭包**：39 个极简中文保留字 + 强制纯中文标点（`｛｝` `（）` `【】` `：` `，` `。` `。。` `？` `？。` `？？` `-》` `“”` `《《》》` `『』`）；支持单表达式闭包 `函数（项）-》 项 × 2` 与多行代码块闭包 `函数（数）｛ ... ｝`（自动捕获外层自由变量），支持命名函数一等传参以及 `过滤`/`变换`/`归约`/`任一`/`全部` 高阶集合函数。
- **6 大纯 `.ling` 自举标准库（`引入 “标准/xxx”`）**：完全使用纯中文 `.ling` 编写，零外部包装：
  - `标准/数学库`（牛顿求平方根、欧几里得 GCD/LCM、质数、阶乘、FFI 三角/幂/对数）
  - `标准/集合库`（纯 `.ling` 闭包高阶操作、递归快排、去重、反转、区间生成）
  - `标准/文本库`（UTF-8 安全反转、分割、拼接、替换、填充）
  - `标准/系统库`（纯 `.ling` + FFI 直调 `kernel32`/`user32`/`shell32`：开机毫秒、进程号、计算机名、屏幕宽高、剪贴板、打开默认程序）
  - `标准/数据表`（纯 `.ling` 闭包查询/更新/删除/汇总 + JSON 落盘持久化）
  - `标准/窗口库`（100% 纯 `.ling` + FFI + `建回调` 直调 Win32 API 构造原生桌面应用）
- **六阶段纯 `.ling` 全自举编译器（`bootstrap/`）**：全仓 32/32 个 `.ling` 文件 0 语法/语义错误、100% 格式化幂等：
  - **Stage-1**：[灵语词法器.ling](bootstrap/灵语词法器.ling) & [灵语语法器.ling](bootstrap/灵语语法器.ling)（完整 39 关键字 + E0010 + 11 级表达式解析）
  - **Stage-2**：[灵语格式化器.ling](bootstrap/灵语格式化器.ling)（纯 `.ling` 符号归一化 + 4 空格块感知缩进）
  - **Stage-3**：[灵语类型检查器.ling](bootstrap/灵语类型检查器.ling)（两遍静态语义检查 + 跨文件 `引入`/`作为 别名` + 12 类诊断码）
  - **Stage-4**：[灵语解释器.ling](bootstrap/灵语解释器.ling)（扁平 AST 池 + O(1) 堆 + 实时 FFI，可直接在 `.ling` 中运行 Stage-1~3 与完整应用）
  - **Stage-5**：[灵语字节码虚拟机.ling](bootstrap/灵语字节码虚拟机.ling)（32+ 条纯中文字节码指令 + 中文反汇编器 + 栈式虚拟机）
  - **Stage-6**：[灵语原生后端.ling](bootstrap/灵语原生后端.ling)（**零 Rust / 零 Cranelift / 零链接器**：纯 `.ling` 直出 AMD64 x86-64 机器码、`VirtualAlloc` 原生 JIT、直接吐出 **1.5KB 独立 Windows PE32+ `.exe`**，以及 `.lingc` 全语言持久化字节码打包直跑）
- **原生 FFI、桌面 GUI 与零 C 依赖 SQL 引擎**：
  - **原生 FFI（12 个原语）**：`加载动态库`、`调动态库`、`调函数指针`、`分配内存`、`读/写内存整数/文本`、`建回调`（支持 16 参 + 浮点签名 + 16 路原生 C 回调跳板）。
  - **零 C 依赖 SQL 关系型数据库**：`开数据库`、`执行语句`、`查询语句`、`关数据库`（支持中文表/列名、参数化 `?`、`ORDER BY`/`LIMIT`/`LIKE`/聚合函数与 JSON 持久化）。
  - **原生 Windows 桌面 GUI & 异步执行**：`ling build --gui` 自动检测无黑框桌面模式，支持多行框、下拉框、列表框、剪贴板、文件选择框与线程安全 `异步执行`。
- **原生 AI 编排全家桶**：强类型 `任务` + 中文增强型 SAP 容错引擎（`ling-sap`）+ 限流多线程并发 `并行 遍历 ... 限流 N` + 内置 RAG 向量知识库（`分块`/`嵌入`/`相似度`/`建知识库`/`入库`/`检索`）+ 标准 MCP 客户端（stdio + Streamable HTTP/SSE）+ 一键 REST/OpenAI API 服务（`ling serve` 含多轮 `session_id` 持久化）。
- **工具链与在线体验**：真 Rust WASM 在线编译器（`playground/index.html`）、`ling gen --target python|ts` SDK 生成器、`ling lsp` 语言服务器与 VS Code 扩展（`editors/vscode-ling` v0.6.0）。

## 安装方式

### Windows
- 下载 Release 中的 `ling-v0.6.0-win64-lite.zip`（轻量极速版，含 `ling.exe`、`stdlib/`、`bootstrap/`、`docs/`、`examples/`、`playground/`）或 `ling-v0.6.0-win64-full.zip`（完整全能版，内置 `libling_rt.a` + `rust-lld` + Win32 GUI 静态库，免装 Rust 直接 `ling build`），解压后双击 `install.bat` 即可。
- 或从源码打包：`.\scripts\package-win64.ps1`

### macOS / Linux
```bash
bash scripts/install.sh
```

## 快速开始

```bash
# 1. 创建纯中文新项目 / 静态检查 / 交互终端
ling init my_ai_app
ling check
ling repl

# 2. 运行 6 大纯灵语标准库全家桶（含实时 Windows FFI）与 100% 纯 .ling 桌面计算器
ling test examples/17_纯灵语标准库全家桶验收.ling
ling build examples/13_纯灵语桌面计算器.ling -o dist/纯灵语桌面计算器.exe

# 3. 体验纯 .ling 六阶段自举编译器（从词法器到 1.5KB 零链接器原生 x86-64 EXE）
ling test bootstrap/灵语原生后端.ling
ling build bootstrap/灵语字节码虚拟机.ling --entry 虚拟机入口 -o dist/灵语字节码虚拟机.exe
.\dist\灵语字节码虚拟机.exe "汇编:stdlib/数学库.ling"

# 4. 运行 AI 编排、限流并发 RAG 与 MCP 示例
ling run examples/05_并行与外部工具.ling --trace --arg "订单 20261223999 外箱破损了"
ling test examples/11_v05并发RAG与MCP全特性.ling

# 5. 一键启动 REST + OpenAI 兼容 API 服务（含多轮 session_id 持久化与热重载）
ling serve examples/02_工单分类.ling --port 8080 --cache --watch --sessions-dir .ling-sessions

# 6. 生成 Python (Pydantic v2) 或 TypeScript (Zod) 强类型 SDK
ling gen examples/02_工单分类.ling --target python -o dist/ticket_sdk.py
ling gen examples/02_工单分类.ling --target ts -o dist/ticket_sdk.ts
```

## 开源协议

[Apache-2.0](LICENSE)
