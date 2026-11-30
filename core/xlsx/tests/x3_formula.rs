//! X3 公式引擎與工作表網格資訊整合測試（含 80 檔 corpus-xlsx 零崩潰與快取核對閘門）。

use quire_xlsx::{
    parse_formula, read_sheet_cells, EvalValue, FormulaError, FormulaType, WorkbookEvaluator,
    XlsxBundle,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("corpus-xlsx")
}

fn collect_xlsx(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for sub in ["lo", "poi"] {
        let p = dir.join(sub);
        if let Ok(rd) = std::fs::read_dir(p) {
            for ent in rd.flatten() {
                let path = ent.path();
                if matches!(
                    path.extension().and_then(|e| e.to_str()),
                    Some("xlsx") | Some("xlsm")
                ) {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out
}

#[test]
fn sheet_grid_metadata_cols_merge_cells_and_row_height() {
    let xml = br#"<worksheet>
      <cols>
        <col min="1" max="2" width="15.5" customWidth="1"/>
        <col min="3" max="3" width="8.0" hidden="1"/>
      </cols>
      <sheetData>
        <row r="1" ht="24.5">
          <c r="A1" t="inlineStr"><is><t>Header</t></is></c>
        </row>
        <row r="2" ht="18" hidden="1">
          <c r="A2"><v>42</v></c>
        </row>
      </sheetData>
      <mergeCells count="1">
        <mergeCell ref="A1:C1"/>
      </mergeCells>
    </worksheet>"#;
    let sc = read_sheet_cells(xml, None);
    assert_eq!(sc.cols.len(), 2);
    assert_eq!(sc.cols[0].min, 1);
    assert_eq!(sc.cols[0].max, 2);
    assert_eq!(sc.cols[0].width, Some(15.5));
    assert!(sc.cols[0].custom_width);
    assert!(!sc.cols[0].hidden);
    assert!(sc.cols[1].hidden);

    assert_eq!(sc.rows.len(), 2);
    assert_eq!(sc.rows[0].height, Some(24.5));
    assert!(!sc.rows[0].hidden);
    assert_eq!(sc.rows[1].height, Some(18.0));
    assert!(sc.rows[1].hidden);

    assert_eq!(sc.merge_cells.len(), 1);
    assert_eq!(sc.merge_cells[0].reference, "A1:C1");
    assert_eq!(
        (
            sc.merge_cells[0].min_row,
            sc.merge_cells[0].min_col,
            sc.merge_cells[0].max_row,
            sc.merge_cells[0].max_col
        ),
        (1, 1, 1, 3)
    );
}

#[test]
fn shared_formula_preserves_absolute_locks_and_string_literals() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><v>100</v></c>
        <c r="B1"><v>0.1</v></c>
      </row>
      <row r="2">
        <c r="A2"><v>200</v></c>
        <c r="C2"><f t="shared" ref="C2:C3" si="0">IF(A2&gt;0, A2*$B$1, "A2")</f></c>
      </row>
      <row r="3">
        <c r="A3"><v>350</v></c>
        <c r="C3"><f t="shared" si="0"/></c>
      </row>
    </sheetData></worksheet>"#;
    let sc = read_sheet_cells(xml, None);
    let c3 = sc.rows[2]
        .cells
        .iter()
        .find(|c| c.reference.as_deref() == Some("C3"))
        .unwrap();
    let f = c3.formula.as_ref().unwrap();
    assert_eq!(f.formula_type, FormulaType::Shared);
    assert_eq!(f.text.as_deref(), Some(r#"IF(A3>0, A3*$B$1, "A2")"#));

    let mut sheets = BTreeMap::new();
    sheets.insert("Sheet1".to_string(), sc);
    let mut ev = WorkbookEvaluator::from_sheets(sheets, false);
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "C2"),
        EvalValue::Number(20.0)
    );
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "C3"),
        EvalValue::Number(35.0)
    );
}

#[test]
fn cross_sheet_and_quoted_sheet_references_evaluate_correctly() {
    let data_xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><v>10</v></c><c r="B1"><v>20</v></c></row>
      <row r="2"><c r="A2"><v>30</v></c><c r="B2"><v>40</v></c></row>
    </sheetData></worksheet>"#;
    let summary_xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>SUM('Sales Data'!A1:B2)</f></c>
        <c r="A2"><f>'Sales Data'!B2 * 2</f></c>
      </row>
    </sheetData></worksheet>"#;
    let mut sheets = BTreeMap::new();
    sheets.insert("Sales Data".to_string(), read_sheet_cells(data_xml, None));
    sheets.insert("Summary".to_string(), read_sheet_cells(summary_xml, None));

    let mut ev = WorkbookEvaluator::from_sheets(sheets, false);
    assert_eq!(
        ev.evaluate_cell_ref("Summary", "A1"),
        EvalValue::Number(100.0)
    );
    assert_eq!(
        ev.evaluate_cell_ref("Summary", "A2"),
        EvalValue::Number(80.0)
    );
}

#[test]
fn date_functions_respect_1900_and_1904_systems() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>DATE(2024, 3, 15)</f></c>
        <c r="B1"><f>YEAR(A1)</f></c>
        <c r="C1"><f>MONTH(A1)</f></c>
        <c r="D1"><f>DAY(A1)</f></c>
      </row>
    </sheetData></worksheet>"#;

    // 真斷言（修復報告 F-1 假綠）：直接鎖 `DATE(2024,3,15)` 在兩套日期系統的
    // 實際序號——1900 系統（含 Lotus 閏日）＝ 45366.0，1904 系統＝ 43904.0。
    // 只測 YEAR/MONTH/DAY 往返會在「兩邊都忽略 date1904」時照樣全綠。
    for (date1904, expect_serial) in [(false, 45366.0), (true, 43904.0)] {
        let mut sheets = BTreeMap::new();
        sheets.insert("Sheet1".to_string(), read_sheet_cells(xml, None));
        let mut ev = WorkbookEvaluator::from_sheets(sheets, date1904);
        assert_eq!(
            ev.evaluate_cell_ref("Sheet1", "A1"),
            EvalValue::Number(expect_serial),
            "DATE(2024,3,15) 序號在 date1904={date1904} 系統錯誤"
        );
        assert_eq!(
            ev.evaluate_cell_ref("Sheet1", "B1"),
            EvalValue::Number(2024.0)
        );
        assert_eq!(ev.evaluate_cell_ref("Sheet1", "C1"), EvalValue::Number(3.0));
        assert_eq!(
            ev.evaluate_cell_ref("Sheet1", "D1"),
            EvalValue::Number(15.0)
        );
    }
}

