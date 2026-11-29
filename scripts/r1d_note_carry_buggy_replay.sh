#!/usr/bin/env bash
# R1-d（刀 3）BUGGY 回塞鑑別腳本——先紅後綠的機械證明隨貨。
#
# 口徑（比照 scripts/r1d_carry_buggy_replay.sh／r1b_note_seed_buggy_replay.sh）：
# 生產碼內建一把回塞鎖 `R1D_NOTE_CARRY_BUGGY=1`，成組刷回刀 3 的**三處**速度機構
# （考卷進程內不設 env——紀律，回塞態一律由本腳本在外部 export）：
#   1. `Engine::note_carry_hit`（core/engine-api/src/lib.rs）——整支搬運閘門恆等
#      不放行 ⇒ `build_note_entries` 每次全量重跑（bug 45ms／synth 6.5ms 白付）。
#   2. `AnchorLineIndex`（core/engine-api/src/footnotes.rs）——不建段落行索引
#      （`None`）⇒ 每個錨點走 `find_anchor_line` 舊全掃口徑（503 頁 × ~8 行 ×
#      500 錨點 × 3 輪）。
#   3. `layout_entry` 尺 memo（同檔 `layout_entry_memo`）——停用 ⇒ 3 條收斂輪
#      各自重排同一批條目（bug 99ms／synth 48ms 純重複工）。
#
# 斷言（速度鎖與正確性鎖正交＝本庫 BUGGY 鎖紀律）：
#   燈 2（搬運路徑必達鎖）回塞態**必紅**；燈 1a／1b（byte 級同形主鎖）＋
#   燈 3（髒向必重建鎖）＋燈 4（非空預留表鎖）兩態**都綠**。
#   若回塞態燈 2 仍綠＝考卷無鑑別力（快取根本沒被走到卻假綠）；
#   若回塞態燈 1／3 紅＝回塞鎖踩到語意面（撤速度時順手改了行為）＝设计違規。
set -u
cd "$(dirname "$0")/.."
rc=0

echo "=== 刀 3 正常態：r1d_note_carry 考卷預期全綠（5/5）==="
if ! cargo test -p quire-engine --test r1d_note_carry 2>&1 | tail -3; then
    echo "✗ 正常態未全綠——先修正常態再談回塞鑑別"
    exit 1
fi
export R1D_NOTE_CARRY_BUGGY=1
echo "=== 刀 3 回塞態（R1D_NOTE_CARRY_BUGGY=1）：燈 2 必紅、其餘必綠 ==="
out=$(cargo test -p quire-engine --test r1d_note_carry 2>&1)
echo "$out" | grep -E "^test |test result" || true
if echo "$out" | grep -q "lamp2_untouched_notes_take_the_carry_path ... FAILED"; then
    echo "✓ 刀 3 回塞鑑別通過（燈 2 點名註腳搬運增量 ==0）"
else
    echo "✗ 刀 3 回塞鑑別失敗：BUGGY 態燈 2 仍綠＝考卷無鑑別力"
    rc=1
fi
# 正確性鎖必須兩態全綠：除燈 2 外任何一盞紅＝回塞鎖踩到語意面。
if echo "$out" | grep -E "^test lamp(1a|1b|3|4)_.* FAILED" | grep -q FAILED; then
    echo "✗ 刀 3 回塞鎖踩到語意面：正確性鎖（燈 1a/1b/3/4）在回塞態出現紅燈"
    rc=1
fi
unset R1D_NOTE_CARRY_BUGGY || true
exit $rc
