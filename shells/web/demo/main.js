// Quire web 殼啟動器（Web-2）：wasm 流式載入 + 首包/延遲分塊。
//
// 拆包契約：
//   1) 主 wasm（quire_web_bg.wasm）＝ 首包：解析/版面/顯示列表，**不含** CRDT。
//   2) 協作分塊（quire_web_collab_bg.wasm）＝ 延遲載入：只有使用者開啟
//      協作時才 dynamic import（見 enableCollab），CRDT 程式碼物理上不在首包。
//   3) 載入走 WebAssembly.instantiateStreaming（fetch Response 直接餵給 glue），
//      同時用 ReadableStream tee 回報下載進度——下載與編譯重疊，不等整包落地。
// 渲染器 = Canvas2D 顯示列表直繪；未來換 WebGPU。
// Web-1：真實 IME 編輯路徑已落地——隱形 contenteditable 錨點（#ime）＋
// caret 契約（caret_rect/caret_at 經引擎 shaping 度量），見下方「IME 錨點」段。
import init, { WasmEngine, WasmOdtView } from "../pkg/quire_web.js";

// 顯示寬（px）。pt→px 縮放按「此頁實際寬」（dl.width_pt，Phase0-2b 起逐頁如實
// 來自 sectPr）換算，不再假設全文件 A4 595。
const DISPLAY_W_PX = 850;
let scale = DISPLAY_W_PX / 595; // render() 按每頁寬重算
const MAIN_WASM_URL = new URL("../pkg/quire_web_bg.wasm", import.meta.url);
const canvas = document.getElementById("page");
const ctx = canvas.getContext("2d");
const statusEl = document.getElementById("status");
const imeEl = document.getElementById("ime");
const caretEl = document.getElementById("caret");
const compEl = document.getElementById("composited");
let engine = null;
// ODF-D2：ODT 走 `WasmOdtView`（唯讀）。本旗標只決定「編輯面入口是否放行」，
// 繪圖碼（render 的顯示列表直繪）一條線共用——同 schema 因此同程式碼。
let readOnly = false;
let page = 0;

function fmtKB(n) {
  return `${(n / 1024).toFixed(1)} KB`;
}

// ---- 首包：流式載入（下載即編譯，進度可見） ----
async function loadMainChunk() {
  const t0 = performance.now();
  const res = await fetch(MAIN_WASM_URL);
  if (!res.ok) throw new Error(`wasm 下載失敗 ${res.status}`);
  const total = Number(res.headers.get("Content-Length")) || 0;
  let received = 0;
  const [a, b] = res.body.tee();
  const progress = (async () => {
    const reader = a.getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      received += value.byteLength;
      const pct = total ? ` ${(received / total) * 100 | 0}%` : "";
      statusEl.textContent = `首包 wasm 下載中 ${fmtKB(received)}${total ? ` / ${fmtKB(total)}` : ""}${pct}`;
    }
  })();
  // 把「另一半」Response 交給 glue：Content-Type=application/wasm 時
  // wasm-bindgen 內部走 instantiateStreaming——邊下載邊編譯。
  const mod = new Response(b, { headers: res.headers });
  await init({ module_or_path: mod });
  await progress;
  const ms = Math.round(performance.now() - t0);
  statusEl.textContent =
    `首包就緒：${fmtKB(received)}（wasm 流式編譯，${ms}ms）；協作分塊未載入——開啟協作才會下載`;
}

