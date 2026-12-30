<#
.SYNOPSIS
  Ling-Lang 统一分级低噪声验收脚本（省 Token / 高效开发与发版闭环）
.DESCRIPTION
  所有详细编译与测试日志写入 dist/verify.log，终端仅输出精简 PASS/FAIL 摘要表；
  仅当某一步骤失败时自动截出该步骤末尾 25 行错误，避免刷屏污染上下文。

.PARAMETER Fast
  日常开发秒级验收（默认模式，~5~15 秒）：跳过三阶段自举，仅运行全仓 check-dir + 指定目标（或默认核心 --diff）。
.PARAMETER Full
  阶段收口全量验收（~60 秒）：全仓 check-dir + Win64 三阶段不动点（Stage-2 == Stage-3）+ 核心 --diff + 四大后端与工具链 --native。
.PARAMETER Seeds
  重铸四大平台自举种子（Win64 PE32+ / Linux ELF64 / macOS ARM64 / Linux ARM64）并更新 bootstrap/seed/SHA256SUMS.txt（隐含三阶段不动点构建）。
.PARAMETER Targets
  配合 -Fast 指定本次改动需要定向验收的文件（默认验收最新 Phase 核心目标）。
.PARAMETER Diff
  配合 -Targets 使用 --diff 三引擎差分（默认启用；传 -Diff:$false 改为仅 --native）。
.EXAMPLE
  .\scripts\verify.ps1 -Fast
  .\scripts\verify.ps1 -Fast -Targets @("tests/unit/test_elf64.ling") -Diff:$false
  .\scripts\verify.ps1 -Full
  .\scripts\verify.ps1 -Full -Seeds
#>
param(
    [switch]$Fast,
    [switch]$Full,
    [switch]$Seeds,
    [string[]]$Targets = @(),
    [bool]$Diff = $true
)

$ErrorActionPreference = "Continue"
$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root

if (-not $Full -and -not $Seeds) {
    $Fast = $true
}

New-Item -ItemType Directory -Force -Path "dist" | Out-Null
$LogFile = Join-Path $Root "dist\verify.log"
[System.IO.File]::WriteAllText($LogFile, "=== Ling Verify Log ($(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')) ===`n", [System.Text.UTF8Encoding]::new($false))

$SeedExe = Join-Path $Root "bootstrap\seed\ling_win64.exe"
$ActiveExe = $SeedExe
$Results = New-Object System.Collections.Generic.List[string]
$Failed = $false
$StartTime = Get-Date

function Invoke-Step {
    param(
        [string]$Name,
        [scriptblock]$Action
    )
    if ($script:Failed) { return }
    $t0 = Get-Date
    $stepLog = Join-Path $Root "dist\_step.tmp"
    $global:LASTEXITCODE = 0
    try {
        & $Action *> $stepLog
        $rc = $LASTEXITCODE
    } catch {
        $_ | Out-File -FilePath $stepLog -Append -Encoding utf8
        $rc = 1
    }
    $dt = [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)
    $content = ""
    if (Test-Path $stepLog) {
        $content = [System.IO.File]::ReadAllText($stepLog, [System.Text.UTF8Encoding]::new($false))
        [System.IO.File]::AppendAllText($LogFile, "`n--- [$Name] (rc=$rc, ${dt}s) ---`n$content`n", [System.Text.UTF8Encoding]::new($false))
        Remove-Item $stepLog -Force -ErrorAction SilentlyContinue
    }
    if ($rc -eq 0) {
        $Results.Add("[PASS] $Name (${dt}s)")
    } else {
        $Results.Add("[FAIL] $Name (rc=$rc, ${dt}s)")
        $script:Failed = $true
        Write-Host "=== FAILED STEP: $Name (last 25 lines) ===" -ForegroundColor Red
        $lines = $content -split "`r?`n" | Where-Object { $_ -ne "" }
        $tail = $lines | Select-Object -Last 25
        $tail | ForEach-Object { Write-Host "  $_" }
    }
}

# 1. 三阶段不动点自举（-Full 或 -Seeds 优先编出最新 Stage-3 编译器用于全仓验收）
if ($Full -or $Seeds) {
    $s1 = Join-Path $Root "dist\_v_s1.exe"
    $s2 = Join-Path $Root "dist\_v_s2.exe"
    $s3 = Join-Path $Root "dist\_v_s3.exe"
    Invoke-Step "3-stage fixed-point bootstrap (Stage-2 == Stage-3)" {
        & $SeedExe build bootstrap/灵语全量自举驱动.ling --no-cache -o $s1; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $s1 build bootstrap/灵语全量自举驱动.ling --no-cache -o $s2; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $s2 build bootstrap/灵语全量自举驱动.ling --no-cache -o $s3; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $h2 = (Get-FileHash $s2 -Algorithm SHA256).Hash.ToLower()
        $h3 = (Get-FileHash $s3 -Algorithm SHA256).Hash.ToLower()
        Write-Output "Stage-2 SHA256: $h2"
        Write-Output "Stage-3 SHA256: $h3"
        if ($h2 -ne $h3) {
            Write-Output "FIXED POINT MISMATCH!"
            exit 1
        }
    }
    if (-not $Failed) {
        $ActiveExe = $s3
    }
}

