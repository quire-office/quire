//! 缺陷 4 考卷：段落縮排正逆游標同尺互逆契約（`caret_at(caret_rect(pos)) == pos`）。
//!
//! 驗證三端同尺（顯示列表發射／正向 `caret_rect`／反向 `caret_at` 皆經由
//! `quire_layout::ParaGrid::line_indent_pt` 同一把尺）：
//! 1. PM 實測基線場景（縮排 54pt：`left=36pt + first_line=18pt`）：
//!    `caret_rect(0, 0)` 落地於 `margin_left + 54pt`（`sample.docx` 為 `126pt`），
//!    點擊 `(x_pt + 0.5, y_pt + 0.5)` 必須反查回 `cp = 0`（修前偏移為 `cp = 8`）；
//!    點擊左側縮排空白處 `(margin_left + 0.5, y_pt + 0.5)` 亦夾緊回 `cp = 0`。
//! 2. 五態逐 `cp` 互逆（涵蓋單行與長段自動換行之首行＋續行）：
//!    - 未縮排
//!    - 僅左縮排（`left = 36pt`）
//!    - 僅首行縮排（`first_line = 24pt`）
//!    - 首行＋左縮排（`left = 36pt, first_line = 18pt`）
//!    - 懸掛縮排（`left = 36pt, first_line = -18pt`）
//!
//! 鑑別力回塞鎖（比照 `U4F_CARET_AT_BUGGY` 既有口徑）：
//! - 正常態：全綠。
//! - `W_IND_CARET_AT_BUGGY=1`：`caret_at` 退回修前未扣縮排狀態 ⇒ 本卷必紅。

use quire_engine::{DocPos, DrawItem, Engine, Mutation, ParaPropsPatch, SubDocTarget};
use serde_json::Value;
use std::path::Path;

fn sample_docx_bytes() -> Vec<u8> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("fixtures/sample.docx");
    std::fs::read(p).expect("讀取 fixtures/sample.docx 失敗")
}

fn caret_rect(eng: &Engine, para: usize, cp: usize) -> (usize, f32, f32, f32) {
    let raw = eng
        .caret_rect_json(para, cp)
        .unwrap_or_else(|| panic!("caret_rect_json({para}, {cp}) 不應回傳 None"));
    let v: Value = serde_json::from_str(&raw).expect("解析 caret_rect JSON 失敗");
    (
        v["page"].as_u64().unwrap() as usize,
        v["x_pt"].as_f64().unwrap() as f32,
        v["y_pt"].as_f64().unwrap() as f32,
        v["height_pt"].as_f64().unwrap() as f32,
    )
}

fn caret_at(eng: &Engine, page: usize, x_pt: f32, y_pt: f32) -> (usize, usize) {
    let raw = eng
        .caret_at_json(page, x_pt, y_pt)
        .unwrap_or_else(|| panic!("caret_at_json({page}, {x_pt}, {y_pt}) 不應回傳 None"));
    let v: Value = serde_json::from_str(&raw).expect("解析 caret_at JSON 失敗");
    (
        v["para"].as_u64().unwrap() as usize,
        v["cp"].as_u64().unwrap() as usize,
    )
}

fn first_text_x(eng: &Engine) -> f32 {
    let dl = eng.page_display_list(0).expect("page 0");
    dl.items
        .iter()
        .find_map(|it| match it {
            DrawItem::Text { x, .. } => Some(*x),
            _ => None,
        })
        .expect("至少應有一個文字發射項")
}

