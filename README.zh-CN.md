<div align="center">

# 📚 S7-Endnote-Word-MCP

**让 AI 查找 EndNote 文献，在 Word 中插入可更新的引文，并核对保存结果。**

[🇬🇧 English](README.md) · 🇨🇳 **简体中文**

🦀 **Rust** · 🔌 **MCP 标准输入输出** · 🪟 **WSL + Windows** · 📦 **v0.6.0** · [⚖️ MIT](LICENSE)

[🚀 快速上手](#start) · [💬 实战示例](#try) · [🧰 50 个工具](#tools) · [🤝 多人协作](#share) · [🛠️ 常见问题](#help)

</div>

**EndNote Bridge** 让 AI 客户端通过 MCP 使用本地 EndNote 文献库。服务在 WSL 中运行，Windows 组件调用 Word 的 **Cite While You Write（CWYW）** 插件，在稿件副本中生成原生引文域。你可以继续用 Word 和 EndNote 编辑引文、更新参考文献表。

> 💬 “对照我的文献库检查《初稿.docx》里的引文，把匹配不上的文献列出来。只检查，保留原稿。”

| 你想做什么 | 可以得到什么 |
| --- | --- |
| 🔎 **核查引文** | 对照文献库检查内嵌题录，列出找不到的文献、重复候选和记录号冲突。 |
| ✍️ **插入文献** | 先查看原文位置和候选论文，确认后插入原生引文，并回读核对新稿。 |
| 📑 **转换整篇稿件** | 将混合引文与文末书目对应起来。默认每篇新建独立库，有疑点时交付校对稿和问题清单。 |
| 🎨 **更换期刊样式** | 预览本机已安装的样式，另存新稿，再检查电子页码。 |
| 🤝 **与同事协作** | 测量 Word 更新耗时，生成适合批量编辑的副本，获得授权后打包配套文献库。 |

<a id="start"></a>

## 🚀 快速上手

### 1️⃣ 检查运行环境

| 组件 | 要求 |
| --- | --- |
| 🐧 WSL | x86-64 Linux，启用 Windows 互操作，能运行 `wslpath`。已在 Ubuntu 24.04 测试。 |
| 🪟 Windows | 可交互的桌面环境，已安装 Word、EndNote 和 CWYW。已在 Word 16.0 与 EndNote 21.5 测试。 |
| 🦀 编译工具 | Rust 1.92 或更新版、Cargo 和 rustup。Ubuntu 还需安装 `build-essential`、`pkg-config`、`libsqlite3-dev`、`libssl-dev` 和 `gcc-mingw-w64-x86-64`。 |
| 📂 稿件和文献库 | 使用 Windows 本地盘上已有的稿件目录和文献库。将同名的 `.enl` 文件和 `.Data` 文件夹放在一起。 |

### 2️⃣ 编译两个程序

在 WSL 中进入仓库根目录，执行以下命令。编译完成后，请将 `endnote-bridge` 和 `endnote-desktop.exe` 放在同一目录。

~~~bash
rustup target add x86_64-pc-windows-gnu
export CARGO_TARGET_DIR="$PWD/target"
cargo build --release --locked
cargo build --release --locked --manifest-path desktop/Cargo.toml --target x86_64-pc-windows-gnu
cp "$CARGO_TARGET_DIR/release/endnote-bridge" .
cp "$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/endnote-desktop.exe" .
./endnote-bridge --version
~~~

### 3️⃣ 先以只读模式接入

将下方两个示例路径换成自己的稿件目录和文献库。每次生成配置都要使用新的输出目录。生成的配置包含本机绝对路径，请妥善保管。

~~~bash
./endnote-bridge clients --read-only \
  --root "/mnt/c/Papers" \
  --library "/mnt/c/References/Example.enl" \
  --out client-config
~~~

| 客户端 | 接入方式 | 配置模板 |
| --- | --- | --- |
| 🤖 WSL 中的 Codex | 将 `client-config/codex.toml` 中的 `[mcp_servers.endnote_bridge]` 段落加入当前账号的配置。 | [TOML](examples/codex.example.toml) |
| 💬 WSL 中的 Claude Code | 运行 `claude --mcp-config client-config/claude.json`，在本次会话加载服务。 | [JSON](examples/claude.example.json) |
| 🪟 Windows 标准输入输出客户端 | 将 `client-config/windows.json` 中的 `endnote_bridge` 条目加入 `mcpServers`，核对 WSL 发行版名称。 | [JSON](examples/windows.example.json) |

只想临时试用时，可以运行 `./endnote-bridge launch client-config codex` 或 `./endnote-bridge launch client-config claude`。同一个客户端选择一种接入方式即可。

### 4️⃣ 验证连接

让 AI 调用 `list_documents` 列出稿件，用 `search_endnote` 搜索库中已有的 DOI，再选一份列出的文稿运行 `audit_citations`。

| 模式 | 工具数 | 如何启用 |
| --- | ---: | --- |
| 🔒 只读 | 19 | 保留 `--read-only`，可检索文献、检查稿件和预览插引。 |
| ✍️ 完整 | 50 | 使用 `.enl` 文献库，从服务启动参数中移除 `--read-only`，再重新连接。 |

> [!IMPORTANT]
> 编辑前先保存工作，在 EndNote 中打开目标库，确认 Word 中能看到 EndNote 选项卡。一次只让一个客户端操作桌面。

<a id="try"></a>

## 💬 实战示例

### 🔍 找到论文，预览插引位置

> 在 Methods.docx 中找到“使用 MAFFT 进行多序列比对”，检索 DOI 为 `10.1093/molbev/mst010` 的论文。先给我看候选文献和插入位置，等我确认后另存新稿。

<details>
<summary>🏷️ 同一篇论文引用多次，如何用标记批量插入？</summary>

在需要引用这篇论文的地方写入 `[[cite:mafft]]`，再向 `preview_markers` 传入以下参数。

~~~json
{
  "document": "Methods.docx",
  "aliases": { "mafft": ["10.1093/molbev/mst010"] }
}
~~~

核对每一处匹配。若返回 `needs_resolution`，先查看 `issues`。确认后，在同一个完整权限会话中调用 `apply_citations`。将 `<preview_token>` 换成刚才返回的令牌，输出文件名必须尚未使用。

~~~json
{
  "document": "Methods.docx",
  "token": "<preview_token>",
  "output": "Methods-cited.docx"
}
~~~

看到 `status=verified` 后，可用相同参数调用 `verify_citations` 再次核对。插引计划仅保存在当前服务进程的内存中，重启后需重新预览。

</details>

### 📑 将整篇稿件转为 EndNote 引文

> 用本地题录把《初稿.docx》转换为 EndNote 稿件，为这篇文章单独建库。无法唯一匹配的地方保留原文，另列需要我核对的文献。

1. **检查稿件。** 用 `analyze_manuscript` 和 `map_citations` 查看引文组、出现位置和书目对应关系。
2. **预览匹配。** 调用 `preview_conversion`。只使用本地数据时，预览和转换两步都传入 `"offline": true`。
3. **执行转换。** 获得授权后调用 `convert_manuscript`，用返回的任务编号调用 `get_task_status` 查看进度。
4. **核对疑点。** 状态为 `review` 时，查看 `Unresolved_References.xlsx` 或调用 `get_report`。遇到 `blocked` 时，先解决提示的问题，再调用 `resume_task`。

写入已有库需要明确授权，同时指定 `target_library` 和 `allow_existing=true`。投稿前请检查版面，并逐项确认论文与引文的对应关系。

<a id="share"></a>

## 🤝 与同事共享稿件

- ⏱️ **更新很慢？** `profile_refresh` 在临时副本上连续运行三次 Word 更新，记录文献库关联变化。计时包含等待稳定和保存的时间。
- 📝 **需要批量插引？** `optimize_refresh` 生成采用 **Numbered** 样式并关闭即时格式化的副本。编辑时出现临时花括号属正常现象。完成一批后点击 **Update Citations and Bibliography** 统一更新。
- 📦 **需要一起发送文献库？** 先关闭这篇稿件的专用库。获得明确授权后，`export_collaboration` 将符合条件的库和稿件打包到本地。分享前请检查库内笔记和历史数据。
- 📬 **收到协作包？** 完整解压到新目录，保留同名的 `.enl` 文件和 `.Data` 文件夹。先打开配套库，再打开 Word 稿件。

<a id="tools"></a>

## 🧰 工具速查

<details>
<summary>🗂️ 展开全部 50 个工具，按任务查找</summary>

| 任务 | MCP 工具 |
| --- | --- |
| 🔍 检索与审计 | `list_documents` · `read_manuscript` · `search_endnote` · `get_reference` · `audit_citations` · `audit_evidence` |
| 📑 稿件解析 | `analyze_manuscript` · `extract_references` · `map_citations` · `extract_traveling_library` · `validate_manuscript` |
| ✍️ 插引与编辑 | `probe_word` · `preview_markers` · `preview_citations` · `apply_citations` · `stage_citations` · `verify_citations` · `repair_citation_fields` · `preview_edits` · `apply_edits` |
| 📥 题录与导入 | `lookup_metadata` · `probe_endnote_import` · `preview_import` · `import_into_endnote` · `inspect_import_dialogs` · `verify_import` |
| 🏛️ 文献库管理 | `list_libraries` · `inspect_library` · `deduplicate_library` · `create_library` · `open_library` · `bind_library` |
| 🔄 整稿转换 | `preview_conversion` · `convert_manuscript` · `migrate_references` · `batch_convert` |
| 📋 任务管理 | `list_tasks` · `get_task_status` · `get_report` · `resolve_conflicts` · `resume_task` · `cancel_task` |
| 🎨 样式管理 | `list_styles` · `inspect_style` · `preview_style` · `change_style` · `validate_style` |
| 🤝 跨电脑协作 | `profile_refresh` · `optimize_refresh` · `export_collaboration` |

</details>

📖 [工具参数定义](src/tools.json) · [引文定位与插入](docs/CITATIONS.md) · [导入与恢复](docs/IMPORT.md) · [整稿转换](docs/MANUSCRIPTS.md) · [构建与测试](docs/TESTS.md)

仓库提供合成测试数据和[两条公开示例题录](acceptance.json)，可用于独立测试。

<a id="help"></a>

## 🛠️ 常见问题

| 遇到的情况 | 优先检查 |
| --- | --- |
| 更新引文时弹出 **EndNote Error** | 运行 `audit_citations`。若报告 `detached_display`，用 `repair_citation_fields` 生成修复副本，保持文内超链接关闭，再更新该副本。 |
| 只显示 19 个工具 | 查看当前服务启动参数中是否包含 `--read-only`。 |
| 稿件列表是空的 | 检查 `--root` 指向的目录。每次只列一层，文档名使用项目相对路径。 |
| Word 无法格式化引文 | 确认两个程序位于同一目录，检查 WSL 互操作，再用完整模式运行 `probe_word`。 |
| 文献导入似乎卡住了 | 用原令牌调用 `inspect_import_dialogs` 和 `verify_import`。待处理批次请勿重复投递。 |

## 🔐 隐私与适用范围

服务通过标准输入输出通信。联网核对时，公开标识符可能发送至 Crossref、OpenAlex、DataCite 或 Europe PMC。MCP 返回的正文片段和题录可能进入 AI 客户端的上下文。请只授权必要的目录和文献库，妥善保管配置、任务数据、报告和协作包。

支持编辑主文档正文和普通表格。脚注、尾注、文本框及复杂排版需要人工复核。引文验证可以核对题录和位置，论文是否支持具体论断仍需阅读原文判断。

[⚖️ MIT 许可证](LICENSE) · [📜 第三方声明](THIRD-PARTY.txt) · [🇬🇧 English](README.md)
