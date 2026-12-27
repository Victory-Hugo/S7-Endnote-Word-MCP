//! Native refresh benchmark and token-bound group editing on disposable copies.
use super::*;
pub fn styles(root: &Path) -> Result<Vec<String>> {
    let info = native::info(root)?;
    let raw = s(&info["styles"]);
    ensure!(
        re!(r"^[A-Za-z]:\\").is_match(raw),
        "Open EndNote to enumerate styles"
    );
    let mut dirs = vec![PathBuf::from(format!(
        "/mnt/{}/{}",
        raw[..1].to_ascii_lowercase(),
        raw[3..].replace('\\', "/")
    ))];
    if let Some(user) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(user).join("Documents/EndNote/Styles"))
    }
    let mut all = vec![];
    for dir in dirs {
        if dir.is_dir() {
            for entry in fs::read_dir(dir)? {
                let p = entry?.path();
                if ext(&p) == "ens" && p.is_file() {
                    all.push(p.file_stem().unwrap().to_string_lossy().into_owned())
                }
            }
        }
    }
    all.sort();
    all.dedup();
    Ok(all)
}
pub fn profile(root: &Path, lib: &Path, d: &Doc, style: Option<&str>) -> Result<V> {
    let tmp = tmp(root, "en-work-")?;
    let copy = tmp.path().join("bridge-copy.docx");
    d.rewrite(&copy, &d.xml, style)?;
    ensure!(
        d.cites().next().is_some() && d.summary()["temporary_citations"] == 0,
        "Use a formatted manuscript"
    );
    let mut rows = mapping::rows(lib)?;
    let available = !rows.is_empty()
        && audit::audit(d, &rows, 1, 1, false)?["status"] == "matched"
        && d.cites()
            .flat_map(|(_, c)| &c.refs)
            .all(|r| r["db"] == rows[0]["db"]);
    if !available {
        let mut embedded = std::collections::BTreeMap::new();
        for r in d.cites().flat_map(|(_, f)| &f.refs) {
            embedded.insert(id(r), r.clone());
        }
        rows = embedded.into_values().collect();
        ensure!(
            audit::audit(d, &rows, 1, 1, false)?["status"] == "matched",
            "Cannot isolate embedded references"
        );
    }
    let _lock = native::desktop_lock()?;
    let mut v = native::word("Profile", tmp.path(), Some(&copy), available.then_some(lib))?;
    v["comparison"] = json!(if available {
        "configured_library"
    } else {
        "embedded_only"
    });
    let after = Doc::open(&copy)?;
    render::verify(d, &after, &rows)?;
    let mut issues = quality(&after, &rows)?;
    let changed = issues
        .iter()
        .filter(|i| i["field"] == "db")
        .filter_map(|i| i["id"].as_u64())
        .collect::<HashSet<_>>();
    v["relinked_records"] = json!(changed.len());
    issues.retain(|i| i["field"] != "db");
    if !changed.is_empty() {
        issues.push(json!({"reason":"library_relinked","references":changed.len(),"action":"Open the supplied library and work from a fresh copy."}))
    }
    v["issue_count"] = json!(issues.len());
    issues.truncate(10);
    v["issues"] = json!(issues);
    v["style"] = json!(after.style);
    v["groups"] = json!(after.cites().count());
    let mut ms = array(&v["runs"])
        .iter()
        .filter_map(|r| r["macro_ms"].as_u64())
        .collect::<Vec<_>>();
    ensure!(ms.len() == 3, "Incomplete benchmark");
    ms.sort_unstable();
    v["median_macro_ms"] = json!(ms[1]);
    let mut full = array(&v["runs"])
        .iter()
        .map(|r| {
            ["macro_ms", "settle_ms", "save_ms"]
                .iter()
                .filter_map(|k| r[*k].as_u64())
                .sum::<u64>()
        })
        .collect::<Vec<_>>();
    full.sort_unstable();
    v["median_including_settle_and_save_ms"] = json!(full[1]);
    Ok(v)
}
pub fn run(root: &Path, lib: &Path, d: &Doc, name: &str, a: &V) -> Result<V> {
    let rows = mapping::rows(lib)?;
    ensure!(
        audit::audit(d, &rows, 1, 1, false)?["status"] == "matched" && !d.tracking,
        "Requires fully matched native citations, tracking off"
    );
    let style = if name == "optimize_refresh" {
        Some("Numbered")
    } else {
        a["style"].as_str()
    };
    if let Some(style) = style {
        ensure!(
            styles(root)?.iter().any(|v| v == style),
            "Choose an installed style"
        )
    }
    let changes = if name.contains("edit") {
        edits(d, &rows, a)?
    } else {
        vec![]
    };
    let xml = render::patch(&d.xml, changes)?;
    let token = ticket(&json!([d.hash, style, rows, digest(&xml), lib]));
    let temp = tmp(root, "en-work-")?;
    let dir = temp.path();
    let copy = dir.join("bridge-copy.docx");
    d.rewrite(&copy, &xml, style)?;
    let prepared = Doc::open(&copy)?;
    ensure!(
        style.is_none_or(|v| v == prepared.style),
        "Style setting absent"
    );
    let mut out = json!({"status":"preview","token":token,"style":prepared.style,"before":d.summary(),"planned":prepared.summary()});
    if name == "preview_edits" {
        return Ok(out);
    }
    if name != "preview_style" && name != "optimize_refresh" {
        ensure!(a["token"] == token, "Preview again before applying changes")
    }
    let _lock = native::desktop_lock()?;
    if name == "apply_edits"
        && prepared.summary()["temporary_citations"] != 0
        && render::multiple(root)?
    {
        ensure!(
            render::bind(&prepared, &rows, &copy)?,
            "Open only the target library"
        )
    }
    let perf = native::word("Format", dir, Some(&copy), Some(lib))?;
    let after = Doc::open(&copy)?;
    render::verify(&prepared, &after, &rows)?;
    out["issues"] = json!(quality(&after, &rows)?);
    out["result"] = after.summary();
    out["automation"] = perf;
    if name == "preview_style" {
        out["sample"] = json!(take(&after.bibs[0], 550));
        return Ok(out);
    }
    ensure!(
        out["issues"] == json!([]),
        "Review required: {}",
        out["issues"]
    );
    let dest = mcp::confined(root, s(&a["output"]), "docx")?;
    drop(_lock);
    if name == "optimize_refresh" {
        let manual_path = dir.join("manual.docx");
        manual(&after, &manual_path)?;
        let after = Doc::open(&manual_path)?;
        fs::rename(manual_path, &copy)?;
        out["instant_formatting"] = json!(false);
        out["before_profile"] = profile(root, lib, d, None)?;
        out["after_profile"] = profile(root, lib, &after, None)?;
        ensure!(
            !render::multiple(root)?,
            "For the unformat test open only the target library"
        );
        out["check"] = accept::roundtrip(&copy, lib, &dir.join("verified"))?;
    }
    task::publish(&copy, &dest)?;
    out["status"] = json!("verified");
    out["output"] = json!(dest);
    Ok(out)
}
fn edits(d: &Doc, rows: &[V], a: &V) -> Result<Vec<(std::ops::Range<usize>, String)>> {
    let lookup = records::Lookup::new(rows);
    let original = d.cites().collect::<Vec<_>>();
    let mut plan = vec![];
    let mut changes = vec![];
    for (_, f) in &original {
        plan.push(f.refs.iter().map(id).collect::<Vec<_>>())
    }
    let mut split = HashMap::new();
    for op in array(&a["operations"]) {
        let indices = if op["op"] == "replace_all" {
            (0..plan.len()).collect::<Vec<_>>()
        } else {
            let n = op["group"].as_u64().context("Missing group")? as usize;
            ensure!((1..=plan.len()).contains(&n), "Invalid group");
            vec![n - 1]
        };
        let resolve = |v: &V| -> Result<u64> { Ok(id(lookup.resolve(s(v))?)) };
        for i in indices {
            match s(&op["op"]) {
                "append" => plan[i].push(resolve(&op["ref"])?),
                "remove" => {
                    let n = resolve(&op["ref"])?;
                    plan[i].retain(|x| *x != n)
                }
                "delete" => plan[i].clear(),
                "replace" | "replace_all" => {
                    let from = resolve(&op["from"])?;
                    let to = resolve(&op["ref"])?;
                    for n in &mut plan[i] {
                        if *n == from {
                            *n = to
                        }
                    }
                }
                "merge" => {
                    let next = original.get(i + 1).context("Missing adjacent group")?;
                    let (p, f) = original[i];
                    ensure!(
                        p.n == next.0.n
                            && p.text
                                .chars()
                                .take(next.1.at)
                                .skip(f.at + 1)
                                .all(char::is_whitespace),
                        "Only adjacent groups can merge"
                    );
                    let right = std::mem::take(&mut plan[i + 1]);
                    plan[i].extend(right)
                }
                "split" => {
                    split.insert(
                        i,
                        op["at"].as_u64().context("Specify split position")? as usize,
                    );
                }
                "deduplicate" => (),
                _ => bail!("Unsupported editing action"),
            }
            let mut seen = HashSet::new();
            plan[i].retain(|n| seen.insert(*n))
        }
    }
    for (i, (_, f)) in original.iter().enumerate() {
        let ids = &plan[i];
        if ids.iter().copied().eq(f.refs.iter().map(id)) && !split.contains_key(&i) {
            continue;
        }
        ensure!(
            f.refs.iter().all(|r| array(&r["options"]).is_empty())
                && !re!(r"<w:(?:bookmark|comment|drawing|object|footnote|endnote|sdt|ins\b|del\b)")
                    .is_match(&d.xml[f.range.clone()]),
            "Protected field or custom options"
        );
        let temporary = |ids: &[u64]| -> Result<String> {
            workflow::temporary(
                &ids.iter()
                    .map(|n| lookup.by_id(*n).cloned().context("Missing record"))
                    .collect::<Result<Vec<_>>>()?,
            )
        };
        let text = if let Some(&at) = split.get(&i) {
            ensure!(at > 0 && at < ids.len(), "Invalid split");
            format!("{}; {}", temporary(&ids[..at])?, temporary(&ids[at..])?)
        } else if ids.is_empty() {
            String::new()
        } else {
            temporary(ids)?
        };
        changes.push((
            f.range.clone(),
            format!("<w:r><w:t>{}</w:t></w:r>", doc::escape(&text)),
        ))
    }
    ensure!(
        !changes.is_empty() && plan.iter().any(|g| !g.is_empty()),
        "No change or no remaining citations"
    );
    Ok(changes)
}

