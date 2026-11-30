//! quire-cli —— 分層鐵律：只准 import quire-engine。
//! 用途：CI 評測（開檔→分頁→顯示列表 JSON）、round-trip 閘門與未來 GUI 殼之前的開發頭。

mod render_svg;

use quire_engine::{dump_display_lists_json, xlsx_roundtrip_diff, Engine, XlsxDoc};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const MAX_INPUT_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DIR_DEPTH: usize = 32;

fn read_file_bounded(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > MAX_INPUT_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "檔案超過上限（{} bytes > {} bytes）",
                meta.len(),
                MAX_INPUT_FILE_BYTES
            ),
        ));
    }
    let cap = usize::try_from(meta.len())
        .unwrap_or(0)
        .min(16 * 1024 * 1024);
    let mut buf = Vec::with_capacity(cap);
    let mut limited = file.take(MAX_INPUT_FILE_BYTES + 1);
    limited.read_to_end(&mut buf)?;
    if u64::try_from(buf.len()).unwrap_or(u64::MAX) > MAX_INPUT_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("檔案超過上限（> {MAX_INPUT_FILE_BYTES} bytes）"),
        ));
    }
    Ok(buf)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let usage = "用法:
      quire-cli info <file.docx>            頁數/段落數/保留 part 數
      quire-cli page <file.docx> <n>        輸出第 n 頁顯示列表 JSON
      quire-cli dump <file.docx>            輸出全部頁顯示列表 JSON
      quire-cli render <file.docx> --out <dir>
                headless 渲染：每頁 SVG（<stem>-p<頁碼>.svg）＋分頁斷點清單
                （pagebreaks.json：每頁段落分佈/跨頁續排），供 render-lab 跨引擎比對。
      quire-cli roundtrip <file|dir> [--out <path>] [--check]
                                     [--allow part1,part2]
                                     [--quarantine <quarantine.json>]
                開檔→不動→存檔；--check 做 zip 結構級對照（dir＝corpus 全掃）。
                非零離開碼＝有未觸碰部分失真。
                --quarantine：隔離清單 JSON 檔，頂層 files 物件對應
                「相對掃描根路徑（或檔名）→ 隔離原因」；
                清單內檔案跳過評測、不計紅，於彙報單列示。dir 掃描未指定時
                自動找 <dir>/quarantine.json。
      quire-cli roundtrip-xlsx <file|dir> [--check]
                XLSX/XLSM 容器級 round-trip：開檔→（X1 不改任何 part）→存回，
                --check 斷言 byte-identical（zip 結構級，不碰內容）。
                dir＝遞迴掃 *.xlsx 與 *.xlsm。非零離開碼＝有失真。
      quire-cli xlsx-info <file.xlsx>       workbook 最小模型 JSON（sheet 清單/
      quire-cli xlsx-cells <file.xlsx> <sheet>  工作表儲存格／公式／樣式／合併格 JSON
      quire-cli xlsx-eval <file.xlsx> [sheet]   公式引擎求值結果與快取核對 JSON
                definedNames 計數/rels 對照/dimension+row 計數）。
      quire-cli odt-render <file.odt>       ODT 文字流投影＋頁面幾何：讀 .odt →
                text:p/text:h＋字級級聯投影 → layout（頁寬高與四邊邊距取自
                styles.xml 的 style:page-layout 經 master-page 鏈換算；解不到
                者回退 LO 預設頁 A4 portrait＋四邊 2.0cm——非
                LayoutParams::default() 的假 A4＋1 吋）輸出固定 JSON 欄位：
                paragraph_count／total_text_len／page_breaks／page／page_source
                ＋ ODF-E2d 頁首尾獨立帳 hf_page_count／hf_paragraph_count／
                hf_text_len／hf_chunks／hf_skipped_left_slots（頁首尾段不計進
                paragraph_count／total_text_len）。
      quire-cli odt-dump <file.odt> [頁面 n]
                ODT 顯示列表發射層（ODF-D1）：讀 .odt → 發射與 DOCX 線 `page`/
                `dump` **同一個** PageDisplayList JSON 契約（同欄位名、同座標系；
                頁面幾何同樣走 C4 的 style:page-layout 鏈）。
                給 n＝輸出該頁（單頁物件，同 `page` 子命令形）；不給 n＝輸出全部頁
                pretty 陣列（同 `dump` 子命令形）。非零離開碼＝開檔／投影／頁碼錯。
      quire-cli save <file.docx> --out <path> [--mutation '<json>']...
                開檔→（可選依序套用 Mutation JSON，serde 形同 wasm
                `apply_mutation_json`）→無損存檔寫入 <path>；stdout 輸出
                JSON 彙報（位元組恆等與否/段落數/touched parts/逐筆 mutation
                成敗）。save-roundtrip-lab 的存檔鏈入口；零編輯＝不加
                --mutation。非零離開碼＝開檔/套用/存檔失敗。
      quire-cli paragraphs <file.docx>
                輸出段落清單 JSON：[{para,text,page,in_table,table_path}]——
                page＝該段首行所在頁（pagebreaks 口徑），in_table/table_path
                走 table_locator_json（最深命中）。供 save-roundtrip-lab
                挑編輯目標（正文段/格內段/目標頁）。
      quire-cli pagebreaks <file.docx>
                輸出分頁斷點清單 JSON（同 `render` 的 pagebreaks.json，
                但不產 SVG，快速取段落→頁對照）。";
    if args.len() < 3 {
        eprintln!("{usage}");
        return ExitCode::from(2);
    }
    let cmd = args[1].as_str();
    if cmd == "roundtrip" {
        return roundtrip(&args[2..], usage);
    }
    if cmd == "roundtrip-xlsx" {
        return roundtrip_xlsx(&args[2..], usage);
    }
    if cmd == "xlsx-info" {
        return xlsx_info(&args[2]);
    }
    if cmd == "xlsx-cells" {
        if args.len() < 4 {
            eprintln!("用法：quire-cli xlsx-cells <file.xlsx> <sheet>");
            return ExitCode::from(2);
        }
        return xlsx_cells(&args[2], &args[3]);
    }
    if cmd == "xlsx-eval" {
        return xlsx_eval(&args[2], args.get(3).map(String::as_str));
    }
    if cmd == "odt-render" {
        return odt_render(&args[2]);
    }
    if cmd == "odt-dump" {
        return odt_dump(&args[2..]);
    }
    if cmd == "render" {
        return render(&args[2..], usage);
    }
    if cmd == "save" {
        return cmd_save(&args[2..], usage);
    }
    if cmd == "paragraphs" || cmd == "pagebreaks" {
        return cmd_layout_meta(&args[2], cmd == "paragraphs");
    }
    let path = &args[2];
    let bytes = match read_file_bounded(Path::new(path)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("讀檔失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let engine = match Engine::from_docx_bytes(&bytes) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("解析失敗: {e}");
            return ExitCode::from(1);
        }
    };
    match cmd {
        "info" => {
            println!("檔案: {path}");
            println!("頁數: {}", engine.page_count());
            println!("段落數: {}", engine.paragraph_count());
            println!("保留 zip part 數: {}", engine.preserved_part_count());
            if engine.footnote_rounds() > 0 {
                println!("頁底註腳: 收斂 {} 輪", engine.footnote_rounds());
            }
            if let Some(lines) = engine.page_lines(0) {
                println!("--- 第 0 頁預覽 ---");
                for l in lines.iter().take(6) {
                    println!("  {l}");
                }
            }
            ExitCode::SUCCESS
        }
        "page" => {
            let page: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
            match engine.page_display_list_json(page) {
                Some(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                None => {
                    eprintln!("頁碼 {page} 不存在（共 {} 頁）", engine.page_count());
                    ExitCode::from(1)
                }
            }
        }
        "dump" => {
            println!("{}", dump_display_lists_json(&engine));
            ExitCode::SUCCESS
        }
        "footnotes" => {
            println!("{}", engine.footnotes_json());
            ExitCode::SUCCESS
        }
        other => {
            eprintln!(
                "未知指令: {other}
{usage}"
            );
            ExitCode::from(2)
        }
    }
}

