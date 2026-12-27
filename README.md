<div align="center">

# 📚 S7-Endnote-Word-MCP

**Search your EndNote library, insert citations in Word, and check the saved document.**

🇬🇧 **English** · [🇨🇳 简体中文](README.zh-CN.md)

🦀 **Rust** · 🔌 **MCP over stdio** · 🪟 **WSL + Windows** · 📦 **v0.6.0** · [⚖️ MIT](LICENSE)

[🚀 Quick start](#start) · [💬 Try it](#try) · [🧰 50 tools](#tools) · [🤝 Collaboration](#share) · [🛠️ Troubleshooting](#help)

</div>

**EndNote Bridge** lets an AI client work with your local EndNote library. The server runs in WSL. A Windows helper asks Word's EndNote **Cite While You Write (CWYW)** add-in to format a copy of your manuscript. You can then edit and update those citations in Word.

> 💬 *“Check the citations in Draft.docx against my library. Show me the unresolved references and leave the document unchanged.”*

| What you need | What to expect |
| --- | --- |
| 🔎 **Audit a draft** | Compare embedded records with the library. Flag missing matches, duplicate candidates and record number conflicts. |
| ✍️ **Cite a paper** | Preview the exact passage and paper, insert a native citation, then verify the saved copy. |
| 📑 **Convert a manuscript** | Map mixed citations to the bibliography. Get a separate library by default and a review copy if matches are uncertain. |
| 🎨 **Change styles** | Preview an installed style, save a new copy and check electronic page numbers. |
| 🤝 **Work with a coauthor** | Time Word updates, prepare a copy for batch editing and export a matching project library with permission. |

<a id="start"></a>

## 🚀 Quick start

### 1️⃣ Check your setup

| Component | Requirements |
| --- | --- |
| 🐧 WSL | x86-64 Linux with Windows interoperability and `wslpath`. Tested on Ubuntu 24.04. |
| 🪟 Windows | Interactive desktop with Word, EndNote and CWYW installed. Tested with Word 16.0 and EndNote 21.5. |
| 🦀 Build tools | Rust 1.92+ with Cargo and rustup. On Ubuntu, install `build-essential`, `pkg-config`, `libsqlite3-dev`, `libssl-dev` and `gcc-mingw-w64-x86-64`. |
| 📂 Working files | An existing folder for manuscripts and an EndNote library on a local Windows drive. Keep the matching `.enl` and `.Data` together. |

### 2️⃣ Build both programs

Run these commands at the repository root in WSL. Keep `endnote-bridge` and `endnote-desktop.exe` in the same directory.

~~~bash
rustup target add x86_64-pc-windows-gnu
export CARGO_TARGET_DIR="$PWD/target"
cargo build --release --locked
cargo build --release --locked --manifest-path desktop/Cargo.toml --target x86_64-pc-windows-gnu
cp "$CARGO_TARGET_DIR/release/endnote-bridge" .
cp "$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/endnote-desktop.exe" .
./endnote-bridge --version
~~~

### 3️⃣ Connect your client in read-only mode

Replace both paths below. Use a fresh output directory each time. The generated configuration contains absolute paths for this computer.

~~~bash
./endnote-bridge clients --read-only \
  --root "/mnt/c/Papers" \
  --library "/mnt/c/References/Example.enl" \
  --out client-config
~~~

| Client | How to connect | Example |
| --- | --- | --- |
| 🤖 Codex in WSL | Copy the `[mcp_servers.endnote_bridge]` section from `client-config/codex.toml` into your active Codex configuration. | [TOML](examples/codex.example.toml) |
| 💬 Claude Code in WSL | Use `claude --mcp-config client-config/claude.json` for one session. | [JSON](examples/claude.example.json) |
| 🪟 Windows stdio client | Copy the `endnote_bridge` entry from `client-config/windows.json` into `mcpServers`. Check the WSL distribution name. | [JSON](examples/windows.example.json) |

To try a one-off connection without editing client settings, run `./endnote-bridge launch client-config codex` or `./endnote-bridge launch client-config claude`. Choose one connection method per client.

### 4️⃣ Check the connection

Ask your client to call `list_documents`, search for a known DOI with `search_endnote`, and run `audit_citations` on a file from the list.

| Mode | Tools | How to select it |
| --- | ---: | --- |
| 🔒 Read-only | 19 | Keep `--read-only` for search, inspection and citation previews. |
| ✍️ Full access | 50 | Use an `.enl` library, remove `--read-only` from the server arguments and reconnect. |

> [!IMPORTANT]
> Save your work before editing. Open the intended library in EndNote and confirm that the EndNote tab is visible in Word. Let only one client control the desktop at a time.

<a id="try"></a>

## 💬 Try it on a manuscript

### 🔍 Find a paper and preview a citation

> In Methods.docx, find “Sequences were aligned with MAFFT”. Look up DOI `10.1093/molbev/mst010` in my library and show the insertion point. Wait for my approval before saving a new copy.

<details>
<summary>🏷️ Insert repeated citations with a marker</summary>

Put `[[cite:mafft]]` in the document wherever the paper should appear. Call `preview_markers` with the following arguments.

~~~json
{
  "document": "Methods.docx",
  "aliases": { "mafft": ["10.1093/molbev/mst010"] }
}
~~~

Check every match. If the preview returns `needs_resolution`, review `issues` first. After approval, use `apply_citations` in the same full-access session. Replace `<preview_token>` with the returned token and choose an unused output filename.

~~~json
{
  "document": "Methods.docx",
  "token": "<preview_token>",
  "output": "Methods-cited.docx"
}
~~~

Look for `status=verified`. Call `verify_citations` with the same arguments to recheck the file. Restarting the server clears citation plans, so preview again after reconnecting.

</details>

### 📑 Convert a whole draft

> Convert Draft.docx using local records only. Give this manuscript its own library. Preserve uncertain text and list the references I need to check.

1. **Inspect.** Run `analyze_manuscript` and `map_citations` to locate groups and bibliography entries.
2. **Preview.** Call `preview_conversion`. For local-only matching, pass `"offline": true` to both preview and conversion.
3. **Convert.** Once authorized, call `convert_manuscript` and track the returned task with `get_task_status`.
4. **Review.** For `review`, inspect `Unresolved_References.xlsx` or `get_report`. For `blocked`, resolve the reported issue before `resume_task`.

Writing to an existing library requires explicit authorization, `target_library` and `allow_existing=true`. Check the resulting layout and the accuracy of each citation before submitting.

<a id="share"></a>

## 🤝 Share a document with a coauthor

- ⏱️ **Slow updates?** `profile_refresh` measures three Word updates on a disposable copy and reports changes in library associations. Timings include checks and saving.
- 📝 **Editing many citations?** `optimize_refresh` creates a **Numbered** copy with Instant Formatting off. Temporary braces can appear until you click **Update Citations and Bibliography**.
- 📦 **Sharing the library?** Close the dedicated manuscript library first. With explicit permission, `export_collaboration` packages the document and eligible library locally. Review the archive for private data before sharing.
- 📬 **Receiving a package?** Extract everything into a new folder, keep the `.enl` file beside its `.Data` folder, then open the library before opening the document.

<a id="tools"></a>

## 🧰 Tool reference

<details>
<summary>🗂️ Browse all 50 tools by task</summary>

| Task | MCP tools |
| --- | --- |
| 🔍 Search and audit | `list_documents` · `read_manuscript` · `search_endnote` · `get_reference` · `audit_citations` · `audit_evidence` |
| 📑 Manuscripts | `analyze_manuscript` · `extract_references` · `map_citations` · `extract_traveling_library` · `validate_manuscript` |
| ✍️ Citations | `probe_word` · `preview_markers` · `preview_citations` · `apply_citations` · `stage_citations` · `verify_citations` · `repair_citation_fields` · `preview_edits` · `apply_edits` |
| 📥 Metadata and imports | `lookup_metadata` · `probe_endnote_import` · `preview_import` · `import_into_endnote` · `inspect_import_dialogs` · `verify_import` |
| 🏛️ Libraries | `list_libraries` · `inspect_library` · `deduplicate_library` · `create_library` · `open_library` · `bind_library` |
| 🔄 Conversion | `preview_conversion` · `convert_manuscript` · `migrate_references` · `batch_convert` |
| 📋 Tasks | `list_tasks` · `get_task_status` · `get_report` · `resolve_conflicts` · `resume_task` · `cancel_task` |
| 🎨 Styles | `list_styles` · `inspect_style` · `preview_style` · `change_style` · `validate_style` |
| 🤝 Collaboration | `profile_refresh` · `optimize_refresh` · `export_collaboration` |

</details>

📖 [Tool schemas](src/tools.json) · [Citation placement](docs/CITATIONS.md) · [Imports and recovery](docs/IMPORT.md) · [Manuscript conversion](docs/MANUSCRIPTS.md) · [Build and test](docs/TESTS.md)

The detailed guides are in Chinese. The repository includes synthetic tests and [two public sample records](acceptance.json).

<a id="help"></a>

## 🛠️ Troubleshooting

| Symptom | First check |
| --- | --- |
| **EndNote Error** while updating | Run `audit_citations`. If it reports `detached_display`, write a repaired copy with `repair_citation_fields` and update that copy with in-text links off. |
| Only 19 tools appear | Inspect the active server arguments for `--read-only`. |
| The document list is empty | Check `--root`. The list covers one folder at a time. Use project-relative filenames. |
| Word cannot format citations | Keep both executables together, check WSL interoperability and run `probe_word` in full mode. |
| An import appears stuck | Check `inspect_import_dialogs` and `verify_import` with the original token. Avoid resending a pending batch. |

## 🔐 Privacy and scope

The server communicates over stdio. Online lookups send public identifiers to Crossref, OpenAlex, DataCite or Europe PMC. Text and records returned by MCP may enter your AI client's context. Limit access to the necessary files and keep generated settings, task data, reports and archives private.

Editing covers main document paragraphs and ordinary tables. Review footnotes, endnotes, text boxes and complex layouts manually. A verified citation field confirms the record and placement. You still need to check whether the paper supports the claim.

[⚖️ MIT license](LICENSE) · [📜 Third-party notices](THIRD-PARTY.txt) · [🇨🇳 中文说明](README.zh-CN.md)
