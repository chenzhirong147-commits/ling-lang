#!/usr/bin/env bash
set -euo pipefail

# 灵语（Ling）v2.2 macOS / Linux 一键构建安装脚本
INSTALL_DIR="${LING_INSTALL_DIR:-$HOME/.local/ling}"
BIN_LINK_DIR="${LING_BIN_DIR:-$HOME/.local/bin}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "================================================"
echo "  灵语（Ling）v2.2 macOS / Linux 安装程序"
echo "================================================"

if ! command -v cargo >/dev/null 2>&1; then
  echo "[错误] 未检测到 Rust/Cargo，请先安装：https://rustup.rs"
  exit 1
fi

cd "$REPO_ROOT"
echo "[1/3] 正在编译 Release 版 ling-rt 与 ling-cli..."
cargo build --release -p ling-rt -p ling-cli

echo "[2/3] 正在安装到 $INSTALL_DIR ..."
mkdir -p "$INSTALL_DIR/lib" "$BIN_LINK_DIR"
cp -f target/release/ling "$INSTALL_DIR/ling"
cp -f target/release/libling_rt.a "$INSTALL_DIR/lib/libling_rt.a"
cp -f target/release/libling_rt.a "$INSTALL_DIR/libling_rt.a"
cp -f .env.example README.md LICENSE "$INSTALL_DIR/" 2>/dev/null || true
rm -rf "$INSTALL_DIR/docs" "$INSTALL_DIR/examples" "$INSTALL_DIR/playground" "$INSTALL_DIR/stdlib" "$INSTALL_DIR/bootstrap"
cp -r docs examples playground stdlib bootstrap "$INSTALL_DIR/"
ln -sf "$INSTALL_DIR/ling" "$BIN_LINK_DIR/ling"

echo "[3/3] 安装完成！"
echo "  可执行文件: $BIN_LINK_DIR/ling"
echo "  若尚未加入 PATH，请将以下行添加到 ~/.zshrc 或 ~/.bashrc："
echo "    export PATH=\"$BIN_LINK_DIR:\$PATH\""
echo ""
"$INSTALL_DIR/ling" --version
