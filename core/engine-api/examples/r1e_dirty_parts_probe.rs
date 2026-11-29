//! 臨時：R1-e「髒 part 集合」探針（本卡用，不進交付）。
//!
//! 卡面第一塊（`project_parts` 增量投影）的正當性前提是「parts 明文未髒者複用上輪
//! 投影產物；髒 part 才重投影」。本探針不猜：對 bench 各項分別跑一次真實編輯，
//! 編輯前後逐 part 明文 byte 級比對，打出「真正被改寫的 part 名」。
//!
//! 判讀對象＝那句前提在結構編輯路徑上是否還有命中集合：結構編輯若恆重寫
//! `word/document.xml`，而 project_parts 的實測成本 100% 長在 document.xml 上
//! （parse_document_xml 67ms＋read_body_tables 59ms／theme＋notes 0.2ms），
//! 則「未髒者複用」在結構編輯路徑上是空集合，該塊無刀可投。
use quire_engine::{
    BreakKind, DocPos, DocRange, Engine, Mutation, ParaPropsPatch, RunDirectPatch, SubDocTarget,
};

const BUG65649: &[u8] = include_bytes!("../../../corpus/poi/test-data_document_bug65649.docx");

fn full(engine: &Engine) -> Vec<(String, Vec<u8>)> {
    engine
        .part_names()
        .into_iter()
        .map(|n| {
            (
                n.clone(),
                engine.part(&n).map(|b| b.to_vec()).unwrap_or_default(),
            )
        })
        .collect()
}

/// 逐 part byte 級比對，列出变化的 part 名（含新增／刪除）。
fn dirty_between(before: &[(String, Vec<u8>)], after: &[(String, Vec<u8>)]) -> Vec<String> {
    use std::collections::BTreeMap;
    let b: BTreeMap<&str, &Vec<u8>> = before.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let a: BTreeMap<&str, &Vec<u8>> = after.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let mut out = Vec::new();
    for (k, v) in &a {
        match b.get(k) {
            None => out.push(format!("{k}（新增）")),
            Some(p) if p != v => out.push((*k).to_string()),
            Some(_) => {}
        }
    }
    for k in b.keys() {
        if !a.contains_key(k) {
            out.push(format!("{k}（刪除）"));
        }
    }
    out.sort();
    out
}

fn report(label: &str, before: &[(String, Vec<u8>)], after: &[(String, Vec<u8>)]) {
    let d = dirty_between(before, after);
    println!("  {label:<24} 髒 part 數={:<3} [{}]", d.len(), d.join(", "));
}

fn fresh() -> Engine {
    Engine::from_docx_bytes(BUG65649).expect("開檔失敗")
}

/// 比照 bench 的 `pick_para`：取一個 >20 碼點的一般段（短段／格內段會踩
/// CodepointOutOfBounds，非本探針要測的路徑）。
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

fn main() {
    let base = fresh();
    let para = pick_para(&base, 0.5);
    let n_parts = base.part_names().len();
    let pages = base.page_count();
    drop(base);
    println!("workload：bug65649／{pages} 頁／{n_parts} parts／para={para}");
    let open = full(&fresh());

    let mut e = fresh();
    let b = full(&e);
    e.apply_mutation(Mutation::SetParagraphStyle {
        target: SubDocTarget::Body,
        para_range: para..=para,
        patch: ParaPropsPatch {
            alignment: Some("center".to_string()),
            ..Default::default()
        },
    })
    .expect("(a)");
    report("(a) SetParagraphStyle", &b, &full(&e));

    let mut e = fresh();
    let b = full(&e);
    e.apply_mutation(Mutation::InsertText {
        target: SubDocTarget::Body,
        pos: DocPos { para, cp: 3 },
        text: "Z".to_string(),
        style_override: None,
    })
    .expect("(c)");
    report("(c) InsertText", &b, &full(&e));

    let mut e = fresh();
    let b = full(&e);
    e.apply_mutation(Mutation::FormatTextRange {
        range: DocRange {
            target: SubDocTarget::Body,
            start: DocPos { para, cp: 0 },
            end: DocPos { para, cp: 5 },
        },
        patch: RunDirectPatch {
            italic: Some(true),
            ..Default::default()
        },
    })
    .expect("(d)");
    report("(d) FormatTextRange", &b, &full(&e));

    let mut e = fresh();
    let b = full(&e);
    e.apply_mutation(Mutation::InsertBreak {
        target: SubDocTarget::Body,
        pos: DocPos { para, cp: 5 },
        kind: BreakKind::Page,
    })
    .expect("(f)");
    report("(f) InsertBreak(Page)", &b, &full(&e));

    let mut e = fresh();
    let b = full(&e);
    e.apply_mutation(Mutation::DeleteRange {
        range: DocRange {
            target: SubDocTarget::Body,
            start: DocPos { para, cp: 5 },
            end: DocPos { para, cp: 6 },
        },
    })
    .expect("(g)");
    report("(g) DeleteRange(同段)", &b, &full(&e));

    // (b) undo：編輯後 undo，undo 的髒集合＝被改寫 part 的「二次重寫」
    let mut e = fresh();
    e.apply_mutation(Mutation::SetParagraphStyle {
        target: SubDocTarget::Body,
        para_range: para..=para,
        patch: ParaPropsPatch {
            alignment: Some("center".to_string()),
            ..Default::default()
        },
    })
    .expect("(b) 前置 (a)");
    let b = full(&e);
    e.undo().expect("(b) undo");
    report("(b) undo()", &b, &full(&e));
    // undo 淨空後是否回到開檔明文態（K29 保真鐵律的 parts 面）
    report("　（undo 淨空 vs 開檔）", &open, &full(&e));
}