#[test]
fn xlfn_prefix_and_conditional_multi_criteria_functions() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1" t="inlineStr"><is><t>East</t></is></c>
        <c r="B1"><v>100</v></c>
      </row>
      <row r="2">
        <c r="A2" t="inlineStr"><is><t>West</t></is></c>
        <c r="B2"><v>250</v></c>
      </row>
      <row r="3">
        <c r="A3" t="inlineStr"><is><t>East</t></is></c>
        <c r="B3"><v>300</v></c>
      </row>
    </sheetData></worksheet>"#;
    let mut sheets = BTreeMap::new();
    sheets.insert("Sheet1".to_string(), read_sheet_cells(xml, None));
    let mut ev = WorkbookEvaluator::from_sheets(sheets, false);
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", r#"=_xlfn.MAXIFS(B1:B3, A1:A3, "East")"#),
        EvalValue::Number(300.0)
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", r#"=_xlfn.MINIFS(B1:B3, A1:A3, "East")"#),
        EvalValue::Number(100.0)
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", r#"=SUMIFS(B1:B3, A1:A3, "East", B1:B3, ">150")"#),
        EvalValue::Number(300.0)
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", r#"=COUNTIFS(A1:A3, "East", B1:B3, ">=100")"#),
        EvalValue::Number(2.0)
    );
}

#[test]
fn parser_rejects_deep_nesting_and_malformed_formulas_without_panic() {
    let deep = format!("{}{}", "(".repeat(200), ")".repeat(200));
    assert!(matches!(
        parse_formula(&deep),
        Err(FormulaError::ParseError(_))
    ));
    assert!(matches!(
        parse_formula("\"unterminated"),
        Err(FormulaError::ParseError(_))
    ));
}

// ============================================================
// X3 第二意見審查 P0/P1 必紅探針（先紅後綠；鐵律 5／6 鑑別燈）
// 對齊審查報告 P0-1／P0-2／P1-3／P1-4／P1-5／P1-6／P1-7／P1-8／P1-11／P1-13。
// ============================================================

fn one_sheet_eval(xml: &[u8], date1904: bool) -> WorkbookEvaluator {
    let mut sheets = BTreeMap::new();
    sheets.insert("Sheet1".to_string(), read_sheet_cells(xml, None));
    WorkbookEvaluator::from_sheets(sheets, date1904)
}

/// 判斷求值結果是否為「引擎診斷錯誤」（Unsupported／ParseError／Circular）。
fn is_engine_diagnostic(v: &EvalValue) -> bool {
    matches!(
        v,
        EvalValue::Error(
            FormulaError::Unsupported(_)
                | FormulaError::ParseError(_)
                | FormulaError::Circular
                | FormulaError::DepthLimit
                | FormulaError::ExpansionLimit
        )
    )
}

/// P0-1：畸形 `r="A4294967295"` 把 max_row 撐到 u32::MAX 時，越界範圍引用
/// 一律不得 panic／abort。判定標準：越出 Excel 網格邊界（列 1..=1048576、
/// 欄 1..=16384）的引用在 Excel 無法表示，選 `#REF!` 作為誠實答案——
/// Excel 對位移出界的引用正是顯示 #REF!（不是靜默算 0、也不是 #NUM!）。
#[test]
fn out_of_grid_cell_refs_never_panic_and_report_ref_error() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>SUM(A0:A4294967295)</f></c>
        <c r="A2"><f>ROWS(A0:A4294967295)</f></c>
        <c r="A3"><f>VLOOKUP(1,A0:A4294967295,1,FALSE)</f></c>
        <c r="A4294967295"/>
      </row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    for cell in ["A1", "A2", "A3"] {
        let v = ev.evaluate_cell_ref("Sheet1", cell);
        assert_eq!(
            v,
            EvalValue::Error(FormulaError::Ref),
            "{cell} 越界引用必須誠實回 #REF!（不得 panic、不得靜默 0）"
        );
    }
}

/// P0-1 配套：畸形 `r` 座標（row 0／row > 1048576／col > 16384）在
/// `read_sheet_cells` 投影層即拒收（座標＝None），工作表外框不得被撐大。
#[test]
fn malformed_cell_refs_outside_excel_grid_get_no_coordinates() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A0"><v>1</v></c>
        <c r="A4294967295"><v>2</v></c>
        <c r="A1048577"><v>3</v></c>
        <c r="XFE1"><v>4</v></c>
      </row>
    </sheetData></worksheet>"#;
    let sc = read_sheet_cells(xml, None);
    for row in &sc.rows {
        for c in &row.cells {
            assert_eq!(
                (c.row, c.col),
                (None, None),
                "越界 ref {} 不得獲得座標",
                c.reference.as_deref().unwrap_or("?")
            );
        }
    }
    // 合法邊界 XFD1048576 仍必須被接受（夾緊不得誤殺合法網格角落）。
    let ok = read_sheet_cells(
        br#"<worksheet><sheetData><row r="1048576"><c r="XFD1048576"><v>1</v></c></row></sheetData></worksheet>"#,
        None,
    );
    assert_eq!(
        ok.scanned.map(|e| (e.max_row, e.max_col)),
        Some((1_048_576, 16_384))
    );
}

/// 第二輪必修 7：欄字母溢位 u32 時必須整組座標不猜（與越界一致回
/// `(None, None)`），不得留下 `(row, None)` 的半套座標。
#[test]
fn overflowing_column_letters_do_not_leave_partial_coordinates() {
    let xml = br#"<worksheet><sheetData>
      <row r="1"><c r="AAAAAAAAAAAAAAA1"><v>1</v></c></row>
    </sheetData></worksheet>"#;
    let sc = read_sheet_cells(xml, None);
    let cell = &sc.rows[0].cells[0];
    assert_eq!(
        (cell.row, cell.col),
        (None, None),
        "欄字母溢位必須整組座標不猜，不得回 (Some(row), None)"
    );
}

/// P0-2：5 萬項線性運算鏈與 `1%%%...` 深巢後綴都不得爆棧（含遞迴 Drop），
/// 必須在 token／節點總量上限處誠實回 ParseError。
#[test]
fn huge_linear_chains_and_deep_postfix_rejected_without_stack_overflow() {
    let long = format!("=1{}1", "+1".repeat(50_000));
    let deep = format!("=1{}", "%".repeat(50_000));
    for src in [long, deep] {
        let r = parse_formula(&src);
        assert!(
            matches!(r, Err(FormulaError::ParseError(_))),
            "超限公式必須誠實 ParseError，實得 {r:?}"
        );
    }
    // 求值入口同路徑（走 evaluate_formula_str 也不得崩）。
    let mut ev = one_sheet_eval(b"<worksheet><sheetData/></worksheet>", false);
    let v = ev.evaluate_formula_str("Sheet1", &format!("=1{}", "+1".repeat(50_000)));
    assert!(matches!(v, EvalValue::Error(FormulaError::ParseError(_))));
}

