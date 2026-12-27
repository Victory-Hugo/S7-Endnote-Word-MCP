use super::*;
use doc::Doc;
pub fn audit(d: &Doc, rows: &[V], start: usize, limit: usize, include: bool) -> Result<V> {
    page(start, limit)?;
    let lookup = records::Lookup::new(rows);
    let mut titles = HashMap::new();
    for r in rows {
        if !s(&r["title"]).is_empty() && !s(&r["year"]).is_empty() {
            titles
                .entry((fold(s(&r["title"])), s(&r["year"])))
                .or_insert_with(Vec::new)
                .push(r)
        }
    }
    let mut counts = HashMap::new();
    let mut items = vec![];
    let mut total = 0;
    let mut emit = |status: &'static str, mut v: V| {
        *counts.entry(status).or_insert(0usize) += 1;
        if status == "matched" && !include {
            return;
        }
        total += 1;
        if (start..start + limit).contains(&total) {
            v["status"] = json!(status);
            items.push(v)
        }
    };
    let damaged = repair::find(d)?
        .into_iter()
        .map(|x| (x.field, x))
        .collect::<HashMap<_, _>>();
    for (i, (p, f)) in d.cites().enumerate() {
        let place =
            json!({"group":i+1,"paragraph":p.n,"offset":f.at,"display":take(&f.display,150)});
        if f.refs.is_empty() {
            emit("unreadable_group", place.clone())
        }
        if let Some(x) = damaged.get(&f.range.start) {
            // The number is still visible, but outside its empty native field.
            let mut v = place.clone();
            v["display"] = json!(take(&x.shown, 150));
            let reason = x.reason().or(d.tracking.then_some("track_changes"));
            v["repairable"] = json!(reason.is_none());
            v["reason"] = json!(reason);
            emit("detached_display", v)
        } else if matches!(f.display.as_str(), "" | "{Citation}") {
            emit("empty_display", place.clone())
        }
        for r in &f.refs {
            let mut candidates = vec![];
            let doi = s(&r["doi"]);
            let title = fold(s(&r["title"]));
            let y = s(&r["year"]);
            let status = if r["number_conflict"] == true {
                "internal_record_number_conflict"
            } else if doi.is_empty() && (title.is_empty() || y.is_empty()) {
                "insufficient_metadata"
            } else {
                candidates = if doi.is_empty() {
                    titles.get(&(title, y)).cloned().unwrap_or_default()
                } else {
                    lookup.by_doi(doi).to_owned()
                };
                match candidates.as_slice() {
                    [] => {
                        if let Some(other) = lookup.by_id(id(r)) {
                            candidates.push(other);
                            "record_number_conflict"
                        } else {
                            "not_in_library"
                        }
                    }
                    [a] if ["title", "year", "author"]
                        .iter()
                        .any(|k| !s(&r[*k]).is_empty() && fold(s(&a[*k])) != fold(s(&r[*k]))) =>
                    {
                        "metadata_conflict"
                    }
                    [a] if id(a) != id(r) => "different_record_number",
                    [_] => "matched",
                    _ => "ambiguous",
                }
            };
            let mut v = place.clone();
            v["embedded"] = r.clone();
            v["candidate_count"] = json!(candidates.len());
            v["library_ids"] = json!(
                candidates
                    .iter()
                    .take(10)
                    .map(|x| id(x))
                    .collect::<Vec<_>>()
            );
            emit(status, v)
        }
    }
    for p in &d.paras {
        for m in doc::temps(&p.text) {
            emit(
                "temporary_citation",
                json!({"paragraph":p.n,"offset":p.text[..m.start()].chars().count(),"text":take(m.as_str(),200)}),
            )
        }
    }
    for (m, _) in workflow::scan(d) {
        emit(
            "unresolved_marker",
            json!({"paragraph":m["paragraph"],"offset":m["offset"],"text":take(s(&m["anchor"]),200)}),
        )
    }
    let has = d.cites().next().is_some();
    match d.bibs.as_slice() {
        [] if has => emit("missing_bibliography", json!({})),
        [b] if matches!(b.as_str(), "" | "{Bibliography}") => emit("empty_bibliography", json!({})),
        [_] if !has => emit("orphan_bibliography", json!({})),
        [_, _, ..] => emit("multiple_bibliographies", json!({})),
        _ => (),
    }
    let issues = counts.values().sum::<usize>() - counts.get("matched").copied().unwrap_or(0);
    Ok(
        json!({"status":if issues>0{"review"}else if has{"matched"}else{"no_citations"},"source":d.summary(),"library_records":rows.len(),"counts":counts,
    "issue_count":issues,"total_items":total,"items":items,"next_start":(total>=start+limit).then_some(start+limit)}),
    )
}
