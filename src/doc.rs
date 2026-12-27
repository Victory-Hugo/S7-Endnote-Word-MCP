//! Read native Word fields. Only edit ordinary text nodes in the main story.
use super::*;
use base64::{
    Engine, alphabet,
    engine::general_purpose::{GeneralPurpose, PAD},
};
use std::{collections::BTreeMap, io::Cursor, ops::Range};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
pub const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const OBJ: char = '\u{fffc}';
const PART: &str = "word/document.xml";
// Word sometimes sets unused bits before '=' in w:fldData. Ignore only those
// bits, keeping the standard alphabet, required padding and all XML checks.
const WORD_FIELD_DATA: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    PAD.with_decode_allow_trailing_bits(true),
);
fn tag(n: Node<'_, '_>) -> &'static str {
    if n.tag_name().namespace() != Some(W) {
        return "";
    }
    match n.tag_name().name() {
        "p" => "p",
        "t" => "t",
        "tab" => "tab",
        "br" => "br",
        "cr" => "cr",
        "fldChar" => "fldChar",
        "instrText" => "instrText",
        "fldSimple" => "fldSimple",
        "noBreakHyphen" => "noBreakHyphen",
        "drawing" | "footnoteReference" | "endnoteReference" => "object",
        "del" | "moveFrom" | "txbxContent" | "pPr" | "rPr" => "hidden",
        "hyperlink" | "sdt" | "ins" | "moveTo" | "smartTag" | "customXml" => "blocked",
        _ => "",
    }
}
fn kind(code: &str) -> String {
    re!(r"(?i)^\s*ADDIN\s+EN\.(CITE\.DATA|CITE|REFLIST)(?:\s|<|$)")
        .captures(code)
        .map(|c| c[1].to_ascii_uppercase())
        .unwrap_or_default()
}
fn number(t: &str) -> Option<u64> {
    t.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| t.parse().ok())
        .flatten()
}
fn parse_cites(data: &str) -> Vec<V> {
    let (Some(a), Some(b)) = (data.find("<EndNote"), data.rfind("</EndNote>")) else {
        return vec![];
    };
    if b <= a {
        return vec![];
    }
    let Ok(xml) = Document::parse(&data[a..b + 10]) else {
        return vec![];
    };
    xml.root_element().children().filter(|n|n.has_tag_name("Cite")).map(|c|{
        let embedded=field(c,"record/rec-number");let rec=field(c,"RecNum");
        let n=number(if embedded.is_empty(){&rec}else{&embedded});
        let conflict=!embedded.is_empty()&&!rec.is_empty()&&(n.is_none()||n!=number(&rec));
        let authors=child(c,"record/contributors/authors").into_iter().flat_map(|a|a.children()).filter(|n|n.has_tag_name("author")).map(texts).collect::<Vec<_>>();
        let mut journal=field(c,"record/titles/secondary-title");
        if journal.is_empty(){journal=field(c,"record/periodical/full-title")}
        let options=c.children().filter(Node::is_element).filter(|x|!matches!(x.tag_name().name(),"record"|"Author"|"Year"|"RecNum"|"DisplayText")).map(|x|x.tag_name().name()).collect::<Vec<_>>();
        let mut year=field(c,"Year");if year.is_empty(){year=field(c,"record/dates/year")}
        json!({"id":n,"cite_recnum":rec,"record_number":embedded,"number_conflict":conflict,
        "authors":authors,"journal":journal,"volume":field(c,"record/volume"),"pages":field(c,"record/pages"),"issue":field(c,"record/number"),"db":child(c,"record/foreign-keys/key").and_then(|x|x.attribute("db-id")),"options":options,"reference_type":child(c,"record/ref-type").and_then(|x|x.attribute("name")),"author":field(c,"Author"),"year":year,"title":field(c,"record/titles/title"),"doi":records::doi(&field(c,"record/electronic-resource-num"))})
    }).collect()
}
fn display_text(data: &str) -> Option<String> {
    let (a, b) = (data.find("<EndNote")?, data.rfind("</EndNote>")?);
    let xml = Document::parse(data.get(a..b + 10)?).ok()?;
    Some(field(xml.root_element(), "Cite/DisplayText")).filter(|t| !t.is_empty())
}
pub use crate::temporary::temps;
#[derive(Default)]
struct Field {
    begin: usize,
    p: usize,
    at: usize,
    separated: bool,
    code: String,
    bin: Vec<String>,
    display: String,
}
pub struct Span {
    pub lo: usize,
    pub hi: usize,
    pub range: Range<usize>,
    text: String,
}
pub struct Cite {
    pub range: Range<usize>,
    pub at: usize,
    pub display: String,
    /// DisplayText stored in the field data, independent of the visible result.
    pub shown: String,
    pub refs: Vec<V>,
}
#[derive(Default)]
pub struct Para {
    pub n: usize,
    pub text: String,
    len: usize,
    pub spans: Vec<Span>,
    pub cites: Vec<Cite>,
}
impl Para {
    fn append(&mut self, t: &str, node: Option<Node>) {
        let lo = self.len;
        self.len += t.chars().count();
        self.text.push_str(t);
        if let Some(n) = node.filter(|_| lo < self.len) {
            self.spans.push(Span {
                lo,
                hi: self.len,
                range: n.range(),
                text: t.to_owned(),
            })
        }
    }
    pub fn body(&self) -> Vec<char> {
        let mut c: Vec<_> = self.text.chars().collect();
        for f in &self.cites {
            c[f.at] = '\0'
        }
        c
    }
    pub fn covered(&self, start: usize, end: usize) -> bool {
        self.spans.iter().any(|x| x.lo < end && end <= x.hi)
            && self
                .spans
                .iter()
                .map(|x| x.hi.min(end).saturating_sub(x.lo.max(start)))
                .sum::<usize>()
                == end - start
    }
}
pub struct Doc {
    pub raw: Vec<u8>,
    pub xml: String,
    pub bib_ranges: Vec<Range<usize>>,
    pub stories: Vec<V>,
    pub hash: String,
    pub style: String,
    pub libraries: Vec<V>,
    pub instant: Option<bool>,
    /// Whether EndNote links in-text citations to the bibliography.
    pub hyperlinks: Option<bool>,
    pub curly: bool,
    pub tracking: bool,
    pub paras: Vec<Para>,
    pub bibs: Vec<String>,
    nested: usize,
}
fn part(z: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<String> {
    let f = z.by_name(name)?;
    const MAX: u64 = 128 * 1024 * 1024;
    ensure!(f.size() <= MAX, "Word XML too large");
    let mut t = String::new();
    f.take(MAX + 1).read_to_string(&mut t)?;
    ensure!(
        t.len() as u64 <= MAX && !t.contains("<!DOCTYPE"),
        "Invalid Word XML"
    );
    Ok(t)
}
impl Doc {
    pub fn open(p: &Path) -> Result<Self> {
        ensure!(ext(p) == "docx", "Only .docx is supported");
        let raw = fs::read(p)?;
        let mut z = ZipArchive::new(Cursor::new(raw.as_slice()))?;
        let mut names = HashSet::new();
        for name in z.file_names() {
            let lower = name.to_ascii_lowercase();
            ensure!(
                !lower.ends_with("vbaproject.bin")
                    && !lower.starts_with("_xmlsignatures/")
                    && names.insert(lower),
                "Macro-enabled, duplicate or signed package"
            )
        }
        // zip's name index collapses duplicates, so also check the directory entry count.
        let mut pos = z.central_directory_start() as usize;
        let mut entries = 0;
        while raw.get(pos..pos + 4) == Some(b"PK\x01\x02") {
            let h = raw.get(pos..pos + 46).context("Bad DOCX directory")?;
            pos += 46
                + [28, 30, 32]
                    .into_iter()
                    .map(|i| u16::from_le_bytes([h[i], h[i + 1]]) as usize)
                    .sum::<usize>();
            entries += 1;
        }
        ensure!(entries == z.len(), "Duplicate ZIP entries");
        let xml = part(&mut z, PART)?;
        let mut tracking = false;
        let mut instant = None;
        let mut hyperlinks = None;
        let mut libraries = vec![];
        let mut style = String::new();
        let mut curly = true;
        if names.contains("word/settings.xml") {
            let t = part(&mut z, "word/settings.xml")?;
            let settings = Document::parse(&t)?;
            for n in settings.descendants() {
                if n.has_tag_name((W, "docVar"))
                    && let Ok(x) = Document::parse(n.attribute((W, "val")).unwrap_or_default())
                {
                    match n.attribute((W, "name")) {
                        Some("EN.InstantFormat") => {
                            instant = match field(x.root_element(), "Enabled").as_str() {
                                "1" => Some(true),
                                "0" => Some(false),
                                _ => None,
                            }
                        }
                        Some("EN.Libraries") => {
                            for item in x
                                .root_element()
                                .children()
                                .filter(|n| n.has_tag_name("item"))
                            {
                                libraries.push(json!({"name":item.text(),"db":item.attribute("db-id"),"count":item.descendants().skip(1).filter(|n|n.has_tag_name("item")).count()}))
                            }
                        }
                        _ => (),
                    }
                }
                if n.has_tag_name((W, "trackRevisions")) {
                    tracking = !matches!(n.attribute((W, "val")), Some("false" | "off" | "0"))
                }
                if n.has_tag_name((W, "docVar"))
                    && n.attribute((W, "name")) == Some("EN.Layout")
                    && let Ok(x) = Document::parse(n.attribute((W, "val")).unwrap_or(""))
                {
                    let root = x.root_element();
                    style = field(root, "Style");
                    hyperlinks = match field(root, "HyperlinksEnabled").as_str() {
                        "1" => Some(true),
                        "0" => Some(false),
                        _ => None,
                    };
                    curly = matches!(field(root, "LeftDelim").as_str(), "" | "{")
                        && matches!(field(root, "RightDelim").as_str(), "" | "}");
                }
            }
        }
        let root = Document::parse(&xml)?;
        ensure!(
            root.root_element().has_tag_name((W, "document")),
            "Requires a standard Word DOCX"
        );
        let mut paras: Vec<Para> = vec![];
        let mut bibs = vec![];
        let mut bib_ranges = vec![];
        let mut stories = vec![];
        for name in [
            "word/footnotes.xml",
            "word/endnotes.xml",
            "word/document.xml",
        ] {
            if !names.contains(name) {
                continue;
            }
            let extra;
            let tree = if name == PART {
                &root
            } else {
                extra = part(&mut z, name)?;
                &Document::parse(&extra)?
            };
            for (i, n) in tree.descendants().filter(|n| tag(*n) == "p").enumerate() {
                if name == PART && !n.ancestors().any(|x| x.has_tag_name((W, "txbxContent"))) {
                    continue;
                }
                let text = n
                    .descendants()
                    .filter(|x| tag(*x) == "t")
                    .map(texts)
                    .collect::<String>();
                if re!(r"(?i)\[\s*\d|\([^()]*\d{4}\)|#\d+").is_match(&text)
                    || n.descendants()
                        .any(|x| tag(x) == "instrText" && !kind(&texts(x)).is_empty())
                {
                    stories.push(json!({"part":name,"paragraph":i+1,"reason":"protected_story","text":take(&text,180)}))
                }
            }
        }
        let mut nested = 0;
        let mut stack: Vec<Field> = vec![];
        for p in root.descendants().filter(|n| tag(*n) == "p") {
            if p.ancestors()
                .skip(1)
                .any(|x| matches!(tag(x), "p" | "hidden"))
            {
                continue;
            }
            let i = paras.len();
            paras.push(Para {
                n: i + 1,
                ..Default::default()
            });
            for n in p.descendants().filter(Node::is_element) {
                let k = tag(n);
                if matches!(k, "" | "p" | "hidden" | "blocked") {
                    continue;
                }
                if n.ancestors()
                    .skip(1)
                    .any(|x| matches!(tag(x), "hidden" | "fldSimple"))
                {
                    continue;
                }
                let t = n.text().unwrap_or_default();
                match k {
                    "fldSimple" => {
                        ensure!(
                            kind(n.attribute((W, "instr")).unwrap_or("")).is_empty(),
                            "Unexpected simple EndNote field"
                        );
                        if stack.is_empty() {
                            paras[i].append("\u{fffc}", None)
                        }
                    }
                    "fldChar" => match n.attribute((W, "fldCharType")) {
                        Some("begin") => {
                            let mut f = Field {
                                begin: n.parent().context("No run")?.range().start,
                                p: i,
                                at: paras[i].len,
                                ..Default::default()
                            };
                            for data in n.descendants().filter(|x| x.has_tag_name((W, "fldData"))) {
                                if let Ok(bytes) = WORD_FIELD_DATA
                                    .decode(texts(data).split_whitespace().collect::<String>())
                                {
                                    f.bin.push(String::from_utf8_lossy(&bytes).into_owned())
                                }
                            }
                            stack.push(f)
                        }
                        Some("separate") => {
                            stack.last_mut().context("Unbalanced Word field")?.separated = true
                        }
                        Some("end") => {
                            let mut f = stack.pop().context("Unbalanced Word field")?;
                            match kind(&f.code).as_str() {
                                "CITE.DATA" => {
                                    nested += 1;
                                    if let Some(parent) = stack.last_mut() {
                                        parent.bin.append(&mut f.bin);
                                        parent.bin.push(f.code)
                                    }
                                }
                                "CITE" => {
                                    f.bin.push(f.code);
                                    let refs = f
                                        .bin
                                        .iter()
                                        .map(|x| parse_cites(x))
                                        .find(|x| !x.is_empty())
                                        .unwrap_or_default();
                                    let target = &mut paras[f.p];
                                    ensure!(f.at == target.len, "Nested EndNote citation");
                                    target.cites.push(Cite {
                                        range: f.begin..n.parent().context("No run")?.range().end,
                                        at: f.at,
                                        display: f.display.trim().to_owned(),
                                        shown: f
                                            .bin
                                            .iter()
                                            .find_map(|x| display_text(x))
                                            .unwrap_or_default(),
                                        refs,
                                    });
                                    target.append("\u{fffc}", None)
                                }
                                "REFLIST" => {
                                    bib_ranges
                                        .push(f.begin..n.parent().context("No run")?.range().end);
                                    bibs.push(f.display.trim().to_owned())
                                }
                                _ if stack.is_empty() => paras[f.p].append("\u{fffc}", None),
                                _ => (),
                            }
                        }
                        _ => (),
                    },
                    "instrText" => {
                        if let Some(f) = stack.last_mut().filter(|f| !f.separated) {
                            f.code.push_str(t)
                        }
                    }
                    _ if !stack.is_empty() => {
                        if k == "t" && stack.iter().all(|f| f.separated) {
                            for f in &mut stack {
                                f.display.push_str(t)
                            }
                        }
                    }
                    "t" => {
                        let editable = n
                            .parent()
                            .is_some_and(|a| a.has_tag_name((W, "r")) && a.parent() == Some(p))
                            && !n.ancestors().any(|a| tag(a) == "blocked");
                        paras[i].append(t, editable.then_some(n))
                    }
                    _ => paras[i].append(
                        match k {
                            "tab" => "\t",
                            "br" | "cr" => "\n",
                            "noBreakHyphen" => "\u{2011}",
                            _ => "\u{fffc}",
                        },
                        None,
                    ),
                }
            }
        }
        ensure!(stack.is_empty(), "Unclosed Word field");
        Ok(Self {
            hash: digest(&raw),
            raw,
            xml,
            paras,
            bibs,
            nested,
            bib_ranges,
            stories,
            instant,
            hyperlinks,
            libraries,
            tracking,
            style,
            curly,
        })
    }
    pub fn cites(&self) -> impl Iterator<Item = (&Para, &Cite)> {
        self.paras
            .iter()
            .flat_map(|p| p.cites.iter().map(move |f| (p, f)))
    }
    pub fn summary(&self) -> V {
        let mut numbers = HashMap::new();
        let mut conflicts = 0;
        let mut count = 0;
        for r in self.cites().flat_map(|(_, f)| &f.refs) {
            count += 1;
            if r["number_conflict"] == true {
                conflicts += 1
            }
            if id(r) > 0 && !s(&r["doi"]).is_empty() {
                numbers
                    .entry(s(&r["doi"]))
                    .or_insert_with(HashSet::new)
                    .insert(id(r));
            }
        }
        json!({"instant_formatting":self.instant,"citation_hyperlinks":self.hyperlinks,"libraries":self.libraries,"sha256":self.hash,"paragraphs":self.paras.len(),"citation_fields":self.cites().count(),"data_fields":self.nested,
        "embedded_records":count,"unreadable_groups":self.cites().filter(|(_,f)|f.refs.is_empty()).count(),"internal_number_conflicts":conflicts,
        "bibliographies":self.bibs.len(),"nonempty_bibliographies":self.bibs.iter().filter(|b|!b.is_empty()).count(),
        "temporary_citations":self.paras.iter().map(|p|temps(&p.text).count()).sum::<usize>(),"track_changes":self.tracking,"style":self.style,
        "doi_with_multiple_record_numbers":numbers.values().filter(|v|v.len()>1).count()})
    }
    pub fn view(&self, start: usize, limit: usize, query: &str) -> Result<V> {
        page(start, limit)?;
        let mut out = self.summary();
        let q = fold(query);
        out["items"] = V::Array(
            self.paras
                .iter()
                .skip(start - 1)
                .filter(|p| !p.text.trim().is_empty() && fold(&p.text).contains(&q))
                .take(limit)
                .map(|p| {
                    let existing = p
                        .cites
                        .iter()
                        .map(|f| json!({"offset":f.at,"display":f.display,"records":f.refs}))
                        .collect::<Vec<_>>();
                    json!({"paragraph":p.n,"text":p.text,"existing":existing})
                })
                .collect(),
        );
        Ok(out)
    }
    pub fn locate(
        &self,
        t: &str,
        n: Option<usize>,
        occ: Option<usize>,
    ) -> Result<(&Para, usize, usize)> {
        ensure!(
            !t.trim().is_empty() && !t.contains(OBJ),
            "Use literal text excluding fields"
        );
        let paras = if let Some(n) = n {
            ensure!((1..=self.paras.len()).contains(&n), "Invalid paragraph");
            &self.paras[n - 1..n]
        } else {
            ensure!(occ.is_none(), "Occurrence requires paragraph");
            self.paras.as_slice()
        };
        let mut hits = 0;
        let mut last = None;
        for p in paras {
            let mut i = 0;
            while let Some(at) = p.text[i..].find(t) {
                let b = i + at;
                hits += 1;
                let a = p.text[..b].chars().count();
                last = Some((p, a, a + t.chars().count()));
                if occ == Some(hits) {
                    break;
                }
                i = b + t.chars().next().unwrap().len_utf8()
            }
        }
        ensure!(
            hits > 0 && hits == occ.unwrap_or(1),
            "Anchor occurs {hits} times, specify a unique paragraph and occurrence"
        );
        Ok(last.unwrap())
    }
    pub fn save(&self, path: &Path, edits: &[Edit]) -> Result<()> {
        let mut changes = BTreeMap::new();
        for e in edits.iter().rev() {
            let p = &self.paras[e.paragraph - 1];
            ensure!(p.covered(e.start, e.end), "Protected location");
            let mut insert = e.insert.as_str();
            for span in p
                .spans
                .iter()
                .filter(|x| x.lo < e.end && (x.hi > e.start || e.start == e.end && x.hi == e.start))
            {
                let (_, v) = changes
                    .entry(span.range.start)
                    .or_insert_with(|| (span.range.end, span.text.chars().collect::<Vec<char>>()));
                v.splice(
                    e.start.saturating_sub(span.lo)..e.end.min(span.hi) - span.lo,
                    insert.chars(),
                );
                insert = "";
            }
        }
        let mut xml = String::with_capacity(self.xml.len());
        let mut last = 0;
        for (lo, (hi, v)) in changes {
            xml.push_str(&self.xml[last..lo]);
            let orig = &self.xml[lo..hi];
            let mut opening = orig[..orig.find('>').context("Bad text node")?].to_owned();
            let text = v.into_iter().collect::<String>();
            if text.trim() != text {
                if opening.contains("xml:space") {
                    opening = re!(r#"xml:space\s*=\s*["'][^"']*["']"#)
                        .replace(&opening, "xml:space=\"preserve\"")
                        .into_owned()
                } else {
                    opening.push_str(" xml:space=\"preserve\"")
                }
            }
            xml.push_str(&opening);
            xml.push('>');
            xml.push_str(&escape(&text));
            xml.push_str(&orig[orig.rfind("</").context("Bad closing node")?..]);
            last = hi;
        }
        xml.push_str(&self.xml[last..]);
        self.rewrite(path, &xml, None)
    }
    /// Resolve a localized Word style ID by its built-in name.
    pub fn style_id(&self, name: &str) -> Result<Option<String>> {
        let mut z = ZipArchive::new(Cursor::new(self.raw.as_slice()))?;
        if z.index_for_name("word/styles.xml").is_none() {
            return Ok(None);
        }
        let t = part(&mut z, "word/styles.xml")?;
        let x = Document::parse(&t)?;
        Ok(x.descendants()
            .find(|n| {
                n.has_tag_name((W, "style"))
                    && child(*n, "name")
                        .and_then(|v| v.attribute((W, "val")))
                        .is_some_and(|v| v.eq_ignore_ascii_case(name))
            })
            .and_then(|n| n.attribute((W, "styleId")))
            .map(str::to_owned))
    }
    pub fn rewrite(&self, path: &Path, xml: &str, style: Option<&str>) -> Result<()> {
        let layout = style.map(|v| ("Style", v));
        self.rewrite_layout(path, xml, layout.as_slice())
    }
    /// Copy the package with new body XML and existing EN.Layout values replaced.
    pub fn rewrite_layout(&self, path: &Path, xml: &str, values: &[(&str, &str)]) -> Result<()> {
        Document::parse(xml)?;
        let mut src = ZipArchive::new(Cursor::new(self.raw.as_slice()))?;
        let mut dest = ZipWriter::new(File::create_new(path)?);
        dest.set_raw_comment(src.comment().into());
        for i in 0..src.len() {
            let item = src.by_index_raw(i)?;
            if item.name() == "word/settings.xml" && !values.is_empty() {
                drop(item);
                let settings = part(&mut src, "word/settings.xml")?;
                let x = Document::parse(&settings)?;
                let var = x
                    .descendants()
                    .find(|n| {
                        n.has_tag_name((W, "docVar"))
                            && n.attribute((W, "name")) == Some("EN.Layout")
                    })
                    .context("No EN.Layout in Word settings")?;
                let old = var.attribute((W, "val")).context("Missing layout")?;
                let mut value = old.to_string();
                for (name, new) in values {
                    let range = child(Document::parse(&value)?.root_element(), name)
                        .with_context(|| format!("Missing {name} in EN.Layout"))?
                        .range();
                    value.replace_range(range, &format!("<{name}>{}</{name}>", escape(new)));
                }
                let mut data = settings.clone();
                data.replace_range(
                    var.range(),
                    &format!(
                        r#"<w:docVar w:name="EN.Layout" w:val="{}"/>"#,
                        escape(&value).replace('"', "&quot;")
                    ),
                );
                Document::parse(&data)?;
                dest.start_file("word/settings.xml", SimpleFileOptions::default())?;
                dest.write_all(data.as_bytes())?
            } else if item.name() == PART {
                dest.start_file(PART, SimpleFileOptions::default())?;
                dest.write_all(xml.as_bytes())?
            } else {
                dest.raw_copy_file(item)?
            }
        }
        dest.finish()?;
        Ok(())
    }
}
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
#[derive(Serialize)]
pub struct Edit {
    pub paragraph: usize,
    pub start: usize,
    pub end: usize,
    pub refs: Vec<V>,
    pub insert: String,
    pub context: String,
}