// ---- 延遲分塊：協作（CRDT）----
let collab = null; // { glue, A, B, chunkKb, ms }
let collabPromise = null;
function enableCollab() {
  if (collab) return Promise.resolve(collab);
  if (collabPromise) return collabPromise;
  collabPromise = (async () => {
    const t0 = performance.now();
    statusEl.textContent = "協作分塊下載中…";
    // 動態 import：vite 自動 code-split，主 bundle 不含此模組。
    const mod = await import("../../web-collab/pkg/quire_web_collab.js");
    const url = new URL(
      "../../web-collab/pkg/quire_web_collab_bg.wasm",
      import.meta.url,
    );
    const res = await fetch(url);
    if (!res.ok) throw new Error(`協作 wasm 下載失敗 ${res.status}`);
    const bytes = new Uint8Array(await res.arrayBuffer());
    await mod.default({ module_or_path: bytes });
    collab = {
      glue: mod,
      A: new mod.WasmCollab(1),
      B: new mod.WasmCollab(2),
      chunkKb: fmtKB(bytes.byteLength),
      ms: Math.round(performance.now() - t0),
    };
    statusEl.textContent =
      `協作分塊就緒：${collab.chunkKb}（${collab.ms}ms，含 CRDT——首包沒有這段程式碼）`;
    document.getElementById("peers").hidden = false;
    return collab;
  })().catch((err) => {
    collabPromise = null;
    throw err;
  });
  return collabPromise;
}

// 把分塊回傳的操作落地到主引擎（JS 橋：跨 wasm 邊界只有 JSON）。
function applyLanded(opsJson) {
  for (const raw of opsJson) {
    const op = JSON.parse(raw);
    if (op.ReplaceRunText && engine) {
      const { para, text } = op.ReplaceRunText;
      // 骨架：run 級尚未穿透編輯面，先落地到段落級（主引擎契約）。
      engine.replace_paragraph_text(para, text);
    }
  }
  render();
}

// ---- demo UI ----
await loadMainChunk();

// 測試掛鉤（Playwright IME 注入測試讀取；也是除錯可見狀態）。
window.__ime = {
  get caret() { return { ...caret }; },
  get focused() { return document.activeElement === imeEl; },
  get composing() { return composing; },
  engine: () => engine,
};

// ---- ODF-D2：最小入口分派（卡 t_89c4a196）----
// docx→`WasmEngine`（可編輯）、odt→`WasmOdtView`（唯讀顯示）。除此之外**零改動**：
// `render()` 的顯示列表直繪、縮放、翻頁、狀態列對兩種檔型是同一段程式碼
// （同 schema 的直接結果）。唯讀旗標只關掉「編輯面入口」（caret/鍵入/貼上）——
// `WasmOdtView` 不暴露編輯契約（ODT 線無編輯面，D1 解剖報告 §5），不是藏功能。
const isOdt = (name) => /\.odt$/i.test(name || "");

const MAX_UPLOAD_BYTES = 64 * 1024 * 1024;

document.getElementById("file").addEventListener("change", async (e) => {
  const file = e.target.files && e.target.files[0];
  if (!file) return;
  if (file.size > MAX_UPLOAD_BYTES) {
    statusEl.textContent = `檔案過大（${fmtKB(file.size)}），上限為 64 MB`;
    return;
  }
  const buf = new Uint8Array(await file.arrayBuffer());
  if (engine) {
    engine.free();
    engine = null;
  }
  imageCache.clear();
  try {
    if (isOdt(file.name)) {
      // 開檔失敗（加密／破損／非 ODT）由 wasm 邊 throw；訊息＝Rust 側 Err 原文。
      engine = new WasmOdtView(buf);
      readOnly = true;
    } else {
      engine = new WasmEngine(buf);
      readOnly = false;
    }
  } catch (err) {
    engine = null;
    statusEl.textContent = `開檔失敗：${err}`;
    return;
  }
  page = 0;
  caret = { para: 0, cp: 0 };
  resetAnchor();
  render();
  if (!readOnly) imeEl.focus({ preventScroll: true }); // 開檔後焦點給隱形錨點，可直接打字
});
document.getElementById("prev").onclick = () => { if (page > 0) { page--; render(); } };
document.getElementById("next").onclick = () => { if (engine && page + 1 < engine.page_count()) { page++; render(); } };
document.getElementById("collab").onclick = () => {
  enableCollab().catch((e) => (statusEl.textContent = `協作分塊載入失敗：${e}`));
};

