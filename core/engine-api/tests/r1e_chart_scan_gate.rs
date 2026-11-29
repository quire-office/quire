//! R1-e 刀 1 紅燈考卷：圖表掃描**存在性守門**（跳過必然白掃的 12MiB 全檔掃）。
//!
//! 卡面（R1-e 塊 3「投影層 cascade」鄰域，實測後改判為 `hf+charts` 窗）：
//! `read_charts_from_parts`→`scan_chart_mounts` 是整份 `word/document.xml` 的
//! quick-XML 全掃。本卡起手細相探針實測（bug65649 190 頁／document.xml 12.0MiB）：
//! * 該全掃 **15.3–18.9ms／呼叫**，而該檔 `chart` 字串出現 **0** 次 ⇒ 掛載 **0**
//!   個＝**純白掃**（每輪編輯 rebuild 付一次，重建態總計 19.7–20.8ms 的一半）。
//! * 找 `chart` 名字串本身僅 **2.0ms**（`str::find` 走 memchr／SIMD）。
//!
//! 正當性（**必要條件**，非猜測）：掛載要被採納，掃描必須先在 `w:graphicData/@uri`
//! 命中圖表命名空間，而兩個命名空間常式（transitional／strict）**都含 `chart`
//! 子串** ⇒ 明文不含 `chart` ⇒ 掛載恆空 ⇒ `read_charts_from_parts` 本就回空清單。
//! 守門回 `false` 時跳過全掃＝輸出**逐位元組同值**（空清單就是空清單；不同於
//! R1-d 刀 3 `notePr` 那侧的「清單下標 == section id」公約，此處無該公約）。
//! 口徑完全比照既有先例 [`quire_ooxml::sections_declare_note_pr`]。
//!
//! 燈序列（先紅後綠，比照 `r1d_slot_carry`／`r1d_note_carry`）：
//! - 燈 1（**byte 級同形主鎖**，K29 口徑）：無圖表檔（bug65649）與**有圖表檔**
//!   （chart-size）各做編輯，編輯態引擎 A 與「A.save_docx() 整包重開」的引擎 C
//!   逐頁顯示列表 JSON byte-identical＋頁數相同＋存檔位元組 byte-identical。
//!   **修前修後都應綠**（守門是純速度刀）；任何錯跳（該掃卻跳 ⇒ 圖表發射消失）
//!   會立刻讓 chart-size 側爆紅。
//! - 燈 2（**守門路徑必達鎖**，先紅主鎖）：bug65649 開檔＋編輯之後，探針增量
//!   `skipped ≥ 1`。**刀 1 落地前必紅**：守門臂不存在 ⇒ 增量恆 0。這盞鎖的是
//!   「考卷測的就是這條路徑」，沒有它燈 1 的綠可能只是快取根本沒被走到（恆真假綠）。
//! - 燈 3（**圖表檔必全掃＋必發射鎖**）：chart-size（明文含圖表命名空間）必須
//!   走「照舊全掃」側（探針增量 `built ≥ 1`）**且**顯示列表真的出現 LO 真值刻度
//!   `0`／`4`（比照 `f1_chart_emission` 燈 2a 口徑）。這盞是守門的**反向**鑑別——
//!   只斷言 `built` 會漏掉「守門把圖表吃掉但發射恰好另有來源」，故同時釘發射。
//! - 燈 4（**守門前提鎖**）：bug65649 的 `word/document.xml` 明文**逐字不含**
//!   `chart` 字串（守門跳過的正確性前提），且 chart-size 的明文**必含**（守門
//!   放行的前提）。前提若因文件更新而失效，本盞先紅，而不是讓燈 1 變成偶然綠。
//!
//! 鑑別回塞（完成閘門 3）：`R1E_CHART_GATE_BUGGY=1`（由
//! `scripts/r1e_chart_gate_buggy_replay.sh` 外部執行，本檔內**不設 env**，比照
//! `R1D_NOTE_CARRY_BUGGY`／`F1_CHART_BUGGY` 紀律）把守門刷成「恆等放行」＝刀 1
//! 前的舊行為 ⇒ 燈 2 必紅；燈 1／3／4 兩態**都綠**（速度鎖與正確性鎖正交）。
//!
//! 無損零回退由 K29 系列 `byte_identical`／roundtrip corpus 399/399 承擔，
//! 本卷只補「守門態 ≡ 全掃態」的版面級同形。

