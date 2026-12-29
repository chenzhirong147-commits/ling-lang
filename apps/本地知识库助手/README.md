# 灵语旗舰实战应用 · 本地知识库与 MCP 智能体助手

一个 **100% 纯灵语、零外部运行时依赖（0%-Rust / 0-Python / 0-Node）** 的本地 AI 智能体与 MCP 工具服务端应用，完整融合：

- **SQLite 持久化记忆**：调用系统原生 `winsqlite3.dll`，参数化防注入管理中文笔记
- **128 维向量 RAG 语义检索**：纯原生中文单字 + Bigram 特征向量与余弦相似度 Top-K 检索
- **原生 `tool_calls` 自主 ReAct 循环**：引入 `标准/智能体库`，对接任意 OpenAI / DeepSeek / Ollama 兼容模型自主多轮调用工具
- **标准 MCP JSON-RPC 2.0 服务端**：一条命令直接挂载到 Claude Desktop、Cursor、VS Code 或 Antigravity

## 1. 快速运行与三引擎验收

```bash
# 三引擎差分一致性验收（解释器 == 字节码 VM == 原生机器码）
ling test apps/本地知识库助手/主程序.ling --diff -v

# 编译为零依赖单文件原生可执行程序
ling build apps/本地知识库助手/主程序.ling -o dist/本地知识库助手.exe
./dist/本地知识库助手.exe
```

## 2. 接入真实大模型（OpenAI / DeepSeek / 本地 Ollama）

```powershell
# DeepSeek / OpenAI 兼容接口
$env:LING_API_KEY="sk-你的密钥"
$env:LING_BASE_URL="https://api.deepseek.com/v1"
$env:LING_MODEL="deepseek-chat"

# 或本地 Ollama（免密钥）
$env:LING_BASE_URL="http://127.0.0.1:11434/v1"
$env:LING_MODEL="qwen2.5:7b"
```

## 3. 一键启动为 MCP Server

### 方式 A：HTTP MCP 服务端（同时暴露 `/mcp`、`/mcp/tools` 与 OpenAI `/v1/chat/completions`）

```bash
ling serve apps/本地知识库助手/主程序.ling --mcp -p 8080
```

查看自动生成的工具 Schema：
```bash
curl http://127.0.0.1:8080/mcp/tools
```

### 方式 B：Stdio MCP 服务端（直连 Claude Desktop / Cursor / Antigravity）

在 MCP 客户端配置中加入：

```json
{
  "mcpServers": {
    "ling-local-kb": {
      "command": "ling",
      "args": ["serve", "apps/本地知识库助手/主程序.ling", "--mcp", "--stdio"]
    }
  }
}
```

自动暴露的工具（由源码 `###` 文档注释与参数类型自动生成 JSON Schema）：
- `写入笔记(标题, 内容, 标签?)`
- `语义检索笔记(问题, 条数?)`
- `查询笔记统计(标签?)`
- `问答助手(问题)`
