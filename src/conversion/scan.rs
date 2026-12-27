//! Manuscript coordinates are Unicode character offsets. Never infer a library id
//! from a displayed bibliography number.
use super::*;
use std::collections::BTreeMap;
pub type Items = BTreeMap<usize, V>;
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Group {
    pub paragraph: usize,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub kind: String,
    pub numbers: Vec<usize>,
    pub issue: Option<String>,
}
pub struct Scan {
    pub groups: Vec<Group>,
    pub items: Items,
    pub issues: Vec<V>,
    pub duplicates: usize,
}
pub fn numbers(t: &str) -> Option<Vec<usize>> {
    let t = t
        .trim()
        .trim_matches(['[', ']', '(', ')', '（', '）', '【', '】']);
    let mut result = vec![];
    for part in t.split([',', '，', ';', '；', '、']) {
        let mut it = part.split(['-', '–', '—', '−', '‑']);
        let a = it.next()?.trim().parse::<usize>().ok()?;
        let b = if let Some(v) = it.next() {
            v.trim().parse().ok()?
        } else {
            a
        };
        if a == 0 || it.next().is_some() || b < a || b - a > 1000 || result.len() > 2000 {
            return None;
        }
        result.extend(a..=b);
    }
    Some(result)
}
pub fn key(t: &str) -> String {
    fold(t).chars().filter(|c| c.is_alphanumeric()).collect()
}
pub fn doi(t: &str) -> String {
    re!(r#"(?i)\b10\.\d{4,9}/[^\s"<>()]+(?:\([^()\s]*\)[^\s"<>()]*)*"#)
        .find(t)
        .map(|m| records::doi(m.as_str().trim_end_matches(['.', ',', ';', ']', '。'])))
        .unwrap_or_default()
}
fn item(n: usize, p: usize, t: &str) -> V {
    let title = re!(r"(?i)^(?:\[\d+\]|\d+[.)])?\s*[^.]+\.\s+(.+?)\.\s+[^.]+(?:\(.*\)|doi:)")
        .captures(t)
        .map(|c| c[1].to_owned())
        .unwrap_or_default();
    let year = re!(r"\b(?:19|20)\d{2}\b")
        .find(t.split("doi:").next().unwrap_or(""))
        .map(|m| m.as_str());
    json!({"number":n,"paragraphs":[p],"raw":t,"doi":doi(t),"title":title,"year":year})
}
pub fn paragraphs<'a>(tree: &'a Document<'a>) -> Vec<Node<'a, 'a>> {
    tree.descendants()
        .filter(|n| {
            n.has_tag_name((doc::W, "p"))
                && !n.ancestors().skip(1).any(|x| {
                    matches!(
                        x.tag_name().name(),
                        "p" | "del" | "moveFrom" | "txbxContent" | "pPr" | "rPr"
                    )
                })
        })
        .collect()
}
fn bibliography(d: &Doc, issues: &mut Vec<V>) -> Items {
    let mut in_refs = false;
    let mut rows = Items::new();
    let mut last = None;
    for p in &d.paras {
        let t = p.text.trim();
        if re!(r"(?i)^(?:references|bibliography|literature cited|参考文献)\s*[:：]?$").is_match(t)
        {
            in_refs = true;
            last = None;
            continue;
        }
        if t.is_empty() {
            continue;
        }
        let m = re!(r"^(?:\[(\d+)\]|(\d+)[.)])\s*\S").captures(t);
        if !in_refs && (m.is_none() || doi(t).is_empty()) {
            continue;
        }
        let n = if let Some(c) = m {
            c.get(1)
                .or(c.get(2))
                .and_then(|v| v.as_str().parse::<usize>().ok())
        } else if !doi(t).is_empty()
            && re!(r"\b(?:19|20)\d{2}\b").is_match(t)
            && !t.to_ascii_lowercase().starts_with("doi:")
        {
            Some(rows.len() + 1)
        } else {
            None
        };
        if let Some(n) = n {
            if let Some(old) = rows.get_mut(&n) {
                if old["doi"] == doi(t) && !doi(t).is_empty() {
                    old["paragraphs"].as_array_mut().unwrap().push(json!(p.n))
                } else {
                    old["conflict"] = json!(true);
                    issues.push(json!({"reason":"conflicting_number","number":n,"paragraph":p.n}))
                }
            } else {
                rows.insert(n, item(n, p.n, t));
            }
            last = Some(n);
        } else if let Some(n) = last
            && !doi(t).is_empty()
            && rows[&n]["doi"] == ""
        {
            let old = &rows[&n];
            let mut v = item(n, p.n, &format!("{} {t}", s(&old["raw"])));
            v["paragraphs"] = old["paragraphs"].clone();
            v["paragraphs"].as_array_mut().unwrap().push(json!(p.n));
            rows.insert(n, v);
            last = None;
        } else {
            in_refs = false;
            last = None
        }
    }
    rows
}
pub fn scan(d: &Doc) -> Result<Scan> {
    let mut issues = d.stories.clone();
    let mut items = bibliography(d, &mut issues);
    let manual = !items.is_empty();
    let tree = Document::parse(&d.xml)?;
    let nodes = paragraphs(&tree);
    for v in items.values_mut() {
        let first = paras(v).next();
        if v["doi"] == ""
            && let Some(i) = first
            && let Some(val) = doi_link(nodes[i - 1])
        {
            v["doi"] = json!(val)
        }
    }
    let mut duplicates = 0;
    let mut groups = vec![];
    let mut assigned = HashMap::new();
    let mut next = items.keys().next_back().copied().unwrap_or(0);
    for (p, f) in d.cites() {
        let mut ids = vec![];
        let mut issue = None;
        let mut seen = HashSet::new();
        let visible = numbers(&f.display).unwrap_or_default();
        for r in &f.refs {
            let k = workflow::identity(r);
            if !seen.insert(k.clone()) {
                duplicates += 1;
                continue;
            }
            let n = if manual {
                visible.get(ids.len()).copied().or_else(|| {
                    items
                        .iter()
                        .find(|(_, v)| v["doi"] == r["doi"] && v["doi"] != "")
                        .map(|(n, _)| *n)
                })
            } else {
                Some(*assigned.entry(k).or_insert_with(|| {
                    next += 1;
                    next
                }))
            };
            let Some(n) = n else {
                issue = Some("missing_number".into());
                continue;
            };
            let v=items.entry(n).or_insert_with(||json!({"number":n,"doi":r["doi"],"raw":r["title"],"title":r["title"],"year":r["year"],"paragraphs":[]}));
            if v["doi"] != "" && r["doi"] != "" && v["doi"] != r["doi"]
                || (r["doi"] == "" || v["doi"] == "")
                    && !key(s(&v["raw"])).contains(&key(s(&r["title"])))
            {
                issue = Some("embedded_identity_conflict".into());
            }
            if v["doi"] == "" {
                v["doi"] = r["doi"].clone()
            }
            if r["number_conflict"] == true
                || r["options"].as_array().is_some_and(|a| !a.is_empty())
            {
                issue = Some("protected_citation_options".into())
            }
            v["embedded"] = r.clone();
            ids.push(n)
        }
        if ids.is_empty() || manual && !visible.is_empty() && visible != ids {
            issue = Some("unreadable_or_inconsistent_field".into())
        }
        groups.push(Group {
            paragraph: p.n,
            start: f.at,
            end: f.at + 1,
            text: f.display.clone(),
            kind: "native".into(),
            numbers: ids,
            issue,
        })
    }
    let skip: HashSet<_> = items.values().flat_map(paras).collect();
    let xml = Document::parse(&d.xml)?;
    let nodes = paragraphs(&xml);
    ensure!(nodes.len() == d.paras.len(), "Paragraph index mismatch");
    for (p, node) in d.paras.iter().zip(nodes) {
        if skip.contains(&p.n) {
            continue;
        }
        let mut add = |lo: usize, hi: usize, kind: &str, ids: Option<Vec<usize>>| {
            let start = p.text[..lo].chars().count();
            let end = start + p.text[lo..hi].chars().count();
            if groups
                .iter()
                .any(|g| g.paragraph == p.n && g.start < end && g.end > start)
            {
                return;
            }
            let ids = ids.unwrap_or_default();
            let issue = if ids.is_empty() || ids.iter().any(|n| !items.contains_key(n)) {
                Some("ambiguous_or_missing_reference".into())
            } else {
                None
            };
            groups.push(Group {
                paragraph: p.n,
                start,
                end,
                text: p.text[lo..hi].into(),
                kind: kind.into(),
                numbers: ids,
                issue,
            })
        };
        for m in doc::temps(&p.text) {
            add(m.start(), m.end(), "temporary", None)
        }
        for m in re!(r"\[\s*\d[\d,;；，、\s–—−‑-]*\]|【\s*\d[\d,;；，、\s–—−‑-]*】|[（(]\s*\d{1,3}(?:\s*[,;；，、–—−‑-]\s*\d{1,3})*\s*[）)]").find_iter(&p.text){
 let t=m.as_str();let ids=numbers(t);
 let round=t.starts_with(['(','（']);
 if round&&!manual{continue}
 let linked=node.descendants().any(|x|x.has_tag_name((doc::W,"hyperlink"))&&x.attribute((doc::W,"anchor")).is_some()&&t.contains(&texts(x)));
 add(m.start(),m.end(),if linked{"hyperlink"}else if round{"parenthetical"}else{"numeric"},ids)
 }
        for m in re!(r"\([\p{L}][^()\n]{1,100}?,?\s+(?:19|20)\d{2}[a-z]?\)|\b[\p{Lu}][\p{L}'-]+(?: et al\.)?\s+\((?:19|20)\d{2}[a-z]?\)").find_iter(&p.text){
 let t=m.as_str();let name=t.trim_start_matches('(').split([' ',',']).next().unwrap_or("");
 let y=re!(r"(?:19|20)\d{2}").find(t).unwrap().as_str();
 let hits=items.iter().filter(|(_,v)|s(&v["raw"]).contains(y)&&fold(s(&v["raw"])).contains(&fold(name))).map(|(n,_)|*n).collect::<Vec<_>>();
 let narrative=!t.starts_with('(');
 add(m.start(),m.end(),if narrative{"narrative"}else{"author_year"},(hits.len()==1&&!narrative&&!t.contains(';')).then_some(hits))
 }
        for m in re!(r"[⁰¹²³⁴⁵⁶⁷⁸⁹]+(?:[,–-][⁰¹²³⁴⁵⁶⁷⁸⁹]+)*").find_iter(&p.text)
        {
            if p.text[..m.start()].ends_with(['⁻', '⁺']) {
                continue;
            }
            add(
                m.start(),
                m.end(),
                "superscript",
                numbers(&fold(m.as_str())),
            )
        }
        for r in node.children().filter(|n| {
            n.has_tag_name((doc::W, "r"))
                && n.descendants().any(|x| {
                    x.has_tag_name((doc::W, "vertAlign"))
                        && x.attribute((doc::W, "val")) == Some("superscript")
                })
        }) {
            let t = r
                .children()
                .filter(|x| x.has_tag_name((doc::W, "t")))
                .map(texts)
                .collect::<String>();
            if let Some(ids) = numbers(&t)
                && let Some(span) = p.spans.iter().find(|s| r.range().contains(&s.range.start))
            {
                let a = take(&p.text, span.lo).len();
                if p.text[a..].starts_with(&t) {
                    add(a, a + t.len(), "superscript", Some(ids))
                }
            }
        }
    }
    groups.sort_by_key(|g| (g.paragraph, g.start));
    for g in &mut groups {
        let mut seen = HashSet::new();
        g.numbers.retain(|n| seen.insert(*n));
    }
    Ok(Scan {
        groups,
        items,
        issues,
        duplicates,
    })
}
pub fn paras(v: &V) -> impl Iterator<Item = usize> + '_ {
    v["paragraphs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_u64().map(|n| n as usize))
}

pub fn doi_link(node: Node) -> Option<String> {
    let codes = node
        .descendants()
        .filter(|n| n.has_tag_name((doc::W, "instrText")))
        .map(texts)
        .collect::<String>();
    if !re!(r#"(?i)^\s*HYPERLINK\s+"https?://(?:dx\.)?doi\.org/[^"]+"\s*$"#).is_match(&codes)
        || node
            .descendants()
            .filter(|n| n.has_tag_name((doc::W, "fldChar")))
            .count()
            != 3
    {
        return None;
    }
    let d = doi(&codes);
    (!d.is_empty()
        && doi(&node
            .descendants()
            .filter(|n| n.has_tag_name((doc::W, "t")))
            .map(texts)
            .collect::<String>())
            == d)
        .then_some(d)
}
