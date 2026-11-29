//! R2-b（第二意見審查 HIGH-1）：`apply_batch` 回滾必須**誠實**——不得把
//! 「撤不動」吞掉後仍回報原始錯誤、偽稱已原子回滾。
//!
//! 缺陷（外部補丁 Batch-2 帶入，agy/neon 第二意見坐實，本地實走確認存在）：
//! 舊實作回滾寫成 `for _ in 0..applied_count { let _ = self.undo(); }`，三個
//! 靜默破口：
//!   1. `undo()` 自身失敗（`rebuild_derived()` 失敗／span 越界）時會把該 entry
//!      **推回棧頂**（`mutation.rs` apply 失敗回滾路徑），固定次數迴圈遂對同一筆
//!      失敗 entry 反覆重試，前面已套用的操作永久殘留，呼叫端只拿到原始 `Err(e)`。
//!   2. 批次中途遇 `ReversibilityLevel::Irreversible`（`mutation_k29c.rs` 媒體
//!      回收路徑）走 `undo_stack.clear()` ⇒ 回滾提前見底 `Ok(None)`，`op1`／
//!      `op2` 永久殘留卻回報失敗。
//!   3. 每筆 `apply_mutation` 都呼叫 `trim_undo_stack()`（200 筆／128 MiB 上限）
//!      ⇒ 超過 200 筆的長批次中途早期 entry 已被裁除，回滾見底後**靜默**停止。
//!
//! 修法（本檔鎖死）：回滾以「已套用次數」為上限逐筆 `undo()`，遇 `Ok(None)` 或
//! `Err` 立即停止並把「已撤銷 X/N 步、文件可能處於部分套用態」寫進回傳錯誤；
//! 全數撤銷成功時仍如實回報原始錯誤（不誇大）。
//!
//! 盞別（本檔 3 盞）：
//! - 燈 1（正常路徑原子性鎖）：批次第 2 筆失敗 → `word/document.xml` 必須
//!   **逐位元組**等於批次前，且 `can_redo()` 維持批次前狀態（既有紅燈；修前
//!   修後皆綠，鎖「修復不得過度」的反向邊界）。
//! - 燈 2（redo 棧不被批次污染鎖）：先鋪一筆可重做歷史 → 批次失敗 →
//!   `can_redo()` 必須仍為 true（批次不得把既有 redo 歷史一起清掉）。
//! - 燈 3（超上限誠實回報鎖，修前必紅）：單批 201 筆成功＋第 202 筆失敗，
//!   `trim_undo_stack` 已在中途自棧底裁除早期 entry ⇒ 回滾必然見底。修前形態：
//!   回傳的是**原始** `ParagraphOutOfBounds`（完全看不出半回滾）；修後必須在
//!   錯誤訊息裡出現「部分套用態」與已撤銷步數。本燈同時斷言文件確實留有殘留
//!   編輯（如實記錄邊界，不假裝修好了物理上不可能原子的案例）。
//!
//! 繁中註解，禁簡體禁 emoji，署名 ADT109119。

use quire_engine::{DocPos, Engine, Mutation, SubDocTarget};

const FX: &[u8] = include_bytes!("../../../fixtures/style_cascade.docx");

fn settle(engine: &mut Engine) {
    while !engine.is_settled() {
        engine.reflow_step_json();
    }
}

fn engine() -> Engine {
    let mut e = Engine::from_docx_bytes(FX).expect("開啟 fixtures/style_cascade.docx 失敗");
    settle(&mut e);
    e
}

fn document_xml(e: &Engine) -> String {
    String::from_utf8_lossy(e.part("word/document.xml").expect("必須有 document.xml")).into_owned()
}

/// 合法插入（燈 1／燈 3 鋪料用）。
fn ins(para: usize, cp: usize, text: &str) -> Mutation {
    Mutation::InsertText {
        target: SubDocTarget::Body,
        pos: DocPos { para, cp },
        text: text.to_string(),
        style_override: None,
    }
}

/// 必然失敗且**不產生任何副作用**的操作：段落索引越界，在動 parts 前即拒。
fn ins_oob() -> Mutation {
    Mutation::InsertText {
        target: SubDocTarget::Body,
        pos: DocPos {
            para: 9_999_999,
            cp: 0,
        },
        text: "不該落庫".to_string(),
        style_override: None,
    }
}

// ─────────────── 燈 1：正常路徑原子性（批次失敗＝文件逐位元組回到批次前） ───────────────