pub fn manual(d: &Doc, path: &Path) -> Result<()> {
    use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
    let mut src = ZipArchive::new(std::io::Cursor::new(&d.raw))?;
    let mut dst = ZipWriter::new(File::create_new(path)?);
    let mut changed = false;
    for i in 0..src.len() {
        let item = src.by_index_raw(i)?;
        if item.name() != "word/settings.xml" {
            dst.raw_copy_file(item)?;
            continue;
        }
        drop(item);
        let mut data = String::new();
        src.by_index(i)?.read_to_string(&mut data)?;
        let settings = Document::parse(&data)?;
        let var = settings
            .descendants()
            .find(|n| {
                n.has_tag_name((doc::W, "docVar"))
                    && n.attribute((doc::W, "name")) == Some("EN.InstantFormat")
            })
            .context("Missing instant formatting setting")?;
        let raw = var
            .attribute((doc::W, "val"))
            .context("Invalid EN.InstantFormat")?;
        let value = Document::parse(raw)?;
        let enabled = child(value.root_element(), "Enabled").context("Missing Enabled")?;
        let mut updated = raw.to_owned();
        updated.replace_range(enabled.range(), "<Enabled>0</Enabled>");
        let range = var.range();
        data.replace_range(
            range,
            &format!(
                r#"<w:docVar w:name="EN.InstantFormat" w:val="{}"/>"#,
                doc::escape(&updated).replace('"', "&quot;")
            ),
        );
        Document::parse(&data)?;
        dst.start_file("word/settings.xml", SimpleFileOptions::default())?;
        dst.write_all(data.as_bytes())?;
        changed = true
    }
    dst.finish()?;
    ensure!(changed, "No EndNote settings");
    Ok(())
}

