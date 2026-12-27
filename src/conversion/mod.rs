use super::*;
use doc::Doc;
mod mapping;
pub(crate) mod render;
mod scan;
use scan::*;
fn array(a: &V) -> &[V] {
    a.as_array().map_or(&[], Vec::as_slice)
}
fn paged(items: Vec<V>, a: &V) -> Result<V> {
    let start = a["start"].as_u64().unwrap_or(1) as usize;
    let limit = a["limit"].as_u64().unwrap_or(20) as usize;
    page(start, limit)?;
    Ok(
        json!({"total":items.len(),"items":items.iter().skip(start-1).take(limit).collect::<Vec<_>>(),"next_start":(items.len()>=start+limit).then_some(start+limit)}),
    )
}
fn summary(d: &Doc, x: &Scan) -> V {
    let mut by = std::collections::BTreeMap::new();
    for g in &x.groups {
        *by.entry(&g.kind).or_insert(0) += 1
    }
    json!({"source":d.summary(),"references":x.items.len(),"citation_groups":x.groups.len(),"citation_occurrences":x.groups.iter().map(|g|g.numbers.len()).sum::<usize>(),"by_type":by,"duplicates":x.duplicates,"issues":x.issues,"unresolved_groups":x.groups.iter().filter(|g|g.issue.is_some()).count()})
}
pub fn call(root: &Path, lib: &Path, name: &str, a: &V) -> Result<V> {
    if matches!(
        name,
        "convert_manuscript"
            | "list_tasks"
            | "resume_task"
            | "cancel_task"
            | "get_task_status"
            | "resolve_conflicts"
            | "get_report"
    ) {
        return task::run(root, lib, name, a);
    }
    match name {
        "list_libraries"
        | "open_library"
        | "create_library"
        | "inspect_library"
        | "deduplicate_library" => return library(root, lib, name, a),
        "lookup_metadata" => {
            let ids = array(&a["identifiers"])
                .iter()
                .map(|v| s(v).to_owned())
                .collect::<Vec<_>>();
            ensure!((1..=100).contains(&ids.len()), "Use 1-100 identifiers");
            return Ok(json!(sources::batch(&ids)));
        }
        "list_styles" => {
            let q = fold(s(&a["query"]));
            return paged(
                edit::styles(root)?
                    .into_iter()
                    .filter(|v| fold(v).contains(&q))
                    .map(V::String)
                    .collect(),
                a,
            );
        }
        "batch_convert" => {
            let mut results = vec![];
            for v in array(&a["documents"]) {
                let mut args = a.clone();
                args["document"] = v.clone();
                args.as_object_mut().unwrap().remove("documents");
                results.push(task::run(root, lib, "convert_manuscript", &args)?)
            }
            return Ok(json!({"tasks":results}));
        }
        "migrate_references" => return task::run(root, lib, "convert_manuscript", a),
        _ => (),
    }
    let d = Doc::open(&mcp::confined(root, s(&a["document"]), "docx")?)?;
    match name {
        "export_collaboration" => return edit::archive(root, lib, &d, a),
        "profile_refresh" => return edit::profile(root, lib, &d, None),
        "optimize_refresh" | "preview_style" | "change_style" | "preview_edits" | "apply_edits" => {
            return edit::run(root, lib, &d, name, a);
        }
        "audit_evidence" => return evidence(&d, lib, a),
        "extract_traveling_library" => {
            let mut seen = HashSet::new();
            return paged(
                d.cites()
                    .flat_map(|(_, f)| &f.refs)
                    .filter(|r| seen.insert(workflow::identity(r)))
                    .cloned()
                    .collect(),
                a,
            );
        }
        "inspect_style" => {
            return Ok(json!({"style":d.style,"sample":d.bibs.first().map(|x|take(x,500))}));
        }
        _ => (),
    }
    let x = scan(&d)?;
    match name {
        "preview_conversion" => {
            let mut x = x;
            mapping::match_items(&mut x, &mapping::rows(lib)?, a)?;
            let mut v = summary(&d, &x);
            v["issues"] = paged(x.issues, a)?;
            v["matched"] = json!(x.items.values().filter(|v| v["record"].is_object()).count());
            Ok(v)
        }
        "validate_manuscript" | "validate_style" => {
            let rows = mapping::rows(lib)?;
            let mut issues = quality(&d, &rows)?;
            let audit = audit::audit(&d, &rows, 1, 10, false)?;
            for g in &x.groups {
                if g.kind != "native" || g.issue.is_some() {
                    issues.push(json!(g))
                }
            }
            if x.duplicates > 0 {
                issues.push(json!({"reason":"duplicate_members","count":x.duplicates}))
            }
            Ok(
                json!({"status":if issues.is_empty()&&audit["status"]=="matched"{"matched"}else{"review"},"issues":paged(issues,a)?,"audit":audit,"summary":summary(&d,&x)}),
            )
        }
        "analyze_manuscript" => Ok(summary(&d, &x)),
        "map_citations" => paged(
            x.groups
                .iter()
                .filter(|g| a["issues_only"] != true || g.issue.is_some())
                .map(|g| json!(g))
                .collect(),
            a,
        ),
        "extract_references" => paged(x.items.into_values().collect(), a),
        _ => bail!("Unsupported tool"),
    }
}
mod edit;
mod report;
mod task;
pub(crate) use task::publish;
fn library_path(root: &Path, lib: &Path, value: &V) -> Result<PathBuf> {
    if value == "@configured" || value.is_null() {
        return Ok(lib.to_owned());
    }
    let p = mcp::confined(root, s(value), "enl")?;
    ensure!(!p.with_extension("Data").is_symlink(), "Linked .Data");
    Ok(p)
}
fn quality(d: &Doc, rows: &[V]) -> Result<Vec<V>> {
    let mut issues = d.stories.clone();
    let lookup = records::Lookup::new(rows);
    let mut seen = HashSet::new();
    for (_, field) in d.cites() {
        for r in &field.refs {
            let Some(local) = lookup.by_id(id(r)) else {
                continue;
            };
            if !seen.insert((id(r), ticket(r))) {
                continue;
            }
            for k in ["db", "volume", "issue", "pages", "journal"] {
                if !s(&local[k]).is_empty()
                    && !s(&r[k]).is_empty()
                    && fold(s(&local[k])) != fold(s(&r[k]))
                {
                    issues.push(json!({"id":id(r),"reason":"field_conflict","field":k,"candidate":local[k],"raw":r[k]}));
                }
            }
            if !array(&local["authors"]).is_empty()
                && !array(&r["authors"]).is_empty()
                && local["authors"] != r["authors"]
            {
                issues.push(json!({"id":id(r),"reason":"author_list"}))
            }
        }
    }
    let text = d.bibs.join(" ").replace(['–', '—'], "-");
    let ids = d
        .cites()
        .flat_map(|(_, c)| c.refs.iter().map(id))
        .collect::<HashSet<_>>();
    for r in rows.iter().filter(|r| ids.contains(&id(r))) {
        let p = s(&r["pages"]);
        if p.contains(".e")
            && !text
                .match_indices(p)
                .any(|(i, _)| !text[i + p.len()..].starts_with(|ch: char| ch.is_ascii_digit()))
        {
            issues.push(json!({"reason":"electronic_pages","id":id(r),"expected":p,"doi":r["doi"]}))
        }
    }
    Ok(issues)
}

