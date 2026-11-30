# X3 公式引擎——本輪（第二意見修復卡）刻意不做的事

本檔記錄 `feat/x3-formula-engine` 第二意見審查（P0×2／P1×10）修復卡中**明確
延後**的項目與無法修複／無法重現的條目。修復範圍只含任務點名的 P0 全部與
P1-3／4／5／6／7／8／10／11／12／13；下列每條都留待後續卡處理，禁止靜默丟掉。

對應審查報告：`/tmp/agy_x3_report.md`（條號沿用報告的 P2-14～P2-17、P3-18～P3-20）。

---

## P2（建議合併前修完，本輪未做）

### P2-14 共享公式 `shift_formula_refs` 四項展開瑕疵（cells.rs）
1. **漏展開整欄／整列相對參照**：`SUM(A:A)` 橫移、`SUM(1:1)` 縱移完全不位移
   （`try_shift_cell_token` 要求必有列號數字）。修法：識別「純欄字母」與
   「純數字」兩類端點，各自只位移一軸。
2. **誤改非 ASCII 識別字**：`prev_is_ident` 只判 `is_ascii_alphanumeric()`，
   定義名稱 `營收Q1` 會被改壞成 `營收Q2`。修法：前字元改用
   `char::is_alphanumeric()`（全碼位）。
3. **誤改 3D 跨表前段工作表名與結構化表欄名**：`S1:S3!A1` 的 `S1` 被位移、
   `Table1[Q1]` 被改壞。修法：位移前先跳過「後接 `!` 或 `:`＋`!`」的表名前綴
   與 `[...]` 結構化欄名。
4. **越界位移產出 `#REF!:A2` 無法被 parser 接受**：產出的 `#REF!` 與範圍
   拼接後公式引擎回 `ParseError` 而非 `#REF!`。修法：parser 補 `#REF!` 端點
   範圍語法，或位移層直接對整個範圍輸出 `#REF!` token。

### P2-15 `$1:$5`／`1:$5` 鎖定整列範圍與 `Sheet甲!A1` 解析失敗（formula.rs）
- `$1` 被 lexer 切成 `Token::Ident("$1")`，導致 `SUM($1:$5)`、`SUM(1:$5)`、
  `Sheet1!$1:$5` 全數 `ParseError`。修法：lexer 於識別字起點允許 `$`＋數字
  的列號形態，或 parser 對 `Ident("$N")` 走列號分支。
- ASCII 起頭混中文的工作表名（`Sheet甲!A1`）在 ASCII 識別字迴圈提早切斷 →
  `ParseError`（反向 `甲Sheet!A1` 過）。修法：識別字掃描統一改
  `char::is_alphanumeric()`。

### P2-16 聚合／邏輯函式未區分「直接純量參數」與「範圍內儲存格」（formula.rs）
`collect_arg_values` 把兩種來源扁平合併，導致：
- `SUM(TRUE,"5")` 回 0（Excel 為 6）、`SUM("abc")` 回 0（Excel 為 `#VALUE!`）；
- `AND("TRUE")` 回 `#VALUE!`（Excel 為 TRUE）、`AND(TRUE,"abc")` 回 TRUE
  （Excel 為 `#VALUE!`）。
修法：`collect_arg_values` 回傳帶「直接／範圍」標記的序列，各聚合器依
Excel  coercions 表分別處理。

### P2-17 個別內建函式邊界偏差（formula.rs，逐函式）
- `ROUND`／`ROUNDUP`／`ROUNDDOWN`／`TRUNC`：`|digits| >= 309` 時
  `10f64.powi(digits)` 溢出為 `inf`／`0.0` 產生 `NaN` → 誤回 `#NUM!`。
- `FIND("","abc",10)` 越界應 `#VALUE!` 卻回 10；`SEARCH` 未支援 `*`／`?`／`~`。
- `TRIM` 用 `split_whitespace()`，誤刪 `\t`／`\n`／`\u{00A0}`（Excel 只處理
  ASCII 0x20）。
- `MATCH` 允許二維範圍扁平搜尋（Excel 應 `#N/A`）；`VLOOKUP`／`HLOOKUP`／
  `MATCH` 精確模式不支援萬用字元。
- `SWITCH` 候選運算式求值為錯誤時未傳播錯誤。
- `DATE` 未擋 `year >= 10000`。
- Lexer `#N/A/2`：`/` 被吞進錯誤碼字串（`#N/A`＋`/2` 誤讀成單一 `#N/A/2`）。
- `COUNTIF`／`SUMIF`／`*IFS` 把範圍解析的 `#REF!`／`#NUM!` 一律改寫 `#VALUE!`
  （`let Ok(..) = .. else { return Error(Value) }` 吞掉原始錯誤碼）。
- 未支援語法（`[1]Sheet1!A1`、`'Jan:Mar'!A1`、Excel 365 `@`、`Table1[Col]`、
  `{1,2}`）多回 `ParseError`／`#REF!` 而非 `Unsupported`。
