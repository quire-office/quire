//! R1-d 刀 2 紅燈考卷：段落斷行快取跨 derive 存活（`LayoutEngine` 指紋播種）。
//!
//! 卡面（R1-d 刀 2）：「layout 斷行快取跨 derive 存活——段落級聯尺/斷行快取以
//! `(text, width_axis, size_axis)` 指紋門控搬運，任一軸變即保守全清；守門模式
//! 比照 `update_pack_params`（8d8d6c4）先例」。**搬運的正當性不是約定，是可證
//! 的純函數復用**：`LayoutEngine::break_para(i)` 是
//! `(texts[i], breaks[i], section_break_w_pt(params, sections, i),
//! grid.size_of(i), grid.advance_scale_of(i), grid.punct_arm_of(i))` 的純函數
//! ——本刀把「上一次快取項的這六軸與本次全部相符」當成搬運閘門，相符 ⇒ 重跑
//! 必然產出逐位元組相同的 `ParagraphLayout` ⇒ 直接搬運。任一軸對不上（段文字、
//! br-page 斷點、逐段可用寬、段字級、run 級水平尺、標點覆寫臂）⇒ 保守重斷該段；
//! 寬軸四軸（page_w／左右邊距／字級／行距）或 `sections` 本體任一變 ⇒ 整批不搬
//! （逐段指紋涵蓋不了「寬軸整體換算」的變更，全清守門口徑比照 8d8d6c4）。
//!
//! 燈序列（先紅後綠口徑，比照 `r1d_slot_carry`）。**編輯點一律選 `structural=true`
//! 的 Mutation**——`InsertText`／`InsertBreak` 走非結構增臂（不經 `rebuild_derived`，
//! 見「附記」），在本刀的跨 derive 路徑上零貢獻：
//!   **t_5b3ede03 現況更正（不改寫歷史，只防誤讀）**：上述前提已兩度失效——
//!   `InsertBreak` 由 t_8f027c1b、`InsertText` 由 t_5b3ede03 相繼標上 `structural=true`
//!   （編輯態與重開態同形為最高宣稱，回填文字不等於重投影派生層）。本卷燈序列
//!   的編輯點選型**不需要改**（`SetParagraphStyle`／`FormatTextRange`／
//!   `SplitParagraph` 涵蓋的三個方向仍完整），但「打字臂對跨 derive 搬運零貢獻」
//!   這句話現在不成立：打字也走 `rebuild_derived()`，故打字臂會如實觸發刀 2 的
//!   斷行快取搬運（髒段只有一段）。本檔考卷未對打字臂設斷言，實測全盞綠。
//! - 燈 1（**byte 級同形主鎖**，K29 口徑）：bug65649（190 頁／15,934 段）上三個
//!   編輯點的編輯態引擎 A 與「A.save_docx() 再 `from_docx_bytes` 整包重開」的
//!   引擎 C 逐頁顯示列表 JSON byte-identical＋頁數相同＋存檔位元組
//!   byte-identical。三個編輯點閘門的三個方向：
//!   ① `SetParagraphStyle` 置中（對齊不進斷行軸 ⇒ 全段應搬運）——全搬態正確性；
//!   ② `FormatTextRange` 段首字級 22pt（size 軸變 ⇒ 該段必重斷、其餘搬運）——
//!   細閘的「髒段不搬」；
//!   ③ `SplitParagraph` 一段拆兩段（段數＋1 ⇒ 斷點之後索引全體漂移，逐段
//!   指紋必大量落空）——最保守態也必須逐頁同形。
//!   **修前兩側同路徑＝基準鎖（平凡綠）**；搬運刀落地後本盞才是真鑑別——任何
//!   錯搬（髒段沿用舊斷行）都讓該頁行序立刻爆紅。
//! - 燈 2（**搬運路徑必達鎖**，先紅主鎖）：段首字級變更之後，探針增量
//!   `斷行搬運 ≥ 1000`（bug65649 共 15,934 段，改一段 ⇒ 絕大多數段應搬運）。
//!   **修前必紅**：跨 derive 播種不存在 ⇒ 每輪 `cache` 全 `None`、增量恆 0
//!   （實錄：修前 `rebuild_full` 髒段 15934/15934，見 docs/r1b-perf-baseline.md
//!   R1-d 章）。這盞鎖的是「考卷測的就是這條路徑」，沒有它燈 1 綠可能只是因為
//!   快取根本沒被走到（恆真假綠）。門檻取 1000（遠低於實測搬運數、遠高於雜訊）
//!   ＝穩過不誤報。
//! - 燈 3（**髒段必重斷鎖**，方向鎖）：段首字級變更（size 軸變）之後，探針增量
//!   `斷行實跑 ≥ 1`——被改那段的指紋必然對不上 ⇒ 不得搬運。修前也綠（每輪全實
//!   跑）＝方向基準鎖；修後仍綠才是「搬運沒有搬過頭」的證據（與燈 2 合成雙向
//!   鎖：搬夠多、且髒段一個都不許搬）。
//!
//! 鑑別回塞（完成閘門 3）：`R1D_BREAK_CARRY_BUGGY=1`（由
//! `scripts/r1d_carry_buggy_replay.sh` 外部執行，本檔內**不設 env**，比照
//! `R1B_NOTE_SEED_BUGGY`／`R1D_SLOT_CARRY_BUGGY` 紀律）把播種閘門刷成恆等不放行
//! ⇒ 燈 2 必紅（搬運增量回 0），燈 1／燈 3 兩態都綠（正確性鎖與速度鎖正交）。
//!
//! 附記（本刀誠實記帳／**非本刀病灶**）：寫燈 1c 原形（`InsertBreak` br-page）
//! 時撞到一個**先於本刀存在**的缺陷——`mutation.rs` 的 `InsertBreak` 帶
//! `structural=false`，插 br-page 只改 parts 明文、不觸 `rebuild_derived`，故
//! `breaks`（br-page 碼點表）不進版面 ⇒ 編輯態不換頁而存檔重開態換頁（BUGGY
//! 雙鎖回塞態下同樣紅＝與本刀零關聯的既有病灶）。該臂屬本卡禁區（`mutation.rs`
//! 「如需要 → block 交 PM」），本刀不動它、不掩蓋它：考卷改走 `structural=true`
//! 的 `SplitParagraph` 驗證索引漂移態，缺陷另卡交 PM 路由（本檔註記即報單）。
//!
//! 無損零回退（本卡最高優先）由 K29 系列 `byte_identical`／roundtrip corpus
//! 守門；本檔只鎖「重建路徑的派生同形與斷行搬運」。

