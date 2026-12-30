#!/usr/bin/env python3
"""
Ling-Lang v4.0 Architecture Layer & Acyclic Dependency Guard
Enforces:
  1. Strict 6-layer DAG ordering (00_core -> 01_frontend -> 02_middle -> 03_runtime -> 04_backend / 05_engines -> 06_tooling)
  2. Zero compiler/ -> bootstrap/ reverse imports
  3. Zero cyclic imports across all compiler/ modules
  4. Zero bytecode_vm -> interpreter coupling
"""
import os
import re
import sys
from collections import defaultdict

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
COMPILER_DIR = os.path.join(ROOT, "compiler")

ALLOWED_DEPS = {
    "00_core": {"00_core"},
    "01_frontend": {"00_core", "01_frontend"},
    "02_middle": {"00_core", "01_frontend", "02_middle"},
    "03_runtime": {"00_core", "03_runtime"},
    "04_backend": {"00_core", "01_frontend", "02_middle", "03_runtime", "04_backend"},
    "05_engines": {"00_core", "01_frontend", "05_engines"},
    "06_tooling": {"00_core", "01_frontend", "02_middle", "03_runtime", "04_backend", "05_engines", "06_tooling"},
}

IMPORT_RE = re.compile(r'^\s*引入\s+[“"]([^”"]+)[”"]', re.M)


def get_layer(rel_path: str) -> str:
    parts = rel_path.replace("\\", "/").split("/")
    if len(parts) >= 2 and parts[0] == "compiler":
        return parts[1]
    return ""


def normalize_import(src_rel: str, raw: str) -> str:
    raw = raw.replace("\\", "/").strip()
    if raw.startswith("标准/") or raw.startswith("stdlib/"):
        return "STDLIB"
    if raw.startswith("bootstrap/"):
        return raw
    if raw.startswith("compiler/"):
        return raw if raw.endswith(".ling") else raw + ".ling"
    src_dir = os.path.dirname(src_rel.replace("\\", "/"))
    cand = os.path.normpath(os.path.join(src_dir, raw)).replace("\\", "/")
    if not cand.endswith(".ling"):
        cand += ".ling"
    if os.path.exists(os.path.join(ROOT, cand)):
        return cand
    cand_c = "compiler/" + raw + ("" if raw.endswith(".ling") else ".ling")
    if os.path.exists(os.path.join(ROOT, cand_c)):
        return cand_c
    return raw


def main() -> int:
    if not os.path.isdir(COMPILER_DIR):
        print("[FAIL] Missing compiler/ directory")
        return 1

    files = []
    for r, _, fs in os.walk(COMPILER_DIR):
        for fn in sorted(fs):
            if fn.endswith(".ling"):
                rel = os.path.relpath(os.path.join(r, fn), ROOT).replace("\\", "/")
                files.append(rel)

    graph = defaultdict(list)
    errors = []
    layer_stats = defaultdict(lambda: [0, 0, 0])  # [count, total_lines, max_lines]

    for rel in sorted(files):
        layer = get_layer(rel)
        with open(os.path.join(ROOT, rel), "r", encoding="utf-8") as f:
            txt = f.read()
        lines = len(txt.splitlines())
        st = layer_stats[layer]
        st[0] += 1
        st[1] += lines
        st[2] = max(st[2], lines)

        for raw in IMPORT_RE.findall(txt):
            tgt = normalize_import(rel, raw)
            if tgt == "STDLIB":
                continue
            if tgt.startswith("bootstrap/"):
                errors.append(f"[REVERSE-BOOT] {rel} imports legacy '{raw}'")
                continue
            if not tgt.startswith("compiler/"):
                errors.append(f"[UNRESOLVED] {rel} imports '{raw}' -> '{tgt}'")
                continue
            tgt_layer = get_layer(tgt)
            if tgt_layer not in ALLOWED_DEPS.get(layer, set()):
                errors.append(f"[LAYER-VIOLATION] {rel} ({layer}) -> {tgt} ({tgt_layer})")
            if ("bytecode_vm" in rel or "bytecode_compiler" in rel) and ("interpreter" in tgt or "dap_stepper" in tgt):
                errors.append(f"[VM-COUPLED] {rel} must not depend on {tgt}")
            graph[rel].append(tgt)

    # Cycle detection (DFS 3-color)
    color = {}
    stack = []

    def dfs(node):
        color[node] = 1
        stack.append(node)
        for nxt in graph.get(node, []):
            c = color.get(nxt, 0)
            if c == 1:
                cyc = stack[stack.index(nxt):] + [nxt]
                errors.append("[CYCLE] " + " -> ".join(cyc))
            elif c == 0:
                dfs(nxt)
        stack.pop()
        color[node] = 2

    for n in sorted(files):
        if color.get(n, 0) == 0:
            dfs(n)

    print("=== Ling-Lang v4.0 Architecture Layer Summary ===")
    tot_f = tot_l = 0
    for layer in sorted(layer_stats):
        c, tl, ml = layer_stats[layer]
        tot_f += c
        tot_l += tl
        print(f"  {layer:14s}: {c:2d} files | {tl:6d} lines | max={ml:4d}L")
    print(f"  {'TOTAL':14s}: {tot_f:2d} files | {tot_l:6d} lines")

    if errors:
        print(f"\n[FAIL] {len(errors)} architecture violation(s):")
        for e in errors:
            print("  " + e)
        return 1

    print("[PASS] Strict 6-layer DAG verified (0 violations, 0 cycles, 0 bootstrap leaks, VM decoupled)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
