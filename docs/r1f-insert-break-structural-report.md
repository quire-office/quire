# t_8f027c1b 交付報告：InsertBreak 未標 structural ⇒ 插分頁符後編輯態與重開態頁數分歧（190 vs 191）

## 1. 根因（PM 已坐實，本節為修復視角覆核）

`Mutation::InsertBreak` 在 `apply_mutation_inner` 的 tuple 解構於臂尾回傳
`structural = false`，結尾是（`core/engine-api/src/mutation.rs`）：

```rust
let skip_structural_rebuild = false;
if structural && !skip_structural_rebuild { self.rebuild_derived() }
```

⇒ 插斷點**完全不觸 `rebuild_derived()`**，只改 `parts` 明文並做增量文字模型同步。
但斷點的**語意**全在派生層、只在 `derive()` 重解析 parts 時才落地：

- `w:br w:type="page"` → `Paragraph::page_breaks`（`core/ooxml` `record_page_break`）
- 軟 `<w:br/>` → run 文字流插入換行碼點 `\n`（`handle_br_tag`）
- `<w:tab/>` → `Run::tab_count`（投影層據此展開水平推進）

編輯態顯示的是「沒吃進斷點」的派生層，存檔重開後 `from_docx_bytes` 全量
`derive()` 吃進了斷點 ⇒ 同一份文件兩個真相，違反本專案「顯示態與存檔態同形」
核心宣稱。R1-d 的雙 `*_BUGGY` 回塞鎖在同條件下同紅 ⇒ 缺陷先於 R1-d 刀 1／刀 2
存在，非增量快取引入的回退（與 PM 判定一致，本卡未重探）。

## 2. 改動面（最小刀口：一個旗標＋回塞鎖＋考卷＋隨貨腳本）

| 檔 | 改動 |
|---|---|
| `core/engine-api/src/mutation.rs` | `InsertBreak` 臂 `structural` 由 `false` 改 `!insert_break_structural_buggy()`（四型別全 true）；新增回塞鎖 `insert_break_structural_buggy()`（`INSERT_BREAK_STRUCTURAL_BUGGY=1`，比照 `R1_REDO_BUGGY` 口徑，按呼叫當下讀 env，零改檔禁 checkout/reset 天然滿足） |
| `core/engine-api/tests/r1f_insert_break_structural.rs` | 新增考卷五盞（見 §4） |
| `scripts/r1f_insert_break_buggy_replay.sh` | 新增回塞鑑別腳本（正常態 5/5 綠＋外部 export 回塞態燈 1／2／3 必紅＋燈 4 兩態皆綠） |
| `core/engine-api/examples/r1b_rebuild_bench.rs` | 新增 (f) InsertBreak(Page) 計時列（每輪計時後 undo 還穩態，與 (a)(d) 同紀律），供本卡代價量化與後續 R1-d／R1-e 對照 |

**禁區自查**：未碰 `core/ooxml/src/lib.rs` `OoxmlDoc::save()`、未碰
`rebuild_derived()` 本體、未碰 editor repo 三檔（`js/`、`vendor/renderer.js`、
`deploy-pages.yml`）。本卡只管「該不該觸發」，不碰速度軸。

## 3. 四型別全標 true 的判定依據（非為過測而設，逐條實據）

臨時探針 `examples/t8f_break_probe.rs`（交貨已刪，數字入本報告）在 bug65649
（190 頁／15,934 段）段中插斷點後量測「編輯態 vs save→整包重開態」：

| BreakKind | 修前分歧（探針實錄） | 標 true 的正當性 |
|---|---|---|
| `Page` | 編輯態 **190** 頁 vs 重開態 **191** 頁；逐頁顯示列表 **63** 頁分歧 | `page_breaks` 只在 `derive()` 落地 ⇒ 頁數分歧，必修 |
| `Tab` | 頁數同，逐頁顯示列表 **7** 頁分歧 | `Run::tab_count` 只在 `derive()` 採集 ⇒ 水平推進分歧（燈 2 修前實紅） |
| `LineWrapping` | 頁數同，逐頁顯示列表 **7** 頁分歧 | `\n` 碼點只在 `derive()` 展開 ⇒ 燈 3 直接量測派生觸發（修前編輯態 `paragraph_text` 恆不含 `\n`） |
| `Column` | 頁數同，逐頁顯示列表 **7** 頁分歧 | `handle_br_tag` 對 `w:type="column"` **零解析效果**——其分歧來源是「增量臂重寫 run 切分 vs derive 重解析」，非欄斷點語意。標 true 的正當性是「寫了 OOXML 就必須讓派生層看見」的單一真相紀律＋修前實紅觀測。**誠實記帳：本卡不宣稱修復欄斷點語意（引擎尚未實作）**，另見 §7。 |

