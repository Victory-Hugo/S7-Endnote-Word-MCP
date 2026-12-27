use super::*;
fn fixture(body: &str) -> Result<Doc> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("a.docx");
    let mut z = zip::ZipWriter::new(File::create_new(&path)?);
    z.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )?;
    write!(
        z,
        r#"<w:document xmlns:w="{}"><w:body>{body}</w:body></w:document>"#,
        doc::W
    )?;
    z.finish()?;
    Doc::open(&path)
}
fn sample() -> Result<Doc> {
    fixture(
        r#"<w:p><w:r><w:t>3.0 × 10⁻⁸ [</w:t></w:r><w:hyperlink w:anchor="Study1"><w:r><w:t>1</w:t></w:r></w:hyperlink><w:r><w:t>] then [1,2]</w:t></w:r></w:p><w:p><w:r><w:t>References</w:t></w:r></w:p><w:p><w:r><w:t>[1] Wu. On discovery. Journal (2022). doi:10.1234/test</w:t></w:r></w:p><w:p><w:r><w:t>[2] Unclear source.</w:t></w:r></w:p>"#,
    )
}
fn record() -> V {
    json!({"id":12,"authors":["Wu, A"],"author":"Wu","year":"2022","journal":"Journal","title":"On discovery","doi":"10.1234/test","db":"abcdefghijkl","updated":"1679999000","type_id":"0"})
}
#[test]
fn bounded_ranges() {
    assert_eq!(numbers("[1–3，5;7]"), Some(vec![1, 2, 3, 5, 7]));
    for t in ["[3-1]", "[0]", "[3-4-5]", "[1-9999999999]", "[]"] {
        assert!(numbers(t).is_none())
    }
}
#[test]
fn mixed_partial_review_preserves_uncertain_groups() -> Result<()> {
    let d = sample()?;
    let mut x = scan(&d)?;
    assert_eq!(x.groups.len(), 2);
    assert_eq!(x.items.len(), 2);
    let rows = [record()];
    mapping::match_items(&mut x, &rows, &json!({"offline":true}))?;
    assert_eq!(x.issues.len(), 2);
    let dir = tempfile::tempdir()?;
    let copy = render::convert(&d, &mut x, &rows, dir.path(), None)?;
    let prepared = Doc::open(&copy)?;
    assert_eq!(
        prepared.paras[0].text,
        "3.0 × 10⁻⁸ {Wu, 2022 #12} then [1,2]"
    );
    assert_eq!(prepared.paras[3].text, "[2] Unclear source.");
    assert!(render::bind(&prepared, &rows, &copy)?);
    let native = Doc::open(&copy)?;
    assert_eq!(
        native.cites().next().unwrap().1.refs[0]["db"],
        "abcdefghijkl"
    );
    assert!(native.xml.contains("\r\n</w:fldData>"));
    Ok(())
}
#[test]
fn duplicate_local_doi_is_ambiguous() -> Result<()> {
    let mut x = scan(&sample()?)?;
    mapping::match_items(&mut x, &[record(), record()], &json!({"offline":true}))?;
    assert_eq!(x.items[&1]["reason"], "ambiguous");
    Ok(())
}
#[test]
fn different_title_blocks_match() -> Result<()> {
    let mut x = scan(&sample()?)?;
    let mut r = record();
    r["title"] = json!("Wrong title");
    mapping::match_items(&mut x, &[r], &json!({"offline":true}))?;
    assert_eq!(x.items[&1]["reason"], "title_conflict");
    Ok(())
}
#[test]
fn reports_are_inert_and_no_clobber() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let report = json!({"summary":{},"issues":[{"reason":"<script>","candidate":"=1+1"}]});
    report::write(dir.path(), &report)?;
    assert!(!fs::read_to_string(dir.path().join("Validation_Report.html"))?.contains("<script>"));
    let mut z = zip::ZipArchive::new(File::open(dir.path().join("Unresolved_References.xlsx"))?)?;
    let mut text = String::new();
    z.by_name("xl/worksheets/sheet1.xml")?
        .read_to_string(&mut text)?;
    assert!(text.contains("=1+1") && !text.contains("<f>"));
    assert!(report::write(dir.path(), &report).is_err());
    Ok(())
}
#[test]
fn no_overlaps() {
    assert!(render::patch("abc", vec![(0..2, String::new()), (1..2, "x".into())]).is_err())
}
#[test]
fn electronic_pages() -> Result<()> {
    let mut d = fixture("<w:p/>")?;
    d.bibs.push("12-15.e143".into());
    let mut r = record();
    r["pages"] = json!("12-15.e3");
    d.paras[0].cites.push(doc::Cite {
        shown: String::new(),
        range: 0..0,
        at: 0,
        display: "[1]".to_owned(),
        refs: vec![r.clone()],
    });
    assert_eq!(quality(&d, &[r])?.len(), 1);
    Ok(())
}
#[test]
fn nonjournal_enw() -> Result<()> {
    for kind in [
        "Preprint",
        "Book",
        "Book Section",
        "Thesis",
        "Report",
        "Dataset",
        "Software",
        "Web Page",
        "Conference Paper",
        "Electronic Article",
    ] {
        let mut v = record();
        v["reference_type"] = json!(kind);
        assert!(metadata::encode(&[v], "enw")?.starts_with(b"%0 "));
    }
    Ok(())
}

#[test]
fn wrong_library_with_identical_record_number_is_blocked() -> Result<()> {
    let mut d = fixture("<w:p/>")?;
    let mut r = record();
    d.paras[0].cites.push(doc::Cite {
        shown: String::new(),
        range: 0..0,
        at: 0,
        display: "[1]".to_owned(),
        refs: vec![r.clone()],
    });
    render::verify_library(&d, &[r.clone()])?;
    r["db"] = json!("different-library");
    assert!(render::verify_library(&d, &[r]).is_err());
    Ok(())
}
