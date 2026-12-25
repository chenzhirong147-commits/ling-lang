// 零外部依赖的轻量 VS Code LSP 客户端，直连本机 `ling lsp`
const vscode = require("vscode");
const { spawn, execFileSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

function resolveLingExecutable(configured) {
  if (configured && configured !== "ling") return configured;
  if (process.platform === "win32" && process.env.LOCALAPPDATA) {
    const localBin = path.join(process.env.LOCALAPPDATA, "ling", "ling.exe");
    if (fs.existsSync(localBin)) return localBin;
  } else {
    const unixCandidates = [
      path.join(os.homedir(), ".local", "bin", "ling"),
      path.join(os.homedir(), ".local", "ling", "ling"),
      "/usr/local/bin/ling",
    ];
    for (const cand of unixCandidates) {
      if (fs.existsSync(cand)) return cand;
    }
  }
  return configured || "ling";
}

class LingLspClient {
  constructor(execPath, diagCollection, useSelfhostLsp = true, outputChannel = null) {
    this.execPath = execPath;
    this.diagCollection = diagCollection;
    this.useSelfhostLsp = Boolean(useSelfhostLsp);
    this.outputChannel = outputChannel;
    this.proc = null;
    this.nextId = 1;
    this.pending = new Map();
    this.buf = Buffer.alloc(0);
    this.ready = false;
    this.stopped = false;
    this.restartCount = 0;
  }

  start() {
    this.stopped = false;
    try {
      const lspArgs = this.useSelfhostLsp ? ["--selfhost", "lsp"] : ["--rust", "lsp"];
      this.proc = spawn(this.execPath, lspArgs, { stdio: ["pipe", "pipe", "pipe"] });
    } catch (err) {
      if (this.outputChannel) this.outputChannel.appendLine(`[ling-lsp] 启动失败: ${err}`);
      return;
    }
    this.proc.on("error", (err) => {
      this.ready = false;
      if (this.outputChannel) this.outputChannel.appendLine(`[ling-lsp] 进程错误: ${err}`);
    });
    this.proc.stderr.on("data", (chunk) => {
      if (this.outputChannel) this.outputChannel.append(chunk.toString("utf8"));
    });
    this.proc.on("exit", (code) => {
      this.ready = false;
      this.proc = null;
      if (!this.stopped && this.restartCount < 3) {
        this.restartCount += 1;
        if (this.outputChannel) {
          this.outputChannel.appendLine(`[ling-lsp] 意外退出 (code=${code})，正在第 ${this.restartCount} 次自动重启...`);
        }
        setTimeout(() => {
          if (!this.stopped) this.start();
        }, 500 * this.restartCount);
      }
    });
    this.proc.stdout.on("data", (chunk) => this._onData(chunk));
    this.request("initialize", { processId: process.pid, rootUri: null, capabilities: {} })
      .then(() => {
        this.ready = true;
        this.restartCount = 0;
        this.notify("initialized", {});
        for (const doc of vscode.workspace.textDocuments) {
          if (doc.languageId === "ling") this.didOpen(doc);
        }
      })
      .catch(() => {});
  }

  stop() {
    this.stopped = true;
    if (this.proc) {
      try {
        this.proc.kill();
      } catch {}
      this.proc = null;
    }
  }

  _send(msg) {
    if (!this.proc || !this.proc.stdin.writable) return;
    const body = Buffer.from(JSON.stringify(msg), "utf8");
    const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, "utf8");
    this.proc.stdin.write(Buffer.concat([header, body]));
  }

  notify(method, params) {
    this._send({ jsonrpc: "2.0", method, params });
  }

  request(method, params) {
    return new Promise((resolve, reject) => {
      if (!this.proc || !this.proc.stdin.writable) return resolve(null);
      const id = this.nextId++;
      this.pending.set(id, { resolve, reject });
      this._send({ jsonrpc: "2.0", id, method, params });
      setTimeout(() => {
        if (this.pending.has(id)) {
          this.pending.delete(id);
          resolve(null);
        }
      }, 3000);
    });
  }

  _onData(chunk) {
    this.buf = Buffer.concat([this.buf, chunk]);
    while (true) {
      const idx = this.buf.indexOf("\r\n\r\n");
      if (idx === -1) break;
      const headerStr = this.buf.slice(0, idx).toString("utf8");
      const m = /Content-Length:\s*(\d+)/i.exec(headerStr);
      if (!m) {
        this.buf = this.buf.slice(idx + 4);
        continue;
      }
      const len = parseInt(m[1], 10);
      if (this.buf.length < idx + 4 + len) break;
      const bodyStr = this.buf.slice(idx + 4, idx + 4 + len).toString("utf8");
      this.buf = this.buf.slice(idx + 4 + len);
      try {
        const msg = JSON.parse(bodyStr);
        this._handleMessage(msg);
      } catch {}
    }
  }

  _handleMessage(msg) {
    if (msg.id !== undefined && this.pending.has(msg.id)) {
      const { resolve } = this.pending.get(msg.id);
      this.pending.delete(msg.id);
      resolve(msg.result);
      return;
    }
    if (msg.method === "textDocument/publishDiagnostics" && msg.params) {
      const uri = vscode.Uri.parse(msg.params.uri);
      const diags = (msg.params.diagnostics || []).map((d) => {
        const range = new vscode.Range(
          d.range.start.line,
          d.range.start.character,
          d.range.end.line,
          d.range.end.character
        );
        const sev =
          d.severity === 1
            ? vscode.DiagnosticSeverity.Error
            : vscode.DiagnosticSeverity.Warning;
        const vd = new vscode.Diagnostic(range, d.message, sev);
        vd.source = "ling";
        return vd;
      });
      this.diagCollection.set(uri, diags);
    }
  }

  didOpen(doc) {
    this.notify("textDocument/didOpen", {
      textDocument: {
        uri: doc.uri.toString(),
        languageId: "ling",
        version: doc.version,
        text: doc.getText(),
      },
    });
  }

  didChange(doc) {
    this.notify("textDocument/didChange", {
      textDocument: { uri: doc.uri.toString(), version: doc.version },
      contentChanges: [{ text: doc.getText() }],
    });
  }

  didSave(doc) {
    this.notify("textDocument/didSave", {
      textDocument: { uri: doc.uri.toString() },
    });
  }

  didClose(doc) {
    this.notify("textDocument/didClose", {
      textDocument: { uri: doc.uri.toString() },
    });
    this.diagCollection.delete(doc.uri);
  }
}

