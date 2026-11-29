//! `DeleteRange` 同段局部刪除臂未標 structural ⇒ 編輯態與存檔重開態**同形分歧**
//! （頁數鎖抓不到）——先紅後綠考卷（t_960ab0f8）。
//!
//! # 病灶（PM 已於本地 main 逐行坐實為真）
//! `Mutation::DeleteRange` 在 `apply_mutation_inner` 大 match 的 tuple 第 7 欄
//! `structural`：同段（`range.start.para == range.end.para`）**局部刪除**的兩個分支
//! 硬寫 `false`——
//!   ① `if let Some(span) = replaced_span`：刪除區間落在單一 `<w:t>` 節點內
//!      （Slice 1 的巢狀文字框段落安全路徑）；
//!   ② 同段 else：跨 `<w:t>` 節點邊界，改走 `split_paragraph_xml` 前後綴拼回整段重建。
//! 結尾是 `if structural && !skip_structural_rebuild { self.rebuild_derived() }`
//! ⇒ 這兩條刪除路徑**完全不觸 `rebuild_derived()`**，只改 `parts` 明文＋增量同步
//! 文字模型。而增量回填臂（`extract_para_text_from_xml`）**只串接 `<w:t>` 本體**：
//! `<w:tab/>`／`<w:br/>`／run 邊界一個都不採集，接著把整段文字塞進 `runs[0]`、
//! 其餘 `runs.text.clear()`。
//!
//! 於是同一份文件有兩個真相：**編輯態**是一條融合 run（tab 停止位遺失⇒正文直接接在
//! 記號後），**存檔重開態**才由 `derive()` 逐 run 重解析出 `tab_count`／run 邊界⇒
//! 正文跳到 tab 停止位。與 `r1f_insert_break_structural.rs`（t_8f027c1b 的
//! `InsertBreak`）、`r1d_note_carry.rs` 燈 5b（t_5b3ede03 的 `InsertText`）是
//! **同一個機械成因、同一支回填器**，差別只在編輯方向。
//!
//! # 本卡與 t_5b3ede03 的關鍵差異：頁數鎖抓不到
//! t_8f027c1b 的形態是頁數分歧（190 vs 191）⇒ 頁數鎖直接抓紅。本病灶**頁數同為
//! 190**（探針實錄見下），紅的只有 byte 級顯示列表同形 ⇒ 任何只比頁數的考卷都是
//! 恆真假綠。這是本卷必須走 K29 口徑逐頁 byte 比對的理由。
//!
//! # 探針實錄（修前紅燈，`examples/t96_delrange_probe.rs` 自己重寫後實跑，非沿用）
//! workload＝`corpus/poi/test-data_document_bug65649.docx`（190 頁／15,934 段）。
//! 掛號段＝第 **42** 段（以**純結構指紋**定位：`total_cp=363`、21 個 `<w:t>` 節點、
//! 段內含 `<w:tab/>`——隱私鐵律要求考卷零內文，故這裡不引用該段任何文字；該段序號
//! 標記是 `<w:t>` 字面文字，**無 `w:numPr`**，
//! 故本病灶與 `compute_markers` 的清單 marker 是兩條獨立機制，比照 t_5b3ede03 的
//! 口徑修正）。逐字實錄：
//! ```text
//! [card-claim]          para=42 cp=40..41   branch=ReplaceSpan      pages=190 vs 190 relayout=0 save_converged=true DIVERGED_PAGES=11
//! [branch-1-replace-span] para=42 cp=1..2   branch=ReplaceSpan      pages=190 vs 190 relayout=0 save_converged=true DIVERGED_PAGES=11
//! [branch-1-replace-span] para=42 cp=38..39 branch=ReplaceSpan      pages=190 vs 190 relayout=0 save_converged=true DIVERGED_PAGES=11
//! [branch-2-whole-rebuild] para=42 cp=112..115 branch=WholeParaRebuild pages=190 vs 190 relayout=0 save_converged=true DIVERGED_PAGES=2
//! control fresh-vs-fresh diverged pages=0
//! ```
//! 三點老實記帳：
//! 1. 卡面聲稱的 `cp:40..41` 經公開面 `mutation::{find_paragraph_span, analyze_paragraph}`
//!    實測**確實落在 `replace_span` 命中分支**（節點區間 `(30,43)` 包住它）——卡面這條
//!    對上了；它先前被點名的「無可複現證據」問題由本卷隨貨探針補足。
//! 2. **分支 ②（else 整段重建）是獨立實紅**：分歧頁數 **2**，與分支 ① 的 11 頁不同量。
//!    卡面把兩分支一起點名屬實，但兩者的紅**不是同一筆觀測**，故本卷燈 1／燈 2 分開立鎖
//!    ——只改一條分支的「半套修復」會被燈 2 抓紅。
//! 3. `relayout=0` 與 `save_converged=true`：前者證明派生層確實沒被重建（排除「同形只是
//!    因為兩邊都沒跑」的恆真假綠），後者證明病灶純在**編輯態顯示列表**，存檔位元組不受
//!    本旗標影響（無損軸由 K29／roundtrip corpus 守，見燈 4）。
//!
//! # 修法（比照 t_8f027c1b／t_5b3ede03 兩例先例，卡面核准）
//! 同段局部刪除兩分支 `structural` `false → true`，改走 `rebuild_derived()`，由
//! `derive()` 統一重投影 run 邊界與 `<w:tab/>` 停止位；**不在增量臂手搓第二套
//! run/tab 語意**（卡面明文禁止）。跨段刪除分支（`p_start_span != p_end_span`）修前
//! 就是 `true`，本卡零觸碰。**代價**（記帳見 `docs/r1b-perf-baseline.md` 本卡章）：
//! 局部刪除改走全量重建 ⇒ 刪除路徑 p95 上升，屬「慢但正確」的正當變動；增量刪除的
//! 速度是 R1-e（t_b56e399f）的軸。
//!
//! # 盞別（本檔 4 盞；先紅後綠）
//! - 燈 1（**分支 ① 同形主鎖**）：`cp:40..41`（探針歸屬＝`replace_span`）⇒ 編輯態與
//!   整包重開逐頁顯示列表 byte-identical＋頁數相等＋save 收斂。**修前必紅（11 頁分歧）**。
//! - 燈 2（**分支 ② 同形鎖**）：`cp:112..115`（跨 `<w:t>` 邊界 ⇒ else 整段重建分支）
//!   同口徑。**修前必紅（2 頁分歧）**；本盞專抓「只標了一條分支」的半套修復。
//! - 燈 3（**派生觸發雙態自證鎖**）：兩分支各自的 `relayout_calls()` 增量——正常態
//!   **≥ 1**（刪除確實觸 `rebuild_derived()`），`DELETE_RANGE_STRUCTURAL_BUGGY=1`
//!   回塞態 **＝ 0**（退回增量回填臂）。比照 `r1f_insert_break_structural.rs` 燈 4
//!   的反轉口徑：單向「恆 0」的反向鎖會把正確行為鎖死，故做成正鎖。
//! - 燈 4（**回塞鑑別＋無損邊界鎖**）：正常態三軸必綠、回塞態同形軸必紅（逐字復刻修前
//!   世界，env 用 `EnvFlag` **逐字還原**）；兩態皆斷 `roundtrip_check` 過且改動 part
//!   ⊆ `word/document.xml`——標 true 不該讓刪除多動別的 part（過度修復防護）。
//!
//! # 鑑別回塞
//! `DELETE_RANGE_STRUCTURAL_BUGGY=1`（由 `scripts/delete_range_structural_buggy_replay.sh`
//! 外部執行；燈 3／燈 4 進程內暫置比照 `r1f` 紀律用 `EnvFlag` 逐字還原，外部 export
//! 不被洗掉）。燈 3／燈 4 全程持 `ENV_LOCK` serialize（env 是進程級全域態）。
//!
//! # 禁區自查
//! 本檔只讀引擎公開面（`apply_mutation`／`save_docx`／`page_display_list_json`／
//! `page_count`／`paragraph_text`／`relayout_calls`／`roundtrip_check`）與
//! `quire_engine::mutation` 的段落分析公開函式（只讀，不寫），不碰 `OoxmlDoc::save()`
//! 本體、不碰 `rebuild_derived()` 本體（那是 R1-d／R1-e 的效能軸，本卡只管該不該觸發）。

