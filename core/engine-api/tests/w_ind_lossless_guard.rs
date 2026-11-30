//! 外部縮排補丁交收覆核紅燈卷（11-30 agy 第二意見 ＋ PM 親測坐實）。
//!
//! 三條各自獨立，逐條都是「修前必紅、修後必綠」：
//!   1. `w_ind_patch_keeps_unknown_attributes`：`patch_ppr` 重組 `<w:ind>` 時必須保留
//!      未動的屬性（字元制 `w:firstLineChars`、Strict/RTL 的 `w:start`／`w:end`）。
//!      外部補丁只抽回 `left/right/firstLine/hanging` 四屬性重組＝**無損保證違規**
//!      （本倉第一原則：未建模的內容不得在存檔時消失）。
//!   2. `empty_para_patch_is_honestly_refused`：全 `None` 補丁必須像 `SetSectionProperties`
//!      一樣誠實拒絕。這條對應一條真實路徑：serde 預設**丟棄**未知欄位，所以「新外殼 JS
//!      ＋舊快取 wasm」窗口內送出的縮排 JSON 在舊 wasm 眼裡就是空補丁 → 舊實作回
//!      `ok:true` ＋推一筆空 Undo ＋把檔標髒，用戶看到「已套用」但 XML 零變化。
//!   3. `hanging_wins_over_first_line_per_ecma376`：ECMA-376 §17.3.1.12——`w:hanging`
//!      與 `w:firstLine` 同時存在時 `w:hanging` 優先。補丁的 `if/else if` 順序寫反，
//!      `w:firstLine="0" w:hanging="360"`（清單把繼承的首行縮排歸零改用懸掛）會被解成
//!      `Some(0.0)`，懸掛縮排整個消失。
//!
//! 口徑：`W_IND_BUGGY=1` 走「修前鏡像臂」（斷言反轉），證明考卷真有鑑別力。

use quire_engine::{Engine, Mutation, ParaPropsPatch, SubDocTarget};
use quire_ooxml::ZipBundle;
use std::path::Path;

fn buggy() -> bool {
    std::env::var("W_IND_BUGGY").is_ok_and(|v| v == "1")
}

fn sample_docx_bytes() -> Vec<u8> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("fixtures/sample.docx");
    std::fs::read(p).expect("read fixtures/sample.docx")
}

fn document_xml_of(docx: &[u8]) -> String {
    let b = ZipBundle::open(docx).expect("open saved docx");
    let raw = b.entry("word/document.xml").unwrap().decoded().unwrap();
    String::from_utf8(raw).unwrap()
}

/// 以 sample.docx 為容器，把**第 0 段**的 `<w:pPr>` 整顆換成指定內文後重開成 Engine。
/// （沿用本倉 `set_part` ＋ `save_docx` 的注入慣例，見 lib.rs 尾註展示檔同法。）
fn engine_with_first_para_ppr(ppr_inner: &str) -> Engine {
    let base = Engine::from_docx_bytes(&sample_docx_bytes()).expect("open sample");
    let xml = document_xml_of(&base.save_docx().expect("save baseline"));
    let anchor = xml.find("<w:p>").expect("sample 第 0 段為裸 <w:p>");
    let insert_at = anchor + "<w:p>".len();
    let (head, tail) = if xml[insert_at..].starts_with("<w:pPr/>") {
        (&xml[..insert_at], &xml[insert_at + "<w:pPr/>".len()..])
    } else if xml[insert_at..].starts_with("<w:pPr") {
        let end = xml[insert_at..]
            .find("</w:pPr>")
            .map(|k| insert_at + k + "</w:pPr>".len())
            .expect("封閉的 <w:pPr>");
        (&xml[..insert_at], &xml[end..])
    } else {
        (&xml[..insert_at], &xml[insert_at..])
    };
    let mut patched =
        Engine::from_docx_bytes(&base.save_docx().expect("save")).expect("reopen for set_part");
    patched.set_part(
        "word/document.xml",
        format!("{head}<w:pPr>{ppr_inner}</w:pPr>{tail}").into_bytes(),
    );
    let docx = patched.save_docx().expect("repack patched");
    Engine::from_docx_bytes(&docx).expect("open patched sample")
}

/// 抓存檔結果裡第 0 段的 `<w:ind …/>` 本體（找不到回 None）。
fn first_ind_tag(docx: &[u8]) -> Option<String> {
    let xml = document_xml_of(docx);
    let i = xml.find("<w:ind")?;
    let end = xml[i..].find("/>").map(|k| i + k + 2)?;
    Some(xml[i..end].to_string())
}

