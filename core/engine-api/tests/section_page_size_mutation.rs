//! 整合測試：M6.1 `SetSectionProperties` 紙張絕對尺寸（`page_width_pt`／`page_height_pt`）
//! 寫入 `w:pgSz/@w:w` 與 `@w:h`、顯示列表頁面尺寸即時重排、存檔落盤、非法尺寸誠實拒絕與 Undo/Redo 還原。

use quire_engine::{Engine, Mutation, PageOrientation, SectionPropsPatch};

fn sample_docx() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/e_tblborder_probe.docx"
    );
    std::fs::read(path).expect("讀取 fixtures/e_tblborder_probe.docx 失敗")
}

fn settle(engine: &mut Engine) {
    while !engine.is_settled() {
        engine.reflow_step_json();
    }
}

#[test]
fn set_section_page_size_updates_display_list_xml_and_undo_redo() {
    let mut engine = Engine::from_docx_bytes(&sample_docx()).expect("開啟範例檔失敗");
    settle(&mut engine);

    let orig_dl = engine.page_display_list(0).expect("應有第 0 頁");
    let orig_w = orig_dl.width_pt;
    let orig_h = orig_dl.height_pt;

    // 1. 透過 JSON 介面套用 US Letter（612 × 792 pt = 12240 × 15840 twips）
    let letter_op: Mutation = serde_json::from_str(
        r#"{
            "SetSectionProperties": {
                "section_id": 0,
                "patch": {
                    "page_width_pt": 612.0,
                    "page_height_pt": 792.0
                }
            }
        }"#,
    )
    .expect("JSON 反序列化 SectionPropsPatch 失敗");
    engine
        .apply_mutation(letter_op)
        .expect("套用 Letter 紙張尺寸應成功");
    settle(&mut engine);

    let dl_letter = engine.page_display_list(0).expect("套用後應有第 0 頁");
    assert!(
        (dl_letter.width_pt - 612.0).abs() < 0.5,
        "Letter 寬應約 612pt，實得 {}",
        dl_letter.width_pt
    );
    assert!(
        (dl_letter.height_pt - 792.0).abs() < 0.5,
        "Letter 高應約 792pt，實得 {}",
        dl_letter.height_pt
    );

    // 2. 存檔重開仍維持 Letter 尺寸
    let saved_bytes = engine.save_docx().expect("save_docx 失敗");
    let mut reopened = Engine::from_docx_bytes(&saved_bytes).expect("重開存檔失敗");
    settle(&mut reopened);
    let dl_reopened = reopened.page_display_list(0).expect("重開後應有第 0 頁");
    assert!((dl_reopened.width_pt - 612.0).abs() < 0.5);
    assert!((dl_reopened.height_pt - 792.0).abs() < 0.5);

    // 3. 同時設定 A3 並指定橫向（Landscape → 寬 1190.55pt × 高 841.89pt）
    engine
        .apply_mutation(Mutation::SetSectionProperties {
            section_id: 0,
            patch: SectionPropsPatch {
                page_width_pt: Some(841.89),
                page_height_pt: Some(1190.55),
                orientation: Some(PageOrientation::Landscape),
                ..Default::default()
            },
        })
        .expect("套用 A3 橫向應成功");
    settle(&mut engine);
    let dl_a3_land = engine.page_display_list(0).expect("A3 橫向應有第 0 頁");
    assert!(
        dl_a3_land.width_pt > dl_a3_land.height_pt,
        "橫向應寬大於高，實得 {}×{}",
        dl_a3_land.width_pt,
        dl_a3_land.height_pt
    );
    assert!((dl_a3_land.width_pt - 1190.55).abs() < 1.0);
    assert!((dl_a3_land.height_pt - 841.89).abs() < 1.0);

    // 4. 非法尺寸（<= 0 或比邊距更窄）誠實拒絕且不污染狀態
    let bad_zero = engine.apply_mutation(Mutation::SetSectionProperties {
        section_id: 0,
        patch: SectionPropsPatch {
            page_width_pt: Some(0.0),
            ..Default::default()
        },
    });
    assert!(bad_zero.is_err(), "0pt 寬度應被拒絕");

    let bad_tiny = engine.apply_mutation(Mutation::SetSectionProperties {
        section_id: 0,
        patch: SectionPropsPatch {
            page_width_pt: Some(10.0),
            ..Default::default()
        },
    });
    assert!(bad_tiny.is_err(), "小於左右邊距的紙寬應被拒絕");

    // 5. Undo × 2 回到原始尺寸，Redo 回到 Letter
    engine.undo().expect("Undo A3 失敗");
    settle(&mut engine);
    let dl_u1 = engine.page_display_list(0).unwrap();
    assert!((dl_u1.width_pt - 612.0).abs() < 0.5);
    assert!((dl_u1.height_pt - 792.0).abs() < 0.5);

    engine.undo().expect("Undo Letter 失敗");
    settle(&mut engine);
    let dl_u2 = engine.page_display_list(0).unwrap();
    assert!((dl_u2.width_pt - orig_w).abs() < 0.5);
    assert!((dl_u2.height_pt - orig_h).abs() < 0.5);

    engine.redo().expect("Redo Letter 失敗");
    settle(&mut engine);
    let dl_r1 = engine.page_display_list(0).unwrap();
    assert!((dl_r1.width_pt - 612.0).abs() < 0.5);
    assert!((dl_r1.height_pt - 792.0).abs() < 0.5);
}
