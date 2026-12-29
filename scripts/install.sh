#!/usr/bin/env bash
set -euo pipefail

# 灵语（Ling）v3.1 macOS / Linux 100% 0%-Rust 自举一键安装脚本（零 Cargo / 零 LLVM）
INSTALL_DIR="${LING_INSTALL_DIR:-$HOME/.local/ling}"
BIN_LINK_DIR="${LING_BIN_DIR:-$HOME/.local/bin}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "=========================================================="
echo "  灵语（Ling）v3.1 macOS / Linux 0%-Rust 自举安装程序"
echo "=========================================================="

OS="$(uname -s)"
ARCH="$(uname -m)"
SEED=""

if [ "$OS" = "Darwin" ] && [ "$ARCH" = "arm64" ]; then
  SEED="bootstrap/seed/ling_macos_arm64"
elif [ "$OS" = "Linux" ] && [ "$ARCH" = "x86_64" ]; then
  SEED="bootstrap/seed/ling_linux_x64"
elif [ "$OS" = "Linux" ] && { [ "$ARCH" = "aarch64" ] || [ "$ARCH" = "arm64" ]; }; then
  SEED="bootstrap/seed/ling_linux_arm64"
else
  echo "[错误] 暂未提供平台 ${OS}/${ARCH} 的预置自举种子（当前支持 Darwin/arm64、Linux/x86_64、Linux/aarch64）。"
  exit 1
fi

cd "$REPO_ROOT"
if [ ! -f "$SEED" ]; then
  echo "[错误] 未找到 0%-Rust 自举种子：$SEED"
  exit 1
fi

chmod +x "$SEED"
mkdir -p dist

echo "[1/3] 正在使用 0%-Rust 种子 ($SEED) 自举编译最新原生 ling..."
"./$SEED" build bootstrap/灵语全量自举驱动.ling --no-cache -o dist/ling
chmod +x dist/ling

echo "[2/3] 正在安装到 $INSTALL_DIR ..."
mkdir -p "$INSTALL_DIR" "$BIN_LINK_DIR"
cp -f dist/ling "$INSTALL_DIR/ling"
chmod +x "$INSTALL_DIR/ling"
cp -f .env.example README.md LICENSE "$INSTALL_DIR/" 2>/dev/null || true
rm -rf "$INSTALL_DIR/docs" "$INSTALL_DIR/examples" "$INSTALL_DIR/apps" "$INSTALL_DIR/playground" "$INSTALL_DIR/stdlib" "$INSTALL_DIR/bootstrap"
cp -r docs examples apps playground stdlib bootstrap "$INSTALL_DIR/"
ln -sf "$INSTALL_DIR/ling" "$BIN_LINK_DIR/ling"

echo "[3/3] 0%-Rust 安装完成！"
echo "  可执行文件: $BIN_LINK_DIR/ling"
echo "  若尚未加入 PATH，请将以下行添加到 ~/.zshrc 或 ~/.bashrc："
echo "    export PATH=\"$BIN_LINK_DIR:\$PATH\""
echo ""
"$INSTALL_DIR/ling" --version