/// 鐵律 5：定義名稱不得被誤判成超大欄號儲存格而靜默回 0。
/// `RATE1`／`TOTAL1`（欄號 > 16384）必須落到 `Expr::Name` →
/// `Unsupported("name:...")`；sheet-scoped 定義名稱回 Unsupported 而非 #REF!。
#[test]
fn defined_names_beyond_grid_become_honest_unsupported_not_zero() {
    let xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><f>RATE1 * 100</f></c></row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    let v = ev.evaluate_cell_ref("Sheet1", "A1");
    assert!(
        matches!(&v, EvalValue::Error(FormulaError::Unsupported(s)) if s.starts_with("name:RATE1")),
        "RATE1 必須 Unsupported(name:...)，實得 {v:?}"
    );
    let mut ev2 = one_sheet_eval(b"<worksheet><sheetData/></worksheet>", false);
    let v = ev2.evaluate_formula_str("Sheet1", "=TOTAL1 + 1");
    assert!(
        matches!(&v, EvalValue::Error(FormulaError::Unsupported(s)) if s.starts_with("name:TOTAL1")),
        "TOTAL1 必須 Unsupported(name:...)，實得 {v:?}"
    );
    let v = ev2.evaluate_formula_str("Sheet1", "=Sheet1!TaxRate");
    assert!(
        matches!(&v, EvalValue::Error(FormulaError::Unsupported(s)) if s.starts_with("name:")),
        "sheet-scoped 定義名稱必須 Unsupported 而非 #REF!，實得 {v:?}"
    );
}

/// 鐵律 5（P1-4 錯誤分層）：引擎診斷錯誤（Unsupported／ParseError／Circular）
/// 必須穿透 IFERROR／ISERROR／ISERR，不得被偽造成 0／TRUE；Excel 執行期
/// 錯誤（#N/A、#DIV/0! 等）仍照常被抓取。
#[test]
fn engine_diagnostic_errors_pierce_iferror_and_iserror() {
    let mut ev = one_sheet_eval(b"<worksheet><sheetData/></worksheet>", false);
    assert!(
        is_engine_diagnostic(&ev.evaluate_formula_str("Sheet1", "=IFERROR(UNKNOWN_FN(1), 0)")),
        "IFERROR 不得吞掉 Unsupported"
    );
    assert!(
        is_engine_diagnostic(&ev.evaluate_formula_str("Sheet1", "=ISERROR(UNKNOWN_FN(1))")),
        "ISERROR 不得把 Unsupported 偽造成 TRUE"
    );
    assert!(
        is_engine_diagnostic(&ev.evaluate_formula_str("Sheet1", "=ISERR(UNKNOWN_FN(1))")),
        "ISERR 不得把 Unsupported 偽造成 TRUE"
    );
    assert!(
        is_engine_diagnostic(
            &ev.evaluate_formula_str("Sheet1", "=IFERROR(UNKNOWN_FN(1) + 1/0, 0)")
        ),
        "巢狀表達式內的 Unsupported（先求值的一端）必須穿透"
    );
    // Excel 執行期錯誤仍必須正常被抓取（不得連真錯誤也穿透）。
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=IFERROR(1/0, 7)"),
        EvalValue::Number(7.0)
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=ISERROR(1/0)"),
        EvalValue::Bool(true)
    );
}

/// P1-5 夾緊：夾緊只准作用在整欄／整列（None 端點）；顯式 `Some(end)` 必須
/// 保留原值——單格工作表下 ROWS(A1:A10)＝10、COLUMNS(A1:Z1)＝26、
/// COUNTBLANK(A1:A10)＝9，跨表 SUMIFS 不因兩表 max_row 不同誤回 #VALUE!。
#[test]
fn explicit_range_bounds_are_not_clamped_to_sheet_extent() {
    let xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><v>10</v></c></row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=ROWS(A1:A10)"),
        EvalValue::Number(10.0),
        "ROWS 不得被工作表實際高度夾小"
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=COLUMNS(A1:Z1)"),
        EvalValue::Number(26.0),
        "COLUMNS 不得被工作表實際寬度夾小"
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=COUNTBLANK(A1:A10)"),
        EvalValue::Number(9.0),
        "COUNTBLANK 必須按宣告範圍計數"
    );
    // 同一根因的查表面：顯式範圍不得被工作表外框夾小，否則 INDEX/VLOOKUP
    // 會誤判「索引超出範圍」回 #REF!。
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=INDEX(A1:C10, 5, 2)"),
        EvalValue::Empty,
        "INDEX 不得因工作表只有一格而誤回 #REF!"
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", r#"=VLOOKUP("x", A1:C10, 3, FALSE)"#),
        EvalValue::Error(FormulaError::Na),
        "VLOOKUP 查無應回 #N/A，不得被夾成 #REF!"
    );

    // 跨表 SUMIFS：兩張工作表的 max_row 不同（Sheet1=5、Sheet2=1），舊實作把
    // 兩個顯式 `B1:B10`／`A1:A10` 各自夾到所屬工作表外框 → 長度 5 vs 1 →
    // 誤回 #VALUE!。正確行為是兩條顯式範圍都保持 10 列。
    let crit_xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><v>x</v></c></row>
      <row r="5"><c r="A5"><v>filler</v></c></row>
    </sheetData></worksheet>"#;
    let val_xml = br#"<worksheet><sheetData>
      <row r="1"><c r="B1"><v>7</v></c></row>
    </sheetData></worksheet>"#;
    let sum_xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><f>SUMIFS(Sheet2!B1:B10, Sheet1!A1:A10, "x")</f></c></row>
    </sheetData></worksheet>"#;
    let mut sheets = BTreeMap::new();
    sheets.insert("Sheet1".to_string(), read_sheet_cells(crit_xml, None));
    sheets.insert("Sheet2".to_string(), read_sheet_cells(val_xml, None));
    sheets.insert("Summary".to_string(), read_sheet_cells(sum_xml, None));
    let mut ev = WorkbookEvaluator::from_sheets(sheets, false);
    assert_eq!(
        ev.evaluate_cell_ref("Summary", "A1"),
        EvalValue::Number(7.0),
        "跨表 SUMIFS 不得因兩表 max_row 不同被夾成不同長度而誤回 #VALUE!"
    );
}

/// P1-6 快取與深度：600 格相依鏈（> 總幀預算 512）由頂端求值必須明文回
/// `DepthLimit`，且深度超限錯誤絕不得寫入任何祖先格快取——由下方反向求值
/// 後，全鏈必須能恢復出正確值。600 格鏈的實際耗幀遠超 512，必定先撞總幀
/// 閘門；60 格鏈則在預算內（第四輪修復 2 已把常數統一為 512）。
#[test]
fn deep_dependency_chain_does_not_pollute_ancestor_caches() {
    const N: u32 = 600;
    let mut rows = format!("<worksheet><sheetData><row r=\"{N}\"><c r=\"A{N}\"><v>1</v></c></row>");
    for r in (1..N).rev() {
        rows.push_str(&format!(
            "<row r=\"{r}\"><c r=\"A{r}\"><f>A{}+1</f></c></row>",
            r + 1
        ));
    }
    rows.push_str("</sheetData></worksheet>");
    let mut ev = one_sheet_eval(rows.as_bytes(), false);
    let top = ev.evaluate_cell_ref("Sheet1", "A1");
    assert_eq!(
        top,
        EvalValue::Error(FormulaError::DepthLimit),
        "600 格鏈首次由頂端求值必須明文回 DepthLimit，實得 {top:?}"
    );
    // 由最深格反向求值：若任何祖先被深度超限錯誤汙染，這裡會永遠拿回錯值。
    for r in (2..=N).rev() {
        let v = ev.evaluate_cell_ref("Sheet1", &format!("A{r}"));
        assert_eq!(
            v,
            EvalValue::Number((N + 1 - r) as f64),
            "A{r} 反向求值失敗——祖先快取被深度超限錯誤汙染"
        );
    }
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "A1"),
        EvalValue::Number(N as f64),
        "反向算完後頂端必須恢復正確值（快取零汙染）"
    );
    // 60 格鏈在容許深度內：由頂端直接求值就必須正確。
    let mut rows60 =
        String::from("<worksheet><sheetData><row r=\"60\"><c r=\"A60\"><v>1</v></c></row>");
    for r in (1..60).rev() {
        rows60.push_str(&format!(
            "<row r=\"{r}\"><c r=\"A{r}\"><f>A{}+1</f></c></row>",
            r + 1
        ));
    }
    rows60.push_str("</sheetData></worksheet>");
    let mut ev60 = one_sheet_eval(rows60.as_bytes(), false);
    assert_eq!(
        ev60.evaluate_cell_ref("Sheet1", "A1"),
        EvalValue::Number(60.0),
        "60 格相依鏈由頂端求值必須直接正確"
    );
}

