//! U5m（第二意見審查 HIGH-2）：`caret_at` 的欄位歸屬必須**逐行**依「該行自身所屬
//! section」判定，不得用全頁單一 `target_col` 濾掉整頁的行。
//!
//! 缺陷（外部補丁 Batch-2 帶入，agy/neon 第二意見坐實）：Batch-2 為 `caret_at`
//! 補的多欄欄位過濾寫成「取本頁**第一條** `col > 0` 的行的欄幾何」算出一個**頁級**
//! `target_col`，再拿它濾全頁每一行（三個命中臂共用）。同頁混排
//! 「單欄 section（`col == 0`，文字橫跨全版心）」與「`continuous` 多欄 section」時：
//!   · 點擊單欄段落的**右半側**（`rel_x >= col_x[1]`）⇒ 頁級 `target_col = Some(1)`
//!     ⇒ 所有單欄行被整批 `continue` 跳過 ⇒ 該行文字被判給**下方多欄段**（實測
//!     180 個取樣點 168 個錯段），或直接回 `None`（點擊死區）。
//!   · 同時破壞 `caret_at(caret_rect(pos)) == pos` 正逆互逆契約（u4f 燈 3(b)／
//!     u4i 燈 3(b)／t4aa 燈 3 同一把尺的契約面）。
//!   · 同頁兩個不同欄數的 `continuous` section 亦全部誤套首節欄寬。
//!
//! 修法（本檔鎖死）：逐行取 `effective_section(params, sections, line.para_index)`
//! 的欄幾何——單欄節的行一律不濾（其盒面就是全版心寬），多欄節的行只認**自己所屬
//! section** 的欄起點（依 `section.id` 快取，同節共用一把尺）。退化等價：純單欄頁
//! 每行都不濾＝舊 `target_col == None`；純單一多欄節頁全頁同尺＝舊制。
//!
//! 盞別（本檔 4 盞；燈 1／燈 2 修前必紅，燈 3／燈 4 鎖「修復不得過度」）：
//! - 燈 1（單欄右半側歸屬鎖）：混排頁單欄段各行 x∈[310, 530]（版心 468pt 的右半側）
//!   逐點反查，命中段必須＝該行自身段落。修前鏡像（`U5M_MIXCOL_PAGEWIDE_BUGGY=1`）
//!   實測 180 點中 168 點錯段 ⇒ 必紅。
//! - 燈 2（正逆互逆鎖）：單欄段落全部碼點的 `caret_rect` 落點反查必須還原同段
//!   （容差 ±1 碼點，比照 u4f 口徑）；修前鏡像必紅。
//! - 燈 3（純單欄零擾動鎖）：全單欄文件的 `pages()` 在鎖開關兩態必須**逐欄全等**，
//!   且 caret 反查零死區（防把過濾邏輯改壞成「一律不濾」之外的東西）。
//! - 燈 4（`U4M_LINEBOX_BUGGY` 臂邊界鎖）：混排頁在回塞態下全頁逐點掃不得 panic
//!   （該臂舊寫法直接 `p.lines[i]` 索引，未以 `min(line_bands.len(), lines.len())`
//!   為界；本燈鎖的是「邊界紀律修好且回塞態仍可跑」）。
//!
//! 繁中註解，禁簡體禁 emoji，署名 ADT109119。

use quire_layout::{
    CaretPos, LayoutEngine, LayoutParams, SectionCols, SectionGeometry, SectionSpec,
};

/// env 翻動 serialize 鎖（比照 `r1_redo_multistep.rs` 的 `R1_ENV` 口徑）：回塞態
/// 測試 set/remove 全程持鎖，正常態測試同鎖，平行執行緒零污染。
static U5M_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn env_guard() -> std::sync::MutexGuard<'static, ()> {
    U5M_ENV.lock().unwrap_or_else(|e| e.into_inner())
}

const PAGE_W: f32 = 612.0;
const PAGE_H: f32 = 792.0;
const MARGIN: f32 = 72.0;
const FS: f32 = 12.0;
const LS: f32 = 1.4;

