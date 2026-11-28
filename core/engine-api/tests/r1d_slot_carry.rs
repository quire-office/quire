//! R1-d 刀 1 紅燈考卷：表格槽位增量（`table_map::build_slots` 未變表搬運）。
//!
//! 卡面（R1-d 刀 1）：「rebuild 時未變表格的 `TableSlot` 直接搬運，僅髒段相鄰
//! 表重建」。**搬運的正當性不是約定，是可證的純函數復用**：`layout_table` 是
//! `(input, avail_w, line_h, m, depth)` 的純函數，而 `TableLayout` 自 t_c2bbcb38
//! 起就把這五個輸入原樣存在自家 `src: Option<Box<TableSrc>>`（格內打字重播的
//! 資料來源）——本刀把「既有 `src` 與本次新建 `TableInput` 全軸相符」當成閘門，
//! 相符 ⇒ `layout_table` 必然產出逐位元組相同的幾何 ⇒ 直接搬運。任一軸對不上
//! （格內文字、框線查表、條件底紋、K17 撐列地板、可用寬、字級尺、巢狀深度）
//! ⇒ 保守全量重建。
//!
//! 燈序列（先紅後綠口徑，比照 `r1b_local_isomorph`）：
//! - 燈 1（**byte 級同形主鎖**，K29 口徑）：bug65649（190 頁／21 表）上兩個編輯
//!   點——① **遠離表格**的段（增量態應搬運全部槽）② **表格格內**段（增量態必須
//!   重建該表）——各自的編輯態引擎 A 與「A.save_docx() 再 `from_docx_bytes`
//!   整包重開」的引擎 C 逐頁顯示列表 JSON byte-identical＋頁數相同＋存檔位元組
//!   byte-identical。兩點合起來閘門的兩個方向：該搬的搬對了（①）、該重建的重
//!   建了（②）。**修前兩側同路徑＝基準鎖（平凡綠）**；搬運刀落地後本盞才是真
//!   鑑別——任何錯搬（髒表沿用舊槽）都讓表格頁立刻爆紅。
//! - 燈 2（**搬運路徑必達鎖**，先紅主鎖）：編輯一個遠離表格的段之後，探針增量
//!   `reused ≥ 1`（至少一張未觸及的表走了搬運）。**修前必紅**：搬運臂不存在
//!   ⇒ 增量恆 0（實錄見 docs/r1b-perf-baseline.md R1-d 章）。這盞鎖的是「考卷
//!   測的就是這條路徑」，沒有它燈 1 綠可能只是因為快取根本沒被走到（恆真假綠）。
//!
//! 鑑別回塞（完成閘門 3）：`R1D_SLOT_CARRY_BUGGY=1`（由
//! `scripts/r1d_carry_buggy_replay.sh` 外部執行，本檔內**不設 env**，比照
//! `R1B_NOTE_SEED_BUGGY`／`K7B_HDR_PUSH_BUGGY` 紀律）把閘門刷成「恆等全量重建」
//! ⇒ 燈 2 必紅（增量回 0），燈 1 兩態都綠（正確性鎖與速度鎖正交）。
//!
//! 無損零回退（本卡最高優先）由 K29 系列 `byte_identical`／roundtrip corpus
//! 守門；本檔只鎖「重建路徑的派生同形與槽位搬運」。

use quire_engine::{
    DocPos, DocRange, Engine, Mutation, ParaPropsPatch, RunDirectPatch, SubDocTarget,
};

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

/// 遠離全部表格槽區間的段（增量態應走「全部槽搬運」）。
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

/// 某張表的**格內**段（增量態必須重建該表）。回傳 (表序, 段索引)。
fn para_inside_table(engine: &Engine) -> (usize, usize) {
    let spans = table_summaries(engine);
    for (i, t) in spans.iter().enumerate() {
        let inner = t.para_start..t.para_end;
        if inner.len() >= 2 {
            // 取格區間中段（避開邊界段可能屬表外的解析歧義）。
            return (i, inner.start + inner.len() / 2);
        }
    }
    panic!("workload 內無 ≥2 段的表格，格內編輯路徑無法驗證");
}

fn structural_style_edit(engine: &mut Engine, para: usize) {
    engine
        .apply_mutation(Mutation::SetParagraphStyle {
            target: SubDocTarget::Body,
            para_range: para..=para,
            patch: ParaPropsPatch {
                alignment: Some(String::from("center")),
                ..Default::default()
            },
        })
        .unwrap_or_else(|e| panic!("SetParagraphStyle（段 {para}）失敗：{e}"));
}

fn run_font_edit(engine: &mut Engine, para: usize) {
    engine
        .apply_mutation(Mutation::FormatTextRange {
            range: DocRange {
                target: SubDocTarget::Body,
                start: DocPos { para, cp: 0 },
                end: DocPos { para, cp: 1 },
            },
            patch: RunDirectPatch {
                italic: Some(true),
                ..Default::default()
            },
        })
        .unwrap_or_else(|e| panic!("FormatTextRange（段 {para}）失敗：{e}"));
}

/// **byte 級同形主鎖**的執行體：跑兩個結構編輯（一次跨段格式＋一次 run 級
/// 字級／斜體），再與「存檔整包重開」的獨立引擎逐頁對照。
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

/// 燈 1a：遠離表格的結構編輯 ⇒ 增量態應搬運全部未變槽，仍與整包重開逐頁同形。
#[test]
fn lamp1a_isomorphism_on_far_from_table_edit() {
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = para_far_from_tables(&probe);
    assert!(
        table_summaries(&probe).len() >= 10,
        "workload 表格數異常（本刀需要多表檔）"
    );
    assert_isomorphic_to_full_reopen("遠離表格編輯", |e| {
        structural_style_edit(e, para);
        run_font_edit(e, para);
    });
}

/// 燈 1b：表格**格內**結構編輯 ⇒ 該表必須重建（錯搬會讓該頁表格幾何留在舊態）。
#[test]
fn lamp1b_isomorphism_on_in_cell_edit() {
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let (slot, para) = para_inside_table(&probe);
    assert_isomorphic_to_full_reopen(&format!("格內編輯（表 {slot}／段 {para}）"), |e| {
        structural_style_edit(e, para);
        run_font_edit(e, para);
    });
}

/// 燈 2（**先紅主鎖**）：遠離表格的編輯之後，槽位搬運探針增量必 ≥1。
///
/// 修前必紅：搬運臂不存在 ⇒ `reused` 增量恆 0。修後：21 表裡未觸及者全部計入
/// ⇒ ≥1 穩過（探針是全域 AtomicU64，同程平行測試只會**增加**兩側計數，故只斷
/// 「正向增量」不斷「精確值／上界」——零假紅零假綠）。
#[test]
fn lamp2_untouched_tables_take_the_carry_path() {
    let mut engine = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = para_far_from_tables(&engine);
    Engine::reset_derive_probe();
    let before = Engine::derive_probe_snapshot();
    structural_style_edit(&mut engine, para);
    let after = Engine::derive_probe_snapshot();
    let slot_built_delta = after.0 - before.0;
    let slot_reused_delta = after.1 - before.1;
    assert!(
        slot_reused_delta >= 1,
        "遠離表格的結構編輯之後，表格槽位搬運增量必 ≥1（實得 reused={slot_reused_delta} built={slot_built_delta}）——\
         搬運臂未被走到＝本刀未落地或閘門過嚴（燈 1 的綠將只是恆真）"
    );
}
