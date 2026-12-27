//! Durable per-library import jobs, shared with the 0.3.x installation.
use super::*;
use std::{collections::BTreeMap, os::unix::fs::DirBuilderExt};
fn norm(t: &str) -> String {
    fold(t)
        .replace(['–', '—', '‑', '‐'], "-")
        .replace('’', "'")
        .trim_end_matches([' ', '.'])
        .into()
}
fn keys(r: &V) -> Vec<String> {
    let mut k = vec![format!("t:{}", norm(s(&r["title"])))];
    if r["doi"] != "" {
        k.push(format!("d:{}", s(&r["doi"])))
    }
    k
}
fn surnames(r: &V) -> Vec<String> {
    r["authors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| norm(records::surname(s(a))))
        .collect()
}
pub fn summarize(wanted: &[V], rows: &[V], ids: &[u64], missing: &[usize]) -> Vec<V> {
    let mut index = HashMap::new();
    for r in rows {
        for k in keys(r) {
            index.entry(k).or_insert_with(Vec::new).push(r)
        }
    }
    wanted
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut v = json!({"index":i,"title":r["title"],"doi":r["doi"]});
            let mut candidates = BTreeMap::new();
            for k in keys(r) {
                for a in index.get(&k).into_iter().flatten() {
                    candidates.insert(id(a), *a);
                }
            }
            if candidates.is_empty() {
                v["state"] = json!("missing");
                return v;
            }
            if candidates.len() > 1 {
                v["state"] = json!("ambiguous");
                v["candidate_ids"] = json!(candidates.keys().collect::<Vec<_>>());
                return v;
            }
            let a = candidates.into_values().next().unwrap();
            let new = missing.contains(&i);
            let mut diffs = vec![];
            if a["doi"] != r["doi"] || r["doi"] == "" && !s(&a["raw_doi"]).is_empty() {
                diffs.push("doi")
            }
            for k in ["title", "year"] {
                if norm(s(&r[k])) != norm(s(&a[k])) {
                    diffs.push(k)
                }
            }
            if norm(records::surname(s(&r["authors"][0]))) != norm(s(&a["author"])) {
                diffs.push("author")
            }
            if new || r["doi"] == "" {
                if new && ids.contains(&id(a)) {
                    diffs.push("preexisting_id")
                }
                if norm(s(&r["journal"])) != norm(s(&a["journal"])) {
                    diffs.push("journal")
                }
                if surnames(r) != surnames(a) {
                    diffs.push("author_list")
                }
            }
            if diffs.is_empty() {
                v["state"] = json!(if new { "imported" } else { "existing" });
                for k in ["id", "year", "author", "journal"] {
                    v[k] = a[k].clone()
                }
                v["ref"] = json!(format!("#{}", id(a)))
            } else {
                v["state"] = json!("mismatch");
                v["candidate_ids"] = json!([a["id"]]);
                v["fields"] = json!(diffs)
            }
            v
        })
        .collect()
}
#[derive(Serialize, Deserialize, Default)]
struct Job {
    token: String,
    phase: String,
    library: PathBuf,
    root: PathBuf,
    source: Vec<V>,
    match_at_preview: Vec<V>,
    missing: Vec<usize>,
    route: String,
    #[serde(default)]
    before_ids: Vec<u64>,
    #[serde(default)]
    file_hash: String,
    #[serde(default)]
    delivery_checked: bool,
    #[serde(default)]
    transport: V,
    #[serde(default)]
    dialogs: V,
    #[serde(default)]
    observed: Vec<V>,
}
impl Job {
    fn batch(&self) -> Vec<V> {
        self.missing
            .iter()
            .map(|i| self.source[*i].clone())
            .collect()
    }
    fn payload(&self) -> PathBuf {
        self.root
            .join(format!("en-delivery-{}", self.token))
            .join(format!("batch.{}", self.route))
    }
    fn intact(&self) -> bool {
        let path = self.payload();
        !self.file_hash.is_empty()
            && !path.is_symlink()
            && !parent(&path).is_symlink()
            && path.is_file()
            && fs::read(&path).is_ok_and(|d| digest(d) == self.file_hash)
    }
    fn cleanup(&self) {
        if self.intact() {
            let path = self.payload();
            let _ = fs::remove_file(&path);
            let _ = fs::remove_dir(parent(&path));
        }
    }
}
pub struct Imports {
    root: PathBuf,
    lib: PathBuf,
    dir: PathBuf,
}
impl Imports {
    pub fn new(root: &Path, lib: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        let lib = lib.canonicalize()?;
        ensure!(
            root.is_dir() && lib.is_file() && ext(&lib) == "enl",
            "Import requires an .enl library and project directory"
        );
        let dir = native::state()?.join(
            &ticket(&json!(
                lib.to_string_lossy()
                    .as_ref()
                    .case_fold()
                    .collect::<String>()
            ))[..24],
        );
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        Ok(Self { root, lib, dir })
    }
    fn read(&self) -> Result<Vec<V>> {
        records::read(&self.lib, true, None)
    }
    fn path(&self, t: &str) -> Result<PathBuf> {
        ensure!(re!(r"^[a-f0-9]{32}$").is_match(t), "Invalid token");
        Ok(self.dir.join(format!("{t}.json")))
    }
    fn save(&self, j: &Job) -> Result<()> {
        let mut f = tempfile::NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(&mut f, j)?;
        f.as_file().sync_all()?;
        f.persist(self.path(&j.token)?)?;
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
    fn get(&self, t: &str) -> Result<Job> {
        let j: Job = serde_json::from_reader(File::open(self.path(t)?)?)?;
        ensure!(
            j.library == self.lib
                && j.token == t
                && matches!(j.route.as_str(), "ris" | "enw")
                && !j.source.is_empty()
                && j.source.len() == j.match_at_preview.len()
                && j.missing.iter().all(|i| *i < j.source.len()),
            "Invalid batch or library"
        );
        Ok(j)
    }
    fn pending(&self) -> Result<Vec<Job>> {
        let mut result = vec![];
        for file in fs::read_dir(&self.dir)? {
            let p = file?.path();
            if ext(&p) == "json" {
                let j = self.get(p.file_stem().unwrap().to_str().context("Bad filename")?)?;
                if j.phase == "pending" {
                    result.push(j)
                }
            }
        }
        Ok(result)
    }
    pub fn probe(&self) -> Result<V> {
        let rows = self.read()?;
        let mut report = native::desktop(&self.root, &self.lib, None)?;
        report["library"] = json!(self.lib);
        report["active_records"] = json!(rows.len());
        report["pending_tokens"] = json!(
            self.pending()?
                .into_iter()
                .map(|j| j.token)
                .collect::<Vec<_>>()
        );
        Ok(report)
    }
    pub fn preview(&self, pubs: &V, dois: &V, ris: Option<&Path>, route: &str) -> Result<V> {
        ensure!(matches!(route, "ris" | "enw"), "Choose ris or enw");
        ensure!(
            (pubs.is_null() || pubs.is_array()) && (dois.is_null() || dois.is_array()),
            "Expected publications and dois arrays"
        );
        let rows = self.read()?;
        let lookup = records::Lookup::new(&rows);
        let mut articles = pubs
            .as_array()
            .into_iter()
            .flatten()
            .map(metadata::validate)
            .collect::<Result<Vec<_>>>()?;
        if let Some(p) = ris {
            let p = p.canonicalize()?;
            ensure!(
                ext(&p) == "ris" && p.starts_with(&self.root),
                "Choose RIS in project"
            );
            articles.extend(metadata::ris(&p)?)
        }
        let mut seen = HashSet::new();
        for key in dois.as_array().into_iter().flatten() {
            let d = records::doi(s(key));
            ensure!(!d.is_empty(), "Invalid DOI");
            if !seen.insert(d.clone()) {
                continue;
            }
            let matches = lookup.by_doi(&d);
            ensure!(matches.len() <= 1, "Ambiguous DOI {d}");
            if let Some(r) = matches.first().filter(|r| {
                ["title", "author", "year", "journal"]
                    .iter()
                    .all(|k| !s(&r[*k]).is_empty())
            }) {
                articles.push(metadata::validate(r)?)
            } else {
                articles.push(metadata::fetch(&d)?)
            }
        }
        ensure!(
            !articles.is_empty(),
            "Provide DOI, RIS or publication metadata"
        );
        let mut wanted: Vec<V> = vec![];
        let mut prior: HashMap<String, usize> = HashMap::new();
        for r in articles {
            let mut duplicate = false;
            for k in keys(&r) {
                if let Some(&i) = prior.get(&k) {
                    ensure!(wanted[i] == r, "Conflicting DOI or title within batch");
                    duplicate = true
                }
            }
            if !duplicate {
                for k in keys(&r) {
                    prior.insert(k, wanted.len());
                }
                wanted.push(r)
            }
        }
        let matches = summarize(&wanted, &rows, &[], &[]);
        let missing = matches
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (r["state"] == "missing").then_some(i))
            .collect::<Vec<_>>();
        let existing = matches.iter().filter(|r| r["state"] == "existing").count();
        let j = Job {
            token: random()?,
            phase: "preview".into(),
            library: self.lib.clone(),
            root: self.root.clone(),
            source: wanted,
            match_at_preview: matches,
            missing,
            route: route.into(),
            ..Job::default()
        };
        let mut result = json!({"status":"preview","library":self.lib,"route":route,"records":j.match_at_preview,"to_import":j.batch(),"existing":existing,"missing":j.missing.len()});
        if existing + j.missing.len() != j.source.len() {
            result["status"] = json!("conflict");
            result["error"] = json!("发现文献冲突，未发送。");
            return Ok(result);
        }
        self.save(&j)?;
        result["token"] = json!(j.token);
        Ok(result)
    }
    fn reconcile(&self, j: &mut Job, timeout: u64) -> Result<V> {
        j.delivery_checked |= j.phase == "verified"; // Also supports verified jobs from previous versions.
        let deadline = Instant::now() + Duration::from_millis(timeout);
        let mut last = None;
        let error = loop {
            let mut error = "目标库尚未核实全部记录。请复查，勿重发。".to_string();
            match self.read() {
                Ok(rows) => {
                    let obs = summarize(&j.source, &rows, &j.before_ids, &j.missing);
                    // EndNote may open the delivery file asynchronously. Never attest a
                    // changed batch on the strength of matching library identities alone.
                    if j.phase == "pending"
                        && !j.delivery_checked
                        && !j.missing.is_empty()
                        && !j.intact()
                    {
                        j.observed = obs;
                        break "投递文件已变化或缺失，请人工核对目标库，勿重发。".to_owned();
                    }
                    let mut good = obs
                        .iter()
                        .all(|r| matches!(s(&r["state"]), "existing" | "imported"));
                    if obs.iter().enumerate().any(|(i, r)| {
                        r["state"] == "existing" && r["id"] != j.match_at_preview[i]["id"]
                    }) {
                        good = false;
                        error = "已有记录号发生变化。".into()
                    }
                    if !good
                        && obs == j.observed
                        && obs.iter().all(|r| r["state"] != "missing")
                        && obs.iter().any(|r| r["state"] == "mismatch")
                    {
                        break error;
                    }
                    j.observed = obs;
                    if good && (j.missing.is_empty() || last.as_ref() == Some(&j.observed)) {
                        j.phase = "verified".into();
                        self.save(j)?;
                        j.cleanup();
                        return Ok(
                            json!({"status":"verified","verified":true,"library":j.library,"token":j.token,"imported":j.missing.len(),"reused":j.source.len()-j.missing.len(),"records":j.observed,"refs":j.observed.iter().map(|r|&r["ref"]).collect::<Vec<_>>(),"transport":j.transport,"dialogs":j.dialogs}),
                        );
                    }
                    last = good.then(|| j.observed.clone())
                }
                Err(e) => {
                    error = e.to_string();
                    last = None
                }
            }
            let remain = deadline.saturating_duration_since(Instant::now());
            if remain.is_zero() {
                break error;
            }
            sleep(remain.min(Duration::from_secs(1)))
        };
        j.phase = "pending".into();
        self.save(j)?;
        Ok(
            json!({"status":"unverified","verified":false,"library":j.library,"token":j.token,"records":j.observed,"transport":j.transport,"dialogs":j.dialogs,"error":error,"next_action":"verify_import"}),
        )
    }
    pub fn action(&self, action: &str, t: &str) -> Result<V> {
        let _lock = native::lock(&self.dir.join("lock"))?;
        let mut j = self.get(t)?;
        match action {
            "dialogs" => {
                ensure!(j.phase == "pending", "Not pending");
                native::monitor(&self.root, &self.lib, &j.transport, &j.route, true)
            }
            "verify" => {
                ensure!(
                    matches!(j.phase.as_str(), "pending" | "verified"),
                    "Batch not sent"
                );
                self.reconcile(&mut j, 3000)
            }
            "release" => {
                ensure!(j.phase == "pending", "Not pending");
                let report = self.reconcile(&mut j, 1500)?;
                if report["verified"] == true {
                    return Ok(report);
                }
                j.phase = "released".into();
                self.save(&j)?;
                j.cleanup();
                Ok(
                    json!({"status":"released","token":t,"records":report["records"],"action":"请重新预览"}),
                )
            }
            "import" => self.execute(&mut j),
            _ => bail!("Unsupported import action"),
        }
    }
    fn execute(&self, j: &mut Job) -> Result<V> {
        let _desktop = native::desktop_lock()?;
        self.dispatch(
            j,
            |file| native::desktop(&self.root, &self.lib, file),
            |report, route| native::monitor(&self.root, &self.lib, report, route, false),
            45000,
        )
    }
    fn dispatch(
        &self,
        j: &mut Job,
        mut desktop: impl FnMut(Option<native::Delivery<'_>>) -> Result<V>,
        monitor: impl FnOnce(&V, &str) -> Result<V>,
        mut timeout: u64,
    ) -> Result<V> {
        if matches!(j.phase.as_str(), "pending" | "verified") {
            return self.reconcile(j, timeout.min(3000));
        }
        ensure!(
            j.phase == "preview" && j.root == self.root,
            "Expired preview"
        );
        if j.missing.is_empty() {
            return self.reconcile(j, 0);
        }
        let batch = j.batch();
        let keyset = batch.iter().flat_map(keys).collect::<HashSet<_>>();
        for past in self.pending()? {
            ensure!(
                !past
                    .batch()
                    .iter()
                    .flat_map(keys)
                    .any(|k| keyset.contains(&k)),
                "Pending batch. Use verify_import {}",
                past.token
            )
        }
        let report = desktop(None)?;
        ensure!(report["ok"] == true, "未发送。{}", report["error"]);
        let rows = self.read()?;
        ensure!(
            summarize(&j.source, &rows, &[], &[]) == j.match_at_preview,
            "Library changed. Preview again"
        );
        let data = metadata::encode(&batch, &j.route)?;
        let path = j.payload();
        fs::DirBuilder::new().mode(0o700).create(parent(&path))?;
        {
            let mut f = File::create_new(&path)?;
            f.write_all(&data)?;
            f.sync_all()?;
        }
        j.phase = "pending".into();
        j.before_ids = rows.iter().map(id).collect();
        j.file_hash = digest(&data);
        self.save(j)?; // Durable intent must precede any dispatch.
        j.transport = desktop(Some(native::Delivery {
            path: &path,
            sha256: &j.file_hash,
            records: batch.len(),
        }))
        .unwrap_or_else(|e| json!({"ok":false,"error":e.to_string(),"dispatched":null}));
        if j.transport["dispatched"] == false {
            j.phase = "unsent".into();
            self.save(j)?;
            j.cleanup();
            return Ok(
                json!({"status":"not_sent","verified":false,"token":j.token,"transport":j.transport}),
            );
        }
        self.save(j)?;
        if j.transport["ok"] == true
            && j.transport["dispatched"] == true
            && j.transport["endnote_created"].is_string()
        {
            sleep(Duration::from_millis(600));
            let ready = self.read().is_ok_and(|rows| {
                summarize(&j.source, &rows, &j.before_ids, &j.missing)
                    .iter()
                    .all(|r| r["state"] != "missing")
            });
            j.dialogs = if ready {
                json!({"ok":true,"events":[],"reason":"No outstanding import"})
            } else {
                monitor(&j.transport, &j.route)
                    .unwrap_or_else(|e| json!({"ok":false,"error":e.to_string()}))
            };
            self.save(j)?;
            if j.dialogs["ok"] != true {
                timeout = timeout.min(4000)
            }
        }
        self.reconcile(j, timeout)
    }
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;