fn geo(cols: u32, space_pt: f32, continuous: bool) -> SectionGeometry {
    SectionGeometry {
        page_w_pt: PAGE_W,
        page_h_pt: PAGE_H,
        margin_top_pt: MARGIN,
        margin_bottom_pt: MARGIN,
        margin_left_pt: MARGIN,
        margin_right_pt: MARGIN,
        landscape: false,
        continuous,
        cols: SectionCols {
            num: cols,
            space_pt,
            col_w_pt: [None; 4],
            col_space_pt: [None; 4],
        },
    }
}

fn params() -> LayoutParams {
    LayoutParams {
        page_w_pt: PAGE_W,
        page_h_pt: PAGE_H,
        margins_pt: [MARGIN; 4],
        font_size_pt: FS,
        line_spacing: LS,
        ..LayoutParams::default()
    }
}

/// 混排頁：前 2 段屬**單欄**節（id 0，`continuous`），其後 60 段屬**兩欄**節
/// （id 1，`continuous`）。兩節同頁續排 ⇒ 同一頁同時存在 `col == 0`（單欄全寬行）
/// 與 `col == 1`（第二欄行）——頁級 `target_col` 判制的致命形態。
fn mixed_engine() -> LayoutEngine {
    let mut texts: Vec<String> = vec![
        "第一段單欄橫跨全版心的長文字用來驗證右半側點擊不該變死區所以必須長到超過版心一半寬度才行嗯嗯".to_string(),
        "第二段單欄的第二行也是橫跨全版心同樣要長到右半側才有辦法驗證死區這件事嗯嗯嗯嗯嗯嗯嗯嗯嗯嗯嗯".to_string(),
    ];
    texts.extend((0..60).map(|i| format!("兩欄段{i} 內容")));
    let n = texts.len();
    let mut sections: Vec<SectionSpec> = Vec::with_capacity(n);
    sections.push(SectionSpec {
        id: 0,
        geo: geo(1, 36.0, true),
    });
    sections.push(SectionSpec {
        id: 0,
        geo: geo(1, 36.0, true),
    });
    sections.extend((2..n).map(|_| SectionSpec {
        id: 1,
        geo: geo(2, 36.0, true),
    }));
    LayoutEngine::with_sections(&texts, params(), sections)
}

/// 頁級 target_col 修前鏡像回塞鎖（源碼 `caret_at` 讀同名 env）。
fn set_pagewide_buggy(on: bool) {
    if on {
        std::env::set_var("U5M_MIXCOL_PAGEWIDE_BUGGY", "1");
    } else {
        std::env::remove_var("U5M_MIXCOL_PAGEWIDE_BUGGY");
    }
}

/// 本頁單欄段（前 2 段）行的 y（pt）：`margin_top ＋ line_bands × line_h`。
fn line_y(pg: &quire_layout::Page, li: usize) -> f32 {
    pg.margin_top_pt + pg.line_bands[li] as f32 * FS * LS
}

/// 掃「單欄段各行右半側」：x∈[310, 530] 步 5pt（版心 468pt，第一欄右緣約 306pt
/// ⇒ 這批點位全在單欄段独有的全寬區域，多欄段的第一欄根本到不了 310 以右）。
/// 回 (總點數, 錯段點數, 死區點數)。
fn sweep_single_col_right_half() -> (usize, usize, usize) {
    let eng = mixed_engine();
    let pg = eng.pages().first().expect("混排頁必存在");
    // 前置自證：本頁必須真的混排（既有 col==0 又有 col>0），否則本燈沒有鑑別力。
    assert!(
        pg.lines.iter().any(|l| l.col == 0) && pg.lines.iter().any(|l| l.col > 0),
        "混排 fixture 失效：本頁未同時出現單欄行與多欄行"
    );
    let single_rows: Vec<usize> = pg
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.para_index < 2)
        .map(|(i, _)| i)
        .collect();
    assert!(
        !single_rows.is_empty(),
        "fixture 失效：本頁找不到單欄段（para<2）的行"
    );
    let mut total = 0usize;
    let mut wrong = 0usize;
    let mut dead = 0usize;
    for &li in &single_rows {
        let want = pg.lines[li].para_index;
        let y = line_y(pg, li) + 2.0;
        for xi in 0..45 {
            let x = 310.0 + (xi as f32) * 5.0;
            total += 1;
            match eng.caret_at(pg.index, x, y) {
                None => dead += 1,
                Some(c) if c.para != want => wrong += 1,
                Some(_) => {}
            }
        }
    }
    (total, wrong, dead)
}

