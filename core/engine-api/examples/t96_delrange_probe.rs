//! t_960ab0f8 探針：**自己重寫**（PM 覆核令：卡面所稱 `t5b_delrange_probe.rs`
//! 從未入任何 commit，`DIVERGED_PAGES = 11` 目前無可複現證據 ⇒ 本卡一律以本探針
//! 的實錄為準，不沿用卡面數字）。
//!
//! 病灶候選（PM 已於本地 main 逐行坐實為真）：`Mutation::DeleteRange` 臂
//! **同段局部刪除**的兩個分支 `structural` 硬寫 `false`——
//!   ① `if let Some(span) = replaced_span`（單一 `<w:t>` 內局部刪除命中）
//!   ② 同段 else（`split_paragraph_xml` 前後綴拼回整段重建）
//! 增量回填臂只串 `<w:t>`（`extract_para_text_from_xml`），`<w:tab/>`／`<w:br/>`／
//! run 邊界全不採集，並把整段文字塞進 `runs[0]`、其餘清空 ⇒ 編輯態融成一條 run、
//! 存檔重開態才由 `derive()` 逐 run 重投影 ⇒ 同一份文件兩個真相。
//!
//! 本探針做三件事（比照 `r1d_note_carry.rs` 燈 5b／`r1f_insert_break_structural.rs`
//! 同形口徑）：
//!   1. **分支歸屬實測**：用公開面 `mutation::{find_paragraph_span, analyze_paragraph}`
//!      對候選段逐 cp 掃描，找出「落在單一 `<w:t>` 內」⇒ 走 ① 與「跨 node 邊界」⇒
//!      走 ② 的編輯點。**不假設卡面編輯點落在哪條分支**，實測講。
//!   2. **同形紅綠**：編輯態引擎 A vs `A.save_docx()` 整包重開的引擎 C，逐頁顯示
//!      列表 byte 級比對 ＋ 頁數 ＋ save 收斂，回傳分歧頁清單。
//!   3. **派生觸發直測**：`relayout_calls()` 增量——排除「同形只是因為兩邊都沒跑」
//!      的恆真假綠（比照 r1f 燈 3／燈 4 口徑）。
//!
//! 跑法：
//!   cargo run --release -p quire-engine --example t96_delrange_probe
//! 回塞態（修復落地後的鑑別）：
//!   DELETE_RANGE_STRUCTURAL_BUGGY=1 cargo run --release -p quire-engine --example t96_delrange_probe

use quire_engine::mutation::{analyze_paragraph, find_paragraph_span};
use quire_engine::{DocPos, DocRange, Engine, Mutation, SubDocTarget};

const BUG65649: &[u8] = include_bytes!("../../../corpus/poi/test-data_document_bug65649.docx");
const PART: &str = "word/document.xml";

fn settle(engine: &mut Engine) {
    while !engine.is_settled() {
        engine.reflow_step_json();
    }
}

fn display_lists(engine: &mut Engine) -> Vec<String> {
    settle(engine);
    (0..engine.page_count())
        .map(|p| {
            engine
                .page_display_list_json(p)
                .unwrap_or_else(|| panic!("第 {p} 頁顯示列表缺失"))
        })
        .collect()
}

/// 候選段的分支歸屬資訊。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Branch {
    /// 落在單一 `<w:t>` 節點內 ⇒ `replace_span` 命中分支。
    ReplaceSpan,
    /// 跨 `<w:t>` 節點邊界 ⇒ else 整段重建分支。
    WholeParaRebuild,
}

/// 對段 `para` 的編輯區間 `[start_cp, end_cp)` 判定會命中 `DeleteRange` 同段臂的
/// 哪條分支——口徑逐字比照 `mutation.rs` 的迴圈：存在 node 使
/// `node.start_cp <= start_cp && end_cp <= node.end_cp` ⇒ 命中 `replace_span`。
fn classify_branch(xml: &[u8], para: usize, start_cp: usize, end_cp: usize) -> Option<Branch> {
    let (p_span, _) = find_paragraph_span(xml, para).ok()?;
    let analysis = analyze_paragraph(xml, p_span);
    if end_cp > analysis.total_cp || start_cp > end_cp {
        return None;
    }
    let hit = analysis
        .text_nodes
        .iter()
        .any(|n| n.start_cp <= start_cp && end_cp <= n.end_cp);
    Some(if hit {
        Branch::ReplaceSpan
    } else {
        Branch::WholeParaRebuild
    })
}

