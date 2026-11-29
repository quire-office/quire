//! R1-d 刀 3 紅燈考卷：註腳支路增量化（`build_note_entries` 整支搬運＋
//! `layout_entry` 尺跨輪搬運＋錨點定位索引）。
//!
//! 卡面（R1-d 刀 3）：「註腳 part 未髒跳過 `build_note_entries`（43ms）；
//! `note_pass` 單輪掃描面縮到錨點所在頁（3 輪收斂本身合理勿動）」。
//! 本刀的正當性比照刀 1／刀 2：**搬運不是約定，是可證的純函數復用**——
//! `build_note_entries` 與其下游 `layout_entry` 是（註腳源明文、級聯表、
//! 正文錨點投影、帶尺、可用寬）的純函數，輸入指紋全軸相符 ⇒ 輸出必然
//! 逐位元組相同 ⇒ 直接沿用；任一軸對不上（註腳本體文字、註腳樣式、
//! 編號設定、錨點位置、正文段落數、節編號設定、環境開關）⇒ 保守全量重建。
//!
//! 燈序列（先紅後綠口徑，比照 `r1d_slot_carry`／`r1d_break_carry`）：
//! - 燈 1（**byte 級同形主鎖**，K29 口徑）：bug65649（190 頁／6 則註腳全被
//!   引用）上兩個編輯點——① **不碰任何註腳錨點**的段（增量態應整支搬運註腳
//!   產物）② **註腳本體**打字（增量態必須重建）——各自的編輯態引擎 A 與
//!   「A.save_docx() 再 `from_docx_bytes` 整包重開」的引擎 C 逐頁顯示列表
//!   JSON byte-identical＋頁數相同＋存檔位元組 byte-identical。兩點合起來
//!   閘門的兩個方向：該搬的搬對了（①）、該重建的重建了（②）。**修前兩側
//!   同路徑＝基準鎖（平凡綠）**；搬運刀落地後本盞才是真鑑別——任何錯搬
//!   （註腳已改卻沿用舊尺／舊錨點）都讓註腳所在頁立刻爆紅。
//! - 燈 2（**搬運路徑必達鎖**，先紅主鎖）：編輯一個不碰註腳錨點的段之後，
//!   探針增量 `note_skipped ≥ 1`（註腳產物至少走了一次整支搬運）。**修前必紅**：
//!   搬運臂不存在 ⇒ 增量恆 0（實錄見 docs/r1b-perf-baseline.md R1-d 章）。
//!   這盞鎖的是「考卷測的就是這條路徑」，沒有它燈 1 綠可能只是因為快取根本
//!   沒被走到（恆真假綠）。
//! - 燈 3（**髒向必重建鎖**）：把某則註腳的本體文字改掉之後，探針增量
//!   `note_built ≥ 1` **且**該檔顯示列表必須真的出現新文字（與改前不同頁內容
//!   ＝證明燈 1 的綠不是「註腳永遠不變」造成的）。
//! - 燈 4（**非空預留表鎖**，R1-b 紀律）：bug65649 的 `footnote_reserves_pt`
//!   必含非零項——搬運臂只在非空表上才有鑑別力（全零表時搬運態與全量態
//!   同形，速度鎖量不到東西）。
//!
//! 鑑別回塞（完成閘門 3）：`R1D_NOTE_CARRY_BUGGY=1`（由
//! `scripts/r1d_note_carry_buggy_replay.sh` 外部執行，本檔內**不設 env**，比照
//! `R1D_SLOT_CARRY_BUGGY`／`R1B_NOTE_SEED_BUGGY` 紀律）把註腳搬運閘門刷成
//! 「恆等全量重建」⇒ 燈 2 必紅，燈 1／3／4 兩態都綠（正確性鎖與速度鎖正交）。
//!
//! 無損零回退（本卡最高優先）由 K29 系列 `byte_identical`／roundtrip corpus
//! 399/399 承擔，本卷只補「增量態 ≡ 全量態」的版面級同形。

use quire_engine::{DocPos, Engine, Mutation, SubDocTarget};

