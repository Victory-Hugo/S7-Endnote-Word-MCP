//! Single-use Windows worker. Desktop commands are fixed at compile time.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::{
    Win32::{
        Foundation::*,
        Storage::FileSystem::*,
        System::{
            Com::*, Diagnostics::ToolHelp::*, RemoteDesktop::ProcessIdToSessionId,
            RestartManager::*, Threading::*,
        },
        UI::WindowsAndMessaging::*,
    },
    core::{HSTRING, PCWSTR, PWSTR, w},
};

#[macro_use]
#[path = "../../shared/common.rs"]
mod common;
use common::s;
fn delay(ms: u64) {
    sleep(Duration::from_millis(ms))
}
fn from_wide(t: &[u16]) -> String {
    String::from_utf16_lossy(t.split(|&v| v == 0).next().unwrap_or_default())
}
fn timestamp(t: FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}
fn session(pid: u32) -> Result<u32> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(pid, &mut session)? };
    Ok(session)
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
fn endnote_id() -> Result<u32> {
    let current = session(std::process::id())?;
    let mut p = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = None;
    // Snapshot only the process metadata. Never attach to another user's session.
    unsafe {
        let handle = Handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
        Process32FirstW(handle.0, &mut p)?;
        loop {
            if from_wide(&p.szExeFile).eq_ignore_ascii_case("endnote.exe")
                && session(p.th32ProcessID)? == current
            {
                ensure!(
                    found.replace(p.th32ProcessID).is_none(),
                    "More than one EndNote process in this session"
                )
            }
            if let Err(e) = Process32NextW(handle.0, &mut p) {
                ensure!(e.code() == ERROR_NO_MORE_FILES.to_hresult(), "{e}");
                break;
            }
        }
    }
    found.context("Open the target library in EndNote first")
}
fn identity(pid: u32) -> Result<(u64, String)> {
    let mut path = [0u16; 32768];
    let mut n = path.len() as u32;
    let mut times = [FILETIME::default(); 4];
    unsafe {
        let h = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
        QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n)?;
        let [a, b, c, d] = &mut times;
        GetProcessTimes(h.0, a, b, c, d)?;
    }
    let exe = String::from_utf16(&path[..n as usize])?;
    ensure!(
        exe.to_lowercase().ends_with("\\endnote.exe")
            && Path::new(&exe).is_file()
            && session(pid)? == session(std::process::id())?,
        "EndNote identity changed"
    );
    Ok((timestamp(times[0]), exe))
}
fn version(exe: &str) -> Option<String> {
    let p = HSTRING::from(exe);
    unsafe {
        let n = GetFileVersionInfoSizeW(&p, None);
        if n == 0 {
            return None;
        }
        let mut data = vec![0u8; n as usize];
        GetFileVersionInfoW(&p, 0, n, data.as_mut_ptr().cast()).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0;
        if !VerQueryValueW(data.as_ptr().cast(), w!("\\"), &mut ptr, &mut len).as_bool()
            || len < std::mem::size_of::<VS_FIXEDFILEINFO>() as u32
            || ptr.is_null()
        {
            return None;
        }
        let v = ptr.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let (a, b) = (v.dwProductVersionMS, v.dwProductVersionLS);
        Some(format!(
            "{}.{}.{} (Bld {})",
            a >> 16,
            a & 65535,
            b >> 16,
            b & 65535
        ))
    }
}
fn owner(h: HWND) -> u32 {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut id)) };
    id
}
fn windows(pid: u32) -> Result<Vec<HWND>> {
    unsafe extern "system" fn visit(h: HWND, param: LPARAM) -> BOOL {
        // EnumWindows invokes this callback synchronously while the tuple is live.
        let (pid, out) = unsafe { &mut *(param.0 as *mut (u32, Vec<HWND>)) };
        if owner(h) == *pid {
            out.push(h)
        }
        TRUE
    }
    let mut args = (pid, Vec::new());
    unsafe { EnumWindows(Some(visit), LPARAM(std::ptr::from_mut(&mut args) as isize))? }
    Ok(args.1)
}
fn caption(h: HWND) -> String {
    let mut buf = [0; 2048];
    unsafe { GetWindowTextW(h, &mut buf) };
    from_wide(&buf)
}
fn class(h: HWND) -> String {
    let mut buf = [0; 256];
    unsafe { GetClassNameW(h, &mut buf) };
    from_wide(&buf)
}
fn active(h: HWND) -> bool {
    unsafe { IsWindowVisible(h).as_bool() && IsWindowEnabled(h).as_bool() }
}
fn frame(pid: u32, leaf: &str) -> Result<(HWND, String)> {
    let pattern = regex::Regex::new(&format!(
        r"(?ix)^(?:EndNote(?:\s*X?\d+(?:\.\d+)*)?\s*[-–—:：]\s*)?(?-x:{name})(?:\s*[-–—:：]\s*EndNote(?:\s*X?\d+(?:\.\d+)*)?)?$",
        name = regex::escape(leaf)
    ))?;
    let mut hits = vec![];
    let mut main = None;
    for h in windows(pid)? {
        let title = caption(h);
        if unsafe { IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() } {
            main.get_or_insert(h);
        }
        ensure!(
            !(class(h) == "#32770" && unsafe { IsWindowVisible(h) }.as_bool()),
            "An EndNote dialog is open"
        );
        if pattern.is_match(&title) {
            hits.push((h, title))
        }
    }
    if hits.len() == 2
        && class(hits[0].0).ends_with(" Frame") != class(hits[1].0).ends_with(" Frame")
    {
        hits.retain(|(h, _)| class(*h).ends_with(" Frame"))
    }
    ensure!(
        hits.len() == 1,
        "Expected one visible library window named {leaf}"
    );
    let (h, title) = hits.remove(0);
    ensure!(
        Some(h) == main,
        "EndNote main window is not the target library"
    );
    ensure!(
        active(h) && !unsafe { IsHungAppWindow(h) }.as_bool(),
        "EndNote is busy"
    );
    Ok((h, title))
}
fn confirm_store(file: &Path, pid: u32, created: u64) -> Result<()> {
    ensure!(file.is_file(), "Missing .Data/sdb/sdb.eni");
    struct Session(u32);
    impl Drop for Session {
        fn drop(&mut self) {
            unsafe {
                let _ = RmEndSession(self.0);
            }
        }
    }
    let mut key = [0; 33];
    let mut handle = 0;
    let path = HSTRING::from(file);
    unsafe {
        RmStartSession(&mut handle, 0, PWSTR(key.as_mut_ptr())).ok()?;
        let _session = Session(handle);
        RmRegisterResources(handle, Some(&[PCWSTR(path.as_ptr())]), None, None).ok()?;
        let (mut need, mut n, mut reason) = (0, 8, 0);
        for _ in 0..4 {
            let mut users = vec![RM_PROCESS_INFO::default(); n as usize];
            let rc = RmGetList(
                handle,
                &mut need,
                &mut n,
                Some(users.as_mut_ptr()),
                &mut reason,
            );
            if rc == ERROR_MORE_DATA {
                n = need;
                continue;
            }
            rc.ok()?;
            ensure!(
                users[..n as usize]
                    .iter()
                    .any(|u| u.Process.dwProcessId == pid
                        && timestamp(u.Process.ProcessStartTime) == created),
                "EndNote does not hold the specified library"
            );
            return Ok(());
        }
    }
    bail!("EndNote is busy")
}
fn local(t: &str) -> Result<&Path> {
    ensure!(
        re!(r#"^[a-zA-Z]:\\[^:"\x00-\x1f]+$"#).is_match(t) && Path::new(t).is_file(),
        "Expected local Windows file"
    );
    ensure!(
        matches!(unsafe { GetDriveTypeW(&HSTRING::from(&t[..3])) }, 2 | 3 | 6),
        "Local files only"
    );
    Ok(Path::new(t))
}
fn check(lib: &str, r: &mut V) -> Result<String> {
    let target = local(lib)?;
    ensure!(lib.to_lowercase().ends_with(".enl"), "Expected .enl");
    let leaf = target
        .file_name()
        .context("No library name")?
        .to_str()
        .context("Invalid filename")?;
    let pid = endnote_id()?;
    let (created, exe) = identity(pid)?;
    let (h, title) = frame(pid, leaf)?;
    r["window_title"] = json!(title);
    r["endnote_version"] = json!(version(&exe));
    r["endnote_pid"] = json!(pid);
    r["endnote_created"] = json!(created.to_string());
    r["stage"] = json!("Restart Manager");
    confirm_store(
        &target.with_extension("Data").join("sdb/sdb.eni"),
        pid,
        created,
    )?;
    ensure!(
        endnote_id()? == pid && identity(pid)?.0 == created && frame(pid, leaf)?.0 == h,
        "EndNote changed during preflight"
    );
    r["confirmed_library"] = json!(lib);
    r["stage"] = json!("ready");
    Ok(exe)
}
fn open_delivery(file: &Path, a: &V) -> Result<fs::File> {
    use sha2::{Digest, Sha256};
    ensure!(
        matches!(
            file.file_name().and_then(|s| s.to_str()),
            Some("batch.ris" | "batch.enw")
        ),
        "Invalid payload name"
    );
    use std::{io::Read, os::windows::fs::OpenOptionsExt};
    let dir = file
        .parent()
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .unwrap_or_default();
    ensure!(
        re!(r"^en-delivery-[0-9a-f]{32}$").is_match(dir),
        "Invalid delivery folder"
    );
    // Deny concurrent replacement and writing through the entire hand-off.
    let mut handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(file)?;
    let mut payload = Vec::new();
    handle.read_to_end(&mut payload)?;
    ensure!(
        a["sha256"] == format!("{:x}", Sha256::digest(&payload)),
        "Delivery file changed"
    );
    let n = a["records"].as_u64().context("Missing record count")? as usize;
    common::validate_batch(&payload, file.ends_with("batch.enw"), n)?;
    Ok(handle)
}
fn send(exe: &str, a: &V, r: &mut V) -> Result<()> {
    r["stage"] = json!("delivery validation");
    let file = local(s(&a["file"]))?;
    let _lock = open_delivery(file, a)?;
    let pid = endnote_id()?;
    let leaf = Path::new(s(&a["library"]))
        .file_name()
        .and_then(|l| l.to_str())
        .context("Library filename")?;
    ensure!(
        r["endnote_pid"] == pid
            && s(&r["endnote_created"]).parse::<u64>()? == identity(pid)?.0
            && r["window_title"] == frame(pid, leaf)?.1,
        "EndNote changed before dispatch"
    );
    r["requested_records"] = a["records"].clone();
    r["stage"] = json!("dispatch attempted");
    let child = Command::new(exe)
        .arg(file)
        .current_dir(Path::new(exe).parent().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    r["dispatched"] = json!(true);
    r["delivery"] = json!({"file":file,"sha256":a["sha256"],"records":a["records"]});
    r["forwarder_pid"] = json!(child.id());
    r["forwarder_created"] = json!(identity(child.id()).ok().map(|(t, _)| t.to_string()));
    r["stage"] = json!("awaiting verification");
    Ok(())
}
mod authors;
mod dialogs;
#[path = "../../shared/temporary.rs"]
mod temporary;
mod word;
fn execute(a: &V, r: &mut V) -> Result<()> {
    let lib = s(&a["library"]);
    let action = s(&a["action"]);
    if matches!(action, "CreateLibrary" | "OpenLibrary" | "Info") {
        return dialogs::library(action, lib, r);
    }
    if matches!(action, "Inspect" | "Monitor" | "SelfTest") {
        return dialogs::run(a, r);
    }
    let exe = if !lib.is_empty() {
        check(lib, r)?
    } else {
        String::new()
    };
    match action {
        "WordProbe" | "Format" | "Roundtrip" | "Profile" | "Render" => word::run(a, r),
        "RepairAuthors" if !exe.is_empty() => authors::repair(a, r),
        "Probe" if !exe.is_empty() => Ok(()),
        "Send" if !exe.is_empty() => send(&exe, a, r),
        _ => bail!("Unknown desktop command"),
    }
}
fn main() {
    let a: V = serde_json::from_reader(std::io::stdin().lock()).unwrap_or_default();
    let mut r = json!({"action":a["action"],"ok":false,"dispatched":false,"error":null,"stage":"preflight","forwarder_pid":null,"forwarder_created":null});
    if let Err(e) = unsafe {
        CoInitializeEx(
            None,
            if matches!(
                s(&a["action"]),
                "CreateLibrary" | "Inspect" | "Monitor" | "SelfTest"
            ) {
                COINIT_MULTITHREADED
            } else {
                COINIT_APARTMENTTHREADED
            },
        )
    }
    .ok()
    {
        r["stage"] = json!("COM initialization");
        r["error"] = json!(e.to_string());
        println!("{r}");
        return;
    }
    match execute(&a, &mut r) {
        Ok(()) => r["ok"] = json!(true),
        Err(e) => r["error"] = json!(format!("{e:#}")),
    }
    unsafe { CoUninitialize() };
    println!("{r}")
}

#[cfg(test)]
mod delivery_tests {
    use super::*;
    use sha2::{Digest, Sha256};
    #[test]
    fn original_hash_record_count_and_windows_lock() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("en-delivery-{:032x}", std::process::id()));
        fs::create_dir(&dir)?;
        for (ext, data) in [
            (
                "ris",
                "TY  - JOUR\r\nAU  - Li, M.\r\nTI  - Test\r\nT2  - Journal\r\nPY  - 2021\r\nER  - \r\n\r\n",
            ),
            (
                "enw",
                "%0 Journal Article\r\n%A Li, M.\r\n%D 2021\r\n%T Test\r\n%J Journal\r\n\r\n",
            ),
        ] {
            let path = dir.join(format!("batch.{ext}"));
            let request = |data: &str, n: usize| json!({"records":n,"sha256":format!("{:x}",Sha256::digest(data.as_bytes()))});
            fs::write(&path, data)?;
            let handle = open_delivery(&path, &request(data, 1))?;
            assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
            assert!(fs::remove_file(&path).is_err());
            drop(handle);
            assert!(open_delivery(&path, &request(data, 2)).is_err());
            fs::write(&path, data.replace("Test", "Other"))?;
            assert!(open_delivery(&path, &request(data, 1)).is_err());
            let header = data.split_once("\r\n").unwrap().0.to_owned() + "\r\n\r\n";
            fs::write(&path, &header)?;
            assert!(open_delivery(&path, &request(&header, 1)).is_err());
            fs::remove_file(path)?;
        }
        fs::remove_dir(dir)?;
        Ok(())
    }
}
