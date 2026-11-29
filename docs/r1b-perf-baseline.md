# R1-b 效能基線實錄（先量測後動刀）

卡片：`t_87414628`。本檔是改碼**前**的基線考卷原始數字，全部為實測，非推算。
改碼後同卷重跑，數字寫進 `docs/r1b-perf-after.md` 對照（或由 PM 直接在驗收單記帳）。

## 硬體與 profile

- 機器：WSL2（Ubuntu 24.04.1，kernel 6.18.58.1-microsoft-standard-WSL2），
  Intel Core i5-14400F（16 邏輯處理器），15 GiB RAM，NVMe 於 Windows 宿主。
- Build：`CARGO_PROFILE_RELEASE_DEBUG=1 cargo build --release -p quire-engine --example r1b_rebuild_bench`
  （release ＋ debug info，與 p6_bench／CI 同口徑）。
- 取樣：`R1B_ROUNDS=8`（bench 預設 12；基線單輪全檔成本 1.5s 級，8 輪×5 動作×2 workload
  已具統計意義且燒線可控）。

## 指令（PM 驗收同口徑）

```bash
CARGO_PROFILE_RELEASE_DEBUG=1 cargo run --release -p quire-engine --example r1b_rebuild_bench
# 回塞鑑別（修復落地後）：
R1B_BUGGY=1 cargo run --release -p quire-engine --example r1b_rebuild_bench
# 分相探針（引擎開檔管線分解）：
R1B_PROFILE=1 cargo run --release -p quire-engine --example r1b_phase_probe
```

## workload（實測頁數，老實回報）

| 檔 | 說明 | 段數 | 頁數 |
|---|---|---|---|
| `corpus/poi/test-data_document_bug65649.docx` | PM 親測 44s 級真實公文檔（橫向/直向混排多節） | 15,934 | **190**（`page_count()` 實測） |
| 合成 500 頁（bench 內建合成器，記憶體產出） | 表格每 47 段一張（4 列×2 行）、註腳每 9 段一錨（60 條註腳循環引用） | 4,382 | **503**（`page_count()` 實測） |

合成檔說明：語料內無現成 500 頁含表格＋註腳檔，故以 bench 內純 std 合成器生成，
以指數擴充＋二分收斂取「剛剛 ≥500 頁的最小規模」＝ 3,750 段輸入（含表格段與註腳段），
開檔後實測 4,382 段／503 頁（表格格內段與 marker 段使段數大於輸入段數）。

## 基線數字（改碼前，2026-11-28 實測）

### workload 1：bug65649.docx（真實 190 頁）

開檔 1861ms｜RSS 175MB

| 動作 | mean (ms) | p50 (ms) | p95 (ms) | 觸發路徑 |
|---|---|---|---|---|
| (a) `SetParagraphStyle` | 1746.28 | 1715.46 | **1960.48** | rebuild_derived（全檔重開） |
| (b) `undo()` | 1811.42 | 1814.76 | **1877.70** | rebuild_derived |
| (c) `InsertText` | 968.32 | 968.02 | **1047.29** | 增量＋**末端 recompute_notes**（見分相） |
| (d) `FormatTextRange` | 1813.79 | 1832.32 | **1871.35** | rebuild_derived |
| (e) 零編輯 `save_docx()` | 9.26 | 7.79 | 19.58 | `OoxmlDoc::save()` 全 entry 解壓比對 |

### workload 2：合成 503 頁（表格＋註腳）

開檔 1430ms｜RSS 384MB

| 動作 | mean (ms) | p50 (ms) | p95 (ms) |
|---|---|---|---|
| (a) `SetParagraphStyle` | 1359.61 | 1374.61 | **1466.81** |
| (b) `undo()` | 1451.92 | 1472.09 | **1496.03** |
| (c) `InsertText` | 988.79 | 994.09 | **1041.73** |
| (d) `FormatTextRange` | 1387.58 | 1387.11 | **1410.17** |
| (e) 零編輯 `save_docx()` | 0.38 | 0.35 | 0.67 |

### 基線即綠的門檻（誠實記帳）

- **(e) 180 頁零編輯存檔 < 1.5s：基線已達標**（p95 = 19.58ms，非基線 44s 級——
  PM 卡面的「20.9s 存檔＋23.5s 重排 ≈ 44s」是**編輯＋重排**的總和路徑，
  零編輯 `save_docx()` 本身從未被證明是 20.9s 的元兇；分相數據證明見下）。
- 真正的 44s 級成本在**結構編輯路徑**：(a)(b)(d) 全部 1.4–2.0s／次，
  且 `InsertText`（打字路徑）也被末端 `recompute_notes()` 拖到 ~970ms。

## 分相實錄（`R1B_PROFILE=1`，bug65649，開檔管線＝rebuild_derived 的整包成本）

```
[R1B] ooxml_parse       155.6 ms   ← quire_ooxml::parse（zip 解壓 10ms ＋ XML 145ms）
[R1B] cascade            72.4 ms   ← 樣式級聯投影（15,934 段）
[R1B] grid+tablemap     271.2 ms   ← 帶尺量化＋表格槽幾何
[R1B] layout_build      229.0 ms   ← LayoutEngine::with_breaks_grid（斷行＋分頁）
[R1B] baselines          42.9 ms   ← part_baselines 全量明文克隆（14.6 MiB）
[R1B] engine_struct       0.1 ms
[R1B] recompute_notes: hdr1 0.0 + foot 786.3 + end 0.0 + hdr2 0.0 = 786.3 ms
engine full open:      1481–1616 ms
```

### 分相結論（決定動刀順序）

1. **`compute_footnotes` 786ms ＝ 開檔成本的 50%**，且它在
   `apply_mutation` 末端（lib.rs:2900）與 `rebuild_derived` 內（開檔臂）**都被呼叫**。
   根因坐實卡面根因 2：收斂迴圈起始 `applied = Vec::new()`（不從現行
   `self.params.footnote_reserves_pt` 初始比對）⇒ 第 1 輪 `update_params()`
   無條件清光 `LayoutEngine` 全部斷行快取＋`rebuild_full()`（對 bug65649＝
   205ms＋一輪純計算），即使「套用值==現行值」也照付。實測每輪
   `update_params` 重排 ≈205ms、`footnote_pass` ≈150ms，3 輪上限實走 2–3 輪。
   → **修法 2（recompute_notes 收斂）是單項最大止血**：它同時把
   `InsertText`（非結構編輯）從 ~970ms 打回增量路徑應有的尺。
2. `rebuild_derived` 的 ZIP 整包重開（卡面根因 1）實測構成：
   `save()` 全檔 deflate（9.26ms 零髒態，含 14.6 MiB 明文 deflate）＋
   zip 重解壓 11ms ＋ `parse()` 145ms ＋ bundle 15MB 克隆 ＋ 上述級聯／
   表格／版面／註腳全套重建。ZIP 往來本體（~20ms）相比派生層重建（~1300ms）
   是小頭——**只拆 ZIP 往來不夠**，必須讓派生層重建走「parts 直入」並讓
   recompute_notes 收斂（同一支刀）。
3. `OoxmlDoc::save()` 對**所有** entry 解壓比對（卡面根因 3）：bug65649 態
   (e)=9.26ms 主要是 deflate 14.6 MiB（styles.xml 2.5MB＋document.xml 12.5MB
   明文比對）；190 頁檔未破 1.5s 門檻，但 500 頁合成檔(0.38ms)與真實檔的
   差異說明成本隨明文體積線性——髒快路徑仍要做（卡面修法 3），量到才記帳。
