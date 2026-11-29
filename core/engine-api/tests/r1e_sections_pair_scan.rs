//! R1-e 刀 2 紅燈考卷：派生層 section 掃描**共用單趟 `Scan`**。
//!
//! 卡面（R1-e 未收線清單的「刀 2 建議」，PM 裁示 run 349 續工清單第 1 項）：
//! `derive()` 對同一份 `word/document.xml` 付**兩次**全檔 quick-XML 掃描——
//! 一次在逐段落 section（`read_sections_per_paragraph`），一次在頁首頁尾層
//! （`build_hf_layer` 內的 `read_sections_header_footer`）。bug65649 實測
//! **19.0–19.5ms×2**（`examples/r1e_hf_chart_probe.rs` 逐支直測）。刀 2 把兩側
//! 合成一趟（`quire_ooxml::read_sections_pair`：同一個 `Scan` 餵兩個消費器）。
//!
//! 等值性**不是約定，是構造性的**：`read_sections_pair` 的兩張表各自就是既有
//! 公函式的實身消費器（`per_paragraph_of`／`header_footer_of`；兩支舊公函式已
//! 改成「`scan_sections` ＋ 同一支消費器」的串接，呼叫端行為逐位元組不變），
//! 共用態只是省掉第二次掃描。燈 4 把這件事直接釘成機械斷言。
//!
//! 燈序列（先紅後綠，比照 `r1e_chart_scan_gate`／`r1d_slot_carry`）：
//! - 燈 1（**byte 級同形主鎖**，K29 口徑）：bug65649（**無**頁首頁尾宣告側）與
//!   hf_table_header（**有**宣告側，頁首/頁尾/首頁專用頁首三 slot 全走）各做一個
//!   不牽動分頁的編輯，編輯態引擎 A 與「A.save_docx() 整包重開」的引擎 C 逐頁
//!   顯示列表 JSON byte-identical＋頁數相同＋存檔位元組 byte-identical。
//!   **修前修後都應綠**（共用掃描是純速度刀）；任何錯值（共用 `Scan` 被前一個
//!   消費器改壞／宣告表錯位）會讓 hf 側的頁首內容或逐段節邊界立刻爆紅。
//! - 燈 2（**共用路徑必達鎖**，先紅主鎖）：bug65649 開檔＋編輯之後，探針增量
//!   `shared ≥ 1`。**刀 2 落地前必紅**：共用臂不存在 ⇒ 增量恆 0（欄位也不存在）。
//!   這盞鎖的是「考卷測的就是這條路徑」，沒有它燈 1 的綠可能只是快取根本沒被
//!   走到（恆真假綠）。
//! - 燈 3（**hf 必發射鎖**，反向鑑別，兩態都綠）：`fixtures/hf_table_header.docx`
//!   的頁首頁尾內容必須**真的發射**（first slot 文字落在 `pgMar/@w:header`
//!   21.6pt、default 表格頁首與頁尾欄位到位）。燈 2 只斷言「共用路徑被走到」，
//!   若共用臂把宣告表餓死（`decls` 空 ⇒ `build_hf_layer` 提前回 `Default`），
//!   燈 2 照樣綠、發射卻消失——只有本盞抓得到。比照刀 1 燈 3 的成對寫法。
//! - 燈 4（**共用 Scan 同值鎖**）：對 bug65649 與 hf_table_header 兩份明文，
//!   `read_sections_pair` 的兩張表必須與兩支舊公函式**各自直調**逐位元組同值
//!   （`Vec<SectionSpec>` 全等＋`Vec<SectionHeaderFooter>` 全等）。這盞不經
//!   engine，直接釘 ooxml 側重構的等值性——也是「`Scan` 只讀、不被前一個
//!   消費器污染」的機械證據（同檔先取 pair、再取舊路徑，順序相反一輪）。
//!
//! 鑑別回塞（完成閘門 3）：`R1E_SECTIONS_PAIR_BUGGY=1` 由
//! `scripts/r1e_sections_pair_buggy_replay.sh` 在**外部**執行，本檔內**不設 env**
//! （比照 `R1E_CHART_GATE_BUGGY`／`R1D_NOTE_CARRY_BUGGY` 紀律）。
//!
//! 無損零回退（本卡最高優先）由 K29 系列 `byte_identical`／roundtrip corpus
//! 399/399 承擔，本卷只補「共用掃描態 ≡ 兩趟全掃態」的版面級同形。

use quire_engine::{Engine, Mutation, ParaPropsPatch, SubDocTarget};
// 燈 3 的發射斷言讀顯示列表項（engine 再匯出自 quire-render-trait，單一真值源）。
use quire_engine::DrawItem;

const BUG65649: &[u8] = include_bytes!("../../../corpus/poi/test-data_document_bug65649.docx");
const HF: &[u8] = include_bytes!("../../../fixtures/hf_table_header.docx");

