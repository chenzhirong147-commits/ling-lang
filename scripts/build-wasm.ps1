$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

Write-Output "[1/3] 编译 ling-wasm (wasm32-unknown-unknown)..."
cargo build --release -p ling-wasm --target wasm32-unknown-unknown
if ($LASTEXITCODE -ne 0) { throw "WASM 编译失败" }

Write-Output "[2/3] 同步 playground/ling_wasm.wasm..."
Copy-Item -Force "target\wasm32-unknown-unknown\release\ling_wasm.wasm" "playground\ling_wasm.wasm"

Write-Output "[3/3] 生成离线双击兼容包 playground/ling_wasm_bundle.js..."
$bytes = [System.IO.File]::ReadAllBytes((Join-Path $RepoRoot "playground\ling_wasm.wasm"))
$b64 = [System.Convert]::ToBase64String($bytes)
$bundleContent = "// Auto-generated from crates/ling-wasm (wasm32-unknown-unknown) for zero-server file:// support`nwindow.__LING_WASM_BASE64__ = `"$b64`";`n"
[System.IO.File]::WriteAllText((Join-Path $RepoRoot "playground\ling_wasm_bundle.js"), $bundleContent, [System.Text.UTF8Encoding]::new($false))

Write-Output ("完成！ling_wasm.wasm = " + [math]::Round($bytes.Length / 1KB, 1) + " KB")