4. **`part_baselines` 全量明文克隆實測（卡面第 4 點，只量測不改）**：
   - bug65649：parts 明文常駐總量 **14.6 MiB**（document.xml 12.0 MiB ＋
     styles.xml 2.5 MiB 為主）＝`part_baselines` 額外常駐 **≈14.6 MiB**
     （開檔 `doc.parts.clone()` 全量，`baselines` 相實測 42.9ms＝克隆時間）。
   - RSS 佐證：190 頁真實檔開檔後 175MB、503 頁合成檔 384MB。
   - 換算：每 1MB 明文 ⇒ ≈1MB 常駐基線克隆＋開檔 ≈3ms。摘要化（crc32,len）
     可回收約一半明文常駐，但牽動 Undo 還原語義——**依卡面另開卡**，本卡不動。

## 基線完整性斷言（bench 內建，跑過即綠）

- 零編輯 `save_docx()` 每輪 `saved == bytes`（byte-identical）：通過。
- 全部編輯 `undo` 淨空後 `save_docx()` 回到 byte-identical
  （K29 bundle 基準保真鐵律）：通過。

## 門檻對照（卡面完成閘門 2，基線態）

| 門檻 | 基線 p95（bug65649） | 狀態 |
|---|---|---|
| 零編輯存檔 < 1.5s | 19.58ms | ✅ 基線已綠 |
| InsertText p95 < 16ms | 1047.29ms | ❌ 差 65 倍（主因＝recompute_notes） |
| SetParagraphStyle p95 < 50ms | 1960.48ms | ❌ 差 39 倍 |
| undo() p95 < 50ms | 1877.70ms | ❌ 差 37 倍 |

---

# 改後實錄（run 323，commit 8d8d6c4 後態，rounds=8，同機同條件）

**加速來源（誠實記帳）**：本卡目前落地的是**根因 2 止血**——
`recompute_notes` 收斂種子化（2832ec4）＋ `LayoutEngine::update_pack_params`
打包軸免斷行快取（8d8d6c4）。**`rebuild_derived()` 本身仍走整包重開**
（save＋from_docx_bytes）；(a)(b)(d) 的降幅全部來自每次 rebuild 末端必跑的
recompute_notes 從「無條件清快取 2 輪重排」收斂為「零變動零重排」。
根因 1（局部重解析免 ZIP 往來）未落地，續工見卡面 block 記帳。

| 動作 | 基線 p95（bug65649｜合成） | 改後 p95（bug65649｜合成） | 門檻 | 狀態 |
|---|---|---|---|---|
| (a) SetParagraphStyle | 1960｜1467 ms | **920｜420 ms** | <50ms | ❌ 未達（剩餘成本＝整包重開） |
| (b) undo() | 1878｜1496 ms | **909｜448 ms** | <50ms | ❌ 未達（同上） |
| (c) InsertText | 1047｜1042 ms | **172｜100 ms** | <16ms | ❌ 未達 10 倍（剩餘＝每 keystroke 的 compute_footnotes 全量 note_pass） |
| (d) FormatTextRange | 1871｜1410 ms | **932｜449 ms** | <50ms | ❌ 未達 |
| (e) 零編輯 save_docx() | 19.6｜0.67 ms | **13.6｜0.57 ms** | <1.5s | ✅ 綠 |

- 降幅：(a)(b)(d) 約 **2.1×（bug）／3.5×（synth）**；(c) 約 **6×／10×**。
- 完整性：零編輯 byte-identical＋Undo 全淨 byte-identical 斷言每輪通過。
- 回塞鑑別（閘門 3）：`R1B_BUGGY=1` 復辟「收斂空表起步＋打包全清快取」，
  (c) p95 退回基線級（172→1047 級），考卷測的就是這條路徑。
- 紅燈考卷 `r1b_note_seed` 四盞：正常態全綠；`R1B_NOTE_SEED_BUGGY=1` 燈 1 必紅
  （實錄 left: 2, right: 0）；`R1B_PACK_CACHE_BUGGY=1` 慢路徑終態不變。
  回塞腳本 `scripts/r1b_note_seed_buggy_replay.sh`。

---

# 改後實錄 run 5（根因 1 落地：commit 60835a4＋b220e70，rounds=8，同機同條件）

**加速來源（誠實記帳）**：根因 1 落地——`rebuild_derived()` 拆掉「全檔 `save()`
＋`from_docx_bytes` 整包重開」，改走記憶體 `doc.parts` → `derive()`（60835a4）：
- `core/ooxml`：`parse()` 的正典投影抽成 `DocProjection`＋`project_parts()`，
  免 ZIP I/O 可達；
- `core/engine-api`：`from_docx_bytes_with_paper` 拆 parse／derive 兩段，
  `derive()` 成為派生層**唯一**建設者（開檔與 rebuild 共用同一口徑＝同形性由
  構造保證，非由約定保證）；
- `rebuild_derived` 免 ZIP 壓縮／解壓、免 `OoxmlDoc` 全量重建、免 `part_baselines`
  全量明文克隆（rebuild 態直接建空表）；
- 派生失敗原子性：全部產物先進區域 `Derived`，成功才一次提交 `self`；
- `PaperSpec` 以 `paper_override: Option<PaperSpec>` 本體保留（舊整包路徑靜默
  沖銷）、`sync_budget` 跨 rebuild 保留（舊整包路徑靜默 reset 為 `None`）——
  兩條均由新考卷 `r1b_local_isomorph` 燈 1／燈 2 先紅後綠鎖死。

## 決定性新結論：ZIP／整包重開不是大頭（量化坐實）

run 5 用同機同 workload 直接 A/B 比對兩條路徑（`R1B_BUGGY=1` 回塞＝舊整包重開）：

| 動作 p95 | 整包重開（BUGGY） | 局部 derive（正常） | ZIP／OoxmlDoc 重開的淨成本 |
|---|---|---|---|
| (a) bug65649 | 928.60 ms | 868.12 ms | **~60 ms** |
| (b) bug65649 | 862.97 ms | 880.49 ms | ≦雜音 |
| (d) bug65649 | 912.33 ms | 880.69 ms | ~32 ms |
| (a) 合成503頁 | 423.09 ms | 450.35 ms | ≦雜音（局部態反慢） |

**局部 derive 對 (a)(b)(d) 的實測增益只有 0–7%**（run 323 的 920ms → 868ms，
再降的主要是 `part_baselines` 克隆而非 ZIP）。這與基線分相早已給出的信號一致
（ZIP 往來僅 ~20-60ms）：根因 1 的**正確性價值**（原子性、PaperSpec／
sync_budget 保留、bundle 鐵律構造性加固）全部到手，但**效能價值有限**——
(a)(b)(d) 剩餘 ~850ms 的全部構成是派生層**全量重算**本身：
`build_slots+images 240ms ＞ layout 205ms ＞ notes 147ms（note_pass 32ms×3 輪
＋build_note_entries 43ms）＞ ooxml parse 111ms ＞ cascade 60ms`。
要壓到卡面 50ms 門檻需要 layout 派生層的**增量收尾**（髒段局部重排／表格槽位
增建／note_pass 增量化），那是超出本卡「止血」定位的獨立工程，續工清單見卡面
block 記帳，由 PM 裁決另立卡。

## run 5 五項數字（rounds=8；門檻判定歸 PM）

