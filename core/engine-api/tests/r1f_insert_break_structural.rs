//! InsertBreak 未標 structural ⇒ 插分頁符後「編輯態」與「存檔重開態」分歧
//! （190 vs 191 頁）——先紅後綠考卷（t_8f027c1b）。
//!
//! 缺陷（R1-d worker 寫 byte 級同形考卷時發現、PM 讀碼坐實；本檔是其報單的考卷化）：
//! `Mutation::InsertBreak` 在 `apply_mutation_inner` 的 tuple 解構於臂尾回傳
//! `structural=false`，結尾是
//! `let skip_structural_rebuild = false; if structural && !skip_structural_rebuild { self.rebuild_derived() }`
//! ⇒ 插斷點**完全不觸 `rebuild_derived()`**，只改 `parts` 明文並做增量文字模型同步。
//! 但斷點的**語意**全在派生層、只在 `derive()` 重解析 parts 時才落地：
//! - `w:br w:type="page"` → `Paragraph::page_breaks`（`core/ooxml` `record_page_break`）
//! - 軟 `<w:br/>` → run 文字流插入換行碼點 `\n`（`handle_br_tag`）
//! - `<w:tab/>` → `Run::tab_count`（投影層據此展開水平推進）
//!
//! 後果（修前實錄，`examples/t8f_break_probe.rs` 探針，本檔交貨前刪除、數字入報告）：
//! bug65649（190 頁／15,934 段）段中插斷點後——
//! - `Page`：編輯態 **190** 頁／重開態 **191** 頁，逐頁顯示列表 **63** 頁分歧
//! - `Column`／`Tab`／`LineWrapping`：頁數同但逐頁顯示列表各 **7** 頁分歧
//!   （編輯態走增量臂、重開態走 `derive()`，run 切分與標記帳單兩套真相）
//! 對照組：同檔兩台全新引擎逐頁對照分歧 **0** 頁、零編輯 save→reopen 分歧 **0** 頁
//! ⇒ 上述分歧非基線抖動，全屬本缺陷。
//!
//! 修法（PM 定案方向，判定依據以實測落地）：**四種 `BreakKind` 全標 true**。
//! 逐型別的正當性（避免「為了過測而設 true」）：
//! - `Page`：`page_breaks` 不進版面 ⇒ 頁數分歧，必修（燈 1）。
//! - `LineWrapping`：軟換行只在 `derive()` 才展開成 `\n` ⇒ 燈 3 的**派生觸發探針**
//!   （編輯態 `paragraph_text` 是否含 `\n`）修前恆 false、修後恆 true——這盞直接
//!   量測「重建有沒有發生」，不是同形性的副產物。
//! - `Tab`：`tab_count` 只在 `derive()` 採集 ⇒ 水平推進分歧（燈 2 抓，修前紅）。
//! - `Column`：`handle_br_tag` 對 `w:type="column"` 目前**零解析效果**，故其分歧
//!   來源是「增量臂重寫 run 切分」而非欄断點語意；燈 2 修前同樣實紅。把它標 true
//!   的正當性是「寫了 OOXML 就必須讓派生層看見」的单一真相紀律＋修前實紅的觀測，
//!   本檔對其**誠實記帳**：Column 不宣稱自己是欄断點語意的修復（引擎尚未實作欄断點）。
//!
//! 盞別（本檔 5 盞；先紅後綠，紅燈實錄見交付報告）：
//! - 燈 1（**頁數分歧主鎖**）：插 `BreakKind::Page` ⇒ 編輯態頁數嚴格 +1（方向鎖：
//!   斷點在編輯態就該生效）＋與「save_docx() 再 `from_docx_bytes` 整包重開」逐頁
//!   顯示列表 byte-identical＋頁數相等＋save 收斂。**修前必紅（190 vs 191）**。
//! - 燈 2（**三型別同形鎖**）：`Column`／`Tab`／`LineWrapping` 各一筆，同口徑逐頁
//!   byte-identical＋頁數相等＋save 收斂。**修前必紅（各 7 頁分歧）**。
//! - 燈 3（**派生觸發探針鎖**）：軟換行後編輯態 `paragraph_text` 必須含換行碼點
//!   `\n`——該碼點只由 `derive()` 重解析 parts 產生，故本盞是「重建確實發生」的
//!   直接證據（排除「同形只是因為兩邊都沒跑」的恆真假綠）。**修前必紅（恆 false）**。
//! - 燈 4（**增量臂零牽動反向鎖**）：`InsertText` 仍走非結構增量臂——探針
//!   `Engine::relayout_calls()` 增量必須恆 0（本卡只動 `InsertBreak` 臂的旗標，
//!   不得把打字路徑一併拖進全量重建）。修前修後皆綠＝防修復過度的方向基準鎖。
//! - 燈 5（回塞鑑別 `INSERT_BREAK_STRUCTURAL_BUGGY=1`）：令旗標退回 `false` ⇒
//!   燈 1／燈 2／燈 3 的斷言必紅（逐字復刻修前世界）；正常態本燈同時驗證三者為真
//!   （防回塞斷言假綠）。env 口徑比照 `E2B_UNDERLINE_BUGGY`：入口 `remove_var`
//!   防外洩、set/remove 成對、只在單一測試內驅動、env 鎖 serialize。
//!
//! 禁區自查：本檔只讀引擎公開面（`apply_mutation`／`save_docx`／
//! `page_display_list_json`／`page_count`／`paragraph_text`／`relayout_calls`），
//! 不碰 `OoxmlDoc::save()` 本體、不碰 `rebuild_derived()` 本體（那是 R1-d／R1-e 的
//! 效能軸，本卡只管「該不該觸發」）。

