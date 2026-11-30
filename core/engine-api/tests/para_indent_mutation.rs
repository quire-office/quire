//! 段落縮排寫回閉環測試（`ParaPropsPatch` 三欄：`indent_left_pt`／`indent_right_pt`／`first_line_indent_pt`）
//! 驗證：SetParagraphStyle → 顯示列表 x 座標與游標 x_pt 真實位移 → 存檔 XML 落地 `<w:ind>` → Undo/Redo 逐位可逆。

use quire_engine::{DrawItem, Engine, Mutation, ParaPropsPatch, SubDocTarget};
use quire_ooxml::ZipBundle;
use std::path::Path;

fn sample_docx_bytes() -> Vec<u8> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("fixtures/sample.docx");
    std::fs::read(p).expect("read fixtures/sample.docx")
}

fn first_text_x(engine: &Engine) -> f32 {
    let dl = engine.page_display_list(0).expect("page 0");
    dl.items
        .iter()
        .find_map(|it| match it {
            DrawItem::Text { x, .. } => Some(*x),
            _ => None,
        })
        .expect("at least one text item")
}

fn document_xml_of(docx: &[u8]) -> String {
    let b = ZipBundle::open(docx).expect("open saved docx");
    let raw = b.entry("word/document.xml").unwrap().decoded().unwrap();
    String::from_utf8(raw).unwrap()
}

#[test]
fn indent_left_and_first_line_shift_display_caret_save_and_undo() {
    let bytes = sample_docx_bytes();
    let mut eng = Engine::from_docx_bytes(&bytes).expect("open");

    let base_x = first_text_x(&eng);
    let base_caret: serde_json::Value =
        serde_json::from_str(&eng.caret_rect_json(0, 0).unwrap()).unwrap();
    let base_caret_x = base_caret["x_pt"].as_f64().unwrap() as f32;

    // 1) 設定左縮排 36pt (720 twips) + 首行縮排 18pt (360 twips)（同步驗證 JSON 反序列化契約）
    let mut_json = serde_json::json!({
        "SetParagraphStyle": {
            "target": "Body",
            "para_range": { "start": 0, "end": 0 },
            "patch": {
                "indent_left_pt": 36.0,
                "first_line_indent_pt": 18.0
            }
        }
    })
    .to_string();
    let m1: Mutation = serde_json::from_str(&mut_json).expect("deserialize SetParagraphStyle");
    eng.apply_mutation(m1)
        .expect("apply indent_left + first_line");

    let shifted_x = first_text_x(&eng);
    assert!(
        ((shifted_x - base_x) - 54.0).abs() < 0.2,
        "expected +54pt shift (36+18), got base={base_x}, shifted={shifted_x}"
    );
    let shifted_caret: serde_json::Value =
        serde_json::from_str(&eng.caret_rect_json(0, 0).unwrap()).unwrap();
    let shifted_caret_x = shifted_caret["x_pt"].as_f64().unwrap() as f32;
    assert!(
        ((shifted_caret_x - base_caret_x) - 54.0).abs() < 0.2,
        "expected caret +54pt shift, got base={base_caret_x}, shifted={shifted_caret_x}"
    );

    // 2) 存檔 XML 含 <w:ind w:left="720" w:firstLine="360"/>
    let saved = eng.save_docx().expect("save");
    let xml = document_xml_of(&saved);
    assert!(xml.contains(r#"w:left="720""#), "xml missing w:left=720");
    assert!(
        xml.contains(r#"w:firstLine="360""#),
        "xml missing w:firstLine=360"
    );

    // 3) 單獨更新右縮排 24pt (480 twips)，既有 left/firstLine 必須保留
    eng.apply_mutation(Mutation::SetParagraphStyle {
        target: SubDocTarget::Body,
        para_range: 0..=0,
        patch: ParaPropsPatch {
            indent_right_pt: Some(24.0),
            ..Default::default()
        },
    })
    .expect("apply indent_right");
    let xml2 = document_xml_of(&eng.save_docx().unwrap());
    assert!(xml2.contains(r#"w:left="720""#), "left lost");
    assert!(xml2.contains(r#"w:right="480""#), "right missing");
    assert!(xml2.contains(r#"w:firstLine="360""#), "firstLine lost");

    // 4) 負值首行縮排 → 寫入 w:hanging 並清除 w:firstLine
    eng.apply_mutation(Mutation::SetParagraphStyle {
        target: SubDocTarget::Body,
        para_range: 0..=0,
        patch: ParaPropsPatch {
            first_line_indent_pt: Some(-18.0),
            ..Default::default()
        },
    })
    .expect("apply hanging");
    let xml3 = document_xml_of(&eng.save_docx().unwrap());
    assert!(xml3.contains(r#"w:hanging="360""#), "hanging missing");
    assert!(!xml3.contains("w:firstLine"), "firstLine not cleared");
    let hang_x = first_text_x(&eng);
    assert!(
        ((hang_x - base_x) - 18.0).abs() < 0.2,
        "expected 36 - 18 = +18pt shift, got {}",
        hang_x - base_x
    );

    // 5) 三步 Undo 完整還原基線 x，再 Redo 回到懸掛縮排
    for _ in 0..3 {
        eng.undo().expect("undo");
    }
    assert!(
        (first_text_x(&eng) - base_x).abs() < 0.1,
        "undo did not restore base_x"
    );
    for _ in 0..3 {
        eng.redo().expect("redo");
    }
    assert!(
        ((first_text_x(&eng) - base_x) - 18.0).abs() < 0.2,
        "redo did not restore hanging indent"
    );
}
