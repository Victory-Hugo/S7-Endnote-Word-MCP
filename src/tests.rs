//! Offline regression tests. All documents and databases live in temporary directories.
use super::*;
use accept::{fixture, para};
use base64::{Engine, engine::general_purpose::STANDARD};
use doc::Doc;
use mcp::Server;
use rusqlite::Connection;
use std::os::unix::fs::symlink;

struct ProjectTest {
    dir: tempfile::TempDir,
    lib: PathBuf,
    db: PathBuf,
    doc: PathBuf,
}
impl ProjectTest {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let lib = dir.path().join("演示 #1.enl");
        let db = lib.with_extension("Data").join("sdb/sdb.eni");
        File::create_new(&lib)?;
        fs::create_dir_all(parent(&db))?;
        let con = Connection::open(&db)?;
        con.execute_batch("CREATE TABLE refs(id INTEGER PRIMARY KEY,author TEXT,year TEXT,title TEXT,electronic_resource_number TEXT,secondary_title TEXT,trash_state INTEGER,abstract TEXT,keywords TEXT,notes TEXT);
        INSERT INTO refs VALUES(1,'Wang, X.'||char(13)||'Li, Y.',2020,'Study A','10.1000/a','Journal',0,'摘要🧬text','A'||char(13)||'B','PRIVATE');
        INSERT INTO refs VALUES(2,'Sato, Y.',2019,'Study B','10.1000/b','Journal',0,NULL,NULL,NULL);
        INSERT INTO refs VALUES(3,'Deleted, X.',2000,'Study A','10.1000/a','Journal',1,NULL,NULL,NULL);")?;
        let doc = dir.path().join("a.docx");
        Ok(Self { dir, lib, db, doc })
    }
    fn server(&self) -> Result<Server> {
        Server::new(self.dir.path(), &self.lib, false)
    }
    fn write(&self, body: &str) -> Result<Doc> {
        fixture(&self.doc, body)?;
        Doc::open(&self.doc)
    }
    fn preview(&self, placements: V) -> Result<V> {
        self.server()?.call(
            "preview_citations",
            &json!({"document":"a.docx","placements":placements}),
        )
    }
    fn audit(&self, body: &str) -> Result<V> {
        audit::audit(&self.write(body)?, &records::load(&self.lib)?, 1, 30, true)
    }
}
fn selection(key: &str) -> V {
    json!([{"anchor":"方法","refs":[key]}])
}
fn xml_record() -> &'static str {
    r#"<EndNote><Cite><RecNum>1</RecNum><Author>Wang</Author><Year>2020</Year><record><rec-number>1</rec-number><titles><title>Study A</title></titles><electronic-resource-num>10.1000/a</electronic-resource-num></record></Cite></EndNote>"#
}
fn run(t: &str) -> String {
    format!("<w:r><w:t>{}</w:t></w:r>", doc::escape(t))
}
fn fld(code: &str, display: &str) -> String {
    format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>{}</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{}<w:r><w:fldChar w:fldCharType="end"/></w:r>"#,
        doc::escape(code),
        run(display)
    )
}
fn cite() -> String {
    fld(&format!(" ADDIN EN.CITE {}", xml_record()), "1")
}
fn bib() -> String {
    format!("<w:p>{}</w:p>", fld(" ADDIN EN.REFLIST ", "Wang 2020"))
}
fn native_doc() -> String {
    format!("<w:p>{}{}</w:p>{}", run("方法"), cite(), bib())
}
#[test]
fn sqlite_projection_and_source_untouched() -> Result<()> {
    let p = ProjectTest::new()?;
    let before = fs::read(&p.db)?;
    let rows = records::load(&p.lib)?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows, records::load(&p.db)?);
    assert_eq!(
        rows[0],
        json!({"id":1,"author":"Wang","year":"2020","title":"Study A","doi":"10.1000/a","journal":"Journal"})
    );
    assert_eq!(before, fs::read(p.db)?);
    Ok(())
}
#[test]
fn details_hide_notes_and_trash() -> Result<()> {
    let p = ProjectTest::new()?;
    let mut m = p.server()?;
    let detail = m.call("get_reference", &json!({"record_id":1,"abstract_chars":3}))?;
    assert_eq!(detail["authors"], json!(["Wang, X.", "Li, Y."]));
    assert_eq!(detail["keywords"], json!(["A", "B"]));
    assert_eq!(detail["abstract"], "摘要🧬");
    assert_eq!(detail["abstract_truncated"], true);
    assert!(!detail.to_string().contains("PRIVATE"));
    assert!(m.call("get_reference", &json!({"record_id":3})).is_err());
    Ok(())
}
#[test]
fn wal_cache_invalidates_and_ignores_uncommitted() -> Result<()> {
    let p = ProjectTest::new()?;
    let mut m = p.server()?;
    let mut c = Connection::open(&p.db)?;
    c.execute_batch("PRAGMA journal_mode=WAL;PRAGMA wal_autocheckpoint=0;")?;
    let query = json!({"query":"new"});
    assert_eq!(m.call("search_endnote", &query)?["matches"], json!([]));
    let tx = c.transaction()?;
    tx.execute_batch("UPDATE refs SET title='New' WHERE id=1")?;
    assert_eq!(records::load(&p.lib)?[0]["title"], "Study A");
    tx.commit()?;
    assert_eq!(m.call("search_endnote", &query)?["matches"][0]["id"], 1);
    let tx = c.transaction()?;
    tx.execute_batch("UPDATE refs SET title='Other'")?;
    tx.rollback()?;
    assert_eq!(records::load(&p.lib)?[0]["title"], "New");
    Ok(())
}
#[test]
fn refuse_incomplete_journals_even_if_cached() -> Result<()> {
    let p = ProjectTest::new()?;
    let mut search = records::Search::default();
    for suffix in ["-journal", "-wal"] {
        search.query(&p.lib, "Study", 10)?;
        let path = format!("{}{suffix}", p.db.display());
        fs::write(&path, b"ongoing")?;
        assert!(search.query(&p.lib, "Study", 10).is_err());
        fs::remove_file(path)?
    }
    Ok(())
}
#[test]
fn malformed_database() -> Result<()> {
    let p = ProjectTest::new()?;
    fs::write(&p.db, b"bad")?;
    assert!(records::load(&p.lib).is_err());
    fs::remove_file(&p.db)?;
    Connection::open(&p.db)?.execute_batch("CREATE TABLE refs(id INTEGER PRIMARY KEY)")?;
    assert!(records::load(&p.lib).is_err());
    Ok(())
}
#[test]
fn xml_nested_text_unicode_author_and_exact_search() -> Result<()> {
    let p = ProjectTest::new()?;
    let xml = p.lib.with_extension("xml");
    fs::write(
        &xml,
        r#"<!DOCTYPE xml SYSTEM "EndNote.dtd"><xml xmlns="urn:endnote"><records><record><rec-number>4</rec-number><contributors><authors><author>World Health Organization,</author></authors></contributors><titles><title><style>Genome </style><style>α</style> &amp; β</title></titles><dates><year>2025</year></dates><periodical><full-title>Journal</full-title></periodical><electronic-resource-num>doi: https://doi.org/10.1234/ABC</electronic-resource-num></record></records></xml>"#,
    )?;
    let rows = records::load(&xml)?;
    let lookup = records::Lookup::new(&rows);
    for key in ["Genome  Α & β", "#4", " DOI:10.1234/abc "] {
        assert_eq!(lookup.resolve(key)?["author"], "World Health Organization")
    }
    for key in ["Genome", "4", "#43", "10.1234/ab", ""] {
        assert!(lookup.resolve(key).is_err())
    }
    let mut search = records::Search::default();
    for q in [
        "organization Journal 2025",
        "https://doi.org/10.1234/abc",
        "#4",
        "",
    ] {
        assert_eq!(search.query(&xml, q, 1)?.1[0]["id"], 4)
    }
    assert!(records::read(&xml, true, None).is_err());
    Ok(())
}
#[test]
fn rejects_entities_missing_duplicate_numbers() -> Result<()> {
    let p = ProjectTest::new()?;
    let xml = p.lib.with_extension("xml");
    for text in [
        "<xml/>",
        "<records><record/></records>",
        "<records><record><rec-number>1</rec-number></record><record><rec-number>1</rec-number></record></records>",
        r#"<!DOCTYPE xml [<!ENTITY x "test">]><xml><records/></xml>"#,
    ] {
        fs::write(&xml, text)?;
        assert!(records::load(&xml).is_err());
        fs::write(
            &xml,
            [0xfeffu16]
                .into_iter()
                .chain(text.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
        assert!(records::load(&xml).is_err());
    }
    Ok(())
}
#[test]
fn normalize_doi_and_author() {
    assert_eq!(
        records::doi(" DOI: https://dx.doi.org/10.1234/A%2FB?x=1"),
        "10.1234/a/b"
    );
    for t in [
        "10.1/foo",
        "10.1234/",
        "10.1234/a b",
        "http://other/10.1234/a",
        "10.1234/x\u{7f}",
    ] {
        assert_eq!(records::doi(t), "")
    }
    assert_eq!(records::surname("Ada Wu"), "Wu");
    assert_eq!(records::surname("de María, A."), "de María");
}
#[test]
fn paths_are_confined() -> Result<()> {
    let p = ProjectTest::new()?;
    let root = p.dir.path();
    symlink("/tmp", root.join("escape"))?;
    symlink(&p.lib, root.join("bad.docx"))?;
    for n in [
        "a.ris",
        "../a.docx",
        "/a.docx",
        r"C:\x.docx",
        "escape/file.docx",
        "bad.docx",
        "file:ads.docx",
    ] {
        assert!(mcp::confined(root, n, "docx").is_err())
    }
    assert_eq!(mcp::confined(root, "a.docx", "docx")?, p.doc);
    Ok(())
}
#[test]
fn lock_is_exclusive() -> Result<()> {
    let p = ProjectTest::new()?;
    let file = p.dir.path().join("lock");
    let first = native::lock(&file)?;
    assert!(native::lock(&file).is_err());
    drop(first);
    native::lock(&file)?;
    Ok(())
}
#[test]
fn ambiguous_doi_after_preview_does_not_overwrite_selector() -> Result<()> {
    let p = ProjectTest::new()?;
    p.write(&para("方法 [[cite:key]]"))?;
    let mut m = p.server()?;
    let mut tokens = vec![];
    for key in ["10.1000/a", "#1", "Study A"] {
        let v = m.call(
            "preview_markers",
            &json!({"document":"a.docx","aliases":{"key":[key]}}),
        )?;
        tokens.push(v["token"].clone())
    }
    assert_eq!(tokens.iter().collect::<HashSet<_>>().len(), 3);
    Connection::open(&p.db)?.execute_batch("UPDATE refs SET trash_state=0 WHERE id=3")?;
    let v = m.call(
        "preview_markers",
        &json!({"document":"a.docx","aliases":{"key":["10.1000/a"]}}),
    )?;
    assert_eq!(v["status"], "needs_resolution");
    assert!(v.get("token").is_none());
    for index in [0, 2, 1] {
        let result = m.call(
            "stage_citations",
            &json!({"document":"a.docx","output":"out.pending.docx","token":tokens[index]}),
        );
        assert_eq!(result.is_ok(), index == 1)
    }
    Ok(())
}
#[test]
fn token_binds_path_and_anchor_and_default_mode() -> Result<()> {
    let p = ProjectTest::new()?;
    p.write(&para("本文方法"))?;
    let mut m = p.server()?;
    let plan = p.preview(selection("#1"))?;
    assert_ne!(
        plan["token"],
        p.preview(json!([{"anchor":"本文方法","refs":["#1"]}]))?["token"]
    );
    assert_eq!(
        plan["token"],
        p.preview(json!([{"anchor":"方法","refs":["#1"],"mode":"after"}]))?["token"]
    );
    fs::copy(&p.doc, p.dir.path().join("other.docx"))?;
    let args = json!({"document":"other.docx","placements":selection("#1"),"token":plan["token"],"output":"x.pending.docx"});
    assert!(m.call("stage_citations", &args).is_err());
    Ok(())
}
#[test]
fn library_change_invalidates_preview() -> Result<()> {
    let p = ProjectTest::new()?;
    p.write(&para("方法"))?;
    let mut m = p.server()?;
    let v = m.call(
        "preview_citations",
        &json!({"document":"a.docx","placements":selection("#1")}),
    )?;
    Connection::open(&p.db)?.execute_batch("UPDATE refs SET title='Changed' WHERE id=1")?;
    assert!(
        m.call(
            "stage_citations",
            &json!({"document":"a.docx","output":"z.pending.docx","token":v["token"]})
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn numbered_double_brace_must_be_handled() -> Result<()> {
    let p = ProjectTest::new()?;
    let d = p.write(&para("方法。{{CITE:#2}}"))?;
    assert_eq!(d.summary()["temporary_citations"], 0);
    assert!(p.preview(selection("#1")).is_err());
    assert_eq!(
        p.server()?
            .call("preview_markers", &json!({"document":"a.docx"}))?["new_groups"],
        1
    );
    assert_eq!(
        doc::temps("{Wang, 2020 #1} {{cite:#2}} {W, 1999 #3}").count(),
        2
    );
    Ok(())
}
#[test]
fn split_runs_and_repeated_markers_in_table() -> Result<()> {
    let p = ProjectTest::new()?;
    let d = p.write(&format!(
        "<w:tbl><w:tr><w:tc><w:p>{}{}</w:p></w:tc></w:tr></w:tbl>",
        run("🧬 方法 & [[cite:"),
        run("a]]。又 [[cite:a]]。")
    ))?;
    let mut m = p.server()?;
    let v = m.call(
        "preview_markers",
        &json!({"document":"a.docx","aliases":{"a":["#1","#2"]}}),
    )?;
    assert_eq!(v["new_groups"], 2);
    assert_eq!(v["placements"][0]["start"], 7);
    let mut a = json!({"document":"a.docx","token":v["token"],"output":"out.docx"});
    assert!(m.call("stage_citations", &a).is_err());
    a["output"] = json!("out.pending.docx");
    assert_eq!(
        m.call("stage_citations", &a)?["native_fields_created"],
        false
    );
    assert!(m.call("stage_citations", &a).is_err());
    assert!(m.call("verify_citations", &a).is_err());
    let changed = Doc::open(&p.dir.path().join("out.pending.docx"))?;
    assert_eq!(
        changed.paras[0].text,
        "🧬 方法 & {Wang, 2020 #1; Sato, 2019 #2}。又 {Wang, 2020 #1; Sato, 2019 #2}。"
    );
    assert_eq!(digest(fs::read(&p.doc)?), d.hash);
    Ok(())
}
#[test]
fn no_partial_resolution_and_duplicate_detection() -> Result<()> {
    let p = ProjectTest::new()?;
    p.write(&para(
        "[[cite:#1]]。[[cite:unknown]]。{{CITE:#1;#1}} [[cite:broken",
    ))?;
    let plan = p
        .server()?
        .call("preview_markers", &json!({"document":"a.docx"}))?;
    assert_eq!(plan["issues"].as_array().unwrap().len(), 3);
    assert!(plan.get("token").is_none());
    Ok(())
}
#[test]
fn repeated_anchor_and_ambiguous_locations() -> Result<()> {
    let p = ProjectTest::new()?;
    let d = p.write(&para("方法。方法。aaa"))?;
    assert!(d.locate("方法", None, None).is_err());
    assert!(d.locate("aa", Some(1), None).is_err());
    assert_eq!(d.locate("方法", Some(1), Some(2))?.1, 3);
    assert!(d.locate("方法", None, Some(2)).is_err());
    Ok(())
}
#[test]
fn reject_protected_and_revised_text() -> Result<()> {
    for tag in ["ins", "hyperlink", "sdt", "moveTo", "smartTag", "customXml"] {
        let p = ProjectTest::new()?;
        p.write(&format!("<w:p><w:{tag}>{}</w:{tag}></w:p>", run("方法")))?;
        assert!(p.preview(selection("#1")).is_err())
    }
    Ok(())
}
#[test]
fn bad_placement_modes_and_adjacent_edits() -> Result<()> {
    let p = ProjectTest::new()?;
    p.write(&para("方法 [1–3] 结论"))?;
    for req in [
        json!([]),
        json!([{"anchor":"方法","refs":["#1"],"mode":"replace"}]),
        json!([{"anchor":"方法","refs":["#1","Study A"]}]),
        json!([{"anchor":"方法","refs":["#1"],"unknown":true}]),
        json!([{"anchor":"方法","refs":["#1"]},{"anchor":"[1–3]","refs":["#2"],"mode":"replace"}]),
    ] {
        assert!(p.preview(req).is_err())
    }
    p.preview(json!([{"anchor":"[1–3]","refs":["#1"],"mode":"replace"}]))?;
    Ok(())
}
#[test]
fn rejects_existing_neighbor_and_temp() -> Result<()> {
    for body in [native_doc(), para("方法 {Wang, 2020 #1}")] {
        let p = ProjectTest::new()?;
        p.write(&body)?;
        assert!(p.preview(selection("#2")).is_err())
    }
    Ok(())
}
#[test]
fn internal_number_conflict_blocks_even_matching_doi() -> Result<()> {
    let p = ProjectTest::new()?;
    let body = native_doc().replace("RecNum&gt;1", "RecNum&gt;2") + &para("其他");
    let a = p.audit(&body)?;
    assert_eq!(a["counts"]["internal_record_number_conflict"], 1);
    assert_eq!(a["items"][0]["embedded"]["cite_recnum"], "2");
    assert_eq!(a["items"][0]["embedded"]["record_number"], "1");
    assert!(p.preview(json!([{"anchor":"其他","refs":["#1"]}])).is_err());
    Ok(())
}
#[test]
fn legacy_single_number_is_allowed() -> Result<()> {
    for k in ["<RecNum>1</RecNum>", "<rec-number>1</rec-number>"] {
        let p = ProjectTest::new()?;
        assert_eq!(
            p.audit(&native_doc().replace(&doc::escape(k), ""))?["status"],
            "matched"
        )
    }
    Ok(())
}
#[test]
fn cross_reference_and_citation_swap_detected() -> Result<()> {
    let p = ProjectTest::new()?;
    let other = fld(" REF fig1 ", "Fig. 1");
    let make = |a: &str, b: &str| format!("<w:p>{a}{}{b}</w:p>{}", run("正文"), bib());
    let a = p.write(&make(&cite(), &other))?;
    let path = p.dir.path().join("moved.docx");
    fixture(&path, &make(&other, &cite()))?;
    let b = Doc::open(&path)?;
    assert_eq!(a.paras[0].text, b.paras[0].text);
    assert_ne!(accept::groups(&a), accept::groups(&b));
    assert_ne!(workflow::main_text(&a), workflow::main_text(&b));
    Ok(())
}
#[test]
fn nested_binary_field_and_multiline_bibliography() -> Result<()> {
    let p = ProjectTest::new()?;
    let b64 = STANDARD.encode(xml_record());
    let nested = format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"><w:fldData>{b64}</w:fldData></w:fldChar></w:r><w:r><w:instrText> ADDIN EN.CITE.DATA </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
    );
    let citation = fld(" ADDIN EN.CITE ", "1").replace(
        r#"<w:r><w:fldChar w:fldCharType="separate"/>"#,
        &format!(r#"{nested}<w:r><w:fldChar w:fldCharType="separate"/>"#),
    );
    let d = p.write(&format!(
        "<w:p>{citation}</w:p>{}",
        bib().replace(
            &run("Wang 2020"),
            &format!("{}</w:p><w:p>{}", run("one"), run("two"))
        )
    ))?;
    assert_eq!(d.summary()["data_fields"], 1);
    assert_eq!(d.summary()["embedded_records"], 1);
    assert_eq!(d.bibs, ["onetwo"]);
    Ok(())
}

// Word may leave unused bits set in the last Base64 sextet of w:fldData.
fn word_binary_doc(tail: &str) -> String {
    let mut xml = xml_record().to_owned();
    while !xml.len().is_multiple_of(3) {
        xml.push(' ');
    }
    let data = format!("{}\r\n{tail}", STANDARD.encode(xml));
    let field = fld(" ADDIN EN.CITE ", "1").replacen(
        r#"<w:fldChar w:fldCharType="begin"/>"#,
        &format!(r#"<w:fldChar w:fldCharType="begin"><w:fldData>{data}</w:fldData></w:fldChar>"#),
        1,
    );
    format!("<w:p>{}{field}</w:p>{}", run("方法"), bib())
}

#[test]
fn word_binary_padding_bits_survive_audit_and_write_verification() -> Result<()> {
    let p = ProjectTest::new()?;
    let d = p.write(&para("方法"))?;
    let rows = records::load(&p.lib)?;
    let plan = workflow::plan(
        &d,
        &p.doc,
        &p.lib,
        &records::Lookup::new(&rows),
        &serde_json::from_value::<Vec<_>>(selection("#1"))?,
    )?;
    // Both encodings decode to the same NUL suffix as their canonical form.
    for tail in ["AA==", "AG==", "AAA=", "AAB="] {
        let out = p.dir.path().join(format!("{}.docx", random()?));
        fixture(&out, &word_binary_doc(tail))?;
        let audit = audit::audit(&Doc::open(&out)?, &rows, 1, 30, true)?;
        assert_eq!(audit["counts"]["matched"], 1, "{tail}");
        assert_eq!(workflow::verify(&plan, &out)?["status"], "verified");
    }
    Ok(())
}

#[test]
fn word_binary_padding_still_rejects_corrupt_fields() -> Result<()> {
    for tail in ["A!==", "AA=", "=AAA", "AA==="] {
        let p = ProjectTest::new()?;
        let result = p.audit(&word_binary_doc(tail))?;
        assert_eq!(result["counts"]["unreadable_group"], 1, "{tail}");
    }
    Ok(())
}

#[test]
fn unreadable_unbalanced_or_empty_fields() -> Result<()> {
    let p = ProjectTest::new()?;
    let r = p.audit(&format!("<w:p>{}</w:p>", fld("ADDIN EN.CITE", "")))?;
    for k in ["unreadable_group", "empty_display", "missing_bibliography"] {
        assert_eq!(r["counts"][k], 1)
    }
    for a in ["begin", "end", "separate"] {
        let p = ProjectTest::new()?;
        assert!(
            p.write(&format!(
                r#"<w:p><w:r><w:fldChar w:fldCharType="{a}"/></w:r></w:p>"#
            ))
            .is_err()
        )
    }
    Ok(())
}
#[test]
fn identity_and_position_verification() -> Result<()> {
    let p = ProjectTest::new()?;
    let d = p.write(&para("方法"))?;
    let rows = records::load(&p.lib)?;
    let plan = workflow::plan(
        &d,
        &p.doc,
        &p.lib,
        &records::Lookup::new(&rows),
        &serde_json::from_value::<Vec<_>>(selection("#1"))?,
    )?;
    let out = p.dir.path().join("native.docx");
    fixture(&out, &native_doc())?;
    assert_eq!(workflow::verify(&plan, &out)?["status"], "verified");
    for body in [
        native_doc().replace("10.1000/a", "10.1000/b"),
        native_doc().replace("方法", "错位"),
        native_doc().replace(&bib(), ""),
        native_doc().replace("RecNum&gt;1", "RecNum&gt;2"),
    ] {
        let out = p.dir.path().join(format!("{}.docx", random()?));
        fixture(&out, &body)?;
        assert!(workflow::verify(&plan, &out).is_err())
    }
    Ok(())
}
#[test]
fn audit_empty_and_pagination() -> Result<()> {
    let p = ProjectTest::new()?;
    assert_eq!(p.audit(&para("No references"))?["status"], "no_citations");
    let p = ProjectTest::new()?;
    let d = p.write(&(native_doc() + &para("[[cite:#1]] {Wang, 2020 #1}")))?;
    let a = audit::audit(&d, &records::load(&p.lib)?, 1, 1, false)?;
    assert_eq!(a["counts"]["matched"], 1);
    assert_eq!(a["issue_count"], 2);
    assert_eq!(a["next_start"], 2);
    Ok(())
}
fn meta() -> V {
    json!({"title":"Étude α 与 β","journal":"Journal","authors":["de Wu, A.","团队,"],"year":2024,"doi":"doi: 10.1234/TeST","volume":12,"issue":3,"pages":"S24–S31","issn":"1234567x"})
}
#[test]
fn crossref_prefers_print_date_and_strips_markup() -> Result<()> {
    let w = json!({"DOI":"10.1234/TEST","type":"journal-article","title":["A <i>new</i> test &amp; <jats:sub>α</jats:sub>"],"container-title":["Full Journal"],"author":[{"family":"de Wu","given":"A.","suffix":"Jr."},{"name":"团队"}],"published-print":{"date-parts":[[2025,2]]},"published-online":{"date-parts":[[2024,12]]},"article-number":"e09236","ISSN":["1234-567X"]});
    let v = metadata::crossref(&w, "10.1234/test")?;
    assert_eq!(v["title"], "A new test & α");
    assert_eq!(v["year"], "2025");
    assert_eq!(v["authors"], json!(["de Wu, A., Jr.", "团队,"]));
    assert_eq!(v["pages"], "e09236");
    for k in ["DOI", "type", "author", "title", "container-title"] {
        let mut bad = w.clone();
        bad[k] = V::Null;
        assert!(metadata::crossref(&bad, "10.1234/test").is_err())
    }
    Ok(())
}
#[test]
fn ris_roundtrip() -> Result<()> {
    let p = ProjectTest::new()?;
    let path = p.lib.with_extension("ris");
    let item = metadata::validate(&meta())?;
    let mut corp = item.clone();
    corp["authors"] = json!(["Genome Consortium,"]);
    corp["doi"] = json!("");
    corp["pages"] = json!("e6789");
    let rows = vec![item, corp];
    let data = metadata::encode(&rows, "ris")?;
    let t = std::str::from_utf8(&data)?;
    assert!(!t.replace("\r\n", "").contains('\n'));
    assert!(t.contains("SP  - S24\r\nEP  - S31"));
    assert!(t.contains("SN  - 1234-567X"));
    fs::write(&path, &data)?;
    assert_eq!(metadata::ris(&path)?, rows);
    assert_eq!(metadata::encode(&metadata::ris(&path)?, "ris")?, data);
    let txt = String::from_utf8(metadata::encode(&rows, "enw")?)?;
    assert!(txt.starts_with("%0 Journal Article\r\n%A de Wu, A."));
    assert!(txt.contains("%R 10.1234/test\r\n"));
    Ok(())
}
#[test]
fn ris_variants_and_discard_private_fields() -> Result<()> {
    let p = ProjectTest::new()?;
    let file = p.lib.with_extension("ris");
    fs::write(
        &file,
        "\u{feff}TY  - JOUR\nA1  - Wang, C.\nY1  - 2023/02/03/\nT1  - Title\n      continued\nJO  - J.\nJF  - Journal\nUR  - file:///private.pdf\nL1  - file:///private.pdf\nN1  - private\nER  -\n",
    )?;
    let rows = metadata::ris(&file)?;
    assert_eq!(
        rows[0],
        json!({"authors":["Wang, C."],"title":"Title continued","journal":"Journal","year":"2023","doi":""})
    );
    Ok(())
}
#[test]
fn refuse_incomplete_or_conflicting_ris() -> Result<()> {
    let p = ProjectTest::new()?;
    let file = p.lib.with_extension("ris");
    let data = String::from_utf8(metadata::encode(&[meta()], "ris")?)?;
    for bad in [
        String::new(),
        data.replace("ER  - ", ""),
        data.replace("JOUR", "BOOK"),
        data.replace("TY  -", "TU  -"),
        data.replace("TI  -", "TY  - JOUR\r\nTI  -"),
        data.replace("DO  -", "DO  - 10.1234/wrong\r\nDO  -"),
        data.replace("PY  -", "\0PY  -"),
        data + "UR  - x",
    ] {
        fs::write(&file, bad)?;
        assert!(metadata::ris(&file).is_err())
    }
    Ok(())
}
macro_rules! invalid_article {
    ($($name:ident,$key:literal,$val:expr);+ $(;)?)=>{$(
        #[test] fn $name(){let mut v=meta();v[$key]=json!($val);assert!(metadata::encode(&[v.clone()],"ris").is_err());assert!(metadata::encode(&[v],"enw").is_err());}
    )+}
}
invalid_article! {
    invalid_doi,"doi","unknown"; injected_ris_tag,"title","x\nER  - "; authors_as_string,"authors","Wang";
    injected_author,"authors",["Wang, A.\rTY  - JOUR"]; joined_authors,"authors",["Wang, A.; Wu, B."];
    ambiguous_name,"authors",["Ada Lovelace"]; bad_year,"year","2022x"; line_separator,"journal","J\u{2028}L2  - file:";
    no_journal,"journal",""; bad_volume,"volume","7\0"; unsupported_type,"type","unknown"; file_url,"url","file:///x";
    doi_url_mismatch,"url","https://doi.org/10.1234/y"; credentials_in_url,"url","https://a:b@example.org";
    bad_issn,"issn","invalid"; no_authors,"authors",Vec::<String>::new(); no_title,"title"," ";
}
#[test]
fn tracking_and_custom_delimiters() -> Result<()> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    let p = ProjectTest::new()?;
    fixture(&p.doc, &para("方法"))?;
    let mut z = ZipWriter::new_append(File::options().read(true).write(true).open(&p.doc)?)?;
    z.start_file("word/settings.xml", SimpleFileOptions::default())?;
    write!(
        z,
        r#"<w:settings xmlns:w="{}"><w:trackRevisions/><w:docVars><w:docVar w:name="EN.Layout" w:val="&lt;Layout&gt;&lt;Style&gt;Cell&lt;/Style&gt;&lt;LeftDelim&gt;[&lt;/LeftDelim&gt;&lt;/Layout&gt;"/></w:docVars></w:settings>"#,
        doc::W
    )?;
    z.finish()?;
    let d = Doc::open(&p.doc)?;
    assert!(d.tracking && !d.curly);
    assert_eq!(d.style, "Cell");
    assert!(p.preview(selection("#1")).is_err());
    Ok(())
}
#[test]
fn refuse_signed_or_macro_documents() -> Result<()> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    for name in ["word/vbaProject.bin", "_xmlsignatures/sig1.xml"] {
        let p = ProjectTest::new()?;
        fixture(&p.doc, &para("test"))?;
        let mut z = ZipWriter::new_append(File::options().read(true).write(true).open(&p.doc)?)?;
        z.start_file(name, SimpleFileOptions::default())?;
        z.finish()?;
        assert!(Doc::open(&p.doc).is_err())
    }
    Ok(())
}
#[test]
fn all_audit_mismatch_reasons() -> Result<()> {
    for (key, replacement, status) in [
        ("Study A", "Other", "metadata_conflict"),
        ("10.1000/a", "10.1000/bad", "record_number_conflict"),
        ("1&lt;", "2&lt;", "different_record_number"),
    ] {
        let p = ProjectTest::new()?;
        let v = p.audit(&native_doc().replace(key, replacement))?;
        assert_eq!(v["counts"][status], 1, "{v}")
    }
    let p = ProjectTest::new()?;
    Connection::open(&p.db)?.execute_batch("UPDATE refs SET trash_state=0")?;
    assert_eq!(p.audit(&native_doc())?["counts"]["ambiguous"], 1);
    let p = ProjectTest::new()?;
    Connection::open(&p.db)?.execute_batch("DELETE FROM refs")?;
    assert_eq!(p.audit(&native_doc())?["counts"]["not_in_library"], 1);
    Ok(())
}
#[test]
fn reject_invalid_arguments_in_read_only_mode() -> Result<()> {
    let p = ProjectTest::new()?;
    let mut m = Server::new(p.dir.path(), &p.lib, true)?;
    for tool in [
        "probe_word",
        "preview_import",
        "import_into_endnote",
        "stage_citations",
        "apply_citations",
        "unknown",
    ] {
        assert!(m.call(tool, &json!({})).is_err())
    }
    for a in [
        json!({"limit":-1}),
        json!({"limit":101}),
        json!({"start":0}),
        json!({"start":false}),
        json!({"folder":"/"}),
        json!({"extra":"x"}),
    ] {
        assert!(m.call("list_documents", &a).is_err())
    }
    Ok(())
}
#[test]
fn list_pagination_and_session_expiry() -> Result<()> {
    let p = ProjectTest::new()?;
    let mut m = p.server()?;
    p.write(
        &(0..17)
            .map(|i| para(&format!("方法{i}")))
            .collect::<String>(),
    )?;
    for name in ["b.ris", ".c.ris", "~$z.docx", "unrelated.txt"] {
        File::create_new(p.dir.path().join(name))?;
    }
    let list = m.call("list_documents", &json!({"limit":1}))?;
    assert_eq!(list["items"], json!(["a.docx"]));
    assert_eq!(list["next_start"], 2);
    assert_eq!(list["total"], 2);
    let mut first = V::Null;
    for i in 1..=17 {
        let preview=m.call("preview_citations",&json!({"document":"a.docx","placements":[{"anchor":"方法","paragraph":i,"refs":["#1"]}]}))?;
        if i == 1 {
            first = preview["token"].clone()
        }
    }
    assert!(
        m.call(
            "stage_citations",
            &json!({"document":"a.docx","token":first,"output":"a.pending.docx"})
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn fresh_snapshot_detects_only_wal_changes_with_same_record_count() -> Result<()> {
    let p = ProjectTest::new()?;
    let c = Connection::open(&p.db)?;
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")?;
    let before = fs::read(&p.db)?;
    let mut search = records::Search::default();
    assert_eq!(search.fresh(&p.lib)?[0]["title"], "Study A");
    for title in ["Study B", "Study C", "Study A"] {
        c.execute("UPDATE refs SET title=? WHERE id=1", [title])?;
        assert_eq!(fs::read(&p.db)?, before);
        assert_eq!(search.fresh(&p.lib)?[0]["title"], title);
        assert_eq!(search.fresh(&p.lib)?[0]["title"], title);
    }
    Ok(())
}
/// The shape found in a real manuscript: the number sits before an empty field,
/// and both are inside the link added by a refresh.
fn detached(lead: &str, shown: &str) -> String {
    let data = xml_record().replacen(
        "<Cite>",
        &format!(r#"<Cite><DisplayText><style face="superscript">{shown}</style></DisplayText>"#),
        1,
    );
    let field = fld(&format!(" ADDIN EN.CITE {data}"), "").replace(&run(""), "");
    format!(
        r#"<w:hyperlink w:anchor="_ENREF_1" w:history="1"><w:r><w:rPr><w:rStyle w:val="af3"/><w:vertAlign w:val="superscript"/></w:rPr><w:t>{lead}</w:t></w:r>{field}</w:hyperlink>"#
    )
}
fn linked_settings(p: &ProjectTest, extra: &str) -> Result<()> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    let mut z = ZipWriter::new_append(File::options().read(true).write(true).open(&p.doc)?)?;
    for (name, xml) in [
        (
            "word/settings.xml",
            format!(
                r#"<w:settings xmlns:w="{}">{extra}<w:docVars><w:docVar w:name="EN.Layout" w:val="&lt;ENLayout&gt;&lt;Style&gt;Nature&lt;/Style&gt;&lt;HyperlinksEnabled&gt;1&lt;/HyperlinksEnabled&gt;&lt;/ENLayout&gt;"/></w:docVars></w:settings>"#,
                doc::W
            ),
        ),
        (
            "word/styles.xml",
            format!(
                r#"<w:styles xmlns:w="{}"><w:style w:type="character" w:styleId="af3"><w:name w:val="Hyperlink"/></w:style></w:styles>"#,
                doc::W
            ),
        ),
    ] {
        z.start_file(name, SimpleFileOptions::default())?;
        z.write_all(xml.as_bytes())?
    }
    z.finish()?;
    Ok(())
}
#[test]
fn detached_citation_is_reported_and_repaired() -> Result<()> {
    let p = ProjectTest::new()?;
    let body = format!(
        "<w:p>{}{}{}{}</w:p>{}",
        run("方法"),
        detached("1", "1"),
        run("。"),
        cite(),
        bib()
    );
    fixture(&p.doc, &body)?;
    linked_settings(&p, "")?;
    let before = fs::read(&p.doc)?;
    let mut server = p.server()?;
    let audit = server.call("audit_citations", &json!({"document":"a.docx"}))?;
    assert_eq!(audit["counts"]["detached_display"], 1);
    assert!(audit["counts"]["empty_display"].is_null());
    assert_eq!(audit["items"][0]["repairable"], true);
    assert_eq!(audit["source"]["citation_hyperlinks"], true);

    let preview = server.call("repair_citation_fields", &json!({"document":"a.docx"}))?;
    assert_eq!(preview["status"], "preview");
    assert_eq!(fs::read_dir(p.dir.path())?.count(), 3);

    let args = json!({"document":"a.docx","output":"fixed.docx"});
    let done = server.call("repair_citation_fields", &args)?;
    assert_eq!(
        (&done["status"], &done["repaired"]),
        (&json!("repaired"), &json!(1))
    );
    assert_eq!(fs::read(&p.doc)?, before);
    let d = Doc::open(&p.dir.path().join("fixed.docx"))?;
    assert_eq!(d.hyperlinks, Some(false));
    assert_eq!(d.style, "Nature");
    assert_eq!(d.cites().next().unwrap().1.display, "1");
    assert_eq!(d.paras[0].text, "方法\u{fffc}。\u{fffc}");
    assert!(!d.xml.contains("w:hyperlink") && !d.xml.contains("af3"));
    assert!(d.xml.contains("superscript"));
    let audit = server.call("audit_citations", &json!({"document":"fixed.docx"}))?;
    assert_eq!(audit["status"], "matched");
    let again = server.call("repair_citation_fields", &json!({"document":"fixed.docx"}))?;
    assert_eq!(again["status"], "clean");
    assert!(server.call("repair_citation_fields", &args).is_err());
    Ok(())
}
#[test]
fn doubtful_detached_citations_stay_for_review() -> Result<()> {
    for (lead, shown) in [("11", "1"), ("1", ""), (" 1", "1")] {
        let p = ProjectTest::new()?;
        p.write(&format!("<w:p>{}</w:p>{}", detached(lead, shown), bib()))?;
        let v = p.server()?.call(
            "repair_citation_fields",
            &json!({"document":"a.docx","output":"fixed.docx"}),
        )?;
        assert_eq!(v["status"], "review");
        assert_eq!(
            v["unresolved"][0]["reason"],
            "text_differs_from_embedded_display"
        );
        assert!(!p.dir.path().join("fixed.docx").exists());
    }
    // Other text before the field, or an unrelated link, is never moved.
    for body in [
        detached("1", "1").replace("<w:t>1</w:t>", "<w:t>1</w:t><w:tab/>"),
        detached("1", "1").replace("_ENREF_1", "Other"),
    ] {
        let p = ProjectTest::new()?;
        let d = p.write(&format!("<w:p>{body}</w:p>{}", bib()))?;
        assert!(repair::find(&d)?.iter().all(|x| x.reason().is_some()));
    }
    Ok(())
}
#[test]
fn repair_reports_unknown_links_other_empty_fields_and_bad_names() -> Result<()> {
    // No EN.Layout, an unreadable styles part, and one empty field of another shape.
    use zip::{ZipWriter, write::SimpleFileOptions};
    let p = ProjectTest::new()?;
    let empty = fld(&format!(" ADDIN EN.CITE {}", xml_record()), "");
    fixture(
        &p.doc,
        &format!("<w:p>{}{empty}</w:p>{}", detached("1", "1"), bib()),
    )?;
    let mut z = ZipWriter::new_append(File::options().read(true).write(true).open(&p.doc)?)?;
    z.start_file("word/styles.xml", SimpleFileOptions::default())?;
    z.write_all(b"<broken")?;
    z.finish()?;
    let mut server = p.server()?;
    let audit = server.call("audit_citations", &json!({"document":"a.docx"}))?;
    assert_eq!(audit["counts"]["detached_display"], 1);
    assert_eq!(audit["counts"]["empty_display"], 1);
    let out = p.dir.path().join("fixed.docx");
    assert!(repair::run(&p.doc, Some(&out.with_extension("doc"))).is_err());
    let v = repair::run(&p.doc, Some(&out))?;
    assert_eq!(
        (&v["status"], &v["repaired"]),
        (&json!("review"), &json!(1))
    );
    assert_eq!(v["other_empty_fields"], 1);
    assert!(v["citation_hyperlinks"].is_null() && v["warning"].is_string());
    // Nothing repairable is left, but the document must not be called clean.
    assert_eq!(repair::run(&out, None)?["status"], "review");
    Ok(())
}
#[test]
fn repair_refuses_tracked_documents_and_leaves_no_output() -> Result<()> {
    let p = ProjectTest::new()?;
    fixture(
        &p.doc,
        &format!("<w:p>{}</w:p>{}", detached("1", "1"), bib()),
    )?;
    linked_settings(&p, "<w:trackRevisions/>")?;
    assert_eq!(repair::run(&p.doc, None)?["status"], "blocked");
    let audit = p
        .server()?
        .call("audit_citations", &json!({"document":"a.docx"}))?;
    assert_eq!(audit["items"][0]["repairable"], false);
    assert_eq!(audit["items"][0]["reason"], "track_changes");
    let r = p.server()?.call(
        "repair_citation_fields",
        &json!({"document":"a.docx","output":"fixed.docx"}),
    );
    assert!(r.is_err() && !p.dir.path().join("fixed.docx").exists());
    Ok(())
}