use quire_engine::{BreakKind, DocPos, Engine, Mutation, SubDocTarget};

/// 190 頁／15,934 段的真實公文檔（PM 親測 44s 級），主鎖與同形鎖的 workload。
const BUG65649: &[u8] = include_bytes!("../../../corpus/poi/test-data_document_bug65649.docx");

/// env 翻動 serialize 鎖（比照 `r1_redo_multistep.rs` 的 `R1_ENV` 口徑）：燈 5 翻
/// env 期間其餘各盞不會被同進程平行執行緒誤染（env 是進程級全域態）。
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn env_guard() -> std::sync::MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn settle(engine: &mut Engine) {
    while !engine.is_settled() {
        engine.reflow_step_json();
    }
}

fn insert_break(engine: &mut Engine, para: usize, cp: usize, kind: BreakKind) {
    engine
        .apply_mutation(Mutation::InsertBreak {
            target: SubDocTarget::Body,
            pos: DocPos { para, cp },
            kind,
        })
        .unwrap_or_else(|e| panic!("InsertBreak({kind:?}) para={para} cp={cp} 失敗：{e:?}"));
    settle(engine);
}

/// 表格索引摘要（比照 `r1d_break_carry.rs` 口徑）：編輯點避開表槽，免得本卡缺陷
/// 與表格槽增量軸（R1-d 刀 1）混在一起，鑑別力不純。
#[derive(Debug, serde::Deserialize)]
struct TableSummary {
    para_start: usize,
    para_end: usize,
}

/// 挑一段「遠離全部表格、文字夠長（≥300 碼點）、本身不含換行」的段——br-page 插
/// 段中才保證該段後半必然換頁（頁數嚴格 +1），軟換行才有可觀測的行序變動。
fn long_para_far_from_tables(engine: &Engine) -> usize {
    let spans: Vec<TableSummary> =
        serde_json::from_str(&engine.tables_summary_json()).expect("tables_summary_json 解析失敗");
    let n = engine.paragraph_count();
    for para in (n / 2..n).step_by(7) {
        if spans.iter().all(|t| para < t.para_start || para >= t.para_end) {
            if let Some(text) = engine.paragraph_text(para) {
                if text.chars().count() >= 300 && !text.contains('\n') {
                    return para;
                }
            }
        }
    }
    panic!("找不到遠離表格且文字夠長的段（workload 異常）");
}

/// 同形判定體（比照 `r1d_break_carry.rs` 主鎖口徑）：回傳第一處分歧的描述，
/// `None`＝逐頁顯示列表 byte-identical ＋頁數相等＋save 收斂。不 panic——燈 5
/// 需要在回塞態把「紅」當成可斷言的返回值。
fn isomorphism_report(label: &str, para: usize, kind: BreakKind) -> Option<String> {
    let mut a = Engine::from_docx_bytes(BUG65649).expect("A 開檔失敗");
    settle(&mut a);
    insert_break(&mut a, para, 100, kind);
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
    for p in 0..a.page_count() {
        let da = a
            .page_display_list_json(p)
            .unwrap_or_else(|| panic!("{label}：A 第 {p} 頁缺失"));
        let dc = c
            .page_display_list_json(p)
            .unwrap_or_else(|| panic!("{label}：C 第 {p} 頁缺失"));
        if da != dc {
            return Some(format!(
                "{label}：第 {p} 頁顯示列表分歧（編輯態 {} 字元 vs 重開態 {} 字元）",
                da.len(),
                dc.len()
            ));
        }
    }
    let saved_c = c.save_docx().expect("C 存檔失敗");
    if saved != saved_c {
        return Some(format!(
            "{label}：save 未收斂（A.save_docx() 與重開後 C.save_docx() 位元組不同）"
        ));
    }
    None
}