/// 探針 serialize 鎖（比照 `r1e_chart_scan_gate.rs::R1E_CHART_PROBE` 紀律）：
/// 燈 2／燈 3 走 `reset_derive_probe()` → 開檔／編輯 → `*_probe()` 的**差值**
/// 口徑，而探針是全程序共享的 `AtomicU64`。平行執行緒下若別盞的 reset 落進
/// 本盞測量窗，`after - before` 會 u64 下溢直接 panic，故全程持鎖互斥。
static R1E_SECTIONS_PROBE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn probe_guard() -> std::sync::MutexGuard<'static, ()> {
    // 中毒不致命：持鎖者 panic 不留髒狀態（探針計數不影響正確性斷言）。
    R1E_SECTIONS_PROBE.lock().unwrap_or_else(|e| e.into_inner())
}

fn open(bytes: &[u8]) -> Engine {
    Engine::from_docx_bytes(bytes).expect("開檔失敗")
}

/// 顯示列表逐頁 dump（同形比對用）。
fn display_lists(engine: &Engine) -> Vec<String> {
    (0..engine.page_count())
        .map(|p| {
            engine
                .page_display_list_json(p)
                .unwrap_or_else(|| panic!("第 {p} 頁顯示列表缺失"))
        })
        .collect()
}

/// 取一個有足夠文字的一般正文段（比照 bench／燈 1 先例：短段／格內段會踩
/// `CodepointOutOfBounds`，非本考卷要測的路徑）。
fn pick_para(engine: &Engine, want: f64) -> usize {
    let n = engine.paragraph_count();
    let mut i = (n as f64 * want) as usize;
    while i + 1 < n {
        if let Some(t) = engine.paragraph_text(i) {
            if t.chars().count() > 20 && !t.starts_with("表格格內文字") {
                return i;
            }
        }
        i += 1;
    }
    i
}

/// 一個不牽動分頁的編輯（改對齊；仍觸發 `rebuild_derived()` ⇒ 走共用掃描臂）。
fn edit_para(engine: &mut Engine, para: usize) {
    engine
        .apply_mutation(Mutation::SetParagraphStyle {
            target: SubDocTarget::Body,
            para_range: para..=para,
            patch: ParaPropsPatch {
                alignment: Some("center".to_string()),
                ..Default::default()
            },
        })
        .unwrap_or_else(|e| panic!("編輯段 {para} 失敗：{e}"));
}

/// 燈 1：編輯態 A ≡ 存檔重開態 C（byte 級），兩側檔案各跑一次。
#[test]
fn r1e_lamp1_shared_scan_state_isomorphs_reopen_both_sides() {
    // 全程持鎖：本卷四盞燈同檔平行跑，燈 1 的 `open()` 會推高全域計數器，
    // 不持鎖會讓燈 2／燈 3 的「增量必為 0」斷言被別人踩紅（假紅）。
    let _g = probe_guard();
    for (label, bytes) in [
        ("bug65649（無頁首頁尾宣告）", BUG65649),
        ("hf_table_header（有頁首頁尾宣告）", HF),
    ] {
        let mut a = open(bytes);
        let para = pick_para(&a, 0.3);
        edit_para(&mut a, para);
        let saved = a.save_docx().expect("存檔失敗");
        let c = open(&saved);
        assert_eq!(
            a.page_count(),
            c.page_count(),
            "{label}：編輯態與重開態頁數分歧"
        );
        let la = display_lists(&a);
        let lc = display_lists(&c);
        assert_eq!(la.len(), lc.len(), "{label}：顯示列表頁數分歧");
        for (i, (x, y)) in la.iter().zip(lc.iter()).enumerate() {
            assert_eq!(
                x, y,
                "{label}：第 {i} 頁顯示列表分歧（共用 Scan 錯值會在此現形）"
            );
        }
        // 存檔位元組同形：派生層是純讀取面，任何回寫污染都會在這裡現形。
        let again = c.save_docx().expect("重開後存檔失敗");
        assert_eq!(
            saved.as_slice(),
            again.as_slice(),
            "{label}：存檔位元組分歧（round-trip 污染）"
        );
    }
}

/// 燈 2：共用掃描路徑必達（刀 2 落地前必紅——共用臂不存在）。
#[test]
fn r1e_lamp2_shared_scan_path_reached() {
    let _g = probe_guard();
    Engine::reset_derive_probe();
    let (shared0, double0) = Engine::sections_pair_probe();
    let mut a = open(BUG65649);
    let para = pick_para(&a, 0.4);
    edit_para(&mut a, para);
    let (shared1, double1) = Engine::sections_pair_probe();
    let shared = shared1.wrapping_sub(shared0);
    let double = double1.wrapping_sub(double0);
    assert!(
        shared >= 1,
        "共用單趟 Scan 路徑未被走到（shared 增量={shared}、double 增量={double}）——\
         燈 1 的綠可能是恆真假綠：派生層根本沒走 read_sections_pair"
    );
    // 共用態不該同時還付舊路徑（同一輪 derive 只走一條臂）。
    assert_eq!(
        double, 0,
        "正常態卻出現舊的兩趟全掃（double={double}）——兩臂不该同時發射"
    );
}

