use super::*;
pub fn write(dir: &Path, report: &V) -> Result<()> {
    if !array(&report["issues"]).is_empty() {
        sheet(dir, array(&report["issues"]))?;
    }
    let mut f = File::create_new(dir.join("Validation_Report.json"))?;
    serde_json::to_writer_pretty(&mut f, report)?;
    let mut html = String::from(
        "<!doctype html><meta charset=utf-8><title>EndNote 核验报告</title><style>body{font:16px system-ui;color:#18304a;max-width:960px;margin:5vh auto}section{background:#eef5f8;padding:18px}li{padding:10px;overflow-wrap:anywhere}h1{color:#09695d}</style><h1>EndNote 文献核验</h1><section>",
    );
    for (k, v) in report["summary"].as_object().unwrap() {
        html.push_str(&format!(
            "<p><b>{k}</b>　{}</p>",
            doc::escape(&v.to_string())
        ))
    }
    html.push_str("</section><h2>待校对项目</h2><ol>");
    for v in array(&report["issues"]) {
        html.push_str(&format!("<li>{}</li>", doc::escape(&v.to_string())))
    }
    html.push_str("</ol>");
    File::create_new(dir.join("Validation_Report.html"))?.write_all(html.as_bytes())?;
    Ok(())
}

fn sheet(dir: &Path, issues: &[V]) -> Result<()> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    let mut zip = ZipWriter::new(File::create_new(dir.join("Unresolved_References.xlsx"))?);
    let mut part = |name: &str, xml: &str| -> Result<()> {
        Document::parse(xml)?;
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(xml.as_bytes())?;
        Ok(())
    };
    part(
        "[Content_Types].xml",
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
    )?;
    let rel = |ty: &str, file: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{ty}" Target="{file}"/></Relationships>"#
        )
    };
    part("_rels/.rels", &rel("officeDocument", "xl/workbook.xml"))?;
    part(
        "xl/_rels/workbook.xml.rels",
        &rel("worksheet", "worksheets/sheet1.xml"),
    )?;
    part(
        "xl/workbook.xml",
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="待校对文献" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
    )?;
    let mut xml=r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews><cols><col min="1" max="2" width="16" customWidth="1"/><col min="3" max="3" width="38" customWidth="1"/><col min="4" max="5" width="80" customWidth="1"/></cols><sheetData>"#.to_string();
    let mut row = |cells: [String; 5]| {
        xml.push_str("<row>");
        for c in cells {
            let text = doc::escape(&take(&c.replace(doc::OBJ, "[域]"), 15000));
            xml.push_str(&format!(r#"<c t="inlineStr"><is><t>{text}</t></is></c>"#))
        }
        xml.push_str("</row>")
    };
    row(["编号", "原稿段落", "原因", "原文或期望值", "候选记录"].map(str::to_owned));
    for v in issues {
        let value = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| v.get(*k).filter(|x| !x.is_null()))
                .map(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_string())
                })
                .unwrap_or_default()
        };
        row([
            value(&["number", "numbers", "id"]),
            value(&["paragraph", "paragraphs"]),
            value(&["reason"]),
            value(&["raw", "text", "expected"]),
            value(&["candidate", "candidates"]),
        ])
    }
    xml.push_str(&format!(
        r#"</sheetData><autoFilter ref="A1:E{}"/></worksheet>"#,
        issues.len() + 1
    ));
    part("xl/worksheets/sheet1.xml", &xml)?;
    zip.finish()?;
    Ok(())
}