// 模擬兩個協作者（A 提交 → 廣播 → B 合併後落地重繪主文件；反向同理）。
for (const side of ["A", "B"]) {
  document.getElementById(`send${side}`).onclick = async () => {
    if (readOnly) {
      statusEl.textContent = "唯讀文件無法套用協作編輯";
      return;
    }
    const c = await enableCollab();
    const text = document.getElementById(`input${side}`).value;
    const para = Number(document.getElementById(`para${side}`).value) || 0;
    const local = side === "A" ? c.A : c.B;
    const remote = side === "A" ? c.B : c.A;
    const msg = local.commit_local(para, 0, text);
    const landed = remote.apply_remote(msg);
    applyLanded(landed.length ? landed : [JSON.stringify({ ReplaceRunText: { para, run: 0, text } })]);
    logPeer(side, para, text, msg, landed.length);
  };
}

function logPeer(side, para, text, msg, landedCount) {
  const el = document.getElementById("peerlog");
  const line = document.createElement("div");
  line.textContent = `${side} → p${para}「${text}」廣播 ${msg.slice(0, 72)}… 落地 ${landedCount} op`;
  el.prepend(line);
  while (el.childElementCount > 6) el.lastChild.remove();
}

// ---------------- ★Web-1：IME 隱形 contenteditable 錨點 ----------------
// 契約（canvas 是顯示端、contenteditable 是輸入端，兩端靠引擎 caret 換算）：
//   caret = { para, cp }，cp 以**碼點**計（emoji 等 surrogate pair 不拆半）。
//   定位：engine.caret_rect_json → 把隱形 #ime 移到該處，真實 IME 候選窗才跟隨。
//   輸入：#ime 收 compositionstart/update/end 與 beforeinput（含直接鍵入/貼上），
//         commit 經 engine.insert_text_at_caret 進引擎，再重繪。
//   點擊：canvas click → engine.caret_at_json 反查 caret（顯示→輸入反向契約）。
let caret = { para: 0, cp: 0 };
let composing = false;

// 碼點數（Array.from 按 code point 迭代，UTF-16 length 會把 emoji 算成 2）。
const cps = (s) => Array.from(s).length;

function placeAnchor() {
  if (!engine) return;
  // ODF-D2：唯讀檔型（ODT）無 caret 契約——不畫插入點、不給隱形錨點定位。
  if (readOnly) {
    caretEl.style.display = "none";
    imeEl.style.display = "none";
    return;
  }
  const raw = engine.caret_rect_json(caret.para, caret.cp);
  if (!raw) {
    caretEl.style.display = "none";
    imeEl.style.display = "none";
    return;
  }
  const r = JSON.parse(raw);
  // caret 不在目前顯示頁：隱藏但保留 focus 能力（翻頁後自動回來）。
  const visible = r.page === page;
  const x = r.x_pt * scale;
  const y = r.y_pt * scale;
  imeEl.style.display = "block";
  imeEl.style.left = `${x}px`;
  imeEl.style.top = `${y}px`;
  caretEl.style.display = visible ? "block" : "none";
  caretEl.style.left = `${x}px`;
  caretEl.style.top = `${y}px`;
  caretEl.style.height = `${r.height_pt * scale}px`;
}

// commit 一段文字進引擎（IME 確認、直接鍵入、貼上共用同一條路）。
function commitText(text) {
  if (!engine || !text || readOnly) return; // 唯讀：編輯面入口直接吞掉
  engine.insert_text_at_caret(caret.para, caret.cp, text);
  caret = { para: caret.para, cp: caret.cp + cps(text) };
  resetAnchor();
  render();
}

function resetAnchor() {
  imeEl.textContent = "";
  compEl.style.display = "none";
  composing = false;
}