use quire_engine::{DocPos, DocRange, Engine, Mutation, RunDirectPatch, SubDocTarget};

const BUG65649: &[u8] = include_bytes!("../../../corpus/poi/test-data_document_bug65649.docx");

/// 表格索引摘要（`tables_summary_json` 每項＝一張根表的輕量事實）。
#[derive(Debug, serde::Deserialize)]
struct TableSummary {
    para_start: usize,
    para_end: usize,
}

fn table_summaries(engine: &Engine) -> Vec<TableSummary> {
    serde_json::from_str(&engine.tables_summary_json()).expect("tables_summary_json 解析失敗")
}

/// 遠離全部表格槽區間的段（本刀燈 1／燈 2／燈 3 的編輯點，不牽動表槽）。
fn para_far_from_tables(engine: &Engine) -> usize {
    let spans = table_summaries(engine);
    let n = engine.paragraph_count();
    for para in (n / 2..n).step_by(7) {
        if spans
            .iter()
            .all(|t| para < t.para_start || para >= t.para_end)
        {
            return para;
        }
    }
    panic!("找不到遠離表格的段（workload 異常）");
}

/// **byte 級同形主鎖**的執行體：套用編輯後與「存檔整包重開」的獨立引擎逐頁對照。
fn assert_isomorphic_to_full_reopen(label: &str, edit: impl Fn(&mut Engine)) {
    let mut a = Engine::from_docx_bytes(BUG65649).expect("A 開檔失敗");
    edit(&mut a);
    let saved = a.save_docx().expect("A 存檔失敗");
    let c = Engine::from_docx_bytes(&saved).expect("C（整包重開）失敗");

    assert_eq!(
        a.page_count(),
        c.page_count(),
        "{label}：A（增量重建）與 C（整包重開）頁數必須相同"
    );
    assert!(
        a.page_count() >= 150,
        "{label}：workload 頁數異常：{}",
        a.page_count()
    );
    for p in 0..a.page_count() {
        let da = a
            .page_display_list_json(p)
            .unwrap_or_else(|| panic!("{label}：A 第 {p} 頁缺失"));
        let dc = c
            .page_display_list_json(p)
            .unwrap_or_else(|| panic!("{label}：C 第 {p} 頁缺失"));
        assert_eq!(
            da, dc,
            "{label}：第 {p} 頁顯示列表必須 byte-identical（增量≡重開）"
        );
    }
    assert_eq!(
        saved,
        c.save_docx().expect("C 存檔失敗"),
        "{label}：save 收斂性（A.save_docx() ≡ C.save_docx()）"
    );
}