// ────────── 燈 1：混排頁單欄段右半側點擊必須歸本段（修前鏡像必紅） ──────────

#[test]
fn u5m_lamp1_page_wide_section_right_half_hits_own_paragraph() {
    let _g = env_guard();
    set_pagewide_buggy(false);
    let (total, wrong, dead) = sweep_single_col_right_half();
    assert!(total > 100, "取樣點不足，本燈無鑑別力：total={total}");
    assert_eq!(
        (wrong, dead),
        (0, 0),
        "混排頁單欄段右半側 {total} 個點擊點不得有錯段／死區（錯段={wrong} 死區={dead}）"
    );

    // 鑑別力證據：修前鏡像必須紅（實測 180 點 168 錯段）。
    set_pagewide_buggy(true);
    let (t2, wrong2, dead2) = sweep_single_col_right_half();
    set_pagewide_buggy(false);
    assert_eq!(t2, total, "取樣集必須與正常態一致");
    assert!(
        wrong2 + dead2 > 0,
        "回塞鎖失效：修前鏡像態也全綠 ⇒ 本燈未真正咬住頁級 target_col 缺陷"
    );
}

// ────────── 燈 2：正逆互逆（caret_rect → caret_at）於單欄段（修前鏡像必紅） ──────────

#[test]
fn u5m_lamp2_forward_inverse_round_trip_on_page_wide_paragraph() {
    let _g = env_guard();
    for buggy in [false, true] {
        set_pagewide_buggy(buggy);
        let eng = mixed_engine();
        let mut bad = 0usize;
        let mut probed = 0usize;
        // 只掃單欄節的兩段（燈 1 已鎖多欄腿；多欄腿由 u4f／u4m／l1_columns 既有卷鎖）。
        for para in 0..2usize {
            let tlen = match eng.paragraph_text(para) {
                Some(t) => t.chars().count(),
                None => continue,
            };
            for cp in 0..=tlen {
                let Some(r) = eng.caret_rect(CaretPos { para, cp }) else {
                    continue;
                };
                probed += 1;
                match eng.caret_at(r.page, r.x_pt, r.y_pt + 2.0) {
                    Some(b) if b.para == para && b.cp.abs_diff(cp) <= 1 => {}
                    Some(_) | None => bad += 1,
                }
            }
        }
        set_pagewide_buggy(false);
        assert!(probed > 50, "取樣不足，本燈無鑑別力：probed={probed}");
        if buggy {
            assert!(
                bad > 0,
                "回塞鎖失效：修前鏡像態正逆互逆仍全綠 ⇒ 本燈未咬住缺陷"
            );
        } else {
            assert_eq!(
                bad, 0,
                "單欄段 {probed} 個碼點的 caret_rect 落點反查必須全部還原本段（{bad} 個破口）"
            );
        }
    }
}

// ────────── 燈 3：純單欄文件零擾動（防修復過度） ──────────

#[test]
fn u5m_lamp3_pure_single_column_pages_bitwise_identical_across_lock() {
    let _g = env_guard();
    let texts: Vec<String> = (0..30)
        .map(|i| format!("第 {i} 段：{}", "內文測試字串".repeat(12)))
        .collect();
    let sections: Vec<SectionSpec> = (0..texts.len())
        .map(|_| SectionSpec {
            id: 0,
            geo: geo(1, 36.0, false),
        })
        .collect();

    set_pagewide_buggy(false);
    let fixed = LayoutEngine::with_sections(&texts, params(), sections.clone());
    let pages_fixed = fixed.pages().to_vec();
    let mut dead_fixed = 0usize;
    for pg in fixed.pages() {
        for li in 0..pg.lines.len() {
            let y = line_y(pg, li) + 2.0;
            for xi in 0..20 {
                let x = pg.margin_left_pt + 10.0 + (xi as f32) * 20.0;
                if eng_none(&fixed, pg.index, x, y) {
                    dead_fixed += 1;
                }
            }
        }
    }
    set_pagewide_buggy(true);
    let buggy = LayoutEngine::with_sections(&texts, params(), sections);
    set_pagewide_buggy(false);

    assert_eq!(
        pages_fixed,
        buggy.pages().to_vec(),
        "純單欄文件的分頁輸出必須與回塞鎖狀態無關（逐欄全等）"
    );
    assert_eq!(
        dead_fixed, 0,
        "純單欄文件的行框逐點反查不得有死區（實得 {dead_fixed}）"
    );
}