imeEl.addEventListener("compositionstart", () => {
  composing = true;
  compEl.style.display = "block";
});
imeEl.addEventListener("compositionupdate", (e) => {
  // 合成中的候選文字疊畫在 caret 上（canvas 不會顯示 contenteditable 的內容）。
  const raw = engine && engine.caret_rect_json(caret.para, caret.cp);
  if (raw) {
    const r = JSON.parse(raw);
    compEl.style.left = `${r.x_pt * scale}px`;
    compEl.style.top = `${r.y_pt * scale}px`;
    compEl.style.font = `${r.height_pt * scale}px "Noto Sans TC", sans-serif`;
  }
  compEl.textContent = e.data || "";
});
imeEl.addEventListener("compositionend", (e) => {
  commitText(e.data || "");
  resetAnchor();
});
// U4N 回塞鎖（卡 t_d900332c，比照 k21/g1 口徑的 JS 版）：瀏覽器端本無 `process`
// ——正常瀏覽器此式恆假，零行為擾動；回塞態由探針經 addInitScript 注入
// `window.process = { env: { U4N_ENTER_SPLIT_BUGGY: "1" } }` 驅動，把 Enter／
// Shift+Enter 打回修前缺陷態（commitText("\n") 段內字面換行、段數不增）。
// 判別一律在**事件時**求值（不在模組層快取成常數）：模組層快照會在注入生效前
// 定值，注入時點一旦早於模組求值就會鎖咬不住——求值延後到按鍵當下才可靠。
const u4EnterBuggy = () =>
  typeof process !== "undefined" && process.env != null &&
  process.env.U4N_ENTER_SPLIT_BUGGY != null;

// ---------------- U4N（卡 t_d900332c）：Enter 分段接正產線 SplitParagraph ----------------
// 缺陷實錄（t_f073cd6c 取證，docs/word-ui-u4m-shell-enter-evidence.json）：
// insertParagraph 曾走 commitText("\n") → insert_text_at_caret 段內插字面換行
// ⇒ 段數永不增——用戶「無法任意按 Enter 創建新段落」的真根因（殼層，非引擎）。
// 修復後分派（兩種語意、兩條路徑，不得混用）：
//   Enter（insertParagraph）       → Mutation::SplitParagraph（M1.3，段數 +1，
//                                    caret 落引擎 caret_after＝{para+1, cp:0}）。
//   Shift+Enter（insertLineBreak） → Mutation::InsertBreak LineWrapping（段內
//                                    `<w:br/>` 軟換行，段數不變——軟換行是「斷點」
//                                    不是「新段」，與 Word 語意同；存檔後重開
//                                    仍是同段兩行，非兩段）。
// 引擎拒絕（如表格格內——M1.3／M1.5 只收正文 Body）時誠實顯示於狀態列、文件零
// 變動；**絕不回退** commitText("\n") 假裝成功——那正是本卡要收斂的字面路徑。
// 表格內分段支援屬引擎側另案（禁改 core/，本殼不越界湊燈）。
function applyEnterMutation(mutation) {
  if (!engine || readOnly) return false;
  const res = JSON.parse(engine.apply_mutation_json(JSON.stringify(mutation)));
  if (!res.ok) {
    statusEl.textContent = `分段未套用（引擎拒絕）：${res.error}`;
    return false;
  }
  const after = res.outcome && res.outcome.caret_after;
  if (after) caret = { para: after.para, cp: after.cp }; // 落點以引擎回讀真值為準
  resetAnchor();
  render();
  return true;
}

function splitParagraphAtCaret() {
  return applyEnterMutation({
    SplitParagraph: { target: "Body", pos: { para: caret.para, cp: caret.cp } },
  });
}

function insertSoftBreakAtCaret() {
  return applyEnterMutation({
    InsertBreak: { target: "Body", pos: { para: caret.para, cp: caret.cp },
                   kind: "LineWrapping" },
  });
}

// 非合成輸入（英文數直接鍵入、貼上、退格）：beforeinput 比 input 更早且帶 inputType。
imeEl.addEventListener("beforeinput", (e) => {
  if (composing || e.isComposing) return; // 合成中由 compositionend 處理
  if (readOnly) { e.preventDefault(); return; } // 唯讀檔型：一律不放行（ODF-D2）
  switch (e.inputType) {
    case "insertText":
    case "insertFromPaste":
      e.preventDefault();
      commitText(e.data ?? "");
      break;
    case "insertLineBreak":
      e.preventDefault();
      // 回塞態（U4N_ENTER_SPLIT_BUGGY）：修前 Shift+Enter＝commitText("") 靜默
      // 無操作——軟換行連斷點都沒進文件（字面路徑收斂的姊妹缺陷）。
      if (u4EnterBuggy()) { commitText(e.data ?? ""); break; }
      insertSoftBreakAtCaret();
      break;
    case "insertParagraph":
      e.preventDefault();
      // 回塞態：修前缺陷原樣——段內插字面 \n、段數不增（探針反相斷言的靶）。
      if (u4EnterBuggy()) { commitText("\n"); break; }
      splitParagraphAtCaret();
      break;
    case "deleteContentBackward":
      e.preventDefault();
      backspace();
      break;
    case "deleteContentForward":
      e.preventDefault();
      deleteForward();
      break;
    default:
      e.preventDefault(); // 其餘一律不讓 contenteditable 自行改動
  }
});