- `evaluate_sheet` 以 `formula_text.is_some()` 計公式數，漏計 `DataTable`
  與孤兒共享子格（`<f t="shared" si>` 無文字且 master 缺席者）。

---

## P3（輕微，本輪未做）

### P3-18 CLI usage 說明文字插錯行（shells/native/src/main.rs）
`xlsx-cells`／`xlsx-eval` 兩行插在 `xlsx-info` 說明中間，把
「definedNames 計數/rels 對照/dimension+row 計數）。）」截到下方。純排版。

### P3-19 浮點屬性未過濾 `NaN`／`inf`（cells.rs）
`row/@ht`、`col/@width` 與 `matches_criteria` 的 `parse::<f64>()` 未加
`.filter(|n| n.is_finite())`，`"NaN"`／`"inf"` 會滲入資料結構與比較邏輯。

### P3-20 `XlsxDoc::evaluate_cell_json` 每次呼叫重建整份活頁簿求值器
（engine-api/src/lib.rs）單格查詢會重解全部工作表 XML／SST／styles，前端
迴圈呼叫是 O(N·sheets) 瓶頸。至少應在文件標明「一次用；批次請用
`evaluate_sheet_json`」，或做 evaluator 快取（需先想清楚可變狀態）。

---

## P1 未點名條目（本卡任務清單未含，老實記帳）

### P1-9 `matches_criteria`／`compare_excel` 多重語意失真（formula.rs）
第二意見報告列為 P1，但本卡任務點名清單（P0 全部＋P1-3/4/5/6/7/8/10/11/12/13）
**未含第 9 條**，故本輪未修，留待後續卡：
1. 所有錯誤碼彼此相等（rank 3 → `Ordering::Equal`），`COUNTIF(..., #N/A)`
   誤計 `#DIV/0!`／`#REF!`；
2. 跨型別比較污染 `>`／`<`（`COUNTIF(...,">10")` 把文字／布林判真）；
3. 萬用字元誤配非文字、不認 `=`／`<>` 前綴、缺 `~` 跳脫；
4. `Empty` 誤配 `0`／`""`／`FALSE`（查表與 `COUNTIF(...,0)` 誤中空格）；
5. `SUMIF`／`SUMIFS` 靜默吞 `sum_range` 錯誤、第 3 參數單格簡寫被 zip 截斷。
注意：本卡 P1-12 的修改（`eval_values_approx_eq` 擋診斷錯誤）只影響快取核對，
不觸及 `matches_criteria` 的比較語意；該處仍以 `compare_excel` 為基礎，修
P1-9 時需一併補考卷（報告 F 區第 6 項列出的 `COUNTIF` 系列必紅燈尚未加入）。

---

## 本輪修復的已知代價（非缺陷，記錄以免後續誤讀）

1. **吻合率變動是誠實化的結果，不是求值退步**：修掉 P1-12 假匹配後
   （`Unsupported→"#NAME?"`／`ParseError→"#VALUE!"` 不再判吻合），本輪全量
   實跑：公式 20028、求值成功 10117、快取核對 20028、吻合 **9510（47.48%）**
   ——基準為 9442（47.14%）。**吻合率不降反升 0.34 個百分點**，因為範圍夾緊
   修復（P1-5）撈回的真實吻合（跨表 SUMIFS、ROWS/COLUMNS/COUNTBLANK 等）
   多於被剔除的假匹配（實測假匹配僅 `parseError` 1 筆＋`unsupported` 6 筆級
   別，被 P1-5/P1-6 的正向修復蓋過）；同時靜默錯值從 1069 降到 960。
   誠實對帳：任務預期「修完假匹配吻合率會下降」，實測結果與預期相反（上升），
   以實跑為準。
2. **`IFERROR` 只抓 Excel 執行期錯誤**：`IFERROR(未實作函式, 0)` 現在讓
   `Unsupported` 穿透（Excel 其實會回 0）。這是任務點名的鐵律 5 取捨——
   「未實作」不得偽裝成「算對了」。代價是 corpus 裡部分原先「僥倖吻合」的
   IFERROR 包裹格改判為不吻合。
3. **`SUBTOTAL(101..111)` 由「靜默算錯」改為誠實 `Unsupported`**：隱藏列過濾
   需要 `SheetIndex` 保存 `row/@hidden`（cells.rs 已解析但未帶進求值層）。
   `1..11` 的巢狀 SUBTOTAL 排除本輪已實作。
4. **隱式交集只實作條列／條欄兩種明確情形**：二維範圍或無交集一律
   `Unsupported("implicit intersection out of range")`，不猜。
