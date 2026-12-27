//! Prepare a private working copy. Rewrite only bounded native runs, recognized
//! numeric links and confirmed bibliography paragraphs. Re-parse before CWYW.
use super::*;
use doc::{Edit, W};
use std::ops::Range;
pub fn patch(t: &str, mut changes: Vec<(Range<usize>, String)>) -> Result<String> {
    changes.sort_by_key(|(r, _)| r.start);
    let mut out = String::new();
    let mut last = 0;
    for (r, v) in changes {
        ensure!(
            last <= r.start && r.end <= t.len(),
            "Overlapping protected ranges"
        );
        out.push_str(&t[last..r.start]);
        out.push_str(&v);
        last = r.end
    }
    out.push_str(&t[last..]);
    Ok(out)
}
fn safe_block(node: Node) -> bool {
    (!node.descendants().any(|n| n.has_tag_name((W, "fldChar"))) || doi_link(node).is_some())
        && node.parent().is_some_and(|x| x.has_tag_name((W, "body")))
        && !node.descendants().any(|x| {
            matches!(
                x.tag_name().name(),
                "sectPr"
                    | "drawing"
                    | "object"
                    | "pict"
                    | "sdt"
                    | "ins"
                    | "del"
                    | "commentReference"
                    | "oMath"
                    | "footnoteReference"
                    | "endnoteReference"
            )
        })
}
fn resolve(g: &Group, x: &Scan, lookup: &records::Lookup) -> Option<Vec<V>> {
    if g.issue.is_some() || g.numbers.is_empty() {
        return None;
    }
    let mut rows = vec![];
    for n in &g.numbers {
        let r = &x.items.get(n)?["record"];
        let found = lookup
            .resolve(if s(&r["doi"]).is_empty() {
                s(&r["title"])
            } else {
                s(&r["doi"])
            })
            .ok()?;
        if found["year"] != r["year"] || key(s(&found["title"])) != key(s(&r["title"])) {
            return None;
        }
        if !rows.iter().any(|r| id(r) == id(found)) {
            rows.push(found.clone())
        }
    }
    Some(rows)
}
fn links(node: Node, p: &doc::Para, group: &Group, d: &Doc) -> Option<Vec<(Range<usize>, String)>> {
    let mut changes = vec![];
    let mut at = 0;
    for n in node.children().filter(Node::is_element) {
        if n.has_tag_name((W, "hyperlink")) {
            let anchor = n.attribute((W, "anchor")).unwrap_or_default();
            let text = n
                .descendants()
                .filter(|x| x.has_tag_name((W, "t")))
                .map(texts)
                .collect::<String>();
            if text.is_empty() {
                continue;
            }
            let offset = p.text[at..].find(&text)? + at;
            let a = p.text[..offset].chars().count();
            let b = a + text.chars().count();
            at = offset + text.len();
            if b <= group.start || a >= group.end {
                continue;
            }
            let part = n.range();
            let inner = &d.xml[part.clone()];
            let target = re!(r"(?i)^(?:study|ref|bib|cite|reference)_?(\d+)$").captures(anchor)?;
            if a < group.start
                || b > group.end
                || numbers(&text) != numbers(&target[1])
                || n.attributes().any(|attr| attr.name() == "id")
            {
                return None;
            }
            changes.push((
                part,
                inner[inner.find('>')? + 1..inner.rfind("</")?].to_owned(),
            ));
        } else if n.has_tag_name((W, "r"))
            && let Some(span) = p.spans.iter().find(|s| n.range().contains(&s.range.start))
        {
            at = take(&p.text, span.hi).len()
        }
    }
    (!changes.is_empty()).then_some(changes)
}
pub fn convert(
    d: &Doc,
    x: &mut Scan,
    rows: &[V],
    dir: &Path,
    style: Option<&str>,
) -> Result<PathBuf> {
    let lookup = records::Lookup::new(rows);
    let xml = Document::parse(&d.xml)?;
    let nodes = paragraphs(&xml);
    let mut changes = vec![];
    let mut edits = vec![];
    let mut keep = HashSet::<usize>::new();
    let mut selected = HashSet::new();
    for g in &x.groups {
        let Some(group) = resolve(g, x, &lookup) else {
            keep.extend(&g.numbers);
            continue;
        };
        let p = &d.paras[g.paragraph - 1];
        let node = nodes[g.paragraph - 1];
        let insert = workflow::temporary(&group)?;
        if g.kind == "native" {
            let f = p
                .cites
                .iter()
                .find(|f| f.at == g.start)
                .context("Field missing")?;
            let block = &d.xml[f.range.clone()];
            ensure!(
                node.range().contains(&f.range.start)
                    && node.range().end >= f.range.end
                    && node
                        .children()
                        .any(|n| n.has_tag_name((W, "r")) && n.range().start == f.range.start)
                    && !re!(
                        r"<w:(?:bookmark|comment|drawing|object|footnote|endnote|sdt|ins\b|del\b)"
                    )
                    .is_match(block),
                "Protected field boundary"
            );
            changes.push((f.range.clone(), "<w:r><w:t>¤</w:t></w:r>".to_owned()));
        } else if !p.covered(g.start, g.end) {
            if let Some(patches) = links(node, p, g, d) {
                changes.extend(patches)
            } else {
                keep.extend(&g.numbers);
                x.issues
                    .push(json!({"paragraph":g.paragraph,"reason":"protected_link","text":g.text}));
                continue;
            }
        }
        selected.extend(g.numbers.iter().copied());
        edits.push(Edit {
            paragraph: g.paragraph,
            start: g.start,
            end: g.end,
            refs: group,
            insert,
            context: String::new(),
        })
    }
    if x.groups.iter().any(|g| {
        matches!(g.kind.as_str(), "native" | "temporary")
            && !edits
                .iter()
                .any(|e| e.paragraph == g.paragraph && e.start == g.start)
    }) {
        x.issues.push(json!({"reason":"unsafe_unresolved_native_or_temporary","text":"Original preserved. Resolve protected native or temporary citations before CWYW."}));
        edits.clear()
    }
    if edits.is_empty() {
        ensure!(!x.issues.is_empty(), "No recognized citations");
        let path = dir.join("review.docx");
        fs::write(&path, &d.raw)?;
        return Ok(path);
    }
    let mut removed = HashSet::new();
    for (n, v) in &x.items {
        if !selected.contains(n) || keep.contains(n) {
            continue;
        }
        for i in paras(v) {
            let node = nodes[i - 1];
            ensure!(safe_block(node), "Protected bibliography paragraph {i}");
            removed.insert(i);
            changes.push((node.range(), String::new()))
        }
    }
    for range in &d.bib_ranges {
        let first = nodes
            .iter()
            .position(|p| p.range().contains(&range.start))
            .context("Bibliography start")?;
        let last = nodes
            .iter()
            .position(|p| p.range().contains(&(range.end - 1)))
            .context("Bibliography end")?;
        ensure!(
            nodes[first..=last]
                .iter()
                .all(|p| p.parent().is_some_and(|x| x.has_tag_name((W, "body"))))
                && !re!(
                    r"<w:(?:sectPr|drawing|object|footnoteReference|endnoteReference|tbl\b|sdt\b)"
                )
                .is_match(&d.xml[range.clone()]),
            "Unsafe bibliography boundary"
        );
        ensure!(
            d.paras[first..=last]
                .iter()
                .all(|p| p.text.trim().is_empty()),
            "Shared bibliography paragraph"
        );
        removed.extend(first + 1..=last + 1);
        changes.push((
            nodes[first].range().start..nodes[last].range().end,
            String::new(),
        ))
    }
    let flat = dir.join("prepare.docx");
    d.rewrite(&flat, &patch(&d.xml, changes)?, style)?;
    let plain = Doc::open(&flat)?;
    ensure!(
        plain.paras.len() + removed.len() == d.paras.len(),
        "Unexpected paragraph removal"
    );
    ensure!(
        structure(d)?["elements"] == structure(&plain)?["elements"],
        "Structure changed in preprocessing"
    );
    let mut expected = vec![];
    for (p, q) in d
        .paras
        .iter()
        .filter(|p| !removed.contains(&p.n))
        .zip(&plain.paras)
    {
        let mut chars = p.text.chars().collect::<Vec<_>>();
        for e in edits.iter_mut().filter(|e| e.paragraph == p.n) {
            if p.cites.iter().any(|c| c.at == e.start) {
                chars[e.start] = '¤'
            }
            e.paragraph = q.n
        }
        ensure!(
            chars.into_iter().collect::<String>() == q.text,
            "Paragraph {} changed during preprocessing",
            p.n
        );
    }
    for p in &plain.paras {
        let mut t = p.body();
        for e in edits.iter().rev().filter(|e| e.paragraph == p.n) {
            t.splice(e.start..e.end, ['\0']);
        }
        let v = workflow::plain(&t.into_iter().collect::<String>());
        if !v.is_empty() {
            expected.push(v)
        }
    }
    let copy = dir.join("bridge-copy.docx");
    plain.save(&copy, &edits)?;
    let ready = Doc::open(&copy)?;
    ensure!(
        workflow::main_text(&ready) == expected
            && ready.summary()["temporary_citations"] == edits.len(),
        "Protected or ambiguous temporary citation"
    );
    Ok(copy)
}
pub fn verify(before: &Doc, after: &Doc, rows: &[V]) -> Result<V> {
    ensure!(
        workflow::main_text(before) == workflow::main_text(after),
        "Text or field positions changed during CWYW"
    );
    ensure!(
        before.tracking == after.tracking
            && (before.style.is_empty() || fold(&before.style) == fold(&after.style)),
        "Style or tracking changed"
    );
    ensure!(
        structure(before)? == structure(after)?,
        "Word altered protected structure or non-bibliographic links"
    );
    let mut ids = vec![];
    for p in &before.paras {
        let mut groups = p
            .cites
            .iter()
            .map(|c| (c.at, c.refs.iter().map(id).collect::<Vec<_>>()))
            .collect::<Vec<_>>();
        for m in doc::temps(&p.text) {
            groups.push((
                p.text[..m.start()].chars().count(),
                re!(r"#(\d+)")
                    .captures_iter(m.as_str())
                    .map(|c| c[1].parse().unwrap_or_default())
                    .collect(),
            ))
        }
        groups.sort_by_key(|g| g.0);
        ids.extend(groups.into_iter().map(|g| g.1))
    }
    ensure!(ids.len() == after.cites().count(), "Field count changed");
    for (i, (mut expected, (_, f))) in ids.into_iter().zip(after.cites()).enumerate() {
        let mut got = f.refs.iter().map(id).collect::<Vec<_>>();
        got.sort_unstable();
        expected.sort_unstable();
        ensure!(
            got == expected,
            "Group {} changed members {:?} to {:?}, display {}",
            i + 1,
            expected,
            got,
            f.display
        )
    }
    let audit = audit::audit(after, rows, 1, 10, false)?;
    ensure!(
        audit["status"] == "matched",
        "CWYW verification failed: {}",
        audit["counts"]
    );
    Ok(audit)
}