/// P1-4 環偵測穩定性：`A1=IFERROR(B1,99)`、`B1=A1+1` 無論先算哪格，
/// 兩格結果都必須一致且為 Circular（不得隨求值順序漂移）。
#[test]
fn circular_result_is_order_independent_through_iferror() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>IFERROR(B1, 99)</f></c>
        <c r="B1"><f>A1+1</f></c>
      </row>
    </sheetData></worksheet>"#;
    // 先算 A1
    let mut ev = one_sheet_eval(xml, false);
    let a_first = (
        ev.evaluate_cell_ref("Sheet1", "A1"),
        ev.evaluate_cell_ref("Sheet1", "B1"),
    );
    // 先算 B1
    let mut ev2 = one_sheet_eval(xml, false);
    let b_first = (
        ev2.evaluate_cell_ref("Sheet1", "B1"),
        ev2.evaluate_cell_ref("Sheet1", "A1"),
    );
    assert_eq!(a_first.0, EvalValue::Error(FormulaError::Circular));
    assert_eq!(a_first, b_first, "環結果隨求值順序漂移");
}

/// P1-8 陣列公式誠實性：`t="array"` 與無快取的 `t="dataTable"` 必須回
/// Unsupported，不得靜默只算左上格。
#[test]
fn array_and_data_table_formulas_report_unsupported_not_top_left() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><v>1</v></c><c r="B1"><v>10</v></c>
        <c r="C1"><f t="array" ref="C1">SUM(A1:A3*B1:B3)</f></c>
      </row>
      <row r="2"><c r="A2"><v>2</v></c><c r="B2"><v>20</v></c></row>
      <row r="3">
        <c r="A3"><v>3</v></c><c r="B3"><v>30</v></c>
        <c r="C3"><f t="dataTable"/></c>
      </row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    let c1 = ev.evaluate_cell_ref("Sheet1", "C1");
    assert!(
        matches!(&c1, EvalValue::Error(FormulaError::Unsupported(s)) if s.contains("array")),
        "CSE 陣列公式必須誠實 Unsupported，實得 {c1:?}"
    );
    let c3 = ev.evaluate_cell_ref("Sheet1", "C3");
    assert!(
        matches!(&c3, EvalValue::Error(FormulaError::Unsupported(s)) if s.contains("dataTable")),
        "無快取 dataTable 必須誠實 Unsupported，實得 {c3:?}"
    );
}

/// P1-8 純量語境的範圍隱式交集：`=A1:A3+1` 在第 2 列必須取 A2（依 origin），
/// 不得硬取左上格 A1。
#[test]
fn scalar_context_range_uses_origin_implicit_intersection() {
    let xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><v>100</v></c><c r="B1"><f>A1:A3 + 1</f></c></row>
      <row r="2"><c r="A2"><v>200</v></c><c r="B2"><f>A1:A3 + 1</f></c></row>
      <row r="3"><c r="A3"><v>300</v></c></row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "B1"),
        EvalValue::Number(101.0)
    );
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "B2"),
        EvalValue::Number(201.0),
        "第 2 列的隱式交集必須取 A2 而非左上格 A1"
    );
}

/// P1-11 INDIRECT：第二參數必須真求值（錯誤不得吞）、`a1=false`（R1C1）
/// 一律 Unsupported。
#[test]
fn indirect_evaluates_a1_flag_and_rejects_r1c1() {
    let xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><v>7</v></c><c r="C1"><v>9</v></c></row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=INDIRECT(\"A1\")"),
        EvalValue::Number(7.0)
    );
    let v = ev.evaluate_formula_str("Sheet1", "=INDIRECT(\"C1\", FALSE)");
    assert!(
        matches!(&v, EvalValue::Error(FormulaError::Unsupported(s)) if s.contains("R1C1")),
        "R1C1 模式必須 Unsupported，實得 {v:?}"
    );
    let v = ev.evaluate_formula_str("Sheet1", "=INDIRECT(\"A1\", 1/0)");
    assert_eq!(
        v,
        EvalValue::Error(FormulaError::Div0),
        "第二參數的執行期錯誤不得被吞掉，實得 {v:?}"
    );
}

/// P1-13 投影型別：`t="d"` 日期序列格必須解析成日期序號（1900 系統
/// 2024-03-15＝45366），不得降成 Text 讓 ISTEXT 誤判 TRUE；空 `<v/>` 的
/// 數值格必須是 Empty，不得變成 Text("")。
#[test]
fn date_serial_and_empty_v_project_with_correct_types() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1" t="d"><v>2024-03-15</v></c>
        <c r="B1"><f>ISTEXT(A1)</f></c>
        <c r="C1"><f>YEAR(A1)</f></c>
        <c r="D1"><v/></c>
        <c r="E1"><f>COUNTA(D1:D2)</f></c>
        <c r="F1"><f>ISTEXT(D1)</f></c>
      </row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "A1"),
        EvalValue::Number(45366.0),
        "t=\"d\" 必須解析為 1900 系統序號 45366"
    );
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "B1"),
        EvalValue::Bool(false),
        "日期格 ISTEXT 不得為 TRUE"
    );
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "C1"),
        EvalValue::Number(2024.0)
    );
    assert_eq!(ev.evaluate_cell_ref("Sheet1", "E1"), EvalValue::Number(0.0));
    assert_eq!(ev.evaluate_cell_ref("Sheet1", "F1"), EvalValue::Bool(false));

    // 1904 系統下同一 ISO 字串必須是 43904。
    let mut ev4 = one_sheet_eval(xml, true);
    assert_eq!(
        ev4.evaluate_cell_ref("Sheet1", "A1"),
        EvalValue::Number(43904.0)
    );

    // 含時間段（T 或空白）不得靜默截斷，必須誠實 Unsupported。
    let time_xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1" t="d"><v>2024-03-15T12:00:00</v></c></row>
    </sheetData></worksheet>"#;
    let mut ev_time = one_sheet_eval(time_xml, false);
    assert!(
        matches!(
            ev_time.evaluate_cell_ref("Sheet1", "A1"),
            EvalValue::Error(FormulaError::Unsupported(_))
        ),
        "含時間段的 t=\"d\" 不得靜默截斷成日期序號"
    );
}