/// render 子命令：docx → 每頁 SVG ＋ pagebreaks.json（render-lab 骨架）。
fn render(rest: &[String], usage: &str) -> ExitCode {
    let mut out: Option<PathBuf> = None;
    let mut target: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--out" => {
                i += 1;
                let Some(p) = rest.get(i) else {
                    eprintln!("--out 需要參數\n{usage}");
                    return ExitCode::from(2);
                };
                out = Some(PathBuf::from(p));
            }
            other if other.starts_with("--") => {
                eprintln!("未知選項: {other}\n{usage}");
                return ExitCode::from(2);
            }
            other => target = Some(other.to_string()),
        }
        i += 1;
    }
    let (Some(target), Some(out_dir)) = (target, out) else {
        eprintln!("需要 <file.docx> 與 --out <dir>\n{usage}");
        return ExitCode::from(2);
    };
    let src = PathBuf::from(&target);
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("doc")
        .to_string();
    let bytes = match read_file_bounded(&src) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("讀檔失敗 {target}: {e}");
            return ExitCode::from(1);
        }
    };
    let engine = match Engine::from_docx_bytes(&bytes) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("解析失敗: {e}");
            return ExitCode::from(1);
        }
    };
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        eprintln!("建立輸出目錄失敗 {}: {e}", out_dir.display());
        return ExitCode::from(1);
    }
    let mut written = 0usize;
    for p in 0..engine.page_count() {
        let Some(dl) = engine.page_display_list(p) else {
            continue;
        };
        let svg = render_svg::page_to_svg(&dl);
        let f = out_dir.join(format!("{stem}-p{p}.svg"));
        if let Err(e) = std::fs::write(&f, svg) {
            eprintln!("寫檔失敗 {}: {e}", f.display());
            return ExitCode::from(1);
        }
        written += 1;
    }
    let pb = out_dir.join("pagebreaks.json");
    if let Err(e) = std::fs::write(&pb, engine.page_breaks_json()) {
        eprintln!("寫檔失敗 {}: {e}", pb.display());
        return ExitCode::from(1);
    }
    println!(
        "render: {} → {} 頁 SVG ＋ {}（{} 段落）",
        target,
        written,
        pb.display(),
        engine.paragraph_count()
    );
    ExitCode::SUCCESS
}

