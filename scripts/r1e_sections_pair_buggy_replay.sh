#!/usr/bin/env bash
# R1-e（刀 2）BUGGY 回塞鑑別腳本——先紅後綠的機械證明隨貨。
#
# 口徑（比照 scripts/r1e_chart_gate_buggy_replay.sh／r1d_note_carry_buggy_replay.sh）：
# 生產碼內建一把回塞鎖 `R1E_SECTIONS_PAIR_BUGGY=1`，把 R1-e 刀 2 的派生層 section
# 掃描**共用單趟 `Scan`** 刷回「兩趟全檔掃」＝刀 2 之前的舊行為（`derive()` 掃一次
# `read_sections_per_paragraph`、`build_hf_layer` 內部再掃一次
# `read_sections_header_footer`，bug65649 12.0MiB 實測 19.0–19.5ms×2＝其中一趟是
# 純重覆工）。考卷進程內不設 env——紀律，回塞態一律由本腳本在外部 export。
#
# 斷言（速度鎖與正確性鎖正交＝本庫 BUGGY 鎖紀律）：
#   燈 2（共用路徑必達鎖）回塞態**必紅**（共用臂被撤 ⇒ 共用增量恆 0、舊欄接手）；
#   燈 1（byte 級同形主鎖）＋燈 3（hf 必發射鎖）＋燈 4（共用 Scan 同值鎖）
#   兩態**都綠**。若回塞態燈 2 仍綠＝考卷無鑑別力（共用臂根本沒被走到卻假綠）；
#   若回塞態燈 1／3／4 紅＝回塞鎖踩到語意面（撤速度時順手改了行為）＝設計違規。
set -u
cd "$(dirname "$0")/.."
rc=0

echo "=== 刀 2 正常態：r1e_sections_pair_scan 考卷預期全綠（4/4）==="
if ! cargo test -p quire-engine --test r1e_sections_pair_scan 2>&1 | tail -4; then
    echo "✗ 正常態未全綠——先修正常態再談回塞鑑別"
    exit 1
fi

export R1E_SECTIONS_PAIR_BUGGY=1
echo "=== 刀 2 回塞態（R1E_SECTIONS_PAIR_BUGGY=1）：燈 2 必紅、其餘必綠 ==="
out=$(cargo test -p quire-engine --test r1e_sections_pair_scan 2>&1) || true
echo "$out" | tail -12

if echo "$out" | grep -q "r1e_lamp2_shared_scan_path_reached ... FAILED"; then
    echo "✓ 燈 2 回塞態必紅——鑑別力坐實（撤掉共用臂後考卷立刻抓不到路徑）"
else
    echo "✗ 燈 2 回塞態未紅——考卷無鑑別力（共用臂可能根本沒被走到）"
    rc=1
fi

for lamp in r1e_lamp1_shared_scan_state_isomorphs_reopen_both_sides \
            r1e_lamp3_hf_layer_still_emits_via_shared_scan \
            r1e_lamp4_pair_equals_legacy_readers_byte_for_byte; do
    if echo "$out" | grep -q "$lamp ... ok"; then
        echo "✓ $lamp 回塞態仍綠（正確性鎖與速度鎖正交）"
    else
        echo "✗ $lamp 回塞態紅＝回塞鎖踩到語意面（設計違規）"
        rc=1
    fi
done

exit $rc
