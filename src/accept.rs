//! Native acceptance harness. Communicate with a separate server over real stdio.
use super::*;
use doc::Doc;
use import::Imports;
use std::{
    io::{BufRead, BufReader},
    process::{Child, ChildStdout, Command, Stdio},
};
use zip::{ZipWriter, write::SimpleFileOptions};
pub fn fixture(file: &Path, body: &str) -> Result<()> {
    let mut z = ZipWriter::new(File::create_new(file)?);
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{}"><w:body>{body}<w:sectPr/></w:body></w:document>"#,
        doc::W
    );
    for (name, text) in [
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        ("word/document.xml", &xml),
    ] {
        z.start_file(name, SimpleFileOptions::default())?;
        z.write_all(text.as_bytes())?
    }
    z.finish()?;
    Ok(())
}
pub fn para(t: &str) -> String {
    format!("<w:p><w:r><w:t>{}</w:t></w:r></w:p>", doc::escape(t))
}
struct Client {
    child: Child,
    out: BufReader<ChildStdout>,
    n: u64,
    verbose: bool,
}
impl Drop for Client {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}
impl Client {
    fn new(exe: &Path, root: &Path, lib: &Path, verbose: bool) -> Result<Self> {
        let mut child = Command::new(exe)
            .args(["serve", "--root"])
            .arg(root)
            .arg("--library")
            .arg(lib)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut c = Self {
            child,
            out,
            n: 0,
            verbose,
        };
        let hello=c.rpc("initialize",json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"EndNote acceptance","version":env!("CARGO_PKG_VERSION")}}))?;
        ensure!(
            hello["capabilities"]["tools"].is_object(),
            "Missing MCP tools"
        );
        writeln!(
            c.child.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )?;
        Ok(c)
    }
    fn rpc(&mut self, m: &str, p: V) -> Result<V> {
        self.n += 1;
        let input = self.child.stdin.as_mut().unwrap();
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":self.n,"method":m,"params":p})
        )?;
        input.flush()?;
        let mut line = String::new();
        ensure!(self.out.read_line(&mut line)? > 0, "MCP server stopped");
        let mut v: V = serde_json::from_str(&line)?;
        ensure!(
            v["id"] == self.n && v["error"].is_null(),
            "MCP protocol error: {v}"
        );
        Ok(v["result"].take())
    }
    fn call(&mut self, name: &str, args: V) -> Result<V> {
        let mut reply = self.rpc("tools/call", json!({"name":name,"arguments":args}))?;
        ensure!(
            reply["isError"] != true && reply["structuredContent"].is_object(),
            "{name}: {}",
            reply["content"]
        );
        let v = reply["structuredContent"].take();
        if self.verbose {
            println!("{}", json!({"tool":name,"result":v}))
        }
        Ok(v)
    }
}
fn articles() -> Vec<V> {
    serde_json::from_str(include_str!("../acceptance.json")).unwrap()
}
pub fn mcp(root: &Path, lib: &Path) -> Result<V> {
    let rows = records::read(lib, true, None)?;
    ensure!(
        rows.len() == 2
            && import::summarize(&articles(), &rows, &[], &[])
                .iter()
                .all(|x| x["state"] == "existing"),
        "Requires dedicated MAFFT and IQ-TREE library"
    );
    let mut c = Client::new(&std::env::current_exe()?, root, lib, true)?;
    let tools = c.rpc("tools/list", json!({}))?;
    let names = tools["tools"]
        .as_array()
        .context("No tools")?
        .iter()
        .map(|t| s(&t["name"]))
        .collect::<Vec<_>>();
    ensure!(names.len() == 50, "Unexpected tool count");
    println!("{}", json!({"tools":names}));
    let probe = c.call("probe_endnote_import", json!({}))?;
    ensure!(
        probe["ok"] == true && probe["active_records"] == 2 && probe["pending_tokens"] == json!([]),
        "Wrong library or pending batch"
    );
    let plan = c.call("preview_import", json!({"publications":articles()}))?;
    ensure!(
        plan["existing"] == 2 && plan["missing"] == 0,
        "Reuse check cannot submit new references"
    );
    let reused = c.call("import_into_endnote", json!({"token":plan["token"]}))?;
    let check = c.call("verify_import", json!({"token":plan["token"]}))?;
    let refs = &check["refs"];
    ensure!(
        reused["verified"] == true
            && reused["imported"] == 0
            && reused["reused"] == 2
            && reused["refs"] == *refs,
        "Reuse failed"
    );
    let hit = c.call("search_endnote", json!({"query":"MAFFT"}))?;
    let detail = c.call(
        "get_reference",
        json!({"record_id":reused["records"][0]["id"]}),
    )?;
    ensure!(
        hit["matches"].as_array().is_some_and(|x| x.len() == 1)
            && detail["doi"] == articles()[0]["doi"]
            && detail["authors"].as_array().is_some_and(|x| x.len() == 2),
        "Lookup failed"
    );
    let prefix = format!("MCP-{}", &random()?[..8]);
    let source = format!("{prefix}-1-原稿.docx");
    let first = format!("{prefix}-2-插引.docx");
    let last = format!("{prefix}-3-补引.docx");
    let path = root.join(&source);
    let body="<w:p><w:r><w:t>比对方法 [[cite:maf</w:t></w:r><w:r><w:t>ft]]。重复引用 [[cite:mafft]]。</w:t></w:r></w:p>".to_owned()+&para("联合引用 [[cite:10.1093/molbev/mst010;10.1093/molbev/msu300]]。")+&para("系统发育树推断采用 IQ-TREE。");
    fixture(&path, &body)?;
    let hash = digest(fs::read(&path)?);
    c.call("list_documents", json!({}))?;
    c.call("read_manuscript", json!({"document":source}))?;
    let unresolved = c.call("preview_markers", json!({"document":source}))?;
    ensure!(
        unresolved["status"] == "needs_resolution" && unresolved.get("token").is_none(),
        "Unresolved marker passed"
    );
    let plan = c.call(
        "preview_markers",
        json!({"document":source,"aliases":{"mafft":[refs[0]]}}),
    )?;
    ensure!(plan["new_groups"] == 3, "Wrong marker count");
    let pass = c.call(
        "apply_citations",
        json!({"document":source,"token":plan["token"],"output":first}),
    )?;
    ensure!(
        pass["status"] == "verified" && pass["added"] == 3,
        "Initial insertion failed"
    );
    let plan=c.call("preview_citations",json!({"document":first,"placements":[{"paragraph":3,"anchor":"采用 IQ-TREE","refs":[refs[1]],"space":false}]}))?;
    let args = json!({"document":first,"token":plan["token"],"output":last});
    c.call("apply_citations", args.clone())?;
    let verified = c.call("verify_citations", args)?;
    let audit = c.call(
        "audit_citations",
        json!({"document":last,"include_matches":true}),
    )?;
    let stats = &verified["result"];
    ensure!(
        verified["preserved"] == 3
            && verified["added"] == 1
            && stats["citation_fields"] == 4
            && stats["embedded_records"] == 5
            && stats["bibliographies"] == 1
            && stats["nonempty_bibliographies"] == 1
            && stats["temporary_citations"] == 0
            && audit["issue_count"] == 0
            && audit["counts"] == json!({"matched":5})
            && digest(fs::read(&path)?) == hash
            && records::read(lib, true, None)? == rows,
        "End-to-end checks failed"
    );
    Ok(
        json!({"status":"mcp_word_verified","tools":names.len(),"source":source,"first":first,"final":last,"unchanged_source":true,"active_identity_fields_unchanged":true,"compared_record_fields":["id","author","year","title","doi","journal","authors","raw_doi","db","pages","volume","issue","updated","type_id"],"result":stats}),
    )
}
pub fn groups(d: &Doc) -> Vec<V> {
    d.cites().map(|(p,f)|json!({"paragraph":p.n,"nonspace_offset":p.text.chars().take(f.at).filter(|c|!c.is_whitespace()).count(),"display":f.display,"records":f.refs.iter().map(|r|json!([r["id"],r["doi"],r["title"],r["year"]])).collect::<Vec<_>>()})).collect()
}
pub fn roundtrip(path: &Path, lib: &Path, out: &Path) -> Result<V> {
    ensure!(
        ext(lib) == "enl" && !out.try_exists()? && !out.is_symlink(),
        "Use a dedicated new directory and actual .enl"
    );
    let d = Doc::open(path)?;
    let rows = records::read(lib, true, None)?;
    ensure!(
        audit::audit(&d, &rows, 1, 30, false)?["status"] == "matched" && d.curly && !d.tracking,
        "Use an audited file with standard delimiters and tracking off"
    );
    let ids = d
        .cites()
        .map(|(_, f)| {
            let mut a = f.refs.iter().map(id).collect::<Vec<_>>();
            a.sort_unstable();
            a
        })
        .collect::<Vec<_>>();
    ensure!(
        !ids.iter().flatten().any(|i| *i == 0),
        "Missing record number"
    );
    conversion::render::verify_library(&d, &rows)?;
    let _lock = native::desktop_lock()?;
    let dir = tmp(parent(out), "en-verify-")?;
    let root = dir.path();
    let copy = root.join("cwyw-test-copy.docx");
    fs::write(&copy, &d.raw)?;
    let native = native::word("Roundtrip", root, Some(&copy), Some(lib))?;
    let before = &native["before"];
    let middle = &native["unformatted"];
    ensure!(
        before == &native["after"],
        "Native fields or display text changed"
    );
    let fields = before["fields"]
        .as_array()
        .context("Missing native fields")?;
    ensure!(
        fields
            .iter()
            .filter(|f| f["code"] == "ADDIN EN.CITE")
            .count()
            == ids.len()
            && fields
                .iter()
                .filter(|f| f["code"] == "ADDIN EN.REFLIST")
                .count()
                == 1
            && fields.iter().all(|f| f["word_type"] == 81
                && f["locked"] == false
                && !s(&f["result"]).trim().is_empty())
            && before["temporary"] == json!([]),
        "Missing, locked or blank native Word fields"
    );
    let interim = Doc::open(&root.join("unformatted.docx"))?;
    let refs = interim
        .paras
        .iter()
        .flat_map(|p| doc::temps(&p.text))
        .map(|m| m.as_str())
        .collect::<Vec<_>>();
    let temp_ids = refs
        .iter()
        .map(|t| {
            let mut a = re!(r"#([0-9]+)")
                .captures_iter(t)
                .map(|c| c[1].parse().unwrap_or(0u64))
                .collect::<Vec<_>>();
            a.sort_unstable();
            a
        })
        .collect::<Vec<_>>();
    ensure!(
        middle["fields"] == json!([])
            && interim.cites().next().is_none()
            && interim.bibs.is_empty()
            && middle["temporary"] == json!(refs)
            && temp_ids == ids
            && workflow::main_text(&d) == workflow::main_text(&interim),
        "Temporary citation identities or positions differ"
    );
    let rebuilt = Doc::open(&copy)?;
    let second = native::word("Format", root, Some(&copy), Some(lib))?;
    let reopened = Doc::open(&copy)?;
    for checked in [&rebuilt, &reopened] {
        conversion::render::verify_library(checked, &rows)?;
        ensure!(
            groups(checked) == groups(&d)
                && workflow::main_text(checked) == workflow::main_text(&d)
                && checked.style == d.style
                && checked.tracking == d.tracking
                && checked.bibs == d.bibs
                && audit::audit(checked, &rows, 1, 30, false)?["status"] == "matched",
            "Saved Word output differs in fields, text, bibliography or style"
        )
    }
    ensure!(
        digest(fs::read(path)?) == d.hash && records::read(lib, true, None)? == rows,
        "Source document or active identity fields changed"
    );
    let report = json!({"status":"native_roundtrip_verified","source":path.file_name().unwrap().to_string_lossy(),"library":native["confirmed_library"],"original_unchanged":true,"active_identity_fields_unchanged":true,"compared_record_fields":["id","author","year","title","doi","journal","authors","raw_doi","db","pages","volume","issue","updated","type_id"],"before":d.summary(),"unformatted":interim.summary(),"rebuilt":rebuilt.summary(),"after_reopen":reopened.summary(),"groups":groups(&reopened),"automation":native,"second_word_session":second});
    fs::create_dir(out)?;
    for (name, raw) in [
        ("1-unformatted.docx", &interim.raw),
        ("2-rebuilt.docx", &rebuilt.raw),
        ("3-reopened.docx", &reopened.raw),
    ] {
        fs::write(out.join(name), raw)?
    }
    fs::copy(root.join("formatted.pdf"), out.join("Word-preview.pdf"))?;
    save_json(&out.join("roundtrip.json"), &report)?;
    Ok(json!({"status":report["status"],"after_reopen":report["after_reopen"]}))
}
pub fn smoke(root: &Path, lib: &Path) -> Result<V> {
    let rows = records::load(lib)?;
    let mut seen = HashSet::new();
    let refs = rows
        .iter()
        .filter(|r| {
            r["title"] != ""
                && workflow::temporary(std::slice::from_ref(*r)).is_ok()
                && seen.insert(workflow::identity(r))
        })
        .take(2)
        .map(|r| format!("#{}", id(r)))
        .collect::<Vec<_>>();
    ensure!(
        refs.len() == 2,
        "Native smoke test needs two usable records"
    );
    let dir = tmp(root, "en-test-")?;
    let source = dir.path().join("input.docx");
    let first = dir.path().join("first.docx");
    let dest = root.join(format!("EndNote-check-{}.docx", &random()?[..8]));
    let anchors = [
        "Single citation",
        "Two references together",
        "Repeated reference",
        "Incremental addition",
    ];
    fixture(
        &source,
        &anchors
            .iter()
            .map(|s| para(&format!("{s}.")))
            .collect::<String>(),
    )?;
    let pass = |input: &Path, output: &Path, req: V| -> Result<V> {
        let req: Vec<workflow::Request> = serde_json::from_value(req)?;
        let doc = Doc::open(input)?;
        let plan = workflow::plan(
            &doc,
            input,
            lib,
            &records::Lookup::new(&records::load(lib)?),
            &req,
        )?;
        let current = Doc::open(input)?;
        let now = workflow::plan(
            &current,
            input,
            lib,
            &records::Lookup::new(&records::load(lib)?),
            &req,
        )?;
        ensure!(now.preview == plan.preview, "Preview expired");
        workflow::run(&current, &now, lib, output, false)
    };
    let one = pass(
        &source,
        &first,
        json!([{"anchor":anchors[0],"refs":[refs[0]]},{"anchor":anchors[1],"refs":refs},{"anchor":anchors[2],"refs":[refs[0]]}]),
    )?;
    let two = pass(
        &first,
        &dest,
        json!([{"anchor":anchors[3],"refs":[refs[1]]}]),
    )?;
    ensure!(
        two["preserved"] == 3
            && two["result"]["citation_fields"] == 4
            && two["result"]["embedded_records"] == 5,
        "Smoke test failed"
    );
    Ok(json!({"status":"verified","first_pass":one["result"],"second_pass":two,"output":dest}))
}
pub fn desktop(root: &Path, lib: Option<&Path>, route: &str, step: &str) -> Result<V> {
    if matches!(step, "ui" | "all") {
        let ui = native::ui(root)?;
        if step == "ui" {
            return Ok(ui);
        }
        println!("{ui}")
    }
    let lib = lib.context("Dedicated --test-library required")?;
    let engine = Imports::new(root, lib)?;
    let probe = engine.probe()?;
    ensure!(
        probe["ok"] == true && probe["pending_tokens"] == json!([]),
        "Library not open or pending batches"
    );
    let write = matches!(step, "all" | "import");
    let preview = || engine.preview(&json!(articles()), &V::Null, None, route);
    let mut imported = None;
    if write {
        ensure!(
            records::read(lib, true, None)?.is_empty(),
            "Requires an empty dedicated test library. Use --step word for existing records."
        );
        let plan = preview()?;
        ensure!(
            plan["missing"] == 2 && plan["token"].is_string(),
            "Expected two new records"
        );
        println!(
            "{}",
            json!({"stage":"starting_import","token":plan["token"],"target":lib})
        );
        let check = engine.action("import", s(&plan["token"]))?;
        ensure!(
            check["verified"] == true && check["imported"] == 2,
            "Do not resend. Use verify_import. {check}"
        );
        imported = Some(check)
    }
    let plan = preview()?;
    ensure!(
        plan["missing"] == 0 && plan["existing"] == 2 && records::read(lib, true, None)?.len() == 2,
        "Use the dedicated two-article test library"
    );
    let repeat = engine.action("import", s(&plan["token"]))?;
    ensure!(
        repeat["verified"] == true
            && repeat["reused"] == 2
            && repeat["imported"] == 0
            && imported
                .as_ref()
                .is_none_or(|v| v["refs"] == repeat["refs"]),
        "Reuse failed"
    );
    let mut report = json!({"status":"import_verified","import_exercised":write,"reused_on_repeat":2,"added_on_repeat":0,"repeat_refs":repeat["refs"],"ids":repeat["records"].as_array().unwrap().iter().map(id).collect::<Vec<_>>()});
    if matches!(step, "word" | "all") {
        native::probe(root, Some(lib))?;
        report["word"] = smoke(root, lib)?;
        report["status"] = json!(if write {
            "end_to_end_verified"
        } else {
            "word_verified"
        })
    }
    Ok(report)
}
fn title(n: usize) -> String {
    format!("Example project methods and results for study S{n:07}")
}
fn doi(n: usize) -> String {
    format!("10.1234/bench{n:07}")
}
pub fn benchmark(rows: usize, groups: usize, runs: usize, exe: Option<PathBuf>) -> Result<V> {
    ensure!(
        runs >= 1 && groups >= 6 && groups <= rows,
        "Require runs >= 1 and 6 <= groups <= rows"
    );
    let exe = exe.unwrap_or(std::env::current_exe()?);
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let lib = root.join("test.enl");
    File::create_new(&lib)?;
    let db = root.join("test.Data/sdb/sdb.eni");
    fs::create_dir_all(parent(&db))?;
    {
        let mut con = rusqlite::Connection::open(db)?;
        con.execute_batch("CREATE TABLE refs(id INTEGER PRIMARY KEY,author TEXT,year TEXT,title TEXT,electronic_resource_number TEXT,secondary_title TEXT,trash_state INTEGER)")?;
        let tx = con.transaction()?;
        {
            let mut insert =
                tx.prepare("INSERT INTO refs VALUES(?,'Test, A.','2020',?,?,'Some Journal',0)")?;
            for i in 1..=rows {
                insert.execute(rusqlite::params![i, title(i), doi(i)])?;
            }
        }
        tx.commit()?;
    }
    let ids = (0..groups).map(|i| rows - i).collect::<Vec<_>>();
    fixture(
        &root.join("input.docx"),
        &(0..groups)
            .map(|i| para(&format!("Methods {i} [[cite:k{i}]].")))
            .collect::<String>(),
    )?;
    let mut samples = vec![];
    for run in 0..runs {
        let mut c = Client::new(&exe, root, &lib, false)?;
        let mut times = json!({});
        let mut start = Instant::now();
        for (j, i) in ids[..6].iter().enumerate() {
            let result = c.call(
                "search_endnote",
                json!({"query":format!("methods S{i:07}")}),
            )?;
            ensure!(
                result["matches"]
                    .as_array()
                    .is_some_and(|a| a.len() == 1 && a[0]["id"] == *i),
                "Search failed"
            );
            if j == 0 {
                times["first_search"] = json!(start.elapsed().as_secs_f64());
                start = Instant::now()
            }
        }
        times["five_more_searches"] = json!(start.elapsed().as_secs_f64());
        let mut token = V::Null;
        for kind in ["doi", "title"] {
            let mut aliases = json!({});
            for (idx, n) in ids.iter().enumerate() {
                aliases[format!("k{idx}")] =
                    json!([if kind == "doi" { doi(*n) } else { title(*n) }])
            }
            let start = Instant::now();
            let plan = c.call(
                "preview_markers",
                json!({"document":"input.docx","aliases":aliases}),
            )?;
            times[format!("{kind}_preview")] = json!(start.elapsed().as_secs_f64());
            ensure!(
                plan["placements"]
                    .as_array()
                    .is_some_and(|a| a.len() == groups
                        && a.iter().zip(&ids).all(|(p, n)| p["refs"][0]["id"] == *n)),
                "Wrong records in benchmark"
            );
            token = plan["token"].clone();
        }
        let start = Instant::now();
        let staged = c.call(
            "stage_citations",
            json!({"document":"input.docx","token":token,"output":format!("{run}.pending.docx")}),
        )?;
        times["title_stage"] = json!(start.elapsed().as_secs_f64());
        ensure!(staged["temporary_groups"] == groups, "Staging failed");
        samples.push(times)
    }
    let mut median = json!({});
    for k in samples[0].as_object().unwrap().keys() {
        let mut v = samples
            .iter()
            .map(|t| t[k].as_f64().unwrap())
            .collect::<Vec<_>>();
        v.sort_by(f64::total_cmp);
        median[k] = json!((v[(runs - 1) / 2] + v[runs / 2]) / 2.);
    }
    Ok(json!({"rows":rows,"groups":groups,"runs":runs,"seconds":samples,"median_seconds":median}))
}
