//! Late-bound Word automation. Only create a fresh instance, never attach to running Word.
use super::*;
use windows::core::{BSTR, GUID, VARIANT as Arg};
struct Object(IDispatch);
impl Object {
    fn invoke(&self, name: &str, flags: DISPATCH_FLAGS, args: &mut [Arg]) -> Result<Arg> {
        let key = HSTRING::from(name);
        let mut id = 0;
        let mut out = Arg::default();
        let mut named = -3; // DISPID_PROPERTYPUT
        args.reverse(); // COM stores positional arguments in reverse order
        let mut params = DISPPARAMS {
            rgvarg: args.as_mut_ptr(),
            cArgs: args.len() as u32,
            ..Default::default()
        };
        if flags == DISPATCH_PROPERTYPUT {
            params.rgdispidNamedArgs = &mut named;
            params.cNamedArgs = 1
        }
        // The arguments and the output VARIANT remain live through this synchronous call.
        unsafe {
            self.0
                .GetIDsOfNames(&GUID::zeroed(), &PCWSTR(key.as_ptr()), 1, 0, &mut id)
                .with_context(|| format!("GetID Word.{name}"))?;
            let mut info = EXCEPINFO::default();
            let mut err = 0;
            let result = self.0.Invoke(
                id,
                &GUID::zeroed(),
                0,
                flags,
                &params,
                if name == "DisableAutoMacros" {
                    None
                } else {
                    Some(&mut out)
                },
                Some(&mut info),
                Some(&mut err),
            );
            let detail = info.bstrDescription.to_string();
            std::mem::ManuallyDrop::drop(&mut info.bstrDescription);
            std::mem::ManuallyDrop::drop(&mut info.bstrSource);
            std::mem::ManuallyDrop::drop(&mut info.bstrHelpFile);
            result.with_context(|| format!("Invoke Word.{name} (id {id}, arg {err}, {detail})"))?;
        }
        Ok(out)
    }
    fn get(&self, name: &str) -> Result<Arg> {
        self.invoke(name, DISPATCH_PROPERTYGET, &mut [])
    }
    fn set(&self, name: &str, value: impl Into<Arg>) -> Result<()> {
        self.invoke(name, DISPATCH_PROPERTYPUT, &mut [value.into()])?;
        Ok(())
    }
    fn call(&self, name: &str, args: &mut [Arg]) -> Result<Arg> {
        self.invoke(
            name,
            if name == "Item" {
                DISPATCH_METHOD | DISPATCH_PROPERTYGET
            } else {
                DISPATCH_METHOD
            },
            args,
        )
    }
    fn obj(&self, name: &str) -> Result<Self> {
        Ok(Self(IDispatch::try_from(&self.get(name)?)?))
    }
    fn text(&self, name: &str) -> Result<String> {
        Ok(BSTR::try_from(&self.get(name)?)?.to_string())
    }
    fn flag(&self, name: &str) -> Result<bool> {
        Ok(bool::try_from(&self.get(name)?)?)
    }
    fn num(&self, name: &str) -> Result<i32> {
        Ok(i32::try_from(&self.get(name)?)?)
    }
    fn item(&self, index: i32) -> Result<Self> {
        Ok(Self(IDispatch::try_from(
            &self.call("Item", &mut [index.into()])?,
        )?))
    }
    fn count(&self, collection: &str) -> Result<i32> {
        self.obj(collection)?.num("Count")
    }
    fn select_start(&self) -> Result<()> {
        Self(IDispatch::try_from(
            &self.call("Range", &mut [0.into(), 0.into()])?,
        )?)
        .call("Select", &mut [])?;
        Ok(())
    }
    fn save(&self, app: &Object) -> Result<()> {
        self.call("Save", &mut [])?;
        while app.num("BackgroundSavingStatus")? > 0 {
            delay(100)
        }
        ensure!(self.flag("Saved")?, "Word did not save the working copy");
        Ok(())
    }
    fn sole(&self, d: &Object, target: &str) -> Result<()> {
        for _ in 0..40 {
            ensure!(
                self.count("ProtectedViewWindows")? == 0 && !d.flag("ReadOnly")?,
                "Word document is protected or read-only"
            );
            let name = d.text("FullName")?;
            if self.count("Documents")? == 1
                && self.obj("ActiveDocument")?.text("FullName")? == name
                && (target.is_empty() || target.eq_ignore_ascii_case(&name))
            {
                return Ok(());
            }
            delay(150)
        }
        bail!("Unexpected active Word document")
    }
    fn template(&self) -> Result<String> {
        for _ in 0..12 {
            let addins = self.obj("COMAddIns")?;
            let mut connected = false;
            for i in 1..=addins.num("Count")? {
                let a = addins.item(i)?;
                if a.text("ProgId")?
                    .eq_ignore_ascii_case("EndNote.WordAddin.Connect")
                {
                    connected = a.flag("Connect")?;
                    break;
                }
            }
            let all = self.obj("Templates")?;
            let mut name = None;
            for i in 1..=all.num("Count")? {
                let t = all.item(i)?;
                let n = t.text("Name")?;
                if t.num("Type")? == 1 && re!(r"(?i)^EndNote Cwyw[\w ().-]*\.dotm$").is_match(&n) {
                    ensure!(name.replace(n).is_none(), "Duplicate CWYW templates")
                }
            }
            if connected && let Some(t) = name {
                return Ok(t);
            }
            delay(250)
        }
        bail!("Enable the EndNote CWYW add-in and global template")
    }
}
fn fields(d: &Object) -> Result<V> {
    let all = d.obj("Fields")?;
    let mut fields = vec![];
    for i in 1..=all.num("Count")? {
        let f = all.item(i)?;
        let code = f.obj("Code")?.text("Text")?;
        if let Some(c) = re!(r"(?i)^\s*(ADDIN\s+EN\.(?:CITE|REFLIST))(?:\s|<|$)").captures(&code) {
            fields.push(json!({"code":&c[1],"word_type":f.num("Type")?,"result":f.obj("Result")?.text("Text")?,"locked":f.flag("Locked")?}))
        }
    }
    Ok(
        json!({"fields":fields,"temporary":temporary::temps(&d.obj("Content")?.text("Text")?).map(|m|m.as_str()).collect::<Vec<_>>()}),
    )
}
fn settle(d: &Object) -> Result<u128> {
    let start = Instant::now();
    let mut last = None;
    let mut repeats = 0;
    while start.elapsed().as_secs() < 45 {
        let mut ms = 500;
        if let (Ok(body), Ok(n)) = (
            d.obj("Content").and_then(|c| c.text("Text")),
            d.count("Fields"),
        ) && n >= 2
            && temporary::temps(&body).next().is_none()
        {
            if body.len() <= 50000 && n <= 50 {
                ms = 200
            }
            let current = (body, n);
            if last.as_ref() == Some(&current) {
                repeats += 1;
                if repeats >= 3 {
                    return Ok(start.elapsed().as_millis());
                }
            } else {
                repeats = 0
            }
            last = Some(current);
        } else {
            last = None;
            repeats = 0
        }
        delay(ms);
    }
    bail!("CWYW did not finish. Check the open library, dialogs and delimiters")
}
fn format(app: &Object, d: &Object, target: &str, round: bool, r: &mut V) -> Result<()> {
    app.sole(d, target)?;
    let track = d.flag("TrackRevisions")?;
    if !target.is_empty() {
        ensure!(d.num("ProtectionType")? == -1, "Protected working copy");
        if track {
            d.set("TrackRevisions", false)?
        }
    }
    r["stage"] = json!("CWYW setup");
    r["template"] = json!(app.template()?);
    r["cwyw_connected"] = json!(true);
    let folder = Path::new(target).parent().unwrap_or(Path::new("."));
    if round {
        r["before"] = fields(d)?;
        r["stage"] = json!("ENUnformatCitations");
        app.sole(d, target)?;
        d.select_start()?;
        app.call("Run", &mut ["ENUnformatCitations".into()])?;
        let start = Instant::now();
        loop {
            delay(400);
            let check = fields(d)?;
            if check["fields"] == json!([]) && check["temporary"] != json!([]) {
                r["unformatted"] = check;
                break;
            }
            ensure!(
                start.elapsed().as_secs() < 25,
                "CWYW did not unformat all citations"
            )
        }
        app.sole(d, target)?;
        d.select_start()?;
        d.save(app)?;
        let mut out = fs::File::create_new(folder.join("unformatted.docx"))?;
        std::io::copy(&mut fs::File::open(target)?, &mut out)?;
    }
    r["stage"] = json!("ENFormatBibliography");
    app.sole(d, target)?;
    let refresh = Instant::now();
    app.call("Run", &mut ["ENFormatBibliography".into()])?;
    r["macro_ms"] = json!(refresh.elapsed().as_millis());
    r["macro_callable"] = json!(true);
    if !target.is_empty() {
        r["stage"] = json!("save");
        r["format_wait_ms"] = json!(settle(d)?);
        app.sole(d, target)?;
        if track != d.flag("TrackRevisions")? {
            d.set("TrackRevisions", track)?
        }
        ensure!(
            track == d.flag("TrackRevisions")?,
            "Cannot restore Track Changes"
        );
        let save = Instant::now();
        d.save(app)?;
        r["save_ms"] = json!(save.elapsed().as_millis());
        if round {
            r["after"] = fields(d)?;
        }
        if round || r["action"] == "Render" {
            let pdf = folder.join("formatted.pdf");
            ensure!(!pdf.exists(), "Existing PDF");
            d.call(
                "ExportAsFixedFormat",
                &mut [pdf.to_str().context("Invalid PDF path")?.into(), 17.into()],
            )?;
        }
        r["saved"] = json!(true);
    }
    Ok(())
}
pub fn run(a: &V, r: &mut V) -> Result<()> {
    let target = s(&a["document"]);
    let round = a["action"] == "Roundtrip";
    if a["action"] == "WordProbe" {
        ensure!(target.is_empty(), "Probe requires a blank document")
    } else {
        local(target)?;
        let verify = !s(&a["library"]).is_empty()
            && re!(r"(?i)\\en-verify-[a-z0-9_-]+\\cwyw-test-copy\.docx$").is_match(target);
        let valid = verify
            || (!round && re!(r"(?i)\\en-work-[a-z0-9_-]+\\bridge-copy\.docx$").is_match(target));
        ensure!(valid, "Word requires a disposable bridge copy");
    }
    r["stage"] = json!("Word COM");
    r["saved"] = json!(false);
    if a["library"].is_null() {
        endnote_id()?;
    }
    r["endnote_running"] = json!(true);
    let app = Object(unsafe {
        CoCreateInstance(
            &CLSIDFromProgID(w!("Word.Application"))?,
            None,
            CLSCTX_LOCAL_SERVER,
        )?
    });
    ensure!(
        !app.flag("Visible")?
            && app.count("ProtectedViewWindows")? == 0
            && app.count("Documents")? == 0,
        "Word did not supply a fresh session"
    );
    let mut current = None;
    let work = (|| -> Result<()> {
        r["word_version"] = json!(app.text("Version")?);
        app.set("DisplayAlerts", 0)?;
        app.obj("WordBasic")?
            .call("DisableAutoMacros", &mut [1.into()])?;
        let docs = app.obj("Documents")?;
        current = Some(Object(IDispatch::try_from(&docs.call("Add", &mut [])?)?));
        app.sole(current.as_ref().unwrap(), "")?;
        if !target.is_empty() {
            r["stage"] = json!("open");
            let security = app.num("AutomationSecurity")?;
            let opts = app.obj("Options")?;
            let links = opts.flag("UpdateLinksAtOpen")?;
            app.set("AutomationSecurity", 3)?;
            let open = (|| -> Result<()> {
                opts.set("UpdateLinksAtOpen", false)?;
                current.as_ref().unwrap().call("Close", &mut [0.into()])?;
                current = None;
                let start = Instant::now();
                let v = docs.call(
                    "Open",
                    &mut [target.into(), false.into(), false.into(), false.into()],
                )?;
                r["open_ms"] = json!(start.elapsed().as_millis());
                current = Some(Object(IDispatch::try_from(&v)?));
                Ok(())
            })();
            let reset = app.set("AutomationSecurity", security);
            opts.set("UpdateLinksAtOpen", links)?;
            reset?;
            open?;
        }
        if a["action"] == "Profile" {
            let doc = current.as_ref().context("Missing document")?;
            app.template()?;
            let mut runs = vec![];
            for _ in 0..3 {
                app.sole(doc, target)?;
                doc.select_start()?;
                let start = Instant::now();
                app.call("Run", &mut ["ENFormatBibliography".into()])?;
                let ms = start.elapsed().as_millis();
                let settle_ms = settle(doc)?;
                let save = Instant::now();
                doc.save(&app)?;
                runs.push(json!({"macro_ms":ms,"settle_ms":settle_ms,"save_ms":save.elapsed().as_millis()}));
            }
            r["runs"] = json!(runs);
            r["saved"] = json!(true);
            return Ok(());
        }
        format(
            &app,
            current.as_ref().context("No document")?,
            target,
            round,
            r,
        )
    })();
    let cleanup = (|| -> Result<()> {
        if let Some(doc) = current.take() {
            doc.call("Close", &mut [0.into()])?;
        }
        let _ = app
            .obj("WordBasic")?
            .call("DisableAutoMacros", &mut [0.into()]);
        if app.count("Documents")? == 0 && app.count("ProtectedViewWindows")? == 0 {
            app.call("Quit", &mut [0.into()])?;
        } else {
            app.set("Visible", true)?;
            bail!("Unexpected document. Word left open")
        }
        Ok(())
    })();
    work?;
    cleanup?;
    r["stage"] = json!("complete");
    Ok(())
}