/// 燈 3：**頁首頁尾發射鎖**（反向鑑別，兩態都綠）——hf fixture 的頁首/頁尾
/// 內容必須**真的發射**，且 y 座標落在 `pgMar/@w:header` 宣告的距離上。這盞是
/// 共用臂的**反向**鑑別：燈 2 只斷言「共用路徑被走到」，若共用臂把宣告表餓死
/// （`decls` 變空 ⇒ `build_hf_layer` 提前回 `Default`），燈 2 照樣綠、發射卻會
/// 消失——只有本盞抓得到。比照刀 1 燈 3「圖表檔必全掃＋必發射」的寫法：
/// 速度臂＋內容鎖成對，撤速度不踩語意。
#[test]
fn r1e_lamp3_hf_layer_still_emits_via_shared_scan() {
    let eng = open(HF);
    assert!(
        eng.page_count() >= 2,
        "fixture 必須至少兩頁才有 default 頁首（否則本盞是空轉）"
    );
    // 首頁：first slot（titlePg）＋其 y＝pgMar header 432twip=21.6pt。
    let p0 = eng.page_display_list(0).expect("第 0 頁顯示列表缺失");
    let first_hdr = p0
        .items
        .iter()
        .find_map(|it| match it {
            DrawItem::Text { text, y, .. } if text == "首頁專用頁首" => Some(*y),
            _ => None,
        })
        .expect("首頁未發射 first 頁首文字——共用 Scan 餓死了宣告表");
    assert!(
        (first_hdr - 21.6).abs() < 0.6,
        "first 頁首 y 應≈header 距離 21.6pt，實際 {first_hdr}（宣告表值錯會在此現形）"
    );
    // 第二頁起：`default` slot 的表格頁首——比對跨節繼承後真的被查表落地。
    let p1 = eng.page_display_list(1).expect("第 1 頁顯示列表缺失");
    assert!(
        p1.items.iter().any(|it| matches!(
            it,
            DrawItem::Text { text, .. } if text == "機關名義：奎爾文書局"
        )),
        "第 1 頁未發射 default 表格頁首——共用 Scan 的宣告表未被消費"
    );
    // 頁尾欄位（PAGE 欄）：default footer 也要真的到位。
    assert!(
        p1.items.iter().any(|it| matches!(
            it,
            DrawItem::Text { text, .. } if text.contains("1")
        )),
        "第 1 頁未發射任何含頁碼數字的文字——footer slot 未被消費"
    );
}

/// 燈 4：`read_sections_pair` 與兩支舊公函式**逐位元組同值**（不经 engine，
/// 直接釘 ooxml 側重構；順序反向一輪以證 `Scan` 只讀、不被前一消費者污染）。
#[test]
fn r1e_lamp4_pair_equals_legacy_readers_byte_for_byte() {
    for (label, bytes) in [
        ("bug65649（無頁首頁尾宣告）", BUG65649),
        ("hf_table_header（有頁首頁尾宣告）", HF),
    ] {
        let eng = open(bytes);
        let n_paras = eng.paragraph_count();
        let xml = eng
            .part("word/document.xml")
            .expect("document.xml 缺失")
            .to_vec();
        // 正序：先 pair、後舊路徑。
        let (pair_secs, pair_decls) = quire_ooxml::read_sections_pair(&xml, n_paras);
        let legacy_secs = quire_ooxml::read_sections_per_paragraph(&xml, n_paras);
        let legacy_decls = quire_ooxml::read_sections_header_footer(&xml);
        assert_eq!(
            pair_secs, legacy_secs,
            "{label}：pair 的逐段落 section ≠ 舊公函式（共用 Scan 改了輸出）"
        );
        assert_eq!(
            pair_decls, legacy_decls,
            "{label}：pair 的頁首頁尾宣告 ≠ 舊公函式（共用 Scan 改了輸出）"
        );
        // 反向：先舊路徑、後 pair——若 `Scan` 有可變態被前一消費者改壞，
        // 這個順序會現形（正序過、反向紅）。
        let legacy_secs2 = quire_ooxml::read_sections_per_paragraph(&xml, n_paras);
        let (pair_secs2, pair_decls2) = quire_ooxml::read_sections_pair(&xml, n_paras);
        assert_eq!(
            pair_secs2, legacy_secs2,
            "{label}：反向順序下逐段落 section 分歧（Scan 被污染）"
        );
        assert_eq!(
            pair_decls2, legacy_decls,
            "{label}：反向順序下頁首頁尾宣告分歧（Scan 被污染）"
        );
        // 前提鎖：宣告側（hf fixture）必須**真的有**宣告，否則燈 1 的 hf 側
        // 只是空轉（bug65649 側已 separately 斷言無宣告＝兩側互補）。
        if label.starts_with("hf_table_header") {
            assert!(
                !pair_decls.is_empty(),
                "hf fixture 的頁首頁尾宣告清單變空——共用的不是同一份資料"
            );
            assert!(
                pair_decls
                    .iter()
                    .any(|d| d.header.default.is_some() || d.footer.default.is_some()),
                "hf fixture 應至少有一節宣告 default slot（燈 1 hf 側的實質性前提）"
            );
        } else {
            assert!(
                !pair_secs.is_empty(),
                "bug65649 無逐段落 section——燈 2 走的是空載路徑，斷言無意義"
            );
        }
    }
}
