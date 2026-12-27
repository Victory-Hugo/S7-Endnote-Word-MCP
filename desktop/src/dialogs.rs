//! UI Automation restricted to one previously verified process and its forwarder.
use super::*;
use IUIAutomationElement as Node;
use windows::{
    Win32::UI::Accessibility::*,
    core::{BSTR, VARIANT},
};
fn label(t: &str) -> String {
    let t = t.replace('&', "");
    let t = re!(r"\s*[:：.。]+\s*$").replace(&t, "");
    let t = re!(r"\s*[(（][a-zA-Z][)）]\s*$").replace(&t, "");
    re!(r"\s*[:：.。]+\s*$")
        .replace(&t, "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
fn kind(title: &str) -> &'static str {
    let t = label(title);
    if re!(r"^(?:(?:choose|select) (?:an? )?import filter|选择(?:一个)?(?:导入|输入)(?:过滤器|筛选器|滤器)|選擇(?:一個)?(?:匯入|輸入)(?:過濾器|篩選器))$").is_match(&t){"filter"}
    else if re!(r"^(?:(?:select|choose|open) (?:an? )?(?:endnote )?(?:reference )?library|(?:选择|打开)(?:一个)?(?:endnote\s*)?(?:参考文献库|文献库|资料库|库)|(?:選擇|開啟)(?:參考文獻庫|文獻庫|資料庫))$").is_match(&t){"library"}
    else{"unknown"}
}
fn permitted(
    title: &str,
    route: &str,
) -> Result<(&'static [&'static str], &'static [&'static str])> {
    match kind(title) {
        "filter" => Ok((
            if route == "ris" {
                &["RefMan RIS", "RefMan (RIS)", "Reference Manager (RIS)"]
            } else {
                &["EndNote Import"]
            },
            &["choose", "select", "ok", "选择", "選擇", "确定", "確定"],
        )),
        "library" => Ok((
            &[],
            &["open", "choose", "select", "打开", "開啟", "选择", "選擇"],
        )),
        _ => bail!("Unrecognized modal dialog. No action."),
    }
}
fn filename(id: &str, name: &str) -> bool {
    matches!(id, "1148" | "1001" | "FileNameControlHost" | "FileName")
        || matches!(label(name).as_str(), "file name" | "文件名" | "檔案名稱")
}
fn single<T>(mut choices: impl Iterator<Item = T>, description: &str) -> Result<T> {
    let Some(item) = choices.next() else {
        bail!("Missing {description}")
    };
    ensure!(choices.next().is_none(), "Ambiguous {description}");
    Ok(item)
}
struct Dialog<'a> {
    ui: &'a IUIAutomation,
    win: Node,
    h: HWND,
    pid: u32,
    stamp: u64,
    title: String,
}
impl Dialog<'_> {
    fn check(&self) -> Result<()> {
        ensure!(
            active(self.h) && owner(self.h) == self.pid && caption(self.h) == self.title,
            "Dialog changed"
        );
        if self.pid != std::process::id() {
            ensure!(identity(self.pid)?.0 == self.stamp, "EndNote restarted")
        }
        ensure!(
            unsafe { self.win.CurrentProcessId()? } == self.pid as i32
                && unsafe { self.win.CurrentName()? } == self.title,
            "UI owner changed"
        );
        Ok(())
    }
    fn find(&self, prop: UIA_PROPERTY_ID, v: VARIANT) -> Result<Vec<Node>> {
        unsafe {
            let c = self.ui.CreatePropertyConditionEx(
                prop,
                &v,
                if prop == UIA_NamePropertyId {
                    PropertyConditionFlags_IgnoreCase
                } else {
                    PropertyConditionFlags_None
                },
            )?;
            let all = self.win.FindAll(TreeScope_Descendants, &c)?;
            (0..all.Length()?).map(|i| Ok(all.GetElement(i)?)).collect()
        }
    }
    fn handle(&self, route: &str, lib: &str, observe: bool, event: &mut V) -> Result<()> {
        self.check()?;
        let controls = |ty: UIA_CONTROLTYPE_ID| self.find(UIA_ControlTypePropertyId, ty.0.into());
        let buttons = controls(UIA_ButtonControlTypeId)?;
        let edits = controls(UIA_EditControlTypeId)?;
        let name = |x: &Node| unsafe { x.CurrentName().map(|s| s.to_string()).unwrap_or_default() };
        let id = |x: &Node| unsafe {
            x.CurrentAutomationId()
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        event["buttons"] = json!(buttons.iter().take(20).map(name).collect::<Vec<_>>());
        event["edit_ids"] = json!(edits.iter().take(16).map(id).collect::<Vec<_>>());
        let (filters, allowed) = if route == "create" && self.title == "New Reference Library" {
            (&[][..], &["save", "保存", "儲存"][..])
        } else {
            permitted(&self.title, route)?
        };
        let button = single(
            buttons
                .iter()
                .filter(|b| allowed.contains(&label(&name(b)).as_str())),
            "confirmation button",
        )?;
        let button_name = name(button);
        event["confirm_button"] = json!(button_name);
        let inputs = edits
            .iter()
            .filter(|n| filename(&id(n), &name(n)))
            .collect::<Vec<_>>();
        let set = filters.is_empty() && inputs.len() == 1;
        let mut rows: Vec<(Node, Node, String)> = vec![];
        let walker = unsafe { self.ui.ControlViewWalker()? };
        let choices = if filters.is_empty() {
            std::slice::from_ref(&lib)
        } else {
            filters
        };
        for key in choices {
            for label_node in self.find(UIA_NamePropertyId, (*key).into())? {
                let mut item = label_node.clone();
                for _ in 0..4 {
                    let ty = unsafe { item.CurrentControlType()? };
                    if [
                        UIA_ListItemControlTypeId,
                        UIA_TreeItemControlTypeId,
                        UIA_DataItemControlTypeId,
                    ]
                    .contains(&ty)
                    {
                        if !rows.iter().any(|(x, _, _)| {
                            unsafe { self.ui.CompareElements(x, &item) }.is_ok_and(|b| b.as_bool())
                        }) {
                            rows.push((item, label_node, (*key).to_owned()))
                        }
                        break;
                    }
                    let Ok(p) = (unsafe { walker.GetParentElement(&item) }) else {
                        break;
                    };
                    item = p;
                }
            }
        }
        event["matches"] = json!(rows.iter().map(|r| &r.2).collect::<Vec<_>>());
        let (item, readback, selected) = if set {
            (inputs[0], inputs[0], lib)
        } else {
            let row = single(
                rows.iter(),
                "exact required import filter or full library path",
            )?;
            (&row.0, &row.1, row.2.as_str())
        };
        event["control_id"] = json!(id(item));
        if observe {
            event["action"] = json!("inspected");
            return Ok(());
        }
        self.check()?;
        // UIA can return elements belonging to a nested provider. Validate their owner before invoking.
        unsafe {
            ensure!(
                item.CurrentProcessId()? == self.pid as i32
                    && button.CurrentProcessId()? == self.pid as i32,
                "Unexpected control owner"
            );
            let confirm: IUIAutomationInvokePattern =
                button.GetCurrentPatternAs(UIA_InvokePatternId)?;
            if set {
                if route == "create" {
                    ensure!(
                        set && !Path::new(lib).try_exists()?
                            && !Path::new(lib).with_extension("Data").try_exists()?,
                        "Existing library"
                    );
                } else {
                    local(lib)?;
                }
                let value: IUIAutomationValuePattern =
                    item.GetCurrentPatternAs(UIA_ValuePatternId)?;
                value.SetValue(&BSTR::from(lib))?;
                delay(120);
                ensure!(value.CurrentValue()? == lib, "Library path not accepted");
            } else {
                let select: IUIAutomationSelectionItemPattern =
                    item.GetCurrentPatternAs(UIA_SelectionItemPatternId)?;
                if let Ok(scroll) = item
                    .GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
                {
                    scroll.ScrollIntoView()?
                }
                select.Select()?;
                if let Ok(container) = walker.GetParentElement(item)
                    && re!(r"(?i)^(ListBox|WindowsForms\d+\.LISTBOX\..+)$")
                        .is_match(&container.CurrentClassName()?.to_string())
                {
                    // Native list boxes require a selection notification for their parent.
                    self.check()?;
                    let list = container.CurrentNativeWindowHandle()?;
                    let parent = GetParent(list)?;
                    ensure!(
                        select.CurrentIsSelected()?.as_bool()
                            && owner(list) == self.pid
                            && owner(parent) == self.pid,
                        "List selection changed"
                    );
                    let cmd = ((GetDlgCtrlID(list) & 65535) | 65536) as usize;
                    ensure!(
                        SendMessageTimeoutW(
                            parent,
                            WM_COMMAND,
                            WPARAM(cmd),
                            LPARAM(list.0 as isize),
                            SMTO_ABORTIFHUNG,
                            1500,
                            None
                        )
                        .0 != 0,
                        "List notification failed"
                    );
                }
                delay(120);
                ensure!(
                    select.CurrentIsSelected()?.as_bool()
                        && name(readback).eq_ignore_ascii_case(selected),
                    "Selection verification failed"
                );
            }
            event["selection"] = json!(selected);
            self.check()?;
            ensure!(
                button.CurrentProcessId()? == self.pid as i32
                    && button.CurrentIsEnabled()?.as_bool()
                    && name(button) == button_name,
                "Confirmation unavailable"
            );
            confirm.Invoke()?;
            event["action"] = json!("confirmed")
        }
        Ok(())
    }
}
pub fn run(a: &V, r: &mut V) -> Result<()> {
    let ui: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)? };
    if a["action"] == "SelfTest" {
        return tests::run(&ui, r);
    }
    let lib = s(&a["library"]);
    local(lib)?;
    let route = s(&a["route"]);
    ensure!(
        lib.to_ascii_lowercase().ends_with(".enl") && matches!(route, "ris" | "enw"),
        "Invalid import target"
    );
    let info = &a["owner"];
    let observe = a["action"] == "Inspect";
    ensure!(
        observe
            || (info["action"] == "Send"
                && info["ok"] == true
                && info["dispatched"] == true
                && info["confirmed_library"] == lib
                && info["forwarder_pid"].is_u64()),
        "A confirmed hand-off is required before handling dialogs"
    );
    // Reopen with write/delete sharing denied before interacting with any import prompts.
    let _guard = if observe {
        None
    } else {
        let batch = &info["delivery"];
        let path = local(s(&batch["file"]))?;
        ensure!(
            path.extension().is_some_and(|x| x == route),
            "Wrong import route"
        );
        Some(open_delivery(path, batch)?)
    };
    let mut owners = vec![];
    for k in ["endnote", "forwarder"] {
        if let (Some(pid), Ok(time)) = (
            info[format!("{k}_pid")].as_u64(),
            s(&info[format!("{k}_created")]).parse::<u64>(),
        ) && u32::try_from(pid).is_ok()
            && identity(pid as u32).is_ok_and(|x| x.0 == time)
        {
            if !owners.contains(&(pid as u32, time)) {
                owners.push((pid as u32, time))
            }
        } else if k == "endnote" {
            bail!("Original EndNote instance is unavailable")
        }
    }
    let mut until = Instant::now() + Duration::from_secs(if observe { 1 } else { 12 });
    let mut handled = vec![];
    r["events"] = json!([]);
    while Instant::now() < until {
        let mut found = None;
        for &(pid, stamp) in &owners {
            if !identity(pid).is_ok_and(|x| x.0 == stamp) {
                continue;
            }
            for h in windows(pid)?.into_iter().filter(|h| active(*h)) {
                let title = caption(h);
                let Ok(win) = (unsafe { ui.ElementFromHandle(h) }) else {
                    continue;
                };
                if unsafe { win.CurrentIsOffscreen()? }.as_bool() {
                    continue;
                }
                let modal = unsafe {
                    win.GetCurrentPatternAs::<IUIAutomationWindowPattern>(UIA_WindowPatternId)
                        .and_then(|p| p.CurrentIsModal())
                }
                .is_ok_and(|b| b.as_bool());
                if modal || class(h) == "#32770" || kind(&title) != "unknown" {
                    ensure!(found.is_none(), "Multiple dialogs. No automatic selection.");
                    found = Some(Dialog {
                        ui: &ui,
                        win,
                        h,
                        pid,
                        stamp,
                        title,
                    });
                }
            }
        }
        if let Some(d) = found
            && !handled.contains(&kind(&d.title))
        {
            let k = kind(&d.title);
            handled.push(k);
            delay(300);
            let mut e = json!({"title":d.title,"kind":k,"action":"none","owner_pid":d.pid});
            let result = d.handle(route, lib, observe, &mut e);
            r["events"].as_array_mut().unwrap().push(e);
            result?;
            if observe || handled.len() >= 2 {
                break;
            }
            until = Instant::now() + Duration::from_secs(4)
        }
        delay(300)
    }
    Ok(())
}
mod tests;