/// P1-7 DoS：字串膨脹必須在 Excel 32,767 字元上限處誠實回 #VALUE!，
/// `&`／CONCAT／SUBSTITUTE 都要守；不存在於 sheet.cells 的空格不得進快取。
#[test]
fn string_growth_is_capped_and_blank_cells_never_enter_cache() {
    let mut ev = one_sheet_eval(b"<worksheet><sheetData/></worksheet>", false);
    assert_eq!(ev.cached_cell_count(), 0, "初始快取必須為空");
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=SUM(A1:A100)"),
        EvalValue::Number(0.0)
    );
    assert_eq!(
        ev.cached_cell_count(),
        0,
        "不存在於 sheet.cells 的空格不得進快取"
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=REPT(\"a\",32767)&REPT(\"a\",1)"),
        EvalValue::Error(FormulaError::Value),
        "& 串接超過 32767 字元必須 #VALUE!"
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=CONCAT(REPT(\"a\",32767),\"b\")"),
        EvalValue::Error(FormulaError::Value),
        "CONCAT 超過 32767 字元必須 #VALUE!"
    );
    assert_eq!(
        ev.evaluate_formula_str("Sheet1", "=SUBSTITUTE(REPT(\"a\",20000),\"a\",\"bb\")"),
        EvalValue::Error(FormulaError::Value),
        "SUBSTITUTE 結果過長必須 #VALUE!"
    );
    // 4 參數 SUBSTITUTE 的第 inst 次命中也必須守長度上限（第二輪必修 3）。
    assert_eq!(
        ev.evaluate_formula_str(
            "Sheet1",
            "=SUBSTITUTE(REPT(\"a\",32767),\"a\",REPT(\"b\",32767),1)"
        ),
        EvalValue::Error(FormulaError::Value),
        "4 參數 SUBSTITUTE 不得繞過 MAX_TEXT_LEN"
    );
    // 邊界：恰為 32767 字元必須成功。
    match ev.evaluate_formula_str("Sheet1", "=LEN(REPT(\"a\",32767)&\"\")") {
        EvalValue::Number(32767.0) => {}
        other => panic!("32767 字元邊界應成功，實得 {other:?}"),
    }
    // 遞歸倍增鏈（A(n)=A(n-1)&A(n-1) 20 格）必須觸頂回錯而非 OOM。
    let mut rows = String::from(
        "<worksheet><sheetData><row r=\"1\"><c r=\"A1\"><f>REPT(\"a\",20000)</f></c></row>",
    );
    for r in 2..=20 {
        rows.push_str(&format!(
            "<row r=\"{r}\"><c r=\"A{r}\"><f>A{}&amp;A{}</f></c></row>",
            r - 1,
            r - 1
        ));
    }
    rows.push_str("</sheetData></worksheet>");
    let mut ev2 = one_sheet_eval(rows.as_bytes(), false);
    let v = ev2.evaluate_cell_ref("Sheet1", "A20");
    assert_eq!(v, EvalValue::Error(FormulaError::Value));
    // 4 參數 SUBSTITUTE 遞增鏈：A(n)=SUBSTITUTE(A(n-1),"a",A(n-1),1)。
    let mut rows4 = String::from(
        "<worksheet><sheetData><row r=\"1\"><c r=\"A1\"><f>REPT(\"a\",32767)</f></c></row>",
    );
    for r in 2..=5 {
        rows4.push_str(&format!(
            "<row r=\"{r}\"><c r=\"A{r}\"><f>SUBSTITUTE(A{},\"a\",A{},1)</f></c></row>",
            r - 1,
            r - 1
        ));
    }
    rows4.push_str("</sheetData></worksheet>");
    let mut ev4 = one_sheet_eval(rows4.as_bytes(), false);
    assert_eq!(
        ev4.evaluate_cell_ref("Sheet1", "A5"),
        EvalValue::Error(FormulaError::Value),
        "4 參數 SUBSTITUTE 指數鏈必須在 32767 字元處回 #VALUE!"
    );
    // 只有存在的儲存格可進快取；同範圍的空格不得被寫入。
    let mut ev5 = one_sheet_eval(
        b"<worksheet><sheetData><row r=\"1\"><c r=\"A1\"><v>5</v></c></row></sheetData></worksheet>",
        false,
    );
    assert_eq!(
        ev5.evaluate_formula_str("Sheet1", "=SUM(A1:A10)"),
        EvalValue::Number(5.0)
    );
    assert_eq!(
        ev5.cached_cell_count(),
        1,
        "只有實際存在的 A1 可進快取，A2:A10 空格不得進"
    );
    // 20 萬格空範圍的重複參數：累計上限必須擋下（回 #NUM! 而非吃滿記憶體）。
    let v = ev2.evaluate_formula_str(
        "Sheet1",
        "=SUM(A1:A200000,A1:A200000,A1:A200000,A1:A200000,A1:A200000,A1:A200000,A1:A200000)",
    );
    assert_eq!(v, EvalValue::Error(FormulaError::Num), "累計範圍上限失靈");
}

/// P1-12 假匹配：引擎診斷錯誤（Unsupported／ParseError）與 Excel 快取的
/// `#NAME?`／`#VALUE!` 絕不得判為吻合（`cached_matches` 必須是 Some(false)）。
#[test]
fn engine_diagnosis_never_counts_as_cache_match() {
    // A1 的公式含未實作函式；快取值偽造成 t="e" #NAME?（Excel 對未知函式的快取
    // 形態）。若不排除診斷錯誤，舊實作會因 as_str() 同為 #NAME? 判成吻合。
    let xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1" t="e"><f>UNKNOWN_FN(1)</f><v>#NAME?</v></c></row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    let sheet = ev.evaluate_sheet("Sheet1").expect("sheet");
    let a1 = sheet
        .cells
        .iter()
        .find(|c| c.reference == "A1")
        .expect("A1");
    assert!(
        matches!(&a1.value, EvalValue::Error(FormulaError::Unsupported(_))),
        "引擎應誠實回 Unsupported，實得 {:?}",
        a1.value
    );
    assert_eq!(
        a1.cached_matches,
        Some(false),
        "Unsupported 對快取 #NAME? 絕不得判吻合（假匹配）"
    );
}