/// 燈 1 判定體：編輯態頁數必須嚴格 +1（斷點在編輯態就該生效），再走同形判定。
fn page_break_lock() -> Option<String> {
    let mut probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut probe);
    let fresh_pages = probe.page_count();
    let para = long_para_far_from_tables(&probe);
    drop(probe);

    let mut a = Engine::from_docx_bytes(BUG65649).expect("A 開檔失敗");
    settle(&mut a);
    insert_break(&mut a, para, 100, BreakKind::Page);
    if a.page_count() != fresh_pages + 1 {
        return Some(format!(
            "br-page 未在編輯態生效：基準 {fresh_pages} 頁，插斷點後 {} 頁（預期 {}）\
             ——斷點只改 parts 明文、不進版面即本卡病灶",
            a.page_count(),
            fresh_pages + 1
        ));
    }
    isomorphism_report("br-page", para, BreakKind::Page)
}

/// 燈 3 判定體：軟換行的換行碼點 `\n` 只由 `derive()` 重解析 parts 產生，故
/// 「編輯態段落文字含 `\n`」＝派生層確實重建過的直接證據。
fn derived_soft_break_lock() -> Option<String> {
    let mut probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut probe);
    let para = long_para_far_from_tables(&probe);
    drop(probe);

    let mut a = Engine::from_docx_bytes(BUG65649).expect("A 開檔失敗");
    settle(&mut a);
    insert_break(&mut a, para, 100, BreakKind::LineWrapping);
    let text = a.paragraph_text(para).unwrap_or_default();
    if !text.contains('\n') {
        return Some(format!(
            "插 `<w:br/>` 後編輯態段 {para} 文字未含換行碼點 `\\n`（len={}）\
             ——該碼點僅由 `derive()` 產生 ⇒ 派生層未被重建（本卡缺陷形態）",
            text.chars().count()
        ));
    }
    None
}

// ---------------------------------------------------------------------------
// 燈 1：頁數分歧主鎖（修前必紅：190 vs 191）
// ---------------------------------------------------------------------------

#[test]
fn lamp1_page_break_editing_state_matches_reopen() {
    let _g = env_guard();
    std::env::remove_var("INSERT_BREAK_STRUCTURAL_BUGGY");
    let mismatch = page_break_lock();
    assert!(
        mismatch.is_none(),
        "燈 1（主鎖）：{}",
        mismatch.unwrap_or_default()
    );
}

// ---------------------------------------------------------------------------
// 燈 2：三型別同形鎖（修前必紅：各 7 頁分歧）
// ---------------------------------------------------------------------------

#[test]
fn lamp2_column_tab_linewrapping_isomorphic() {
    let _g = env_guard();
    std::env::remove_var("INSERT_BREAK_STRUCTURAL_BUGGY");
    let mut probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut probe);
    let para = long_para_far_from_tables(&probe);
    drop(probe);

    let mut failures = Vec::new();
    for kind in [BreakKind::Column, BreakKind::Tab, BreakKind::LineWrapping] {
        if let Some(r) = isomorphism_report(&format!("{kind:?}"), para, kind) {
            failures.push(r);
        }
    }
    assert!(
        failures.is_empty(),
        "燈 2：插斷點後編輯態與整包重開必須逐頁同形——\n{}",
        failures.join("\n")
    );
}

// ---------------------------------------------------------------------------
// 燈 3：派生觸發探針鎖（修前必紅：編輯態段落文字恆不含 \n）
// ---------------------------------------------------------------------------

#[test]
fn lamp3_soft_break_reaches_the_derived_layer() {
    let _g = env_guard();
    std::env::remove_var("INSERT_BREAK_STRUCTURAL_BUGGY");
    let mismatch = derived_soft_break_lock();
    assert!(
        mismatch.is_none(),
        "燈 3（派生觸發探針）：{}",
        mismatch.unwrap_or_default()
    );
}