/// 驗證指定段落從 `cp = 0` 到段尾的每一個碼點皆滿足 `caret_at(caret_rect(para, cp)) == (para, cp)`。
fn assert_para_roundtrip_all_cp(eng: &Engine, para: usize, label: &str) {
    let text = eng
        .paragraph_text(para)
        .unwrap_or_else(|| panic!("{label}：段落 {para} 不存在"));
    let total_cp = text.chars().count();
    assert!(total_cp > 0, "{label}：受測段落不得為空");

    let mut mismatches = Vec::new();
    for cp in 0..=total_cp {
        let (page, x_pt, y_pt, _h) = caret_rect(eng, para, cp);
        let (got_para, got_cp) = caret_at(eng, page, x_pt, y_pt + 0.5);
        if got_para != para || got_cp != cp {
            mismatches.push(format!(
                "cp={cp} → caret_rect=(p{page}, x={x_pt:.2}, y={y_pt:.2}) → caret_at=({got_para}, {got_cp})"
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{label} 逐 cp 互逆契約破裂（共 {}/{} 處）：\n{}",
        mismatches.len(),
        total_cp + 1,
        mismatches.join("\n")
    );
}

/// 燈 1：還原 PM 實測場景（段落縮排 54pt：left 36pt ＋ first_line 18pt）。
/// 驗證三端同尺（顯示列表 x == caret_rect.x == base + 54pt），且點擊
/// `(x_pt + 0.5, y_pt + 0.5)` 反查回 `cp = 0`（非修前偏移的 `cp = 8`）。
#[test]
fn pm_baseline_54pt_indent_caret_click_returns_cp0() {
    let mut eng = Engine::from_docx_bytes(&sample_docx_bytes()).expect("開檔失敗");
    let base_rect = caret_rect(&eng, 0, 0);

    eng.apply_mutation(Mutation::SetParagraphStyle {
        target: SubDocTarget::Body,
        para_range: 0..=0,
        patch: ParaPropsPatch {
            indent_left_pt: Some(36.0),
            first_line_indent_pt: Some(18.0),
            ..Default::default()
        },
    })
    .expect("套用 54pt 縮排失敗");

    let (page, x_pt, y_pt, _) = caret_rect(&eng, 0, 0);
    let disp_x = first_text_x(&eng);

    assert!(
        ((x_pt - base_rect.1) - 54.0).abs() < 0.2,
        "正向游標應右移 54pt：base={}，shifted={}",
        base_rect.1,
        x_pt
    );
    assert!(
        (x_pt - disp_x).abs() < 0.2,
        "正向游標 x ({x_pt}) 與顯示列表首項 x ({disp_x}) 必須同尺"
    );

    // PM 實測點：caretRect(0,0) 右側 0.5pt（例如 x=126.5, y=72.5）必須回到 cp=0。
    let (got_para, got_cp) = caret_at(&eng, page, x_pt + 0.5, y_pt + 0.5);
    assert_eq!(
        (got_para, got_cp),
        (0, 0),
        "縮排 54pt 後點擊首字處 ({}, {}) 必須回 (0, 0)，實測 ({got_para}, {got_cp})",
        x_pt + 0.5,
        y_pt + 0.5
    );

    // 點擊左側縮排空白處（例如 x=72.5, y=72.5）應夾緊回該行起點 cp=0。
    let (left_para, left_cp) = caret_at(&eng, page, base_rect.1 + 0.5, y_pt + 0.5);
    assert_eq!(
        (left_para, left_cp),
        (0, 0),
        "點擊左側縮排空白區應夾緊回 (0, 0)，實測 ({left_para}, {left_cp})"
    );
}

/// 燈 2：五種縮排態（未縮排／僅左／僅首行／首行+左／懸掛）在單行與多行自動換行
/// （同時檢驗首行 `is_first_line=true` 與續行 `is_first_line=false`）下，
/// 逐碼點 `caret_at(caret_rect(pos)) == pos` 互逆契約全面成立。
#[test]
fn five_indent_modes_caret_roundtrip_single_and_multiline() {
    // 準備一段足以在標準 A4/Letter 版心自動折成至少 2 行的長文，
    // 確保首行與續行各自的縮排幾何（尤其僅首行、首行+左、懸掛三態）皆被實測覆蓋。
    let long_text = "Quire 段落縮排正逆游標同尺互逆測試：這是一段刻意寫長以確保在標準版心下自動換行成多行的正文，用來驗證首行縮排、左縮排與懸掛縮排在首行與續行上每個字元都能精確互逆。The quick brown fox jumps over the lazy dog 0123456789.";

    let modes: [(&str, Option<ParaPropsPatch>, f32, f32); 5] = [
        ("未縮排", None, 0.0, 0.0),
        (
            "僅左縮排 (left=36pt)",
            Some(ParaPropsPatch {
                indent_left_pt: Some(36.0),
                ..Default::default()
            }),
            36.0,
            36.0,
        ),
        (
            "僅首行縮排 (firstLine=24pt)",
            Some(ParaPropsPatch {
                first_line_indent_pt: Some(24.0),
                ..Default::default()
            }),
            24.0,
            0.0,
        ),
        (
            "首行+左縮排 (left=36pt, firstLine=18pt)",
            Some(ParaPropsPatch {
                indent_left_pt: Some(36.0),
                first_line_indent_pt: Some(18.0),
                ..Default::default()
            }),
            54.0,
            36.0,
        ),
        (
            "懸掛縮排 (left=36pt, hanging=18pt)",
            Some(ParaPropsPatch {
                indent_left_pt: Some(36.0),
                first_line_indent_pt: Some(-18.0),
                ..Default::default()
            }),
            18.0,
            36.0,
        ),
    ];

    let base_bytes = sample_docx_bytes();
    let plain = Engine::from_docx_bytes(&base_bytes).expect("開檔失敗");
    let margin_x = caret_rect(&plain, 0, 0).1;

    for (label, patch, expected_first_shift, expected_cont_shift) in modes {
        // A) 單行原始段（sample.docx 第 0 段）
        let mut eng_single = Engine::from_docx_bytes(&base_bytes).expect("開檔失敗");
        if let Some(p) = patch.clone() {
            eng_single
                .apply_mutation(Mutation::SetParagraphStyle {
                    target: SubDocTarget::Body,
                    para_range: 0..=0,
                    patch: p,
                })
                .unwrap_or_else(|e| panic!("{label}（單行）套用失敗：{e}"));
        }
        let r0 = caret_rect(&eng_single, 0, 0);
        assert!(
            ((r0.1 - margin_x) - expected_first_shift).abs() < 0.2,
            "{label}（單行）首行位移期望 +{expected_first_shift}pt，實測 {}pt",
            r0.1 - margin_x
        );
        assert_para_roundtrip_all_cp(&eng_single, 0, &format!("{label}·單行"));

        // B) 多行自動換行長段（以真 Mutation::InsertText 落地進 XML，確認首行與續行各自使用正確縮排且全 cp 互逆）
        let mut eng_multi = Engine::from_docx_bytes(&base_bytes).expect("開檔失敗");
        eng_multi
            .apply_mutation(Mutation::InsertText {
                target: SubDocTarget::Body,
                pos: DocPos { para: 0, cp: 0 },
                text: long_text.to_string(),
                style_override: None,
            })
            .expect("插入多行長文失敗");
        if let Some(p) = patch {
            eng_multi
                .apply_mutation(Mutation::SetParagraphStyle {
                    target: SubDocTarget::Body,
                    para_range: 0..=0,
                    patch: p,
                })
                .unwrap_or_else(|e| panic!("{label}（多行）套用失敗：{e}"));
        }

        // 確認確實折成至少兩行，並查出第二行第一個字元的 cp 與 x 位移。
        let first_y = caret_rect(&eng_multi, 0, 0).2;
        let total_cp = eng_multi.paragraph_text(0).unwrap().chars().count();
        let second_line_cp = (1..=total_cp)
            .find(|&cp| (caret_rect(&eng_multi, 0, cp).2 - first_y).abs() > 1.0)
            .unwrap_or_else(|| panic!("{label}：長段必須折成至少兩行以覆蓋續行縮排"));

        // 驗證首行起點與續行起點（注意：caret_rect 對續行首字元的前一個邊界 cp 會歸首行行尾，
        // 故續行實際位移由頁內第 2 行行首發射項比對，或由續行內字元反查驗證）。
        let dl = eng_multi.page_display_list(0).expect("page 0");
        let text_xs_on_second_y: Vec<f32> = dl
            .items
            .iter()
            .filter_map(|it| match it {
                DrawItem::Text { x, y, .. }
                    if (*y - caret_rect(&eng_multi, 0, second_line_cp).2).abs() < 0.5 =>
                {
                    Some(*x)
                }
                _ => None,
            })
            .collect();
        let second_line_x = text_xs_on_second_y
            .into_iter()
            .fold(f32::INFINITY, f32::min);
        assert!(
            ((second_line_x - margin_x) - expected_cont_shift).abs() < 0.2,
            "{label}（多行）續行位移期望 +{expected_cont_shift}pt，實測 {}pt",
            second_line_x - margin_x
        );

        assert_para_roundtrip_all_cp(&eng_multi, 0, &format!("{label}·多行"));
    }
}
