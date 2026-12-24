# 灵语（Ling）v0.5

> **专为中文开发者设计的纯中文强类型原生 AI 编程语言**  
> 彻底纯中文语法（39 个精简中文关键字 + 49 个纯中文标准库 + 原生中文符号，零键盘切换）+ Rust 从零手写词法/语法/深度静态类型检查/MIR 前端 + **Cranelift 本地原生机器码 JIT/AOT 编译** + 中文增强型 SAP 容错解析引擎 + 限流多线程并发批处理 + 内置 RAG 知识库 + 标准 MCP 客户端 + 一键 API 服务（`ling serve`）+ 真 Rust WASM 在线编译器。
>
> 📖 **完整学习文档**：[《灵语语法手册与学习指南》](docs/语法手册.md) · [真 WASM 在线编译器 Playground](playground/index.html)

## 核心特性（v0.5.0）

- **彻底纯中文语法 + 深度静态类型检查**：39 个极简中文保留字 + 强制纯中文标点（`｛｝` `（）` `【】` `：` `，` `。` `。。` `？` `？。` `？？` `-》` `“”` `《《》》`），支持类型别名、不可变 `常量`、默认参数、字段与下标原地修改（含负下标 `列表【-1】` 与复合赋值）、区间与字典双变量遍历、枚举穷尽 `匹配`、`尝试 / 捕获 / 抛出`、命名空间模块引入（`引入 “公共/数学工具” 作为 数学`）。
- **动态限流多线程并发批处理（`并行 遍历 ... 限流 N`）**：0 新增保留字，MIR 函数提炼 + Cranelift 原生函数指针工作池真多线程并发执行，自动捕获外层变量、汇总 Token，**严格保序**返回结果列表，JIT 与 AOT 独立 `.exe` 全支持。
- **内置 RAG 向量检索与本地知识库（零 C 依赖）**：开箱即用 `分块`、`嵌入`（支持 OpenAI 兼容 `/embeddings` 接口，离线自动降级为中文语义特征向量）、`相似度`、`建知识库`、`入库`、`检索`（向量余弦 + 中文词元混合打分）、`清知识库`，支持 JSON 自动持久化。
- **标准 MCP（Model Context Protocol）完整客户端**：同时支持 **stdio**（`mcp+stdio://` / `mcp:`）与 **Streamable HTTP + SSE**（`mcp+http(s)://`，自动维护 `Mcp-Session-Id`），支持 `#远端工具名` 中英文别名映射，并提供 `工具列表` 与 `调用工具` 两个动态内置函数。
- **49 个纯中文标准库**：覆盖 HTTP/HTTPS 网络请求、正则、UTF-8 文本处理、集合排序/去重/切片、数学/随机/`唯一标识`、文件与目录操作、JSON `序列化`/`反序列化`、RAG 与 MCP 原语。
- **Cranelift 原生机器码 JIT & AOT**：`ling run` 内存直跑原生机器码；`ling build` 在 ~60–150ms 内静态链接出独立原生 `.exe`（无参数双击自动进入 UTF-8 中文交互终端，零依赖发给任何人即可运行）。
- **一键把 `.ling` 流程启成 API 服务（`ling serve`）**：自动暴露强类型 REST（`/run`、`/api/<流程名>`）、**OpenAI 兼容接口**（`/v1/chat/completions` 含 SSE 流式）、OpenAPI 3.0 文档（`/openapi.json`）、**跨请求多轮会话持久化**（`session_id` + `--sessions-dir` 落盘 + `GET/DELETE /sessions` 管理端点）与内置中文 Web 调试台，支持 `--watch` 热重载与 `--api-key` 鉴权。
- **中文增强型 SAP 容错引擎（`ling-sap`）**：自动剥离 DeepSeek-R1/QwQ 的 `<think>` 思考过程、修复中文引号/逗号/尾逗号/截断 JSON、柔性对齐枚举与数字、校验失败自动自愈重试。
- **真 Rust WASM 在线编译器（`ling-wasm`）**：完整前端编译器与 `ling-sap` 编译为 `wasm32-unknown-unknown`（~640 KB），支持浏览器实时编译报错、查看 MIR 与体验中文 SAP 修复，双击本地 `playground/index.html` 或部署 GitHub Pages 均可零服务运行。
- **跨语言 SDK 与 VS Code 工具链**：`ling gen --target python | ts` 一键生成 Pydantic v2 / Zod 强类型 SDK；内置 `ling lsp` 与 VS Code 扩展（`editors/vscode-ling`）提供纯中文高亮、代码片段、括号闭合、实时报错、补全、悬停与跳转定义。

## 安装方式

### Windows
- 下载 Release 中的 `ling-v0.5.0-win64-lite.zip`（轻量极速版，~3 MB）或 `ling-v0.5.0-win64-full.zip`（完整全能版，内置 AOT 链接器，免装 Rust 可直接 `ling build`），解压后双击 `install.bat` 即可。
- 或从源码打包：`.\scripts\package-win64.ps1`

### macOS / Linux
```bash
bash scripts/install.sh
```

## 快速开始

```bash
# 1. 创建纯中文新项目（含 main.ling、ling.toml、.env.example）
ling init my_ai_app
cd my_ai_app

# 2. 静态检查 / 交互式终端体验
ling check
ling repl

# 3. JIT 原生运行（支持 --mock / --trace / --stream / --cache）
ling run examples/05_并行与外部工具.ling --trace --arg "订单 20261223999 外箱破损了"
ling run examples/07_智能体自主调工具与MCP.ling --trace --arg "查订单 20261223001 并查北京天气"

# 4. 一键启动 REST + OpenAI 兼容 API 服务（带多轮 session_id 持久化与热重载）
ling serve examples/02_工单分类.ling --port 8080 --cache --watch --sessions-dir .ling-sessions

# 5. AOT 编译为独立原生 .exe（免装 Rust/Python/ling 直接双击运行）
ling build examples/11_v05并发RAG与MCP全特性.ling --entry 综合验收 -o dist/v05_demo.exe

# 6. 生成 Python (Pydantic v2) 或 TypeScript (Zod) 强类型 SDK
ling gen examples/02_工单分类.ling --target python -o dist/ticket_sdk.py
ling gen examples/02_工单分类.ling --target ts -o dist/ticket_sdk.ts

# 7. 运行内置回归测试与批量评测集
ling test examples/11_v05并发RAG与MCP全特性.ling
ling eval examples/02_工单分类.ling --dataset examples/eval_dataset.jsonl --entry 分类演示 --cache
```

## 开源协议

[Apache-2.0](LICENSE)