/// 1) 無損：未動的 `<w:ind>` 屬性必須原樣留在存檔結果裡。
#[test]
fn w_ind_patch_keeps_unknown_attributes() {
    let mut eng = engine_with_first_para_ppr(
        r#"<w:ind w:left="720" w:firstLineChars="200" w:firstLine="420" w:start="720" w:end="360"/>"#,
    );

    // 只改右縮排：左縮排、字元制首行、Strict/RTL 的 start/end 都不該動。
    eng.apply_mutation(Mutation::SetParagraphStyle {
        target: SubDocTarget::Body,
        para_range: 0..=0,
        patch: ParaPropsPatch {
            indent_right_pt: Some(24.0),
            ..Default::default()
        },
    })
    .expect("apply indent_right_pt");

    let saved = eng.save_docx().expect("save");
    let ind = first_ind_tag(&saved).expect("存檔結果應含 <w:ind>");

    // 兩態都必須成立：本次沒要求的四個「受管」屬性（left/right/firstLine/hanging）
    // 之中，left 與 firstLine 是修前實作也用 attr_u32_in_tag 讀回來重組的——把它們
    // 放進「修前也該在」的清單，才不會把鏡像臂寫成一碰就紅的壞考卷。
    for a in [
        r#"w:left="720""#,
        r#"w:firstLine="420""#,
        r#"w:right="480""#,
    ] {
        assert!(
            ind.contains(a),
            "屬性 {a} 應存在（本輪要求或明確未動）\n實測：{ind}"
        );
    }

    // 本倉**未建模**的 `<w:ind>` 屬性：修前必丟（這才是缺陷本體），修後必留。
    let unknown_attrs = [
        r#"w:firstLineChars="200""#, // 字元制首行（中文文件常見）
        r#"w:start="720""#,          // Word 2013+/Strict/RTL 寫法
        r#"w:end="360""#,
    ];
    let lost: Vec<&str> = unknown_attrs
        .iter()
        .copied()
        .filter(|a| !ind.contains(a))
        .collect();
    if buggy() {
        assert_eq!(
            lost.len(),
            unknown_attrs.len(),
            "鏡像臂預期修前把未建模屬性全數弄丟，實測只丟了 {lost:?}（考卷鑑別力與實碼不符，須改卷）\n實測 <w:ind>：{ind}"
        );
    } else {
        assert!(
            lost.is_empty(),
            "無損違規：存檔遺失未動的 <w:ind> 屬性 {lost:?}\n實測 <w:ind>：{ind}"
        );
    }
}

/// 2) 空補丁誠實拒絕（＝舊 wasm 收到未知欄位那條路徑的真實形態）。
#[test]
fn empty_para_patch_is_honestly_refused() {
    let mut eng = Engine::from_docx_bytes(&sample_docx_bytes()).expect("open");
    let baseline = eng.save_docx().expect("save baseline");

    // 對照組：`SetSectionProperties` 對空 patch 已誠實拒絕（mutation_k29d.rs
    // 「patch 全空，拒絕 no-op」），本條把同一紀律套到 `SetParagraphStyle`。
    let empty_json = r#"{"SetParagraphStyle":{"target":"Body","para_range":{"start":0,"end":0},"patch":{"style_id":null,"page_break_before":null,"line_spacing":null,"alignment":null}}}"#;
    let m: Mutation = serde_json::from_str(empty_json).expect("deserialize empty patch");
    let res = eng.apply_mutation(m);

    if buggy() {
        assert!(
            res.is_ok(),
            "鏡像臂失敗：修前實作居然已拒絕空 patch（考卷失去鑑別力）"
        );
        // 修前形態：偽成功——存檔結果與基線逐位元組相同，卻回了 ok。
        let after = eng.save_docx().expect("save after empty patch");
        assert_eq!(
            after, baseline,
            "鏡像臂失敗：空 patch 竟真的改動了檔案（與宣稱的偽成功不符）"
        );
    } else {
        let err = res.expect_err("空 patch 必須誠實拒絕，不得回 ok");
        let msg = format!("{err:?}");
        assert!(
            msg.contains("空") || msg.to_lowercase().contains("empty") || msg.contains("no-op"),
            "拒絕原因對用戶不可讀：{msg}"
        );
        assert_eq!(
            eng.save_docx().expect("save"),
            baseline,
            "被拒絕的補丁不得留下任何位元組差異"
        );
    }
}

/// 3) ECMA-376 §17.3.1.12：`w:hanging` 與 `w:firstLine` 同時存在時 hanging 優先。
#[test]
fn hanging_wins_over_first_line_per_ecma376() {
    // 真實形態：清單把繼承來的首行縮排歸零、改用懸掛縮排。
    let eng =
        engine_with_first_para_ppr(r#"<w:ind w:left="720" w:firstLine="0" w:hanging="360"/>"#);
    // 消费面：顯示列表第 0 行 x 必須反映「left 36pt − hanging 18pt = 18pt」的懸掛語意。
    let base = Engine::from_docx_bytes(&sample_docx_bytes()).expect("open plain sample");
    let first_x = |e: &Engine| {
        use quire_engine::DrawItem;
        e.page_display_list(0)
            .expect("page 0")
            .items
            .iter()
            .find_map(|it| match it {
                DrawItem::Text { x, .. } => Some(*x),
                _ => None,
            })
            .expect("至少一個文字項")
    };
    let base_x = first_x(&base);
    let got = first_x(&eng) - base_x; // 本段 left=720(36pt)、hanging=360(18pt) → +18pt
    if buggy() {
        // 修前：firstLine="0" 搶先命中 → 首行縮排 0，續行 36pt；首行實際位移 = 36pt
        assert!(
            (got - 36.0).abs() < 0.3,
            "鏡像臂失敗：修前實作居然已正確取 hanging（位移 {got}pt，期望 36pt 假值）"
        );
    } else {
        assert!(
            (got - 18.0).abs() < 0.3,
            "w:hanging 應勝過 w:firstLine=\"0\"：首行位移期望 +18pt，實測 {got}pt"
        );
    }
}
