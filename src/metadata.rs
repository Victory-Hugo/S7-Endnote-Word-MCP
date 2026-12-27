//! Journal article interchange. No attachment, note or arbitrary field passthrough.
use super::*;
fn controls(t: &str) -> bool {
    t.chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}'))
}
fn text(v: &V, key: &str) -> Result<String> {
    let t = match v {
        V::Null => String::new(),
        V::String(s) => s.clone(),
        V::Number(n)
            if (n.is_i64() || n.is_u64())
                && matches!(key, "year" | "volume" | "issue" | "pages") =>
        {
            n.to_string()
        }
        _ => bail!("Invalid {key}"),
    };
    ensure!(!controls(&t), "Control characters in {key}");
    Ok(clean(&t).nfc().collect())
}
fn valid_doi(t: &str) -> Result<String> {
    let d = records::doi(t);
    ensure!(
        !d.is_empty() && !controls(&d) && !d.contains('\u{fffd}'),
        "Invalid DOI"
    );
    Ok(d)
}
fn year(t: &str) -> bool {
    re!(r"^[1-9][0-9]{3}$").is_match(t)
}
fn issn(t: &str) -> bool {
    re!(r"^[0-9]{4}-?[0-9]{3}[0-9Xx]$").is_match(t)
}
fn pages() -> &'static regex::Regex {
    re!(r"([A-Za-z]*\d+[A-Za-z]*)\s*[-–—]\s*([A-Za-z]*\d+[A-Za-z]*)")
}
pub fn validate(v: &V) -> Result<V> {
    ensure!(v.is_object(), "Expected journal article");
    let kind = match fold(s(v.get("reference_type").unwrap_or(&v["type"]))).as_str() {
        "" | "jour" | "journal article" | "journal-article" | "article-journal"
        | "journal_article" => "Journal Article",
        "preprint" | "posted-content" => "Preprint",
        "electronic article" => "Electronic Article",
        "book" => "Book",
        "book section" | "book-chapter" => "Book Section",
        "conference paper" | "proceedings-article" => "Conference Paper",
        "thesis" | "dissertation" => "Thesis",
        "report" => "Report",
        "web page" => "Web Page",
        "dataset" => "Dataset",
        "software" | "computer program" => "Computer Program",
        _ => bail!("Unsupported reference type"),
    };
    let mut result = json!({"doi":""});
    if kind != "Journal Article" {
        result["reference_type"] = json!(kind)
    }
    for k in [
        "title", "journal", "year", "doi", "volume", "issue", "pages", "url", "issn",
    ] {
        let mut val = text(&v[k], k)?;
        if val.is_empty() {
            ensure!(
                !matches!(k, "title" | "year") && (k != "journal" || kind != "Journal Article"),
                "Missing {k}"
            );
            continue;
        }
        match k {
            "year" => ensure!(year(&val), "Expected four-digit year"),
            "doi" => val = valid_doi(&val)?,
            "pages" => val = pages().replace_all(&val, "$1-$2").into_owned(),
            "issn" => {
                ensure!(issn(&val), "Invalid ISSN");
                val = format!("{}-{}", &val[..4], val[val.len() - 4..].to_uppercase())
            }
            "url" => {
                let c = re!(r"(?i)^https?://([^/?#@\\\s:]+)(?::[0-9]+)?(?:[/?#][^\\\s]*)?$")
                    .captures(&val)
                    .context("Expected an HTTP(S) URL without credentials")?;
                if matches!(c[1].to_ascii_lowercase().as_str(), "doi.org" | "dx.doi.org") {
                    let d = valid_doi(&val)?;
                    ensure!(
                        result["doi"] == "" || result["doi"] == d,
                        "DOI and URL disagree"
                    );
                    result["doi"] = json!(d)
                }
            }
            _ => (),
        }
        result[k] = json!(val)
    }
    let mut names = vec![];
    for v in v["authors"].as_array().context("Missing authors")? {
        let a = text(v, "authors")?;
        ensure!(
            !a.is_empty() && !a.contains(';') && !a.starts_with(','),
            "Invalid author"
        );
        names.push(if let Some((family, given)) = a.split_once(',') {
            format!("{}, {}", family.trim(), given.trim())
                .trim()
                .to_owned()
        } else {
            ensure!(!a.contains(' '), "Use Family, Given for each author");
            a
        })
    }
    ensure!(!names.is_empty(), "Empty author list");
    result["authors"] = json!(names);
    Ok(result)
}
pub fn crossref(w: &V, wanted: &str) -> Result<V> {
    ensure!(
        valid_doi(s(&w["DOI"]))? == wanted && w["type"] == "journal-article",
        "Crossref DOI mismatch or not a journal article"
    );
    let first = |k: &str| -> Result<String> {
        let t = w[k][0].as_str().context("Missing Crossref title")?;
        let t = re!(r"</?(?:[a-zA-Z0-9]+:)?[a-zA-Z][\w.-]*(?:\s+[^<>]*)?/?>").replace_all(t, "");
        Ok(clean(&html_escape::decode_html_entities(&t)))
    };
    let y = ["published-print", "published-online", "published", "issued"]
        .iter()
        .filter_map(|k| text(&w[*k]["date-parts"][0][0], "year").ok())
        .find(|x| year(x))
        .context("Missing publication year")?;
    let mut authors = vec![];
    for a in w["author"].as_array().context("Missing Crossref authors")? {
        let f = text(&a["family"], "family")?;
        let g = text(&a["given"], "given")?;
        let suffix = text(&a["suffix"], "suffix")?;
        if f.is_empty() {
            authors.push(format!("{},", text(&a["name"], "name")?))
        } else {
            let mut name = format!("{f},");
            if !g.is_empty() {
                name.push_str(&format!(" {g}"))
            }
            if !suffix.is_empty() {
                name.push_str(&format!(", {suffix}"))
            }
            authors.push(name)
        }
    }
    let number = w["ISSN"]
        .as_array()
        .into_iter()
        .flatten()
        .map(s)
        .find(|t| issn(t));
    let page = if w["page"].is_null() || w["page"] == "" {
        &w["article-number"]
    } else {
        &w["page"]
    };
    validate(
        &json!({"title":first("title")?,"journal":first("container-title")?,"authors":authors,"year":y,"doi":wanted,"volume":w["volume"],"issue":w["issue"],"pages":page,"url":w["URL"],"issn":number}),
    )
}
pub fn fetch(d: &str) -> Result<V> {
    let r = crate::sources::fetch(d)?;
    ensure!(
        r["needs_review"] != true,
        "External candidate needs verification. Inspect lookup_metadata before importing"
    );
    Ok(r)
}
pub fn request(url: &str) -> Result<V> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    static CLIENT: std::sync::LazyLock<ureq::Agent> = std::sync::LazyLock::new(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .max_redirects(0)
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .http_status_as_error(false)
            .build()
            .new_agent()
    });
    let mut reply = CLIENT
        .get(url)
        .header("Accept", "application/json")
        .header(
            "User-Agent",
            concat!("EndNoteBridge/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .context("Crossref request failed")?;
    if !reply.status().is_success() {
        bail!(
            "HTTP {} {}",
            reply.status().as_u16(),
            reply
                .headers()
                .get("Retry-After")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
        )
    }
    let response: V = serde_json::from_slice(
        &reply
            .body_mut()
            .with_config()
            .limit(12 * 1024 * 1024)
            .read_to_vec()?,
    )?;
    Ok(response)
}
type Tags = HashMap<String, Vec<String>>;
fn article(t: &Tags) -> Result<V> {
    let get = |keys: &[&str], one: bool| -> Result<&str> {
        let mut vals = keys
            .iter()
            .filter_map(|k| t.get(*k))
            .flatten()
            .map(String::as_str)
            .filter(|x| !x.is_empty());
        let v = vals.next().unwrap_or("");
        ensure!(!one || vals.all(|x| x == v), "Conflicting RIS {}", keys[0]);
        Ok(v)
    };
    ensure!(
        get(&["TY"], true)?.eq_ignore_ascii_case("JOUR"),
        "Only JOUR is supported"
    );
    let mut date = get(&["PY"], true)?;
    if date.is_empty() {
        date = get(&["Y1", "DA"], false)?
    }
    let y = re!(r"^([0-9]{4})(?:[/.-].*)?$")
        .captures(date)
        .context("Invalid publication year")?;
    let a = get(&["SP"], true)?;
    let b = get(&["EP"], true)?;
    ensure!(b.is_empty() || !a.is_empty(), "Missing start page");
    let p = if b.is_empty() || a == b {
        a.into()
    } else {
        format!("{a}-{b}")
    };
    let url = t
        .get("UR")
        .into_iter()
        .flatten()
        .find(|v| re!(r"(?i)^https?://").is_match(v));
    validate(
        &json!({"title":get(&["TI","T1"],true)?,"authors":t.get("AU").or(t.get("A1")),"year":&y[1],"journal":get(&["T2","JF","JO","J2","JA"],false)?,"doi":get(&["DO"],true)?,"volume":get(&["VL"],true)?,"issue":get(&["IS","M1"],false)?,"pages":p,"url":url,"issn":get(&["SN"],false)?}),
    )
}
pub fn ris(p: &Path) -> Result<Vec<V>> {
    const MAX: u64 = 64 * 1024 * 1024;
    let mut data = String::new();
    File::open(p)?.take(MAX + 1).read_to_string(&mut data)?;
    ensure!(data.len() as u64 <= MAX, "RIS exceeds 64 MiB");
    let mut tags = Tags::new();
    let mut last = String::new();
    let mut out = vec![];
    for (i, line) in data
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .enumerate()
    {
        ensure!(!controls(line), "Control character on RIS line {}", i + 1);
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with(' ') && !last.is_empty() {
            tags.get_mut(&last)
                .unwrap()
                .last_mut()
                .unwrap()
                .push_str(&format!(" {}", line.trim()));
            continue;
        }
        let c = re!(r"^([A-Z][A-Z0-9]) {1,2}- *(.*)$")
            .captures(line)
            .with_context(|| format!("Invalid RIS line {}", i + 1))?;
        let k = &c[1];
        let v = c[2].trim();
        ensure!((k == "TY") == tags.is_empty(), "Missing TY or ER");
        if k == "ER" {
            ensure!(v.is_empty(), "Nonempty ER");
            out.push(article(&tags)?);
            tags.clear();
            last.clear()
        } else {
            last = k.into();
            tags.entry(k.into()).or_default().push(v.into())
        }
    }
    ensure!(
        tags.is_empty() && !out.is_empty(),
        "Empty or incomplete RIS"
    );
    Ok(out)
}
pub fn encode(rows: &[V], route: &str) -> Result<Vec<u8>> {
    ensure!(
        !rows.is_empty() && matches!(route, "ris" | "enw"),
        "Invalid import batch"
    );
    let mut lines = vec![];
    let tagged = route == "enw";
    for r in rows {
        let r = validate(r)?;
        ensure!(
            tagged || r["reference_type"].is_null(),
            "Use ENW for non-journal records"
        );
        lines.push(if tagged {
            format!(
                "%0 {}",
                r["reference_type"].as_str().unwrap_or("Journal Article")
            )
        } else {
            "TY  - JOUR".into()
        });
        for name in r["authors"].as_array().unwrap() {
            lines.push(format!(
                "{}{}",
                if tagged { "%A " } else { "AU  - " },
                s(name)
            ))
        }
        let pairs = if tagged {
            [
                ("D", "year"),
                ("T", "title"),
                ("J", "journal"),
                ("V", "volume"),
                ("N", "issue"),
                ("P", "pages"),
                ("R", "doi"),
                ("@", "issn"),
                ("U", "url"),
            ]
        } else {
            [
                ("TI", "title"),
                ("T2", "journal"),
                ("PY", "year"),
                ("VL", "volume"),
                ("IS", "issue"),
                ("SP", "pages"),
                ("DO", "doi"),
                ("UR", "url"),
                ("SN", "issn"),
            ]
        };
        for (tag, k) in pairs {
            let v = s(&r[k]);
            if v.is_empty() {
                continue;
            }
            if tagged {
                lines.push(format!("%{tag} {v}"))
            } else if k == "pages"
                && let Some(c) = pages().captures(v).filter(|c| &c[0] == v)
            {
                lines.push(format!("SP  - {}", &c[1]));
                lines.push(format!("EP  - {}", &c[2]))
            } else {
                lines.push(format!("{tag}  - {v}"))
            }
        }
        if !tagged {
            lines.push("ER  - ".into())
        }
        lines.push(String::new())
    }
    let data = (lines.join("\r\n") + "\r\n").into_bytes();
    common::validate_batch(&data, tagged, rows.len())?;
    Ok(data)
}
