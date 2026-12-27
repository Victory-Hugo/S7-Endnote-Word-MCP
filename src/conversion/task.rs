use super::*;
use crate::import::Imports;
fn state(root: &Path) -> Result<PathBuf> {
    let p = native::state()?
        .join("conversion")
        .join(ticket(&json!(root)));
    fs::create_dir_all(&p)?;
    Ok(p)
}
fn store(path: &Path, v: &V) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(parent(path))?;
    serde_json::to_writer(&mut f, v)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}
fn step(path: &Path, t: &mut V, phase: &str) -> Result<()> {
    ensure!(
        !path.with_extension("cancel").exists(),
        "Cancelled at safe checkpoint"
    );
    t["status"] = json!(phase);
    store(path, t)
}
fn brief(t: &V) -> V {
    json!({"task":t["task"],"status":t["status"],"document":t["args"]["document"],"output":t["output"],"library":t["library"],"error":t["error"],"result":t["summary"],"import_token":t["token"]})
}
pub fn run(root: &Path, lib: &Path, name: &str, a: &V) -> Result<V> {
    let base = state(root)?;
    if name == "list_tasks" {
        let mut list = vec![];
        for e in fs::read_dir(base)? {
            let p = e?.path();
            if ext(&p) == "json" {
                list.push(brief(&json_read(&p)?))
            }
        }
        return paged(list, a);
    }
    let new = name == "convert_manuscript";
    let uid = if new { random()? } else { s(&a["task"]).into() };
    ensure!(re!(r"^[a-f0-9]{32}$").is_match(&uid), "Invalid task");
    let path = base.join(format!("{uid}.json"));
    let mut t = if new {
        json!({"args":a,"task":uid,"source":lib,"status":"starting"})
    } else {
        json_read(&path)?
    };
    if new && a["background"] == true {
        t["status"] = json!("queued");
        t["hash"] = json!(digest(fs::read(mcp::confined(
            root,
            s(&a["document"]),
            "docx"
        )?)?));
        store(&path, &t)?;
        let (r, l, u) = (root.to_owned(), lib.to_owned(), uid.clone());
        std::thread::Builder::new()
            .name("manuscript".into())
            .spawn(move || {
                let _ = run(&r, &l, "queued", &json!({"task":u}));
            })?;
        return Ok(brief(&t));
    }
    match name {
        "get_task_status" => return Ok(brief(&t)),
        "get_report" => return paged(array(&t["report"]["issues"]).to_vec(), a),
        "cancel_task" => {
            ensure!(t["status"] != "completed", "Already completed");
            fs::write(path.with_extension("cancel"), [])?;
            return Ok(json!({"task":uid,"cancel_requested":true}));
        }
        _ => (),
    }
    let _guard = native::lock(&path.with_extension("lock"))?;
    if !new {
        t = json_read(&path)?;
        ensure!(t["source"] == json!(lib), "Use original source library");
        if t["status"] == "completed" {
            return Ok(brief(&t));
        }
        if name != "queued" && path.with_extension("cancel").exists() {
            fs::remove_file(path.with_extension("cancel"))?
        }
        if name == "resolve_conflicts" {
            ensure!(t["status"] == "review", "Requires a review task");
            t["args"]["resolutions"]
                .as_array_mut()
                .map(|xs| xs.extend(array(&a["resolutions"]).iter().cloned()))
                .unwrap_or_else(|| t["args"]["resolutions"] = a["resolutions"].clone());
        }
    }
    if name == "queued" && t["status"] != "queued" {
        return Ok(brief(&t));
    }
    t["error"] = V::Null;
    if let Err(e) = execute(root, lib, &path, &mut t) {
        t["error"] = json!(format!("{e:#}"));
        t["status"] = json!(if path.with_extension("cancel").exists() {
            "cancelled"
        } else {
            "blocked"
        });
        store(&path, &t)?
    }
    Ok(brief(&t))
}
fn execute(root: &Path, lib: &Path, path: &Path, t: &mut V) -> Result<()> {
    let a = t["args"].clone();
    let source = mcp::confined(root, s(&a["document"]), "docx")?;
    let d = Doc::open(&source)?;
    ensure!(
        t["hash"].is_null() || t["hash"] == d.hash,
        "Source changed. Start a new conversion"
    );
    ensure!(
        d.curly && !d.tracking,
        "Requires standard delimiters and tracking off"
    );
    t["hash"] = json!(d.hash);
    step(path, t, "matching")?;
    let mut x = scan(&d)?;
    if let Some(style) = a["style"].as_str() {
        ensure!(
            edit::styles(root)?.iter().any(|v| v == style),
            "Unavailable style"
        )
    }
    let local = mapping::rows(lib)?;
    let snapshot = ticket(&json!(local));
    ensure!(
        t["input_library_hash"].is_null()
            || t["input_library_hash"] == snapshot
            || a["target_library"] == "@configured",
        "Source library changed. Start a new conversion"
    );
    t["input_library_hash"] = json!(snapshot);
    mapping::match_items(&mut x, &local, &a)?;
    ensure!(
        !x.groups.is_empty() || !x.issues.is_empty(),
        "No recognizable citation groups"
    );
    let pubs = x
        .items
        .values()
        .filter_map(|v| v["record"].as_object().map(|_| v["record"].clone()))
        .collect::<Vec<_>>();
    let stem = source.file_stem().unwrap().to_string_lossy();
    let label = format!("{}_{}", take(&stem, 48), &s(&t["task"])[..8]);
    let folder = parent(&source).join(format!("{label}_EndNote"));
    if t["folder"].is_null() {
        fs::create_dir(&folder)?;
        t["folder"] = json!(folder);
        store(path, t)?
    }
    ensure!(
        t["folder"] == json!(folder)
            && !folder.is_symlink()
            && folder.canonicalize()?.starts_with(root),
        "Invalid output directory"
    );
    let explicit = a["target_library"].is_string();
    let target = if explicit {
        ensure!(
            a["allow_existing"] == true,
            "Writing an existing library requires explicit authorization"
        );
        library_path(root, lib, &a["target_library"])?
    } else {
        folder.join(format!("{label}.enl"))
    };
    ensure!(
        t["library"].is_null() || t["library"] == json!(target),
        "Target library changed"
    );
    let create = !target.exists() && !explicit && t["created"] != true;
    t["library"] = json!(target);
    if !pubs.is_empty() {
        ensure!(
            !target.is_symlink() && !target.with_extension("Data").is_symlink(),
            "Invalid library"
        );
        ensure!(
            explicit || create || t["created"] == true,
            "Unverified existing target"
        );
        if t["target_db"].is_string() {
            ensure!(
                mapping::rows(&target)?
                    .first()
                    .is_some_and(|r| r["db"] == t["target_db"]),
                "Target library replaced"
            )
        }
        step(path, t, "opening_library")?;
        native::library(root, &target, create)?;
        t["created"] = json!(true);
        step(path, t, "importing")?;
        let engine = Imports::new(root, &target)?;
        if t["token"].is_string() {
            check_import(&engine, root, &target, t, &pubs, explicit)?;
            t["token"] = V::Null
        }
        let preview = engine.preview(&json!(pubs), &V::Null, None, "enw")?;
        ensure!(
            preview["status"] == "preview",
            "Target library conflicts. Check metadata"
        );
        if preview["missing"] != 0 {
            t["token"] = preview["token"].clone();
            store(path, t)?;
            check_import(&engine, root, &target, t, &pubs, explicit)?;
            t["token"] = V::Null;
            store(path, t)?
        }
    }
    let rows = if pubs.is_empty() {
        vec![]
    } else {
        mapping::rows(&target)?
    };
    if let Some(first) = rows.first() {
        ensure!(
            t["target_db"].is_null() || t["target_db"] == first["db"],
            "Target library identity changed"
        );
        t["target_db"] = first["db"].clone();
    }
    step(path, t, "formatting")?;
    let temp = tmp(&folder, "en-work-")?;
    let dir = temp.path();
    let copy = render::convert(&d, &mut x, &rows, dir, a["style"].as_str())?;
    let ready = Doc::open(&copy)?;
    let mut performance = V::Null;
    if ready.summary()["temporary_citations"] != 0 && copy.ends_with("bridge-copy.docx") {
        let multi = render::multiple(root)?;
        if multi {
            ensure!(
                render::bind(&ready, &rows, &copy)?,
                "Multiple libraries. Open only the target before formatting"
            )
        }
        let _lock = native::desktop_lock()?;
        performance = native::word("Render", dir, Some(&copy), Some(&target))?;
        let after = Doc::open(&copy)?;
        render::verify(&ready, &after, &rows)?;
        render::verify_library(&after, &rows)?;
        x.issues.extend(quality(&after, &rows)?);
        if multi {
            performance["roundtrip_skipped"] = json!(
                "Multiple libraries open. Check cancellation of formatting with only the matching library open."
            );
        }
    }
    step(path, t, "verifying")?;
    let result = Doc::open(&copy)?;
    if x.issues.is_empty() && a["roundtrip"] != false && performance["roundtrip_skipped"].is_null()
    {
        let verified = dir.join("roundtrip");
        accept::roundtrip(&copy, &target, &verified)?;
        performance["roundtrip"] = json!(true);
    }
    ensure!(
        digest(fs::read(&source)?) == d.hash,
        "Source changed before publication"
    );
    let review = !x.issues.is_empty();
    let pass = t["revision"].as_u64().unwrap_or_default() + 1;
    let destination = if pass == 1 {
        folder.clone()
    } else {
        let p = folder.join(format!("revision-{pass}"));
        fs::create_dir(&p)?;
        p
    };
    t["revision"] = json!(pass);
    step(path, t, "publishing")?;
    let docname = format!("{stem}_{}.docx", if review { "Review" } else { "EndNote" });
    let out = destination.join(&docname);
    let status = if review { "review" } else { "completed" };
    let summary = json!({"roundtrip_skipped":performance["roundtrip_skipped"],"references":x.items.len(),"matched":pubs.len(),"groups":result.cites().count(),"occurrences":result.summary()["embedded_records"],"issues":x.issues.len(),"style":result.style,"roundtrip":performance["roundtrip"]});
    let report = json!({"structure":render::structure(&result)?,"status":status,"summary":summary,"task":t["task"],"performance":performance,"issues":x.issues,"source":d.summary(),"output":result.summary(),"mapping":x.items,"groups":x.groups});
    report::write(&destination, &report)?;
    if dir.join("formatted.pdf").exists() {
        publish(&dir.join("formatted.pdf"), &destination.join("Preview.pdf"))?
    }
    publish(&copy, &out)?;
    t["output"] = json!(out);
    t["summary"] = summary;
    t["report"] = json!({"issues":x.issues});
    t["status"] = json!(status);
    store(path, t)
}
pub fn publish(from: &Path, to: &Path) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(parent(to))?;
    std::io::copy(&mut File::open(from)?, &mut temp)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(to)?;
    Ok(())
}