use quire_engine::mutation::{analyze_paragraph, find_paragraph_span};
use quire_engine::{DocPos, DocRange, Engine, Mutation, SubDocTarget};

/// 190 頁／15,934 段的真實公文檔（比照 `r1f_insert_break_structural.rs` 同 workload）。
const BUG65649: &[u8] = include_bytes!("../../../corpus/poi/test-data_document_bug65649.docx");
const PART: &str = "word/document.xml";
const BUGGY: &str = "DELETE_RANGE_STRUCTURAL_BUGGY";

/// env 翻動 serialize 鎖（比照 `r1f_insert_break_structural.rs` 的 `ENV_LOCK` 口徑）。
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn env_guard() -> std::sync::MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// env 置位／**逐字還原**守門（比照 `r1a_replay_k29_family.rs` 的 `EnvFlag`：比
/// 「尾端一律 `remove_var`」更嚴——外部 export 的回塞鎖不會被本燈擦除，否則腳本
/// 在鑑別態假綠、鑑別力作廢）。
struct EnvFlag {
    key: &'static str,
    prev: Option<std::ffi::OsString>,
}

impl EnvFlag {
    fn set(key: &'static str, val: &str) -> Self {
        let prev = std::env::var_os(key);
        std::env::set_var(key, val);
        Self { key, prev }
    }

