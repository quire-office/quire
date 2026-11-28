//! 臨時：註腳派生輸入的量級與雜湊 throughput 實測（R1-d 刀 3 勘測，不進交付）。
use quire_engine::Engine;

fn hash_bytes(b: &[u8]) -> u64 {
    // FNV-1a 64（勘測用；實裝改用 std 內建 Hasher）
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &c in b {
        h ^= c as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn main() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../corpus/poi/test-data_document_bug65649.docx"
    );
    let bytes = std::fs::read(path).expect("read");
    let engine = Engine::from_docx_bytes(&bytes).expect("engine");
    let mut tot = 0usize;
    for n in engine.part_names() {
        let Some(b) = engine.part(&n) else { continue };
        tot += b.len();
        if matches!(
            n.as_str(),
            "word/document.xml"
                | "word/footnotes.xml"
                | "word/endnotes.xml"
                | "word/settings.xml"
                | "word/styles.xml"
        ) {
            let t = std::time::Instant::now();
            let h = hash_bytes(b);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            println!(
                "{n:<24} {:>9.1} KiB  fnv {ms:7.2} ms  {h:016x}",
                b.len() as f64 / 1024.0
            );
        }
    }
    println!("parts 明文總量: {:.1} MiB", tot as f64 / 1048576.0);
    println!(
        "段落={} 頁={}",
        engine.paragraph_count(),
        engine.page_count()
    );
}
