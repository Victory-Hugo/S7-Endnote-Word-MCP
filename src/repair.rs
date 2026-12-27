//! Restore citation numbers that a refresh pushed out of their native field.
//!
//! With in-text links on, a refresh can leave a citation whose whole result is
//! one link as <hyperlink>34[begin … separate][end]</hyperlink>. The number is
//! then plain text beside an empty field, so another refresh may duplicate it.
use super::*;
use doc::{Doc, W};
use std::ops::Range;

pub struct Damage {
    /// Start of the field, matching `Cite::range.start`.
    pub field: usize,
    pub shown: String,
    /// Replacement for the whole hyperlink, or why it needs manual review.
    fix: std::result::Result<(Range<usize>, String), &'static str>,
}
impl Damage {
    pub fn reason(&self) -> Option<&'static str> {
        self.fix.as_ref().err().copied()
    }
}
/// Ignore dash variants only. Extra spaces belong to the manuscript text and
/// would be lost at the next refresh if moved into the field.
fn same(a: &str, b: &str) -> bool {
    let f = |t: &str| {
        t.chars()
            .map(|c| {
                if matches!(c, '–' | '—' | '\u{2011}') {
                    '-'
                } else {
                    c
                }
            })
            .collect::<String>()
    };
    f(a) == f(b)
}
/// The only visible content allowed in a run that is moved back into the field.
fn text_run(n: Node) -> bool {
    n.has_tag_name((W, "r"))
        && n.children()
            .filter(Node::is_element)
            .all(|c| c.has_tag_name((W, "rPr")) || c.has_tag_name((W, "t")))
}
fn marks(n: Node, kind: &str) -> bool {
    n.has_tag_name((W, "r"))
        && n.children()
            .filter(|c| c.is_element() && !c.has_tag_name((W, "rPr")))
            .map(|c| {
                c.has_tag_name((W, "fldChar")) && c.attribute((W, "fldCharType")) == Some(kind)
            })
            .eq([true])
}
fn rebuild(
    xml: &str,
    link: Node,
    cite: &doc::Cite,
    style: Option<&str>,
) -> std::result::Result<(Range<usize>, String), &'static str> {
    let runs = link.children().filter(Node::is_element).collect::<Vec<_>>();
    let split = runs
        .iter()
        .position(|n| n.range().start == cite.range.start)
        .ok_or("unexpected_structure")?;
    let (lead, native) = runs.split_at(split);
    let [.., separate, end] = native else {
        return Err("unexpected_structure");
    };
    if lead.is_empty()
        || !lead.iter().all(|n| text_run(*n))
        || end.range().end != cite.range.end
        || !marks(*separate, "separate")
        || !marks(*end, "end")
    {
        return Err("unexpected_structure");
    }
    let text = lead.iter().map(|n| texts(*n)).collect::<String>();
    if cite.shown.is_empty() || !same(&text, &cite.shown) {
        return Err("text_differs_from_embedded_display");
    }
    let mut out = xml[cite.range.start..end.range().start].to_owned();
    for n in lead {
        let r = n.range();
        // The text is no longer a link, so drop only the link character style.
        match child(*n, "rPr/rStyle")
            .filter(|x| style.is_some() && x.attribute((W, "val")) == style)
        {
            Some(x) => {
                out.push_str(&xml[r.start..x.range().start]);
                out.push_str(&xml[x.range().end..r.end])
            }
            None => out.push_str(&xml[r]),
        }
    }
    out.push_str(&xml[end.range()]);
    Ok((link.range(), out))
}
pub fn find(d: &Doc) -> Result<Vec<Damage>> {
    let empty = d
        .cites()
        .map(|(_, c)| c)
        .filter(|c| c.display.is_empty())
        .collect::<Vec<_>>();
    if empty.is_empty() {
        return Ok(vec![]);
    }
    // Cosmetic only: a bad styles part must not stop an audit or repair.
    let style = d.style_id("Hyperlink").ok().flatten();
    let tree = Document::parse(&d.xml)?;
    let links = tree
        .descendants()
        .filter(|n| {
            n.has_tag_name((W, "hyperlink"))
                && n.attribute((W, "anchor"))
                    .is_some_and(|a| a.starts_with("_ENREF_"))
        })
        .collect::<Vec<_>>();
    Ok(empty
        .into_iter()
        .filter_map(|c| {
            let link = links
                .iter()
                .find(|n| n.range().start < c.range.start && c.range.end < n.range().end)?;
            Some(Damage {
                field: c.range.start,
                shown: c.shown.clone(),
                fix: rebuild(&d.xml, *link, c, style.as_deref()),
            })
        })
        .collect())
}
/// Every visible character of the main part, including text outside fields.
fn visible(xml: &str) -> Result<String> {
    Ok(Document::parse(xml)?
        .descendants()
        .filter(|n| n.has_tag_name((W, "t")))
        .map(texts)
        .collect())
}
fn check(before: &Doc, after: &Doc, fixed: &HashSet<usize>) -> Result<()> {
    ensure!(
        visible(&before.xml)? == visible(&after.xml)?,
        "Visible text changed"
    );
    ensure!(
        before.cites().count() == after.cites().count()
            && before.bibs == after.bibs
            && before.paras.len() == after.paras.len(),
        "Citation fields changed"
    );
    for (i, ((p, a), (q, b))) in before.cites().zip(after.cites()).enumerate() {
        let wanted = if fixed.contains(&a.range.start) {
            &a.shown
        } else {
            &a.display
        };
        ensure!(
            p.n == q.n && a.refs == b.refs && same(wanted, &b.display),
            "Citation {} changed",
            i + 1
        )
    }
    ensure!(
        after.hyperlinks != Some(true),
        "In-text links are still enabled"
    );
    Ok(())
}
/// Preview without `output`. Otherwise publish a checked copy, never the source.
pub fn run(source: &Path, output: Option<&Path>) -> Result<V> {
    if let Some(out) = output {
        ensure!(
            ext(out) == "docx" && !out.try_exists()?,
            "Choose a new .docx output filename"
        )
    }
    let d = Doc::open(source)?;
    let found = find(&d)?;
    // Empty fields of any other shape cannot be repaired here, but are not sound.
    let other = d
        .cites()
        .filter(|(_, c)| matches!(c.display.as_str(), "" | "{Citation}"))
        .count()
        - found.len();
    let places = d
        .cites()
        .enumerate()
        .map(|(i, (p, c))| (c.range.start, (i + 1, p.n)))
        .collect::<HashMap<_, _>>();
    let mut changes = vec![];
    let mut fixed = HashSet::new();
    let mut unresolved = vec![];
    for x in found {
        match x.fix {
            Ok(change) => {
                fixed.insert(x.field);
                changes.push(change)
            }
            Err(reason) => {
                let (group, paragraph) = places[&x.field];
                unresolved.push(json!({"group":group,"paragraph":paragraph,"display":take(&x.shown,150),"reason":reason}))
            }
        }
    }
    let mut v = json!({"citation_fields":places.len(),"repairable":fixed.len(),"unresolved_count":unresolved.len(),"other_empty_fields":other,"track_changes":d.tracking,"unresolved":unresolved.iter().take(30).collect::<Vec<_>>(),"citation_hyperlinks":d.hyperlinks});
    let sound = unresolved.is_empty() && other == 0;
    if fixed.is_empty() {
        v["status"] = json!(if sound { "clean" } else { "review" });
        return Ok(v);
    }
    let Some(out) = output else {
        v["status"] = json!(if d.tracking { "blocked" } else { "preview" });
        if d.tracking {
            v["next"] = json!("Turn off Track Changes before writing a repaired copy.")
        }
        return Ok(v);
    };
    ensure!(!d.tracking, "Turn off Track Changes first");

    let work = tmp(parent(out), "en-work-")?;
    let copy = work.path().join("repair.docx");
    let layout: &[_] = if d.hyperlinks == Some(true) {
        &[("HyperlinksEnabled", "0")]
    } else {
        &[]
    };
    d.rewrite_layout(&copy, &conversion::render::patch(&d.xml, changes)?, layout)?;
    let after = Doc::open(&copy)?;
    check(&d, &after, &fixed)?;
    ensure!(digest(fs::read(source)?) == d.hash, "Source changed");
    conversion::publish(&copy, out)?;
    v["status"] = json!(if sound { "repaired" } else { "review" });
    v["repaired"] = json!(fixed.len());
    v["output"] = json!(out);
    v["citation_hyperlinks"] = json!(after.hyperlinks);
    if after.hyperlinks.is_none() {
        v["warning"] = json!(
            "The in-text link setting is not stored in this document. Turn links off in Configure Bibliography before updating."
        )
    }
    v["native_refresh_checked"] = json!(false);
    v["next"] = json!(
        "Structure and text were checked offline. Update Citations and Bibliography in Word on this copy, keep in-text links off, then audit it again."
    );
    Ok(v)
}