// ---------------------------------------------------------------------------
// 燈 4：增量臂零牽動反向鎖（修前修後皆綠＝防修復過度）
// ---------------------------------------------------------------------------

#[test]
fn lamp4_insert_text_stays_on_the_incremental_arm() {
    let _g = env_guard();
    std::env::remove_var("INSERT_BREAK_STRUCTURAL_BUGGY");
    let mut probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut probe);
    let para = long_para_far_from_tables(&probe);
    drop(probe);

    let mut e = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut e);
    Engine::reset_relayout_calls();
    e.apply_mutation(Mutation::InsertText {
        target: SubDocTarget::Body,
        pos: DocPos { para, cp: 5 },
        text: "字".to_string(),
        style_override: None,
    })
    .expect("InsertText 失敗");
    settle(&mut e);
    assert_eq!(
        Engine::relayout_calls(),
        0,
        "燈 4（反向鎖）：`InsertText` 走非結構增量臂，不得因本卡被牽動進全量重建路徑\
         （relayout_calls 增量＝{}）",
        Engine::relayout_calls()
    );
}

// ---------------------------------------------------------------------------
// 燈 5：回塞鑑別（INSERT_BREAK_STRUCTURAL_BUGGY=1）
// ---------------------------------------------------------------------------

#[test]
fn lamp5_buggy_replay_restores_the_divergence() {
    let _g = env_guard();
    // 入口 remove_var 防同進程平行測試外洩（比照 `E2B_UNDERLINE_BUGGY` 紀律）。
    std::env::remove_var("INSERT_BREAK_STRUCTURAL_BUGGY");

    // 正常態：三軸都必須成立（防回塞斷言假綠）。
    let good_page = page_break_lock();
    let good_soft_derived = derived_soft_break_lock();
    let mut probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut probe);
    let para = long_para_far_from_tables(&probe);
    drop(probe);
    let good_kinds: Vec<String> = [
        BreakKind::Page,
        BreakKind::Column,
        BreakKind::Tab,
        BreakKind::LineWrapping,
    ]
    .into_iter()
    .filter_map(|k| isomorphism_report(&format!("{k:?}"), para, k))
    .collect();
    assert!(
        good_page.is_none() && good_soft_derived.is_none() && good_kinds.is_empty(),
        "燈 5：正常態三軸必須全綠——{:?}｜{:?}｜{:?}",
        good_page,
        good_soft_derived,
        good_kinds
    );

    // 回塞態：旗標退回 `false` ⇒ 逐字復刻修前世界，三軸必紅。
    std::env::set_var("INSERT_BREAK_STRUCTURAL_BUGGY", "1");
    let buggy_page = page_break_lock();
    let buggy_derived = derived_soft_break_lock();
    let buggy_kinds: Vec<String> = [
        BreakKind::Page,
        BreakKind::Column,
        BreakKind::Tab,
        BreakKind::LineWrapping,
    ]
    .into_iter()
    .filter_map(|k| isomorphism_report(&format!("{k:?}"), para, k))
    .collect();
    // set/remove 成對：缺陷形態的讀取已在 remove 之前完成。
    std::env::remove_var("INSERT_BREAK_STRUCTURAL_BUGGY");

    let buggy_page = buggy_page.expect(
        "燈 5（鑑別力）：`INSERT_BREAK_STRUCTURAL_BUGGY=1` 令 InsertBreak 退回 \
         `structural=false` 時，燈 1 主鎖必須翻紅——仍綠＝考卷接不到缺陷路徑",
    );
    let buggy_derived = buggy_derived.expect(
        "燈 5（鑑別力）：回塞態下燈 3 的派生觸發探針也必須翻紅（`\n` 不進文字模型）\
         ——仍綠＝LineWrapping 標 true 是為過測而設，判定依據不成立",
    );
    assert!(
        buggy_kinds.len() == 4,
        "燈 5（鑑別力）：回塞態四型別同形鎖必須全部翻紅，實紅 {} 筆：{:?}",
        buggy_kinds.len(),
        buggy_kinds
    );
    println!(
        "燈 5 回塞態實錄（必紅雨）：\n  ① {buggy_page}\n  ② {buggy_derived}\n  ③ 四型別同形鎖全紅：{:?}",
        buggy_kinds
    );
}