/// 找掛號段：**純結構指紋**定位（隱私鐵律：考卷與探針零內文，故不引用任何文件文字）。
/// 判準見 `para_is_marker`（逐值釘死 `total_cp=363`／`text_nodes=21`＋段內含 `<w:tab/>`）；
/// 呼叫端另有段序號釘死防漂移。
fn find_marker_para(engine: &Engine, xml: &[u8]) -> Option<usize> {
    (0..engine.paragraph_count().min(120)).find(|&p| para_is_marker(xml, p))
}

/// 掛號段的結構指紋判準（探針與考卷共用同一口徑）。
///
/// **逐值釘死**而非寬鬆下限：實測教訓——首版用 `total_cp >= 200 && text_nodes >= 15`
/// 的寬鬆條件，選到比第 42 段更早的另一條合格段，該段編輯點不再跨 `<w:t>` 邊界、
/// 且路徑不受本卡回塞鎖控制，燈 2／燈 3 立刻紅（段身分漂移＝量的不是同一件事）。
/// 故指紋必與探針實錄**逐值相等**。
fn para_is_marker(xml: &[u8], para: usize) -> bool {
    let Ok((p_span, _)) = find_paragraph_span(xml, para) else {
        return false;
    };
    let analysis = analyze_paragraph(xml, p_span);
    let slice = &xml[p_span.start..p_span.end];
    analysis.total_cp == 363 && analysis.text_nodes.len() == 21 && byte_count(slice, b"<w:tab") >= 1
}

/// 計算 `haystack` 內 `needle` 出現次數（純結構計數，不碰文字內容）。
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

/// 同形判定：回傳 `Some(分頁清單, 頁數A, 頁數C, save收斂)`。
fn isomorphism(
    para: usize,
    start_cp: usize,
    end_cp: usize,
) -> Option<(Vec<usize>, usize, usize, bool)> {
    let mut a = Engine::from_docx_bytes(BUG65649).expect("開檔 A 失敗");
    settle(&mut a);
    let outcome = a
        .apply_mutation(Mutation::DeleteRange {
            range: DocRange {
                target: SubDocTarget::Body,
                start: DocPos { para, cp: start_cp },
                end: DocPos { para, cp: end_cp },
            },
        })
        .unwrap_or_else(|e| panic!("DeleteRange para={para} cp={start_cp}..{end_cp} 失敗：{e}"));
    let _ = outcome;
    let saved = a.save_docx().expect("A 存檔失敗");
    let mut c = Engine::from_docx_bytes(&saved).expect("重開 C 失敗");

    let da = display_lists(&mut a);
    let dc = display_lists(&mut c);
    let mut diverged = Vec::new();
    for p in 0..da.len().min(dc.len()) {
        if da[p] != dc[p] {
            diverged.push(p);
        }
    }
    let saved_c = c.save_docx().expect("C 存檔失敗");
    Some((diverged, da.len(), dc.len(), saved == saved_c))
}

