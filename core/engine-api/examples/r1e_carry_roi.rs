//! 臨時：R1-e 搬運閘門「比對成本」探針（本卡用，不進交付）。
//!
//! 卡面口徑「指纹比對、任一軸變保守全重建」隐含一個必須先算的 ROI：
//! 若逐段 `PartialEq` 的成本與被跳過的級聯重算同量級，搬運閘門就是假刀
//! （R1-e 的 `baselines` 窗即是同型教訓：標籤寫著 54ms、實測 0.0ms）。
//! 本探針量三件事，決定 cascade 搬運刀要不要投：
//!   1. 全投影逐段 `PartialEq`（＝「整包未變」判定的成本）
//!   2. 逐段 `PartialEq` 並統計髒段（＝neighbourhood 口徑的判定成本）
//!   3. 單段 clone（＝搬運「輸出」而非重算的成本：搬運至少要付輸出價）
use std::time::Instant;

use quire_ooxml::ZipBundle;

fn main() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../corpus/poi/test-data_document_bug65649.docx"
    );
    let bytes = std::fs::read(path).expect("read");
    let bundle = ZipBundle::open(&bytes).expect("open");
    let parts = bundle.decode_parts().expect("decode");

    // 兩份獨立投影（同一明文，內容全等）——模擬「上輪投影 vs 本輪投影」
    let a = quire_ooxml::project_parts(&parts).expect("proj A");
    let b = quire_ooxml::project_parts(&parts).expect("proj B");
    println!(
        "段數={}／runs 總數={}",
        a.paragraphs.len(),
        a.paragraphs.iter().map(|p| p.runs.len()).sum::<usize>()
    );

    // ---- 1. 全投影逐段 PartialEq（全等 ⇒ 整包搬運可行）----
    let t = Instant::now();
    let same = a.paragraphs == b.paragraphs;
    println!(
        "1. 全投影逐段 PartialEq：{:8.2} ms（全等={}）",
        t.elapsed().as_secs_f64() * 1000.0,
        same
    );

    // ---- 2. 逐段比對＋髒段統計（模擬 B 有一段被改）----
    let mut c = b.paragraphs.clone();
    let dirty = c.len() / 2;
    c[dirty].runs[0].text.push('X');
    let t = Instant::now();
    let reps = 3usize;
    let mut hits = 0usize;
    for _ in 0..reps {
        hits = 0;
        for (i, (x, y)) in a.paragraphs.iter().zip(c.iter()).enumerate() {
            if x == y {
                hits += 1;
            } else {
                let _ = i;
            }
        }
    }
    println!(
        "2. 逐段 PartialEq（1 段髒）：{:8.2} ms／輪（乾淨段命中 {hits}）",
        t.elapsed().as_secs_f64() * 1000.0 / reps as f64
    );

    // ---- 3. 單段 clone＝搬運輸出的必付成本 ----
    let t = Instant::now();
    let reps = 5usize;
    let mut acc = 0usize;
    for _ in 0..reps {
        for p in &a.paragraphs {
            acc += std::hint::black_box(p.clone()).runs.len();
        }
    }
    println!(
        "3. 全檔逐段 clone（搬運輸出價）：{:8.2} ms／輪（落地 {} runs）",
        t.elapsed().as_secs_f64() * 1000.0 / reps as f64,
        acc / reps
    );

    // ---- 4. 對照：被跳過的級聯重算本體 ----
    let t = Instant::now();
    let _ = quire_ooxml::project_parts(&parts).expect("proj again");
    println!(
        "4. 對照 project_parts 全量重算：{:8.2} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );
}