/// P1-10 SUBTOTAL：101..111（隱藏列過濾）未實作必須誠實 Unsupported；
/// 1..11 必須排除範圍內巢狀 SUBTOTAL 格（總計列不重複加總）。
#[test]
fn subtotal_hides_unimplemented_100_codes_and_excludes_nested_totals() {
    let mut ev = one_sheet_eval(b"<worksheet><sheetData/></worksheet>", false);
    let v = ev.evaluate_formula_str("Sheet1", "=SUBTOTAL(109, A1:A3)");
    assert!(
        matches!(&v, EvalValue::Error(FormulaError::Unsupported(s)) if s.contains("SUBTOTAL")),
        "101..111 未實作必須 Unsupported，實得 {v:?}"
    );
    // 範圍內含巢狀 SUBTOTAL 總計格：SUBTOTAL(9) 必須跳過它。
    let xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><v>10</v></c></row>
      <row r="2"><c r="A2"><v>20</v></c></row>
      <row r="3"><c r="A3"><f>SUBTOTAL(9,A1:A2)</f><v>30</v></c></row>
      <row r="4"><c r="A4"><f>SUBTOTAL(9,A1:A3)</f></c></row>
    </sheetData></worksheet>"#;
    let mut ev2 = one_sheet_eval(xml, false);
    assert_eq!(
        ev2.evaluate_cell_ref("Sheet1", "A4"),
        EvalValue::Number(30.0),
        "巢狀 SUBTOTAL 格必須被排除（10+20，不得把 A3 的 30 重複加總）"
    );
}

/// 第二輪必修 1（P0）：SUBTOTAL 的巢狀排除不得使用全域 `skip_cells`。
/// 四格即可讓外洩狀態污染 B1 的 `INDEX(A1:A2,2)`，造成 `eval_range_matrix`
/// 回報 rows=2 但只推 1 個值 → 越界 panic；正常應得 C1=10+10=20。
#[test]
fn subtotal_nested_exclusion_does_not_leak_global_state() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><v>10</v></c>
        <c r="B1"><f>INDEX(A1:A2,2)</f></c>
        <c r="C1"><f>SUBTOTAL(9,A1:A2,B1:B1)</f></c>
      </row>
      <row r="2"><c r="A2"><f>SUBTOTAL(9,A1:A1)</f></c></row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    // 必須先算 C1：巢狀排除外洩只會在委派 SUM 途中求值 B1 時發生。
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "C1"),
        EvalValue::Number(20.0),
        "SUBTOTAL 巢狀排除不得外洩到 B1 的 INDEX，也不得越界 panic"
    );
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "A2"),
        EvalValue::Number(10.0)
    );
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "B1"),
        EvalValue::Number(10.0)
    );
}

/// 第二輪必修 1b（P0/P1）：`SUBTOTAL(9, A1:XFD1048576)` 必須稀疏遍歷
/// `sheet.cells`，不得跑 171 億次 HashMap::get；只存在的 A1 應被加總。
#[test]
fn subtotal_full_grid_range_is_sparse_and_fast() {
    let xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><v>1</v></c></row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    let start = std::time::Instant::now();
    let v = ev.evaluate_formula_str("Sheet1", "=SUBTOTAL(9, A1:XFD1048576)");
    assert_eq!(v, EvalValue::Number(1.0));
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "整格範圍 SUBTOTAL 必須稀疏遍歷，不得掃 171 億格（耗時 {:?}）",
        start.elapsed()
    );
}

/// 第二輪必修 2（P0/P1）：`MAX_EVAL_FRAMES` 必須是跨格不歸零的總幀閘門。
/// 150 格鏈 × 每格 400 項左結合加法 = 約 6 萬層真實棧幀；修復前會 SIGSEGV，
/// 修復後必須在總幀預算處誠實回 DepthLimit。
#[test]
fn total_eval_frames_guard_prevents_stack_overflow() {
    const CHAIN: u32 = 150;
    const TERMS: usize = 400;
    let tail = "+1".repeat(TERMS);
    let mut rows =
        format!("<worksheet><sheetData><row r=\"{CHAIN}\"><c r=\"A{CHAIN}\"><v>1</v></c></row>");
    for r in (1..CHAIN).rev() {
        rows.push_str(&format!(
            "<row r=\"{r}\"><c r=\"A{r}\"><f>A{}{tail}</f></c></row>",
            r + 1
        ));
    }
    rows.push_str("</sheetData></worksheet>");
    let mut ev = one_sheet_eval(rows.as_bytes(), false);
    let v = ev.evaluate_cell_ref("Sheet1", "A1");
    assert_eq!(
        v,
        EvalValue::Error(FormulaError::DepthLimit),
        "深鏈 × 深 AST 必須由總幀預算回 DepthLimit，不得爆棧，實得 {v:?}"
    );
}

/// 第二輪必修 3（P1）＋第四輪修復 1：`eval_range_matrix` 的多參數呼叫必須有
/// 累計展開上限。三個 20 萬格範圍共 60 萬格 > MAX_TOTAL_EXPANDED_CELLS=40 萬，
/// 回不可快取的引擎診斷 `ExpansionLimit`（不是會污染快取的 `#NUM!`）。
#[test]
fn range_matrix_expansion_has_cumulative_limit() {
    let mut ev = one_sheet_eval(b"<worksheet><sheetData/></worksheet>", false);
    let v = ev.evaluate_formula_str("Sheet1", "=SUMPRODUCT(A1:A200000,A1:A200000,A1:A200000)");
    assert_eq!(
        v,
        EvalValue::Error(FormulaError::ExpansionLimit),
        "SUMPRODUCT 多範圍累計展開必須受 MAX_TOTAL_EXPANDED_CELLS 守"
    );
    let v = ev.evaluate_formula_str(
        "Sheet1",
        "=COUNTIFS(A1:A200000,\"x\",B1:B200000,\"y\",C1:C200000,\"z\")",
    );
    assert_eq!(
        v,
        EvalValue::Error(FormulaError::ExpansionLimit),
        "COUNTIFS 多範圍累計展開必須受 MAX_TOTAL_EXPANDED_CELLS 守"
    );
}