/// save 子命令：開檔→（依序套用 `--mutation` JSON）→無損存檔。
/// save-roundtrip-lab（scripts/save_roundtrip_lab.py）的存檔鏈入口——零編輯
/// 臂＝不帶 --mutation；編輯態臂＝帶一或多筆 Mutation（serde 形同 wasm
/// `apply_mutation_json`，外殼與考卷同一真值源，零第二輪翻譯）。
/// stdout＝單筆 JSON 彙報；非零離開碼＝開檔/任一 mutation 失敗/存檔失敗。
fn cmd_save(rest: &[String], usage: &str) -> ExitCode {
    let mut out: Option<PathBuf> = None;
    let mut mutations: Vec<String> = Vec::new();
    let mut target: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--out" => {
                i += 1;
                let Some(p) = rest.get(i) else {
                    eprintln!("--out 需要參數\n{usage}");
                    return ExitCode::from(2);
                };
                out = Some(PathBuf::from(p));
            }
            "--mutation" => {
                i += 1;
                let Some(m) = rest.get(i) else {
                    eprintln!("--mutation 需要 JSON 參數\n{usage}");
                    return ExitCode::from(2);
                };
                mutations.push(m.clone());
            }
            other if other.starts_with("--") => {
                eprintln!("未知選項: {other}\n{usage}");
                return ExitCode::from(2);
            }
            other => target = Some(other.to_string()),
        }
        i += 1;
    }
    let Some(target) = target else {
        eprintln!("需要 <file.docx>\n{usage}");
        return ExitCode::from(2);
    };
    let Some(out) = out else {
        eprintln!("save 需要 --out <path>\n{usage}");
        return ExitCode::from(2);
    };
    let bytes = match read_file_bounded(Path::new(&target)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("讀檔失敗 {target}: {e}");
            return ExitCode::from(1);
        }
    };
    let mut engine = match Engine::from_docx_bytes(&bytes) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("解析失敗 {target}: {e}");
            return ExitCode::from(1);
        }
    };
    // 逐筆套用 Mutation：任一失敗即非零退出＋ stderr 點名原因（考卷把
    // 「無法套用的 mutation」視為該臂 invalid，不得靜默跳過）。
    let mut applied = Vec::with_capacity(mutations.len());
    for (k, mj) in mutations.iter().enumerate() {
        let op: quire_engine::Mutation = match serde_json::from_str(mj) {
            Ok(op) => op,
            Err(e) => {
                eprintln!("mutation #{k} JSON 解析失敗: {e}\n原始: {mj}");
                return ExitCode::from(2);
            }
        };
        match engine.apply_mutation(op) {
            Ok(outcome) => applied.push(serde_json::json!({
                "index": k,
                "ok": true,
                "touched_parts": outcome.touched_parts,
                "caret_after": outcome.caret_after,
            })),
            Err(e) => {
                eprintln!("mutation #{k} 套用失敗: {e}\n原始: {mj}");
                return ExitCode::from(3);
            }
        }
    }
    let saved = match engine.save_docx() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("存檔失敗 {target}: {e}");
            return ExitCode::from(1);
        }
    };
    if let Some(par) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = std::fs::create_dir_all(par) {
            eprintln!("建立輸出目錄失敗 {}: {e}", par.display());
            return ExitCode::from(1);
        }
    }
    if let Err(e) = std::fs::write(&out, &saved) {
        eprintln!("寫檔失敗 {}: {e}", out.display());
        return ExitCode::from(1);
    }
    // touched 彙總＝逐筆 outcome.touched_parts 聯集（不另開 Engine 介面：
    // 零編輯時聯集恆空，與 Engine::touched 語義一致，分層零新增面）。
    let mut touched: Vec<String> = Vec::new();
    for a in &applied {
        if let Some(arr) = a.get("touched_parts").and_then(|v| v.as_array()) {
            for t in arr.iter().filter_map(|v| v.as_str()) {
                if !touched.contains(&t.to_string()) {
                    touched.push(t.to_string());
                }
            }
        }
    }
    let report = serde_json::json!({
        "file": target,
        "out": out.to_string_lossy(),
        "bytes_in": bytes.len(),
        "bytes_out": saved.len(),
        "byte_identical": bytes == saved,
        "paragraphs": engine.paragraph_count(),
        "page_count": engine.page_count(),
        "touched_parts": touched,
        "mutations": applied,
    });
    println!("{report}");
    ExitCode::SUCCESS
}

