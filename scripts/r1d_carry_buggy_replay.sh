#!/usr/bin/env bash
# R1-d（刀 1／刀 2）BUGGY 回塞鑑別腳本——先紅後綠的機械證明隨貨。
#
# 口徑（比照 scripts/r1b_note_seed_buggy_replay.sh）：生產碼內建兩把回塞鎖，
# 各自把對應刀的闸门刷回「舊行為」——
#   R1D_SLOT_CARRY_BUGGY=1   ＝ 表格槽闸门恒等 false（每張表每輪重跑
#                              `layout_table`；實作點 core/layout/src/table.rs
#                              `TableLayout::same_layout_input`）。
#   R1D_BREAK_CARRY_BUGGY=1  ＝ 斷行快取播種閘門恒等不放行（每輪 `cache` 全
#                              `None`、15,934 段全重斷；實作點
#                              core/layout/src/lib.rs `break_carry_eligible`
#                              ＋ `seed_break_cache`）。
# 考卷（core/engine-api/tests/r1d_slot_carry.rs／r1d_break_carry.rs）在進程內
# **不設 env**（紀律，比照 `R1B_NOTE_SEED_BUGGY`／`R1B_PACK_CACHE_BUGGY`），
# 回塞態由本腳本在外部 export：各刀的「搬運路徑必達鎖」（燈 2）必紅，
# byte 級同形鎖（燈 1 全數）兩態都必綠——速度鎖與正確性鎖正交。
set -u
cd "$(dirname "$0")/.."
rc=0

echo "=== 刀 1 正常態：r1d_slot_carry 考卷預期全綠 ==="
if ! cargo test -p quire-engine --test r1d_slot_carry 2>&1 | tail -3; then
    echo "✗ 正常態未全綠——先修正常態再談回塞鑑別"
    exit 1
fi
export R1D_SLOT_CARRY_BUGGY=1
echo "=== 刀 1 回塞態（R1D_SLOT_CARRY_BUGGY=1）：燈 2 必紅 ==="
if cargo test -p quire-engine --test r1d_slot_carry 2>&1 | grep -q "lamp2_untouched_tables_take_the_carry_path ... FAILED"; then
    echo "✓ 刀 1 回塞鑑別通過（燈 2 點名槽位搬運增量 ==0）"
else
    echo "✗ 刀 1 回塞鑑別失敗：BUGGY 態燈 2 仍綠＝考卷無鑑別力"
    rc=1
fi
unset R1D_SLOT_CARRY_BUGGY || true

echo "=== 刀 2 正常態：r1d_break_carry 考卷預期全綠 ==="
if ! cargo test -p quire-engine --test r1d_break_carry 2>&1 | tail -3; then
    echo "✗ 正常態未全綠——先修正常態再談回塞鑑別"
    exit 1
fi
export R1D_BREAK_CARRY_BUGGY=1
echo "=== 刀 2 回塞態（R1D_BREAK_CARRY_BUGGY=1）：燈 2 必紅 ==="
if cargo test -p quire-engine --test r1d_break_carry 2>&1 | grep -q "lamp2_untouched_paragraphs_take_the_break_carry ... FAILED"; then
    echo "✓ 刀 2 回塞鑑別通過（燈 2 點名斷行搬運增量 ==0）"
else
    echo "✗ 刀 2 回塞鑑別失敗：BUGGY 態燈 2 仍綠＝考卷無鑑別力"
    rc=1
fi
unset R1D_BREAK_CARRY_BUGGY || true
exit $rc