/// 第二輪必修 4（P1）：診斷錯誤不得被 ISNUMBER／COUNTIF 等路徑吞成假值或
/// 假配對，且遇過診斷錯誤的祖先格不得入快取（順序無關＋零汙染）。
#[test]
fn diagnostic_errors_are_not_swallowed_or_cached() {
    // 環經 ISNUMBER 也不得隨求值順序漂移。
    let cycle = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>ISNUMBER(B1)</f></c>
        <c r="B1"><f>A1+1</f></c>
      </row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(cycle, false);
    let a_first = (
        ev.evaluate_cell_ref("Sheet1", "A1"),
        ev.evaluate_cell_ref("Sheet1", "B1"),
    );
    let mut ev2 = one_sheet_eval(cycle, false);
    let b_first = (
        ev2.evaluate_cell_ref("Sheet1", "B1"),
        ev2.evaluate_cell_ref("Sheet1", "A1"),
    );
    assert_eq!(a_first, b_first, "ISNUMBER 環結果隨求值順序漂移");
    assert!(
        a_first.0.is_diagnostic() && a_first.1.is_diagnostic(),
        "ISNUMBER 環必須誠實回診斷錯誤，不得吞成 FALSE／1，實得 {a_first:?}"
    );

    // COUNTIF 的萬用字元不得假配對 Unsupported。
    let xml = br##"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>UNKNOWN_FN(1)</f></c>
        <c r="A2"><v>1</v></c>
        <c r="B1"><f>COUNTIF(A1:A2,"#NAME?")</f></c>
        <c r="B2"><f>COUNTIF(A1:A2,"#N/A")</f></c>
      </row>
    </sheetData></worksheet>"##;
    let mut ev3 = one_sheet_eval(xml, false);
    let b1 = ev3.evaluate_cell_ref("Sheet1", "B1");
    assert!(
        !matches!(b1, EvalValue::Number(n) if n > 0.0),
        "COUNTIF(range,\"#NAME?\") 不得假配對 Unsupported，實得 {b1:?}"
    );
    let b2 = ev3.evaluate_cell_ref("Sheet1", "B2");
    assert!(
        !matches!(b2, EvalValue::Number(n) if n > 0.0),
        "COUNTIF(range,\"#N/A\") 不得假配對診斷錯誤，實得 {b2:?}"
    );

    // 深度超限被 ISNUMBER 吞掉時，祖先格不得把 FALSE 寫進快取：
    // 先由頂端求值觸發 DepthLimit，再由底層反向算完，A1 必須恢復 TRUE。
    const N: u32 = 600;
    let mut rows = format!("<worksheet><sheetData><row r=\"{N}\"><c r=\"A{N}\"><v>1</v></c></row>");
    rows.push_str("<row r=\"1\"><c r=\"A1\"><f>ISNUMBER(A2)</f></c></row>");
    for r in (2..N).rev() {
        rows.push_str(&format!(
            "<row r=\"{r}\"><c r=\"A{r}\"><f>A{}+1</f></c></row>",
            r + 1
        ));
    }
    rows.push_str("</sheetData></worksheet>");
    let mut ev4 = one_sheet_eval(rows.as_bytes(), false);
    let first = ev4.evaluate_cell_ref("Sheet1", "A1");
    assert!(
        first.is_diagnostic(),
        "深度超限經 ISNUMBER 必須誠實穿透，實得 {first:?}"
    );
    for r in (2..=N).rev() {
        ev4.evaluate_cell_ref("Sheet1", &format!("A{r}"));
    }
    assert_eq!(
        ev4.evaluate_cell_ref("Sheet1", "A1"),
        EvalValue::Bool(true),
        "反向算完後 ISNUMBER 祖先格必須恢復 TRUE（不得被假 FALSE 汙染）"
    );
}

// ============================================================
// X3 第四輪（最終收口）必紅探針
// ============================================================

/// 修復 1（P1）：累計展開預算的作用域是「單一條公式」，不得跨子格邊界外洩。
/// A1 的大範圍 SUMPRODUCT 用掉 40 萬格額度後，同一條公式再引用 B1 時，
/// B1 的 10 格 SUMIF 仍必須正常求值；否則 B1 會得到可快取的 #NUM! 並永久汙染。
#[test]
fn expanded_budget_is_scoped_per_formula_not_across_cell_boundaries() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>SUMPRODUCT(C1:C200000,D1:D200000)+B1</f></c>
        <c r="B1"><f>SUMIF(C1:C10,"&gt;0")</f></c>
        <c r="C1"><v>1</v></c>
      </row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "A1"),
        EvalValue::Number(1.0),
        "大範圍公式引用小範圍子格時，子格不得被跨格累計預算誤殺"
    );
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "B1"),
        EvalValue::Number(1.0),
        "子格 B1 的合法 SUMIF 必須得到 1，不得是永久快取的 #NUM!"
    );

    // 反向順序也必須一致（求值順序無關）。
    let mut ev2 = one_sheet_eval(xml, false);
    assert_eq!(
        ev2.evaluate_cell_ref("Sheet1", "B1"),
        EvalValue::Number(1.0)
    );
    assert_eq!(
        ev2.evaluate_cell_ref("Sheet1", "A1"),
        EvalValue::Number(1.0)
    );
}

/// 修復 1 配套：一次 `evaluate_sheet` 掃整張表時，A1（大範圍＋引用 B1）
/// 先於 B1 被求值，B1 仍必須正確，且不得因求值順序漂移。
#[test]
fn evaluate_sheet_expanded_budget_is_order_independent() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>SUMPRODUCT(C1:C200000,D1:D200000)+B1</f></c>
        <c r="B1"><f>SUMIF(C1:C10,"&gt;0")</f></c>
        <c r="C1"><v>1</v></c>
      </row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    let sheet = ev.evaluate_sheet("Sheet1").expect("sheet");
    let a1 = sheet.cells.iter().find(|c| c.reference == "A1").unwrap();
    let b1 = sheet.cells.iter().find(|c| c.reference == "B1").unwrap();
    assert_eq!(a1.value, EvalValue::Number(1.0), "全表求值 A1 應為 1");
    assert_eq!(b1.value, EvalValue::Number(1.0), "全表求值 B1 應為 1");
}

/// 修復 2（P2）：合法 100 列巢狀 IF 鏈（每跳數幀）必須在總幀預算內算完，
/// 不得被過低的 `MAX_EVAL_FRAMES` 誤殺成 DepthLimit。
#[test]
fn hundred_row_nested_if_chain_stays_within_frame_budget() {
    const N: u32 = 100;
    let mut rows = String::from("<worksheet><sheetData>");
    for r in (1..=N).rev() {
        rows.push_str(&format!(
            "<row r=\"{r}\"><c r=\"A{r}\"><v>1</v></c><c r=\"B{r}\"><f>IF(A{r}=\"\",\"\",B{}+C{r}-D{r})</f></c><c r=\"C{r}\"><v>1</v></c></row>",
            r + 1
        ));
    }
    rows.push_str("</sheetData></worksheet>");
    let mut ev = one_sheet_eval(rows.as_bytes(), false);
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "B1"),
        EvalValue::Number(N as f64),
        "100 列巢狀 IF 鏈（每跳 4～5 幀）必須算得出來，不得誤回 DepthLimit"
    );
}

/// 修復 3（P2）：SUBTOTAL 的直接單格引數若本身是巢狀 SUBTOTAL，也必須排除。
/// A1=10、A2=SUBTOTAL(9,A1:A1)、A3=SUBTOTAL(9,A1,A2) 應為 10（不是 20）。
#[test]
fn subtotal_direct_cell_argument_excludes_nested_subtotal() {
    let xml = br#"<worksheet><sheetData>
      <row r="1"><c r="A1"><v>10</v></c></row>
      <row r="2"><c r="A2"><f>SUBTOTAL(9,A1:A1)</f></c></row>
      <row r="3"><c r="A3"><f>SUBTOTAL(9,A1,A2)</f></c></row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "A3"),
        EvalValue::Number(10.0),
        "直接單格引數中的巢狀 SUBTOTAL 必須被排除（10，不得重複加總成 20）"
    );
}

