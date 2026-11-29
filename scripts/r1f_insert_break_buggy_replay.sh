#!/usr/bin/env bash
# t_8f027c1b（InsertBreak structural）BUGGY 回塞鑑別腳本——先紅後綠的機械證明隨貨。
#
# 口徑（比照 scripts/r1d_carry_buggy_replay.sh／r1a_redo_buggy_replay.sh）：
# 生產碼內建一把回塞鎖——
#   INSERT_BREAK_STRUCTURAL_BUGGY=1 ＝ `Mutation::InsertBreak` 臂的 `structural`
#                              退回修前的 `false`（實作點
#                              core/engine-api/src/mutation.rs
#                              `insert_break_structural_buggy`），插斷點不觸
#                              `rebuild_derived()` ⇒ 編輯態與存檔重開態分歧。
# 考卷（core/engine-api/tests/r1f_insert_break_structural.rs）的燈 5 是**雙態自證**
# 燈（正常態三軸綠＋回塞態三軸紅），故在外部回塞態下仍綠；紅由燈 1／燈 2／燈 3
# 承接（比照 `R1_REDO_BUGGY` 口徑），本腳本另以**外部 env** 驅動一次全卷，機械重現
# 「修前世界必紅」：回塞態燈 1／燈 2／燈 3 必紅，燈 4（打字臂派生觸發鎖，雙態自證）
# 與燈 5（雙態自證）兩態皆綠。
# t_5b3ede03 記帳：燈 4 原名 `lamp4_insert_text_stays_on_the_incremental_arm`
# （t_8f027c1b 的反向鎖），該卡把 `InsertText` 也標 structural=true 後反向鎖口徑
# 反轉，遂改名 `lamp4_insert_text_reaches_the_derived_layer` 並改雙態自證；本腳本
# 的 grep 目標同步更新（原名已被本腳本誤染成假紅，實測 R1F_REPLAY_EXIT=1）。
set -u
cd "$(dirname "$0")/.."
rc=0

echo "=== 正常態：r1f_insert_break_structural 考卷預期全綠（五盞）==="
if ! cargo test -p quire-engine --test r1f_insert_break_structural 2>&1 | grep -q "test result: ok. 5 passed"; then
    echo "✗ 正常態未全綠——先修正常態再談回塞鑑別"
    exit 1
fi
echo "✓ 正常態 5/5 綠"

export INSERT_BREAK_STRUCTURAL_BUGGY=1
echo "=== 回塞態（INSERT_BREAK_STRUCTURAL_BUGGY=1）：主鎖三盞必紅 ==="
out=$(cargo test -p quire-engine --test r1f_insert_break_structural 2>&1)
echo "$out" | tail -12
red_count=$(echo "$out" | grep -c '\.\.\. FAILED')
echo "回塞態紅燈數：$red_count"
if echo "$out" | grep -q "lamp1_page_break_editing_state_matches_reopen \.\.\. FAILED"; then
    echo "✓ 燈 1（頁數分歧主鎖）回塞必紅（190 vs 191）"
else
    echo "✗ 燈 1 回塞仍綠＝考卷無鑑別力"
    rc=1
fi
for lamp in lamp2_column_tab_linewrapping_isomorphic lamp3_soft_break_reaches_the_derived_layer; do
    if echo "$out" | grep -q "$lamp \.\.\. FAILED"; then
        echo "✓ $lamp 回塞必紅"
    else
        echo "✗ $lamp 回塞仍綠＝考卷無鑑別力"
        rc=1
    fi
done
if echo "$out" | grep -q "lamp4_insert_text_reaches_the_derived_layer \.\.\. ok"; then
    echo "✓ 燈 4（打字臂派生觸發鎖，雙態自證）回塞態仍綠（本鎖動 InsertBreak，不該牽動打字臂）"
else
    echo "✗ 燈 4 回塞態翻紅＝打字臂鎖被 InsertBreak 回塞鎖誤染（異常）"
    rc=1
fi
unset INSERT_BREAK_STRUCTURAL_BUGGY || true
exit $rc