function deleteForward() {
  if (!engine || readOnly) return;
  const text = engine.paragraph_text(caret.para) || "";
  const chars = Array.from(text);
  if (caret.cp >= chars.length) return;
  const next = chars.slice(0, caret.cp).concat(chars.slice(caret.cp + 1)).join("");
  engine.replace_paragraph_text(caret.para, next);
  render();
}

function backspace() {
  if (!engine || readOnly) return;
  const text = engine.paragraph_text(caret.para) || "";
  if (caret.cp === 0) {
    // 段首再退：合併到前段尾（骨架：只移 caret，實作段落合併屬後續卡）。
    if (caret.para > 0) {
      caret = { para: caret.para - 1, cp: cps(engine.paragraph_text(caret.para - 1) || "") };
      placeAnchor();
    }
    return;
  }
  const chars = Array.from(text);
  const next = chars.slice(0, caret.cp - 1).concat(chars.slice(caret.cp)).join("");
  engine.replace_paragraph_text(caret.para, next);
  caret = { para: caret.para, cp: caret.cp - 1 };
  render();
}

// 顯示端 → 輸入端：點 canvas 換算 caret，並把焦點交給隱形錨點。
// preventDefault：不放 browser 把選點移到 canvas（那會讓錨點失焦、IME 斷鏈）。
canvas.addEventListener("mousedown", (e) => {
  if (!engine) return;
  // ODF-D2：唯讀檔型無 caret 反查契約（`caret_at_json` 是 WasmEngine exclusive）——
  // 直接不放行，否則呼叫不存在的方法會 TypeError。
  if (readOnly) { e.preventDefault(); return; }
  e.preventDefault();
  const rect = canvas.getBoundingClientRect();
  const xPt = ((e.clientX - rect.left) * (canvas.width / rect.width)) / scale;
  const yPt = ((e.clientY - rect.top) * (canvas.height / rect.height)) / scale;
  const raw = engine.caret_at_json(page, xPt, yPt);
  if (!raw) return;
  caret = JSON.parse(raw);
  imeEl.focus({ preventScroll: true });
  placeAnchor();
});

// 方向鍵：由 caret 契約自行推進（focus 在隱形錨點上，不靠原生選取）。
imeEl.addEventListener("keydown", (e) => {
  if (!engine || readOnly || composing || e.isComposing) return;
  const text = engine.paragraph_text(caret.para) || "";
  const total = cps(text);
  const move = (d) => {
    e.preventDefault();
    caret = { para: caret.para, cp: Math.max(0, Math.min(total, caret.cp + d)) };
    placeAnchor();
  };
  if (e.key === "ArrowLeft") move(-1);
  else if (e.key === "ArrowRight") move(1);
  else if (e.key === "Home") { caret = { para: caret.para, cp: 0 }; e.preventDefault(); placeAnchor(); }
  else if (e.key === "End") { caret = { para: caret.para, cp: total }; e.preventDefault(); placeAnchor(); }
});

// ---- Phase0-6：背景重排排程（軟分頁尾段在瀏覽器空檔續排） ----
// 契約：engine.reflow_step_json() → {"settled":bool,"events":[...]}；
// settled=false 就繼續排。每步是一頁粒度的有界工作（預算 shell 側決定），
// 主執行緒空檔才跑 → 打字路徑永不被尾段重排堵住（輸入延遲閘門的另一半）。
let reflowScheduled = false;
function scheduleIdleReflow() {
  if (reflowScheduled || !engine || engine.is_settled()) return;
  reflowScheduled = true;
  const idle =
    window.requestIdleCallback || ((fn) => setTimeout(() => fn({ timeRemaining: () => 4 }), 4));
  idle(() => {
    reflowScheduled = false;
    if (!engine) return;
    try {
      engine.reflow_step_json();
    } catch (e) {
      console.error("reflow_step_json 解析失敗", e);
      return;
    }
    render(); // 頁數/錨點要跟著更新；未定案則 render() 再排下一輪
  });
}

