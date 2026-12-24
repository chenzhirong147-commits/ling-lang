# 灵语（Ling）v0.7

> **专为中文开发者设计的纯中文强类型原生 AI 与通用编程语言（已完成 7 阶段全链路自举，0%-Rust 独立原生编译器落地！）**  
> 彻底纯中文语法（39 个精简中文关键字 + 104 个纯中文内置原语 + 6 大纯 `.ling` 自举标准库 + 零键盘切换）+ 结构体/枚举方法（`实现` + `自身`）+ 泛型与代数枚举解构匹配（`结果《值，错》`）+ 原生多线程任务与安全通道（`启动任务`/`创建通道`）+ 作用域零泄漏 GC 与包管理器（`ling add`/`ling.lock`）+ DAP 交互调试器 & LSP 重命名/查找引用/一键修复 + `ling doc` / `ling bench` + **7 阶段纯 `.ling` 自举编译器（含 41KB 0%-Rust 独立 Windows x64 原生编译器）**。
>
> 📖 **完整学习文档**：[《灵语 v0.7 语法手册与学习指南》](docs/语法手册.md) · [真 WASM 在线编译器 Playground](playground/index.html)

## 核心特性（v0.7.0）

- **v0.7 语言核心升级（方法 / 泛型 / 代数枚举 ADT / 原生并发）**：
  - **结构体与枚举方法（`实现` + `自身`）**：支持 `实现 矩形 ｛ 函数 面积（自身）-》 小数 ｛ ... ｝ ｝` 链式方法调用，以及文本/列表/映射内置方法语法糖（`"ling".转大写().长度()`）。
  - **泛型系统**：支持泛型结构 `结构 盒子《值》`、泛型函数 `函数 恒等《甲》（原：甲）-》 甲` 与泛型代数枚举 `类型 结果《值，错》 ＝ 成功（值） 、 失败（错）`。
  - **携带数据的代数枚举（ADT）与解构 `匹配`**：支持 `类型 形状 ＝ 圆形（小数） 、 矩形形（小数，小数） 、 空点`，编译器自动执行穷尽性检查（`E2029`），支持 `成功（值）-》 ｛ ... ｝` / `圆形（半径）：｛ ... ｝` 解构绑定。
  - **原生并发任务与安全通道**：内置 `启动任务`、`等待任务`、`任务完成`、`创建通道`、`发送`、`接收`、`尝试接收`、`关闭通道`（每任务独立隔离运行时上下文与作用域 GC）。
- **生产级内存回收与纯 `.ling` 包管理器**：
  - **作用域自动 GC & 堆观测**：`ling serve`、GUI 回调与 `ling bench` 均启用确定性作用域内存回收（`gc_scope_enter`/`gc_scope_leave` + 空闲槽位复用 + 容量自动收缩），内置 `内存回收（）` 与 `内存统计（）`。
  - **依赖包管理器**：`ling add <包名> <本地路径|Git仓库|URL> [--rev 分支]`、`ling install`、`ling remove`、`ling pkg list`，自动维护 `ling.toml`、`ling.lock`（128 位 FNV-1a 校验）与 `.ling_packages/`，代码中直接 `引入 “包名”`。
- **开发者体验与工程工具链（DAP / LSP / 文档 / 压测 / 多平台 CI）**：
  - **交互式 DAP 调试器（`ling debug`）**：零依赖实现标准 Debug Adapter Protocol，支持 VS Code 断点暂停、单步步入/步过/跳出、调用栈、局部变量面板与即时表达式求值。
  - **LSP 深度重构（`ling lsp`）**：新增 `F2` 符号重命名（`prepareRename` + `rename`）、查找全部引用（`references`）与 `Ctrl+.` 一键 Quick Fix（自动修复 `E0010` 英文标点）。
  - **文档与微基准测试**：`ling doc <文件|目录> [-o 文档.md|--html]` 自动提取 `###` 注释生成中文 API 文档；`ling bench <文件> [-n 500]` 输出 Cranelift JIT 吞吐量、P50/P95/P99 延迟与 GC 堆健康度。
  - **多平台 CI/Release（`.github/workflows/`）**：自动在 Linux/macOS/Windows 运行全仓测试、WASM 构建与 Release/VSIX 发布。