fn library(root: &Path, lib: &Path, name: &str, a: &V) -> Result<V> {
    if name == "list_libraries" {
        let mut files = vec![json!({"library":"@configured","path":lib})];
        let folder = mcp::confined(root, a["folder"].as_str().unwrap_or("."), "")?;
        for e in fs::read_dir(folder)? {
            let e = e?;
            let p = e.path();
            if e.file_type()?.is_file() && ext(&p) == "enl" {
                files.push(json!({"library":p.strip_prefix(root)?}))
            }
        }
        return paged(files, a);
    }
    let path = library_path(root, lib, &a["library"])?;
    if matches!(name, "create_library" | "open_library") {
        return native::library(root, &path, name == "create_library");
    }
    let rows = mapping::rows(&path)?;
    let mut groups = std::collections::BTreeMap::new();
    for r in &rows {
        groups
            .entry(workflow::identity(r))
            .or_insert_with(Vec::new)
            .push(id(r))
    }
    let dup = groups
        .iter()
        .filter(|(_, v)| v.len() > 1)
        .map(|(k, v)| json!({"identity":k,"candidate_ids":v}))
        .collect::<Vec<_>>();
    Ok(
        json!({"library":path,"records":rows.len(),"db":rows.first().map(|r|&r["db"]),"duplicates":paged(dup,a)?,"fingerprint":ticket(&json!(rows))}),
    )
}
fn evidence(d: &Doc, lib: &Path, a: &V) -> Result<V> {
    let mut result = vec![];
    let mut cached = HashMap::new();
    let lookup = records::load(lib)?;
    let index = records::Lookup::new(&lookup);
    for (i, (p, g)) in d.cites().enumerate() {
        for r in &g.refs {
            let Some(row) = index
                .by_id(id(r))
                .filter(|row| workflow::identity(row) == workflow::identity(r))
            else {
                continue;
            };
            if let std::collections::hash_map::Entry::Vacant(e) = cached.entry(id(row)) {
                e.insert(
                    records::read(lib, false, Some(id(row)))?
                        .pop()
                        .context("Record missing")?,
                );
            }
            let detail = &cached[&id(row)];
            let claim = p
                .text
                .chars()
                .take(g.at)
                .skip(g.at.saturating_sub(220))
                .collect::<String>();
            let words = fold(&claim)
                .split(|c: char| !c.is_alphabetic())
                .filter(|w| w.len() > 5)
                .map(str::to_owned)
                .collect::<HashSet<_>>();
            let passage = s(&detail["abstract"])
                .split(['.', '。'])
                .max_by_key(|x| {
                    fold(x)
                        .split_whitespace()
                        .filter(|w| words.contains(*w))
                        .count()
                })
                .unwrap_or("");
            result.push(json!({"group":i+1,"paragraph":p.n,"record":id(row),"context":claim,"title":row["title"],"abstract_candidate":take(passage,400),"status":if passage.is_empty(){"insufficient_evidence"}else{"manual_review"} }))
        }
    }
    paged(result, a)
}

#[cfg(test)]
mod tests;
