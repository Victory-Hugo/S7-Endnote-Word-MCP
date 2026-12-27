//! WSL to Windows. Never pass the original manuscript to a formatter.
use super::*;
use std::os::unix::fs::DirBuilderExt;
use std::process::Command;
use wait_timeout::ChildExt;
pub fn state() -> Result<PathBuf> {
    let dir = std::env::var_os("XDG_STATE_HOME")
        .filter(|x| !x.is_empty())
        .map(PathBuf::from)
        .unwrap_or(PathBuf::from(std::env::var("HOME")?).join(".local/state"))
        .join("endnote-bridge");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    Ok(dir)
}
pub fn lock(p: &Path) -> Result<File> {
    let file = File::options()
        .create(true)
        .append(true)
        .read(true)
        .open(p)?;
    file.try_lock()
        .map_err(|e| anyhow!("EndNote Bridge 正忙，请稍后重试。{e}"))?;
    Ok(file)
}
pub fn desktop_lock() -> Result<File> {
    lock(&state()?.join("desktop.lock"))
}
pub fn win(path: &Path) -> Result<String> {
    let p = path.canonicalize()?;
    // WSL mount names are configurable. Let WSL resolve the exact Windows path.
    let out = Command::new("/usr/bin/wslpath").arg("-w").arg(p).output()?;
    let t = String::from_utf8(out.stdout)?.trim().to_owned();
    ensure!(
        out.status.success() && re!(r"^[a-zA-Z]:\\").is_match(&t),
        "Choose a local Windows drive path"
    );
    Ok(t)
}
pub fn worker(dir: &Path, request: V, seconds: u64) -> Result<V> {
    use std::io::{Seek, SeekFrom};
    let exe = std::env::current_exe()?.with_file_name("endnote-desktop.exe");
    ensure!(
        exe.is_file(),
        "Missing Windows worker next to endnote-bridge"
    );
    // Use anonymous temporary files to avoid a full pipe blocking Word's response.
    let mut input = tempfile::tempfile()?;
    serde_json::to_writer(&input, &request)?;
    input.rewind()?;
    let mut out = tempfile::tempfile()?;
    let mut err = tempfile::tempfile()?;
    let mut child = Command::new(&exe)
        .current_dir(dir)
        .stdin(input)
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?)
        .spawn()
        .context("Check Windows interoperability in WSL")?;
    let Some(status) = child.wait_timeout(Duration::from_secs(seconds))? else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("Windows 操作超时，请检查 Word 和 EndNote，勿重复发文献。")
    };
    out.seek(SeekFrom::Start(0))?;
    err.rewind()?;
    let mut errors = String::new();
    err.take(3000).read_to_string(&mut errors)?;
    ensure!(status.success(), "Windows helper {status}: {errors}");
    let v: V = serde_json::from_reader(out)
        .with_context(|| format!("Unexpected Windows response: {errors}"))?;
    ensure!(
        v["action"] == request["action"] && v["ok"].is_boolean(),
        "Invalid Windows response"
    );
    if v["ok"] == true
        && request["library"].is_string()
        && !matches!(s(&request["action"]), "Inspect" | "Monitor")
    {
        ensure!(
            v["confirmed_library"] == request["library"],
            "Windows library mismatch"
        )
    }
    Ok(v)
}
pub struct Delivery<'a> {
    pub path: &'a Path,
    pub sha256: &'a str,
    pub records: usize,
}
pub fn desktop(root: &Path, lib: &Path, payload: Option<Delivery<'_>>) -> Result<V> {
    if payload.is_none() {
        win(root).context("Choose a project directory on a local Windows drive")?;
    }
    let mut request = json!({"action":"Probe","library":win(lib)?});
    if let Some(p) = payload {
        request["action"] = json!("Send");
        request["file"] = json!(win(p.path)?);
        request["sha256"] = json!(p.sha256);
        request["records"] = json!(p.records)
    }
    worker(root, request, 35)
}
pub fn word(action: &str, dir: &Path, copy: Option<&Path>, lib: Option<&Path>) -> Result<V> {
    let request = json!({"action":if action=="Probe"{"WordProbe"}else{action},"library":lib.filter(|p|ext(p)=="enl").map(win).transpose()?,"document":copy.map(win).transpose()?});
    let mut v = worker(dir, request, if copy.is_some() { 180 } else { 90 })?;
    ensure!(
        v["ok"] == true && (copy.is_none() || v["saved"] == true),
        "Word {}: {}",
        v["stage"],
        v["error"]
    );
    v["action"] = json!(action);
    Ok(v)
}
pub fn probe(root: &Path, lib: Option<&Path>) -> Result<V> {
    let _lock = desktop_lock()?;
    word("Probe", root, None, lib)
}
pub fn monitor(root: &Path, lib: &Path, report: &V, route: &str, observe: bool) -> Result<V> {
    worker(
        root,
        json!({"action":if observe{"Inspect"}else{"Monitor"},"library":win(lib)?,"route":route,"owner":report}),
        25,
    )
}
pub fn ui(root: &Path) -> Result<V> {
    let _lock = desktop_lock()?;
    let v = worker(root, json!({"action":"SelfTest"}), 55)?;
    ensure!(v["ok"] == true, "UI tests failed: {v}");
    Ok(v)
}

pub fn library(root: &Path, lib: &Path, create: bool) -> Result<V> {
    let _lock = desktop_lock()?;
    let path = if create {
        ensure!(
            !lib.try_exists()? && !lib.with_extension("Data").try_exists()?,
            "Choose a new .enl"
        );
        format!(
            r"{}\{}",
            win(parent(lib))?,
            lib.file_name()
                .context("Missing filename")?
                .to_string_lossy()
        )
    } else {
        win(lib)?
    };
    let report = worker(
        root,
        json!({"action":if create{"CreateLibrary"}else{"OpenLibrary"},"library":path}),
        40,
    )?;
    ensure!(report["ok"] == true, "EndNote: {}", report["error"]);
    let rows = records::read(lib, true, None)?;
    ensure!(!create || rows.is_empty(), "New library not empty");
    Ok(json!({"library":lib,"records":rows.len(),"version":report["endnote_version"]}))
}
pub fn info(root: &Path) -> Result<V> {
    worker(root, json!({"action":"Info"}), 10)
}