- **7 阶段纯 `.ling` 自举编译器（`bootstrap/`）**：
  - **Stage-1 ~ Stage-5**：纯 `.ling` 词法器、语法器、格式化器、静态类型检查器、AST 解释器与 32+ 中文字节码虚拟机。
  - **Stage-6**：[灵语原生后端.ling](bootstrap/灵语原生后端.ling)（纯 `.ling` 直出 AMD64 x86-64 机器码、`VirtualAlloc` 原生 JIT、1.5KB 独立 PE32+ `.exe` 与 `.lingc` 字节码打包直跑）。
  - **Stage-7**：[灵语Stage7全自举编译器.ling](bootstrap/灵语Stage7全自举编译器.ling) & [灵语自举内核.ling](bootstrap/灵语自举内核.ling)（扩展 `.rdata` 文本常量池、堆结构/动态数组、一等函数指针、15 路 Win32/CRT PE IAT 原生 FFI，成功产出 **41KB 0%-Rust / 0%-Cranelift 独立编译器 `dist/ling_stage7_compiler.exe`**，直接在 Windows 上将纯中文 `.ling` 源码编译为 2KB 原生 `.exe` 并执行通过）。
- **原生 AI 编排 + 6 大纯 `.ling` 自举标准库 + SQL + GUI + FFI**：
  - 保留全部 v0.1–v0.6 能力：强类型 `任务` + 中文容错 SAP + 限流 `并行 遍历` + 内置 RAG 知识库 + 标准 MCP 客户端 + 一键 `ling serve` REST/OpenAI 服务 + 零 C 依赖 SQL 引擎 + 原生桌面 GUI（`--gui`）+ 12 个系统 DLL FFI 原语 + 6 大纯 `.ling` 自举标准库（`标准/数学库`、`集合库`、`文本库`、`系统库`、`数据表`、`窗口库`）。

## 安装方式

### Windows
- 下载 Release 中的 `ling-v0.7.0-win64-lite.zip`（轻量极速版）或 `ling-v0.7.0-win64-full.zip`（完整全能版，免装 Rust 直接 `ling build`），解压后双击 `install.bat` 即可。
- VS Code 扩展：安装 `release/ling-lang-0.7.0.vsix`（已内置语法高亮、LSP 重命名/QuickFix 与 DAP 断点调试）。
- 或从源码打包：`.\scripts\package-win64.ps1`

### macOS / Linux
```bash
bash scripts/install.sh
```

## 快速开始

```bash
# 1. 创建纯中文新项目 / 添加依赖包 / 静态检查
ling init my_ai_app
ling add 几何包 ./vendor/geo
ling check

# 2. 体验 v0.7 结构体方法、泛型、代数枚举解构匹配、多线程通道与 GC
ling test examples/18_v07方法泛型代数枚举与并发.ling
ling doc examples/18_v07方法泛型代数枚举与并发.ling -o dist/api.md
ling bench examples/18_v07方法泛型代数枚举与并发.ling --entry 建矩形 --arg 3.0 --arg 4.0 -n 500

# 3. 体验 Stage-7 纯 .ling 脱壳自举（0% Rust / 0% Cranelift 独立编译器）
ling test bootstrap/灵语Stage7全自举编译器.ling
.\dist\ling_stage7_compiler.exe examples/19_s7_sample.ling dist/s7_kernel_out.exe
.\dist\s7_kernel_out.exe

# 4. 运行 6 大纯灵语标准库全家桶、AI 编排、RAG/MCP 与 API 服务
ling test examples/17_纯灵语标准库全家桶验收.ling
ling serve examples/02_工单分类.ling --port 8080 --cache --watch --sessions-dir .ling-sessions
```

## 开源协议

[Apache-2.0](LICENSE)