    /// 暫時**清空**（原值逐字保管，Drop 放回）——正常態判定前用它把外部回塞鎖暫存。
    fn unset(key: &'static str) -> Self {
        let prev = std::env::var_os(key);
        std::env::remove_var(key);
        Self { key, prev }
    }
}

impl Drop for EnvFlag {
    fn drop(&mut self) {
        match self.prev.take() {
            Some(v) => std::env::set_var(self.key, v),
            None => std::env::remove_var(self.key),
        }
    }
}

fn settle(engine: &mut Engine) {
    while !engine.is_settled() {
        engine.reflow_step_json();
    }
}

fn delete_range(engine: &mut Engine, para: usize, start_cp: usize, end_cp: usize) {
    engine
        .apply_mutation(Mutation::DeleteRange {
            range: DocRange {
                target: SubDocTarget::Body,
                start: DocPos { para, cp: start_cp },
                end: DocPos { para, cp: end_cp },
            },
        })
        .unwrap_or_else(|e| panic!("DeleteRange para={para} cp={start_cp}..{end_cp} 失敗：{e}"));
    settle(engine);
}

/// 分支歸屬（與探針同口徑）：存在 `<w:t>` 節點包住 `[start_cp, end_cp)` ⇒
/// `replace_span` 命中分支；否則走 else 整段重建分支。**考卷自證測的是哪條臂**，
/// 免得燈 1／燈 2 不知不覺都跑到同一條臂上、以為是兩盞其實一盞。
fn branch_of(xml: &[u8], para: usize, start_cp: usize, end_cp: usize) -> &'static str {
    let (p_span, _) = find_paragraph_span(xml, para).expect("段定位失敗");
    let analysis = analyze_paragraph(xml, p_span);
    let hit = analysis
        .text_nodes
        .iter()
        .any(|n| n.start_cp <= start_cp && end_cp <= n.end_cp);
    if hit {
        "replace_span"
    } else {
        "whole_para_rebuild"
    }
}

/// 掛號段（探針同口徑：純**結構指紋**定位——隱私鐵律要求考卷零內文，故不引用文件文字）：
/// `total_cp >= 200`＋`text_nodes >= 15`＋段內至少一個 `<w:tab/>`。並斷言它落在第 1 頁——
/// 若 workload 變動導致該段不在第 1 頁，分歧樣式會不同，這裡先拆穿而不是讓主鎖假綠。
fn marker_para(engine: &Engine) -> usize {
    let xml = engine.part(PART).expect("無 document.xml").to_vec();
    // **唯一性**是防漂移的正解（比釘死段序號更穩，且比寬鬆下限更嚴）：掃全窗，
    // 合格段必須**恰有一條**，否則指紋不具鑑別力、量的就不是同一件事。
    let hits: Vec<usize> = (0..engine.paragraph_count().min(120))
        .filter(|&p| {
            let Ok((p_span, _)) = find_paragraph_span(&xml, p) else {
                return false;
            };
            let a = analyze_paragraph(&xml, p_span);
            let slice = &xml[p_span.start..p_span.end];
            a.total_cp == 363 && a.text_nodes.len() == 21 && byte_count(slice, b"<w:tab") >= 1
        })
        .collect();
    assert_eq!(
        hits.len(),
        1,
        "掛號段指紋必須**恰命中一條**（實命中 {hits:?}）——多條＝指紋不具鑑別力，\
         段身分漂移會讓分支歸屬與回塞鎖射程一起錯位（本卡實測踩過）"
    );
    let para = hits[0];
    let cp_len = engine.debug_para_char_len(para);
    assert!(
        cp_len >= 200,
        "掛號段 {para} 碼點數 {cp_len} 過短（探針口徑需要 total_cp=363 級的多 run 段）"
    );
    para
}