fn align_center(engine: &mut Engine, para: usize) {
    engine
        .apply_mutation(Mutation::SetParagraphStyle {
            target: SubDocTarget::Body,
            para_range: para..=para,
            patch: quire_engine::ParaPropsPatch {
                alignment: Some(String::from("center")),
                ..Default::default()
            },
        })
        .unwrap_or_else(|e| panic!("SetParagraphStyle（段 {para}）失敗：{e}"));
}

fn run_size_edit(engine: &mut Engine, para: usize) {
    engine
        .apply_mutation(Mutation::FormatTextRange {
            range: DocRange {
                target: SubDocTarget::Body,
                start: DocPos { para, cp: 0 },
                end: DocPos { para, cp: 1 },
            },
            patch: RunDirectPatch {
                size_pt: Some(22.0),
                ..Default::default()
            },
        })
        .unwrap_or_else(|e| panic!("FormatTextRange 字級（段 {para}）失敗：{e}"));
}

/// 燈 1a：對齊變更（不進斷行軸）⇒ 全段應搬運，仍與整包重開逐頁同形。
#[test]
fn lamp1a_isomorphism_on_full_carry_edit() {
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = para_far_from_tables(&probe);
    assert!(
        probe.paragraph_count() > 10_000,
        "workload 段數異常（本刀需要多段檔）：{}",
        probe.paragraph_count()
    );
    assert_isomorphic_to_full_reopen("置中（斷行全搬態）", |e| {
        align_center(e, para);
    });
}

/// 燈 1b：段首字級變更 ⇒ size 軸變，該段必重斷，仍與整包重開逐頁同形。
#[test]
fn lamp1b_isomorphism_on_run_size_edit() {
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = para_far_from_tables(&probe);
    assert_isomorphic_to_full_reopen("run 字級變更（size 軸變）", |e| {
        run_size_edit(e, para);
    });
}

/// 燈 1c：一段拆兩段 ⇒ 斷點之後段索引全體漂移，逐段指紋大量落空的最保守態
/// 也必須逐頁同形（若有人拿「索引相同」當唯一搬運依據，這裡立刻爆紅）。
#[test]
fn lamp1c_isomorphism_on_paragraph_split_drift() {
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = para_far_from_tables(&probe);
    assert_isomorphic_to_full_reopen("SplitParagraph（段索引漂移）", |e| {
        e.apply_mutation(Mutation::SplitParagraph {
            target: SubDocTarget::Body,
            pos: DocPos { para, cp: 1 },
        })
        .unwrap_or_else(|er| panic!("SplitParagraph（段 {para}）失敗：{er}"));
    });
}

