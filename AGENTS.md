# Ling-Lang 协作与低噪声分级验收约定

在本仓库开发与迭代时，遵循以下低噪声分级验收流（避免多轮零散命令和刷屏日志消耗上下文）：

1. **日常改动验证（优先 `-Fast`）**：
   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts\verify.ps1 -Fast
   # 或只测本次改动的目标文件：
   powershell -ExecutionPolicy Bypass -File scripts\verify.ps1 -Fast -Targets bootstrap/灵语ELF后端.ling -Diff:$false
   ```
   - 仅运行全仓 `check-dir` + 目标 `--diff`/`--native`，详细输出落盘至 `dist/verify.log`，终端只回精简 PASS/FAIL 摘要。

2. **Phase 收口验证（仅在阶段完成时运行 1 次 `-Full`）**：
   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts\verify.ps1 -Full
   ```
   - 单次命令串联全仓 `check-dir` + Win64 三阶段不动点（`Stage-2 == Stage-3`）+ 5 组三引擎 `--diff` + 四大原生后端（MIR/ARM64/ELF64/WASM）+ 工具链（词法/格式化/审查/MCP）。

3. **提交种子与发版前（仅在改动编译器/运行时且需要更新种子时运行 `-Full -Seeds`）**：
   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts\verify.ps1 -Full -Seeds
   ```
   - 自动重铸 `ling_win64.exe`、`ling_linux_x64`、`ling_macos_arm64`、`ling_linux_arm64` 并更新 `bootstrap/seed/SHA256SUMS.txt`。