| 動作 p95 | 基線（run 322） | run 323（根因2） | **run 5（根因1，本 commit）** | 門檻 | 狀態 |
|---|---|---|---|---|---|
| (a) SetParagraphStyle bug｜synth | 1960｜1467 | 920｜420 | **868｜450** | ≤50ms | ❌（17×／9×） |
| (b) undo() bug｜synth | 1878｜1496 | 909｜448 | **880｜421** | ≤50ms | ❌（18×／8×） |
| (c) InsertText bug｜synth | 1047｜1042 | 172｜100 | **169｜94** | ≤172ms 不劣化 | ✅ |
| (d) FormatTextRange bug｜synth | 1871｜1410 | 932｜449 | **881｜441** | ≤50ms | ❌（18×／9×） |
| (e) 零編輯存檔 bug｜synth | 19.6｜0.67 | 13.6｜0.57 | **11.8｜0.57** | <1.5s | ✅ |

- 累計降幅（基線→run 5）：(a)(b)(d) **2.2-2.3×（bug）／3.3×（synth）**；
  (c) **6.2×／11×**。門檻未達項目的剩餘成本定性為派生層全量重算（見上表）。
- 完整性（零回退鐵律）：`cargo test --workspace` **1164 passed／0 failed**
  （基線 1154 一條不掉＋run 323 新 5 盞＋本 run 新 5 盞）；
  `roundtrip corpus --check` **399/399 byte-identical**；bench 內建零編輯＋
  Undo 全淨 byte-identical 斷言每輪綠。
- 回塞鑑別（閘門 3）：`R1B_BUGGY=1`（整包重開復辟）(a)(b)(d) 回到 860-930ms 級
  且燈 1／燈 2 必紅（`paper_override_applied` 沖銷、`sync_budget left:None
  right:Some(3)` 實錄在案）；`R1B_NOTE_SEED_BUGGY`／`R1B_PACK_CACHE_BUGGY`
  兩鎖不變。
- wasm：首包 gzip **1723.8KB** ≤ 3MB；fmt／clippy `-D warnings`／分層全綠。
---

# R1-d 章：派生層增量收尾（刀 1＋刀 2 落地，commit da91e0e＋83b51c3，rounds=8，同機同條件）

分支 `oc/r1d-derived-incremental`（基線 46e8d0c）。分相插樁（da91e0e，`R1B_PROFILE` 專屬、
正常態零行為變動）先坐實編輯 rebuild 的兩大頭：**21 表重排版 190.8ms**（slots-layout）＋
**15,934 段全重斷 199ms**（rebuild_full 髒段 15934/15934）；打包（pack）僅 4.4ms——
增量刀選點由量測決定，不靠猜。

## 刀 1（表格槽位跨 derive 搬運）——slots-layout 190.8 → 0.0ms

`table_map::build_slots` 帶入上一次槽序列，逐表以 `TableLayout::same_layout_input` 比對
本次建槽輸入與上次 `src` 快照全軸（input／avail_w／line_h／measurer／巢狀深度）。
正當性＝純函數復用（`layout_table` 對這五軸是純函數，`TableLayout` 自 t_c2bbcb38 起原樣
存 src）；任一軸對不上／`src` 缺失／表序長度不符 ⇒ 保守全量重建。頁首頁尾與診斷鏡像
槽不參與搬運。

## 刀 2（斷行快取指紋播種）——break_para 199 → 0.0ms（髒段 15934/15934 → 0/15934）

`LayoutEngine::with_breaks_grid_carry` 以 `(text, breaks, 逐段可用寬, size, advance_scale,
punct_arm)` 六軸指紋播種快取（`break_para(i)` 對此六軸是純函數）；寬軸四軸（page_w／左右
邊距／字級／行距）或 `sections` 本體任一變 ⇒ 整批不搬（全清守門比照 update_pack_params
8d8d6c4）；`para_index` 漂移煞車鎖住段數變更態。修後實錄：`rebuild_full 5.8ms（break 0.0
＋ pack 5.8，髒段 0/15934）`。

## 考卷與鑑別（先紅後綠實錄）

- `r1d_slot_carry` 3 盞：修前燈 2 紅（`reused=0 built=0`），修後全綠。
- `r1d_break_carry` 5 盞（＋1 盞 `#[ignore]` 欠債燈，見附報單）：修前燈 2 紅
  （`reused=0 built=2`），修後全綠；兩卷皆含 byte 級同形主鎖（編輯態 vs save/reopen
  逐頁顯示列表＋頁數＋存檔位元組）與「髒段／髒表不許搬」方向鎖。回塞鎖
  `R1D_SLOT_CARRY_BUGGY`／`R1D_BREAK_CARRY_BUGGY` ＋
  `scripts/r1d_carry_buggy_replay.sh`。
- 無損零回退：`cargo test --workspace` 139 項 test result 全 ok／0 failed（刀 2 落地態）。

## run 6 五項數字（rounds=8；門檻判定歸 PM）

| 動作 p95 | run 5（基線） | **run 6（刀1＋刀2）** | 門檻 | 狀態 |
|---|---|---|---|---|
| (a) SetParagraphStyle bug｜synth | 868｜450 | **735｜139** | ≤50ms | ❌（15×／2.8×） |
| (b) undo() bug｜synth | 880｜421 | **711｜127** | ≤50ms | ❌（14×／2.5×） |
| (c) InsertText bug｜synth | 169｜94 | **250｜99** | ≤169ms 不劣化 | ⚠️（見下注） |
| (d) FormatTextRange bug｜synth | 881｜441 | **549｜137** | ≤50ms | ❌（11×／2.7×） |
| (e) 零編輯存檔 bug｜synth | 11.8｜0.57 | **16.0｜0.54** | <1.5s | ✅ |

⚠️ (c) 注（誠實記帳）：(c) 走非結構增量臂（`InsertText` **不經** `rebuild_derived`，
本刀零觸及），250 vs 基線 169 與本刀變更無因果路徑，判為機側雜音機會高；續工首項
＝隔離重跑確認（若穩定劣化需查 `reflow_step` 面）。

## 刀 3／刀 4 前的誠實地形圖（bug65649 編輯 rebuild 剖面，post-刀2）

`project_parts 197 ＞ notes 225（build_note_entries 63 ＋ note_pass 49×3）＞ 
slots-premap+input+images ~100（premap 14＋input 12＋圖片帶 ~74）＞ cascade 84 ＞ 
baselines 54 ＞ layout_build 9.5 ＋ pack 5.8`。

**PM 決策點（卡面 ROI 修正）**：刀 3（notes 增量化）上限 ~210ms、刀 4（投影層）上限
~250ms，全落地後 bug65649 (a) 預估仍 ~270-330ms——**卡面四刀不足以把 bug65649 壓到
 50ms**；要達標必須增量 `project_parts`（197ms，ooxml 正典投影全量重解析）與
`baselines`（54ms，15MB 明文快照重建），兩者不在卡面四刀清單內（`baselines` 屬 
rebuild 帳單、投影屬 `core/ooxml` 深水區）。合成 503 頁則有實機率達標
（(a) 139 － 刀3 ~90 － 投影增量 ~50 ≈ 50ms 級）。

## 附報單（非本刀病灶，禁區另卡交 PM）