/// 探針 serialize 鎖（比照 `r1a_replay_k29_family.rs::R1F_ENV`／`r1_redo_multistep.rs`
/// 紀律）：燈 2／3／5a 皆走 `reset_derive_probe()` → 編輯 → `derive_probe_snapshot()`
/// 的**差值**口徑，而探針是全程序共享的 `AtomicU64`。平行執行緒下若別盞的 reset
/// 落進本盞測量窗，`after - before` 會 u64 下溢直接 panic（run 5 實錄：燈 5a 單跑
/// 綠、整卷平行跑紅＝同因）。正向斷言（≥1）擋得住「別人多加」，擋不住「別人歸零」，
/// 故三者全程持鎖互斥。
static R1D_NOTE_PROBE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn probe_guard() -> std::sync::MutexGuard<'static, ()> {
    // 中毒不致命：持鎖者 panic 不留髒狀態（探針計數不影響正確性斷言），還原守衛繼續。
    R1D_NOTE_PROBE.lock().unwrap_or_else(|e| e.into_inner())
}

const BUG65649: &[u8] = include_bytes!("../../../corpus/poi/test-data_document_bug65649.docx");

/// 顯示列表逐頁 dump（同形比對＋非空預留斷言用）。
fn display_lists(engine: &Engine) -> Vec<String> {
    (0..engine.page_count())
        .map(|p| {
            engine
                .page_display_list_json(p)
                .unwrap_or_else(|| panic!("第 {p} 頁顯示列表缺失"))
        })
        .collect()
}

/// 找一個**不碰任何註腳錨點**的正文段（其 `cp:0` 打字不會推動任何錨點）。
fn para_far_from_note_anchors(engine: &Engine) -> usize {
    let anchors: Vec<usize> = engine.debug_note_anchor_paras().into_iter().collect();
    for para in (anchors.len() + 50)..engine.paragraph_count() {
        if anchors.iter().any(|a| a.abs_diff(para) <= 1) {
            continue;
        }
        let len = engine.debug_para_char_len(para);
        if len >= 80 {
            return para;
        }
    }
    panic!("找不到遠離註腳錨點的長段（本刀需要多段檔）");
}