/// A full-library archive is only appropriate for an explicitly selected,
/// closed project library containing exactly the references in the document.
pub fn archive(root: &Path, lib: &Path, d: &Doc, a: &V) -> Result<V> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    ensure!(
        ext(lib) == "enl" && a["include_library"] == true,
        "Explicit library export required"
    );
    let out = mcp::confined(root, s(&a["output"]), "zip")?;
    let _guard = native::desktop_lock()?;
    let rows = mapping::rows(lib)?;
    let ids = d
        .cites()
        .flat_map(|(_, g)| g.refs.iter().map(id))
        .collect::<HashSet<_>>();
    ensure!(
        rows.len() == ids.len()
            && !rows.is_empty()
            && audit::audit(d, &rows, 1, 1, false)?["status"] == "matched"
            && quality(d, &rows)?.is_empty(),
        "Use a fully matched manuscript-only library"
    );
    ensure!(
        d.cites()
            .flat_map(|(_, g)| &g.refs)
            .all(|r| r["db"].is_string() && r["db"] == rows[0]["db"]),
        "Database id mismatch"
    );
    let data = lib.with_extension("Data");
    let sdb = data.join("sdb");
    ensure!(
        !data.is_symlink()
            && !sdb.is_symlink()
            && fs::read_dir(&data)?.count() == 1
            && fs::read_dir(&sdb)?.count() == 2,
        "Only a closed project library with two database files and no attachments is supported"
    );
    let parts = [lib.to_owned(), sdb.join("pdb.eni"), sdb.join("sdb.eni")];
    let read = || -> Result<Vec<Vec<u8>>> {
        parts
            .iter()
            .map(|p| {
                ensure!(
                    p.is_file() && !p.is_symlink(),
                    "Unexpected library component"
                );
                fs::read(p).context("Close the selected project library before export")
            })
            .collect()
    };
    let bytes = read()?;
    let temp = tempfile::tempdir()?;
    let copy = temp.path().join("Collaboration.docx");
    manual(d, &copy)?;
    let ready = Doc::open(&copy)?;
    ensure!(ready.xml == d.xml, "Unexpected content changes");
    let mut dst = tempfile::NamedTempFile::new_in(parent(&out))?;
    let mut zip = ZipWriter::new(&mut dst);
    let mut part = |name: &str, b: &[u8]| -> Result<()> {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(b)?;
        Ok(())
    };
    part("Collaboration.docx", &ready.raw)?;
    for (path, b) in parts.iter().zip(&bytes) {
        part(
            path.strip_prefix(parent(lib))?
                .to_str()
                .context("Invalid filename")?,
            b,
        )?
    }
    part("README.txt",format!("\u{feff}EndNote • {} references • {} citation groups\r\n\r\nExtract everything into a NEW local folder. Keep the .enl file and .Data folder together. Open {} first, then Collaboration.docx in desktop Word. Instant Formatting is off for batch edits. Temporary braces are normal. Click Update Citations and Bibliography once after each batch. Save a separate copy before changing styles.\r\n\r\n请完整解压到新的本地目录，保留同名 .enl 和 .Data。先打开配套库，再打开协作稿。稿件已关闭即时格式化，连续插入时可能出现花括号。编辑一批后点击 Update Citations and Bibliography 统一刷新。切换样式前请另存副本，复核电子页码。\r\n",rows.len(),d.cites().count(),lib.file_name().unwrap().to_string_lossy()).as_bytes())?;
    zip.finish()?;
    ensure!(
        read()? == bytes && mapping::rows(lib)? == rows && fs::read_dir(&sdb)?.count() == 2,
        "Library changed during export"
    );
    dst.as_file().sync_all()?;
    dst.persist_noclobber(&out)?;
    Ok(
        json!({"status":"exported","output":out,"instant_formatting":false,"records":rows.len(),"document":ready.summary()}),
    )
}