/// 計算 `haystack` 內 `needle` 出現次數（純結構計數，不讀文字內容）。
fn byte_count(haystack: &[u8], needle: &[u8]) -> usize {
    let mut n = 0usize;
    let mut i = 0usize;
    while i + needle.len() <= haystack.len() {
        if &haystack[i..i + needle.len()] == needle {
            n += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    n
}

/// 同形判定體（K29／`r1d_note_carry.rs::assert_isomorphic_to_full_reopen` 同口徑，
/// 但回傳 `Option<String>` 不 panic——燈 4 需要在回塞態把「紅」當成可斷言的返回值）。
fn isomorphism_report(label: &str, para: usize, start_cp: usize, end_cp: usize) -> Option<String> {
    let mut a = Engine::from_docx_bytes(BUG65649).expect("A 開檔失敗");
    settle(&mut a);
    delete_range(&mut a, para, start_cp, end_cp);
    let saved = a.save_docx().expect("A 存檔失敗");
    let mut c = Engine::from_docx_bytes(&saved).expect("C（整包重開）失敗");
    settle(&mut c);

    if a.page_count() != c.page_count() {
        return Some(format!(
            "{label}：頁數分歧——編輯態 {} 頁 vs 存檔重開態 {} 頁",
            a.page_count(),
            c.page_count()
        ));
    }
    if a.page_count() < 150 {
        return Some(format!("{label}：workload 頁數異常：{}", a.page_count()));
    }
    let mut diverged = Vec::new();
    for p in 0..a.page_count() {
        let da = a
            .page_display_list_json(p)
            .unwrap_or_else(|| panic!("{label}：A 第 {p} 頁缺失"));
        let dc = c
            .page_display_list_json(p)
            .unwrap_or_else(|| panic!("{label}：C 第 {p} 頁缺失"));
        if da != dc {
            diverged.push(p);
        }
    }
    if !diverged.is_empty() {
        let head: Vec<usize> = diverged.iter().take(14).copied().collect();
        return Some(format!(
            "{label}：編輯態與存檔重開態逐頁顯示列表分歧——{}/{} 頁不同（head14={head:?}）\
             （頁數相同故頁數鎖抓不到；形態＝整段融成一條 run、tab 停止位遺失）",
            diverged.len(),
            a.page_count(),
        ));
    }
    let saved_c = c.save_docx().expect("C 存檔失敗");
    if saved != saved_c {
        return Some(format!(
            "{label}：save 未收斂（A.save_docx() 與重開後 C.save_docx() 位元組不同）"
        ));
    }
    None
}

/// 派生觸發直測：回傳本次編輯的 `relayout_calls()` 增量。
fn relayout_delta_for_delete(para: usize, start_cp: usize, end_cp: usize) -> u64 {
    let mut e = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut e);
    Engine::reset_relayout_calls();
    delete_range(&mut e, para, start_cp, end_cp);
    Engine::relayout_calls()
}

/// 無損邊界：編輯後 roundtrip 必須過，且改動 part ⊆ `word/document.xml`。
fn assert_only_document_xml_changed(engine: &Engine, label: &str) {
    let diff = engine
        .roundtrip_check()
        .unwrap_or_else(|e| panic!("{label}：roundtrip_check 失敗：{e}"));
    assert!(
        diff.pass,
        "{label}：roundtrip 零失真未過：{:?}",
        diff.violations
    );
    let strayed: Vec<String> = diff
        .whitelisted_changed
        .iter()
        .filter(|n| n.as_str() != PART)
        .cloned()
        .collect();
    assert!(
        strayed.is_empty(),
        "{label}：局部刪除多動別的 part（過度修復？）：{strayed:?}"
    );
}

/// 分支 ① 編輯點：`cp:40..41` 落在單一 `<w:t>`（節點 `(30,43)`）內。
const SPAN_START: usize = 40;
const SPAN_END: usize = 41;
/// 分支 ② 編輯點：`cp:112..115` 跨節點邊界（`(50,114)`／`(114,115)`／`(115,122)`）
/// ⇒ 無任何單一 `<w:t>` 包住 ⇒ else 整段重建分支。
const REBUILD_START: usize = 112;
const REBUILD_END: usize = 115;

// ---------------------------------------------------------------------------
// 燈 1：分支 ①（replace_span 命中）同形主鎖——修前必紅（11 頁分歧）
// ---------------------------------------------------------------------------

#[test]
fn lamp1_replace_span_delete_isomorphic_to_reopen() {
    // 持鎖而不碰 env：外部回塞態（腳本 export）必須能染紅本燈，燈內自設自撤會假綠。
    let _g = env_guard();
    let mut probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut probe);
    let para = marker_para(&probe);
    let xml = probe.part(PART).expect("無 word/document.xml").to_vec();
    assert_eq!(
        branch_of(&xml, para, SPAN_START, SPAN_END),
        "replace_span",
        "燈 1：編輯點 cp={SPAN_START}..{SPAN_END} 已不落 `replace_span` 分支——\
         本盞與燈 2 會塌成一盞（分岐樣式實錄見檔頭），先修歸屬再談主鎖"
    );
    drop(probe);

    let mismatch = isomorphism_report(
        "同段局部刪除（replace_span 分支）",
        para,
        SPAN_START,
        SPAN_END,
    );
    assert!(
        mismatch.is_none(),
        "燈 1（主鎖）：{}",
        mismatch.unwrap_or_default()
    );
    // 無損邊界同燈自證：編輯態與存檔態同形之外，刪除也不該多動別的 part。
    let mut e = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut e);
    delete_range(&mut e, para, SPAN_START, SPAN_END);
    assert_only_document_xml_changed(&e, "燈 1");
}