`mutation.rs` 的 `InsertBreak` 帶 `structural=false`：插 br-page 只改 parts 明文、不觸
`rebuild_derived` ⇒ `breaks` 表不進版面 ⇒ 編輯態 190 頁 vs 存檔重開態 191 頁
（雙 BUGGY 鎖回塞態同紅＝先於本刀存在）。`mutation.rs` 屬本卡禁區，未動。
**掛帳方式**：已依庫內慣例（`r34_placeholder_fill.rs` 燈 5）在 `r1d_break_carry`
燈 4 落 `#[ignore = "欠債：…"]`——正常跑 `cargo test --workspace` 仍 `0 failed`（零回退
閘門乾淨），`-- --ignored` 的 failed 數＝欠債清單（本檔 1 盞）。
**解帳實錄（本 run merge main 後）**：返修卡 t_8f027c1b（832fd21 四型別全標
`structural=true`）入本地 main ⇒ `cargo test -p quire-engine --test r1d_break_carry
-- --ignored` 實錄 `1 passed; 0 failed`（燈 4 由紅轉綠＝修復坐實）；`#[ignore]` 已解、
燈 4 轉**永久護欄**進 `cargo test --workspace` 正常口徑（本檔 5 盞全跑）。

---

# R1-d 刀 3（notes 增量化）收線記帳——PM 合併態重跑（2026-11-29）

**判定基準 commit**：`a2a055a`（分支 `oc/r1d-derived-incremental` 已先併入本地 main
`b02be9a`，故本節數字＝合併態數字，非分支孤立態）。載具
`cargo run --release -p quire-engine --example r1b_rebuild_bench`，`R1B_ROUNDS=8`，
同機空載，PM 於 worktree 外獨立重跑（不沿用 worker 自報）。

## 收線五項＋新增 (f) 數字（p95，ms；bug65649 190 頁｜synth 503 頁）

| 動作 p95 | run 6（刀1＋刀2） | **刀 3 落地態（本節）** | 門檻 | 狀態 |
|---|---|---|---|---|
| (a) SetParagraphStyle | 735｜139 | **423｜74.7** | synth ≤50ms／bug 移交 R1-e | ❌ synth 差 1.5×（bug 不判） |
| (b) undo() | 711｜127 | **386｜76.4** | 同上 | ❌ synth 差 1.5× |
| (c) InsertText | 250｜99 | **141｜44.4** | ≤169ms 不劣化 | ✅（本刀零觸及增量臂；run 6 的 250 經同日晨三輪隔離重跑 161/170/178 坐實為機側雜音） |
| (d) FormatTextRange | 549｜137 | **468｜77.7** | synth ≤50ms | ❌ synth 差 1.6× |
| (e) 零編輯存檔 | 16.0｜0.54 | **13.3｜0.59** | <1.5s | ✅ |
| (f) InsertBreak(Page) | —（t_8f027c1b 起新增） | **392｜75.8** | 隨 (a) 口徑 | 記帳（`structural=true` 後走 rebuild，每輪 undo 還穩態） |

**刀 3 的淨效果（誠實歸因）**：synth (a) 139→74.7（**−46%**）、(b) 127→76.4（−40%）、
(d) 137→77.7（−43%）；bug (a) 735→423（−42%）。與投藥前剖面的預測（synth `recompute_notes`
91ms 削掉 ~2/3 ⇒ (a) ~60-70ms 級）方向一致、量級吻合。

## 門檻判定：synth503 ≤50ms **未達標**（差 1.5×），殘量不在本卡四刀清單內

worker 投藥前自報「50ms 門檻仍可能差一步」＝屬實，PM 重跑坐實。殘量構成（沿 post-刀2
地形圖，扣除本刀已吃掉的 notes 後）：`project_parts`（ooxml 正典投影全量重解析）＋
`baselines`（明文快照重建）＋投影層 `cascade`——三者正是另卡 **R1-e（t_b56e399f）** 的
宣言範圍，不在 R1-d 卡面四刀清單內（本卡卡面「刀 4＝投影層」已於 run 3 裁示移入 R1-e）。

**PM 裁示（本節即記帳憑證）**：
1. R1-d 以**刀 1＋刀 2＋刀 3 收線結案**，synth 側 ≤50ms 門檻**連同實測殘量**一併移交
   R1-e（R1-e 卡面原只判 bug 側 ≤50ms；synth 側「不劣化 R1-d 收線值」的下表即本節）。
2. **不硬湊、不虛報**：不為翻轉 74→50 對 (a) 單點調參，也不讓 R1-d 再燒第 6 輪去搶
   R1-e 的投影深水區（同檔 `core/engine-api/src/lib.rs` 熱檔，搶跑必互踩）。
3. `R1D_NOTE_CARRY_BUGGY` 回塞鑑別由 PM 於合併態親跑（`scripts/r1d_note_carry_buggy_replay.sh`）：
   正常態 `6 passed; 0 failed; 1 ignored`，回塞態**燈 2 `lamp2_untouched_notes_take_the_carry_path`
   必紅**、燈 1a/1b/3/4 兩態全綠＝速度鎖與語意鎖正交，鑑別力坐實（非恆真假綠）。

## R1-d 收線值（＝R1-e「synth 不劣化」的對照基線）

`synth503：(a) 74.7｜(b) 76.4｜(c) 44.4｜(d) 77.7｜(e) 0.59｜(f) 75.8`
`bug65649：(a) 423｜(b) 386｜(c) 141｜(d) 468｜(e) 13.3｜(f) 392`

## 合併態閘門實錄（PM 獨立重跑，非 worker 自報）

八閘全綠 `GATE_SUMMARY fail=0`：fmt／clippy `-D warnings`／`cargo test --workspace`／
`check-layering.sh`／`roundtrip fixtures --check`／`roundtrip corpus --check`／
wasm32 `check`（7 crate）／`quire-layout --bin goldens`。合併無衝突遺漏佐證：
`git show a2a055a` 對兩 parent 的 fn 集合差集皆空（303 ⊇ 302／292），兩點 diff 零檔刪除，
`main` 併入後 tree hash 與驗證態 `a2a055a^{tree}` 逐位元組相同。嚴禁 push 已遵守
（僅入本地 main）。

## 欠債移交

`r1d_note_carry` 燈 5b（`lamp5b_anchor_shift_isomorphism_debt`，`#[ignore]`）＝
`InsertText` 非結構增量臂丟失編號 marker 投影＋懸掛縮排 x（編輯態融 run vs 重開態分列），
**先於刀 3 存在**且經 `R1D_NOTE_CARRY_BUGGY=1` 回塞證明與刀 3 三處速度機構無因果路徑。
返修卡 **t_5b3ede03**（用戶 11-29 14:03 立，assignee ow-core）為其唯一出口；本卡不投藥。


## t_5b3ede03（InsertText 標 structural=true）——代價記帳

**改動面**：`core/engine-api/src/mutation.rs` 的 `InsertText` 臂 `structural`
`false → true`（單點，另加 `insert_text_structural_buggy()` 回塞鎖），打字臂由
「增量回填」改走 `rebuild_derived()`。修復的是「同一份文件兩個真相」：編輯態整段
融成一條 run（`<w:tab/>` 停止位與 run 邊界遺失）vs 存檔重開態由 `derive()` 正確分列。
卡面口徑修正（誠實記帳）：bug65649 第 1 頁該段**無 `w:numPr`**（`3.1.` 是 `<w:t>`
字面文字），病灶是 run 邊界＋tab 停止位在增量臂遺失，非 `compute_markers` 合成
marker 之路徑。

**bench 實測（R1B_ROUNDS=8，p95 ms；本機同機同 Builds，兩輪各跑一次）**