fn check_import(
    engine: &Imports,
    root: &Path,
    target: &Path,
    t: &V,
    pubs: &[V],
    explicit: bool,
) -> Result<()> {
    let token = s(&t["token"]);
    let report = engine.action("import", token)?;
    if report["verified"] == true {
        return Ok(());
    }
    ensure!(
        !explicit && report["status"] == "unverified",
        "Unverified import, use verify_import"
    );
    let records = mapping::rows(target)?;
    ensure!(
        records.len() == pubs.len() && array(&report["records"]).len() == pubs.len(),
        "Incomplete import, use verify_import"
    );
    let mut changes = vec![];
    let names = |v: &V| {
        array(&v["authors"])
            .iter()
            .map(s)
            .collect::<Vec<_>>()
            .join("\r")
    };
    for (v, wanted) in array(&report["records"]).iter().zip(pubs) {
        if v["state"] == "imported" {
            continue;
        }
        ensure!(
            v["fields"] == json!(["author_list"])
                && v["doi"] == wanted["doi"]
                && v["title"] == wanted["title"]
                && v["doi"] != "",
            "Conflicting import metadata"
        );
        let row = records
            .iter()
            .find(|r| {
                r["id"] == v["candidate_ids"][0] && r["doi"] == v["doi"] && r["title"] == v["title"]
            })
            .context("Changed library")?;
        changes.push(
            json!({"before":names(row),"after":names(wanted),"title":v["title"],"doi":v["doi"]}),
        )
    }
    ensure!(!changes.is_empty(), "Check pending delivery integrity");
    let _guard = native::desktop_lock()?;
    let response = native::worker(
        root,
        json!({"action":"RepairAuthors","library":native::win(target)?,"changes":changes,"count":records.len()}),
        300,
    )?;
    ensure!(
        response["ok"] == true,
        "Author repair failed: {}",
        response["error"]
    );
    drop(_guard);
    ensure!(
        engine.action("verify", token)?["verified"] == true,
        "Verify authors before retrying"
    );
    Ok(())
}
