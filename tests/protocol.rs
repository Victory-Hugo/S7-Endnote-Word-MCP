//! Exercise the compiled binary with no interpreter or toolchain on PATH.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
const EXE: &str = env!("CARGO_BIN_EXE_endnote-bridge");
struct Test {
    dir: tempfile::TempDir,
    root: PathBuf,
    lib: PathBuf,
}
impl Test {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("中文稿 O'Brien");
        fs::create_dir(&root)?;
        let lib = root.join("test.enl");
        File::create_new(&lib)?;
        let db = lib.with_extension("Data").join("sdb/sdb.eni");
        fs::create_dir_all(db.parent().unwrap())?;
        rusqlite::Connection::open(db)?.execute_batch("CREATE TABLE refs(id INTEGER PRIMARY KEY,author TEXT,year TEXT,title TEXT,electronic_resource_number TEXT,secondary_title TEXT,trash_state INTEGER);
            INSERT INTO refs VALUES(1,'Wang, A.',2022,'Study','10.1234/abc','Journal',0)")?;
        let mut z = zip::ZipWriter::new(File::create_new(root.join("demo.docx"))?);
        z.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )?;
        z.write_all(br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Text.</w:t></w:r></w:p></w:body></w:document>"#)?;
        z.finish()?;
        Ok(Self { dir, root, lib })
    }
    fn cmd(&self) -> Command {
        let mut c = Command::new(EXE);
        c.current_dir(&self.root)
            .env("PATH", "")
            .env("XDG_STATE_HOME", self.dir.path());
        c
    }
    fn rpc(&self, lib: &Path, ro: bool, requests: &[Value]) -> Result<Vec<Value>> {
        let mut c = self.cmd();
        c.args(["serve", "--root", ".", "--library"]).arg(lib);
        if ro {
            c.arg("--read-only");
        }
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut stdin = child.stdin.take().unwrap();
        let mut replies = vec![];
        for v in requests {
            writeln!(stdin, "{v}")?;
            stdin.flush()?;
            if v.get("id").is_none() {
                continue;
            }
            let mut buf = String::new();
            ensure!(stdout.read_line(&mut buf)? > 0, "Unexpected EOF");
            let reply: Value = serde_json::from_str(&buf)?;
            assert_eq!(reply["jsonrpc"], "2.0");
            assert_eq!(reply["id"], v["id"]);
            replies.push(reply)
        }
        drop(stdin);
        ensure!(child.wait()?.success(), "Server exited with errors");
        Ok(replies)
    }
    fn config(&self) -> Result<PathBuf> {
        let output = self
            .cmd()
            .args([
                "clients",
                "--root",
                ".",
                "--library",
                "test.enl",
                "--out",
                "configs",
            ])
            .env("WSL_DISTRO_NAME", "Test WSL")
            .output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(self.root.join("configs"))
    }
}
use std::fs::File;
fn call(t: &str, a: Value) -> Value {
    json!({"jsonrpc":"2.0","id":t,"method":"tools/call","params":{"name":t,"arguments":a}})
}
fn list() -> Value {
    json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})
}
#[test]
fn negotiated_stdio_and_tools_contract() -> Result<()> {
    let t = Test::new()?;
    let response=t.rpc(&t.lib,false,&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),list(),call("search_endnote",json!({"query":"Wang"}))])?;
    assert_eq!(response[0]["result"]["protocolVersion"], "2025-06-18");
    let tools = &response[1]["result"]["tools"];
    assert_eq!(tools.as_array().unwrap().len(), 50);
    assert_eq!(
        *tools,
        serde_json::from_str::<Value>(include_str!("../src/tools.json"))?
    );
    let result = &response[2]["result"];
    assert_eq!(result["structuredContent"]["matches"][0]["id"], 1);
    assert_eq!(
        serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap())?,
        result["structuredContent"]
    );
    Ok(())
}
#[test]
fn readonly_hides_and_refuses_writes() -> Result<()> {
    let t = Test::new()?;
    let response = t.rpc(
        &t.lib,
        true,
        &[
            list(),
            call("stage_citations", json!({})),
            call("preview_import", json!({})),
            call("list_documents", json!({})),
        ],
    )?;
    let tools = response[0]["result"]["tools"]
        .as_array()
        .context("Missing tools")?;
    assert_eq!(tools.len(), 19);
    assert!(
        tools
            .iter()
            .all(|v| v["annotations"]["readOnlyHint"] == true)
    );
    assert_eq!(response[1]["result"]["isError"], true);
    assert_eq!(response[2]["result"]["isError"], true);
    assert_eq!(
        response[3]["result"]["structuredContent"]["read_only"],
        true
    );
    Ok(())
}
#[test]
fn xml_hides_all_import_tools() -> Result<()> {
    let t = Test::new()?;
    let xml = t.lib.with_extension("xml");
    fs::write(&xml, "<records/>")?;
    let v = t.rpc(&xml, false, &[list()])?;
    let tools = v[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 45);
    assert!(
        !tools
            .iter()
            .any(|t| t["name"].as_str().unwrap().contains("import"))
    );
    Ok(())
}
#[test]
fn malformed_calls_do_not_stop_the_server() -> Result<()> {
    let t = Test::new()?;
    let r = t.rpc(
        &t.lib,
        false,
        &[
            json!({"jsonrpc":"2.0","id":3,"method":"foo"}),
            call("search_endnote", json!({"query":false})),
            json!({"jsonrpc":"2.0","id":4,"method":"ping"}),
        ],
    )?;
    assert_eq!(r[0]["error"]["code"], -32601);
    assert_eq!(r[1]["result"]["isError"], true);
    assert_eq!(r[2]["result"], json!({}));
    Ok(())
}
#[test]
fn stdio_import_conflict_no_token() -> Result<()> {
    let t = Test::new()?;
    let resp=t.rpc(&t.lib,false,&[call("preview_import",json!({"dois":["10.1234/abc"]})),call("preview_import",json!({"publications":[{"authors":["Ma, B."],"title":"Study","journal":"Journal","year":"2022","doi":"10.1234/abc"}]}))])?;
    assert_eq!(resp[0]["result"]["structuredContent"]["existing"], 1);
    let conflict = &resp[1]["result"]["structuredContent"];
    assert_eq!(conflict["status"], "conflict");
    assert!(conflict.get("token").is_none());
    Ok(())
}
#[test]
fn cli_to_stdio_token_and_manual_staging() -> Result<()> {
    let t = Test::new()?;
    let p = json!([{"anchor":"Text","refs":["#1"]}]);
    fs::write(t.root.join("p.json"), p.to_string())?;
    let result = t
        .cmd()
        .args([
            "preview",
            "demo.docx",
            "--library",
            "test.enl",
            "--plan",
            "p.json",
        ])
        .output()?;
    let v: Value = serde_json::from_slice(&result.stdout)?;
    let a = json!({"document":"demo.docx","output":"new.pending.docx","placements":p,"token":v["token"]});
    let response = t.rpc(
        &t.lib,
        false,
        &[
            call("stage_citations", a.clone()),
            call("verify_citations", a),
        ],
    )?;
    assert_eq!(
        response[0]["result"]["structuredContent"]["native_fields_created"],
        false
    );
    assert_eq!(response[1]["result"]["isError"], true);
    Ok(())
}
#[test]
fn generated_configs_support_spaces_and_apostrophes() -> Result<()> {
    let t = Test::new()?;
    let dir = t.config()?;
    for file in ["windows.json", "claude.json"] {
        let v: Value = serde_json::from_slice(&fs::read(dir.join(file))?)?;
        let config = &v["mcpServers"]["endnote_bridge"];
        let args = config["args"].as_array().unwrap();
        assert!(args.contains(&json!(t.root)));
        assert!(args.contains(&json!(t.lib)));
        if file == "windows.json" {
            assert_eq!(args[3], EXE)
        } else {
            assert_eq!(config["command"], EXE);
            assert_eq!(args[0], "serve")
        }
    }
    let fake = t.root.join("codex");
    symlink("/usr/bin/echo", &fake)?;
    let out = Command::new(dir.join("codex-endnote"))
        .arg("测试")
        .env("PATH", &t.root)
        .output()?;
    let text = String::from_utf8(out.stdout)?;
    assert!(text.contains(t.root.to_str().unwrap()) && text.ends_with("测试\n"));
    Ok(())
}
#[test]
fn prompt_precedes_claude_variadic_config() -> Result<()> {
    let t = Test::new()?;
    let dir = t.config()?;
    let fake = t.root.join("claude");
    symlink("/usr/bin/echo", &fake)?;
    for args in [
        vec!["检查稿件引用"],
        vec!["-p", "检查稿件引用", "--", "--literal"],
    ] {
        let output = Command::new(dir.join("claude-endnote"))
            .args(&args)
            .env("PATH", format!("{}:/usr/bin", t.root.display()))
            .output()?;
        let text = String::from_utf8(output.stdout)?;
        let mut expected = args.clone();
        let idx = args.iter().position(|x| *x == "--").unwrap_or(args.len());
        let config = dir.join("claude.json");
        expected.splice(idx..idx, ["--mcp-config", config.to_str().unwrap()]);
        assert_eq!(text.trim(), expected.join(" "));
    }
    Ok(())
}

#[test]
fn launcher_found_on_path_keeps_its_own_config() -> Result<()> {
    let t = Test::new()?;
    let dir = t.config()?;
    for name in ["claude", "codex"] {
        symlink("/usr/bin/echo", t.root.join(name))?;
        let out = Command::new(format!("{name}-endnote"))
            .current_dir(t.dir.path())
            .arg("检查稿件")
            .env("PATH", format!("{}:{}", dir.display(), t.root.display()))
            .output()?;
        assert!(out.status.success(), "{:?}", out.stderr);
        let line = String::from_utf8(out.stdout)?;
        assert!(
            line.contains("检查稿件") && line.contains(t.root.to_str().unwrap()),
            "{line}"
        );
    }
    Ok(())
}
