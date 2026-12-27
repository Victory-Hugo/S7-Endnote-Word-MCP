use super::*;
pub fn match_items(x: &mut Scan, rows: &[V], a: &V) -> Result<()> {
    let lookup = records::Lookup::new(rows);
    for g in x.groups.iter_mut().filter(|g| g.kind == "temporary") {
        let mut matched = vec![];
        for c in re!(r"([^;{}]+),\s*(\d{4})\s+#(\d+)").captures_iter(&g.text) {
            if let Some(r) = lookup.by_id(c[3].parse()?)
                && fold(&c[1]) == fold(s(&r["author"]))
                && r["year"] == c[2]
            {
                let n = x
                    .items
                    .iter()
                    .find(|(_, v)| v["doi"] != "" && v["doi"] == r["doi"])
                    .map(|(n, _)| *n)
                    .unwrap_or_else(|| x.items.keys().next_back().copied().unwrap_or_default() + 1);
                x.items.entry(n).or_insert_with(||json!({"raw":r["title"],"title":r["title"],"number":n,"paragraphs":[],"doi":r["doi"],"year":r["year"]}));
                matched.push(n)
            }
        }
        if matched.len() == g.text.matches('#').count()
            && matched.len() == g.text.matches(';').count() + 1
        {
            g.numbers = matched;
            g.issue = None
        }
    }
    let mut query = vec![];
    for (n, v) in &mut x.items {
        if let Some(custom) = array(&a["resolutions"])
            .iter()
            .rev()
            .find(|r| r["number"] == *n)
        {
            v["record"] = metadata::validate(&custom["publication"])?;
            v["source"] = json!("confirmed");
            continue;
        }
        let doi = v["doi"].clone();
        let d = s(&doi);
        let hits = if d.is_empty() {
            rows.iter()
                .filter(|r| {
                    key(s(&r["title"])).len() > 8
                        && key(s(&v["raw"])).contains(&key(s(&r["title"])))
                        && v["year"] == r["year"]
                })
                .collect()
        } else {
            lookup.by_doi(d).to_vec()
        };
        if v["conflict"] == true || hits.len() > 1 {
            v["reason"] = json!("ambiguous");
            v["candidates"] = json!(hits.iter().map(|r| id(r)).collect::<Vec<_>>());
            continue;
        }
        if let Some(row) = hits.first() {
            v["candidate"] = json!(row["title"]);
            if let Ok(r) = metadata::validate(row) {
                v["record"] = r;
                v["source"] = json!("local");
                continue;
            }
        }
        if let Ok(r) = metadata::validate(&v["embedded"])
            && (!d.is_empty() && r["doi"] == d || d.is_empty())
        {
            v["record"] = r;
            v["source"] = json!("embedded");
            continue;
        }
        if !d.is_empty() && a["offline"] != true {
            query.push(d.to_owned())
        }
    }
    query.sort();
    query.dedup();
    let remote = sources::batch(&query);
    let used = x
        .groups
        .iter()
        .flat_map(|g| g.numbers.clone())
        .collect::<HashSet<_>>();
    for (n, v) in &mut x.items {
        if let Some(row) = remote.get(s(&v["doi"]))
            && v["record"].is_null()
            && v["reason"].is_null()
        {
            if row["error"].is_string() || row["needs_review"] == true {
                v["reason"] = json!("verify_external_candidate");
                v["candidate"] = row.clone()
            } else {
                v["source"] = row["source"].clone();
                v["record"] = row.clone()
            }
        }
        let row = v["record"].clone();
        let raw = key(s(&v["raw"]));
        let title = key(s(&row["title"]));
        if !used.contains(n) {
            v["reason"] = json!("uncited")
        } else if row.is_null() {
            if v["reason"].is_null() {
                v["reason"] = json!("no_verified_metadata")
            }
        } else if v["source"] != "confirmed" && (!raw.contains(&title) || title.is_empty()) {
            v["reason"] = json!("title_conflict");
            v["candidate"] = row["title"].clone()
        }
        if v["reason"].is_string() {
            x.issues.push(json!({"number":n,"paragraphs":v["paragraphs"],"reason":v["reason"],"raw":v["raw"],"candidate":v["candidate"],"candidates":v["candidates"]}));
            v["record"] = V::Null
        }
    }
    for g in &x.groups {
        if g.issue.is_some()
            || g.numbers
                .iter()
                .any(|n| x.items.get(n).is_none_or(|v| v["record"].is_null()))
        {
            x.issues.push(json!({"paragraph":g.paragraph,"offset":g.start,"text":g.text,"reason":g.issue.as_deref().unwrap_or("unresolved_group"),"numbers":g.numbers}))
        }
    }
    Ok(())
}
pub fn rows(lib: &Path) -> Result<Vec<V>> {
    records::read(lib, ext(lib) == "enl", None)
}