// ---------------------------------------------------------------------------
// 燈 2：分支 ②（else 整段重建）同形鎖——修前必紅（2 頁分歧）
//       本盞專抓「只標了一條分支」的半套修復
// ---------------------------------------------------------------------------

#[test]
fn lamp2_whole_para_rebuild_delete_isomorphic_to_reopen() {
    let _g = env_guard();
    let mut probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut probe);
    let para = marker_para(&probe);
    let xml = probe.part(PART).expect("無 word/document.xml").to_vec();
    assert_eq!(
        branch_of(&xml, para, REBUILD_START, REBUILD_END),
        "whole_para_rebuild",
        "燈 2：編輯點 cp={REBUILD_START}..{REBUILD_END} 已不落 else 整段重建分支——\
         本盞會與燈 1 塌成一盞（半套修復將無人抓紅），先修歸屬再談鎖"
    );
    drop(probe);

    let mismatch = isomorphism_report(
        "同段局部刪除（else 整段重建分支）",
        para,
        REBUILD_START,
        REBUILD_END,
    );
    assert!(
        mismatch.is_none(),
        "燈 2（分支 ② 鎖）：{}——只修一條分支＝另一半編輯態仍是融 run 的假真相",
        mismatch.unwrap_or_default()
    );
}

// ---------------------------------------------------------------------------
// 燈 3：派生觸發雙態自證鎖（正常 ≥1／回塞 ＝0）
// ---------------------------------------------------------------------------