**對照組**（排除基線抖動）：`examples/t8f_control_probe.rs` 同檔兩台全新引擎逐頁
對照分歧 **0** 頁、零編輯 save→reopen 分歧 **0** 頁 ⇒ 上表分歧全屬本缺陷。

## 4. 考卷五盞與先紅後綠實錄

`core/engine-api/tests/r1f_insert_break_structural.rs`（workload：bug65649 真實檔）：

- **燈 1（頁數分歧主鎖）**：插 `Page` ⇒ 編輯態頁數嚴格 +1（方向鎖：斷點在編輯態
  就該生效）＋ save→整包重開逐頁顯示列表 byte-identical ＋頁數相等＋save 收斂。
- **燈 2（三型別同形鎖）**：`Column`／`Tab`／`LineWrapping` 各一筆，同口徑逐頁
  byte-identical＋頁數相等＋save 收斂。
- **燈 3（派生觸發探針鎖）**：軟換行後編輯態 `paragraph_text` 必含 `\n`——該碼點
  只由 `derive()` 產生，是「重建確實發生」的直接證據（排除「同形只因兩邊都沒跑」
  的恆真假綠）。
- **燈 4（增量臂零牽動反向鎖）**：`InsertText` 仍走非結構增量臂，
  `relayout_calls()` 增量恆 0。修前修後皆綠＝防修復過度的方向基準鎖。
- **燈 5（回塞鑑別）**：雙態自證——先把外部回塞鎖**暫存**（`EnvFlag::unset`）判
  正常態三軸必綠，再置位判三軸必紅。env 口徑比照 `r1a_replay_k29_family.rs` 的
  `EnvFlag` set／**逐字還原**（比「尾端一律 `remove_var`」更嚴：外部 export 的鎖
  不會被本燈洗掉）；燈 1–燈 4 不在進程內碰 env，回塞態由腳本外部 export 驅動，
  才是「考卷真的接得到缺陷路徑」的機械證明。

### 先紅實錄（修前，commit 980ceb9 收錄：4 failed / 1 passed）

- 燈 1：基準 190 頁，插 br-page 後編輯態仍 **190** 頁（預期 191）——FAIL
- 燈 2：Column／Tab／LineWrapping 第 127 頁顯示列表分歧（15935 vs 15960／16088／15820 字元）——FAIL
- 燈 3：編輯態段落文字不含 `\n`（derive() 未跑的直接證據）——FAIL
- 燈 5：回塞態三軸必紅的前提（正常態此刻亦紅＝修前世界）——FAIL
- 燈 4：`relayout_calls()` 恆 0（反向鎖）——PASS（如預期修前即綠）

### 雙態實錄（修後，同一份考卷二進位體）

**正常態**（`cargo test -p quire-engine --test r1f_insert_break_structural`）：

```text
running 5 tests
test lamp1_page_break_editing_state_matches_reopen ... ok
test lamp3_soft_break_reaches_the_derived_layer ... ok
test lamp2_column_tab_linewrapping_isomorphic ... ok
test lamp4_insert_text_stays_on_the_incremental_arm ... ok
test lamp5_buggy_replay_restores_the_divergence ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 731.22s
```

（每盞逾 60s 屬預期——單盞在 190 頁真實檔上做「插斷點→save→整包重開→逐頁比對」，
非卡死。）

**外部回塞態**（`INSERT_BREAK_STRUCTURAL_BUGGY=1 cargo test -p quire-engine --test r1f_insert_break_structural`，
即腳本 `scripts/r1f_insert_break_buggy_replay.sh` 的第二段）：

```text
test result: FAILED. 2 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 635.64s

---- lamp1_page_break_editing_state_matches_reopen stdout ----
燈 1（主鎖）：br-page 未在編輯態生效：基準 190 頁，插斷點後 190 頁（預期 191）
              ——斷點只改 parts 明文、不進版面即本卡病灶

---- lamp2_column_tab_linewrapping_isomorphic stdout ----
燈 2：插斷點後編輯態與整包重開必須逐頁同形——
Column：第 127 頁顯示列表分歧（編輯態 15935 字元 vs 重開態 15960 字元）
Tab：第 127 頁顯示列表分歧（編輯態 15935 字元 vs 重開態 16088 字元）
LineWrapping：第 127 頁顯示列表分歧（編輯態 15935 字元 vs 重開態 15820 字元）

---- lamp3_soft_break_reaches_the_derived_layer stdout ----
燈 3（派生觸發探針）：插 `<w:br/>` 後編輯態段 13672 文字未含換行碼點 `\n`
              （len=274）——該碼點僅由 `derive()` 產生 ⇒ 派生層未被重建（本卡缺陷形態）

failures: lamp1_page_break_editing_state_matches_reopen
          lamp2_column_tab_linewrapping_isomorphic
          lamp3_soft_break_reaches_the_derived_layer
```

