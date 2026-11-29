#!/usr/bin/env bash
# t_960ab0f8 BUGGY 回塞鑑別腳本——先紅後綠的機械證明隨貨。
#
# 口徑（比照 scripts/insert_text_structural_buggy_replay.sh／
# r1f_insert_break_buggy_replay.sh／r1b_note_seed_buggy_replay.sh）：
# 生產碼內建一把回塞鎖 `DELETE_RANGE_STRUCTURAL_BUGGY=1`
# （core/engine-api/src/mutation.rs::delete_range_structural_buggy），把 `DeleteRange`
# 臂**同段局部刪除**兩個分支（`replace_span` 命中與 else 整段重建）的 `structural`
# 退回修前的 `false` ⇒ 刪除只走增量回填臂（只串 `<w:t>`＋整段塞進 `runs[0]`、其餘清空），
# 逐字復刻「編輯態整段融成一整條 run（tab 停止位與 run 邊界遺失）vs 存檔重開態正確分列」
# 缺陷形態。跨段刪除分支不在本鎖射程（修前修後皆 true）。
#
# 斷言：
#   燈 1／燈 2（`r1g_delete_range_structural`，兩分支各自的 byte 級同形鎖）回塞態
#     **必紅**——它們鎖的就是「編輯態 ≡ 存檔重開態」，旗標退回 false 必炸在第 1 頁。
#     兩盞都要紅：只紅一盞＝本鎖漏了那條分支（半套修復）。
#   燈 3（派生觸發雙態自證鎖）兩態都綠——它自持 `EnvFlag` set／逐字還原，外部 export
#     不該把它打紅；它紅＝本鎖踩到了 structural 之外的東西。
#   燈 4（回塞鑑別＋無損邊界）兩態都綠（同理，雙態自證）。
#   若回塞態燈 1／燈 2 仍綠＝考卷無鑑別力（同形只是因為兩邊都沒跑）。
#
# 與本卡其餘鎖的正交性：本腳本**不設** `INSERT_TEXT_STRUCTURAL_BUGGY`／
# `INSERT_BREAK_STRUCTURAL_BUGGY`／`R1D_NOTE_CARRY_BUGGY`——那些鎖的回塞鑑別由
# 各自的 scripts/*.sh 負責（速度鎖與語意鎖正交，比照 t_5b3ede03 紀律）。
set -u
cd "$(dirname "$0")/.."
rc=0

echo "=== 正常態：r1g_delete_range_structural 全盞綠（4/4）==="
if ! cargo test -p quire-engine --test r1g_delete_range_structural -- --test-threads=1 2>&1 | tail -3; then
    echo "✗ 正常態未全綠——先修正常態再談回塞鑑別"
    exit 1
fi

export DELETE_RANGE_STRUCTURAL_BUGGY=1
echo "=== 回塞態（DELETE_RANGE_STRUCTURAL_BUGGY=1）：燈 1＋燈 2 必紅 ==="
out=$(cargo test -p quire-engine --test r1g_delete_range_structural -- --test-threads=1 2>&1)
echo "$out" | grep -E "^test |test result" || true

for lamp in lamp1_replace_span_delete_isomorphic_to_reopen \
            lamp2_whole_para_rebuild_delete_isomorphic_to_reopen; do
    if echo "$out" | grep -q "$lamp ... FAILED"; then
        echo "✓ 回塞鑑別通過：$lamp 點名編輯態與重開態分歧"
    else
        echo "✗ 回塞鑑別失敗：BUGGY 態 $lamp 仍綠＝考卷無鑑別力（修的是別處？或本鎖漏了這條分支？）"
        rc=1
    fi
done

# 燈 3／燈 4 是雙態自證鎖，回塞態也必須綠；它們紅＝本鎖的 false 退回沒有機械復刻
# 修前世界（或回塞鎖踩到了別的臂／別的語意面）。
for lamp in lamp3_delete_reaches_the_derived_layer_both_branches \
            lamp4_buggy_replay_restores_the_divergence; do
    if echo "$out" | grep -q "$lamp ... FAILED"; then
        echo "✗ 回塞鎖踩到語意面：$lamp（雙態自證鎖）在回塞態出現紅燈——本鎖只該動 structural 旗標"
        rc=1
    else
        echo "✓ $lamp 兩態自證綠（正常 relayout≥1／回塞＝0，且無損邊界兩態同守）"
    fi
done
unset DELETE_RANGE_STRUCTURAL_BUGGY || true

echo "=== 正交性自證：t_5b3ede03 的先例考卷不受本卡牽動（兩態綠）==="
for t in r1d_note_carry r1f_insert_break_structural r1b_note_seed; do
    if cargo test -p quire-engine --test "$t" -- --test-threads=1 2>&1 | grep -q "test result: ok"; then
        echo "✓ $t 綠"
    else
        echo "✗ $t 在本卡投藥後爆紅——本卡預扫黑名單是零命中，紅了必須如實上報而非偷改別卡口徑"
        rc=1
    fi
done

exit $rc