/// paragraphs / pagebreaks 子命令：段落→頁對照與分頁斷點（純讀取，不存檔）。
fn cmd_layout_meta(path: &str, paragraphs: bool) -> ExitCode {
    let bytes = match read_file_bounded(Path::new(path)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("讀檔失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let engine = match Engine::from_docx_bytes(&bytes) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("解析失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    if !paragraphs {
        println!("{}", engine.page_breaks_json());
        return ExitCode::SUCCESS;
    }
    // 段落 → 首行所在頁：由 pagebreaks（first_para..=last_para）反推，
    // 段落不落在任何頁（空文件/未排版）時 page=null，老實呈現不猜。
    let brks: Vec<quire_engine::PageBreak> =
        serde_json::from_str(&engine.page_breaks_json()).unwrap_or_default();
    let mut page_of = vec![None; engine.paragraph_count()];
    for b in &brks {
        for p in b.first_para..=b.last_para {
            if let Some(slot) = page_of.get_mut(p) {
                if slot.is_none() {
                    *slot = Some(b.page);
                }
            }
        }
    }
    // cp_len 走批次口徑（Engine::paragraph_cp_lens＝單趟掃描）：逐段
    // paragraph_cp_len 對大檔是 O(段數 × 檔大小)，12MB 級 document.xml
    // （corpus/poi/test-data_document_bug65649）曾燒穿考卷 180 秒逾時。
    let cp_lens = engine.paragraph_cp_lens();
    let mut rows = Vec::with_capacity(engine.paragraph_count());
    for (para, page) in page_of.into_iter().enumerate() {
        let text = engine.paragraph_text(para).unwrap_or_default();
        let locator: Option<serde_json::Value> = engine
            .table_locator_json(para)
            .and_then(|s| serde_json::from_str(&s).ok());
        rows.push(serde_json::json!({
            "para": para,
            "text": text,
            "cp_len": cp_lens.get(para).copied().flatten(),
            "page": page,
            "in_table": locator.is_some(),
            "table_path": locator.as_ref().and_then(|v| v.get("table_path")).cloned(),
        }));
    }
    println!(
        "{}",
        serde_json::to_string(&rows).unwrap_or_else(|_| "[]".into())
    );
    ExitCode::SUCCESS
}

/// quarantine.json 的 schema：{"files": {"<路徑或檔名>": "<隔離原因>"}}
#[derive(serde::Deserialize)]
struct QuarantineFile {
    #[serde(default)]
    files: std::collections::BTreeMap<String, String>,
}

/// roundtrip 子命令：單一檔案或 corpus 目錄（遞迴掃 *.docx）。
fn roundtrip(rest: &[String], usage: &str) -> ExitCode {
    let mut check = false;
    let mut out: Option<PathBuf> = None;
    let mut allow: Vec<String> = Vec::new();
    let mut quarantine_arg: Option<PathBuf> = None;
    let mut target: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--check" => check = true,
            "--out" => {
                i += 1;
                let Some(p) = rest.get(i) else {
                    eprintln!("--out 需要參數\n{usage}");
                    return ExitCode::from(2);
                };
                out = Some(PathBuf::from(p));
            }
            "--quarantine" => {
                i += 1;
                let Some(p) = rest.get(i) else {
                    eprintln!("--quarantine 需要檔案路徑\n{usage}");
                    return ExitCode::from(2);
                };
                quarantine_arg = Some(PathBuf::from(p));
            }
            "--allow" => {
                i += 1;
                let Some(list) = rest.get(i) else {
                    eprintln!("--allow 需要逗號分隔的 part 清單\n{usage}");
                    return ExitCode::from(2);
                };
                allow = list
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            other if other.starts_with("--") => {
                eprintln!("未知選項: {other}\n{usage}");
                return ExitCode::from(2);
            }
            other => target = Some(other.to_string()),
        }
        i += 1;
    }
    let Some(target) = target else {
        eprintln!("需要 <file|dir>\n{usage}");
        return ExitCode::from(2);
    };
    let target_dir = PathBuf::from(&target);
    if target_dir.is_dir() && out.is_some() {
        eprintln!("--out 僅適用於單一檔案，不能與目錄目標 {target} 並用\n{usage}");
        return ExitCode::from(2);
    }
    let files = match collect_docx(&target_dir) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("掃描 {target} 失敗: {e}");
            return ExitCode::from(1);
        }
    };
    if files.is_empty() {
        eprintln!("在 {target} 找不到 .docx（corpus 是空的？）");
        return ExitCode::from(1);
    }
    // 隔離清單：鍵＝檔名或相對掃描根的相對路徑；命中者跳過評測、不計紅。
    let qpath = quarantine_arg.or_else(|| {
        target_dir
            .is_dir()
            .then(|| target_dir.join("quarantine.json"))
            .filter(|p| p.exists())
    });
    let quarantine: std::collections::BTreeMap<String, String> = match &qpath {
        Some(p) => match read_file_bounded(p) {
            Ok(b) => serde_json::from_slice::<QuarantineFile>(b.as_slice())
                .map(|q| q.files)
                .unwrap_or_else(|e| {
                    eprintln!(
                        "quarantine JSON 解析失敗 {}: {e}（視為空清單）",
                        p.display()
                    );
                    Default::default()
                }),
            Err(_) => Default::default(),
        },
        None => Default::default(),
    };
    let mut quarantined: Vec<(String, String)> = Vec::new();
    let files: Vec<PathBuf> = files
        .into_iter()
        .filter(|f| {
            let rel = target_dir
                .is_dir()
                .then(|| f.strip_prefix(&target_dir).unwrap_or(f.as_path()))
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let fname = f
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let hit = quarantine
                .get(&rel)
                .or_else(|| quarantine.get(&fname))
                .cloned();
            match hit {
                Some(reason) => {
                    quarantined.push((if rel.is_empty() { fname } else { rel }, reason));
                    false
                }
                None => true,
            }
        })
        .collect();
    if !quarantined.is_empty() {
        println!("quarantine: {} 檔隔離（不計紅）：", quarantined.len());
        for (f, reason) in &quarantined {
            println!("  Q {f} — {reason}");
        }
    }

    let mut failed = 0usize;
    let mut identical = 0usize;
    for file in &files {
        let bytes = match read_file_bounded(file) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("讀檔失敗 {}: {e}", file.display());
                failed += 1;
                continue;
            }
        };
        let engine = match Engine::from_docx_bytes(&bytes) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("解析失敗 {}: {e}", file.display());
                failed += 1;
                continue;
            }
        };
        let saved = match engine.save_docx() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("存檔失敗 {}: {e}", file.display());
                failed += 1;
                continue;
            }
        };
        if let Some(o) = &out {
            if let Err(e) = std::fs::write(o, &saved) {
                eprintln!("寫檔失敗 {}: {e}", o.display());
                return ExitCode::from(1);
            }
            println!("存檔 → {}", o.display());
        }
        if !check {
            continue;
        }
        match Engine::roundtrip_diff(&bytes, &saved, &allow) {
            Ok(d) if d.pass => {
                if d.byte_identical {
                    identical += 1;
                    println!(
                        "✓ {}（byte-identical，{} parts）",
                        file.display(),
                        engine.preserved_part_count()
                    );
                } else {
                    println!(
                        "✓ {}（未觸碰零失真，白名單變動 {:?}）",
                        file.display(),
                        d.whitelisted_changed
                    );
                }
            }
            Ok(d) => {
                failed += 1;
                eprintln!("✗ {} round-trip 失真:\n{}", file.display(), d.report());
            }
            Err(e) => {
                failed += 1;
                eprintln!("✗ {} 對照失敗: {e}", file.display());
            }
        }
    }
    if check {
        println!(
            "roundtrip --check: {} 檔（另有 {} 檔隔離不計紅），byte-identical {}，失敗 {}",
            files.len(),
            quarantined.len(),
            identical,
            failed
        );
    }
    if failed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// 目標是檔案→單檔；是目錄→遞迴收集 *.docx（名稱排序，CI 可重現）。