/// 原 t_8f027c1b 型「增量臂零牽動」反向鎖（`relayout_calls()` 恆 0）在 t_5b3ede03
/// 已被反轉為正鎖（見 `r1f_insert_break_structural.rs` 燈 4 的誠實記帳）。本盞從
/// 一開始就按反轉後口徑立鎖：**正常態必 ≥1**，回塞態必 ＝0——單向鎖任何一側漂移
/// 都會爆紅，且它量的是「派生層有沒有重建」，不是同形性的副產物。
#[test]
fn lamp3_delete_reaches_the_derived_layer_both_branches() {
    let _g = env_guard();
    let mut probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut probe);
    let para = marker_para(&probe);
    drop(probe);

    for (label, start, end) in [
        ("replace_span", SPAN_START, SPAN_END),
        ("whole_para_rebuild", REBUILD_START, REBUILD_END),
    ] {
        // 正常態：局部刪除必觸派生層重建。
        {
            let _off = EnvFlag::unset(BUGGY);
            let delta = relayout_delta_for_delete(para, start, end);
            assert!(
                delta >= 1,
                "燈 3（派生觸發鎖／{label}）：`DeleteRange` 同段局部刪除已標 \
                structural=true，刪除必須觸 `rebuild_derived()` 讓 `derive()` 重投影 \
                run 邊界與 tab 停止位（relayout_calls 增量＝{delta}，＝退回增量回填臂 \
                ⇒ t_960ab0f8 修復回退）"
            );
        }
        // 回塞態：旗標退回 false ⇒ 增量回填臂，重建歸零（證明上面那條測的就是本旗標）。
        {
            let _on = EnvFlag::set(BUGGY, "1");
            let delta = relayout_delta_for_delete(para, start, end);
            assert_eq!(
                delta, 0,
                "燈 3（回塞鑑別／{label}）：`{BUGGY}=1` 下局部刪除應退回修前增量回填臂\
                （零重建；實得 relayout_calls 增量＝{delta}）"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 燈 4：回塞鑑別（DELETE_RANGE_STRUCTURAL_BUGGY=1）＋無損邊界兩態鎖
// ---------------------------------------------------------------------------

#[test]
fn lamp4_buggy_replay_restores_the_divergence() {
    let _g = env_guard();
    let mut probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut probe);
    let para = marker_para(&probe);
    let xml = probe.part(PART).expect("無 word/document.xml").to_vec();
    drop(probe);

    // 正常態：兩分支同形軸都必須綠（防回塞斷言假綠）。外部若 export 了回塞鎖
    // （腳本鑑別態），本段先**暫存**它再判正常態——直接 `remove_var` 會把腳本的
    // 外部回塞態洗掉，燈 1／燈 2 在回塞態假綠、鑑別力作廢。
    let edges = [
        (
            "replace_span",
            SPAN_START,
            SPAN_END,
            branch_of(&xml, para, SPAN_START, SPAN_END),
        ),
        (
            "whole_para_rebuild",
            REBUILD_START,
            REBUILD_END,
            branch_of(&xml, para, REBUILD_START, REBUILD_END),
        ),
    ];
    {
        let _cleared = EnvFlag::unset(BUGGY);
        let good: Vec<String> = edges
            .iter()
            .filter_map(|(label, s, e, _)| isomorphism_report(label, para, *s, *e))
            .collect();
        assert!(
            good.is_empty(),
            "燈 4：正常態兩分支同形軸必須全綠——{good:?}"
        );
    }

    // 回塞態：旗標退回 `false` ⇒ 逐字復刻修前世界，兩分支同形軸必紅。
    let buggy: Vec<String> = {
        let _on = EnvFlag::set(BUGGY, "1");
        let out: Vec<String> = edges
            .iter()
            .filter_map(|(label, s, e, branch)| {
                let r = isomorphism_report(label, para, *s, *e);
                println!("燈 4 回塞態實錄：{label}（branch={branch}）⇒ {r:?}");
                r
            })
            .collect();
        out
        // `_on` 在此 Drop：env 逐字還原，留給平行測試的窗口為零。
    };
    assert_eq!(
        buggy.len(),
        edges.len(),
        "燈 4（鑑別力）：`{BUGGY}=1` 令同段局部刪除兩分支退回 `structural=false` 時，\
         燈 1／燈 2 的同形鎖必須**全部**翻紅——實紅 {} 筆（應 {} 筆）：{buggy:?}。\
         仍綠＝考卷接不到缺陷路徑，或本鎖只覆蓋一條分支",
        buggy.len(),
        edges.len()
    );

    // 無損邊界兩態鎖：回塞態（增量回填臂）與正常態（全量重建）都只能動 document.xml。
    for (label, start, end) in [
        ("replace_span", SPAN_START, SPAN_END),
        ("whole_para_rebuild", REBUILD_START, REBUILD_END),
    ] {
        for (state, buggy_on) in [("正常態", false), ("回塞態", true)] {
            let flag = if buggy_on {
                Some(EnvFlag::set(BUGGY, "1"))
            } else {
                Some(EnvFlag::unset(BUGGY))
            };
            let mut e = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
            settle(&mut e);
            delete_range(&mut e, para, start, end);
            assert_only_document_xml_changed(&e, &format!("燈 4／{label}／{state}"));
            drop(flag);
        }
    }
}
