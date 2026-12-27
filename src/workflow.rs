use super::*;
use doc::{Doc, Edit, temps};
use records::Lookup;
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub anchor: String,
    pub refs: Vec<String>,
    #[serde(default = "after")]
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paragraph: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occurrence: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space: Option<bool>,
}
fn after() -> String {
    "after".into()
}
fn explicit(t: &str) -> Option<regex::Match<'_>> {
    re!(r"(?i)^(?:\[\[cite:[^\[\]{}\r\n]+\]\]|\{\{cite:[^\[\]{}\r\n]+\}\})").find(t)
}
pub fn scan(doc: &Doc) -> Vec<(V, Option<String>)> {
    let mut markers = vec![];
    for p in &doc.paras {
        let mut hits = HashMap::new();
        for m in re!(r"(?i)\[\[cite:|\{\{cite:").find_iter(&p.text) {
            let t = &p.text[m.start()..];
            let found = explicit(t);
            let anchor = found
                .map(|x| x.as_str().to_owned())
                .unwrap_or_else(|| take(t, 60));
            let body = found.map(|x| x.as_str()[m.len()..x.len() - 2].to_owned());
            let count = hits.entry(anchor.clone()).or_insert(0);
            *count += 1;
            markers.push((json!({"anchor":anchor,"offset":p.text[..m.start()].chars().count(),"paragraph":p.n,"occurrence":*count}),body))
        }
    }
    markers
}
pub fn expand(doc: &Doc, rows: &Lookup, aliases: &V) -> Result<(Vec<Request>, Vec<V>)> {
    let aliases: HashMap<String, Vec<String>> = if aliases.is_null() {
        HashMap::new()
    } else {
        serde_json::from_value(aliases.clone())?
    };
    ensure!(
        aliases
            .iter()
            .all(|(k, v)| re!(r"^[\w.:-]+$").is_match(k) && !v.is_empty()),
        "Invalid aliases"
    );
    let mut requests = vec![];
    let mut issues = vec![];
    for (mut m, body) in scan(doc) {
        let Some(body) = body else {
            m["error"] = json!("Malformed marker");
            issues.push(m);
            continue;
        };
        let mut refs = vec![];
        let mut ids = HashSet::new();
        let mut issue = |key: &str, msg: String| {
            let mut v = m.clone();
            v["key"] = json!(key);
            v["error"] = json!(msg);
            issues.push(v)
        };
        for k in body.split(';').map(str::trim) {
            let keys = if re!(r"^#[0-9]+$").is_match(k) || !records::doi(k).is_empty() {
                vec![k.to_string()]
            } else if let Some(group) = aliases.get(k) {
                group.clone()
            } else {
                issue(k, "Unknown alias. Supply an aliases entry.".into());
                continue;
            };
            for key in keys {
                match rows.resolve(&key) {
                    Ok(r) if ids.insert(id(r)) => refs.push(key),
                    Ok(_) => issue(&key, "Duplicate record within a single group".into()),
                    Err(e) => issue(&key, e.to_string()),
                }
            }
        }
        requests.push(Request {
            anchor: s(&m["anchor"]).into(),
            refs,
            mode: "replace".into(),
            paragraph: serde_json::from_value(m["paragraph"].clone())?,
            occurrence: serde_json::from_value(m["occurrence"].clone())?,
            space: None,
        });
    }
    if requests.is_empty() && issues.is_empty() {
        issues.push(json!({"error":"No citation markers in the main story"}))
    }
    if !issues.is_empty() {
        requests.clear()
    }
    Ok((requests, issues))
}
pub fn temporary(rows: &[V]) -> Result<String> {
    let mut parts = vec![];
    for r in rows {
        let a = s(&r["author"]);
        let y = s(&r["year"]);
        ensure!(
            !a.is_empty()
                && !re!(r"[{};,@#\\\r\n]").is_match(a)
                && re!(r"^[0-9]{4}$").is_match(y)
                && (!s(&r["doi"]).is_empty() || !s(&r["title"]).is_empty()),
            "Unusable author, year or identity for record #{}",
            id(r)
        );
        parts.push(format!("{a}, {y} #{}", id(r)))
    }
    Ok(format!("{{{}}}", parts.join("; ")))
}
pub fn identity(r: &V) -> String {
    if s(&r["doi"]).is_empty() {
        format!("title:{}:{}", fold(s(&r["title"])), s(&r["year"]))
    } else {
        format!("doi:{}", s(&r["doi"]))
    }
}
pub fn plain(t: &str) -> String {
    t.chars().filter(|x| !x.is_whitespace()).collect()
}
struct Group {
    at: usize,
    added: bool,
    refs: Vec<V>,
}
pub struct Plan {
    pub preview: V,
    edits: Vec<Edit>,
    expected: Vec<Group>,
    body: Vec<String>,
}
pub fn plan(
    doc: &Doc,
    path: &Path,
    lib: &Path,
    rows: &Lookup,
    requests: &[Request],
) -> Result<Plan> {
    ensure!(
        !requests.is_empty(),
        "Provide a non-empty list of placements"
    );
    let summary = doc.summary();
    ensure!(doc.curly, "Standard EndNote curly delimiters required");
    ensure!(
        doc.bibs.len() <= 1
            && summary["unreadable_groups"] == 0
            && summary["internal_number_conflicts"] == 0,
        "Resolve conflicting or unreadable fields before editing"
    );
    ensure!(
        summary["temporary_citations"] == 0,
        "Resolve pre-existing temporary citations first"
    );
    let mut edits = vec![];
    for r in requests {
        let (p, a, b) = doc.locate(&r.anchor, r.paragraph, r.occurrence)?;
        let pos = match r.mode.as_str() {
            "after" => b,
            "replace"
                if explicit(&r.anchor).is_some_and(|m| m.end() == r.anchor.len())
                    || re!(r"^(?:\[\s*\d[\d,;\-–—，、\s]*\]|\(\s*\d[\d,;\-–—，、\s]*\))$")
                        .is_match(&r.anchor) =>
            {
                a
            }
            _ => bail!("replace requires a numeric citation or explicit marker"),
        };
        ensure!(!r.refs.is_empty(), "Missing refs");
        let refs = r
            .refs
            .iter()
            .map(|k| rows.resolve(k).cloned())
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            refs.iter().map(identity).collect::<HashSet<_>>().len() == refs.len(),
            "A group contains duplicate references"
        );
        let left = take(&p.text, pos);
        let right = p.text.chars().skip(b).collect::<String>();
        let l = left.trim_end().chars().count();
        let rr = b + right.chars().take_while(|x| x.is_whitespace()).count();
        ensure!(
            !p.cites.iter().any(|f| f.at + 1 == l || f.at == rr),
            "Adjacent existing EndNote group in paragraph {}",
            p.n
        );
        ensure!(
            p.covered(pos, b),
            "Protected marker or anchor in paragraph {}",
            p.n
        );
        let space = r.space.unwrap_or(
            r.mode == "after" && !left.is_empty() && !left.ends_with(char::is_whitespace),
        );
        let insert = format!("{}{}", if space { " " } else { "" }, temporary(&refs)?);
        let context = format!(
            "{}{}{}",
            left.chars()
                .skip(pos.saturating_sub(80))
                .collect::<String>(),
            insert,
            take(&right, 50)
        );
        edits.push(Edit {
            paragraph: p.n,
            start: pos,
            end: b,
            refs,
            insert,
            context,
        });
    }
    edits.sort_by_key(|e| (e.paragraph, e.start));
    let mut expected = vec![];
    let mut body = vec![];
    let mut i = 0;
    for p in &doc.paras {
        let start = i;
        while i < edits.len() && edits[i].paragraph == p.n {
            i += 1
        }
        let local = &edits[start..i];
        let mut text = p.body();
        for pair in local.windows(2) {
            let (a, b) = (pair[0].end, pair[1].start);
            ensure!(
                b > a && text[a..b].iter().any(|c| !c.is_whitespace()),
                "Overlapping or adjacent placements in paragraph {}",
                p.n
            )
        }
        for e in local.iter().rev() {
            text.splice(e.start..e.end, ['\0']);
        }
        let text = text.into_iter().collect::<String>();
        ensure!(
            !re!(r"(?i)\{\{cite:[^{}\r\n]*#\d+[^{}\r\n]*\}").is_match(&text),
            "Unresolved double-brace marker in paragraph {}",
            p.n
        );
        let normalized = plain(&text);
        if !normalized.is_empty() {
            body.push(normalized)
        }
        let mut groups = p
            .cites
            .iter()
            .map(|f| Group {
                at: f.at,
                added: false,
                refs: f.refs.clone(),
            })
            .chain(local.iter().map(|e| Group {
                at: e.start,
                added: true,
                refs: e.refs.clone(),
            }))
            .collect::<Vec<_>>();
        groups.sort_by_key(|f| f.at);
        expected.extend(groups);
    }
    let mut preview = json!({"status":"preview","source":summary,"document":path.canonicalize()?,"library":lib.canonicalize()?,"placements":edits,"new_groups":edits.len(),"expected_groups":expected.len()});
    preview["token"] = json!(ticket(&json!({"preview":preview,"requests":requests})));
    Ok(Plan {
        preview,
        edits,
        expected,
        body,
    })
}
pub fn main_text(doc: &Doc) -> Vec<String> {
    doc.paras
        .iter()
        .map(|p| {
            let text = p.body().into_iter().collect::<String>();
            let mut clean = String::new();
            let mut prev = 0;
            for m in temps(&text) {
                clean.push_str(&text[prev..m.start()]);
                clean.push('\0');
                prev = m.end()
            }
            clean.push_str(&text[prev..]);
            plain(&clean)
        })
        .filter(|s| !s.is_empty())
        .collect()
}
fn matches(w: &V, g: &V, new: bool) -> bool {
    if new && w["id"] != g["id"] {
        return false;
    }
    if !s(&w["doi"]).is_empty() {
        return w["doi"] == g["doi"];
    }
    if new && !s(&g["doi"]).is_empty() {
        return false;
    }
    if !s(&w["title"]).is_empty() {
        return fold(s(&w["title"])) == fold(s(&g["title"])) && w["year"] == g["year"];
    }
    id(w) > 0
        && id(w) == id(g)
        && fold(s(&w["author"])) == fold(s(&g["author"]))
        && w["year"] == g["year"]
}
pub fn verify(plan: &Plan, path: &Path) -> Result<V> {
    let d = Doc::open(path)?;
    let summary = d.summary();
    let orig = &plan.preview["source"];
    for k in [
        "internal_number_conflicts",
        "temporary_citations",
        "unreadable_groups",
    ] {
        ensure!(summary[k] == 0, "Verification failed: {k}")
    }
    ensure!(
        d.bibs.len() == 1 && !matches!(d.bibs[0].as_str(), "" | "{Bibliography}"),
        "Expected one populated EndNote bibliography"
    );
    ensure!(
        d.cites().count() == plan.expected.len(),
        "Unexpected citation count"
    );
    ensure!(
        s(&orig["style"]).is_empty() || fold(s(&orig["style"])) == fold(&d.style),
        "Unexpected style change"
    );
    ensure!(orig["track_changes"] == d.tracking, "Track Changes changed");
    ensure!(
        main_text(&d) == plan.body,
        "Main text or field positions changed"
    );
    for (i, (group, (_, found))) in plan.expected.iter().zip(d.cites()).enumerate() {
        ensure!(
            !group.added || !matches!(found.display.as_str(), "" | "{Citation}"),
            "Empty display"
        );
        let mut got = found.refs.clone();
        for r in &group.refs {
            let pos = got
                .iter()
                .position(|g| matches(r, g, group.added))
                .with_context(|| {
                    format!("Identity mismatch at group {}, expected #{}", i + 1, id(r))
                })?;
            got.swap_remove(pos);
        }
        ensure!(got.is_empty(), "Unexpected additional records")
    }
    Ok(
        json!({"status":"verified","added":plan.edits.len(),"preserved":plan.expected.len()-plan.edits.len(),"result":summary}),
    )
}
pub fn run(doc: &Doc, plan: &Plan, lib: &Path, output: &Path, stage: bool) -> Result<V> {
    ensure!(
        ext(output) == "docx" && !output.try_exists()? && !output.is_symlink(),
        "Choose a new .docx filename"
    );
    ensure!(
        !stage
            || output
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".pending.docx"),
        "Stage output must end with .pending.docx"
    );
    let dir = tmp(parent(output), "en-work-")?;
    let copy = dir.path().join("bridge-copy.docx");
    ensure!(
        doc.hash == plan.preview["source"]["sha256"],
        "Plan and input differ"
    );
    doc.save(&copy, &plan.edits)?;
    let mut result = if stage {
        json!({"status":"pending","native_fields_created":false,"temporary_groups":plan.edits.len()})
    } else {
        let _lock = native::desktop_lock()?;
        if ext(lib) == "enl" && conversion::render::multiple(dir.path())? {
            ensure!(
                conversion::render::bind(
                    &Doc::open(&copy)?,
                    &records::read(lib, true, None)?,
                    &copy
                )?,
                "Open only the target library before formatting"
            )
        }
        let mut report = native::word("Format", dir.path(), Some(&copy), Some(lib))?;
        let mut check = verify(plan, &copy)?;
        if ext(lib) == "enl" {
            let after = Doc::open(&copy)?;
            let rows = records::read(lib, true, None)?;
            if let Some(db) = rows.first().and_then(|r| r["db"].as_str()) {
                for (expected, (_, field)) in plan.expected.iter().zip(after.cites()) {
                    if expected.added {
                        ensure!(
                            field.refs.iter().all(|r| r["db"] == db),
                            "New citation linked to another library"
                        )
                    } else {
                        for old in &expected.refs {
                            if let Some(original) = old["db"].as_str() {
                                ensure!(
                                    field
                                        .refs
                                        .iter()
                                        .any(|r| matches(old, r, false) && r["db"] == original),
                                    "Existing citation changed library during refresh"
                                )
                            }
                        }
                    }
                }
            }
        }
        check["automation"] = report.take();
        check
    };
    let mut out = File::create_new(output)?;
    if let Err(e) = File::open(&copy)
        .and_then(|mut f| std::io::copy(&mut f, &mut out))
        .and_then(|_| out.sync_all())
    {
        drop(out);
        let _ = fs::remove_file(output);
        return Err(e.into());
    }
    result["output"] = json!(output.canonicalize()?);
    Ok(result)
}
