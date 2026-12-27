//! Repair only a newly imported batch in a private, verified EndNote 21 library.
use super::*;
fn child(h: HWND, id: i32, name: &str) -> Result<HWND> {
    unsafe extern "system" fn visit(h: HWND, p: LPARAM) -> BOOL {
        let v = unsafe { &mut *(p.0 as *mut Vec<HWND>) };
        v.push(h);
        TRUE
    }
    let mut all: Vec<HWND> = vec![];
    unsafe {
        let _ = EnumChildWindows(
            h,
            Some(visit),
            LPARAM(std::ptr::from_mut(&mut all) as isize),
        );
    }
    let v = all
        .into_iter()
        .filter(|w| unsafe { GetDlgCtrlID(*w) == id } && class(*w) == name && owner(*w) == owner(h))
        .collect::<Vec<_>>();
    ensure!(v.len() == 1, "Expected one {name} #{id}, found {}", v.len());
    Ok(v[0])
}
fn text(w: HWND) -> String {
    let mut buf = vec![0u16; 65536];
    unsafe {
        SendMessageW(
            w,
            WM_GETTEXT,
            WPARAM(buf.len()),
            LPARAM(buf.as_mut_ptr() as isize),
        )
    };
    from_wide(&buf).trim().replace("\r\n", "\r")
}
pub fn repair(a: &V, r: &mut V) -> Result<()> {
    let lib = s(&a["library"]);
    ensure!(
        re!(r"(?i)_[a-f0-9]{8}\.enl$").is_match(lib) && s(&r["endnote_version"]).starts_with("21."),
        "Private EndNote 21 library required"
    );
    let leaf = Path::new(lib).file_name().unwrap().to_string_lossy();
    let pid = endnote_id()?;
    let h = frame(pid, &leaf)?.0;
    let list = child(h, 1024, "SysListView32")?;
    let count = unsafe { SendMessageW(list, 0x1004, WPARAM(0), LPARAM(0)) }.0;
    ensure!(
        count > 0 && count <= 2000 && a["count"] == count as i64,
        "Batch count changed"
    );
    let mut pending = a["changes"]
        .as_array()
        .context("Expected author corrections")?
        .clone();
    for i in 0..count {
        if pending.is_empty() {
            break;
        }
        ensure!(
            frame(pid, &leaf)?.0 == h && owner(list) == pid,
            "EndNote changed"
        );
        let key = if i == 0 { 36 } else { 40 };
        unsafe {
            PostMessageW(list, WM_KEYDOWN, WPARAM(key), LPARAM(0))?;
            PostMessageW(list, WM_KEYUP, WPARAM(key), LPARAM(0))?;
            PostMessageW(h, WM_COMMAND, WPARAM(32815), LPARAM(0))?;
        }
        delay(300);
        let field = |id| child(h, id, "RICHEDIT50W");
        let mut editor = field(146);
        for _ in 0..12 {
            if editor.is_ok() {
                break;
            }
            delay(100);
            editor = field(146)
        }
        let doi = text(editor?).to_lowercase();
        let Some(pos) = pending
            .iter()
            .position(|v| v["doi"] == doi && !doi.is_empty())
        else {
            continue;
        };
        let v = &pending[pos];
        let author = field(130)?;
        ensure!(
            v["title"] == text(field(132)?)
                && text(author) == s(&v["before"])
                && frame(pid, &leaf)?.0 == h,
            "Editor identity changed"
        );
        let new = s(&v["after"]);
        ensure!(
            new.len() < 64000 && !new.contains('\0') && !new.is_empty(),
            "Invalid authors"
        );
        let value = HSTRING::from(new);
        unsafe {
            SendMessageW(
                author,
                WM_SETTEXT,
                WPARAM(0),
                LPARAM(value.as_ptr() as isize),
            );
            ensure!(
                text(author) == new && text(field(146)?).to_lowercase() == doi,
                "Author readback failed"
            );
            PostMessageW(h, WM_COMMAND, WPARAM(0xe103), LPARAM(0))?;
        }
        delay(350);
        pending.remove(pos);
    }
    ensure!(
        pending.is_empty(),
        "{} authors require manual review",
        pending.len()
    );
    Ok(())
}