use quire_engine::{Engine, Mutation, ParaPropsPatch, SubDocTarget};

/// 探針 serialize 鎖（比照 `r1d_note_carry.rs::R1D_NOTE_PROBE` 紀律）：燈 2／3
/// 走 `reset_derive_probe()` → 開檔／編輯 → `derive_probe_snapshot()` 的**差值**
/// 口徑，而探針是全程序共享的 `AtomicU64`。平行執行緒下若別盞的 reset 落進本盞
/// 測量窗，`after - before` 會 u64 下溢直接 panic，故全程持鎖互斥。
static R1E_CHART_PROBE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn probe_guard() -> std::sync::MutexGuard<'static, ()> {
    // 中毒不致命：持鎖者 panic 不留髒狀態（探針計數不影響正確性斷言）。
    R1E_CHART_PROBE.lock().unwrap_or_else(|e| e.into_inner())
}

const BUG65649: &[u8] = include_bytes!("../../../corpus/poi/test-data_document_bug65649.docx");

fn corpus(rel: &str) -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.push("../../corpus");
    p.push(rel);
    let p = std::path::Path::new(&p).canonicalize().unwrap_or(p);
    assert!(p.exists(), "語料缺失：{}", p.display());
    p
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

/// 取一個有足夠文字的一般正文段（比照 bench `pick_para`：短段／格內段會踩
/// CodepointOutOfBounds，非本考卷要測的路徑）。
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

/// 一個不牽動分頁的編輯（改對齊；仍觸發 `rebuild_derived()` ⇒ 走守門）。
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

/// 燈 1：編輯態 A ≡ 存檔重開態 C（byte 級）。
#[test]
fn r1e_lamp1_gated_state_isomorphs_reopen_both_sides() {
    // 全程持鎖：本卷四盞燈同檔平行跑，燈 1／燈 4 的 `open()` 會推高全域計數器，
    // 不持鎖會讓燈 2／燈 3 的「增量必為 0」斷言被別人踩紅（假紅）。
    let _g = probe_guard();
    for (label, bytes) in [
        ("bug65649（無圖表）", BUG65649),
        (
            "chart-size（有圖表）",
            std::fs::read(corpus("ooxmlexport/chart-size.docx"))
                .expect("讀不到語料")
                .as_slice(),
        ),
    ] {
        let mut a = open(bytes);
        let para = pick_para(&a, 0.5);
        edit_para(&mut a, para);
        let saved = a.save_docx().expect("存檔");
        let c = open(&saved);
        assert_eq!(
            a.page_count(),
            c.page_count(),
            "{label}：編輯態與重開態頁數分歧（{} vs {}）",
            a.page_count(),
            c.page_count()
        );
        let da = display_lists(&a);
        let dc = display_lists(&c);
        assert_eq!(da.len(), dc.len(), "{label}：顯示列表頁數分歧");
        for (i, (x, y)) in da.iter().zip(dc.iter()).enumerate() {
            assert_eq!(x, y, "{label}：第 {i} 頁顯示列表分歧（守門錯跳或錯放）");
        }
        // 存檔幂等（重開再存必須 byte-identical＝無損鐵律的守門面）。
        assert_eq!(
            saved,
            c.save_docx().expect("重開再存"),
            "{label}：存檔不幂等"
        );
    }
}