// Resolve temporary markers to explicit foreign keys before calling CWYW when
// several open libraries may contain the same author, year and record number.
pub fn bind(ready: &Doc, rows: &[V], copy: &Path) -> Result<bool> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let lookup = records::Lookup::new(rows);
    if rows.is_empty() {
        return Ok(false);
    }
    let tree = Document::parse(&ready.xml)?;
    let mut changes = vec![];
    for n in tree.descendants().filter(|n| n.has_tag_name((W, "t"))) {
        let Some(text) = n.text() else { continue };
        if doc::temps(text).next().is_none() {
            continue;
        }
        let run = n.parent().context("Expected run")?;
        ensure!(
            run.has_tag_name((W, "r"))
                && run
                    .children()
                    .filter(Node::is_element)
                    .all(|x| x == n || x.has_tag_name((W, "rPr"))),
            "Non-text run at temporary citation"
        );
        let props = child(run, "rPr")
            .map(|r| &ready.xml[r.range()])
            .unwrap_or_default();
        let ordinary = |t: &str| {
            if t.is_empty() {
                String::new()
            } else {
                format!(
                    r#"<w:r>{props}<w:t xml:space="preserve">{}</w:t></w:r>"#,
                    doc::escape(t)
                )
            }
        };
        let mut last = 0;
        let mut block = String::new();
        for m in doc::temps(text) {
            block.push_str(&ordinary(&text[last..m.start()]));
            last = m.end();
            let mut raw = "<EndNote>".to_owned();
            for (j, c) in re!(r"#(\d+)").captures_iter(m.as_str()).enumerate() {
                let r = lookup.by_id(c[1].parse()?).context("Missing record")?;
                ensure!(
                    r["type_id"] == "0" && r["db"].is_string(),
                    "Explicit multi-library binding requires journal records"
                );
                let num = id(r);
                let val = |k: &str| doc::escape(s(&r[k]));
                let authors = array(&r["authors"])
                    .iter()
                    .map(|a| format!("<author>{}</author>", doc::escape(s(a))))
                    .collect::<String>();
                let display = if j == 0 {
                    "<DisplayText>[1]</DisplayText>"
                } else {
                    ""
                };
                let mut fields = String::new();
                for (tag, k) in [
                    ("pages", "pages"),
                    ("volume", "volume"),
                    ("number", "issue"),
                ] {
                    if !val(k).is_empty() {
                        fields.push_str(&format!("<{tag}>{}</{tag}>", val(k)))
                    }
                }
                raw.push_str(&format!(r#"<Cite><Author>{}</Author><Year>{}</Year><RecNum>{num}</RecNum>{display}<record><rec-number>{num}</rec-number><foreign-keys><key app="EN" db-id="{}" timestamp="{}">{num}</key></foreign-keys><ref-type name="Journal Article">17</ref-type><contributors><authors>{authors}</authors></contributors><titles><title>{}</title><secondary-title>{}</secondary-title></titles><periodical><full-title>{}</full-title></periodical>{fields}<dates><year>{}</year></dates><urls></urls><electronic-resource-num>{}</electronic-resource-num></record></Cite>"#,val("author"),val("year"),val("db"),s(&r["updated"]).parse::<u64>()?,val("title"),val("journal"),val("journal"),val("year"),val("doi")))
            }
            raw.push_str("</EndNote>\0");
            // Word expects MIME wrapping (including final CRLF) in both fields.
            // A single unwrapped line caused CWYW to invalidate the last member.
            let data = STANDARD
                .encode(raw)
                .as_bytes()
                .chunks(76)
                .map(|x| std::str::from_utf8(x).unwrap())
                .collect::<Vec<_>>()
                .join("\r\n")
                + "\r\n";
            let begin = format!(
                r#"<w:r><w:fldChar w:fldCharType="begin"><w:fldData xml:space="preserve">{data}</w:fldData></w:fldChar></w:r>"#
            );
            block.push_str(&format!(r#"{begin}<w:r><w:instrText xml:space="preserve"> ADDIN EN.CITE </w:instrText></w:r>{begin}<w:r><w:instrText xml:space="preserve"> ADDIN EN.CITE.DATA </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:noProof/></w:rPr><w:t>[1]</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#));
        }
        block.push_str(&ordinary(&text[last..]));
        changes.push((run.range(), block))
    }
    if changes.is_empty() {
        return Ok(false);
    }
    let bound = copy.with_file_name("bound.docx");
    ready.rewrite(&bound, &patch(&ready.xml, changes)?, None)?;
    let check = Doc::open(&bound)?;
    ensure!(
        workflow::main_text(&check) == workflow::main_text(ready)
            && check.summary()["temporary_citations"] == 0,
        "Marker positions changed"
    );
    fs::rename(bound, copy)?;
    Ok(true)
}

pub fn multiple(root: &Path) -> Result<bool> {
    Ok(array(&native::info(root)?["windows"])
        .iter()
        .filter(|v| s(&v[1]).to_lowercase().ends_with(".enl"))
        .count()
        > 1)
}

/// Compare main-story objects that no bibliography refresh should delete.
pub fn structure(d: &Doc) -> Result<V> {
    let xml = Document::parse(&d.xml)?;
    let mut counts = std::collections::BTreeMap::new();
    let mut links = vec![];
    for n in xml.descendants().filter(Node::is_element) {
        let tag = n.tag_name().name();
        if matches!(
            tag,
            "drawing"
                | "object"
                | "tbl"
                | "tr"
                | "tc"
                | "footnoteReference"
                | "endnoteReference"
                | "oMath"
                | "pict"
                | "sectPr"
                | "commentReference"
        ) {
            *counts.entry(tag).or_insert(0usize) += 1
        }
        if tag == "hyperlink" && !d.bib_ranges.iter().any(|r| r.contains(&n.range().start)) {
            let anchor = n.attribute((W, "anchor")).unwrap_or_default();
            links.push(json!([
                anchor,
                workflow::plain(
                    &n.descendants()
                        .filter(|x| x.has_tag_name((W, "t")))
                        .map(texts)
                        .collect::<String>()
                )
            ]))
        }
    }
    Ok(json!({"elements":counts,"links":links}))
}

pub fn verify_library(doc: &Doc, rows: &[V]) -> Result<()> {
    if let Some(db) = rows.first().and_then(|r| r["db"].as_str()) {
        ensure!(
            doc.cites()
                .flat_map(|(_, f)| &f.refs)
                .all(|r| r["db"] == db),
            "Word rebound one or more records to another library. Open only the intended library, then retry from the original."
        );
    }
    Ok(())
}