/// 一筆編輯點的完整實錄。
fn probe_edit(tag: &str, para: usize, start_cp: usize, end_cp: usize) {
    let xml = Engine::from_docx_bytes(BUG65649)
        .expect("開檔失敗")
        .part(PART)
        .expect("無 word/document.xml")
        .to_vec();
    let branch = classify_branch(&xml, para, start_cp, end_cp);

    // 派生觸發直測（與同形判定分開跑，免得 save/reopen 污染計數）。
    let mut e = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut e);
    Engine::reset_relayout_calls();
    e.apply_mutation(Mutation::DeleteRange {
        range: DocRange {
            target: SubDocTarget::Body,
            start: DocPos { para, cp: start_cp },
            end: DocPos { para, cp: end_cp },
        },
    })
    .unwrap_or_else(|err| panic!("DeleteRange 失敗：{err}"));
    settle(&mut e);
    let relayout = Engine::relayout_calls();

    let (diverged, pages_a, pages_c, save_converged) = probe_edit_inner(para, start_cp, end_cp);
    println!(
        "[{tag}] para={para} cp={start_cp}..{end_cp} branch={branch:?} \
         pages={pages_a} vs {pages_c} relayout={relayout} save_converged={save_converged} \
         DIVERGED_PAGES={}",
        diverged.len()
    );
    if !diverged.is_empty() {
        let head: Vec<usize> = diverged.iter().take(14).copied().collect();
        println!("    diverged_pages(head14)={head:?}");
    }
}

fn probe_edit_inner(
    para: usize,
    start_cp: usize,
    end_cp: usize,
) -> (Vec<usize>, usize, usize, bool) {
    isomorphism(para, start_cp, end_cp).expect("同形判定失敗")
}

fn main() {
    let base = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let mut a = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    settle(&mut a);
    println!(
        "baseline pages={} paragraphs={} (settled)",
        a.page_count(),
        base.paragraph_count()
    );

    let xml0 = a.part(PART).expect("無 document.xml").to_vec();
    let para = find_marker_para(&a, &xml0).expect("找不到掛號段（workload 變動？老實記帳）");
    // 釘死段序號（純度量，零內文）：指紋若漂到別段，探針立刻拆穿，而不是把
    // 「另一條也合格的段」的分歧頁數當成卡面口徑的觀察點。
    assert_eq!(para, 42, "掛號段指紋漂到第 {para} 段（應為第 42 段）");
    let xml = xml0;
    let (p_span, _) = find_paragraph_span(&xml, para).expect("段定位失敗");
    let analysis = analyze_paragraph(&xml, p_span);
    println!(
        "marker para={para} total_cp={} text_nodes={:?}",
        analysis.total_cp,
        analysis
            .text_nodes
            .iter()
            .map(|n| (n.start_cp, n.end_cp))
            .collect::<Vec<_>>()
    );

    // 卡面聲稱的編輯點（cp:40..41）：分支歸屬由classify_branch實測決定。
    probe_edit("card-claim", para, 40, 41);

    // 自動取樣：在該段內掃多個編輯點，各自記錄分支與分歧頁數——
    // ① 單一 <w:t> 內（replace_span 分支）
    // ② 跨 <w:t> 邊界（else 整段重建分支）
    let mut single = Vec::new();
    let mut cross = Vec::new();
    for start in (1..analysis.total_cp.saturating_sub(2)).step_by(37) {
        for width in [1usize, 3] {
            let end = (start + width).min(analysis.total_cp);
            if end <= start {
                continue;
            }
            match classify_branch(&xml, para, start, end) {
                Some(Branch::ReplaceSpan) => single.push((start, end)),
                Some(Branch::WholeParaRebuild) => cross.push((start, end)),
                None => {}
            }
        }
    }
    println!(
        "sample candidates: replace_span={} whole_para_rebuild={}",
        single.len(),
        cross.len()
    );
    for (s, e) in single.iter().take(3) {
        probe_edit("branch-1-replace-span", para, *s, *e);
    }
    for (s, e) in cross.iter().take(3) {
        probe_edit("branch-2-whole-rebuild", para, *s, *e);
    }

    // 對照組：零編輯的兩台全新引擎逐頁對照（證明上面的紅不是基線抖動）。
    let d1 = display_lists(&mut a);
    let mut b = Engine::from_docx_bytes(BUG65649).expect("開檔失敗");
    let d2 = display_lists(&mut b);
    let baseline_diverged = d1.iter().zip(d2.iter()).filter(|(x, y)| x != y).count();
    println!("control fresh-vs-fresh diverged pages={baseline_diverged}");

    println!(
        "DELETE_RANGE_STRUCTURAL_BUGGY present={}",
        std::env::var_os("DELETE_RANGE_STRUCTURAL_BUGGY").is_some()
    );
}