// ────────── 燈 5：短文雙欄檔（尚未溢出到第二欄）右半側不得變死區 ──────────

/// 「修復不得過度」的反向邊界鎖（比照 `r1_redo_multistep.rs` 燈 2 定位）。
///
/// 雙欄檔但文字尚未溢出到第二欄時，本頁**全部**行都是 `col == 0`：修前頁級制在
/// 此態算出 `target_col == None`＝不做欄過濾。若逐行判欄實作無條件過濾，會把
/// 「點擊首欄行右半側的空白處」判成 `None`（用戶視角：雙欄檔右半邊點了沒反應）——
/// 這是我方修法自己引入的死區風險，故單獨立燈（修前/修後皆綠，鎖的是邊界）。
#[test]
fn u5m_lamp5_short_two_column_page_keeps_right_half_hit_surface() {
    let _g = env_guard();
    set_pagewide_buggy(false);
    // 三段短文（每段 1 行、全落第一欄）⇒ 本頁 col>0 行數＝0。
    let texts: Vec<String> = (0..3).map(|i| format!("短文{i}")).collect();
    let sections: Vec<SectionSpec> = (0..texts.len())
        .map(|_| SectionSpec {
            id: 0,
            geo: geo(2, 36.0, false),
        })
        .collect();
    let eng = LayoutEngine::with_sections(&texts, params(), sections);
    let pg = eng.pages().first().expect("頁必存在");
    assert!(
        pg.lines.iter().all(|l| l.col == 0),
        "fixture 前提失效：本頁必須全為 col==0（文字未溢出第二欄）"
    );
    let mut dead = 0usize;
    let mut probed = 0usize;
    for li in 0..pg.lines.len() {
        let y = line_y(pg, li) + 2.0;
        // 版心 468pt：掃到右半側深處（含行文字之外的空白處）。
        for xi in 0..30 {
            let x = pg.margin_left_pt + 6.0 + (xi as f32) * 15.0;
            probed += 1;
            if eng.caret_at(pg.index, x, y).is_none() {
                dead += 1;
            }
        }
    }
    assert!(probed > 50, "取樣不足，本燈無鑑別力：probed={probed}");
    assert_eq!(
        dead, 0,
        "短文雙欄頁首欄行右半側 {probed} 點不得出現死區（實得 {dead}）——\n        該態修前為 target_col=None 不濾欄，命中面只增不減"
    );
}

fn eng_none(eng: &LayoutEngine, page: usize, x: f32, y: f32) -> bool {
    eng.caret_at(page, x, y).is_none()
}

// ────────── 燈 4：`U4M_LINEBOX_BUGGY` 臂在混排頁邊界不得 panic ──────────

#[test]
fn u5m_lamp4_u4m_buggy_arm_survives_mixed_page_sweep() {
    let _g = env_guard();
    std::env::remove_var("U5M_MIXCOL_PAGEWIDE_BUGGY");
    std::env::set_var("U4M_LINEBOX_BUGGY", "1");
    let eng = mixed_engine();
    let mut hits = 0usize;
    for pg in eng.pages() {
        for li in 0..pg.lines.len() {
            let y = line_y(pg, li) + 2.0;
            for xi in 0..12 {
                let x = pg.margin_left_pt + 10.0 + (xi as f32) * 40.0;
                if eng.caret_at(pg.index, x, y).is_some() {
                    hits += 1;
                }
            }
        }
    }
    std::env::remove_var("U4M_LINEBOX_BUGGY");
    assert!(
        hits > 0,
        "回塞態掃描必須至少命中若干行（0 命中＝本燈未真正跑到該臂）"
    );
}