| 項 | 修前（R1-d 收線值＝PM 對照基線） | 修後（正常態） | 修後回塞態（`INSERT_TEXT_STRUCTURAL_BUGGY=1`） |
|---|---|---|---|
| (c) InsertText bug65649 | **141** | **445.88** | **141.11** |
| (c) InsertText synth503 | **44.4** | **71.56** | **45.41** |

判讀（三條，不粉飾）：

1. **回塞鎖逐字復刻基線**：回塞態 (c) 測得 141.11｜45.41，與 PM 記帳的收線值
   141｜44.4 同量級同形態 ⇒ 本卡的 `structural` 旗標就是那條增量的、可分離的
   因果變因（不是順手改了別的臂），鑑別力坐實。
2. **修後 (c) 與其餘「觸發 rebuild_derived」各項並列同價**：bug 態
   (a) 394.41｜(b) 367.73｜(c) 445.88｜(d) 445.51｜(f) 370.59——(c) 已與同族
   rebuild 項齊平（略高屬字面打字觸發的註腳收斂面），不再是一條「便宜但錯」的
   旁路。synth 態 (a) 77.42｜(b) 74.98｜(c) 71.56｜(d) 76.48 同理齊平。
3. **打字延遲門檻（PM 卡面 `InsertText p95 < 16ms`）由本卡落地後必然不達標**：
   bug65649 445.88ms、synth503 71.56ms。**未達標屬正當變動而非回退**——原 141｜44.4
   的低價正是「丟失派生層重投影」換來的（錯的快）。把打字延遲壓回門檻是
   **R1-e（t_b56e399f）** 的軸：需為增量臂補「run 邊界＋tab／br 語意的誠實重投影」
   （或把 rebuild 收小成髒段 neighbourhood），而不是把本卡的旗標退回去。
   本卡依卡面「寧可標 true 走慢但正確」取捨落地，代價如上開列。

**零回退佐證**：`cargo test --workspace` 1197 passed／0 failed（基線一條不掉；
淨新增＝燈 5b 由 ignore 轉永久護欄＋r1f 燈 4 口徑反轉為雙態自證，非新增計數）；
roundtrip fixtures 22/22＋corpus 399/399 byte-identical；`check-layering.sh`／
clippy `-D warnings`／fmt／wasm32 check／goldens 全綠；`r1d_note_carry` 正常態
7/7（含解 ignore 的燈 5b）、`R1D_NOTE_CARRY_BUGGY=1` 回塞態燈 2 仍必紅（速度鎖
與語意鎖正交未破壞）。回塞鑑別：`INSERT_TEXT_STRUCTURAL_BUGGY=1` ⇒ 燈 5b 必紅。

---

# t_960ab0f8（DeleteRange 同段局部刪除標 structural=true）——代價記帳

**改動面**：`core/engine-api/src/mutation.rs` 的 `Mutation::DeleteRange` 臂**同段
局部刪除**兩個分支（`replace_span` 命中／同段 else 整段重建）tuple 第 7 欄
`structural` `false → true`（另加 `delete_range_structural_buggy()` 回塞鎖）。
刪除臂由「增量回填」改走 `rebuild_derived()`。修復的是與 t_5b3ede03（`InsertText`）
**同一個機械成因**的另一個編輯方向：`extract_para_text_from_xml` 只串 `<w:t>`、
`<w:tab/>`／`<w:br/>`／run 邊界不採集、整段壓進 `runs[0]` ⇒ 編輯態融成一條 run、
存檔重開態才由 `derive()` 正確分列。跨段刪除分支（已是 `true`）零觸碰。

## 【卡面口徑修正（誠實記帳）】記帳目標不是「(b) DeleteRange 那條」

卡面寫「(b) DeleteRange 那條的 p95 會上升」。實查本卷（`examples/r1b_rebuild_bench.rs`）：
**(b) 是 `undo()`**，且**本卷從頭到尾沒有 DeleteRange 這條**——五項原名是
(a) SetParagraphStyle／(b) undo()／(c) InsertText／(d) FormatTextRange／(e) 零編輯
save_docx()，t_8f027c1b 加 (f) InsertBreak，t_5b3ede03 只改了 (c) 的標籤。**卡面的
「(b) DeleteRange」不存在**，照它記帳會把 undo 的帳記到刪除頭上（且 (b) 確實受本卡
影響——(f) 與我新增的 (g) 每輪都呼叫 undo 還穩態）。

處置：**新開一條真測**——(g) `DeleteRange(同段)`，比照 (f) 的穩態紀律（計時內只計
`apply_mutation`、計時外 `undo()` 還原，免「文件被逐輪刪短」污染 p95），而非把既有
某一項改標籤充數。故下文 (g) 是本卡新增項，**沒有「修前收線值」可對照**（修前 bench
根本沒量過刪除）；下表「回塞態」欄即逐字復刻修前代碼路徑的實測，充當修前代理值，
這是本卡能給的最誠實口徑。

## bench 實測（R1B_ROUNDS=8，p95 ms；同機同條件，兩態各跑一次）

| 項 | 修後（正常態） | 回塞態（`DELETE_RANGE_STRUCTURAL_BUGGY=1`＝修前路徑） | 倍率 |
|---|---|---|---|
| (g) DeleteRange(同段) bug65649 | **448.04** | **146.32** | **3.06×** |
| (g) DeleteRange(同段) synth503 | **67.41** | **37.36** | **1.80×** |

對照族（正常態 p95，bug65649｜synth503）——證明 (g) 已與「觸發 rebuild_derived」
同族齊平，不再是一條「便宜但錯」的旁路：

| 項 | bug65649 正常｜回塞 | synth503 正常｜回塞 |
|---|---|---|
| (a) SetParagraphStyle | 371.65｜396.61 | 66.73｜68.75 |
| (b) undo() | 357.37｜363.74 | 66.22｜74.18 |
| (c) InsertText | 435.46｜446.74 | 82.87｜72.30 |
| (d) FormatTextRange | 448.63｜451.29 | 82.88｜70.14 |
| (f) InsertBreak(Page) | 378.38｜367.15 | 67.25｜69.17 |
| (e) 零編輯 save_docx() | 12.02｜11.56 | 0.55｜0.59 |

判讀（四條，不粉飾）：

1. **鑑別力坐實且孤立**：只有 (g) 在兩態間大改（bug 3.06×、synth 1.80×），
   (a)(b)(c)(d)(e)(f) 六項兩態差異全在跑動雜訊內。⇒ 本卡的 `structural` 旗標是
   那條增量的、可分離的因果變因，沒有順手改到別的臂。
2. **雜訊地板須記帳**：同機兩輪之間，未被本卡觸及的 (a) bug 態測得 371.65 vs
   396.61（≈6.7%）、(b) 357.37 vs 363.74（≈1.8%）——這是本機器的重複性地板，
   故本卡只宣稱「(g) 的 3.06× 遠超雜訊地板」，不宣稱其他項「零變動」。
3. **修後 (g) 與 rebuild 族齊平**：bug 態 (a) 371.65｜(b) 357.37｜(c) 435.46｜
   (d) 448.63｜(f) 378.38｜(g) 448.04——刪除與打字／格式化同價，單一真相紀律沒有
   特殊旁路。synth 態六項 66–83ms 同理齊平。