const ALLOWED_IMAGE_MIMES = new Set([
  "image/png",
  "image/jpeg",
  "image/gif",
  "image/webp",
]);
const MAX_IMAGE_CACHE_ENTRIES = 128;
const imageCache = new Map(); // dataUri -> HTMLImageElement
// 第二意見審查 MEDIUM：單頁圖片數 > MAX_IMAGE_CACHE_ENTRIES 時，FIFO 淘汰会把
// 「本頁正在画的圖」踢出快取 → 該圖 onload 又觸發全量 render() → 未命中再建
// 新 Image 又踢掉別人 → 無限重繪迴圈（分頁卡死＋記憶體抖動）。三道槓桿：
//   1. 命中即 touch（delete+set 轉 MRU）⇒ 本頁反覆取用的圖永遠排在隊尾，
//      淘汰落在「已翻走的頁」的圖上，正常瀏覽不再誤殺當前頁圖片。
//   2. onload 守衛：只有「仍是該 dataUri 目前快取者」的 Image 載入完成才重繪
//      ⇒ 已被淘汰／已被換檔的殭屍 Image 不再發起 render()（斷死迴圈的根）。
//   3. 多圖同時載入以單一根 requestAnimationFrame 合併 ⇒ 一幀最多重繪一次。
let imageRenderPending = false;
function scheduleRenderOnImageLoad() {
  if (imageRenderPending) return;
  imageRenderPending = true;
  requestAnimationFrame(() => {
    imageRenderPending = false;
    if (engine) render();
  });
}

function getCachedImage(mime, dataB64) {
  const normMime = typeof mime === "string" ? mime.trim().toLowerCase() : "";
  if (!ALLOWED_IMAGE_MIMES.has(normMime) || !dataB64 || typeof dataB64 !== "string") {
    return null;
  }
  const dataUri = `data:${normMime};base64,${dataB64}`;
  const cached = imageCache.get(dataUri);
  if (cached) {
    imageCache.delete(dataUri); // MRU：命中即搬到隊尾
    imageCache.set(dataUri, cached);
    return cached;
  }
  if (imageCache.size >= MAX_IMAGE_CACHE_ENTRIES) {
    imageCache.delete(imageCache.keys().next().value);
  }
  const img = new Image();
  img.onload = () => {
    img.onload = null;
    // 守衛：載入完成時若自己已不是該 dataUri 的快取者（被淘汰／已換檔），
    // 這次載入對畫面沒有任何意義，不得再觸發 render()。
    if (imageCache.get(dataUri) !== img) return;
    scheduleRenderOnImageLoad();
  };
  img.onerror = () => {
    img.onload = null;
    img.onerror = null;
  };
  img.src = dataUri;
  imageCache.set(dataUri, img);
  return img;
}

// 將 0xAARRGGBB 無號 32 位元色值換算為 Canvas2D 的 rgba() 字串。
function argbToCss(argb = 0xff000000) {
  const u = argb >>> 0;
  const a = ((u >>> 24) & 0xff) / 255;
  const r = (u >>> 16) & 0xff;
  const g = (u >>> 8) & 0xff;
  const b = u & 0xff;
  return `rgba(${r}, ${g}, ${b}, ${a.toFixed(3)})`;
}

