//! SQLite never opens live EndNote files. Read a stable private snapshot, including WAL.
use super::*;
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use std::{cell::OnceCell, os::unix::fs::MetadataExt};

pub fn doi(raw: &str) -> String {
    if raw.starts_with("10.") && raw.is_ascii() && re!(r"^10\.[0-9]{4,9}/[!-~]+$").is_match(raw) {
        return raw.to_ascii_lowercase();
    }
    let raw = clean(raw);
    let mut t = re!(r"(?i)^doi\s*:\s*").replace(&raw, "");
    if let Some(m) = re!(r"(?i)^(?:https?://)?(?:dx\.)?doi\.org/").find(&t) {
        t = percent_encoding::percent_decode_str(t[m.end()..].split(['?', '#']).next().unwrap())
            .decode_utf8_lossy()
            .into_owned()
            .into();
    }
    if re!(r"^10\.[0-9]{4,9}/[^\s\x00-\x1f\x7f]+$").is_match(&t) {
        t.to_lowercase()
    } else {
        String::new()
    }
}
fn exact(t: &str) -> String {
    if t.is_ascii() {
        let mut out = clean(t);
        out.make_ascii_lowercase();
        return out;
    }
    clean(t).nfc().case_fold().collect()
}
pub fn names(t: &str) -> Vec<String> {
    t.split(['\r', '\n'])
        .map(clean)
        .filter(|s| !s.is_empty())
        .collect()
}
pub fn surname(t: &str) -> &str {
    t.split_once(',')
        .map(|p| p.0.trim())
        .unwrap_or_else(|| t.split_whitespace().next_back().unwrap_or(""))
}
fn row(num: &str, authors: &str, year: &str, title: &str, d: &str, journal: &str) -> Result<V> {
    let number = num
        .trim()
        .parse::<u64>()
        .context("Invalid EndNote rec-number")?;
    ensure!(
        number > 0 && num.trim().bytes().all(|b| b.is_ascii_digit()),
        "Invalid record number"
    );
    let first = clean(
        authors
            .split(['\r', '\n'])
            .find(|t| !t.trim().is_empty())
            .unwrap_or(""),
    );
    Ok(
        json!({"id":number,"author":surname(&first),"year":clean(year),"title":clean(title),"doi":doi(d),"journal":clean(journal)}),
    )
}
fn xml(path: &Path, detail: Option<u64>) -> Result<Vec<V>> {
    let data = fs::read(path)?;
    let data = if data.starts_with(&[255, 254]) || data.starts_with(&[254, 255]) {
        ensure!(data.len() % 2 == 0, "Invalid UTF-16");
        String::from_utf16(
            &data[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|x| {
                    if data[0] == 255 {
                        u16::from_le_bytes([x[0], x[1]])
                    } else {
                        u16::from_be_bytes([x[0], x[1]])
                    }
                })
                .collect::<Vec<_>>(),
        )?
    } else {
        String::from_utf8(data)?
    };
    ensure!(!data.contains("<!ENTITY"), "XML entities not allowed");
    let doc = Document::parse_with_options(
        &data,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )?;
    let mut result = Vec::new();
    let mut found = false;
    for group in doc
        .descendants()
        .filter(|n| n.tag_name().name() == "records")
    {
        found = true;
        for n in group.children().filter(|n| n.tag_name().name() == "record") {
            let get = |k| field(n, k);
            let list = |k: &str, tag: &str| {
                child(n, k)
                    .into_iter()
                    .flat_map(|a| a.children())
                    .filter(|x| x.tag_name().name() == tag)
                    .map(|x| clean(&texts(x)))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            };
            let authors = list("contributors/authors", "author");
            let mut journal = get("titles/secondary-title");
            if journal.is_empty() {
                journal = get("periodical/full-title")
            }
            let mut r = row(
                &get("rec-number"),
                &authors.join("\n"),
                &get("dates/year"),
                &get("titles/title"),
                &get("electronic-resource-num"),
                &journal,
            )?;
            if let Some(i) = detail {
                if i != id(&r) {
                    continue;
                }
                r["authors"] = json!(authors);
                r["keywords"] = json!(list("keywords", "keyword"));
                for (k, tag) in [
                    ("abstract", "abstract"),
                    ("volume", "volume"),
                    ("issue", "number"),
                    ("pages", "pages"),
                ] {
                    r[k] = json!(clean(&get(tag)))
                }
            }
            result.push(r)
        }
    }
    ensure!(found, "Missing EndNote records");
    Ok(result)
}
fn db(p: &Path) -> Result<PathBuf> {
    ensure!(p.is_file(), "EndNote library not found: {}", p.display());
    match ext(p).as_str() {
        "xml" | "eni" => Ok(p.to_owned()),
        "enl" => {
            for suffix in ["Data", "data", "DATA"] {
                let q = p.with_extension(suffix).join("sdb/sdb.eni");
                if q.is_file() {
                    return Ok(q);
                }
            }
            let mut head = [0; 16];
            ensure!(
                File::open(p)?.read(&mut head)? == 16 && head == *b"SQLite format 3\0",
                "Missing .Data/sdb/sdb.eni"
            );
            Ok(p.to_owned())
        }
        _ => bail!("Choose .enl, .eni or .xml"),
    }
}
type Stamp = Option<(u64, u64, i64, i64, i64, i64)>;
fn stamp(p: &Path) -> Result<Stamp> {
    match fs::metadata(p) {
        Ok(m) => Ok(Some((
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn files(p: &Path) -> [PathBuf; 3] {
    ["", "-wal", "-journal"].map(|tail| {
        let mut v = p.as_os_str().to_owned();
        v.push(tail);
        v.into()
    })
}
fn stamps(paths: &[PathBuf]) -> Result<Vec<Stamp>> {
    paths.iter().map(|p| stamp(p)).collect()
}
fn snapshot(p: &Path, dir: &Path) -> Result<PathBuf> {
    let paths = files(p);
    let dest = dir.join("snapshot.db");
    let wal = dir.join("snapshot.db-wal");
    for attempt in 0..3 {
        if attempt > 0 {
            sleep(Duration::from_millis(100))
        }
        let before = stamps(&paths)?;
        ensure!(before[0].is_some(), "Database missing");
        let copy = || -> Result<bool> {
            if before[2].is_some_and(|v| v.1 > 0) {
                let mut b = [0; 8];
                let n = File::open(&paths[2])?.read(&mut b)?;
                if b[..n].iter().any(|v| *v != 0) {
                    return Ok(false);
                }
            }
            fs::copy(p, &dest)?;
            if before[1].is_some_and(|v| v.1 > 0) {
                let len = fs::copy(&paths[1], &wal)?;
                let mut head = [0; 32];
                if len < 32 {
                    return Ok(false);
                }
                File::open(&wal)?.read_exact(&mut head)?;
                let size = u32::from_be_bytes(head[8..12].try_into()?);
                if !matches!(&head[..4], b"\x37\x7f\x06\x82" | b"\x37\x7f\x06\x83")
                    || !size.is_power_of_two()
                    || !(512..=65536).contains(&size)
                    || !(len - 32).is_multiple_of(u64::from(size) + 24)
                {
                    return Ok(false);
                }
            } else if wal.exists() {
                fs::remove_file(&wal)?
            }
            Ok(before == stamps(&paths)?)
        };
        match copy() {
            Ok(true) => return Ok(dest),
            Err(e)
                if !e
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Err(e);
            }
            _ => (),
        }
    }
    bail!("EndNote 正在写入或事务日志不完整，请稍后重试")
}
pub fn read(p: &Path, import: bool, detail: Option<u64>) -> Result<Vec<V>> {
    let source = db(p)?;
    if import {
        ensure!(
            ext(p) == "enl" && source != p,
            "入库需要 .enl 和对应的 .Data 目录"
        )
    }
    if ext(p) == "xml" {
        return checked(xml(p, detail)?);
    }
    let tmp = tempfile::tempdir()?;
    read_snapshot(&snapshot(&source, tmp.path())?, import, detail)
}
fn read_snapshot(path: &Path, import: bool, detail: Option<u64>) -> Result<Vec<V>> {
    let con = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    con.execute_batch("PRAGMA query_only=ON;PRAGMA trusted_schema=OFF;")?;
    ensure!(
        con.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='refs'",
            [],
            |r| r.get::<_, i64>(0)
        )? == 1,
        "Missing refs"
    );
    let columns = con
        .prepare("PRAGMA table_info(refs)")?
        .query_map([], |r| r.get::<_, String>(1).map(|x| x.to_lowercase()))?
        .collect::<Result<HashSet<_>, _>>()?;
    let dbid = if import {
        con.query_row(
            "SELECT cast(value as text) FROM misc WHERE code=14 AND subcode=0",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .filter(|v| re!(r"^[A-Za-z0-9_-]{10,80}$").is_match(v))
    } else {
        None
    };
    let mut keys = vec![
        "id",
        "author",
        "year",
        "title",
        "electronic_resource_number",
        "secondary_title",
    ];
    ensure!(
        columns.contains("trash_state")
            && keys[..if import { 6 } else { 4 }]
                .iter()
                .all(|k| columns.contains(*k)),
        "Missing EndNote columns"
    );
    if detail.is_some() || import {
        keys.extend([
            "abstract",
            "keywords",
            "volume",
            "number",
            "pages",
            "record_last_updated",
            "reference_type",
        ])
    }
    let cols = keys
        .iter()
        .map(|k| {
            if columns.contains(*k) {
                format!("\"{k}\"")
            } else {
                "NULL".into()
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT {cols} FROM refs NOT INDEXED WHERE trash_state COLLATE BINARY=0{}",
        if detail.is_some() { " AND id=?1" } else { "" }
    );
    let mut stmt = con.prepare(&sql)?;
    let mut query = stmt.query(rusqlite::params_from_iter(detail))?;
    let mut rows = Vec::new();
    while let Some(r) = query.next()? {
        use std::borrow::Cow;
        let get = |i| -> Result<Cow<'_, str>> {
            Ok(match r.get_ref(i)? {
                ValueRef::Null => Cow::Borrowed(""),
                ValueRef::Integer(n) => Cow::Owned(n.to_string()),
                ValueRef::Real(f) => Cow::Owned(f.to_string()),
                other => Cow::Borrowed(other.as_str()?),
            })
        };
        let a = get(1)?;
        let d = get(4)?;
        let mut v = row(&get(0)?, &a, &get(2)?, &get(3)?, &d, &get(5)?)?;
        if import || detail.is_some() {
            v["authors"] = json!(names(&a));
        }
        if import {
            v["raw_doi"] = json!(clean(&d));
            v["db"] = json!(dbid);
            v["updated"] = json!(get(11)?.as_ref());
            v["type_id"] = json!(get(12)?.as_ref());
            for (key, i) in [("volume", 8), ("issue", 9), ("pages", 10)] {
                v[key] = json!(clean(&get(i)?))
            }
        }
        if detail.is_some() {
            v["keywords"] = json!(names(&get(7)?));
            for (key, i) in [("abstract", 6), ("volume", 8), ("issue", 9), ("pages", 10)] {
                v[key] = json!(clean(&get(i)?))
            }
        }
        rows.push(v)
    }
    checked(rows)
}
fn checked(mut rows: Vec<V>) -> Result<Vec<V>> {
    rows.sort_unstable_by_key(id);
    ensure!(
        !rows.windows(2).any(|w| id(&w[0]) == id(&w[1])),
        "Duplicate EndNote record numbers"
    );
    Ok(rows)
}
pub fn load(p: &Path) -> Result<Vec<V>> {
    read(p, false, None)
}
pub struct Lookup<'a> {
    pub rows: &'a [V],
    doi: OnceCell<HashMap<&'a str, Vec<&'a V>>>,
    titles: OnceCell<HashMap<String, Vec<&'a V>>>,
}
impl<'a> Lookup<'a> {
    pub fn new(rows: &'a [V]) -> Self {
        Self {
            rows,
            doi: OnceCell::new(),
            titles: OnceCell::new(),
        }
    }
    pub fn by_id(&self, n: u64) -> Option<&'a V> {
        self.rows
            .binary_search_by_key(&n, id)
            .ok()
            .map(|i| &self.rows[i])
    }
    pub fn by_doi(&self, d: &str) -> &[&'a V] {
        self.doi
            .get_or_init(|| {
                let mut out = HashMap::new();
                for r in self.rows {
                    let k = s(&r["doi"]);
                    if !k.is_empty() {
                        out.entry(k).or_insert_with(Vec::new).push(r)
                    }
                }
                out
            })
            .get(d)
            .map_or(&[], Vec::as_slice)
    }
    pub fn resolve(&self, key: &str) -> Result<&'a V> {
        let q = key.trim();
        ensure!(!q.is_empty(), "Missing reference");
        if re!(r"^#[0-9]+$").is_match(q) {
            return self
                .by_id(q[1..].parse()?)
                .context(format!("Record {q} not found"));
        }
        let d = doi(q);
        let hits = if !d.is_empty() {
            self.by_doi(&d)
        } else {
            self.titles
                .get_or_init(|| {
                    let mut out = HashMap::new();
                    for r in self.rows {
                        out.entry(if s(&r["title"]).is_ascii() {
                            s(&r["title"]).to_ascii_lowercase()
                        } else {
                            exact(s(&r["title"]))
                        })
                        .or_insert_with(Vec::new)
                        .push(r)
                    }
                    out
                })
                .get(&exact(q))
                .map_or(&[][..], Vec::as_slice)
        };
        ensure!(!hits.is_empty(), "No exact match for {key}");
        ensure!(
            hits.len() == 1,
            "Ambiguous reference {key}, candidate IDs {:?}",
            hits.iter().take(10).map(|r| id(r)).collect::<Vec<_>>()
        );
        Ok(hits[0])
    }
}
#[derive(Default)]
pub struct Search {
    version: Option<(PathBuf, Vec<Stamp>)>,
    fingerprint: Option<[u8; 32]>,
    rows: Vec<V>,
    texts: Vec<Option<String>>,
}
impl Search {
    /// A fresh stable copy is mandatory even on a hit. Hash both files with their
    /// lengths before SQLite touches either. Keep only one parsed snapshot.
    pub fn fresh(&mut self, p: &Path) -> Result<&[V]> {
        let tmp = tempfile::tempdir()?;
        let xml = ext(p) == "xml";
        let copy = if xml {
            p.to_owned()
        } else {
            snapshot(&db(p)?, tmp.path())?
        };
        let fingerprint = if xml {
            None
        } else {
            let mut hash = Sha256::new();
            for f in files(&copy).iter().take(2) {
                if f.try_exists()? {
                    let mut file = File::open(f)?;
                    hash.update(file.metadata()?.len().to_le_bytes());
                    std::io::copy(&mut file, &mut hash)?;
                }
            }
            Some(hash.finalize().into())
        };
        if xml || self.fingerprint != fingerprint {
            self.rows = if xml {
                load(p)?
            } else {
                read_snapshot(&copy, false, None)?
            };
            self.fingerprint = fingerprint;
            self.texts = vec![None; self.rows.len()];
            self.version = None;
        }
        Ok(&self.rows)
    }
    pub fn query(&mut self, p: &Path, q: &str, limit: usize) -> Result<(usize, Vec<&V>)> {
        ensure!(limit > 0, "limit must be positive");
        let version = || -> Result<_> {
            let source = db(p)?;
            let mut paths = files(&source).to_vec();
            paths.push(p.to_owned());
            Ok((source, stamps(&paths)?))
        };
        let v = version()?;
        if self.version.as_ref() != Some(&v) {
            self.version = None;
            self.fresh(p)?;
            if v == version()? {
                self.version = Some(v)
            }
        }
        let q = exact(q);
        let count = self.rows.len();
        if re!(r"^#[0-9]+$").is_match(&q) {
            return Ok((
                count,
                Lookup::new(&self.rows)
                    .by_id(q[1..].parse()?)
                    .into_iter()
                    .collect(),
            ));
        }
        let d = doi(&q);
        let words = if d.is_empty() { &q } else { &d }
            .split_whitespace()
            .collect::<Vec<_>>();
        let mut found = vec![];
        for (row, t) in self.rows.iter().zip(&mut self.texts) {
            if words.is_empty() || {
                let text = t.get_or_insert_with(|| {
                    exact(
                        &["author", "year", "title", "doi", "journal"]
                            .map(|k| s(&row[k]))
                            .join(" "),
                    )
                });
                words.iter().all(|w| text.contains(w))
            } {
                found.push(row);
                if found.len() == limit {
                    break;
                }
            }
        }
        Ok((count, found))
    }
}