5. **深度預算選值（第四輪定值、第五輪以崩潰曲面實測重新校準論證）**：
   `MAX_TOKENS=4096`／`MAX_AST_NODES=2048`／`MAX_PARSE_DEPTH=128`；
   **`MAX_EVAL_FRAMES=512` 是唯一硬閘門**（跨格不歸零的總幀預算），
   `MAX_EVAL_DEPTH`／`MAX_CELL_DEPTH` 皆由它推導（同值，數學上永不先觸發，
   只作對稱防線）。舊版 256 會讓合法 100 列巢狀 IF 鏈（每跳約 4 幀、共約
   401 幀）在 65 列就誤殺；512 留 111 幀餘裕。安全論證不再靠推估，改以
   PM 崩潰曲面實測（IFERROR 型每跳 2 幀重鏈、binary 直跑、RUST_MIN_STACK
   控制棧）：release @1MB（wasm 出貨代理）500 真實層全過（≈2KB/層），故
   512（≈260 重鏈層）對出貨面安全、不縮；debug @2MiB（libtest 預設）約
   68 層即 SIGABRT（巨型 `eval_call` debug 棧框 ≈30KB），屬建置形態天然
   棧深而非引擎缺陷——重鏈守門考卷
   `pm_heavy_function_chain_honest_under_big_stack` 因此顯式在 32MB 棧
   執行緒跑，驗證「超預算誠實 `DepthLimit`、預算內算出正確值」，任何
   建置下都不炸 suite。`IF` 已移出巨型 `eval_call` 走 `eval_if` 輕量路徑；
   乘積爆棧考卷（150 格 × 400 項）在第 512 幀前即回 `DepthLimit`。
   `DepthLimit`／`ExpansionLimit`／`Circular`
   一律不落地快取；確定性的 `Unsupported`／`ParseError` 可快取，但**碰過
   診斷的祖先格一律不落地**（`diagnostic_touched`）。
6. **環格快取策略（第二輪更正）**：舊帳本稱「`Circular` 入快取即可消除
   順序漂移」對 `ISNUMBER`／`COUNT` 環無效——這些路徑會把 `Circular` 吞成
   `FALSE`／`0`，再覆寫環格快取。本輪讓診斷錯誤穿透這些路徑，並以
   `diagnostic_touched` 阻止吞錯後的祖先格落地，故 `A1=ISNUMBER(B1)`、
   `B1=A1+1` 無論先算哪格都得到同一診斷錯誤。

---

## 第二輪覆核修復（本輪已修，移出帳本）

1. 移除 `WorkbookEvaluator.skip_cells`：SUBTOTAL 巢狀排除改在自身收集直接
   範圍引數時過濾；`collect_subtotal_values` 稀疏遍歷 `sheet.cells`，
   `SUBTOTAL(9,A1:XFD1048576)` 不再跑 171 億次 `HashMap::get`。
2. `Ctx.total_frames` 跨格不歸零累計，`MAX_EVAL_FRAMES` 真正生效。
3. 4 參數 `SUBSTITUTE` 第 inst 次命中補 `MAX_TEXT_LEN`；`eval_range_matrix`
   補 `MAX_TOTAL_EXPANDED_CELLS` 累計（SUMPRODUCT／COUNTIFS／*IFS）。
4. 診斷錯誤在 IS*／COUNT／COUNTA／COUNTBLANK／VLOOKUP／HLOOKUP／MATCH／
   SWITCH／COUNTIF／SUMIF／*IFS 穿透；`matches_criteria` 入口擋診斷錯誤。
5. corpus 考卷拆出 `silent_mismatch` 並單獨設上限（第一輪 F-2 補做）。
6. `iso_date_to_serial` 含時間段回 `Unsupported` 並檢核月／日；
   `parse_cell_ref` 欄字母溢位統一回 `(None, None)`。

### 第二輪全量實跑（誠實對帳）

診斷錯誤改為穿透後，corpus 80 檔：公式 20028、求值成功 6838、快取核對
20028、吻合 7146、**silent mismatch 45**。吻合數比第一輪的 9510 低，是因為
大量原本「吞成 FALSE／0 恰好猜中快取」的格子現在誠實回診斷錯誤（不再灌進
吻合率）；silent mismatch 由第一輪的 960 降到 45，考卷閘門設 ≤100。

## 第二輪覆核遺留（未修，續工清單）

1. **F-3 四個 JSON API／CLI 子命令零測試**：`XlsxDoc` 的
   `evaluate_cell_json`／`evaluate_sheet_json` 等與 CLI `xlsx-eval` 尚無
   整合測試；本輪只驗證編譯、wasm check 與引擎層 corpus。
2. **P1-5 副項：`A1048576` 離群格使 `SUM(A:A)` 回 `#NUM!`**：整欄範圍以
   工作表外框決定，唯一離群格在 A1048576 時會超過 `MAX_RANGE_CELLS`；
   需改稀疏迭代（僅走已存在格）才能同時支援極稀疏整欄。
3. **P1-11 副項：`INDIRECT` 作為範圍引數未展開**：
   `SUM(INDIRECT("A1:A3"))` 仍當純量（隱式交集／Unsupported），未展開成
   範圍矩陣。