4. **刪除延遲門檻（PM 卡面 `SetParagraphStyle／undo p95 < 50ms`）bug 態必不達標，
   屬正當變動而非回退**：回塞態 (g) 146.32ms 已是「錯的快」（丟失派生層重投影）；
   要壓回門檻是 **R1-e（t_b56e399f）** 的軸（增量臂補 run 邊界＋tab／br 語意的誠實
   重投影，或把 rebuild 收小成髒段 neighbourhood），不是把本卡旗標退回去。本卡依
   「寧可標 true 走慢但正確」取捨落地，代價如上開列。

**隨貨工具缺口老實報**：bench 的「模式＝」標籤只掃 `R1B_BUGGY`／`R1B_NOTE_SEED_BUGGY`／
`R1B_PACK_CACHE_BUGGY` 三支 env，**不認得本卡的 `DELETE_RANGE_STRUCTURAL_BUGGY`**，
故回塞態那輪仍印「模式＝正常態（局部 derive＋種子化收斂＋打包快路徑）」。數字有效
（env 在 `apply_mutation` 呼叫當下被讀），只是標籤誤導；本記帳以 (g) 的 146.32 佐證
回塞確實生效。修標籤需動 bench 的模式判定面（不在本卡射程，交 PM 決定是否順手）。

**零回退佐證（兩態皆記帳，因 main 於本卡 run 中途前進）**：
- **基線態**（本卡開工基線＝PM 合併態 `3c7a76c`）：`cargo test --workspace`
  **1201 passed／0 failed／2 ignored**＝t_5b3ede03 收線態 1197＋本卡淨新增 4 盞 r1g，
  **基線一條不掉**。
- **合併態**（main 中途由 batch2 合併前進至 `6b78c9a`，本分支依 PM 紀律分支側
  `git merge main` 落地後重跑八閘）：**1211 passed／0 failed／2 ignored**＝上述 1201
  ＋上游 batch2 自帶 **10 盞**（逐檔核對 `#[test]` 數：`r2b_batch_atomic_rollback`
  0→3、`u5m_mixedcol_pagewide` 0→5、`core/ooxml/src/emf_dib.rs` 單元 9→11），
  加總恰 +10 ⇒ **本卡未吃掉也未新增任何別卷測試**；r1g 四盞兩態皆綠。上游新卷
  `r2b` 只用 `InsertText` 做 `apply_batch`，不碰 `DeleteRange`，故未新增任何本卡
  反向鎖碰撞（合併後重掃 `relayout_calls`×`DeleteRange`＝零命中）。
- **其餘七閘（兩態皆綠，合併態逐閘留痕 `GATE_SUMMARY fail=0`）**：roundtrip
  fixtures **22/22**＋corpus **399/399** byte-identical；`check-layering.sh`／
  clippy `-D warnings`／fmt／wasm32 七 crate check／goldens（shaping 12／
  pagination 4／tables 5）全綠。正交性親跑：本卡投藥後
  `r1d_note_carry`／`r1f_insert_break_structural`／`r1b_note_seed` 三卷**全綠**——
  起手預掃「`relayout_calls()` 恆 0 型反向鎖」全庫載體皆 `InsertText`、
  `DeleteRange` 零命中，實測驗證無需改任何別卡考卷口徑。
- **回塞鑑別**：`scripts/delete_range_structural_buggy_replay.sh` ⇒ 燈 1＋燈 2
  必紅、燈 3／燈 4 兩態自證綠（`DELETE_RANGE_STRUCTURAL_BUGGY=1` 外部 export 態，
  實紅頁數 11／2 與修前探針逐字同值）。

---

# R1-e（t_b56e399f）——起手地形圖重建＋刀 1 收線記帳

基線：本地 main tip `294b901`（t_960ab0f8 收線章，PM 放行 comment 逐字對上）。
工作分支 `wt/t_b56e399f`。量測載具 `examples/r1b_rebuild_bench.rs`（未改）。

## 【地形圖誠實化（PM 裁示 v2 第 2 條：先證「那一塊被真實吃掉」）】

卡面三塊的來源剖面是 **post-刀2** 的舊帳（`project_parts 197｜baselines 54｜cascade 84`）。
本卡起手不重探、先把兩處**標籤錯置**拆開（commit `4c7a65b`，`R1B_PROFILE` env-gated，
未設時零行為變動；`cargo test --workspace` 1211/0 坐實零行為改動），實測後
**三塊有兩塊是幻影**，且成因都是「把 A 的成本記在 B 的窗上」：

| 卡面宣稱 | 實測（bug65649 重建態） | 判定 |
|---|---|---|
| 塊 2 `baselines 54ms`＝`part_baselines` 15MB 明文快照重建 | `baselines` **0.0ms**（`prev.is_some()` 回 `BTreeMap::new()`，重建路徑**根本不付**該克隆）；該窗自 R1-b 起把 `build_hf_layer`＋`sec_geo_all`＋`read_charts_from_parts` 記在同一窗內 | **標籤錯置**：40ms 真價属 `hf+charts`，`part_baselines` 側無刀可投（15MB 克隆 35ms 只存在於**開檔**路徑） |
| 塊 1 `project_parts 197ms`＝「未髒 part 複用上輪投影產物；髒 part 才重投影」 | `parse_document_xml` 76–82 ＋ `read_body_tables` 59–73 ＝ **project_parts 的 100%**；`theme＋theme_fonts` 0.0 ＋ `Notes::from_parts` 0.2 | **命中集合為空**（見下）：結構編輯恆只髒 `word/document.xml`，而全部成本就長在它上面 |
| 塊 3 投影層 cascade 84ms | `cascade` 重建態 63.8–70.7ms（`slots-premap` 11.4＋`slots-input` 9.7＋`build_slots+images` 67.6／`slots-layout` **0.0**＝刀 1 已吃大頭） | 真量，但**非本刀射程**：全部輸入 keyed on document.xml（表格槽已由 R1-d 刀 1 搬運） |

### 塊 1 為什麼是空集合（實測，非推測）

`examples/r1e_dirty_parts_probe.rs` 對 bench **每一條**編輯臂跑一次真實編輯、編輯前後
逐 part **byte 級**比對（bug65649／17 parts／para=7976）：

```
(a) SetParagraphStyle    髒 part 數=1   [word/document.xml]
(c) InsertText           髒 part 數=1   [word/document.xml]
(d) FormatTextRange      髒 part 數=1   [word/document.xml]
(f) InsertBreak(Page)    髒 part 數=1   [word/document.xml]
(g) DeleteRange(同段)    髒 part 數=1   [word/document.xml]
(b) undo()               髒 part 數=1   [word/document.xml]
  （undo 淨空 vs 開檔）   髒 part 數=0   []        ← K29 保真鐵律的 parts 面，順帶坐實
```

⇒ 「parts 明文未髒者複用」的正當性前提，在**結構編輯**路徑上的命中集合是**空**：
唯一髒的 part 正是承載 project_parts 100% 成本的那一個。刀 1 的「增量投影」在此
無處施展；剩下唯一可能的架構是**段落級局部重建**（見下「未收線」）。

### 段落級局部重建為什麼也不划算（同輪探針）

`examples/r1e_neigh_probe.rs`：12.0MiB 明文上「**純 byte 掃描定位** `<w:p>` 起點，
零解析」就要 **20.3ms**（定位單段起點＋段尾 **9.41ms**）。門檻是 50ms，而光是
「找到該重解析哪一段」的入門成本就吃掉 19%，再加上段內解析＋跨段級聯／編號／
分頁副作用的正確性風險（R1-e 卡面自己寫的「增量錯了就 whole 降級，保守全清比
增量錯安全」）。性價比不成立，**不投**。

