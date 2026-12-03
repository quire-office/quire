#!/usr/bin/env bash
# 分層鐵律：core 不得依賴 shells；shells/native 只准「直接」import engine。
# 用 cargo tree --depth 1 檢查直接依賴（engine 經由傳遞 core 是合法的）。
set -euo pipefail
cd "$(dirname "$0")/.."

# ODF-D1 起把 quire-odf 納入清單：本卡為 quire-odf 新增了對 quire-render-trait 的
# 依賴（顯示列表契約定義處），必須有閘門守它的依賴方向（render-trait 零 core 依賴，
# 屬合法向下邊；萬一日後有人從 odf 伸手拿 ooxml 內容模型或 shell，這裡咬紅）。
CORES="quire-ooxml quire-xlsx quire-pptx quire-layout quire-render-trait quire-crdt quire-engine quire-odf"
for c in $CORES; do
  tree_out="$(cargo tree -p "$c" --depth 1 -e normal)"
  if printf '%s\n' "$tree_out" | grep -E "quire-(web|cli)"; then
    echo "✗ 分層違規：core crate $c 直接依賴了 shell"; exit 1
  fi
done

# quire-render-trait 必須維持零 core/shell 依賴（契約層最底層）。
rt_tree="$(cargo tree -p quire-render-trait --depth 1 -e normal)"
if printf '%s\n' "$rt_tree" | tail -n +2 | grep -E "quire-"; then
  echo "✗ 分層違規：quire-render-trait 不得依賴任何 quire-* crate"; exit 1
fi

cli_tree="$(cargo tree -p quire-cli --depth 1 -e normal)"
if printf '%s\n' "$cli_tree" | grep -E "quire-(ooxml|xlsx|pptx|layout|render-trait|crdt)"; then
  echo "✗ 分層違規：quire-cli 直接 import 了 engine 以下的 core crate（只能經 quire-engine）"; exit 1
fi

web_tree="$(cargo tree -p quire-web --depth 1 -e normal)"
if printf '%s\n' "$web_tree" | grep -E "quire-(ooxml|xlsx|pptx|layout|render-trait|crdt)"; then
  echo "✗ 分層違規：quire-web 直接 import 了 engine 以下的 core crate"; exit 1
fi

collab_direct="$(cargo tree -p quire-web-collab --depth 1 -e normal)"
if printf '%s\n' "$collab_direct" | grep -E "quire-(ooxml|xlsx|pptx|layout|render-trait|crdt|odf)"; then
  echo "✗ 分層違規：quire-web-collab 直接 import 了 engine 以下的 core crate（只能經 quire-engine）"; exit 1
fi

# ---- Web-2 拆包鐵律：CRDT 只准活在協作分塊 ----
# 主 wasm 連「傳遞」依賴都不准出現 crdt（防 engine 預設帶上 collab feature）。
web_wasm_tree="$(cargo tree -p quire-web --target wasm32-unknown-unknown -e normal)"
if printf '%s\n' "$web_wasm_tree" | grep -qE "quire-crdt"; then
  echo "✗ 拆包違規：quire-web（主 wasm）依賴了 quire-crdt——CRDT 不進首包"; exit 1
fi
# 協作分塊必須真的帶上 crdt（防 feature 斷線造成「假分塊」：分塊存在但沒內容）。
collab_wasm_tree="$(cargo tree -p quire-web-collab --target wasm32-unknown-unknown -e normal)"
if ! printf '%s\n' "$collab_wasm_tree" | grep -qE "quire-crdt"; then
  echo "✗ 拆包違規：quire-web-collab 沒有依賴 quire-crdt——collab feature 斷線"; exit 1
fi
if printf '%s\n' "$collab_wasm_tree" | grep -qE "quire-pptx"; then
  echo "✗ 拆包違規：quire-web-collab 依賴了 quire-pptx——pptx 不進協作分塊"; exit 1
fi

# ---- X1/P0 拆包紀律：XLSX/PPTX 容器面只准經 engine 對應 feature 鏈入 ----
# 主 wasm（quire-web）連「傳遞」依賴都不准出現 quire-xlsx／quire-pptx（engine 預設不帶該
# feature；若有人加進 default features，這裡直接咬紅）。
if printf '%s\n' "$web_wasm_tree" | grep -qE "quire-xlsx"; then
  echo "✗ 拆包違規：quire-web（主 wasm）依賴了 quire-xlsx——xlsx 不進首包"; exit 1
fi
if printf '%s\n' "$web_wasm_tree" | grep -qE "quire-pptx"; then
  echo "✗ 拆包違規：quire-web（主 wasm）依賴了 quire-pptx——pptx 不進首包"; exit 1
fi
# ---- PPTX / XLSX 延遲分塊雙向隔離鐵律 ----
pptx_direct="$(cargo tree -p quire-web-pptx --depth 1 -e normal)"
if printf '%s\n' "$pptx_direct" | grep -E "quire-(ooxml|xlsx|pptx|layout|render-trait|crdt|odf)"; then
  echo "✗ 分層違規：quire-web-pptx 直接 import 了 engine 以下的 core crate（只能經 quire-engine）"; exit 1
fi
pptx_wasm_tree="$(cargo tree -p quire-web-pptx --target wasm32-unknown-unknown -e normal)"
if ! printf '%s\n' "$pptx_wasm_tree" | grep -qE "quire-pptx"; then
  echo "✗ 拆包違規：quire-web-pptx 沒有依賴 quire-pptx——pptx feature 斷線"; exit 1
fi
if printf '%s\n' "$pptx_wasm_tree" | grep -qE "quire-(xlsx|crdt)"; then
  echo "✗ 拆包違規：quire-web-pptx 混入了 quire-xlsx 或 quire-crdt"; exit 1
fi

xlsx_direct="$(cargo tree -p quire-web-xlsx --depth 1 -e normal)"
if printf '%s\n' "$xlsx_direct" | grep -E "quire-(ooxml|xlsx|pptx|layout|render-trait|crdt|odf)"; then
  echo "✗ 分層違規：quire-web-xlsx 直接 import 了 engine 以下的 core crate（只能經 quire-engine）"; exit 1
fi
xlsx_wasm_tree="$(cargo tree -p quire-web-xlsx --target wasm32-unknown-unknown -e normal)"
if ! printf '%s\n' "$xlsx_wasm_tree" | grep -qE "quire-xlsx"; then
  echo "✗ 拆包違規：quire-web-xlsx 沒有依賴 quire-xlsx——xlsx feature 斷線"; exit 1
fi
if printf '%s\n' "$xlsx_wasm_tree" | grep -qE "quire-(pptx|crdt)"; then
  echo "✗ 拆包違規：quire-web-xlsx 混入了 quire-pptx 或 quire-crdt"; exit 1
fi

echo "✓ 分層檢查通過（core↛shells；render-trait 零依賴；shells→engine 唯一入口；CRDT/PPTX/XLSX 各自獨立分塊不進首包）"
