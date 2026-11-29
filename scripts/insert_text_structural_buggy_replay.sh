#!/usr/bin/env bash
# t_5b3ede03 BUGGY 回塞鑑別腳本——先紅後綠的機械證明隨貨。
#
# 口徑（比照 scripts/r1f_insert_break_buggy_replay.sh／r1b_note_seed_buggy_replay.sh）：
# 生產碼內建一把回塞鎖 `INSERT_TEXT_STRUCTURAL_BUGGY=1`
# （core/engine-api/src/mutation.rs::insert_text_structural_buggy），把 `InsertText`
# 臂的 `structural` 退回修前的 `false` ⇒ 打字只走增量回填臂（`replace_paragraph_text`
# ＋整段塞進 `runs[0]`、其餘清空），逐字復刻「編輯態整段融成一整條 run（tab 停止位
# 與 run 邊界遺失）vs 存檔重開態正確分列」缺陷形態。
#
# 斷言：
#   燈 5b（`r1d_note_carry`，byte 級同形主鎖）回塞態**必紅**——它鎖的就是「編輯態
#     ≡ 存檔重開態」，旗標退回 false 必炸在第 1 頁（實錄：`"推3.1.Цена…"` 融 run）。
#   燈 4（`r1f_insert_break_structural`，打字臂派生觸發鎖）雙態自證：正常態增量 ≥1、
#     回塞態增量＝0，故本盞在兩態**都綠**（紅由燈 5b 承接）。
#   刀 3 速度鎖（`R1D_NOTE_CARRY_BUGGY`）與本鎖**正交**：本腳本不設它，燈 2 的
#     搬運必達鑑別由 scripts/r1d_note_carry_buggy_replay.sh 單獨負責。
#   若回塞態燈 5b 仍綠＝考卷無鑑別力（同形只是因為兩邊都沒跑）。
set -u
cd "$(dirname "$0")/.."
rc=0

echo "=== 正常態：r1d_note_carry 全盞綠（7/7，含解 ignore 後的燈 5b）==="
if ! cargo test -p quire-engine --test r1d_note_carry 2>&1 | tail -3; then
    echo "✗ 正常態未全綠——先修正常態再談回塞鑑別"
    exit 1
fi

export INSERT_TEXT_STRUCTURAL_BUGGY=1
echo "=== 回塞態（INSERT_TEXT_STRUCTURAL_BUGGY=1）：燈 5b 必紅 ==="
out=$(cargo test -p quire-engine --test r1d_note_carry 2>&1)
echo "$out" | grep -E "^test |test result" || true
if echo "$out" | grep -q "lamp5b_anchor_shift_isomorphism_debt ... FAILED"; then
    echo "✓ 回塞鑑別通過（燈 5b 點名編輯態與重開態第 1 頁分歧）"
else
    echo "✗ 回塞鑑別失敗：BUGGY 態燈 5b 仍綠＝考卷無鑑別力（修的是別處？）"
    rc=1
fi
# 燈 4（打字臂派生觸發鎖）是雙態自證鎖，回塞態也必須綠；它紅＝本鎖的 false 退回
# 沒有機械復刻修前世界（或回塞鎖踩到了別的臂）。
if echo "$out" | grep -q "lamp5a_anchor_shift_rebuilds ... FAILED"; then
    echo "✗ 回塞鎖踩到語意面：燈 5a（髒向必重建）在回塞態出現紅燈——本鎖只該動 structural 旗標"
    rc=1
fi
unset INSERT_TEXT_STRUCTURAL_BUGGY || true

echo "=== 回塞態：r1f 燈 4（打字臂派生觸發鎖）雙態自證必綠 ==="
out2=$(cargo test -p quire-engine --test r1f_insert_break_structural 2>&1)
echo "$out2" | grep -E "lamp4_|test result" || true
if echo "$out2" | grep -q "lamp4_insert_text_reaches_the_derived_layer ... FAILED"; then
    echo "✗ r1f 燈 4 在外部回塞態爆紅——該盞自持 EnvFlag 逐字還原，不應被外部 export 打紅"
    rc=1
else
    echo "✓ r1f 燈 4 兩態自證綠（正常 ≥1／回塞 ＝0）"
fi

exit $rc
