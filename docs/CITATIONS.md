# Word 插引接口与命令行

## 接口

| MCP 工具 | 用途 |
| --- | --- |
| probe_word | 在空白文档检查桌面插件及格式化命令 |
| search_endnote | 按题名关键词、首作者姓、年份、期刊、DOI 或库内记录号检索 |
| read_manuscript | 分页读取正文、表格、段落号和已有引文，可按片段搜索。对象占位字符 U+FFFC 代表域等不可直接编辑的内容 |
| preview_citations | 一次提交多个定位及记录，返回每处上下文、拟引文献、预计域数与 token，不写稿件 |
| apply_citations | 使用同一会话的预览 token 和全新输出文件名，调用原生插件并回读验证 |

MCP 使用本地 stdio，文档名相对于指定的稿件目录，初始库路径由启动配置设定，bind_library 可更换会话库。插引与核查只读本地题录。导入预览中的 DOI 查询可能访问 Crossref、OpenAlex 或 DataCite。调用工具时返回的正文片段及文献信息会进入所用 AI 客户端的上下文。只给客户端指定必要的项目目录和库。

### 定位规则

下面是计划文件的 JSON 示例，文字和编号均为演示。实际使用时 Agent 从当前稿件、当前库生成计划。选择完整且唯一的原文片段。段落号 paragraph 从 1 开始，可省略。同段有多处相同文字时，同时指定 paragraph 与 occurrence，后者表示该段内从 1 起算的第几次匹配。默认在片段末尾插入，可把句末标点留在片段之外。上标引用或中文不需前置空格时给出 space 为 false。

```json
[
  {"anchor":"using the maximum likelihood method","refs":["#14","#9"]},
  {"paragraph":27,"anchor":"[12]","mode":"replace","refs":["#33"]},
  {"anchor":"样本的遗传多样性","space":false,"refs":["#8"]}
]
```

refs 也接受完整 DOI 或完整题名。关键词仅用于检索。出现重复匹配时核对记录后再指定本库的 #编号。每个位置只提交一次。preview_markers 可自动展开全部显式标记，见 [使用说明](../README.zh-CN.md)。程序回读每一组的嵌入记录，允许期刊样式调整组内顺序。已有引文优先比对 DOI，新引文还须匹配记录号。无 DOI 时核对题名和年份。检查原有与新增的组数、正文中对象的位置、非空文献表、修订开关和原有样式。正文比较忽略空白，不做像素级版面检查。验证引用是否支持具体论断由 Agent 根据论文内容完成。

## 命令行

在工具目录使用以下命令，替换示例路径。MCP 与命令行共享相同的读写逻辑。

```bash
BRIDGE="$PWD/endnote-bridge"
ROOT="/mnt/c/Papers"
LIB="/mnt/d/EndNote/MyLibrary.enl"
DOC="$ROOT/Manuscript.docx"
PLAN="$ROOT/placements.json"
"$BRIDGE" inspect "$DOC" --summary
"$BRIDGE" search --library "$LIB" "phylogenomic"
"$BRIDGE" preview "$DOC" --library "$LIB" --plan "$PLAN"
"$BRIDGE" apply "$DOC" --library "$LIB" --plan "$PLAN" --token "替换为上步返回的token" --output "$ROOT/Manuscript-cited.docx"
```

在源码目录中执行 `cargo test --locked` 可运行离线测试。首次编译需下载 Cargo.lock 中的依赖。

## 适用范围和排障

- 支持普通 docx 的主文档，包括正文、普通表格和图注段落。暂不处理页眉、页脚、脚注、尾注和文本框里的引文。插入点必须在普通文字中，避开修订标记内部、超链接及受保护控件。此处的插引接口保留已有域。向已有组追加记录请使用[组内编辑](MANUSCRIPTS.md)中的 `preview_edits` 和 `apply_edits`。
- 插引模块按 EndNote 现代库的 SQLite 结构读取临时快照。新增记录请使用 README 中的导入工具。若库被锁定、结构不同或同步频繁，请在当前电脑从该库导出含原始记录号的 EndNote XML，换用 XML 文件作为检索输入，格式化时仍打开对应原库。换库或换电脑后重新检索，避免复用旧的记录号。
- 沿用已有样式，新稿使用 EndNote 默认样式。仅支持一个文末文献表和默认大括号临时引文。遇到预存未格式化引文时，先用 EndNote 更新它们。Word 处理副本时，会暂时关闭修订跟踪，保存前恢复，不接受或拒绝原有修订。新插入的引文不会标为文字修订。
- 若找不到同目录的 endnote-desktop.exe 或系统 wslpath，请检查 WSL 能否调用 Windows 程序。Word 文件应位于本地盘，如 /mnt/c。插件检查失败时先确认 EndNote 库已打开，Word 已加载 CWYW 的 COM 加载项和全局模板。宏名 ENFormatBibliography 来自现有桌面实践，具体可用性由本机探测。
- 若 Word 或 EndNote 等待交互，检查窗口和库匹配情况。超时后仅关闭本工具的工作副本，确认状态后再试。意外超时可能留有 Word 进程或临时目录。原稿始终作为输入，输出须使用新名字。
- 命令行另有 stage，可用与 apply 相同的参数生成以 .pending.docx 结尾的临时引文副本。它不产生原生新域。仅在明确选择手动更新时使用。在 Word 用 EndNote 的 Update Citations and Bibliography 更新并保存后，使用 verify 配合原稿、库、原计划与 --output 指定的更新稿核验，verify 不需要 token。此流程不会冒充全自动成功。

## 技术依据

- [EndNote 官方对临时引文和格式化引文的说明](https://docs.endnote.com/docs/endnote/2025/windows/v1/content/09word/forms_of_citations_word.htm)
- [EndNote 官方对记录号和临时引文组成的说明](https://docs.endnote.com/docs/endnote/2025/v1/windows/en/content/09word/components_ofatempcite.htm)
- [Microsoft 关于 WSL 调用 Windows 程序的说明](https://learn.microsoft.com/en-us/windows/wsl/filesystems)
- [Word Application.Run](https://learn.microsoft.com/en-us/office/vba/api/word.application.run)
- [Codex MCP 配置](https://developers.openai.com/codex/mcp/) 和 [Claude Code MCP 配置](https://code.claude.com/docs/en/mcp)
- 桌面插件调用方式和文献库结构参考 [felimet 的 EndNote for Word](https://github.com/felimet/endnote-for-word) 和 [Breathay 的 EndNote CWYW](https://github.com/Breathay/endnote-cwyw)。本包独立实现，不含第三方专有软件、样式或用户文稿。