fn collect_docx(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if path.is_dir() {
        collect_dir(path, &mut out, MAX_DIR_DEPTH)?;
        out.sort();
    } else if path.exists() {
        out.push(path.to_path_buf());
    } else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "路徑不存在",
        ));
    }
    Ok(out)
}

fn collect_dir(dir: &Path, out: &mut Vec<PathBuf>, max_depth: usize) -> std::io::Result<()> {
    if max_depth == 0 {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        if ft.is_dir() {
            collect_dir(&p, out, max_depth - 1)?;
        } else if ft.is_file()
            && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.to_ascii_lowercase().ends_with(".docx")
                    && !n.starts_with('.')
                    && !n.starts_with("~$")
            })
        {
            out.push(p);
        }
    }
    Ok(())
}

// ---------------- XLSX（X1：容器級無損 round-trip 閘門） ----------------

/// roundtrip-xlsx 子命令：XLSX/XLSM 開檔→不動→存回，--check 斷言 byte-identical。
fn roundtrip_xlsx(rest: &[String], usage: &str) -> ExitCode {
    let mut check = false;
    let mut target: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--check" => check = true,
            other if other.starts_with("--") => {
                eprintln!("未知選項: {other}\n{usage}");
                return ExitCode::from(2);
            }
            other => target = Some(other.to_string()),
        }
        i += 1;
    }
    let Some(target) = target else {
        eprintln!("需要 <file|dir>\n{usage}");
        return ExitCode::from(2);
    };
    let files = match collect_xlsx(&PathBuf::from(&target)) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("掃描 {target} 失敗: {e}");
            return ExitCode::from(1);
        }
    };
    if files.is_empty() {
        eprintln!("在 {target} 找不到 .xlsx/.xlsm（corpus-xlsx 是空的？）");
        return ExitCode::from(1);
    }
    let mut failed = 0usize;
    let mut identical = 0usize;
    for file in &files {
        let bytes = match read_file_bounded(file) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("讀檔失敗 {}: {e}", file.display());
                failed += 1;
                continue;
            }
        };
        let doc = match XlsxDoc::from_xlsx_bytes(&bytes) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("開啟失敗 {}: {e}", file.display());
                failed += 1;
                continue;
            }
        };
        let saved = match doc.save_xlsx() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("存檔失敗 {}: {e}", file.display());
                failed += 1;
                continue;
            }
        };
        if !check {
            continue;
        }
        match xlsx_roundtrip_diff(&bytes, &saved) {
            Ok(d) if d.byte_identical && d.pass => {
                identical += 1;
                println!(
                    "✓ {}（byte-identical，{} parts）",
                    file.display(),
                    doc.part_count()
                );
            }
            Ok(d) => {
                failed += 1;
                eprintln!("✗ {} round-trip 失真:\n{}", file.display(), d.report());
            }
            Err(e) => {
                failed += 1;
                eprintln!("✗ {} 對照失敗: {e}", file.display());
            }
        }
    }
    if check {
        println!(
            "roundtrip-xlsx --check: {} 檔，byte-identical {}，失敗 {}",
            files.len(),
            identical,
            failed
        );
    }
    if failed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// xlsx-info 子命令：workbook 最小模型 JSON 直出（除錯/斷言用）。