/// 編輯態 vs「存檔整包重開」的逐頁 byte 級同形（K29 口徑）。
fn assert_isomorphic_to_full_reopen(label: &str, edit: impl Fn(&mut Engine)) {
    let mut a = Engine::from_docx_bytes(BUG65649).expect("開檔失敗（A）");
    edit(&mut a);
    let saved = a.save_docx().expect("A 存檔失敗");
    let c = Engine::from_docx_bytes(&saved).expect("存檔件重開失敗（C）");
    assert_eq!(
        a.page_count(),
        c.page_count(),
        "{label}：編輯態與存檔重開態頁數分歧（{} vs {}）",
        a.page_count(),
        c.page_count()
    );
    assert!(
        a.page_count() >= 150,
        "{label}：workload 頁數異常：{}",
        a.page_count()
    );
    let da = display_lists(&a);
    let dc = display_lists(&c);
    for p in 0..da.len() {
        assert_eq!(
            da[p], dc[p],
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

/// 在註腳本體打字（`SubDocTarget::Footnote`）——註腳源變了，搬運閘門必擋。
fn edit_note_body(engine: &mut Engine, note_id: i32) {
    engine
        .apply_mutation(Mutation::InsertText {
            target: SubDocTarget::Footnote { note_id },
            pos: DocPos { para: 0, cp: 0 },
            text: "改".to_string(),
            style_override: None,
        })
        .unwrap_or_else(|e| panic!("註腳 {note_id} 本體打字失敗：{e}"));
}

/// 燈 1a：不碰錨點的置中變更 ⇒ 註腳產物應整支搬運，仍與整包重開逐頁同形。
#[test]
fn lamp1a_isomorphism_on_note_free_edit() {
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = para_far_from_note_anchors(&probe);
    assert!(
        probe.paragraph_count() > 10_000,
        "workload 段數異常（本刀需要多段檔）：{}",
        probe.paragraph_count()
    );
    assert_isomorphic_to_full_reopen("置中（註腳全搬態）", |e| {
        align_center(e, para);
    });
}

/// 燈 1b：註腳本體打字 ⇒ 該則必重建，仍與整包重開逐頁同形。
#[test]
fn lamp1b_isomorphism_on_note_body_edit() {
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let id = probe.debug_first_note_id().expect("bug65649 應有註腳本體") as i32;
    assert_isomorphic_to_full_reopen("註腳本體打字（註腳髒態）", move |e| {
        edit_note_body(e, id);
    });
}

/// 燈 2（**先紅主鎖**）：不碰錨點的編輯之後，註腳產物搬運探針增量必 ≥1。
///
/// 修前必紅：跨 derive 搬運臂不存在 ⇒ `build_note_entries` 每次全量重跑
/// （實錄 `build_note_entries 44-48ms`、跳過計數恆 0）。修後：未觸及註腳源
/// ⇒ 整支沿用 ⇒ `note_skipped` 增量 ≥1。探針是全域 AtomicU64，同程平行測試
/// 只會**增加**計數，故只斷「正向增量」不斷精確值。
#[test]
fn lamp2_untouched_notes_take_the_carry_path() {
    let _guard = probe_guard();
    let mut engine = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = para_far_from_note_anchors(&engine);
    Engine::reset_derive_probe();
    let before = Engine::derive_probe_snapshot();
    align_center(&mut engine, para);
    let after = Engine::derive_probe_snapshot();
    let note_built_delta = after.4 - before.4;
    let note_skipped_delta = after.5 - before.5;
    assert!(
        note_skipped_delta >= 1,
        "不碰註腳錨點的編輯之後，註腳產物搬運增量必 ≥1（實得 skipped={note_skipped_delta} built={note_built_delta}）——\
         搬運臂未被走到＝本刀未落地或指紋守門過嚴（燈 1 的綠將只是恆真）"
    );
}

/// 燈 3（**髒向必重建鎖**）：註腳本體改字 ⇒ 必實跑重建，且顯示列表真的變了。
///
/// 燈 2 擋「該搬的沒搬」，本盞擋反向：髒了卻沿用（⇒ 舊註腳尺／舊條目）。
/// 同時斷「改後的顯示列表與改前不同」——若註腳發射根本不進顯示列表，燈 1
/// 的同形鎖就量不到註腳，這裡先把它拆穿。
#[test]
fn lamp3_dirty_note_source_rebuilds_and_shows() {
    let _guard = probe_guard();
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let id = probe.debug_first_note_id().expect("bug65649 應有註腳本體") as i32;
    let before_lists = display_lists(&probe);

    let mut engine = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    Engine::reset_derive_probe();
    let before = Engine::derive_probe_snapshot();
    edit_note_body(&mut engine, id);
    let after = Engine::derive_probe_snapshot();
    let note_built_delta = after.4 - before.4;
    let note_skipped_delta = after.5 - before.5;
    assert!(
        note_built_delta >= 1,
        "註腳本體打字之後，註腳產物必實跑重建（實得 built={note_built_delta} skipped={note_skipped_delta}）——\
         髒態仍沿用舊產物＝錯搬（編輯態顯示的是改前註腳）"
    );
    let after_lists = display_lists(&engine);
    assert_eq!(
        before_lists.len(),
        after_lists.len(),
        "註腳改字前後頁數不應跳變"
    );
    assert!(
        before_lists != after_lists,
        "註腳本體改字後顯示列表一個字都沒變＝註腳發射不在顯示列表內（燈 1 同形鎖對註腳無鑑別力，老實回報）"
    );
}

/// 燈 4（**非空預留表鎖**，R1-b 紀律）：workload 的預留表非全零。
#[test]
fn lamp4_workload_reserve_table_is_non_trivial() {
    let engine = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let reserves = engine.footnote_reserves_pt().to_vec();
    assert!(
        reserves.iter().any(|r| *r > 0.0),
        "bug65649 的逐頁註腳預留表全零＝本 workload 沒有註腳預留，搬運鎖量不到東西（應改檔或加檔）"
    );
    // 錨點數與註腳本體數都要有，否則燈 2 的「搬運」可能是搬空表。
    let anchors = engine.debug_note_anchor_paras().len();
    assert!(
        anchors >= 3,
        "bug65649 註腳錨點數 {anchors} 太少（本刀需要多錨點檔才有意義）"
    );
}

/// 燈 5a（**錨點軸髒向鎖**，run 5 加）：在**掛著註腳錨點**的段內 cp:0 打字 ⇒
/// 該錨點的 `cp_before` 平移 ⇒ 搬運指紋的錨點軸必變 ⇒ 必實跑重建。
///
/// 為什麼要單獨一盞：燈 3 打的是「註腳本體」（`doc.notes` 那一軸），本盞打的是
/// **正文側**的錨點位置軸——刀 3 指紋的錨點清單＋記號樣式兩軸正是為它而生。
/// 若指紋漏了錨點軸，編輯態會沿用「錨點還在原位」的舊記號座標 ⇒ 本盞抓得到。
#[test]
fn lamp5a_anchor_shift_rebuilds() {
    let _guard = probe_guard();
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let anchors = probe.debug_note_anchor_paras();
    assert!(
        anchors.len() >= 3,
        "本盞需要多錨點 workload（實得 {}）",
        anchors.len()
    );
    // 取一個「前面還有字可塞」的錨點段（cp:0 打字才會把錨點往後推）。
    let para = *anchors
        .iter()
        .find(|&&p| probe.debug_para_char_len(p) >= 8)
        .expect("找不到可供 cp:0 插入的錨點段");

    let mut engine = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    Engine::reset_derive_probe();
    let before = Engine::derive_probe_snapshot();
    engine
        .apply_mutation(Mutation::InsertText {
            target: SubDocTarget::Body,
            pos: DocPos { para, cp: 0 },
            text: "推".to_string(),
            style_override: None,
        })
        .unwrap_or_else(|e| panic!("錨點段 {para} cp:0 打字失敗：{e}"));
    let after = Engine::derive_probe_snapshot();
    let note_built_delta = after.4 - before.4;
    let note_skipped_delta = after.5 - before.5;
    assert!(
        note_built_delta >= 1,
        "錨點被推後之後，註腳產物必實跑重建（實得 built={note_built_delta} skipped={note_skipped_delta}）——\
         指紋未涵蓋錨點位置軸＝錯搬（編輯態顯示的是錨點還在原位的舊記號）"
    );
}

/// 燈 5b（**欠債燈**，`#[ignore]`）：燈 5a 同一編輯點的 byte 級同形斷言。
///
/// **本盞不是本刀病灶——run 5 實證為先於刀 3 存在的缺陷，故依庫內欠債燈紀律
/// 掛 `#[ignore]` 老實記帳，不自行投藥**（比照 `r1d_break_carry` 燈 4 先例：
/// 該欠債燈後來由 t_8f027c1b 修復並解 ignore）。
///
/// 實錄（run 5）：編輯態與存檔重開態在第 1 頁分歧——掛號段（`3.1.` 開頭）在
/// 編輯態被**融成一整條 run**（`"推3.1.Цена Контракта…"`，x=85.05），重開態則
/// 正確分成 marker `"推3.1."`（x=85.05）＋正文（x=141.35，懸掛縮排）。
/// 即「編號 marker 投影與懸掛縮排 x」在**增量打字臂**上丟失。
///
/// 定性的兩條鐵證（與刀 3 無關）：
/// 1. `R1D_NOTE_CARRY_BUGGY=1`（三處速度機構全滅：搬運閘門＋段落行索引＋尺
///    memo）⇒ 本盞**同紅**、紅點逐字相同 ⇒ 刀 3 的任何一條臂都不在因果路徑上。
/// 2. 本分支 diff（`46e8d0c..HEAD`）對增量打字臂的關鍵字 `replace_paragraph_text`
///    ／`compute_markers` **零命中**（實測 `git diff | grep -c` ＝ 0）。
///    ⇒ 病灶在 `apply_mutation` 非結構臂的「文字回填＋編號 marker 重投影」面
///    （`mutation.rs` 屬本卡禁區，未動一字）。已開單交 PM 路由，修復後解 ignore。
#[test]
#[ignore = "欠債燈：InsertText 增量臂丟失編號 marker 投影＋懸掛縮排 x（先於刀 3 存在，非本刀病灶；見文件注）"]
fn lamp5b_anchor_shift_isomorphism_debt() {
    let probe = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let para = *probe
        .debug_note_anchor_paras()
        .iter()
        .find(|&&p| probe.debug_para_char_len(p) >= 8)
        .expect("找不到可供 cp:0 插入的錨點段");
    assert_isomorphic_to_full_reopen(
        "錨點段 cp:0 打字（編號 marker 增量臂欠債）",
        move |e| {
            e.apply_mutation(Mutation::InsertText {
                target: SubDocTarget::Body,
                pos: DocPos { para, cp: 0 },
                text: "推".to_string(),
                style_override: None,
            })
            .unwrap_or_else(|err| panic!("錨點段 {para} cp:0 打字失敗：{err}"));
        },
    );
}