/// 修復 4（P3）：選定語意為「Circular 一律不落地快取」——環是本次求值路徑
/// 的狀態，並非可重用的答案；diagnostic_touched 已足以保證順序無關。
#[test]
fn circular_errors_are_never_cached() {
    let xml = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>B1+1</f></c>
        <c r="B1"><f>A1+1</f></c>
      </row>
    </sheetData></worksheet>"#;
    let mut ev = one_sheet_eval(xml, false);
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "A1"),
        EvalValue::Error(FormulaError::Circular)
    );
    assert_eq!(
        ev.cached_cell_count(),
        0,
        "Circular 是求值路徑狀態，不得寫入任何快取"
    );
    assert_eq!(
        ev.evaluate_cell_ref("Sheet1", "B1"),
        EvalValue::Error(FormulaError::Circular)
    );
    assert_eq!(ev.cached_cell_count(), 0, "反向求值後仍不得有環格落地快取");

    // 環解除（以修正後的檔案重建 evaluator）不受舊快取影響。
    let fixed = br#"<worksheet><sheetData>
      <row r="1">
        <c r="A1"><f>B1+1</f></c>
        <c r="B1"><v>2</v></c>
      </row>
    </sheetData></worksheet>"#;
    let mut ev2 = one_sheet_eval(fixed, false);
    assert_eq!(
        ev2.evaluate_cell_ref("Sheet1", "A1"),
        EvalValue::Number(3.0)
    );
}

#[test]
fn corpus_all_80_files_evaluate_without_panic_and_preserve_roundtrip() {
    let files = collect_xlsx(&corpus_dir());
    assert_eq!(files.len(), 80);

    let mut total_formulas = 0usize;
    let mut total_ok = 0usize;
    let mut total_checked = 0usize;
    let mut total_matched = 0usize;
    let mut silent_mismatch = 0usize;

    for path in &files {
        let bytes = std::fs::read(path).expect("read corpus file");
        let bundle = XlsxBundle::open(&bytes).expect("open xlsx");
        let mut ev = bundle.evaluator();
        let names: Vec<String> = ev.sheet_names().into_iter().map(str::to_string).collect();
        for name in names {
            if let Some(sheet) = ev.evaluate_sheet(&name) {
                total_formulas += sheet.formula_count;
                total_ok += sheet.evaluated_ok;
                total_checked += sheet.cached_checked;
                total_matched += sheet.cached_matched;
                // 靜默錯值（silent_mismatch）：引擎回了非 Error 的值，卻與
                // Excel 快取不符——這比誠實診斷錯誤更危險，單獨設上限閘門
                // （第二輪必修 5c／第一輪 F-2）。
                silent_mismatch += sheet
                    .cells
                    .iter()
                    .filter(|c| c.cached_matches == Some(false) && !c.value.is_any_error())
                    .count();
            }
        }
        // 公式求值絕對不得破壞無損往返
        let saved = bundle.save().expect("save xlsx");
        assert_eq!(
            bytes,
            saved,
            "byte-identical roundtrip violated on {}",
            path.display()
        );
    }

    assert!(
        total_formulas > 10_000,
        "expected >10,000 formulas across 80 corpus files, got {total_formulas}"
    );
    assert!(
        total_matched > 5_000,
        "expected >5,000 formula results matching Excel cached values, got {total_matched}/{total_checked} (ok={total_ok}/{total_formulas})"
    );
    assert!(
        silent_mismatch <= 100,
        "silent mismatch (engine non-Error but differs from Excel cache) must stay <=100, got {silent_mismatch}"
    );
}

// ── 第五輪修復 1（PM 接手）：重函式深鏈守門考卷 ──
// 必須顯式大棧執行緒：PM 崩潰曲面實測——debug @2MiB（libtest 預設）IFERROR
// 型重鏈在約 68 層 SIGABRT（巨型 eval_call 的 debug 棧框 ≈30KB），而
// release @1MB（wasm 出貨代理）500 真實層全過（≈2KB/層）。本考卷測的是
// 「總幀預算邏輯誠實」而非 debug 建置的天然棧深，故在 32MB 棧執行緒跑，
// 任何建置形態下都不炸 suite。
#[test]
fn pm_heavy_function_chain_honest_under_big_stack() {
    fn build_chain(rows: u32) -> Vec<u8> {
        let mut rows_xml = format!(
            "<worksheet><sheetData><row r=\"{rows}\"><c r=\"A{rows}\"><v>7</v></c></row>"
        );
        for r in (1..rows).rev() {
            rows_xml.push_str(&format!(
                "<row r=\"{r}\"><c r=\"A{r}\"><f>IFERROR(A{r2},0)</f></c></row>",
                r2 = r + 1
            ));
        }
        rows_xml.push_str("</sheetData></worksheet>");
        rows_xml.into_bytes()
    }
    let handle = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            // (a) 260 列 = 1+2×259 = 519 幀 > MAX_EVAL_FRAMES=512：必須誠實
            //     DepthLimit（每跳僅 eval_cell＋eval_call 兩個棧框，是幀／
            //     真實幀比最接近 1:1 的近最壞形態）。
            let mut ev = one_sheet_eval(&build_chain(260), false);
            let beyond = ev.evaluate_cell_ref("Sheet1", "A1");
            // (b) 250 列 = 499 幀 ≤ 512：預算內必須算出正確值，不得誤殺。
            let mut ev = one_sheet_eval(&build_chain(250), false);
            let within = ev.evaluate_cell_ref("Sheet1", "A1");
            (beyond, within)
        })
        .expect("大棧執行緒應可建立");
    let (beyond, within) = handle.join().expect("大棧下預算必須擋住，不得爆棧");
    assert_eq!(
        beyond,
        EvalValue::Error(FormulaError::DepthLimit),
        "超出總幀預算的重函式鏈必須誠實 DepthLimit，不得爆棧，實得 {beyond:?}"
    );
    assert_eq!(
        within,
        EvalValue::Number(7.0),
        "預算內（499 幀）的重函式鏈必須算出正確值，實得 {within:?}"
    );
}

// ── 第五輪修復 4（PM 接手）入庫版：other 分支單格引數累計上限 ──
// 紅燈實錄 /tmp/x3r5_red4.log：修復前（3aaa3f9 實跑）第三引數靜默越過預算
// （累計偷推到 400,001 不擋），表面回無關的 #VALUE!（形狀不符）而非誠實診斷。
#[test]
fn range_matrix_scalar_args_count_toward_cumulative_limit() {
    let mut ev = one_sheet_eval(b"<worksheet><sheetData/></worksheet>", false);
    // 前兩範圍累計恰好 400,000（等於上限、放行），第三引數為單格（other 分支
    // 計 1）推過上限：必須回不可快取的引擎診斷 ExpansionLimit，不得偷展開後
    // 讓無關的形狀錯誤冒充結論。
    let v = ev.evaluate_formula_str("Sheet1", "=SUMPRODUCT(A1:A200000,B1:B200000,C1)");
    assert_eq!(
        v,
        EvalValue::Error(FormulaError::ExpansionLimit),
        "單格引數累計推過 MAX_TOTAL_EXPANDED_CELLS 必須回 ExpansionLimit"
    );
}