回塞態綠的兩盞正是「不該被本鎖牽動」的兩盞：**燈 4**（`InsertText` 增量臂反向鎖，
兩態皆綠＝本卡未把打字路徑拖進全量重建）與**燈 5**（雙態自證鎖，正常態三軸綠＋
回塞態三軸紅，故在外部回塞態下仍綠）。燈 1／燈 2／燈 3 的修前紅燈數字與 §3 探針
實錄逐字對上（190 vs 191、第 127 頁 15935/15960/16088/15820 字元、段 13672 無 `\n`）
⇒ 機械證明考卷真的接得到缺陷路徑，非恆真假綠。

## 5. 代價量化（bench 實測，非推算）

口徑：`CARGO_PROFILE_RELEASE_DEBUG=1 R1B_WORKLOAD=bug R1B_ROUNDS=8 cargo run -q
--release -p quire-engine --example r1b_rebuild_bench`（bug65649 真實檔，
release＋debug info，與 R1-b 基線同機同口徑）。「改前態」以本卡回塞鎖
`INSERT_BREAK_STRUCTURAL_BUGGY=1` 復現（structural 退回 false），「改後態」正常態。

| 動作（bug65649，190 頁） | 改前 p50 / p95 (ms) | 改後 p50 / p95 (ms) | 判讀 |
|---|---|---|---|
| (f) **InsertBreak(Page)** | **110.08 / 128.18** | **963.59 / 1096.47** | **代價：p95 +968ms（≈8.6×）**——插斷點從「只改明文」升格為走 `rebuild_derived()` 全量路徑，帳單與 (a)(d) 同源 |
| (a) SetParagraphStyle | 945.39 / 982.99 | 966.35 / 1016.15 | 同量級噪声帶內（本卡未碰其路徑） |
| (b) undo() | 967.87 / 1060.21 | 933.97 / 948.39 | 同上 |
| (c) InsertText（增量打字路徑） | 170.50 / 198.35 | 157.63 / 187.73 | **無回退**（卡面回歸保護要求；改後略降屬噪声，方向正確） |
| (d) FormatTextRange | 1046.97 / 1097.51 | 948.90 / 984.27 | 同量級噪声帶內 |
| (e) 零編輯 save_docx() | 9.12 / 13.70 | 8.75 / 13.98 | 不動 |

**已知代價如實開列**：插分頁符（及 Tab／軟換行／Column 斷點）的單次編輯成本從
~0.1s 級升為 ~1s 級（190 頁真實檔）。這是把「編輯態與存檔態同形」補齊的必要帳單
——正確性先於速度。**不做「順手優化」**：把這條帳單壓下來是 R1-d／R1-e 的效能軸
（局部 derive／種子化收斂／打包快路徑正是要吃掉這 ~950ms 的地方），本卡零碰
`rebuild_derived()` 本體，(f) 列已入 bench 供該軸前後對照。

## 6. 完成閘門實錄

| 閘 | 結果 |
|---|---|
| `cargo fmt --all --check` | ✓ 淨（曾紅一處：本卡新考卷檔頭 doc list item 縮排，已 `cargo fmt --all` 收斂後複驗 FMT_CLEAN） |
| `cargo clippy --workspace --all-targets -- -D warnings` | ✓ `Finished dev profile`（曾紅 2 條 `doc list item without indentation` 於新考卷檔頭，補空行修淨） |
| `bash scripts/check-layering.sh` | ✓ 分層檢查通過（core↛shells；shells→engine 唯一入口；CRDT 僅在協作分塊；xlsx 不進首包） |
| `cargo run -q -p quire-cli -- roundtrip fixtures --check` | ✓ 22 檔 byte-identical 22，失敗 0 |
| `cargo run -q -p quire-cli -- roundtrip corpus --check` | ✓ **399 檔（另有 1 檔隔離不計紅），byte-identical 399，失敗 0**（卡面 399/399 口徑） |
| `cargo check -p quire-ooxml -p quire-layout -p quire-render-trait -p quire-crdt -p quire-engine --target wasm32-unknown-unknown` | ✓ `Finished dev profile in 9.84s` |
| `cargo test --workspace` | ✓ `RC=0`，139 個測試二進位體，**1179 passed / 0 failed**（基線 1174 一條不掉，淨新增 5 盞＝本卡 r1f 考卷） |

## 7. 未做面與後續（誠實記帳，不吞）

1. **Column 斷點語意引擎尚未實作**（`handle_br_tag` 對 `w:type="column"` 零解析
   效果）：本卡讓 Column 斷點「進派生層視線」（同形紀律），但多欄文件的欄斷點
   版面語意仍是缺口——不屬本卡範圍，建議 PM 評估是否開卡。
2. **(f) InsertBreak 的 ~1s 帳單**待 R1-d／R1-e 增量路徑吃掉（bench 列已就位）。
3. 探針 `examples/t8f_break_probe.rs`／`t8f_control_probe.rs` 為臨時件，交貨前刪除
   （結論數字已全部落在本報告 §3 與考卷檔頭）。