# 2. 全仓静态类型检查 + 架构分层守护（所有模式必跑，秒级；-Full/-Seeds 下使用最新 Stage-3 检查新语法）
if (-not $Failed) {
    Invoke-Step "architecture layer & DAG guard (scripts/check_arch_layers.py)" {
        python scripts/check_arch_layers.py; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    Invoke-Step "check-dir (compiler/bootstrap/tests/stdlib/examples/apps)" {
        & $ActiveExe check-dir compiler; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $ActiveExe check-dir bootstrap; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $ActiveExe check-dir tests; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $ActiveExe check-dir stdlib; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $ActiveExe check-dir examples; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $ActiveExe check-dir apps/本地知识库助手; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
}

# 3. 定向快速测试（-Fast）
if ($Fast -and -not $Full -and -not $Failed) {
    if ($Targets.Count -eq 0) {
        $Targets = @(
            "examples/27_双轨标点与安全JSON路径.ling",
            "examples/28_跨平台AI全栈运行时.ling",
            "examples/29_接口对象动态派发.ling",
            "stdlib/智能体库.ling",
            "apps/本地知识库助手/主程序.ling"
        )
    }
    $modeFlag = if ($Diff) { "--diff" } else { "--native" }
    foreach ($t in $Targets) {
        Invoke-Step "test $t $modeFlag" {
            & $ActiveExe test $t $modeFlag
        }
    }
}

# 4. 全量差分 + 重型后端 + 工具链验收（-Full）
if ($Full -and -not $Failed) {
    $diffSuites = @(
        "examples/25_元组解构与原生测试.ling",
        "examples/26_三引擎差分一致性验收.ling",
        "examples/27_双轨标点与安全JSON路径.ling",
        "examples/28_跨平台AI全栈运行时.ling",
        "examples/29_接口对象动态派发.ling",
        "examples/30_原生共享库导出.ling",
        "examples/31_堆栈回溯与布尔一致.ling",
        "examples/32_编译期派生注解.ling",
        "examples/33_异步等待与事件循环.ling",
        "examples/34_浮点着色与SIMD向量加速.ling",
        "stdlib/智能体库.ling",
        "apps/本地知识库助手/主程序.ling"
    )
    Invoke-Step "tri-engine --diff (12 suites)" {
        foreach ($s in $diffSuites) {
            & $ActiveExe test $s --diff --no-cache
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    }

    Invoke-Step "native backends (MIR/ARM64/ELF64/WASM/NativeLib)" {
        foreach ($b in @("tests/unit/test_mir.ling", "tests/unit/test_arm64.ling", "tests/unit/test_elf64.ling", "tests/unit/test_wasm.ling", "tests/unit/test_native_lib.ling")) {
            & $ActiveExe test $b -n
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    }

    Invoke-Step "toolchain (lexer/fmt/lint/pkg/MCP CLI-6)" {
        & $ActiveExe test tests/unit/test_lexer.ling -n; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $ActiveExe test tests/unit/test_formatter.ling -n; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $ActiveExe test tests/unit/test_linter.ling; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $ActiveExe test tests/unit/test_pkg_manager.ling -n; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $ActiveExe test tests/unit/test_service_cli.ling -n -k CLI-6; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Invoke-Step "binary structure & v3.5 feature checks (PE PDB/ELF DWARF/SIMD/DynFFI)" {
        python scripts/verify_binary_features.py --compiler $ActiveExe --all; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
}

# 5. 四平台种子重铸（-Seeds）
if ($Seeds -and -not $Failed) {
    $s3 = Join-Path $Root "dist\_v_s3.exe"
    Invoke-Step "forge 4 platform seeds + SHA256SUMS.txt" {
        Copy-Item $s3 $SeedExe -Force
        & $SeedExe build bootstrap/灵语全量自举驱动.ling --backend elf64 --no-cache -o bootstrap/seed/ling_linux_x64; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $SeedExe build bootstrap/灵语全量自举驱动.ling --backend macho-arm64 --no-cache -o bootstrap/seed/ling_macos_arm64; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & $SeedExe build bootstrap/灵语全量自举驱动.ling --backend elf-arm64 --no-cache -o bootstrap/seed/ling_linux_arm64; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $files = @("ling_win64.exe", "ling_linux_x64", "ling_macos_arm64", "ling_linux_arm64")
        $lines = foreach ($f in $files) {
            $h = (Get-FileHash "bootstrap/seed/$f" -Algorithm SHA256).Hash.ToLower()
            "$h  $f"
        }
        [System.IO.File]::WriteAllText("bootstrap/seed/SHA256SUMS.txt", ($lines -join "`n") + "`n", [System.Text.UTF8Encoding]::new($false))
        Get-Content "bootstrap/seed/SHA256SUMS.txt"
    }
}

# 清理临时自举产物
Remove-Item (Join-Path $Root "dist\_v_s1.exe"), (Join-Path $Root "dist\_v_s2.exe"), (Join-Path $Root "dist\_v_s3.exe") -Force -ErrorAction SilentlyContinue

$TotalSec = [math]::Round(((Get-Date) - $StartTime).TotalSeconds, 1)
$ModeLabel = if ($Full -and $Seeds) { "Full+Seeds" } elseif ($Full) { "Full" } elseif ($Seeds) { "Seeds" } else { "Fast" }
Write-Host ""
Write-Host "=== Ling Verify Summary [$ModeLabel] (${TotalSec}s) ==="
$Results | ForEach-Object { Write-Host "  $_" }
Write-Host "  Log: dist/verify.log"

Pop-Location
if ($Failed) { exit 1 } else { exit 0 }
