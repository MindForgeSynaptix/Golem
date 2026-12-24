//! Nástroj `read` čte dokumenty přes skutečný program `golem-doc`.

use std::io::Write;
use std::path::{Path, PathBuf};

use golem_tools::doc::DocReader;
use golem_tools::{Tool, ToolContext};
use serde_json::json;

fn reader() -> DocReader {
    let pdfium = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model/bin/pdfium/bin/pdfium.dll");
    DocReader { exe: env!("CARGO_BIN_EXE_golem-doc").into(), pdfium }
}

fn office(path: &Path, parts: &[(&str, &str)]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, xml) in parts {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(xml.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

/// Nejmenší platné PDF s jednou stranou a textem.
fn pdf(text: &str) -> Vec<u8> {
    let stream = format!("BT /F1 24 Tf 40 100 Td ({text}) Tj ET");
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 200]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>".into(),
        format!("<</Length {}>>stream\n{stream}\nendstream", stream.len()),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".into(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj{o}endobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(b"xref\n0 6\n0000000000 65535 f \n");
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer<</Size 6/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF").bytes());
    out
}

fn project(name: &str) -> (ToolContext, PathBuf) {
    let dir = std::env::temp_dir().join(format!("golem-dok-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut ctx = ToolContext::new(&dir);
    ctx.docs = Some(reader());
    ctx.vision = Some(dir.join("blobs"));
    (ctx, dir)
}

#[tokio::test]
async fn office_documents() {
    let (mut ctx, dir) = project("office");
    let word = r#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>Smlouva č. 7</w:t></w:r></w:p></w:body></w:document>"#;
    office(&dir.join("a.docx"), &[("word/document.xml", word)]);
    let slide = |t: &str| format!(r#"<p:sld xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:sld>"#);
    office(&dir.join("b.pptx"), &[("ppt/slides/slide10.xml", &slide("deset")), ("ppt/slides/slide2.xml", &slide("dva"))]);
    let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let m = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    office(
        &dir.join("c.xlsx"),
        &[
            ("_rels/.rels", &format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{r}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
            ("xl/workbook.xml", &format!(r#"<workbook xmlns="{m}" xmlns:r="{r}"><sheets><sheet name="Mzdy" sheetId="1" r:id="rId1"/></sheets></workbook>"#)),
            ("xl/_rels/workbook.xml.rels", &format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{r}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{r}/styles" Target="styles.xml"/></Relationships>"#)),
            ("xl/styles.xml", &format!(r#"<styleSheet xmlns="{m}"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>"#)),
            ("xl/worksheets/sheet1.xml", &format!(r#"<worksheet xmlns="{m}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Den</t></is></c><c r="B1" t="inlineStr"><is><t>Kč</t></is></c></row><row r="2"><c r="A2" s="1"><v>46014</v></c><c r="B2"><v>1250.5</v></c></row></sheetData></worksheet>"#)),
        ],
    );
    let read = golem_tools::fs::ReadTool::new();
    let mut text = async |p: &str| read.run(json!({"path": p}), &mut ctx).await.unwrap().as_text();
    assert_eq!(text("a.docx").await, "1\tSmlouva č. 7\n2\t\n");
    let slides = text("b.pptx").await;
    assert!(slides.find("dva").unwrap() < slides.find("deset").unwrap(), "{slides}");
    let sheet = text("c.xlsx").await;
    assert!(sheet.contains("List Mzdy (2 řádků, 2 sloupců)") && sheet.contains("| 2025-12-23 | 1250.5 |"), "{sheet}");
    std::fs::write(dir.join("d.docx"), "nic").unwrap();
    let err = read.run(json!({"path": "d.docx"}), &mut ctx).await.unwrap_err().to_string();
    assert!(err.contains("není platný dokument"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn pdf_text_and_page_image() {
    if !reader().pdfium.is_file() {
        eprintln!("přeskočeno: chybí pdfium (golem models install docs)");
        return;
    }
    let (mut ctx, dir) = project("pdf");
    std::fs::write(dir.join("a.pdf"), pdf("Ahoj Golem")).unwrap();
    let read = golem_tools::fs::ReadTool::new();
    let text = read.run(json!({"path": "a.pdf"}), &mut ctx).await.unwrap().as_text();
    assert!(text.contains("## Strana 1") && text.contains("Ahoj Golem"), "{text}");
    std::fs::write(dir.join("sken.pdf"), pdf("")).unwrap();
    let scan = reader().text(&dir.join("sken.pdf")).unwrap();
    assert!(scan.lines().any(|l| l == golem_tools::doc::NO_TEXT), "{scan}");
    let page = read.run(json!({"path": "a.pdf", "page": 1}), &mut ctx).await.unwrap();
    assert_eq!(page.content.len(), 2);
    let err = read.run(json!({"path": "a.pdf", "page": 5}), &mut ctx).await.unwrap_err().to_string();
    assert!(err.contains("strany 1 až 1"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}