function render() {
  if (!engine) return;
  // Phase0-6 背景重排排程（shell 側）：預設全速模式 is_settled() 恆真，這行
  // 零成本；一旦 shell 開了 set_sync_budget(Some(n))（長檔打字保 8ms 輸入延遲），
  // 未定案尾段就在瀏覽器空檔（requestIdleCallback）逐步補排，補完重繪當前頁。
  if (!engine.is_settled()) scheduleIdleReflow();
  page = Math.min(page, Math.max(0, engine.page_count() - 1));
  const dl = JSON.parse(engine.page_display_list_json(page));
  // 逐頁跟隨實際頁面幾何（sectPr）：縮放、畫布尺寸都以 dl.width_pt/height_pt 為準。
  scale = DISPLAY_W_PX / (dl.width_pt || 595);
  canvas.width = Math.round(dl.width_pt * scale);
  canvas.height = Math.round(dl.height_pt * scale);
  ctx.fillStyle = "#fff";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  for (const item of dl.items) {
    if (item.Rect) {
      const r = item.Rect;
      ctx.fillStyle = argbToCss(r.fill_argb ?? 0xff000000);
      ctx.fillRect(r.x * scale, r.y * scale, r.w * scale, r.h * scale);
      continue;
    }
    if (item.Rule) {
      const ln = item.Rule;
      ctx.save();
      ctx.strokeStyle = argbToCss(ln.color_argb ?? 0xff000000);
      ctx.lineWidth = Math.max(0.5, (ln.width_pt || 0.5) * scale);
      if (ln.dash) {
        const segs = String(ln.dash)
          .trim()
          .split(/[\s,]+/)
          .map((v) => Number(v) * scale)
          .filter((v) => Number.isFinite(v) && v > 0);
        ctx.setLineDash(segs);
      } else {
        ctx.setLineDash([]);
      }
      ctx.beginPath();
      ctx.moveTo(ln.x1 * scale, ln.y1 * scale);
      ctx.lineTo(ln.x2 * scale, ln.y2 * scale);
      ctx.stroke();
      ctx.restore();
      continue;
    }
    if (item.Image) {
      const im = item.Image;
      const img = getCachedImage(im.mime, im.data_b64);
      const x = im.x * scale;
      const y = im.y * scale;
      const w = im.w * scale;
      const h = im.h * scale;
      if (img && img.complete && img.naturalWidth > 0) {
        ctx.drawImage(img, x, y, w, h);
      } else {
        ctx.save();
        ctx.fillStyle = "#f0f0f0";
        ctx.fillRect(x, y, w, h);
        ctx.strokeStyle = "#cccccc";
        ctx.lineWidth = Math.max(0.5, 0.5 * scale);
        ctx.strokeRect(x, y, w, h);
        ctx.restore();
      }
      continue;
    }
    if (!item.Text) continue;
    const t = item.Text;
    const flags = t.flags || 0;
    const italic = flags & 2 ? "italic " : "";
    const bold = flags & 1 ? "bold " : "";
    const px = t.size_pt * scale;
    ctx.font = `${italic}${bold}${px}px "Noto Sans TC", "Microsoft JhengHei", sans-serif`;
    const colorCss = argbToCss(t.color_argb ?? 0xff000000);
    ctx.fillStyle = colorCss;
    const x = t.x * scale;
    const baselineY = (t.y + t.size_pt) * scale;
    ctx.fillText(t.text, x, baselineY);
    // Canvas2D 無 text-decoration：底線（FLAG_UNDERLINE=4）與刪除線（FLAG_STRIKE=8）用 measureText 寬度手動畫線。
    if (flags & (4 | 8)) {
      const w = ctx.measureText(t.text).width;
      ctx.save();
      ctx.strokeStyle = colorCss;
      ctx.lineWidth = Math.max(1, px * 0.07);
      ctx.setLineDash([]);
      if (flags & 4) {
        const uy = baselineY + px * 0.12;
        ctx.beginPath();
        ctx.moveTo(x, uy);
        ctx.lineTo(x + w, uy);
        ctx.stroke();
      }
      if (flags & 8) {
        const sy = baselineY - px * 0.3;
        ctx.beginPath();
        ctx.moveTo(x, sy);
        ctx.lineTo(x + w, sy);
        ctx.stroke();
      }
      ctx.restore();
    }
  }
  document.getElementById("pageinfo").textContent = `第 ${page + 1} / ${engine.page_count()} 頁（${engine.paragraph_count()} 段）`;
  placeAnchor(); // 重繪後 caret/錨點位置必須跟著重算（編輯→版面變動）
}