pub fn library(action: &str, lib: &str, r: &mut V) -> Result<()> {
    let pid = endnote_id()?;
    let (stamp, exe) = identity(pid)?;
    let visible = || -> Result<Vec<HWND>> {
        Ok(windows(pid)?
            .into_iter()
            .filter(|h| unsafe { IsWindowVisible(*h).as_bool() })
            .collect())
    };
    let all = visible()?;
    r["windows"] = json!(
        all.iter()
            .map(|h| json!([class(*h), caption(*h)]))
            .collect::<Vec<_>>()
    );
    r["styles"] = json!(Path::new(&exe).parent().unwrap().join("Styles"));
    if action == "Info" {
        return Ok(());
    }
    ensure!(
        lib.to_ascii_lowercase().ends_with(".enl")
            && re!(r#"^[a-zA-Z]:\\[^:"\x00-\x1f]+$"#).is_match(lib),
        "Local .enl required"
    );
    ensure!(
        !all.iter().any(|h| class(*h) == "#32770"),
        "Existing modal dialog"
    );
    if action == "OpenLibrary" {
        local(lib)?;
        if check(lib, r).is_ok() {
            return Ok(());
        }
        Command::new(&exe)
            .arg(lib)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    } else {
        let path = Path::new(lib);
        ensure!(
            path.parent().is_some_and(Path::is_dir)
                && !path.try_exists()?
                && !path.with_extension("Data").try_exists()?,
            "Choose new library"
        );
        let h = all
            .into_iter()
            .find(|h| active(*h) && unsafe { GetWindow(*h, GW_OWNER).is_err() })
            .context("Open EndNote first")?;
        ensure!(
            class(h).starts_with("Afx:") || class(h).ends_with(" Frame"),
            "Unexpected EndNote frame"
        );
        let ui: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)? };
        // MFC File > New Library, only in EndNote 21.
        ensure!(
            version(&exe).is_some_and(|v| v.starts_with("21.")),
            "EndNote 21 required for New Library"
        );
        unsafe {
            PostMessageW(h, WM_COMMAND, WPARAM(0xe100), LPARAM(0))?;
        }
        for _ in 0..60 {
            delay(150);
            let frames = visible()?;
            if let Some(h) = frames
                .into_iter()
                .find(|h| class(*h) == "#32770" && active(*h))
            {
                delay(550);
                let title = caption(h);
                ensure!(
                    title == "New Reference Library",
                    "Unexpected dialog: {title}"
                );
                let dlg = Dialog {
                    ui: &ui,
                    win: unsafe { ui.ElementFromHandle(h)? },
                    h,
                    pid,
                    stamp,
                    title,
                };
                dlg.handle("create", lib, false, &mut r["dialog"])?;
                break;
            }
        }
    }
    for _ in 0..40 {
        delay(250);
        if Path::new(lib)
            .with_extension("Data")
            .join("sdb/sdb.eni")
            .exists()
            && check(lib, r).is_ok()
        {
            return Ok(());
        }
    }
    check(lib, r)?;
    Ok(())
}
