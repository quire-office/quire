#!/usr/bin/env bash
# R1-e（刀 1）BUGGY 回塞鑑別腳本——先紅後綠的機械證明隨貨。
#
# 口徑（比照 scripts/r1d_note_carry_buggy_replay.sh／r1b_note_seed_buggy_replay.sh）：
# 生產碼內建一把回塞鎖 `R1E_CHART_GATE_BUGGY=1`，把 R1-e 刀 1 的圖表掃描**存在性
# 守門**刷回「恆等放行」＝刀 1 之前的舊行為（每次 rebuild 無條件對 12MiB 級
# `word/document.xml` 跑一次 `scan_chart_mounts` quick-XML 全掃，bug65649 實測
# 15.3–18.9ms／呼叫且掛載恆 0＝純白掃）。考卷進程內不設 env——紀律，回塞態一律
# 由本腳本在外部 export。
#
# 斷言（速度鎖與正確性鎖正交＝本庫 BUGGY 鎖紀律）：
#   燈 2（守門路徑必達鎖）回塞態**必紅**（守門被撤 ⇒ 跳過增量恆 0）；
#   燈 1（byte 級同形主鎖）＋燈 3（圖表檔必全掃＋必發射）＋燈 4（前提鎖）
#   兩態**都綠**。若回塞態燈 2 仍綠＝考卷無鑑別力（守門根本沒被走到卻假綠）；
#   若回塞態燈 1／3 紅＝回塞鎖踩到語意面（撤速度時順手改了行為）＝設計違規。
set -u
cd "$(dirname "$0")/.."
rc=0

echo "=== 刀 1 正常態：r1e_chart_scan_gate 考卷預期全綠（4/4）==="
if ! cargo test -p quire-engine --test r1e_chart_scan_gate 2>&1 | tail -4; then
    echo "✗ 正常態未全綠——先修正常態再談回塞鑑別"
    exit 1
fi

export R1E_CHART_GATE_BUGGY=1
echo "=== 刀 1 回塞態（R1E_CHART_GATE_BUGGY=1）：燈 2 必紅、其餘必綠 ==="
out=$(cargo test -p quire-engine --test r1e_chart_scan_gate 2>&1) || true
echo "$out" | tail -12

if echo "$out" | grep -q "r1e_lamp2_gate_path_reached_on_chartless_file ... FAILED"; then
    echo "✓ 燈 2 回塞態必紅——鑑別力坐實（撤掉守門後考卷立刻抓不到路徑）"
else
    echo "✗ 燈 2 回塞態未紅——考卷無鑑別力（守門可能根本沒被走到）"
    rc=1
fi

for lamp in r1e_lamp1_gated_state_isomorphs_reopen_both_sides \
            r1e_lamp3_chart_file_scans_and_still_emits \
            r1e_lamp4_gate_premises_hold_on_both_files; do
    if echo "$out" | grep -q "$lamp ... ok"; then
        echo "✓ $lamp 回塞態仍綠（正確性鎖與速度鎖正交）"
    else
        echo "✗ $lamp 回塞態紅＝回塞鎖踩到語意面（設計違規）"
        rc=1
    fi
done

exit $rc