fn xlsx_info(path: &str) -> ExitCode {
    let bytes = match read_file_bounded(Path::new(path)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("讀檔失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    match XlsxDoc::from_xlsx_bytes(&bytes) {
        Ok(doc) => {
            println!("{}", doc.workbook_model_json());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("開啟失敗 {path}: {e}");
            ExitCode::from(1)
        }
    }
}

/// xlsx-cells 子命令：指定工作表的 cell／公式／樣式／欄寬／合併格 JSON 直出。
fn xlsx_cells(path: &str, sheet: &str) -> ExitCode {
    let bytes = match read_file_bounded(Path::new(path)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("讀檔失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    match XlsxDoc::from_xlsx_bytes(&bytes) {
        Ok(doc) => match doc.sheet_cells_json(sheet) {
            Some(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("找不到工作表 '{sheet}'");
                ExitCode::from(1)
            }
        },
        Err(e) => {
            eprintln!("開啟失敗 {path}: {e}");
            ExitCode::from(1)
        }
    }
}

/// xlsx-eval 子命令：以 X3 公式引擎求值指定工作表（或整份活頁簿）並輸出 JSON。
fn xlsx_eval(path: &str, sheet: Option<&str>) -> ExitCode {
    let bytes = match read_file_bounded(Path::new(path)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("讀檔失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    match XlsxDoc::from_xlsx_bytes(&bytes) {
        Ok(doc) => match sheet {
            Some(name) => match doc.evaluate_sheet_json(name) {
                Some(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                None => {
                    eprintln!("找不到工作表 '{name}'");
                    ExitCode::from(1)
                }
            },
            None => {
                println!("{}", doc.evaluate_workbook_json());
                ExitCode::SUCCESS
            }
        },
        Err(e) => {
            eprintln!("開啟失敗 {path}: {e}");
            ExitCode::from(1)
        }
    }
}

/// odt-render 子命令（ODF-C3 首切片＋ODF-C4 頁面幾何）：讀 .odt → ODF 文字流
/// 投影 → layout（頁寬高與四邊邊距取自 styles.xml `style:page-layout` 經
/// `style:master-page` 鏈換算；解不到者回退 **LO 預設頁** A4 portrait＋四邊
/// 2.0cm，數值以語料 LO PDF 真值實測覆核，見 `docs/odf-c4-anatomy.md` §5）→
/// 固定 JSON `{"paragraph_count","total_text_len","page_breaks","page",
/// "page_source","hf_page_count","hf_paragraph_count","hf_text_len","hf_chunks",
/// "hf_skipped_left_slots"}`。`page` 為實際生效的頁寬高與 `[上,右,下,左]` 邊距（pt），
/// `page_source` 為生效原因（`para_master_page_name`／`default_master_styles`
/// ／`master_page_without_layout`／`no_master_page`）——鑑別力面：區分「真讀到
/// page-layout」與「回退 LO 預設」。`hf_*` 五欄＝ODF-E2d 頁首尾**獨立帳**（逐頁
/// 發射的頁首／頁尾段數與字數，不計進 `paragraph_count`／`total_text_len`）。
/// 非零離開碼＝開檔／投影／頁首尾指派失敗（老實報錯，不吞）。
fn odt_render(path: &str) -> ExitCode {
    let bytes = match read_file_bounded(Path::new(path)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("讀檔失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let bundle = match quire_odf::OdfBundle::open(&bytes) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("開啟失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let projection = match quire_odf::project(&bundle) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("投影失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    // ODF-C4：頁面幾何鏈取代 LayoutParams::default()（假 A4＋1 吋邊距）。
    // 加密等錯誤在 project 已被擋，這裡同口徑老實報錯。
    let geom = match quire_odf::page_geometry(&bundle) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("頁面幾何解析失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let params = geom.to_layout_params();
    let (texts, _) = projection.flatten();
    let page_breaks = quire_odf::page_break_positions(&texts, &params);
    // ODF-E2d：頁首尾發射面（**獨立帳**——不計進 paragraph_count/total_text_len，
    // 那兩欄是宿主段落流口徑，LO 每頁重複渲染頁首尾若混入會污染斷頁與計數）。
    let hf = match quire_odf::hf_assignment(&bundle, &projection) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("頁首尾指派失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let out = serde_json::json!({
        "paragraph_count": projection.paragraph_count(),
        "total_text_len": projection.total_text_len,
        "page_breaks": page_breaks,
        "page": {
            "w_pt": geom.page_w_pt(),
            "h_pt": geom.page_h_pt(),
            "margins_pt": geom.margins_pt(),
        },
        "page_source": geom.source.as_str(),
        // 新增欄位一律**追加在後**（C4 記帳的 serialize 欄位順序鐵律：既有五欄
        // 名稱與順序不動，下游 odt_render_page_geometry 逐欄取值不受影響）。
        "hf_page_count": hf.pages.len(),
        "hf_paragraph_count": hf.emitted_paragraphs,
        "hf_text_len": hf.emitted_text_len,
        "hf_chunks": hf.chunks,
        "hf_skipped_left_slots": hf.skipped_left_slots,
    });
    match serde_json::to_string(&out) {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("JSON 序列化失敗: {e}");
            ExitCode::from(1)
        }
    }
}

/// odt-dump 子命令（ODF-D1 發射層）：讀 .odt → `OdtView` 發射 → 輸出與 DOCX 線
/// `page`／`dump` **同一個** `PageDisplayList` JSON 契約（同欄位名、同座標系；
/// serde derive 序列化了契約型別，非字串拼接）。
///
/// 形制對照：`odt-dump f.odt`＝全部頁 pretty 陣列（同 `dump`）；
/// `odt-dump f.odt 3`＝第 3 頁單頁物件（同 `page`）。QA 與後續 odt render_lab
/// 據此與 DOCX 側產物逐欄比對。分層紀律：型別經 `quire-odf` 再匯出取用，
/// 殼層不直接 import quire-render-trait（同 odt-render 不吃 quire-layout）。
fn odt_dump(rest: &[String]) -> ExitCode {
    let Some(path) = rest.first() else {
        eprintln!("缺少檔案參數（odt-dump <file.odt> [頁面 n]）");
        return ExitCode::from(2);
    };
    // 頁碼選填：給了就必須可解析（把「打錯頁碼」當成錯誤，不靜默退回全頁）。
    let page: Option<usize> = match rest.get(1) {
        Some(s) => match s.parse::<usize>() {
            Ok(n) => Some(n),
            Err(_) => {
                eprintln!("頁碼不可解析為非負整數：{s:?}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let bytes = match read_file_bounded(Path::new(path)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("讀檔失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let bundle = match quire_odf::OdfBundle::open(&bytes) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("開啟失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    // ODF-C4 同口徑：頁面幾何走 style:page-layout＋master-page 鏈（解不到者
    // 回退 LO 預設頁），不假 A4＋1 吋。加密檔於此由 project 閘門老實報錯。
    let params = match quire_odf::page_geometry(&bundle) {
        Ok(g) => g.to_layout_params(),
        Err(e) => {
            eprintln!("頁面幾何解析失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let view = match quire_odf::OdtView::from_bundle(&bundle, &params) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("發射失敗 {path}: {e}");
            return ExitCode::from(1);
        }
    };
    match page {
        Some(n) => match view.page_display_list_json(n) {
            Some(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("頁碼 {n} 不存在（共 {} 頁）", view.page_count());
                ExitCode::from(1)
            }
        },
        None => {
            println!("{}", view.dump_json());
            ExitCode::SUCCESS
        }
    }
}

/// 目錄遞迴收集 *.xlsx＋*.xlsm（名稱排序，CI 可重現）；過濾規則同 collect_docx。
fn collect_xlsx(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if path.is_dir() {
        collect_xlsx_dir(path, &mut out, MAX_DIR_DEPTH)?;
        out.sort();
    } else if path.exists() {
        out.push(path.to_path_buf());
    } else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "路徑不存在",
        ));
    }
    Ok(out)
}

fn collect_xlsx_dir(dir: &Path, out: &mut Vec<PathBuf>, max_depth: usize) -> std::io::Result<()> {
    if max_depth == 0 {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        if ft.is_dir() {
            collect_xlsx_dir(&p, out, max_depth - 1)?;
        } else if ft.is_file()
            && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                let l = n.to_ascii_lowercase();
                (l.ends_with(".xlsx") || l.ends_with(".xlsm"))
                    && !n.starts_with('.')
                    && !n.starts_with("~$")
            })
        {
            out.push(p);
        }
    }
    Ok(())
}