let client = null;
let lingTerminal = null;
const lastArgHistory = new Map();

function quoteShellArg(str) {
  if (process.platform === "win32") {
    return `"${String(str).replace(/"/g, '`"')}"`;
  }
  return `'${String(str).replace(/'/g, "'\\''")}'`;
}

function buildTerminalCommand(execPath, args) {
  const joinedArgs = args.map(quoteShellArg).join(" ");
  if (process.platform === "win32") {
    const exePart = execPath.includes(" ") ? `& ${quoteShellArg(execPath)}` : execPath;
    return joinedArgs ? `${exePart} ${joinedArgs}` : exePart;
  }
  return joinedArgs ? `${quoteShellArg(execPath)} ${joinedArgs}` : quoteShellArg(execPath);
}

function getOrCreateTerminal(cwd) {
  if (lingTerminal) {
    const alive = vscode.window.terminals.includes(lingTerminal);
    if (!alive) lingTerminal = null;
  }
  if (!lingTerminal) {
    lingTerminal = vscode.window.createTerminal({ name: "灵语 (Ling)", cwd });
  }
  lingTerminal.show(true);
  return lingTerminal;
}

function findProjectCwd(filePath) {
  const folder = vscode.workspace.getWorkspaceFolder(vscode.Uri.file(filePath));
  if (folder) return folder.uri.fsPath;
  let dir = path.dirname(filePath);
  for (let i = 0; i < 3; i++) {
    if (fs.existsSync(path.join(dir, ".env")) || fs.existsSync(path.join(dir, "ling.toml"))) {
      return dir;
    }
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return path.dirname(filePath);
}

function parseFlowsFromDocument(doc) {
  const flows = [];
  const text = doc.getText();
  const lines = text.split(/\r?\n/);
  // 仅匹配顶层（非缩进/非 `实现` 块内）的流程/函数，且兼容泛型参数 `《T》`
  const flowRe = /^(流程|函数)\s+([\u4e00-\u9fa5_a-zA-Z][\u4e00-\u9fa5_a-zA-Z0-9]*)(?:\s*《[^》]*》)?\s*[（(]([^）)]*)[）)]/;
  let braceDepth = 0;
  for (let lineIdx = 0; lineIdx < lines.length; lineIdx++) {
    const rawLine = lines[lineIdx];
    const codePart = rawLine.replace(/#.*$/, "");
    if (braceDepth === 0) {
      const m = flowRe.exec(rawLine);
      if (m) {
        const name = m[2];
        const rawParams = m[3].trim();
        const params = [];
        if (rawParams) {
          for (const seg of rawParams.split(/[,，]/)) {
            const s = seg.trim();
            if (!s) continue;
            const hasDefault = /[=＝]/.test(s);
            const colonSplit = s.split(/[:：]/);
            const pname = (colonSplit[0] || "").trim();
            const ptype = (colonSplit[1] || "文本").split(/[=＝]/)[0].trim();
            if (pname && pname !== "自身") params.push({ name: pname, type: ptype, hasDefault });
          }
        }
        flows.push({ name, params, line: lineIdx });
      }
    }
    for (const ch of codePart) {
      if (ch === "{" || ch === "｛") braceDepth += 1;
      else if (ch === "}" || ch === "｝") braceDepth = Math.max(0, braceDepth - 1);
    }
  }
  return flows;
}

async function ensureSavedLingDoc() {
  const editor = vscode.window.activeTextEditor;
  if (!editor || editor.document.languageId !== "ling") {
    vscode.window.showWarningMessage("请先打开一个 .ling 文件");
    return null;
  }
  if (editor.document.isUntitled) {
    vscode.window.showWarningMessage("请先保存当前未命名文件为 .ling 后再运行");
    return null;
  }
  if (editor.document.isDirty) {
    await editor.document.save();
  }
  return editor.document;
}

async function runLingFlowCommand(execPath, targetOpt) {
  const doc = await ensureSavedLingDoc();
  if (!doc) return;
  const filePath = doc.uri.fsPath;
  const flows = parseFlowsFromDocument(doc);
  let targetFlow = null;
  if (targetOpt && targetOpt.entry) {
    targetFlow = flows.find((f) => f.name === targetOpt.entry) || {
      name: targetOpt.entry,
      params: [],
    };
  } else if (flows.length > 0) {
    targetFlow = flows[0];
  }

  const cliArgs = ["run", filePath];
  if (targetFlow) {
    cliArgs.push("--entry", targetFlow.name);
    const requiredParams = targetFlow.params.filter((p) => !p.hasDefault);
    for (const p of requiredParams) {
      const histKey = `${filePath}::${targetFlow.name}::${p.name}`;
      const val = await vscode.window.showInputBox({
        title: `运行灵语流程：${targetFlow.name}`,
        prompt: `请输入参数「${p.name}」（类型：${p.type}）`,
        value: lastArgHistory.get(histKey) || "",
        placeHolder: `输入 ${p.name} 的值，按回车运行，按 Esc 取消`,
      });
      if (val === undefined) return;
      lastArgHistory.set(histKey, val);
      cliArgs.push("--arg", val);
    }
  }

  const cwd = findProjectCwd(filePath);
  const term = getOrCreateTerminal(cwd);
  term.sendText(buildTerminalCommand(execPath, cliArgs));
}

async function runLingSimpleCommand(execPath, subcmd, extraArgs = []) {
  const doc = await ensureSavedLingDoc();
  if (!doc) return;
  const filePath = doc.uri.fsPath;
  const cwd = findProjectCwd(filePath);
  const term = getOrCreateTerminal(cwd);
  term.sendText(buildTerminalCommand(execPath, [subcmd, filePath, ...extraArgs]));
}

function activate(context) {
  const cfg = vscode.workspace.getConfiguration("ling");
  const execPath = resolveLingExecutable(cfg.get("executablePath"));
  const useSelfhostLsp = cfg.get("useSelfhostLsp", true) !== false;
  const useSelfhostDap = cfg.get("useSelfhostDap", true) !== false;
  const diags = vscode.languages.createDiagnosticCollection("ling");
  const outChan = vscode.window.createOutputChannel("Ling Language Server");
  context.subscriptions.push(diags, outChan);

  client = new LingLspClient(execPath, diags, useSelfhostLsp, outChan);
  client.start();

  const toDocSymbol = (s) => {
    const r = new vscode.Range(
      s.range.start.line,
      s.range.start.character,
      s.range.end.line,
      s.range.end.character
    );
    const sr = s.selectionRange
      ? new vscode.Range(
          s.selectionRange.start.line,
          s.selectionRange.start.character,
          s.selectionRange.end.line,
          s.selectionRange.end.character
        )
      : r;
    const ds = new vscode.DocumentSymbol(s.name || "", s.detail || "", s.kind || vscode.SymbolKind.Function, r, sr);
    if (Array.isArray(s.children)) {
      ds.children = s.children.map(toDocSymbol);
    }
    return ds;
  };

  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument((doc) => {
      if (doc.languageId === "ling") client.didOpen(doc);
    }),
    vscode.workspace.onDidChangeTextDocument((ev) => {
      if (ev.document.languageId === "ling") client.didChange(ev.document);
    }),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (doc.languageId === "ling") client.didSave(doc);
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (doc.languageId === "ling") client.didClose(doc);
    }),
    vscode.languages.registerDocumentSymbolProvider("ling", {
      async provideDocumentSymbols(doc) {
        const res = await client.request("textDocument/documentSymbol", {
          textDocument: { uri: doc.uri.toString() },
        });
        if (!Array.isArray(res)) return [];
        return res.map(toDocSymbol);
      },
    }),
    vscode.languages.registerCompletionItemProvider(
      "ling",
      {
        async provideCompletionItems(doc, pos) {
          const res = await client.request("textDocument/completion", {
            textDocument: { uri: doc.uri.toString() },
            position: { line: pos.line, character: pos.character },
          });
          if (!res || !res.items) return [];
          return res.items.map((it) => {
            const ci = new vscode.CompletionItem(
              it.label,
              it.kind === 5
                ? vscode.CompletionItemKind.Field
                : it.kind === 3
                ? vscode.CompletionItemKind.Function
                : it.kind === 22
                ? vscode.CompletionItemKind.Struct
                : vscode.CompletionItemKind.Keyword
            );
            if (it.detail) ci.detail = it.detail;
            if (it.documentation) ci.documentation = new vscode.MarkdownString(it.documentation);
            return ci;
          });
        },
      },
      ".",
      "。",
      ":",
      "："
    ),
    vscode.languages.registerCodeLensProvider("ling", {
      provideCodeLenses(doc) {
        const lenses = [];
        const flows = parseFlowsFromDocument(doc);
        for (const f of flows) {
          const range = new vscode.Range(f.line, 0, f.line, 0);
          lenses.push(
            new vscode.CodeLens(range, {
              title: `▶ 运行 ${f.name}`,
              command: "ling.runFile",
              arguments: [{ entry: f.name }],
            }),
            new vscode.CodeLens(range, {
              title: "🌐 启动 API",
              command: "ling.serveFile",
              arguments: [{ entry: f.name }],
            })
          );
        }
        const lines = doc.getText().split(/\r?\n/);
        const testRe = /^\s*测试\s+["“]([^"”]+)["”]/;
        for (let i = 0; i < lines.length; i++) {
          if (testRe.test(lines[i])) {
            const range = new vscode.Range(i, 0, i, 0);
            lenses.push(
              new vscode.CodeLens(range, {
                title: "▶ 运行全部测试",
                command: "ling.testFile",
              })
            );
          }
        }
        return lenses;
      },
    }),
    vscode.commands.registerCommand("ling.runFile", (opt) =>
      runLingFlowCommand(execPath, opt)
    ),
    vscode.commands.registerCommand("ling.testFile", () =>
      runLingSimpleCommand(execPath, "test")
    ),
    vscode.commands.registerCommand("ling.serveFile", (opt) => {
      const extra = ["--watch"];
      if (opt && opt.entry) extra.push("--entry", opt.entry);
      return runLingSimpleCommand(execPath, "serve", extra);
    }),
    vscode.commands.registerCommand("ling.buildFile", () =>
      runLingSimpleCommand(execPath, "build")
    ),
    vscode.commands.registerCommand("ling.openRepl", () => {
      const editor = vscode.window.activeTextEditor;
      const cwd =
        editor && !editor.document.isUntitled
          ? findProjectCwd(editor.document.uri.fsPath)
          : undefined;
      const term = getOrCreateTerminal(cwd);
      term.sendText(buildTerminalCommand(execPath, ["repl"]));
    }),
    vscode.commands.registerCommand("ling.formatFile", async () => {
      await vscode.commands.executeCommand("editor.action.formatDocument");
    }),
    vscode.commands.registerCommand("ling.benchFile", () =>
      runLingSimpleCommand(execPath, "bench", ["-n", "200"])
    ),
    vscode.commands.registerCommand("ling.docFile", () =>
      runLingSimpleCommand(execPath, "doc")
    ),
    vscode.debug.registerDebugAdapterDescriptorFactory("ling", {
      createDebugAdapterDescriptor() {
        const dapArgs = useSelfhostDap ? ["--selfhost", "debug"] : ["--rust", "debug"];
        return new vscode.DebugAdapterExecutable(execPath, dapArgs);
      },
    }),
    vscode.languages.registerDocumentFormattingEditProvider("ling", {
      async provideDocumentFormattingEdits(doc) {
        // 先把最新编辑内容同步给 LSP，保证未保存的修改也能即时格式化
        if (client && client.ready) {
          client.didChange(doc);
          const edits = await client.request("textDocument/formatting", {
            textDocument: { uri: doc.uri.toString() },
            options: { tabSize: 4, insertSpaces: true },
          });
          if (Array.isArray(edits)) {
            return edits.map((e) => {
              const range = new vscode.Range(
                e.range.start.line,
                e.range.start.character,
                e.range.end.line,
                e.range.end.character
              );
              return vscode.TextEdit.replace(range, e.newText);
            });
          }
        }
        // LSP 未就绪时自动回退调用本机 `ling fmt`
        try {
          const tmpFile = path.join(
            os.tmpdir(),
            `ling_fmt_${process.pid}_${Date.now()}.ling`
          );
          fs.writeFileSync(tmpFile, doc.getText(), "utf8");
          try {
            const formatted = execFileSync(execPath, ["fmt", tmpFile], {
              encoding: "utf8",
              windowsHide: true,
            });
            if (formatted && formatted !== doc.getText()) {
              const lastLine = Math.max(0, doc.lineCount - 1);
              const lastCol = doc.lineAt(lastLine).text.length;
              const fullRange = new vscode.Range(0, 0, lastLine, lastCol);
              return [vscode.TextEdit.replace(fullRange, formatted)];
            }
          } finally {
            try {
              fs.unlinkSync(tmpFile);
            } catch {}
          }
        } catch {}
        return [];
      },
    }),
    vscode.languages.registerHoverProvider("ling", {
      async provideHover(doc, pos) {
        const res = await client.request("textDocument/hover", {
          textDocument: { uri: doc.uri.toString() },
          position: { line: pos.line, character: pos.character },
        });
        if (!res || !res.contents || !res.contents.value) return null;
        return new vscode.Hover(new vscode.MarkdownString(res.contents.value));
      },
    }),
    vscode.languages.registerDefinitionProvider("ling", {
      async provideDefinition(doc, pos) {
        const res = await client.request("textDocument/definition", {
          textDocument: { uri: doc.uri.toString() },
          position: { line: pos.line, character: pos.character },
        });
        if (!res || !res.uri || !res.range) return null;
        return new vscode.Location(
          vscode.Uri.parse(res.uri),
          new vscode.Range(
            res.range.start.line,
            res.range.start.character,
            res.range.end.line,
            res.range.end.character
          )
        );
      },
    }),
    vscode.languages.registerReferenceProvider("ling", {
      async provideReferences(doc, pos) {
        if (client && client.ready) client.didChange(doc);
        const res = await client.request("textDocument/references", {
          textDocument: { uri: doc.uri.toString() },
          position: { line: pos.line, character: pos.character },
          context: { includeDeclaration: true },
        });
        if (!Array.isArray(res)) return [];
        return res.map(
          (loc) =>
            new vscode.Location(
              vscode.Uri.parse(loc.uri),
              new vscode.Range(
                loc.range.start.line,
                loc.range.start.character,
                loc.range.end.line,
                loc.range.end.character
              )
            )
        );
      },
    }),
    vscode.languages.registerRenameProvider("ling", {
      async prepareRename(doc, pos) {
        if (client && client.ready) client.didChange(doc);
        const res = await client.request("textDocument/prepareRename", {
          textDocument: { uri: doc.uri.toString() },
          position: { line: pos.line, character: pos.character },
        });
        if (!res || !res.range) return null;
        return {
          range: new vscode.Range(
            res.range.start.line,
            res.range.start.character,
            res.range.end.line,
            res.range.end.character
          ),
          placeholder: res.placeholder,
        };
      },
      async provideRenameEdits(doc, pos, newName) {
        if (client && client.ready) client.didChange(doc);
        const res = await client.request("textDocument/rename", {
          textDocument: { uri: doc.uri.toString() },
          position: { line: pos.line, character: pos.character },
          newName,
        });
        if (!res || !res.changes) return null;
        const wsEdit = new vscode.WorkspaceEdit();
        for (const [uriStr, edits] of Object.entries(res.changes)) {
          const uri = vscode.Uri.parse(uriStr);
          for (const e of edits) {
            wsEdit.replace(
              uri,
              new vscode.Range(
                e.range.start.line,
                e.range.start.character,
                e.range.end.line,
                e.range.end.character
              ),
              e.newText
            );
          }
        }
        return wsEdit;
      },
    }),
    vscode.languages.registerCodeActionsProvider("ling", {
      async provideCodeActions(doc, range, context) {
        if (client && client.ready) client.didChange(doc);
        const res = await client.request("textDocument/codeAction", {
          textDocument: { uri: doc.uri.toString() },
          range: {
            start: { line: range.start.line, character: range.start.character },
            end: { line: range.end.line, character: range.end.character },
          },
          context: {
            diagnostics: (context.diagnostics || []).map((d) => ({
              message: d.message,
            })),
          },
        });
        if (!Array.isArray(res)) return [];
        return res.map((a) => {
          const action = new vscode.CodeAction(
            a.title,
            vscode.CodeActionKind.QuickFix
          );
          action.isPreferred = Boolean(a.isPreferred);
          if (a.edit && a.edit.changes) {
            const wsEdit = new vscode.WorkspaceEdit();
            for (const [uriStr, edits] of Object.entries(a.edit.changes)) {
              const uri = vscode.Uri.parse(uriStr);
              for (const e of edits) {
                wsEdit.replace(
                  uri,
                  new vscode.Range(
                    e.range.start.line,
                    e.range.start.character,
                    e.range.end.line,
                    e.range.end.character
                  ),
                  e.newText
                );
              }
            }
            action.edit = wsEdit;
          }
          return action;
        });
      },
    })
  );
}

function deactivate() {
  if (client) client.stop();
}

module.exports = { activate, deactivate };
