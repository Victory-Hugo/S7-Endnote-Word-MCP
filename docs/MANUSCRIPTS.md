# 整稿转换和协作

## 快速开始

将服务的 `--root` 设为稿件目录，`--library` 设为可读的源库。保持 EndNote 21 在桌面运行。所有稿件和输出使用项目相对路径。请先保存个人工作，桌面自动化期间请勿切换窗口。

1. 用 `analyze_manuscript` 检查原稿。用 `extract_references`、`map_citations` 和 `extract_traveling_library` 分页查看文献、引用组及去重后的内嵌记录。段落和组从 1 开始，字符偏移从 0 开始。
2. `preview_conversion` 检查题名与标识符。仅处理本地资料时传 `offline=true`。无歧义的本地库记录优先于不完整的内嵌记录。允许联网时，本地缺失的 DOI 可通过 Crossref、OpenAlex 和 DataCite 核对。后两者的候选需要复核。`lookup_metadata` 也可按 PMID 或 PMCID 经 Europe PMC 查 DOI。仅发送标识符。公开题录缓存在 WSL 状态目录，默认保留 30 天。
3. 对明确授权转换的稿件，调用 `convert_manuscript`。可直接传以下参数。服务内后台任务需保持 MCP 会话运行。可以省略 style 保留原样式。指定样式需要文档已有 EN.Layout。

   ~~~json
   {"document":"原稿.docx","offline":true,"style":"Numbered","background":true}
   ~~~
4. 使用返回的 task 调用 `get_task_status`，或用 `list_tasks` 查询。每篇默认建立独立子目录和库。成功写入后核对实际引文位置、记录、样式及文献表，输出 Word、核验报告和可用的 PDF。多库同开时仅支持期刊文献显式绑定，不自动执行可能弹出重名选择框的取消格式测试。独立复验可只打开目标库后用 check-cwyw。
5. `review` 表示需人工核对。请在校对稿中对照原文，阅读 Unresolved_References.xlsx 或 `get_report`。疑点涉及一组中的某个编号时整组保留。混合编号在校对稿中可能重复。未解决的原生域或临时域会导致整篇保留原文，防止 CWYW 误刷新。用 `resolve_conflicts` 提交已确认的编号和完整 publication。修订基于最初原稿重新生成，复用已导入记录。旧校对稿上的人工改动不会自动合入。
6. `blocked` 表示未通过检查。处理窗口、路径或库问题后用 `resume_task` 继续。导入结果不明时保留原 token，禁止重复投递。`cancel_task` 在阶段边界生效，已完成的库写入不会撤销。任务保存在 XDG_STATE_HOME 下的 endnote-bridge/conversion，默认位于 ~/.local/state。报告和状态可能包含私人题录，请勿随意共享。

## 协作与更新速度

- `profile_refresh` 在临时副本上连续运行三次 Word 的 ENFormatBibliography，记录打开时间、宏返回时间、稳定检查和保存时间。稳定检查包含程序主动等待。核对 comparison 字段，区分配置库和内嵌题录核验。
- `optimize_refresh` 需要匹配的库，测试时只打开该库。提供 document 和新的 output 文件名。生成使用 Numbered 样式且关闭即时格式化的副本，做对照计时和原生往返核验。编辑一批引文后手动执行 Update Citations and Bibliography。需要其他格式时另存副本切换样式。
- `export_collaboration` 在明确授权导出整库且 include_library 为 true 时，将已关闭的专用库和校验过的稿件复制到新的本地 ZIP。仅支持库中活动记录全部被引用、没有附件目录、仅含 sdb 数据文件的库。压缩包可能包含笔记和库的历史数据。不会上传文件。保留原样式，关闭副本的即时格式化。接收方应完整解压至新目录，先开配套库再开 Collaboration.docx。
- 关闭即时格式化后，新增引文可能暂时以花括号显示。统一更新后检查临时引文数为零。不同电脑、样式和文献库的耗时会有差异。

## 库、编辑和批处理

- `list_libraries`、`inspect_library`、`create_library`、`open_library` 和 `bind_library` 分别用于列举、检查、新建、激活、切换当前服务会话的库。新库使用 EndNote 21 的 New Reference Library 窗口创建。写已有库须明确指定 target_library 和 allow_existing=true。@configured 代表当前绑定库。库写入使用原生导入，数据库仅作快照读取。只有本任务创建的独立库支持按 DOI、标题、原作者列表核对后用原生编辑器纠正作者。
- `migrate_references` 以整稿转换方式迁移。`deduplicate_library` 列出疑似重复及其记录号，保留所有记录。`batch_convert` 接收 documents 列表，依次执行，输出隔离。
- `preview_edits` 接收 document 和 operations。支持 append、remove、replace、replace_all、merge、split、deduplicate 和 delete。使用 group 指定组、ref 指定记录、from 指定被替换记录、at 指定拆分位置。仅相邻组可合并，拆分以分号分隔。用 `apply_edits` 重复原参数并附上 token 及新 output 路径。自定义前后缀等复杂选项会阻止重建对应域。
- `repair_citation_fields` 修复编号脱离原生域的引文。这类引文外观正常，但编号已在域外，域内为空，再次更新可能报错或重复编号。`audit_citations` 将其列为 `detached_display`。省略 output 时只预览，提供新的 output 文件名时生成副本，并关闭文内超链接。只有域外文字与内嵌 DisplayText 一致时才修复，其余列入 unresolved。需先关闭修订。工具离线核对结构、题录和可见文字，不启动 Word，生成后仍需在 Word 中更新一次并重新审计。命令行可用 `endnote-bridge repair 稿件.docx --output 修复稿.docx`，不需要文献库。
- `list_styles`、`inspect_style`、`preview_style`、`change_style`、`validate_style` 支持查找、预览、另存和复查。只选择本机现有样式，样式原件保持不变。发现电子页码异常时应检查输出样式。
- `validate_manuscript` 检查题录关联、疑似普通引文及电子页码。`audit_evidence` 仅按词汇重叠提供本地摘要候选，需人工判断原文是否支持论述。

## 当前边界

主文档及表格可写。脚注、尾注、文本框中的疑似引用只报告。作者年份匹配是启发式的，叙述式引用默认保留。标题不一致、缺少元数据或版本不明时需核对。预印本等非期刊记录可经 ENW 表达，实际类型取决于本机导入过滤器。对复杂排版应人工检查 PDF。文档处于修订状态或 Word 弹出未知窗口时会阻止自动处理。
