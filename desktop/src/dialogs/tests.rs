//! Real native controls on an isolated thread. Only a handle from this thread is eligible.
use super::*;
use std::{
    sync::{Mutex, mpsc},
    thread,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
static CLICKS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn policy() -> Result<usize> {
    let path = r"D:\项目 甲\文献.enl";
    let filter = "Choose An Import Filter";
    let library = "Select a Reference Library";
    let cases = [
        (
            filter,
            "ris",
            "ProCite RIS|RefMan RIS",
            "&Choose|Cancel",
            "",
            true,
        ),
        (filter, "ris", "RefMan RIS custom", "Choose", "", false),
        (filter, "ris", "RefMan RIS|RefMan RIS", "Choose", "", false),
        (
            "选择导入过滤器",
            "enw",
            "EndNote Import",
            "选择(&C)",
            "",
            true,
        ),
        (filter, "enw", "RefMan RIS", "Choose", "", false),
        (library, "ris", "", "Open|Cancel", "1001", true),
        ("选择文献库：", "ris", "", "打开(&O)", "1148", true),
        (library, "ris", "文献.enl", "Open", "", false),
        (library, "ris", path, "Open", "", true),
        (library, "ris", r"C:\Other\文献.enl", "Open", "", false),
        (library, "ris", path, "Save", "", false),
        ("Delete Reference", "ris", path, "Open", "", false),
        (filter, "ris", "RefMan RIS", "OK|Choose", "", false),
        (library, "ris", "", "Open", "1001|1148", false),
    ];
    for (title, route, rows, buttons, edits, want) in cases {
        let ok = permitted(title, route).is_ok_and(|(filters, allowed)| {
            single(
                buttons
                    .split('|')
                    .filter(|b| allowed.contains(&label(b).as_str())),
                "button",
            )
            .is_ok()
                && ((filters.is_empty()
                    && edits.split('|').filter(|k| filename(k, "")).count() == 1)
                    || single(
                        rows.split('|').filter(|v| {
                            if filters.is_empty() {
                                *v == path
                            } else {
                                filters.contains(v)
                            }
                        }),
                        "row",
                    )
                    .is_ok())
        });
        ensure!(ok == want, "Policy mismatch for {title} {rows}")
    }
    Ok(cases.len())
}
unsafe extern "system" fn procedure(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        if msg == WM_COMMAND && w.0 == 1 {
            let value = if let Ok(edit) = GetDlgItem(h, 1148) {
                caption(edit)
            } else if let Ok(list) = GetDlgItem(h, 33) {
                SendMessageW(list, LB_GETCURSEL, WPARAM(0), LPARAM(0))
                    .0
                    .to_string()
            } else {
                String::new()
            };
            if let Ok(mut clicks) = CLICKS.lock() {
                clicks.push(value)
            }
        }
        DefWindowProcW(h, msg, w, l)
    }
}
fn window(case: &'static str, tx: mpsc::Sender<isize>) -> Result<()> {
    let library = case == "library";
    let title = match case {
        "library" => w!("Select a Reference Library"),
        "unknown" => w!("Unrecognized test window"),
        _ => w!("Choose An Import Filter"),
    };
    unsafe {
        let inst = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = HSTRING::from(format!("EndnoteTest{case}"));
        let class = PCWSTR(class.as_ptr());
        let wc = WNDCLASSW {
            hInstance: inst,
            lpszClassName: class,
            lpfnWndProc: Some(procedure),
            ..Default::default()
        };
        ensure!(RegisterClassW(&wc) != 0, "Test window registration failed");
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            title,
            WS_OVERLAPPEDWINDOW,
            120,
            120,
            560,
            220,
            None,
            None,
            inst,
            None,
        )?;
        let child = |class: PCWSTR, text: PCWSTR, id: usize, y: i32, w: i32, hgt: i32| {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                text,
                WS_CHILD | WS_VISIBLE | WS_BORDER,
                10,
                y,
                w,
                hgt,
                h,
                HMENU(id as *mut _),
                inst,
                None,
            )
        };
        if library {
            child(w!("EDIT"), w!(""), 1148, 20, 510, 30)?;
        } else {
            let list = child(w!("LISTBOX"), w!(""), 33, 10, 510, 90)?;
            for text in [w!("ProCite RIS"), w!("RefMan RIS")]
                .into_iter()
                .take(if case == "wrong-only" { 1 } else { 2 })
            {
                SendMessageW(list, LB_ADDSTRING, WPARAM(0), LPARAM(text.0 as isize));
            }
            SendMessageW(list, LB_SETCURSEL, WPARAM(0), LPARAM(0));
        }
        child(
            w!("BUTTON"),
            if library { w!("Open") } else { w!("Choose") },
            1,
            110,
            110,
            32,
        )?;
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        tx.send(h.0 as isize)?;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnregisterClassW(class, inst)?;
    }
    Ok(())
}
pub(super) fn run(ui: &IUIAutomation, r: &mut V) -> Result<()> {
    r["rules"] = json!({"ok":true,"policy_tests":policy()?});
    let file = std::env::current_dir()?.join(format!("Bridge {}.enl", std::process::id()));
    let _created = fs::File::create_new(&file)?;
    let lib = file.to_str().context("Invalid path")?;
    let mut passed = vec![];
    let result = (|| -> Result<()> {
        for case in ["filter", "wrong-only", "library", "unknown"] {
            CLICKS.lock().unwrap().clear();
            let (tx, rx) = mpsc::channel();
            let thread = thread::spawn(move || window(case, tx));
            let h = HWND(rx.recv_timeout(Duration::from_secs(5))? as *mut _);
            let check = (|| -> Result<()> {
                delay(150);
                let win = unsafe { ui.ElementFromHandle(h)? };
                let title = caption(h);
                let d = Dialog {
                    ui,
                    win,
                    h,
                    title,
                    pid: std::process::id(),
                    stamp: 0,
                };
                d.check()?;
                let mut event = json!({});
                let result = d.handle("ris", lib, false, &mut event);
                if matches!(case, "wrong-only" | "unknown") {
                    let msg = result.expect_err("Unsafe test confirmation").to_string();
                    ensure!(
                        msg.contains(if case == "unknown" {
                            "Unrecognized"
                        } else {
                            "exact required"
                        }),
                        "Unexpected refusal: {msg}"
                    );
                    delay(100);
                    ensure!(CLICKS.lock().unwrap().is_empty(), "Unexpected click")
                } else {
                    result.with_context(|| format!("{case} {event}"))?;
                    for _ in 0..30 {
                        delay(50);
                        if !CLICKS.lock().unwrap().is_empty() {
                            break;
                        }
                    }
                    ensure!(
                        CLICKS.lock().unwrap().as_slice()
                            == [if case == "library" { lib } else { "1" }],
                        "Incorrect clicked value {case} {event}"
                    );
                }
                Ok(())
            })();
            unsafe { PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0))? }
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("UI thread failed"))??;
            check?;
            passed.push(case)
        }
        Ok(())
    })();
    drop(_created);
    fs::remove_file(file)?;
    result?;
    r["controls"] = json!({"passed":passed,"ok":true});
    r["status"] = json!("ui_verified");
    r["real_endnote_tested"] = json!(false);
    Ok(())
}
