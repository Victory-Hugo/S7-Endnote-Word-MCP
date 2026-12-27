# 构建和验收

在 x86_64 WSL 中构建需要 Rust 1.92 或更新版、Cargo、系统编译和链接工具、pkg-config、libsqlite3-dev、libssl-dev 及 MinGW-w64 的 x86_64-w64-mingw32-gcc。首次构建需要取得 Cargo.lock 中锁定的依赖。下列命令在源码根目录执行。

~~~bash
rustup target add x86_64-pc-windows-gnu
export CARGO_TARGET_DIR="$PWD/target"
export CC=/usr/bin/gcc
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/usr/bin/gcc
cargo build --locked --release
cargo build --locked --release --manifest-path desktop/Cargo.toml --target x86_64-pc-windows-gnu
cp "$CARGO_TARGET_DIR/release/endnote-bridge" .
cp "$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/endnote-desktop.exe" .
~~~

## 测试与测速

~~~bash
cargo test --locked
cargo test --locked --manifest-path desktop/Cargo.toml --target x86_64-pc-windows-gnu
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --manifest-path desktop/Cargo.toml --target x86_64-pc-windows-gnu --all-targets -- -D warnings
./endnote-bridge benchmark --rows 12000 --groups 120 --runs 7
~~~

WSL 侧有 94 项单元测试和 9 项独立进程测试。Windows 侧另有 1 项投递文件测试，实际检验 RIS、ENW 的摘要、条数、截断、写入及删除限制。需在启用 Windows 互操作的 WSL 中执行，均不向真实 EndNote 库新增记录。已获取依赖后，Cargo 命令可加 --offline。

运行 `cargo test --locked word_binary_padding` 可单独检查 Word 二进制域兼容性。测试覆盖一位和两位等号填充、末尾未使用的位、换行、无效字符及错误填充，并验证审计及插引后回读的结果。

测速使用临时合成库，逐次启动独立 MCP 服务。一次测量包括首次检索、随后五次检索合计、按 DOI 和题名的批量预览以及临时稿生成。可加 --server 指定另一个兼容版本的程序进行比较。此项不启动 Word。

## 桌面验证

只对专用测试库执行。先打开包含 [acceptance.json](../acceptance.json) 所列 MAFFT 和 IQ-TREE 两篇论文的测试库。下列命令不添加题录。空库导入验收是单独的操作，见 [IMPORT.md](IMPORT.md)。

~~~bash
ROOT="/mnt/c/Papers"
LIB="/mnt/d/EndNote/BridgeTest.enl"
./endnote-bridge accept-desktop --root "$ROOT" --step ui
./endnote-bridge probe --root "$ROOT" --library "$LIB"
./endnote-bridge accept-mcp --root "$ROOT" --test-library "$LIB" > "$ROOT/accept.jsonl"
~~~

最后一行的 final 是第二轮补引后的稿件名。将下方示例文件名替换为这个值，指定尚不存在的输出目录。

~~~bash
./endnote-bridge check-cwyw --document "$ROOT/MCP-示例-3-补引.docx" --library "$LIB" --out "$ROOT/roundtrip"
~~~

独立验证先检查原稿，再让 EndNote 在工作副本中取消格式并重新格式化。退出后重新打开 Word，再次更新、保存并核对。成功时输出取消格式稿、重建稿、重新打开后的稿件、Word 导出的 PDF 和 roundtrip.json。原生验收要求 4 组 ADDIN EN.CITE、5 条嵌入记录、1 份 ADDIN EN.REFLIST，域类型为 81，可见且未锁定，最终临时引文数为零。

程序核对每组的段号、段内非空白偏移、显示文本、嵌入记录身份及文献表。原稿按文件摘要核对。文献库比较只覆盖活动记录的编号、首作者姓、年份、题名、DOI、期刊、作者列表和原 DOI 字段，具体以 compared_record_fields 为准。另对照卷期、页码、记录更新时间和库身份字段。未比较摘要和附件。
