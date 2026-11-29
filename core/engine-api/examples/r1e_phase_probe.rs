//! 臨時：R1-e 三塊來源細相探針（本卡用，不進交付——比照 r1b_phase_probe.rs 紀律）。
//!
//! 目的：卡面的 post-刀2 地形圖只到「project_parts 197／baselines 54／cascade 84」這一層，
//! 且 `baselines` 標籤經實查錯置（該 mark 窗在重建態測的是 hf-layer＋charts，
//! `part_baselines` 克隆在 `prev=Some` 早已回空表）。本探針把 `project_parts` 拆到
//! 「哪一支解析器吃掉多少」，並把 derive 內各「全檔重掃 document.xml」的獨立掃描
//! 各自計時，作為投藥順序的依據。純讀取，零行為變動。
use std::time::Instant;

use quire_ooxml::{
    paragraph_numbering_from_parts, read_charts_from_parts, read_images_with_theme,
    read_sections_per_paragraph, Notes, StyleTable, ThemeColors, ThemeFonts, ZipBundle,
};

fn ms(t: &mut Instant, label: &str, note: &str) -> f64 {
    let v = t.elapsed().as_secs_f64() * 1000.0;
    println!("{label:<34} {:8.1} ms   {note}", v);
    *t = Instant::now();
    v
}

fn main() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../corpus/poi/test-data_document_bug65649.docx"
    );
    let bytes = std::fs::read(path).expect("read");
    let mut t = Instant::now();
    let bundle = ZipBundle::open(&bytes).expect("open");
    ms(&mut t, "zip open", "");
    let parts = bundle.decode_parts().expect("decode");
    ms(&mut t, "decode_parts", "");

    // ---- project_parts 內部（口徑＝core/ooxml/src/lib.rs::project_parts 逐行）----
    let theme = ThemeColors::from_parts(&parts);
    ms(&mut t, "  ThemeColors::from_parts", "theme1.xml clrScheme");
    let theme_fonts = ThemeFonts::from_parts(&parts);
    ms(&mut t, "  ThemeFonts::from_parts", "theme1.xml fontScheme");
    let notes = Notes::from_parts(&parts);
    ms(
        &mut t,
        "  Notes::from_parts",
        "settings＋footnotes＋endnotes（內部再取一次 theme）",
    );

    // ---- derive() 內另外幾支「全檔掃 document.xml」的獨立掃描 ----
    let xml = parts.get("word/document.xml").expect("document.xml");
    println!(
        "  document.xml 明文 = {:.1} MiB",
        xml.len() as f64 / 1048576.0
    );
    let styles_xml = parts.get("word/styles.xml").map(|s| s.as_slice());
    let _st = StyleTable::parse_with_fonts(styles_xml.unwrap_or(&[]), &theme, Some(&theme_fonts));
    ms(&mut t, "  StyleTable::parse", "styles.xml 全量解析");
    let imgs = read_images_with_theme(xml, &theme);
    ms(
        &mut t,
        "  read_images_with_theme",
        "document.xml 全掃（圖片/文字框投影）",
    );
    let n_paras = {
        // 段落數＝project_parts 的 parse_document_xml 產物；此處用 sections 下標上界近似，
        // 真正段數由 engine 開檔回報（見下）。
        0usize
    };
    let _secs = read_sections_per_paragraph(xml, n_paras);
    ms(
        &mut t,
        "  read_sections_per_paragraph",
        "document.xml 全掃（sectPr→段對應）",
    );
    let refs = paragraph_numbering_from_parts(&parts);
    ms(
        &mut t,
        "  paragraph_numbering_from_parts",
        "document.xml 全掃（numPr 引用）",
    );
    let _charts = read_charts_from_parts(&parts, &theme);
    ms(
        &mut t,
        "  read_charts_from_parts",
        "chart mounts＋chart parts",
    );
    println!(
        "  （numPr 引用數={}／圖片={}／notes 頁數線索：foot={} end={})",
        refs.len(),
        imgs.len(),
        notes.footnotes.len(),
        notes.endnotes.len()
    );

    // ---- project_parts 總價（含私有 parse_document_xml＋read_body_tables）----
    let proj = quire_ooxml::project_parts(&parts).expect("project_parts");
    let total_pp = ms(
        &mut t,
        "project_parts 合計",
        "＝上面各项＋parse_document_xml＋read_body_tables（私有，差值即二者）",
    );
    println!(
        "  段數={} 表數={}（parse_document_xml＋read_body_tables 之和我只能用差值估計：{:.1} 減已知項）",
        proj.paragraphs.len(),
        proj.tables.len(),
        total_pp
    );

    // ---- 整包對照 ----
    let _doc = quire_ooxml::parse(&bytes).expect("parse");
    ms(
        &mut t,
        "quire_ooxml::parse 全量",
        "zip＋decode＋project_parts",
    );
    let engine = quire_engine::Engine::from_docx_bytes(&bytes).expect("engine");
    ms(&mut t, "Engine::from_docx_bytes", "開檔全程");
    println!(
        "paragraphs={} pages={}",
        engine.paragraph_count(),
        engine.page_count()
    );
}
