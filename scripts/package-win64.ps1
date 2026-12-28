param(
    [string]$Version = "2.3.0"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

Write-Output "[1/5] 正在编译 Release 版 ling-rt 与 ling-cli..."
cargo build --release -p ling-rt -p ling-cli
if ($LASTEXITCODE -ne 0) { throw "Release 编译失败" }

$ReleaseRoot = Join-Path $RepoRoot "release"
New-Item -ItemType Directory -Force -Path $ReleaseRoot | Out-Null

$InstallPs1 = @'
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "ling"),
    [switch]$Silent
)

$ErrorActionPreference = "Stop"
$SourceDir = Split-Path -Parent $MyInvocation.MyCommand.Path

Write-Host "================================================" -ForegroundColor Cyan
Write-Host "  灵语（Ling）v2.3 Windows 一键安装程序" -ForegroundColor Cyan
Write-Host "================================================" -ForegroundColor Cyan
Write-Host "安装目录: $InstallDir"

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

foreach ($f in @("ling.exe", "libling_rt.a", ".env.example", "README.md", "LICENSE", "uninstall.ps1", "uninstall.bat")) {
    $src = Join-Path $SourceDir $f
    if (Test-Path $src) { Copy-Item -Force $src $InstallDir }
}

foreach ($d in @("toolchain", "stdlib", "bootstrap", "docs", "examples", "playground", "dist")) {
    $srcDir = Join-Path $SourceDir $d
    if (Test-Path $srcDir) {
        $dstDir = Join-Path $InstallDir $d
        if (Test-Path $dstDir) { Remove-Item -Recurse -Force $dstDir }
        Copy-Item -Recurse -Force $srcDir $dstDir
    }
}

$CurrentUserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not $CurrentUserPath) { $CurrentUserPath = "" }
$Parts = $CurrentUserPath -split ";" | Where-Object { $_ -and $_.Trim() -ne "" }
$NormalizedTarget = $InstallDir.TrimEnd("\").ToLowerInvariant()
$AlreadyExists = $false
foreach ($p in $Parts) {
    if ($p.TrimEnd("\").ToLowerInvariant() -eq $NormalizedTarget) { $AlreadyExists = $true; break }
}
if (-not $AlreadyExists) {
    [Environment]::SetEnvironmentVariable("Path", (($Parts + $InstallDir) -join ";"), "User")
    Write-Host "[成功] 已将 '$InstallDir' 添加到当前用户 PATH 环境变量！" -ForegroundColor Green
} else {
    Write-Host "[跳过] '$InstallDir' 已存在于当前用户 PATH 中。" -ForegroundColor Yellow
}

try {
    Add-Type -Namespace Win32 -Name NativeMethods -MemberDefinition @"
[DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Auto)]
public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam, uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);
"@ -ErrorAction SilentlyContinue
    $result = [UIntPtr]::Zero
    [Win32.NativeMethods]::SendMessageTimeout([IntPtr]0xffff, 0x001A, [UIntPtr]::Zero, "Environment", 2, 2000, [ref]$result) | Out-Null
} catch {}

Write-Host "`n安装完成！新开终端可直接使用 ling init / repl / check / run / serve / test / eval / fmt / gen / build / lsp" -ForegroundColor Green
if (-not $Silent) { Read-Host "`n按回车键关闭窗口" }
'@

$InstallBat = "@echo off`r`nchcp 65001 >nul`r`npowershell -NoProfile -ExecutionPolicy Bypass -File `"%~dp0install.ps1`"`r`n"
$UninstallPs1 = @'
param([string]$InstallDir = (Join-Path $env:LOCALAPPDATA "ling"), [switch]$Silent)
$CurrentUserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($CurrentUserPath) {
    $norm = $InstallDir.TrimEnd("\").ToLowerInvariant()
    $kept = ($CurrentUserPath -split ";") | Where-Object { $_ -and $_.Trim() -ne "" -and ($_.TrimEnd("\").ToLowerInvariant() -ne $norm) }
    [Environment]::SetEnvironmentVariable("Path", ($kept -join ";"), "User")
}
if (Test-Path $InstallDir) { Remove-Item -Recurse -Force $InstallDir -ErrorAction SilentlyContinue }
Write-Host "灵语已卸载完成。" -ForegroundColor Green
if (-not $Silent) { Read-Host "按回车键退出" }
'@
$UninstallBat = "@echo off`r`nchcp 65001 >nul`r`npowershell -NoProfile -ExecutionPolicy Bypass -File `"%~dp0uninstall.ps1`"`r`n"

# 1. 构建【轻量极速版】（仅 ling.exe + docs + examples + playground，不含 AOT 链接器，约 3MB 压缩包）
$LiteName = "ling-v$Version-win64-lite"
$LiteDir = Join-Path $ReleaseRoot $LiteName
$LiteZip = Join-Path $ReleaseRoot "$LiteName.zip"
if (Test-Path $LiteDir) { Remove-Item -Recurse -Force $LiteDir }
if (Test-Path $LiteZip) { Remove-Item -Force $LiteZip }
New-Item -ItemType Directory -Force -Path $LiteDir | Out-Null

Write-Output "[2/5] 组装轻量极速版 ($LiteName)..."
Copy-Item "target\release\ling.exe" $LiteDir
Copy-Item ".env.example" $LiteDir
Copy-Item "README.md" $LiteDir
if (Test-Path "LICENSE") { Copy-Item "LICENSE" $LiteDir }
Copy-Item -Recurse "stdlib" (Join-Path $LiteDir "stdlib")
Copy-Item -Recurse "bootstrap" (Join-Path $LiteDir "bootstrap")
Copy-Item -Recurse "docs" (Join-Path $LiteDir "docs")
Copy-Item -Recurse "examples" (Join-Path $LiteDir "examples")
Copy-Item -Recurse "playground" (Join-Path $LiteDir "playground")
New-Item -ItemType Directory -Force -Path (Join-Path $LiteDir "dist") | Out-Null
foreach ($nb in @("dist\ling_native_s3.exe", "dist\ling_full_native.exe", "dist\release_manifest.json")) {
    if (Test-Path $nb) { Copy-Item -Force $nb (Join-Path $LiteDir "dist") }
}
[System.IO.File]::WriteAllText((Join-Path $LiteDir "install.ps1"), $InstallPs1, [System.Text.UTF8Encoding]::new($true))
[System.IO.File]::WriteAllText((Join-Path $LiteDir "install.bat"), $InstallBat, [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText((Join-Path $LiteDir "uninstall.ps1"), $UninstallPs1, [System.Text.UTF8Encoding]::new($true))
[System.IO.File]::WriteAllText((Join-Path $LiteDir "uninstall.bat"), $UninstallBat, [System.Text.UTF8Encoding]::new($false))
Compress-Archive -Path $LiteDir -DestinationPath $LiteZip -Force

# 2. 构建【完整全能版】（含 libling_rt.a + 精简 rust-lld + CRT，免装 Rust 即可 ling build 生成 .exe）
$FullName = "ling-v$Version-win64-full"
$FullDir = Join-Path $ReleaseRoot $FullName
$FullZip = Join-Path $ReleaseRoot "$FullName.zip"
if (Test-Path $FullDir) { Remove-Item -Recurse -Force $FullDir }
if (Test-Path $FullZip) { Remove-Item -Force $FullZip }

Write-Output "[3/5] 组装完整全能版 ($FullName)..."
Copy-Item -Recurse $LiteDir $FullDir
Copy-Item "target\release\libling_rt.a" $FullDir
New-Item -ItemType Directory -Force -Path (Join-Path $FullDir "toolchain\lib") | Out-Null

$Sysroot = (& rustc --print sysroot).Trim()
$TargetDir = Join-Path $Sysroot "lib\rustlib\x86_64-pc-windows-gnu"
$BinDir = Join-Path $TargetDir "bin"
$LibDir = Join-Path $TargetDir "lib\self-contained"
Copy-Item (Join-Path $BinDir "rust-lld.exe") (Join-Path $FullDir "toolchain")
foreach ($dll in @("libgcc_s_seh-1.dll", "libwinpthread-1.dll")) {
    $p = Join-Path $BinDir $dll
    if (Test-Path $p) { Copy-Item $p (Join-Path $FullDir "toolchain") }
}
foreach ($f in @("crt2.o","rsbegin.o","rsend.o","libmingw32.a","libgcc.a","libgcc_eh.a","libmoldname.a","libmingwex.a","libmsvcrt.a","libkernel32.a","libuser32.a","libgdi32.a","libadvapi32.a","libuserenv.a","libws2_32.a","libntdll.a","libbcrypt.a","libsynchronization.a")) {
    $src = Join-Path $LibDir $f
    if (Test-Path $src) { Copy-Item $src (Join-Path $FullDir "toolchain\lib") }
}

Write-Output "[4/5] 压缩完整全能版..."
Compress-Archive -Path $FullDir -DestinationPath $FullZip -Force

$LiteMB = [math]::Round((Get-Item $LiteZip).Length / 1MB, 2)
$FullMB = [math]::Round((Get-Item $FullZip).Length / 1MB, 2)
Write-Output "[5/5] 打包完成！"
Write-Output "  轻量版: $LiteZip ($LiteMB MB)"
Write-Output "  完整版: $FullZip ($FullMB MB)"
