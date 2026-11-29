# 外部 code review 安全補丁入庫報告（2026-11-29）

來源：用戶提供 `quire-critical-high-patches.zip`（base `9ce74d8`，含 `patched/` 32 檔、
`quire-critical-high-fixes.patch`、審查報告 `quire-code-review.html`：10 Critical／
35 High／37 Medium／15 Low， statically 審查 113,869 行）。

## PM 評估過程

1. **worktree 隔離驗證**：`.worktrees/review-patch-202611`（branch `review/ow-critical-high`）
   自 base `9ce74d8` 開出；`git apply --check` 乾淨、套用後與 `patched/` 目錄逐檔 `cmp`
   32/32 全等——補丁與宣稱一致，無夾帶改動。
2. **屬實性抽查（讀碼坐實，非信任自報）**：
   - CRIT-01 `s3_malformed_smoke.rs`：`let _ = catch_unwind(...)` 確為靜默吞 panic，
     `png_poison_never_panics` 基座確未寫 PNG_MAGIC（原檔註解自認只測 kind=1）——屬實。
   - CRIT-02 `body.rs:94` 等三處確為 `" ".repeat(count)` 無上限直吃 `@text:c`——屬實。
   - CRIT-03 `objects.rs:235-243` 確為 `c1..=c2 × r1..=r2` 雙層迴圈遍歷宣告範圍
     （非實際存在儲存格），`parse_cell_ref` 確為裸 `col * 26 + d`——屬實。
   - CRIT-04/05 `mutation_k29c.rs` `old[gt+1..len-9]` 對自閉合 `<w:tcPr/>` 必 panic；
     `commit_k29c`/`commit_k29d`/`apply_mutation_inner`/`undo` 失敗路徑確不回滾——屬實。
   - `retext_walk` 以 block 索引 `bi` 索引 `run_spans`（平行欄位實為逐 Text 對齊），
     混合 Table block 時索引漂移——屬實（修复改用 text_i 正確）。
   - `ReuseTail::can_converge` 未檢查逐頁預留／頁首推擠與頁序偏移——屬實。
   - xlsx/odf `part()`/`read_entry()` 無整包解壓預算（entry 級有、總量無）——屬實。
3. **安全性掃描**：patch 新增行無網路外呼／eval／secrets 觸碰；新增 env 開關零個；
   CI 改動不觸碰 secrets／發佈憑證面。`fetch(url)` 為 collab 分塊本地動態 import，正當。
4. **與本地未推 commit 重疊**：僅 `core/engine-api/src/mutation.rs` 重疊（t_8f027c1b
   InsertBreak structural 修復 vs 補丁的 undo/redo 原子回滾重寫）。合併後讀碼確認
   `let structural = !insert_break_structural_buggy()`（L3308）保留完好，兩者語義相容。

## PM 修正（入庫時）

- `element_inner_safe` 的 `gt + 1 <= end` 觸 clippy `int_plus_one` 紅燈 → 改等價式
  `gt < end`（`f88ce9f`）。
- 補丁作者未跑 `cargo fmt`（6 檔格式漂移）→ `cargo fmt --all` 歸一，零語義變動
  （`9d962e2`）。

## 閘門實錄（合併態 e3896b4 + 9d962e2，全部本地實跑）

| 閘門 | 結果 |
|---|---|
| cargo fmt --all --check | ✓ |
| cargo clippy --workspace --all-targets -D warnings | ✓（修正 1 條 int_plus-one 後） |
| cargo test --workspace | ✓ 139 個 test result 全 ok、0 failed |
| roundtrip fixtures --check | ✓ 22/22 byte-identical |
| roundtrip corpus --check | ✓ 399/399 byte-identical（1 隔離不計） |
| scripts/check-layering.sh | ✓ |
| scripts/wasm-clock-scan.mjs（含 --self-test） | ✓ |
| wasm-smoke.mjs（wasm-pack 重編後） | ✓ 首包＋協作分塊全綠 |
| cargo test -p quire-engine -p quire-crdt --features collab | ✓ 全 ok、0 failed |
| quire-layout goldens | ✓ shaping 12 例／pagination 4 例／tables 5 例相符 |
| roundtrip-xlsx fixtures／corpus | ✓ 2/2＋80/80 byte-identical |

## 判定

10 項 Critical 全數屬實且修復方案正確（回滾、上限、checked 算術、以存在集合遍歷
取代宣告範圍）；High 項抽样查核無誤修。合併入 main（`e3896b4`）。

## 遗留（PM 追蹤）

- Medium 37／Low 15 項未納入本批，屬 P2 常規品質流。
- 生產碼 224 處 `*_BUGGY`／`*_FAULT` 開關改 `#[cfg(feature)]`：補丁方刻意保留（回歸
  腳本依賴），與本庫既有回塞鎖體系同題，列 P2 專項。
- CI 發佈管線改用 `npm ci`＋lock 內 wasm-pack 0.15.x（補丁自帶的供应链改動，lock 有
  integrity hash）；原 PM 寫死的 sha256 安裝步驟被取代——屬合理收斂，留觀察 CI 首跑。
- CI 端三 OS × 矩陣與 release-wasm 首跑結果由 GitHub Actions 驗證（本地已跑同口徑）。