/// 燈 2（**先紅主鎖**）：段首字級變更之後，斷行搬運探針增量必 ≥1000。
///
/// 修前必紅：跨 derive 播種不存在 ⇒ 每輪 `cache` 全 `None`、`斷行搬運` 增量恆 0
/// （實錄 `rebuild_full 204ms（break_para 199，髒段 15934/15934）`）。修後：
/// 改一段 ⇒ 未觸及段全部命中指紋 ⇒ 上萬段搬運，門檻 1000 穩過。探針是全域
/// AtomicU64，同程平行測試只會**增加**兩側計數，故只斷「正向增量」不斷精確值。
#[test]
fn lamp2_untouched_paragraphs_take_the_break_carry() {
    let mut engine = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = para_far_from_tables(&engine);
    Engine::reset_derive_probe();
    let before = Engine::derive_probe_snapshot();
    run_size_edit(&mut engine, para);
    let after = Engine::derive_probe_snapshot();
    let break_built_delta = after.2 - before.2;
    let break_reused_delta = after.3 - before.3;
    assert!(
        break_reused_delta >= 1000,
        "段首字級變更（size 軸變）之後，斷行快取搬運增量必 ≥1000（實得 reused={break_reused_delta} built={break_built_delta}）——\
         播種臂未被走到＝本刀未落地或全清守門過嚴（燈 1 的綠將只是恆真）"
    );
}

/// 燈 4（**原欠債燈，已解鎖轉永久護欄**）：插 br-page（`InsertBreak { kind: Page }`）
/// 之後，編輯態必須與存檔重開態頁數相同。
///
/// 原欠債（已清）：`mutation.rs` 的 `Mutation::InsertBreak` 臂曾帶 `structural=false`
/// ⇒ 插 br-page 只寫 `word/document.xml` 明文、不觸 `rebuild_derived` ⇒ `breaks`
/// （br-page 碼點表）不進版面 ⇒ **編輯態不換頁**，而存檔重開態換頁。
/// 實錄（bug65649，段索引取 `para_far_from_tables`）：修前 `left: 190, right: 191`。
/// **先於本刀存在**：雙 BUGGY 鎖回塞態同紅，與刀 1／刀 2 零關聯；`mutation.rs` 屬
/// 本卡禁區，本刀期間一個位元組都沒動。
/// 解鎖實錄：返修卡 t_8f027c1b（832fd21 四型別全標 `structural=true`）入本地 main，
/// 本分支 merge main 後 `cargo test -- --ignored` 實錄本盞 ok（燈由紅轉綠＝修復坐實），
/// 依卡面紀律解 `#[ignore]` 轉永久護欄——插斷點若再退化成不觸 rebuild，本盞立刻爆紅。
#[test]
fn lamp4_page_break_insert_matches_full_reopen_page_count() {
    let mut a = Engine::from_docx_bytes(BUG65649).expect("A 開檔失敗");
    let para = para_far_from_tables(&a);
    a.apply_mutation(Mutation::InsertBreak {
        target: SubDocTarget::Body,
        pos: DocPos { para, cp: 0 },
        kind: quire_engine::BreakKind::Page,
    })
    .unwrap_or_else(|e| panic!("InsertBreak（段 {para}）失敗：{e}"));
    let saved = a.save_docx().expect("A 存檔失敗");
    let c = Engine::from_docx_bytes(&saved).expect("C（整包重開）失敗");
    assert_eq!(
        a.page_count(),
        c.page_count(),
        "插 br-page 之後，編輯態（未重 derive）與存檔重開態頁數必須相同——\
         不同＝breaks 表未隨 br-page 更新（`structural=false` 病灶）"
    );
}

/// 燈 3（**髒段必重斷鎖**）：段首字級變更之後，斷行實跑增量必 ≥1。
///
/// 與燈 2 合成雙向鎖：搬夠多（≥1000）＋髒段一個都不許搬（實跑 ≥1）。修前也綠
/// （每輪全實跑）＝方向基準鎖，修後仍綠才是「搬運沒有搬過頭」的證據。
#[test]
fn lamp3_resized_paragraph_is_never_carried() {
    let mut engine = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = para_far_from_tables(&engine);
    Engine::reset_derive_probe();
    let before = Engine::derive_probe_snapshot();
    run_size_edit(&mut engine, para);
    let after = Engine::derive_probe_snapshot();
    let break_built_delta = after.2 - before.2;
    assert!(
        break_built_delta >= 1,
        "被改段（size 軸變）必須重斷、不得搬運舊斷行（實得 built={break_built_delta}）"
    );
}