### 探針紀律

`project_parts` 細相（ooxml）與 `hf+charts`／`hf層` 拆窗（engine-api）一律走既有
`R1B_PROFILE` env-gated 口徑；時鐘一律經 `r1e_now()`（wasm32 恆 `None`，構造期零
`Instant`），`scripts/wasm-clock-scan.mjs` 綠。未提交任何臨時 patch。

## 【刀 1 收線：圖表掃描存在性守門】（commit `49ac812`）

`hf+charts` 窗 19.7–20.8ms 拆窗實測（`examples/r1e_hf_chart_probe.rs`，直測两支）：

```
read_sections_header_footer＝19.0–19.5ms（decls=15）
scan_chart_mounts         ＝15.1–18.9ms（mounts=0）      ← 純白掃
明文含 chart＝false（找名字串僅 2.0ms）／headerReference＝false／footerReference＝false
```

`scan_chart_mounts` 每輪 rebuild 對 12MiB `document.xml` 跑一次 quick-XML 全掃，
而該檔 `chart` 字串出現 **0** 次、掛載 **0** 個＝**每輪白付 15–19ms**。

刀法比照 **R1-d 刀 3 `sections_declare_note_pr`** 的存在性守門口徑，判準是**必要條件**
（掛載要被採納必須先在 `graphicData/@uri` 命中圖表命名空間，而 transitional／strict
兩常式都含 `chart` 子串 ⇒ 明文不含 `chart` ⇒ 掛載恆空 ⇒ `read_charts_from_parts`
本就回空清單）⇒ 跳過全掃＝輸出**逐位元組同值**。守門落在**呼叫端**（同刀 3 紀律），
偽陽性只多掃一次不改輸出。

**先紅後綠＋鑑別力（機械證明，非自報）**：`tests/r1e_chart_scan_gate.rs` 四盞燈，
`scripts/r1e_chart_gate_buggy_replay.sh` 實錄——

* 正常態 **4/4 綠**。
* 回塞態（`R1E_CHART_GATE_BUGGY=1` 外部 export）：**燈 2 必紅**
  （`跳過增量=0、全掃增量=2`），燈 1（byte 級同形主鎖，無圖表側＋有圖表側）／
  燈 3（圖表檔必全掃＋LO 真值刻度 `0`／`4` 必發射）／燈 4（守門前提鎖）**兩態都綠**
  ＝速度鎖與正確性鎖正交，撤速度不踩語意。

**實測收益（同機空載，同一支 release binary，`R1B_ROUNDS=8`，A/B 交錯两轮）**：

| 項 | 守門關（BUGGY＝刀 1 前路徑） | 守門開 | Δ mean |
|---|---|---|---|
| (a) bug65649 | 364.23／365.20 | 353.37／352.95 | **−11.0～−12.3ms** |
| (d) bug65649 | 384.43 | 375.61 | −8.8ms |

（p95 因 rounds=8 樣本少、單次抖動 ±20ms 級，本表以 **mean** 判優劣＝較穩的口徑；
p95 同向下降：(a) 387.45／394.91 → 374.17／378.24。synth503 側 `hf層`＋`hf+charts`
合計僅 1.4–2.4ms，收益 <1ms 屬噪聲內，如實記帳不吹。）

## 未收線（預算 <25% 收線，照 v2 紀律 block 續工清單）

放行時對照基線（PM comment 逐字）(a) 371.65｜(b) 357.37｜(c) 435.46｜(d) 448.63。
本卡刀 1 只把每輪 rebuild 削 ~11ms ⇒ bug 側 (a)(b)(d) 仍在 **350–450ms** 量級，
距 ≤50ms 門檻差 **~7×**。**刀 1 不足以翻轉門檻，本卡不宣稱達標**（v2 第 2 條：
誠實記帳＋另開分析卡，不硬湊、不單點調參）。

剩餘可動的真量（bug65649 重建態，起手細相實測）：
`parse_document_xml` 76–82 ＋ `read_body_tables` 59–73（＝project_parts 全部，
但段落級局部重建入門成本 20ms／單段定位 9.4ms 已論證不划算）｜
`recompute_notes` foot 51.2–67.4（`layout_entry` 已在 R1-d 刀 3 memo 化）｜
開檔態 `slots-layout` 203.1（R1-d 刀 1 已搬運，重建態 0.0）｜
`read_sections_header_footer` 19.0–19.5ms × **每輪 2 次全掃**（`sections` 與
`build_hf_layer` 各掃一次同一份位元組＝**尚未收線的刀 2 目標**，共享單趟 `Scan`
可再省 ~19ms，需先解決 `Accum` 的所有權／借用形態）。

**刀 2 建議（下一輪接手者）**：把 `scan_sections` 的單趟產物在 derive 內共享
（`read_sections_per_paragraph` 與 `read_sections_header_footer` 目前對同一份
`document.xml` **各跑一次**全掃）。這是本卡實測到、尚未收線的最大單塊重複工。

## 【刀 2 收線：派生層 section 掃描共用單趟 `Scan`】（commit `501f136`）

上列刀 2 建議落地。`derive()` 對同一份 `word/document.xml`（bug65649 12.0MiB）
原本付**兩次** quick-XML 全檔掃：`read_sections_per_paragraph`（`lib.rs` 逐段落
section）＋`build_hf_layer` 內的 `read_sections_header_footer`（頁首頁尾宣告），
起手直測各 19.0–19.5ms。刀法＝新增 `quire_ooxml::read_sections_pair` 一趟
`scan_sections` 同時供出兩張表。

### 等值性是構造性的，不是約定的（PM 停損線：未動公開形態）

`read_sections_pair` 的兩張表**各自就是**兩支舊公函式的實身消費器——
`read_sections_per_paragraph` 已改成 `scan_sections`＋`per_paragraph_of`、
`read_sections_header_footer` 已改成 `scan_sections`＋`header_footer_of`（同一段
程式碼搬移，非重寫），`pair` 只是把共用的前半段餵給同一個 `Scan`。`Scan` 全程
只讀（消費器一律 `&Scan`＋`clone_accum`），不存在前一個消費者改壞後一個的通路。
**公開形態零破口**：`Scan`／`Accum` 維持 private，跨 crate 只多一支回傳兩張
**既有**公開型別清單的公函式——未觸發「需獨立設計卡」的停損條件。

### 先紅後綠＋鑑別力（機械證明，非自報）

`tests/r1e_sections_pair_scan.rs` 四盞燈，`scripts/r1e_sections_pair_buggy_replay.sh`
實錄——正常態 **4/4 綠**；回塞態（`R1E_SECTIONS_PAIR_BUGGY=1` 外部 export）
**燈 2 必紅**（`共用增量=0、舊欄增量=2`＝共用臂被撤後考卷立刻抓不到路徑），
燈 1（byte 級同形主鎖，bug 側＋**hf 宣告側**）／燈 3（hf 必發射鎖：first slot
落在 `pgMar/@w:header` 21.6pt＋default 表格頁首＋頁尾欄位）／燈 4（`pair` 與兩支
舊公函式逐位元組同值，**正序＋反向**各一輪＝`Scan` 只讀的機械證據）**兩態都綠**
＝速度鎖與正確性鎖正交，撤速度不踩語意。燈 3 是燈 2 的成對反向鎖：燈 2 只斷言
「共用路徑被走到」，若共用臂把宣告表餓死（`decls` 空 ⇒ `build_hf_layer` 提前回
`Default`），燈 2 照樣綠、發射卻消失——只有燈 3 抓得到。

