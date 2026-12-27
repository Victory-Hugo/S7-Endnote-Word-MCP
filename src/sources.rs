//! Only normalized, public bibliographic identifiers can enter URLs.
use super::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use std::sync::{LazyLock, Mutex};
fn get(url: &str) -> Result<V> {
    static TIMES: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);
    let host = url.split('/').nth(2).context("Invalid endpoint")?;
    for attempt in 0..=3 {
        let at = {
            let mut times = TIMES
                .lock()
                .map_err(|_| anyhow!("Request queue unavailable"))?;
            let at = times
                .get(host)
                .copied()
                .unwrap_or_else(Instant::now)
                .max(Instant::now());
            times.insert(host.into(), at + Duration::from_millis(380));
            at
        };
        sleep(at.saturating_duration_since(Instant::now()));
        match metadata::request(url) {
            Ok(v) => return Ok(v),
            Err(e) => {
                let t = e.to_string();
                if attempt == 3 || t.starts_with("HTTP 4") && !t.starts_with("HTTP 429") {
                    return Err(e);
                }
                let delay = t
                    .split_whitespace()
                    .nth(2)
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(1 << attempt);
                if delay > 60 {
                    return Err(e);
                }
                sleep(Duration::from_secs(delay))
            }
        }
    }
    bail!("Request failed")
}
fn doi_path(d: &str) -> Result<String> {
    ensure!(
        !d.is_empty() && records::doi(d) == d && d.len() <= 255 && !d.contains(".."),
        "Invalid DOI"
    );
    const SAFE: percent_encoding::AsciiSet = NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'.')
        .remove(b'-')
        .remove(b'_');
    Ok(utf8_percent_encode(d, &SAFE).to_string())
}
fn fallback(v: &V, d: &str, source: &str) -> Result<V> {
    let data = if source == "DataCite" {
        let x = &v["data"]["attributes"];
        ensure!(records::doi(s(&x["doi"])) == d, "DataCite mismatch");
        let authors = array(&x["creators"])
            .iter()
            .map(|n| {
                if n["nameType"] == "Organizational" {
                    format!("{},", s(&n["name"]))
                } else {
                    s(&n["name"]).to_string()
                }
            })
            .collect::<Vec<_>>();
        json!({"title":x["titles"][0]["title"],"authors":authors,"journal":x["publisher"],"year":x["publicationYear"],"doi":d,"type":x["types"]["resourceTypeGeneral"]})
    } else {
        ensure!(records::doi(s(&v["doi"])) == d, "OpenAlex mismatch");
        let authors = array(&v["authorships"])
            .iter()
            .map(|n| {
                let name = s(&n["author"]["display_name"]);
                if re!(r"(?i)\b(consortium|group|collaboration|team)\b").is_match(name) {
                    format!("{name},")
                } else if let Some((given, family)) = name.rsplit_once(' ') {
                    format!("{family}, {given}")
                } else {
                    name.to_owned()
                }
            })
            .collect::<Vec<_>>();
        json!({"title":v["title"],"journal":v["primary_location"]["source"]["display_name"],"authors":authors,"year":v["publication_year"],"doi":d,"volume":v["biblio"]["volume"],"issue":v["biblio"]["issue"],"type":if v["type"]=="article"{json!("jour")}else{v["type"].clone()}})
    };
    let mut r = metadata::validate(&data)?;
    r["source"] = json!(source);
    r["needs_review"] = json!(true);
    Ok(r)
}
fn array(v: &V) -> &[V] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn lookup(d: &str) -> Result<V> {
    let path = doi_path(d)?;
    if let Ok(v) = get(&format!("https://api.crossref.org/works/{path}")) {
        let mut w = v["message"].clone();
        let kind = s(&w["type"]).to_owned();
        if kind == "posted-content" {
            w["type"] = json!("journal-article");
            if w["container-title"][0].is_null() {
                w["container-title"] =
                    json!([w["institution"][0]["name"].as_str().unwrap_or("Preprint")])
            }
        }
        if let Ok(mut r) = metadata::crossref(&w, d) {
            if kind == "posted-content" {
                r["reference_type"] = json!("Preprint")
            }
            r["source"] = json!("Crossref");
            return Ok(r);
        }
    }
    for (url, name) in [
        (
            format!("https://api.openalex.org/works/https://doi.org/{path}"),
            "OpenAlex",
        ),
        (format!("https://api.datacite.org/dois/{path}"), "DataCite"),
    ] {
        if let Ok(v) = get(&url)
            && let Ok(r) = fallback(&v, d, name)
        {
            return Ok(r);
        }
    }
    bail!("Metadata unavailable for {d}")
}
pub fn fetch(d: &str) -> Result<V> {
    let d = records::doi(d);
    doi_path(&d)?;
    let dir = native::state()?.join("public-metadata");
    fs::create_dir_all(&dir)?;
    let path = dir.join(ticket(&json!(d)));
    if let Ok(v) = json_read(&path)
        && v["doi"] == d
        && path
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|t| t.as_secs() < 30 * 86400)
    {
        return Ok(v);
    }
    let r = lookup(&d)?;
    let f = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer(&f, &r)?;
    f.persist(path)?;
    Ok(r)
}
pub fn public_id(id: &str) -> Result<V> {
    if !records::doi(id).is_empty() {
        return fetch(id);
    }
    ensure!(
        re!(r"^(?:PMC|PMID:)?[0-9]{1,12}$").is_match(id),
        "Use DOI, PMID or PMCID"
    );
    let q = if id.starts_with("PMC") {
        format!("PMC_ID:{id}")
    } else {
        format!("EXT_ID:{}%20AND%20SRC:MED", id.trim_start_matches("PMID:"))
    };
    let result = get(&format!(
        "https://www.ebi.ac.uk/europepmc/webservices/rest/search?query={q}&format=json&resultType=core"
    ))?;
    ensure!(
        result["hitCount"] == 1,
        "Ambiguous or missing PubMed record"
    );
    let r = &result["resultList"]["result"][0];
    ensure!(
        r["pmcid"] == id || r["pmid"] == id.trim_start_matches("PMID:"),
        "Public id mismatch"
    );
    let mut row = fetch(s(&r["doi"]))?;
    row["pmid"] = r["pmid"].clone();
    row["pmcid"] = r["pmcid"].clone();
    Ok(row)
}
pub fn batch(ids: &[String]) -> HashMap<String, V> {
    let queue = Mutex::new(ids.iter());
    let results = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        for _ in 0..ids.len().min(4) {
            scope.spawn(|| {
                loop {
                    let Some(d) = queue.lock().unwrap().next() else {
                        break;
                    };
                    let row = public_id(d).unwrap_or_else(|e| json!({"error":e.to_string()}));
                    results.lock().unwrap().insert(d.clone(), row);
                }
            });
        }
    });
    results.into_inner().unwrap()
}