/// 燈 2：守門路徑必達（**刀 1 前必紅**——守門臂不存在 ⇒ skipped 恆 0）。
#[test]
fn r1e_lamp2_gate_path_reached_on_chartless_file() {
    let _g = probe_guard();
    let (b0, s0) = Engine::chart_gate_probe();
    let mut e = open(BUG65649);
    let para = pick_para(&e, 0.5);
    edit_para(&mut e, para);
    let (b1, s1) = Engine::chart_gate_probe();
    let (db, ds) = (b1 - b0, s1 - s0);
    assert!(
        ds >= 1,
        "燈 2：無圖表檔上守門路徑從未命中（跳過增量={ds}、全掃增量={db}）——\
         守門臂不存在或被旁路，燈 1 的綠將是恆真假綠"
    );
    assert_eq!(
        db, 0,
        "燈 2：無圖表檔上仍走了 {db} 次全檔掃＝守門沒擋住（白掃未消除）"
    );
}

/// 燈 3：有圖表的檔必須**照舊全掃**且**真的發射**（守門的反向鑑別）。
#[test]
fn r1e_lamp3_chart_file_scans_and_still_emits() {
    let bytes = std::fs::read(corpus("ooxmlexport/chart-size.docx")).expect("讀不到語料");
    let _g = probe_guard();
    let (b0, s0) = Engine::chart_gate_probe();
    let e = open(&bytes);
    let (b1, s1) = Engine::chart_gate_probe();
    let (db, ds) = (b1 - b0, s1 - s0);
    assert!(
        db >= 1,
        "燈 3a：圖表檔未走全掃側（全掃增量={db}、跳過增量={ds}）——\
         守門把圖表檔也跳過了，F1 發射將被吃掉"
    );
    assert_eq!(ds, 0, "燈 3a：圖表檔上出現守門跳過（增量={ds}）");
    // LO 真值刻度（比照 `f1_chart_emission` 燈 2a 的 `DrawItem::Text` 口徑）：
    // 守門若錯跳，圖表從未被解析 ⇒ 這裡立刻無字。
    let texts: Vec<String> = (0..e.page_count())
        .flat_map(|p| {
            e.page_display_list(p)
                .map(|dl| {
                    dl.items
                        .iter()
                        .filter_map(|it| match it {
                            quire_render_trait::DrawItem::Text { text, .. } => Some(text.clone()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .collect();
    for want in ["0", "4"] {
        assert!(
            texts.iter().any(|t| t == want),
            "燈 3b：圖表軸刻度 {want} 未發射（守門錯跳的語意後果），實測文字 {texts:?}"
        );
    }
}

/// 燈 4：守門的**前提**（兩側明文特徵）必須仍然成立。
#[test]
fn r1e_lamp4_gate_premises_hold_on_both_files() {
    let _g = probe_guard(); // 同燈 1：本盞也 open()，不得踩到燈 2／燈 3 的增量窗
                            // 無圖表側：明文逐字不含 "chart" ⇒ 跳過＝同值（必要條件成立）。
    let e = open(BUG65649);
    let doc = e.part("word/document.xml").expect("document.xml 缺失");
    assert!(
        !quire_ooxml::document_mentions_chart(doc),
        "燈 4a：bug65649 的 document.xml 已含 `chart` 字串——本卷的跳過前提\
         （以及燈 2 的斷言目標）不再成立，須改選檔或改斷言，不許讓燈 2 假綠"
    );
    // 有圖表側：明文含 "chart" ⇒ 守門必須放行全掃。
    let bytes = std::fs::read(corpus("ooxmlexport/chart-size.docx")).expect("讀不到語料");
    let c = open(&bytes);
    let cdoc = c.part("word/document.xml").expect("document.xml 缺失");
    assert!(
        quire_ooxml::document_mentions_chart(cdoc),
        "燈 4b：chart-size 的 document.xml 不含 `chart` 字串——語料或命名空間\
         常式變動，守門判準的必要條件需重新論證"
    );
}
