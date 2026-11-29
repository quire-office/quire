//! 臨時：R1-e「hf＋charts 窗」成本歸因探針（本卡用，不進交付）。
//!
//! `baselines` 窗在重建態實測 **0.0ms**（`part_baselines` 於 `prev=Some` 回空表），
//! 但該窗自 R1-b 起一直把 `build_hf_layer`＋`read_charts_from_parts` 計在內
//! （bug65649 重建態 ~40ms）。本探針把兩支各自拆開直測，並查「存在性守門」
//! 的**語意正當性**條件（比照 R1-d 刀 3 `sections_declare_note_pr` 口徑）：
//!
//! * 圖表側：`read_charts_from_parts` 在 `scan_chart_mounts` 回空時即回空表 ⇒
//!   若明文根本沒有 `c:chart` 字串，守門回空與現行輸出**逐位元組同值**。
//! * 頁首頁尾側：`build_hf_layer` 只在 `decls.is_empty()`（＝整份文件**無任何
//!   section**）才回 `Default`。有 section 但無 header/footer 宣告時，它仍要回
//!   `hf`（頁首/頁尾距、title_pg）＋`even_odd` ⇒「無 headerReference 就回
//!   Default」**不等值**，不可抄刀 3 的寫法。本探針把這點實查出來，避免投錯藥。
use quire_ooxml::{read_sections_header_footer, scan_chart_mounts};

const BUG65649: &[u8] = include_bytes!("../../../corpus/poi/test-data_document_bug65649.docx");

fn ms<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = std::time::Instant::now();
    let v = f();
    (v, t.elapsed().as_secs_f64() * 1000.0)
}

fn main() {
    let eng = quire_engine::Engine::from_docx_bytes(BUG65649).expect("開檔");
    let doc: Vec<u8> = eng
        .part("word/document.xml")
        .expect("document.xml")
        .to_vec();
    println!("word/document.xml＝{:.1} MiB", doc.len() as f64 / 1048576.0);

    // ---- 存在性字串（守門的正當性前提）----
    let hay = String::from_utf8_lossy(&doc);
    for needle in [
        "headerReference",
        "footerReference",
        "sectPr",
        "c:chart",
        "graphicData",
        "footnotePr",
    ] {
        let hit = ms(|| hay.find(needle).is_some());
        println!(
            "  明文含 {needle:<16}＝{:<6}（掃描 {:.2} ms）",
            hit.0, hit.1
        );
    }

    // ---- 兩支各自直測（各 3 次取最好）----
    for round in 0..3 {
        let (decls, t_hf) = ms(|| read_sections_header_footer(&doc));
        let (mounts, t_ch) = ms(|| scan_chart_mounts(&doc));
        println!(
            "  round{round}：read_sections_header_footer＝{:>6.1} ms（decls={}）｜scan_chart_mounts＝{:>6.1} ms（mounts={}）",
            t_hf,
            decls.len(),
            t_ch,
            mounts.len()
        );
    }
}