#[test]
fn r2b_lamp1_batch_failure_restores_document_byte_exact() {
    let mut e = engine();
    let xml_before = document_xml(&e);
    let redo_before = e.can_redo();

    let res = e.apply_batch(vec![ins(0, 4, "甲"), ins(1, 4, "乙"), ins_oob()]);
    let err = match res {
        Ok(_) => panic!("含越界操作的批次不得回報成功"),
        Err(err) => err,
    };

    // 前兩筆必須被完整撤銷：document.xml 逐位元組等於批次前。
    assert_eq!(
        document_xml(&e),
        xml_before,
        "批次失敗後 document.xml 必須逐位元組回到批次前（原子回滾），錯誤={err:?}"
    );
    assert!(
        !document_xml(&e).contains('甲') && !document_xml(&e).contains('乙'),
        "已套用的批次操作不得殘留"
    );
    // 本批次全數撤銷成功 ⇒ 錯誤如實是原始那筆（不誇大成回滾錯誤）。
    let msg = format!("{err:?}");
    assert!(
        msg.contains("ParagraphOutOfBounds") || msg.contains("越界"),
        "全數撤銷成功時應回報原始錯誤，實得：{msg}"
    );
    assert_eq!(e.can_redo(), redo_before, "批次失敗不得改變 redo 可用性");
    // 回滾後引擎仍可正常編輯與存檔（半態不得留髒派生層）。
    e.apply_mutation(ins(0, 4, "丙")).expect("回滾後仍能編輯");
    settle(&mut e);
    assert!(document_xml(&e).contains('丙'));
    e.roundtrip_check()
        .expect("回滾後 roundtrip 未觸碰 part 零失真仍須成立");
}

// ─────────────── 燈 2：批次失敗不得清掉既有 redo 歷史 ───────────────

#[test]
fn r2b_lamp2_failed_batch_preserves_pre_existing_redo_stack() {
    let mut e = engine();
    // 鋪一筆可重做歷史：編輯一筆後 undo ⇒ redo_stack 有 1 筆。
    e.apply_mutation(ins(0, 4, "既有編輯")).expect("鋪料編輯");
    settle(&mut e);
    e.undo().expect("鋪料 undo").expect("鋪料 undo 須回 Some");
    settle(&mut e);
    assert!(e.can_redo(), "前置：必須有既有 redo 歷史");

    let res = e.apply_batch(vec![ins(1, 4, "丁"), ins_oob()]);
    assert!(res.is_err(), "含越界操作的批次必須失敗");

    assert!(
        e.can_redo(),
        "失敗批次不得把既有 redo 歷史一併清空（apply_batch 進場 take、出場還原）"
    );
    e.redo().expect("既有 redo 必須仍可重做");
    settle(&mut e);
    assert!(
        document_xml(&e).contains("既有編輯"),
        "重做既有編輯後文件須帶回該文字"
    );
    assert!(
        !document_xml(&e).contains('丁'),
        "失敗批次的已套用操作不得因 redo 重放而復活"
    );
}

// ─────────── 燈 3：超 trim 上限的長批次失敗必須誠實標註部分套用態（修前必紅） ───────────

/// `trim_undo_stack` 的 entry 上限（`mutation.rs` 常數）。跨過它才能讓回滾在中途
/// 見底，這是最省成本的可重現半回滾觸發路徑。
const MAX_UNDO_ENTRIES: usize = 200;

#[test]
fn r2b_lamp3_over_trim_limit_batch_reports_partial_state_honestly() {
    let mut e = engine();
    let mut ops: Vec<Mutation> = (0..MAX_UNDO_ENTRIES + 1)
        .map(|i| ins(i % 2, 0, &format!("長批次{i}")))
        .collect();
    ops.push(ins_oob());

    let err = match e.apply_batch(ops) {
        Ok(_) => panic!("末筆越界的長批次不得回報成功"),
        Err(err) => err,
    };
    let msg = format!("{err:?}");

    // 修前形態：只回原始的 ParagraphOutOfBounds，完全看不出回滾見底。
    // 修後鐵律：必須明示「部分套用態」＋已撤銷／應撤步數。
    assert!(
        msg.contains("部分套用態"),
        "超上限長批次回滾見底時必須誠實標註部分套用態，實得：{msg}"
    );
    assert!(
        msg.contains("已撤銷") || msg.contains("僅能撤銷"),
        "錯誤訊息必須量化已撤銷步數讓呼叫端能判斷風險，實得：{msg}"
    );

    // 如實記錄物理邊界：見底案例確實會留下未撤銷的編輯（本燈不是宣稱已修成
    // 原子，而是鎖死「不可偽稱原子」）。若未來實作改成快照式真原子回滾，本斷言
    // 會紅並要求同步改卷——這是刻意的tripwire。
    let xml = document_xml(&e);
    assert!(
        (0..MAX_UNDO_ENTRIES + 1).any(|i| xml.contains(&format!("長批次{i}"))),
        "本燈的觸發前提：超上限長批次必然有殘留編輯（若已被真原子化，請改卷為\n        『殘留數＝0 且錯誤訊息不再需要部分套用態』）"
    );
}