### 實測收益（同機空載取樣，同一支 release binary，`R1B_ROUNDS=8`，共用／回塞交錯各兩輪）

**取樣紀律（PM 11-30 追加）**：起手先過空載閘（`pgrep -c "cargo (test|build|run)" = 0`、
load 0.82–1.27）才取樣；**本表全部數字可回溯**——原始輸出落檔
`scratch/r1e_dao2_bench_verify.txt`（8 段 PASS）與 `r1e_dao2_profile_verify.txt`。
（本節初稿寫過另一組數字，該輪 raw 未落檔、無法回溯，已整節改以本次落檔複驗值為準；
兩組方向與量級一致，但入帳值只認有 log 的那組。）

| 項（bug65649 190 頁） | 回塞態（兩趟全掃）mean | 共用態 mean | Δ mean（PASS1／PASS2） |
|---|---|---|---|
| (a) SetParagraphStyle | 333.77／328.99 | 326.21／321.36 | **−7.6／−7.6ms** |
| (b) undo() | 325.23／325.71 | 310.72／310.36 | **−14.5／−15.4ms** |
| (c) InsertText | 373.38／364.12 | 352.05／350.85 | **−21.3／−13.3ms** |
| (d) FormatTextRange | 374.53／365.74 | 348.41／349.34 | **−26.1／−16.4ms** |
| (g) DeleteRange(同段) | 386.41／379.06 | 360.76／353.71 | **−25.7／−25.4ms** |
| (f) InsertBreak(Page) | 353.48／342.29 | 318.84／322.44 | **−34.6／−19.9ms** |

p95 同向（PASS1／PASS2，回塞→共用）：(a) 350.64／340.86 → 341.72／339.41；
(b) 333.65／337.52 → 314.23／327.30；(g) 443.56／424.18 → 425.52／401.32。
同向性：**六條觸發 rebuild 的臂全部變快、兩輪 PASS 全同向**（不是單點抖動）；
幅度落在起手直測的 19.0–19.5ms／趟的量級附近，與剖面旁證（下節，18.9ms）互咬——
這是「那一塊被真實吃掉」的判準（v2 第 3 條）。以 **mean** 判優劣＝刀 1 同口徑
（rounds=8、p95 單次抖動 ±20ms 級）。synth503 側 `document.xml` 僅 ~0.6MiB，
省一趟 1–3ms 級屬邊界（(a) 68.31／64.07 → 62.88／66.66 mean，PASS1 −5.4／PASS2
+2.6 不同向），如實記帳不吹。

### 剖面旁證（`R1B_PROFILE=1`，重建態 cascade 窗；raw：`r1e_dao2_profile_verify.txt`）

共用態 `cascade` **60.3–68.0ms（中位 62.1，n=21）** vs 回塞態 **79.2–89.9ms
（中位 81.0，n=21）**＝中位差 **18.9ms**，與起手直測的單趟全掃 19.0–19.5ms 吻合
＝省掉的那一趟就記在 `cascade` 窗。註：`hf層` sub 窗**兩態都 0.2ms**，這是預期的
——回塞態的第二趟發生在 `cascade` 階段的 pair 臂（`read_sections_header_footer`
直調），不在 `build_hf_layer` 內（那側已被餵表），故 `hf層` 窗不是本刀的歸因窗，
正確的歸因窗是 `cascade`。

### 零回退與閘門實錄（刀 2 落地態 `501f136`）

- **A/B 零回退（PM 本次追加的收案必查）**：`ow_ab.py` base＝本卡 merge-base
  `294b901` 乾淨 worktree 重建的 release `quire-cli`、head＝本卡 tip，
  全語料 **`scanned=400 shifted=0 errors=0`**（`r1e_dao2_ab_shifted.json`）
  ⇒ 無假跳過、無版面位移。
- `cargo test --workspace --no-fail-fast` **1219 passed / 0 failed / 2 ignored**
  （147 suite，`EXIT=0`；放行時基線 1215/0/2 ⇒ ＋4 盞＝本刀新考卷，一條不掉）。
- `roundtrip fixtures --check` 22/22 byte-identical；`roundtrip corpus --check`
  **399/399 byte-identical、失敗 0**；`check-layering.sh` 綠；
  `clippy --workspace --all-targets -- -D warnings` 綠；`cargo fmt --all --check` 綠；
  wasm32 check（ooxml/layout/render-trait/crdt/engine 五 crate）綠；
  `quire-layout --bin goldens`（shaping 12／pagination 4／tables 5）綠；
  `wasm-clock-scan.mjs` 綠（本刀新增計時一律不進 wasm 產物）。
- 隱私鐵律：新增行 `grep -P '[\x{0400}-\x{04FF}]'` **零命中**；段落定位一律走
  `pick_para` 的長度＋結構條件＋`pick` 結果先綁定再編輯（未用寬鬆指紋選段，
  比照 t_960ab0f8 教訓）。

### 門檻判定：bug 側 (a)(b)(d) 仍 ~314–397ms，距 ≤50ms 差 **~7×**——本卡不宣稱達標

放行時基線 p95（bug｜synth）(a) 371.65｜66.73／(b) 357.37｜66.22／(c) 435.46｜82.87／
(d) 448.63｜82.88（PM comment 逐字）。本刀落地後**同機空載實測 p95**（共用態，
PASS1／PASS2）：(a) 341.72／339.41｜synth 65.35／68.87；(b) 314.23／327.30｜
synth 65.74／66.85；(d) 397.16／389.66｜synth 66.02／71.56＝bug 側 (a)(b)(d) 全降
（(a) −30～−32、(b) −30～−43、(d) −51～−59）且**不劣化**，synth 側與放行值同帶
（噪聲內）。刀 1＋刀 2 合計把每輪 rebuild 削 ~20–30ms（圖表白掃 ~11ms ＋ section
重複掃 mean ~8–26ms／剖面旁證 cascade 窗 18.9ms）。三塊清單經本卡實證只剩兩塊有刀可投
（塊 1 `project_parts` 命中集合為空＝無刀；塊 2 `baselines` 標籤錯置＝無刀），
**已投的兩刀都是剖面坐實的純重複工，削完就見底**：剩下的 300ms 級是
`parse_document_xml` 76–82 ＋ `read_body_tables` 59–73（每次編輯必重解析 12MiB 明文，
段落級局部重建入門成本 20ms／單段定位 9.4ms 已論證不划算）＋`recompute_notes`
foot 87–91 ＋ `layout_build` 開檔態 263–278（重建態經 R1-d 刀 1 搬運至 6.5–7.0，
bench 的 (a) 卻仍含收斂輪成本）。**門檻未達，誠實記帳，不硬湊、不單點調參**
（v2 第 2／3 條）；synth503 側 (a)(b)(d) 共用態 mean 62.2–69.6／p95 65.3–71.6 亦仍
>50ms（同為上述殘量）。
殘量定性交 PM 另開分析卡：**bug65649 的編輯 rebuild 成本主體是「每次結構編輯
重解析 12MiB 正典明文＋重算註腳層」，不是可搬運的重複工**——要再降一個數量級，
需要的是投影層本身的增量化（髒區間級重解析）或註腳層與版面層的跨輪搬運，
兩者的正確性面都比本卡已投的「純重複工消除」大一個級別，屬獨立設計卡範疇。

