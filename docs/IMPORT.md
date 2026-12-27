# EndNote 期刊文献导入与恢复

## 弹窗处理

程序把准备好的文件直接交给正在运行的 EndNote.exe，不依赖 Windows 中 RIS 的默认打开软件。Windows Restart Manager 会核实进程确实持有指定库的数据库文件。发送前检查目标库是否位于活动窗口，检测到同名冲突、其他活动库或遗留弹窗时停止。整稿转换优先使用 ENW，详细流程见[整稿手册](MANUSCRIPTS.md)。

预检确认项目目录和目标库都在 Windows 本地盘。程序将预览题录序列化后记录字节摘要和条数。Windows 端校验格式、条数和摘要，在启动转发进程及处理弹窗时以只读共享方式持有文件。EndNote 可能异步读取文件，两段操作之间并非持续加锁。最终核验时若文件已丢失或变化，批次保持 pending，需人工核对。发送结果不确定时只回读记录。

| 本次导入出现的窗口 | 自动操作 |
| --- | --- |
| Select a Reference Library | 填写已核实的完整 .enl 路径，读回一致后点击 Open。如果界面列出完整路径，也可精确选中。只显示同名文件且不能填写路径时停止 |
| Choose An Import Filter | RIS 精确匹配 RefMan RIS，亦识别 RefMan (RIS) 和 Reference Manager (RIS)。ENW 匹配 EndNote Import。只有唯一匹配并确认选中才点击 Choose |
| 其他模态窗口、多个候选、缺少所需过滤器 | 不点击。返回可用的窗口标题和控件诊断。不会盲按回车、切换到其他应用或自动重新发送 |

只在本批次发送后的有限时间内操作已核验的 EndNote 进程或其转发进程，按进程号及启动时间识别。观察窗口默认 12 秒，识别首个弹窗后再等 4 秒处理另一类弹窗。可见但 Windows UI Automation 无法读取的自绘列表、与本机不同的标题或按钮文案，仍可能需要适配。出现阻塞时不要让多个 Agent 同时操作窗口。

## 验收与恢复

全流程验收先在自建 Windows 窗口验证四个情景，随后导入 MAFFT 和 IQ-TREE 论文，检查 EndNote 分配的两个不同记录号，再次提交须新增 0 条。最后在 Word 生成单篇引用、合引和重复引用，第二次打开后再补引。合格稿件有 4 个正文引文域、5 次文献引用、1 个非空文献表域、0 个临时引文。全流程成功标记为 end_to_end_verified。实际 EndNote 没弹窗时，回执里不会把自建窗口算作真实弹窗。

[构建](TESTS.md)后，可在两个程序所在的目录执行下列步骤。仅向空的专用测试库运行 import 步骤。

```bash
BRIDGE="$PWD/endnote-bridge"
ROOT="/mnt/c/Papers"
LIB="/mnt/d/EndNote/BridgeTest.enl"
"$BRIDGE" accept-desktop --root "$ROOT" --step ui
"$BRIDGE" accept-desktop --root "$ROOT" --test-library "$LIB" --step import
"$BRIDGE" accept-desktop --root "$ROOT" --test-library "$LIB" --step word
```

- 当 Word 步骤失败但导入已成功，只重跑 word。测试库无需清空。
- 如果 import 卡在弹窗或返回 unverified，用下面的 dialogs 和 verify 命令查询同一 token。命令不会重新提交。找不到 token 时，probe 会列出数据库对应的待核实批次。
- 如果用户已确认上次操作被取消，且 EndNote 不再有排队任务或待处理窗口，可以执行 release 解除该批次的重发保护。它先复查，不会删除库中的记录。之后重新预览，仅发送仍然缺失的记录。也可为新的预览选用 --route enw。不能在原批次仍可能完成时换格式重发。

```bash
TOKEN="上一步返回的批次号"
"$BRIDGE" import probe --root "$ROOT" --library "$LIB"
"$BRIDGE" import dialogs --root "$ROOT" --library "$LIB" --token "$TOKEN"
"$BRIDGE" import verify --root "$ROOT" --library "$LIB" --token "$TOKEN"
# 仅在已经确认无待处理任务时使用
"$BRIDGE" import release --root "$ROOT" --library "$LIB" --token "$TOKEN" --confirmed-no-pending-dialog-or-import
```

### 用独立 MCP 客户端复验

只在专用测试库已包含两篇样例论文时运行。验收程序启动当前版本的 stdio 服务，检查记录复用、同段重复引文、合引及二次补引。会另存三份测试稿。

~~~bash
"$BRIDGE" accept-mcp --root "$ROOT" --test-library "$LIB"
~~~

## 命令行导入文献

将 LIB 换成当前要写入的目标库。第一行只做预览，第二行执行实际导入。可多次传入 --doi，或改为 --ris 指定项目目录下的 UTF-8 RIS 文件，或 --metadata 指定格式与 acceptance.json 一致的 JSON 数组。后两种无需 Crossref。ENW 是可选投递格式。

```bash
"$BRIDGE" import preview --root "$ROOT" --library "$LIB" --doi 10.1093/molbev/mst010
"$BRIDGE" import import --root "$ROOT" --library "$LIB" --token "预览返回的批次号"
```

## 数据边界

- 支持期刊论文的题录导入。仅提取必要字段，不导入 PDF、笔记和分组。DOI 输入在本库未检出或题录不完整时会把 DOI 发送至 Crossref，也可能依次查询 OpenAlex 和 DataCite。可用手工核实的元数据或期刊 RIS 替代未收录的 DOI。工具返回的内容会进入所用 AI 客户端的上下文。
- Windows 本地库需有同名 .Data 目录，包含可读的 sdb/sdb.eni。SQLite 只读临时快照，EndNote 负责写库。XML 导出只可检索及辅助插引，无法证明实时入库。不要直接编辑数据库。
- 每篇新增记录要有新记录号，且 DOI、题名、年份、首作者、作者姓氏列表和期刊经规范化后须相符。无 DOI 的条目根据其他字段核对。已存在的记录不改写。遇到同 DOI 不同题名、同题名冲突、作者丢失、只导入部分等情况，整批均不会获准作为已核实结果。已经成功写入的条目保留。
- 为避免网络中断或客户端重启后重复入库，WSL 用户状态目录 ~/.local/state/endnote-bridge 保存导入批次、元数据和回执。设置 XDG_STATE_HOME 时使用该位置。未核实的投递文件保留在项目目录内 en-delivery 开头的目录，成功后清理。程序没有自己的公开网络服务。

## 技术依据

- [EndNote 官方 Direct Export](https://docs.endnote.com/docs/endnote/2025/v1/windows/en/content/appendices/direct_export_providers.htm)
- [EndNote Tagged 字段说明](https://docs.endnote.com/docs/endnote/2025/windows/v1/content/08import/creating_a_taggedenimprtfl.htm)
- [香港理工大学图书馆的 RefMan RIS 选择说明](https://libanswers.lib.polyu.edu.hk/faq/271801)
- [Crossref 元数据接口](https://www.crossref.org/documentation/retrieve-metadata/rest-api/)
- [MAFFT](https://doi.org/10.1093/molbev/mst010) 和 [IQ-TREE](https://doi.org/10.1093/molbev/msu300) 为测试题录。设计参考 [felimet 的 EndNote for Word](https://github.com/felimet/endnote-for-word) 中的桌面进程与目标库核对思路。
