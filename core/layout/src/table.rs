//! 表格幾何（Phase3-1b）：列高計算、欄寬分配、gridSpan/vMerge、跨頁切片。
//!
//! 分層（與 sectPr 同款模式）：**型別定義在 layout 層**——版面是表格幾何的
//! 唯一消費者；quire-ooxml 只把 w:tbl 讀成 canonical 事實，engine 層負責
//! 映射（`TableInput` 即輸入契約）。layout 不依賴 ooxml。
//!
//! 行網格量化（v1 核心模型）：版面主幹以「行」為分頁容量單位
//! （`LayoutParams::per_page_lines`），表格錨進同一網格——列高與巢狀表高
//! 量化成**行帶（bands）**，分頁容量仍以帶計。儲存格垂直邊距
//! （`w:tblCellMar`／`w:tcMar` top/bottom）則以**精確 pt** 下推內容盒並
//! 貢獻列高：ceil 帶數只作分頁容量，未滿帶的餘量留在列幾何（零邊距時與
//! 舊帶化模型逐位元組相同）。無表格文件的分頁行為亦逐位元組不變。
//!
//! 對照 ECMA-376 §17.4 的 v1 取捨（皆刻意簡化，非漏實作）：
//! - `w:tblW` dxa→pt 由 engine 換算完畢（`WidthSpec::Pt`）；pct 相對**可用寬**。
//!   自然寬（grid 或首列 tcW 總和）與宣告寬不一致時**等比縮放**（Word 的
//!   autofit 不實作，`fixed_layout` 僅記錄）；總寬超出可用寬→等比壓回。
//! - `cantSplit=false` 的列可在**行帶**邊界拆頁；`cantSplit=true` 整列搬下頁
//!   （切片器一律給至少一整列，單列高於一頁時老實溢出——卡片明示）。
//! - `w:trHeight`：atLeast→與自然高取大；exact→以宣告為準（內容超高溢出繪製）。
//! - `w:tblCellMar`／`w:tcMar`：tc 宣告即贏（單側 `tc.or(tbl)`）；top/bottom
//!   以精確 pt 下推內容盒與墊高列高（Word／LO 口徑），未滿帶餘量記在列上；
//!   跨頁斷列時上邊距只隨列首切片出現（帶邊界與精確 pt 的錯位見 TODO）。
//! - vMerge：merged block＝restart 格持有內容；continue 格內容在渲染時被忽略
//!   （ECMA-376＋LO ground truth），自身 block 序列清空。格內 block（段落／
//!   巢狀表）按文件序**垂直累加**堆疊（流式，非並列 max）；文字自 block
//!   頂（restart 列帶 0＋精確 pad_top）逐帶繪製；block 高於參加列總和時餘額補到
//!   continue 列。水平內邊界不畫框線，block 底邊由末參加格承擔（取 restart
//!   格的底框——Word 語義）。
//! - `w:tblHeader` 跨頁重複、`w:noWrap`、對角線框線、tblStylePr 條件底紋：
//!   v1 不實作（`header` 欄僅記錄）。
//! - 框線繼承：tcBorders ＞ tblBorders ＞ 表格樣式框線（engine 查表餵入）；
//!   **宣告即贏**（tc 寫 none 就停，不向下續找）；sz（1/8 pt）；
//!   color auto/theme→黑、hex→RGB；val none/nil/hidden＝不畫。

use serde::{Deserialize, Serialize};

use crate::{break_lines, Line, TextMeasurer};

// ---------------------------------------------------------------------------
// 輸入契約（engine 由 canonical model 映射而來；長度單位皆已換算成 pt）
// ---------------------------------------------------------------------------

/// 寬度宣告：pt（dxa÷20 已換算）或可用寬百分比（pct÷50）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum WidthSpec {
    Pt(f32),
    Pct(f32),
}

impl WidthSpec {
    /// 解析成絕對 pt；`Pct` 相對 `avail_w`。
    pub fn resolve(&self, avail_w: f32) -> f32 {
        match self {
            WidthSpec::Pt(v) => *v,
            WidthSpec::Pct(v) => avail_w * v / 100.0,
        }
    }
}

/// 單邊框線輸入（原字串保留；解析失敗一律退回保守預設，不 panic）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PenInput {
    /// `@w:val`：single／dashed／dotted／thick／double／none／nil／hidden…。
    pub val: Option<String>,
    /// `@w:sz`：1/8 pt。
    pub sz: Option<String>,
    /// `@w:color`：auto／RRGGBB／theme 名（theme 名 v1 退回黑）。
    pub color: Option<String>,
}

/// 一組框線（表格級或儲存格級）；缺位＝未定義（繼承由本模組合成）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EdgeSetInput {
    pub top: Option<PenInput>,
    pub left: Option<PenInput>,
    pub bottom: Option<PenInput>,
    pub right: Option<PenInput>,
    /// 內部橫線（僅表格級有意義）。
    pub inside_h: Option<PenInput>,
    /// 內部直線（僅表格級有意義）。
    pub inside_v: Option<PenInput>,
}

/// 儲存格邊距（pt；缺＝用表格級，再缺＝Word 預設 top/bottom 0、left/right 5.4pt）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CellMarginInput {
    pub top: Option<f32>,
    pub left: Option<f32>,
    pub bottom: Option<f32>,
    pub right: Option<f32>,
}

/// 格內文字段的 run 級樣式片段（L2-cellruns／TODO(CardA) 清償）：
/// `[from, to)` 為所屬段落文字的**碼點**半開區間（與正文 `Line::char_offset`
/// 同尺），`flags`＝render-trait `FLAG_BOLD/ITALIC/UNDERLINE/STRIKE` 位元或
/// （layout 層不知位元語義，只透傳——engine 端以 `run_style` 烘焙）。
/// `size_pt`／`color_argb`＝`None`＝級聯未宣告（發射端退回格級／全域尺，
/// 與 t_5dfc8ac7 的 size 三態口徑一致）。斷行器**不消費**本結構——它只
/// 影響發射；幾何（寬、帶高）仍由整段文字決定（run 級寬度重排屬後續卡）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CellRun {
    pub from: usize,
    pub to: usize,
    pub flags: u8,
    #[serde(default)]
    pub size_pt: Option<f32>,
    #[serde(default)]
    pub color_argb: Option<u32>,
    /// 底線形態（E-2：`w:u/@w:val` 保形態透傳，正文 `LineSegment` 同款口徑）。
    /// `None`＝級聯未宣告（發射端見 `FLAG_UNDERLINE` 兜底單線）；serde
    /// default＋None 不外露＝舊快照／舊構造零位移（goldens tables.jsonl 的
    /// 自訂序列化器本就不寫 runs，零擾動）。斷行／分頁／存檔不消費本欄。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underline: Option<quire_render_trait::Underline>,
}

/// 格內流式 block：文字段落或巢狀表，**保持文件序**（ECMA-376 §17.4.66：
/// `w:tc` 是 block 序列；真實公文常「段落→子表→段落」交錯，拆成兩個獨立
/// Vec 會丟失先後拓撲序——t_f5d47469 根因 1）。
///
/// L2-cellruns 取捨（PM 卡面授權自決）：採**保守方案**——`Text(String)`
/// 原樣保留，run 標注走 `CellInput::run_spans` 平行欄位（ serde default）。
/// 理由：`Text(String)` 在 goldens／line-metrics 診斷副本／大量測試中直接
/// 構造，改變體形制會把改動擴散到本卡檔案邊界外；平行欄位讓既有序列化
/// 外形逐位元組不變（向後相容鐵律自然成立），`run_spans` 缺＝舊整格單
/// 樣式行為。斷行在本模組完成（斷行器吃整段文字，不看 run 標注）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CellBlock {
    /// 段落原始字串（run 級樣式見 `CellInput::run_spans`），斷行在本模組完成。
    Text(String),
    /// 巢狀表（遞迴）。`Box` 間接化：`TableInput` 遠大於 `String`，
    /// 直接嵌入會讓整個 enum 膨到 1KB（clippy large_enum_variant，
    /// 與 canonical `Block::Table(Box<Table>)` 同款處置）。
    Table(Box<TableInput>),
    /// 儲存格內圖片（t_a1397522）：尺寸已由 ooxml 層完成 EMU／VML style
    /// 換算（pt）。參與格內垂直堆疊與帶高累加（`ceil(h / line_h)` 帶，
    /// 至少 1 帶）；繪製＝灰底 Rect＋四邊 Rule（尺寸＝extent，寬超出格寬
    /// 時由繪製端鉗到格內寬，不虛構重排）。行內圖（不屬於任何儲存格）
    /// 不經此路徑——engine 以段落錨點另建佔位 Rect。
    Image { w_pt: f32, h_pt: f32 },
}

/// 儲存格輸入。`blocks` 為格內 block 交錯序列（段落／巢狀表，文件序）；
/// 空 vec＝一個空段（Word：空格仍佔一行高）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CellInput {
    /// `w:tcW`（dxa→pt 已換算；auto/nil＝None）。
    pub width: Option<WidthSpec>,
    /// `w:gridSpan`（缺＝1）。
    pub grid_span: u32,
    /// `w:vMerge`：`Some(true)`＝restart、`Some(false)`＝continue、`None`＝非合併。
    pub vmerge: Option<bool>,
    /// 格內 block 序列（段落／子表交錯，保持文件序）。
    pub blocks: Vec<CellBlock>,
    pub borders: Option<EdgeSetInput>,
    /// `w:shd/@w:fill` 原字串（RRGGBB／auto；theme 色名退回不填）。
    pub fill: Option<String>,
    /// `w:vAlign`：top／center／bottom。
    pub valign: Option<String>,
    pub margins: Option<CellMarginInput>,
    /// 級聯有效字級（pt；t_5dfc8ac7）：engine 由格內段落級聯結果餵入（一格
    /// 多段取最大者——斷行保守不切字）。`None`＝無宣告（全域 params 尺，
    /// 既有檔案逐位元組不變）。影響格內斷行寬度與發射字級；格內行高仍走
    /// 表格行網格帶高（格內逐帶量化屬後續卡，本卡老實近似）。
    #[serde(default)]
    pub text_size_pt: Option<f32>,
    /// K7-cal：格內斷行的水平 advance 尺（宣告族→LO 渲染 face 寬比；engine
    /// 由格內段落主宣告族查表餵入）。`None`/1.0＝舊行為逐位元組不變。
    /// 只在格內 KP 斷行的 cluster 寬上乘入；發射 x 累加不乘（發射幾何零擾動）。
    #[serde(default)]
    pub text_advance_scale: Option<f32>,
    /// E1-C 卡 C：格內斷行的「全形標點覆寫臂」（宣告族→LO 渲染 face 的 1.0 em
    /// 標點真值臂，見 `quire_layout::punct_advance`）。`None`/0＝舊行為逐位元組不變。
    /// 與 `text_advance_scale` 同臂同守門（同段選族口徑），只作用非 CJK run。
    #[serde(default)]
    pub text_punct_arm: Option<u8>,
    /// K6：與 `blocks` 中**文字 block 出現序**逐位對齊的宣告行高（pt，
    /// 量化前；`cascade_paragraphs` 的 auto 基準字級×倍率）。格內一行
    /// 文字改佔 `round(本值／帶尺)` 帶，不再吃全域 `line_ref_bands`——否則
    /// 14pt 表格正文會被 docDefaults 11pt 的 pitch 壓成 12.65pt（fdo68607
    /// LO 實測 17.1）。空／缺位＝沿用 `line_ref_bands`（未細化檔與舊
    /// 序列化逐位元組不變）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_line_h_pt: Vec<f32>,
    /// run 級樣式標注（L2-cellruns）：與 `blocks` 中**文字 block 出現序**
    /// 逐位對齊的平行欄位——`run_spans[i]`＝第 i 個 `CellBlock::Text` 的
    /// run 標注（無標注＝空 vec，亦可整欄短於文字 block 數＝尾部缺位）。
    /// 碼點區間以該 block 文字串為尺。serde default：舊序列化／舊構造
    /// 缺＝空＝整格單樣式舊行為（發射層原樣走舊路徑，金樣零位移）。
    /// 斷行／分頁／存檔完全不消費本欄（純發射面）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run_spans: Vec<Vec<CellRun>>,
}

/// 列輸入。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RowInput {
    pub cells: Vec<CellInput>,
    /// `w:cantSplit`（生效值）。
    pub cant_split: bool,
    /// `w:trHeight/@w:val`（twip→pt 已換算）。
    pub height_pt: Option<f32>,
    /// `w:trHeight/@w:hRule == "exact"`。
    pub height_exact: bool,
    /// `w:tblHeader`：跨頁切片時逐頁重貼（R2；連頭段，見 `TableLayout::header_count`）。
    pub header: bool,
    /// K17：錨定框撐列地板（pt；`docs/k18-lo-rowgrow-calibration.md` §6）。
    /// 列高 = max(natural/trHeight 計算值, 此值)。None／≤0＝無錨定框撐列
    /// （serde default＋RowInput 預設＝舊行為逐位元組不變）。由 engine 層
    /// （table_map）算出 `grow = posV + eff_h` 後送入；本層只吃最終地板。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grow_floor_pt: Option<f32>,
}

/// 表格輸入（欄寬已換算成 pt）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TableInput {
    /// `w:tblGrid/w:gridCol` 欄寬（pt）。空＝無 tblGrid（由首列 tcW 推導）。
    pub grid_pt: Vec<f32>,
    /// `w:tblW`（dxa→pt／pct；auto/nil＝None）。
    pub width: Option<WidthSpec>,
    /// `w:tblLayout/@w:type == "fixed"`（v1 僅記錄：autofit 不實作）。
    pub fixed_layout: bool,
    /// `w:tblInd`（pt）。
    pub indent_pt: Option<f32>,
    /// `w:jc/@w:val`（left／center／right）。
    pub justify: Option<String>,
    /// `w:tblBorders`。
    pub borders: Option<EdgeSetInput>,
    /// 表格樣式（`w:tblStyle` 查表結果）的框線——最低層繼承。
    pub style_borders: Option<EdgeSetInput>,
    /// `w:tblCellMar`。
    pub cell_margins: Option<CellMarginInput>,
    /// K23：表格**樣式級** `w:tblCellMar`（`w:tblStyle` 查 `word/styles.xml`
    /// 沿 basedOn 鏈合成的結果）。級聯位階（ECMA-376 §17.4.40／§17.4.49
    /// ＋LO 25.8 ground truth 實測 NumberedList／tdf103976／tdf115883）：
    /// 直接 `w:tcMar` ＞ `w:tblPr/w:tblCellMar` ＞ **本欄（樣式級）** ＞
    /// ECMA 預設（側 108dxa＝5.4pt、上下 0）。缺＝None（整級不參與，舊行為
    /// 逐位元組不變）。serde default＋空值跳過寫入＝既有快照/位元組輸出零位移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_cell_margins: Option<CellMarginInput>,
    pub rows: Vec<RowInput>,
    /// M1-band（簇 A）：帶尺細化後「格內一行文字」應佔的帶數＝宣告行高的
    /// 等分份數（見 engine 側 `refine_band_h`）。細尺下若仍按「一行＝一帶」
    /// 堆疊，格內文字會塌進 1/n 高度（patho_table_across_pages_b 30.8pt 列
    /// 被壓成 5.1pt、52 列塞進 1 頁的實測回歸）。舊消費者（goldens／測試／
    /// 未細化檔）serde default＝0→讀取側夾 1＝舊行為逐位元組不變。
    #[serde(default, skip_serializing_if = "line_ref_is_default")]
    pub line_ref_bands: u32,
}

/// serde 跳過條件：0/1（預設值）不寫入——既有快照/位元組輸出零位移。
fn line_ref_is_default(v: &u32) -> bool {
    *v <= 1
}

// ---------------------------------------------------------------------------
// 解析後幾何（packer 切片與 display list 發射的共同輸入）
// ---------------------------------------------------------------------------

/// 解析完成的筆畫（display list 直出）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pen {
    pub width_pt: f32,
    pub color_argb: u32,
    /// SVG dasharray 語義（None＝實線）。
    pub dash: Option<String>,
}

/// 框線四方位索引常數（`CellFrag::edges`／`CellGeom::edges` 下標）。
pub const EDGE_TOP: usize = 0;
pub const EDGE_LEFT: usize = 1;
pub const EDGE_BOTTOM: usize = 2;
pub const EDGE_RIGHT: usize = 3;

/// 切片中的一格文字（x＝**表格本地**＋左邊距；y＝列切片內相對偏移）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellText {
    pub x_pt: f32,
    pub y_pt: f32,
    pub text: String,
    /// 級聯有效字級（pt；t_5dfc8ac7）。`None`＝無宣告，繪製端用全域字級。
    /// serde default 兼容舊快照（goldens 的自訂序列化器不寫本欄，零位移）。
    #[serde(default)]
    pub size_pt: Option<f32>,
    /// T4AA（格內 caret）：本行所屬「表內文字 block 文件序」——與
    /// [`retext_walk`]／`TableSlot.para_start` **同一計數空間**（ canonical
    /// para＝slot.para_start＋本值）。caret 正逆兩腿靠它把格內行錨回段落索引
    /// （`table_locator_json` 的索引空間逐字同一，PM 定案第 1 條）。
    /// `None`＝舊快照／外部手搓幾何（反查退 None，誠實不虛構）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_ord: Option<usize>,
    /// T4AA：本行行首在該 block 文字內的碼點偏移（斷行 `Line::char_offset`
    /// 透傳）。cp 換算＝本值＋行內偏移（與正文 `Line::char_offset` 同標尺）。
    #[serde(default)]
    pub char_offset: usize,
    /// T4AA：本行佔用帶數（＝所屬 block 的 `line_bands`；0＝舊快照回退 1）。
    /// caret_at 的行跨度判制用，與正文 `ParaGrid::bands_of` 同款語義。
    /// 換算頁座標一律走繪製口徑（`TablePlacement.frag` 逐層加法，見
    /// engine-api `push_frag_items`），本欄只給跨度，不另造尺。
    #[serde(default)]
    pub bands: u32,
    /// run 級樣式片段（L2-cellruns／TODO(CardA) 清償）：**行內局部**碼點座標
    /// （`[from,to)` 以本行 `text` 為尺），由 `fragment` 把 block 級 run 標注
    /// 與本行區間求交集得到；未覆蓋的縫隙補零樣式段，相鄰同鍵段合併，故
    /// 非空時各段必首尾相接地平鋪整行（發射端按段切文字，拼接逐字元等於
    /// 整行——不丟字、不重複、不重排）。**合併鍵含 flags/size/color 三態**
    /// （段合併鍵判別鐵律：新欄位入鍵；同鍵相鄰段併為一段，單樣式行整段
    /// 只剩一段＝與舊單樣式發射逐位元組同形，金樣零位移）。空＝整行單樣式
    /// （舊行為：發射端走 `resolve_cell_line_style` 單發路徑）。serde default
    /// 保舊快照／舊構造零擾動；斷行、分頁、存檔完全不消費本欄（純發射面）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<CellRun>,
}

/// 切片中的一格圖片佔位（t_a1397522）：x/y 為表格本地／切片相對（與
/// CellText 同款座標系），繪製端發射灰底 Rect＋四邊 Rule。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellImage {
    pub x_pt: f32,
    /// 切片內相對 y（列切片頂起算）。
    pub y_pt: f32,
    pub w_pt: f32,
    /// 本切片可見高度（跨頁續排時只含落在切片視窗內的帶段）。
    pub h_pt: f32,
}

/// 切片中的一格：x/w 為**表格本地**座標（繪製時加 frag 的 x_pt）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellFrag {
    pub x_pt: f32,
    pub w_pt: f32,
    /// 已解析框線（None＝該邊不畫）；[top, left, bottom, right]。
    pub edges: [Option<Pen>; 4],
    pub fill_argb: Option<u32>,
    /// 切片內文字（y 相對本列切片頂）。
    pub texts: Vec<CellText>,
    /// 巢狀表切片（y 偏移相對本列切片頂；x 已含本格左緣＋左內邊距＋子表
    /// 自身 x_off，繪製端＝外層 base_x ＋ 本值，見 engine-api push_frag_items）。
    pub nested: Vec<(f32, TableFrag)>,
    /// 圖片佔位切片（t_a1397522；y 相對本列切片頂，座標口徑同 texts）。
    #[serde(default)]
    pub images: Vec<CellImage>,
}

/// 切片中的一列（列被跨頁拆開時一列可產出多個列切片）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RowFrag {
    pub height_pt: f32,
    /// 本切片起於列的第幾個行帶（0＝列首）。
    pub band_start: u32,
    /// 本列在表格中的列序（同列的多個切片共用）。
    pub row_index: usize,
    /// 本切片是否觸及列底（底邊框線只在觸底時畫）。
    pub ends_row: bool,
    /// 本切片是否起於列頂（頂邊框線只在列首切片畫）。
    pub starts_row: bool,
    pub cells: Vec<CellFrag>,
}

/// 表格在某頁上的一段（跨頁表＝每頁一個 TableFrag）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableFrag {
    /// 表格左緣（**頁座標系**：已含版心左緣＋tblInd/jc 對齊偏移）。
    pub x_pt: f32,
    /// 切片頂（**頁座標系**；`fragment()` 產出時為 0，由排版器放置時蓋章）。
    pub y_pt: f32,
    pub width_pt: f32,
    /// 切片起於表格首列首帶。
    pub starts_table: bool,
    /// 切片之後仍有列排在下一頁。
    pub continues: bool,
    pub rows: Vec<RowFrag>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Valign {
    Top,
    Center,
    Bottom,
}

/// 一格內單一 block 的排版結果（垂直流式堆疊的單位；根因 2/3：並列假設→累加）。
#[derive(Debug, Clone, PartialEq)]
enum CellBlockGeom {
    /// 段落：斷行結果＋佔用帶數（空段規則見 pass 1 注）。`size_pt`＝級聯
    /// 有效字級（t_5dfc8ac7；None＝全域尺），繪製端據此發射文字。
    /// `runs`＝run 級樣式標注（L2-cellruns；空＝整段單樣式，繪製端走舊
    /// 整格單樣式路徑）——純發射面，不影響 lines/bands。
    Text {
        lines: Vec<Line>,
        bands: u32,
        /// K6：本 block 一行文字佔用的帶數（＝round(宣告行高／帶尺)；
        /// 未細化／無宣告＝全域 `line_ref`＝舊行為）。
        line_bands: u32,
        size_pt: Option<f32>,
        runs: Vec<CellRun>,
        /// T4AA（格內 caret）：本 block 在**本表輸入樹的文件序**（與
        /// [`retext_walk`] 游標、`TableSlot.para_start` 同一計數空間）。
        /// `None`＝合成空 block（空格外殼，無 canonical 段落可錨）——caret
        /// 反查據此誠實回 None，絕不把游標錯掛到別的段。
        ord: Option<usize>,
    },
    /// 巢狀子表：完整排版；帶高＝自身 total_bands（至少 1）。
    /// `ord_base`（T4AA）＝子表首個文字 block 在**外層樹**的文件序起點：
    /// 子表切片的 `CellText.text_ord`（子表自身樹序）＋本值＝外層樹序，
    /// 逐層遞迴累加後＝根槽樹序（canonical para＝slot.para_start＋該值）。
    Table {
        layout: TableLayout,
        bands: u32,
        ord_base: usize,
    },
    /// 圖片佔位（t_a1397522）：extent 尺寸（pt）＋量化帶高 ceil(h/line_h)，
    /// 繪製寬超出可用寬時只縮不放大（Word 原樣溢出，我們鉗進格寬老實近似）。
    Image {
        /// 發射寬（pt，已鉗到可用寬）。
        w_pt: f32,
        /// extent 高（pt；發射Rect 高＝min(h, bands×line_h) 由繪製端自 y 差推得，
        /// 此處只保帶數供跨頁切片裁切）。
        h_pt: f32,
        bands: u32,
    },
}

impl CellBlockGeom {
    fn bands(&self) -> u32 {
        match self {
            CellBlockGeom::Text { bands, .. } => *bands,
            CellBlockGeom::Table { bands, .. } => *bands,
            CellBlockGeom::Image { bands, .. } => *bands,
        }
    }
}

/// T4AA：`input`（含全部巢狀子表，文件序）的文字 block 總數——與
/// [`retext_walk`] 的游標增量逐字同口徑（`Text` 計 1、`Table` 遞迴計其
/// 子樹全數、`Image` 不計）。`layout_table` pass 1 用它把巢狀子表的
/// `ord_base` 之後的游標接續到正確位置（子樹 block 在外層樹佔用連續
/// 序號區間，與 canonical 段索引的連續性同源）。
fn count_text_blocks(input: &TableInput, depth: usize) -> usize {
    input
        .rows
        .iter()
        .flat_map(|r| r.cells.iter())
        .flat_map(|c| c.blocks.iter())
        .map(|b| match b {
            CellBlock::Text(_) => 1,
            CellBlock::Table(n) => {
                if depth < MAX_NEST_DEPTH {
                    count_text_blocks(n, depth + 1)
                } else {
                    0
                }
            }
            CellBlock::Image { .. } => 0,
        })
        .sum()
}

/// T4AA：把子表切片所有 `CellText.text_ord`（子表自身樹序）平移
/// `base`＝子表在外層樹的 `ord_base`，換算成外層樹序。巢狀在巢狀由
/// 本函數**遞迴**逐層累加（內層已換算到內層樹序，本層再加外層基址）：
/// `frag_of_cell` 對子表只呼叫一次，漏了這層遞迴會讓「巢狀在巢狀」的
/// 第三層起文字停在第二層樹序（錯掛到別的段）。
fn shift_frag_ords(frag: &mut TableFrag, base: usize) {
    for row in frag.rows.iter_mut() {
        for cell in row.cells.iter_mut() {
            for t in cell.texts.iter_mut() {
                if let Some(o) = t.text_ord.as_mut() {
                    *o += base;
                }
            }
            for (_, nf) in cell.nested.iter_mut() {
                shift_frag_ords(nf, base);
            }
        }
    }
}

/// 一格的排版結果（欄位座標＋流式 block 序列＋幾何屬性）。
#[derive(Debug, Clone, PartialEq)]
struct CellGeom {
    /// 欄起點（grid 索引）。
    col: usize,
    col_span: usize,
    /// 表格本地 x／寬（pt）。
    x: f32,
    w: f32,
    /// 文字左緣偏移（表格本地：x＋左邊距）。
    text_x_off: f32,
    /// 上邊距佔用的帶數（量化；分頁切片容量用）。
    pad_top_bands: u32,
    /// 下邊距佔用的帶數（量化；分頁切片容量用）。
    pad_bottom_bands: u32,
    /// 上邊距精確 pt（Word／LO 口徑）：內容起點不經帶量化，直接下推此值。
    pad_top_pt: f32,
    /// 下邊距精確 pt（Word／LO 口徑）：列高精確餘量的一部分。
    pad_bottom_pt: f32,
    /// 右內距精確 pt（G1）：欄內容盒寬度 = 格寬 − 左內距 − 本值。只讀投影，
    /// 供 `TableLayout::cell_content_geom` 換算「column 系錨點」的原點系
    /// （LO 實測：`positionH relativeFrom="column"`＋宿主在格內時，原點＝
    /// 格**內容盒**左緣，非格框左緣）。
    pad_right_pt: f32,
    /// 格內 block 排版序列（文件序；vMerge continue 格渲染時內容被忽略→清空）。
    blocks: Vec<CellBlockGeom>,
    /// 內容總帶高＝pad_top ＋ Σ block 帶 ＋ pad_bottom（vMerge 後重算；
    /// 帶化僅供分頁容量，精確高度見 [`CellGeom::extra_pt`]）。
    content_bands: u32,
    edges: [Option<Pen>; 4],
    fill_argb: Option<u32>,
    valign: Valign,
    /// vMerge 歸屬：Some((block 序號, 是否 restart 格))；None＝非合併。
    merge: Option<(usize, bool)>,
    /// vMerge block 的 restart 列序（block 帶座標原點）。
    block_head_row: usize,
    /// vMerge block 的**末**列序（非合併＝自身列；valign 錨定用）。
    block_end_row: usize,
    /// vMerge block 的**末**參加格（底邊由它承擔）。
    block_tail: bool,
}

impl CellGeom {
    /// 格的精確高度餘量：真實內容高減去 `content_bands × line_h`。
    /// 上／下邊距各自量化成一整帶後，未滿整帶的部分（負值或 0）在此保留，
    /// 讓列高維持精確 pt 而不是被 ceil 撐大。零邊距時恆為 0（舊幾何不變）。
    fn extra_pt(&self, line_h: f32) -> f32 {
        (self.pad_top_pt - self.pad_top_bands as f32 * line_h)
            + (self.pad_bottom_pt - self.pad_bottom_bands as f32 * line_h)
    }
}

/// 一個列的排版結果。
#[derive(Debug, Clone, PartialEq)]
struct RowGeom {
    bands: u32,
    /// 列的精確高度餘量（pt）：列高＝`bands × line_h ＋ extra_pt`。
    /// 零邊距時為 0，既有 golden／輸出逐位元組不變；非零垂直邊距時保留
    /// 未滿一整帶的精確差值（≤0，因帶數一律 ceil）。
    extra_pt: f32,
    cant_split: bool,
    /// `w:tblHeader`（R2：表頭連頭段＝跨頁切片逐頁重貼的列數基準）。
    header: bool,
    cells: Vec<CellGeom>,
}

/// G1：儲存格內容盒與框線內距幾何（供表格內 `wp:anchor` 換算 `column`／`paragraph` 原點系）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellContentGeom {
    /// 儲存格左緣（已計入 `TableLayout::x_off`，相對版心左緣 pt）。
    pub cell_x_pt: f32,
    /// 儲存格靜態頂部偏移（自表頂起算的前置列高總和 pt）。
    pub cell_y_pt: f32,
    /// 儲存格總寬（pt）。
    pub cell_w_pt: f32,
    /// 儲存格左內距（pt）。
    pub pad_left_pt: f32,
    /// 儲存格右內距（pt）。
    pub pad_right_pt: f32,
    /// 儲存格上內距（pt）。
    pub pad_top_pt: f32,
    /// 儲存格上框線寬度（pt；無框線＝0）。
    pub border_top_pt: f32,
    /// 儲存格左框線寬度（pt；無框線＝0）。
    pub border_left_pt: f32,
}

/// 建槽時的排版輸入快照（t_c2bbcb38：格內文字打字後重排的唯一資料來源）。
///
/// 為何要存：格內文字在排版層是**斷行當下的快照**（`CellBlockGeom::Text.lines`
/// 與切片 `CellText.text` 都是字串副本），而編輯面打字只改 `texts[para]`。
/// 表格內部段落「流失權」（其文字由切片繪製，不進正文流），於是打字後切片
/// 仍帶舊字串——OOXML 與 canonical model 都真實更新了，畫面卻零發射。修法
/// 就是在打字落地時以本快照重跑 [`layout_table`]（同一支、已通過全部金樣的
/// 排版管線），而不是另開第二條「只改字串」的捷徑路徑——捷徑必然與建槽路徑
/// 分岔（斷行、列高、vMerge、valign 全會走樣）。
///
/// `None`＝非 [`layout_table`] 產物（外部手搓的 `TableLayout`），刷新一律回
/// false＝誠實 noop（不虛構幾何）。
#[derive(Debug, Clone, PartialEq)]
pub struct TableSrc {
    /// 建槽輸入（巢狀表在 `CellBlock::Table` 內，遞迴）。
    pub input: TableInput,
    /// 建槽可用寬（已鉗 ≥1pt 的生效值，重播必與建槽同值）。
    pub avail_w: f32,
    /// 建槽量測器（重播同尺，含 advance 尺與標點覆寫臂）。
    pub m: TextMeasurer,
    /// 建槽巢狀深度（重播同深度，`MAX_NEST_DEPTH` 判定復現）。
    pub depth: usize,
}

/// 表格完整排版（列帶分配完成；跨頁切片由 [`TableLayout::fragment`] 產出）。
///
/// 相等語義＝**幾何相同**（見下方手寫 `PartialEq`）；`src` 是重播用的輸入快取，
/// 不屬幾何身分，刻意不入比較。
#[derive(Debug, Clone)]
pub struct TableLayout {
    /// 表格左緣（相對可用區左緣：tblInd／jc 已計入）。
    pub x_off: f32,
    pub width: f32,
    /// 每列的行帶數（packer 直接拿去和分頁容量比較）。
    pub row_units: Vec<f32>,
    rows: Vec<RowGeom>,
    /// rows 前綴和：row_base[r] = 前 r 列的帶總和。
    row_base: Vec<u32>,
    pub total_bands: u32,
    line_h: f32,
    /// M1-band：格內一行文字所佔帶數（=`TableInput::line_ref_bands` 夾 ≥1）。
    /// 粗尺（未細化）＝1，與舊「一行＝一帶」口徑逐位元組相同。
    line_ref: u32,
    /// 建槽輸入快照（t_c2bbcb38；見 [`TableSrc`]）。
    /// 裝箱：`TableSrc` 含整份 `TableInput`，就地內嵌會把 `CellBlock::Table`
    /// 撐爆 `clippy::large_enum_variant`（本結構是巢狀表列成員，尺寸敏感）。
    src: Option<Box<TableSrc>>,
}

/// 以文件序走訪 `input` 的所有文字 block（巢狀表在其所屬格內**原位**遞迴，
/// 與 engine 側 `table_map::table_input` 的映射序逐字一致）。只有「序號命中
/// **且**現值等於 `expect_old`」才換字——雙重身分驗證是索引漂移的煞車：
/// 對不上就一格都不動（誠實 noop），絕不把字寫進錯的格子。
///
/// 座標系＝「表內第幾個文字 block（文件序）」，與扁平段落索引逐一對號
/// （`para_start + i`）——解析器對 `w:p` 用單一計數器（自閉合 `<w:p/>` 兩邊
/// 都不計），表格子樹內的段落索引天然連續，故「block 序＝段內偏移」成立。
fn retext_walk(
    input: &mut TableInput,
    cursor: &mut usize,
    target: usize,
    expect_old: &str,
    new_text: &str,
    touched: &mut bool,
    depth: usize,
) {
    for row in input.rows.iter_mut() {
        for cell in row.cells.iter_mut() {
            let mut text_i = 0usize;
            for b in cell.blocks.iter_mut() {
                match b {
                    CellBlock::Text(t) => {
                        if *cursor == target && *t == expect_old && *t != new_text {
                            *t = new_text.to_string();
                            *touched = true;
                            // run 級標注同步退場：整段置換後舊碼點區間不再
                            // 可信（`layout_table` 有 `to <= 段長` 的 debug
                            // 斷言，硬留會炸）。清空＝退回單樣式發射，與
                            // engine 側 `replace_paragraph_text`「新文字全
                            // 進首個有字 run、其餘清空」的契約同源。
                            if let Some(spans) = cell.run_spans.get_mut(text_i) {
                                spans.clear();
                            }
                        }
                        *cursor += 1;
                        text_i += 1;
                    }
                    CellBlock::Table(n) => {
                        if depth < MAX_NEST_DEPTH {
                            retext_walk(
                                n,
                                cursor,
                                target,
                                expect_old,
                                new_text,
                                touched,
                                depth + 1,
                            );
                        }
                    }
                    CellBlock::Image { .. } => {}
                }
            }
        }
    }
}

/// `PartialEq` 語義＝**幾何與內容相同**（切片／排版輸出的身分），故刻意排除
/// `src`：`src` 只是「能否重播」的輸入快取（t_c2bbcb38），兩條來源不同、宣告
/// 預設不同（如 `cell_margins: None` vs `Some(0)`）而產出逐位元組相同幾何的表，
/// 在既有防回歸斷言（`zero_vertical_margins_match_undeclared_geometry`）裡必須
/// 判等——把快取納入比較會讓那些斷言假紅。
impl PartialEq for TableLayout {
    fn eq(&self, other: &Self) -> bool {
        self.x_off == other.x_off
            && self.width == other.width
            && self.row_units == other.row_units
            && self.rows == other.rows
            && self.row_base == other.row_base
            && self.total_bands == other.total_bands
            && self.line_h == other.line_h
            && self.line_ref == other.line_ref
    }
}

impl TableLayout {
    /// 表內第 `text_idx` 個文字 block（文件序）由 `expect_old` 換成
    /// `new_text`，並以**建槽快照**重播整條排版管線（t_c2bbcb38：格內打字後
    /// 切片文字的正確性來源）。
    ///
    /// 為何重播而非就地改字串：`CellText.text` 只是斷行結果的副本，就地改
    /// 會跳過斷行、列高、vMerge 餘額、valign 位移——那正是「改了卻不對」的
    /// 第二條路徑。重播走的是與建槽同一支 [`layout_table`]（全部金樣驗證過），
    /// 巢狀表在快照內原位換字、由外層重排自然重建，零第二實作。
    ///
    /// 回傳：`true`＝已實質變動並完成重排；`false`＝序號越界／現值不等於
    /// `expect_old`（索引漂移，煞車）／新舊同字／無快照（非 [`layout_table`]
    /// 產物，外部手搓的幾何）——四者皆零擾動。
    pub fn retext_block(&mut self, text_idx: usize, expect_old: &str, new_text: &str) -> bool {
        // 取走輸入快取（不另拷貝：打字是逐字元高頻路徑，一次深拷貝就夠）。
        let mut stored = match self.src.take() {
            Some(s) => s,
            None => return false,
        };
        let mut cursor = 0usize;
        let mut touched = false;
        retext_walk(
            &mut stored.input,
            &mut cursor,
            text_idx,
            expect_old,
            new_text,
            &mut touched,
            stored.depth,
        );
        if !touched {
            // 序號越界／現值不等於 `expect_old`（索引漂移煞車）／新舊同字／
            // 無快照 ⇒ 原物放回，零擾動。
            self.src = Some(stored);
            return false;
        }
        let (avail_w, m, depth) = (stored.avail_w, stored.m, stored.depth);
        // `line_h` 取本槽生效值（`layout_table` 內部 `.max(1.0)` 冪等，重播同尺）。
        let line_h = self.line_h;
        let fresh = layout_table(&stored.input, avail_w, line_h, &m, depth);
        *self = fresh;
        true
    }

    /// 以建槽輸入快照在新的可用寬／行高／字級下重排表格（`LayoutEngine::update_params` 用）。
    /// 無快照（外部手搓幾何）時回傳 false、不動現況。
    pub(crate) fn relayout(&mut self, avail_w: f32, line_h: f32, font_size_pt: f32) -> bool {
        let Some(stored) = self.src.take() else {
            return false;
        };
        let m = TextMeasurer::with_scale_and_punct(
            font_size_pt,
            stored.m.advance_scale(),
            stored.m.punct_arm(),
        );
        let fresh = layout_table(&stored.input, avail_w, line_h, &m, stored.depth);
        *self = fresh;
        true
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() || self.total_bands == 0
    }

    /// R1-d 刀 1：本次建槽輸入是否與本槽**建槽快照**全軸相符——相符者
    /// [`layout_table`] 必然產出逐位元組相同的幾何，呼叫端可直接搬運本槽
    /// （免重排版）。
    ///
    /// 可證性：[`layout_table`] 是 `(input, avail_w, line_h, m, depth)` 的純
    /// 函數（除 `U4F_TABLE_LINEH_BUGGY` 回塞鎖，呼叫端已閘），而 t_c2bbcb38 起
    /// `src` 把這五個輸入**原樣**存在槽內（`retext_block` 的復用資料來源）。
    /// 故「輸入全軸相等 ⇒ 輸出相等」直接由純函數性質成立，不靠約定。
    ///
    /// 保守口徑（任一對不上即回 false ⇒ 呼叫端全量重建）：
    /// - `src` 缺＝非 [`layout_table`] 產物（外部手搓幾何）；
    /// - `depth` 不同（巢狀深度影響 `MAX_NEST_DEPTH` 判定）；
    /// - `avail_w`／`line_h`／量測器 `m`（字級＋K7 advance 尺＋標點臂）任一變；
    /// - `input` 本體不同（含格內文字、框線／內距查表、條件底紋、K17 撐列
    ///   地板、R32 wrap 推下——全在 `TableInput` 內，`PartialEq` 逐欄覆蓋）。
    ///
    /// `TableInput` 是 `#[derive(PartialEq)]` 的資料欄位組合（無浮點容差問題：
    /// 兩側都由同一組換算從同一份 XML 產生，同輸入 ⇒ 同位元組）。
    pub fn same_layout_input(
        &self,
        input: &TableInput,
        avail_w: f32,
        line_h: f32,
        m: &TextMeasurer,
        depth: usize,
    ) -> bool {
        if std::env::var_os("R1D_SLOT_CARRY_BUGGY").is_some() {
            // 回塞鎖（完成閘門 3 鑑別）：恆等全量重建——考卷燈 2 必紅，證明
            // 它抓得到搬運路徑（比照 `R1B_PACK_CACHE_BUGGY` 先例）。
            return false;
        }
        match self.src.as_deref() {
            Some(s) => {
                s.input == *input
                    && s.avail_w == avail_w
                    && s.m == *m
                    && s.depth == depth
                    && self.line_h == line_h
            }
            None => false,
        }
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// `w:tblHeader` 表頭段列數（R2）：自列 0 起**連續**的 header 列數。
    /// Word 對非連續的 tblHeader 列不做部分重貼（§17.4.86 只重貼開頭連續段）。
    pub fn header_count(&self) -> usize {
        self.rows.iter().take_while(|r| r.header).count()
    }

    /// K10：取得指定儲存格（row, col）之幾何：(cell_x_in_table, cell_y_in_table, cell_w)。
    /// cell_x_in_table 已計入 self.x_off。
    pub fn cell_geom(&self, row: usize, col: usize) -> Option<(f32, f32, f32)> {
        if row >= self.rows.len() {
            return None;
        }
        let y: f32 = self.rows[..row]
            .iter()
            .map(|r| r.bands as f32 * self.line_h + r.extra_pt)
            .sum();
        let cell = self.rows[row].cells.get(col)?;
        Some((self.x_off + cell.x, y, cell.w))
    }

    /// G1：取得指定儲存格（row, col）之內容盒與框線內距幾何。
    pub fn cell_content_geom(&self, row: usize, col: usize) -> Option<CellContentGeom> {
        if row >= self.rows.len() {
            return None;
        }
        let y: f32 = self.rows[..row]
            .iter()
            .map(|r| r.bands as f32 * self.line_h + r.extra_pt)
            .sum();
        let cell = self.rows[row].cells.get(col)?;
        let border_top_pt = cell.edges[EDGE_TOP].as_ref().map_or(0.0, |p| p.width_pt);
        let border_left_pt = cell.edges[EDGE_LEFT].as_ref().map_or(0.0, |p| p.width_pt);
        Some(CellContentGeom {
            cell_x_pt: self.x_off + cell.x,
            cell_y_pt: y,
            cell_w_pt: cell.w,
            pad_left_pt: cell.text_x_off.max(0.0),
            pad_right_pt: cell.pad_right_pt.max(0.0),
            pad_top_pt: cell.pad_top_pt.max(0.0),
            border_top_pt,
            border_left_pt,
        })
    }

    /// 全域帶序 → (row, band) 游標（跨列跳帶用；越界＝(rows.len(), 0)）。
    /// `fragment(row, band, …)` 不代為跨列正規化 band，呼叫端先過此換算。
    fn cursor_at_band(&self, band: u32) -> (usize, u32) {
        let mut r = 0usize;
        while r < self.rows.len() {
            let base = self.row_base[r];
            if band < base + self.rows[r].bands {
                return (r, band - base);
            }
            r += 1;
        }
        (self.rows.len(), 0)
    }

    /// 產出「自 (row, band) 起、至多 `max_bands` 帶」的切片。
    /// 回傳 (切片, 下一游標 (row, band), 本切片實際帶數)。
    ///
    /// `whole_row_only=true`：列不拆（外層 packer 之外尚有整列需求用）。
    /// 巢狀表**不再**用此旗標——t_f5d47469 起子表按外層切片視窗換算的
    /// (inner_start, inner_budget) 逐帶切片（根因 5：整張重畫修復）。
    /// `page_left_pt`：可用區左緣（頁座標系），換算 `TableFrag::x_pt`。
    ///
    /// R2（`w:tblHeader` 逐切片重貼）：游標落在**續片**（非表首）且表頭連頭段
    /// 完整可放時，先原樣重貼表頭列（含 L2 run_spans 標注，frag_of_cell 全數
    /// 復用），重貼帶數計入本切片預算與 `used`（LO/Word 口徑：表頭吃頁面空間）。
    /// 首片 (0,0) 不另貼（表頭本來就在最前）；游標落在表頭段內部（表頭比頁高
    /// 的病態拆法）不重複貼，只續排。
    pub fn fragment(
        &self,
        row: usize,
        band: u32,
        max_bands: u32,
        whole_row_only: bool,
        page_left_pt: f32,
    ) -> (TableFrag, (usize, u32), u32) {
        let mut frag_rows: Vec<RowFrag> = Vec::new();
        let (mut r, mut b) = (row, band);
        let mut budget = max_bands.max(1);
        let mut used = 0u32;
        // R2 回塞鎖：R2_BUGGY=1 關閉逐切片重貼（紅燈必須倒，比照 L2_BUGGY 口徑）。
        let repeat_hdr = std::env::var("R2_BUGGY").is_err();
        let hc = self.header_count();
        if repeat_hdr && hc > 0 && !whole_row_only && (row, band) != (0, 0) && row >= hc {
            // 表頭列整列重貼不拆切片；預留 ≥1 帶給內容列（游標必須前進，
            // 否則 packer 死循環——M1 守門「重貼不得再扣列高預算兩次」：
            // 首片表頭走正常列路徑，僅**續片**才另計重貼帶數）。
            let hdr_budget = budget.saturating_sub(1);
            let mut hb = 0u32;
            for hr in 0..hc {
                let rg = &self.rows[hr];
                if hb + rg.bands > hdr_budget {
                    break; // 放不下整列表頭＝不貼此列（LO 同款從寬）
                }
                hb += rg.bands;
                let cells: Vec<CellFrag> = rg
                    .cells
                    .iter()
                    .map(|cg| {
                        frag_of_cell(
                            self,
                            cg,
                            SliceWin {
                                row: hr,
                                band: 0,
                                take: rg.bands,
                                starts_row: true,
                                ends_row: true,
                            },
                        )
                    })
                    .collect();
                frag_rows.push(RowFrag {
                    height_pt: rg.bands as f32 * self.line_h + rg.extra_pt,
                    band_start: 0,
                    row_index: hr,
                    ends_row: true,
                    starts_row: true,
                    cells,
                });
            }
            budget = budget.saturating_sub(hb);
            used += hb;
        }
        while r < self.rows.len() {
            let rg = &self.rows[r];
            if b >= rg.bands {
                r += 1;
                b = 0;
                continue;
            }
            // 切片只按預算取帶（分頁策略屬 packer：佔位行設計下所有列一律
            // 可行帶拆列）。`cantSplit` 的「整列搬頁」需要 packer 級 atomic
            // 組支援，列後續；v1 容許列在帶邊界拆開（模組頭明示的取捨）。
            let take = if whole_row_only {
                rg.bands - b
            } else if budget > 0 {
                (rg.bands - b).min(budget)
            } else {
                break;
            };
            let take = take.max(1);
            let starts_row = b == 0;
            let ends_row = b + take >= rg.bands;
            // 列高精確化：帶高總和＋列餘量（垂直邊距未滿帶的部分）。餘量
            // 集中在觸及列底的切片，確保跨頁各片高度和＝整列精確高度；
            // 零邊距時 extra_pt=0，與舊行為逐位元組相同。
            let mut h = take as f32 * self.line_h;
            if ends_row {
                h = (h + rg.extra_pt).max(0.0);
            }
            let cells: Vec<CellFrag> = rg
                .cells
                .iter()
                .map(|cg| {
                    frag_of_cell(
                        self,
                        cg,
                        SliceWin {
                            row: r,
                            band: b,
                            take,
                            starts_row,
                            ends_row,
                        },
                    )
                })
                .collect();
            frag_rows.push(RowFrag {
                height_pt: h,
                band_start: b,
                row_index: r,
                ends_row,
                starts_row,
                cells,
            });
            used += take;
            budget = budget.saturating_sub(take);
            b += take;
            if budget == 0 {
                break;
            }
        }
        // 游標正規化：停在「列末帶」與停在下列帶 0 同義，統一交後者。
        let (nr, nb) = if r < self.rows.len() && b >= self.rows[r].bands {
            (r + 1, 0)
        } else {
            (r, b)
        };
        let frag = TableFrag {
            x_pt: page_left_pt + self.x_off,
            y_pt: 0.0, // 排版器放置時蓋章（頁內絕對 y）
            width_pt: self.width,
            starts_table: row == 0 && band == 0,
            continues: nr < self.rows.len(),
            rows: frag_rows,
        };
        (frag, (nr, nb), used)
    }
}

/// 切片視窗參數（frag_of_cell 用）：列 r 內自帶 b 起取 take 帶。
#[derive(Clone, Copy)]
struct SliceWin {
    row: usize,
    band: u32,
    take: u32,
    starts_row: bool,
    ends_row: bool,
}

/// 一格在切片 (r, b..b+take) 內的顯示形態。
///
/// 流式堆疊模型（根因 4/5/6/7 修復）：格的 block 序列自「內容原點帶」
/// block0＋pad_top 起**依序累加**排布（段落逐帶、子表整塊），每個 block 只在其
/// 與切片視窗 `win0..win1` 相交的部分發射——文字逐帶裁、子表按剩餘帶預算切片
/// （外層視窗換算成子表的 (inner_start, inner_budget)，杜絕整張子表重畫）。
/// valign 以**整個 block 的列高**為基準且各切片一致，續頁不再重複疊加 pad。
fn frag_of_cell(tl: &TableLayout, cg: &CellGeom, w: SliceWin) -> CellFrag {
    let win0 = tl.row_base[w.row].saturating_add(w.band); // 切片視窗（全域帶）
    let win1 = win0.saturating_add(w.take);
    let mut edges = cg.edges.clone();
    if !w.starts_row {
        edges[EDGE_TOP] = None; // 列被拆頁處不補造橫線
    }
    if !w.ends_row {
        edges[EDGE_BOTTOM] = None;
    }
    // vMerge：block 內部橫線不出（head 底邊除單格 block 外不畫；continue 頂邊
    // 一律不畫，底邊只有末參加格保留——assign_merge_blocks 已把 head 底框
    // 搬給末格、把 head/中間格的對應邊清空）。
    let block0 = tl.row_base[cg.block_head_row];
    let mut texts = Vec::new();
    let mut nested = Vec::new();
    let mut images = Vec::new();
    if !matches!(cg.merge, Some((_, false))) {
        // 根因 6：valign 錨點＝整個 merge block 的列總高（非單頁切片高 w.h），
        // 且所有切片共用同一 shift——續頁不再錯位、不再重複疊加 pad_top。
        let block_bands = tl.row_base[cg.block_end_row]
            .saturating_add(tl.rows[cg.block_end_row].bands)
            .saturating_sub(block0);
        // 精確高度口徑：帶高總和＋各列餘量（垂直邊距未滿帶的部分）。
        let block_h_pt = block_bands as f32 * tl.line_h
            + tl.rows[cg.block_head_row..=cg.block_end_row]
                .iter()
                .map(|r| r.extra_pt)
                .sum::<f32>();
        let content_h_pt = cg.content_bands as f32 * tl.line_h + cg.extra_pt(tl.line_h);
        let shift = valign_shift(cg.valign, block_h_pt, content_h_pt);
        // 垂直邊距精確位移：帶原點仍以 quant_bands(ceil) 定位，內容起點再
        // 加回「精確 pt − 整帶 pt」的差（Δ≤0）。只在列首切片套用——跨頁
        // 續片沿用舊帶原點口徑，避免把內容推離切片（上邊距只在首段出現；
        // 這段帶邊界與精確 pt 的錯位待分頁器改精確座標時再收斂，TODO）。
        let pad_delta = if w.starts_row {
            cg.pad_top_pt - cg.pad_top_bands as f32 * tl.line_h
        } else {
            0.0
        };
        // 流式掃描：內容原點＋逐 block 累加（根因 2/3/4：max 並列假設→累加）。
        let mut cur = block0.saturating_add(cg.pad_top_bands);
        'blocks: for bg in &cg.blocks {
            match bg {
                CellBlockGeom::Text {
                    lines,
                    bands,
                    line_bands,
                    size_pt,
                    runs,
                    ord,
                } => {
                    let start = cur;
                    for ln in lines {
                        if cur >= win1 {
                            break 'blocks;
                        }
                        if cur >= win0 {
                            // L2-cellruns：block 級 run 標注 ∩ 本行碼點區間 →
                            // 行內局部座標（發射端直接按 [from,to) 切行內文字）。
                            // 空 runs＝整段單樣式（舊行為）；行內無交集亦為空。
                            let l_from = ln.char_offset;
                            let l_to = l_from + ln.text.chars().count();
                            let line_runs: Vec<CellRun> = if runs.is_empty() {
                                Vec::new()
                            } else {
                                runs.iter()
                                    .filter_map(|r| {
                                        let s = r.from.max(l_from);
                                        let e = r.to.min(l_to);
                                        (s < e).then(|| CellRun {
                                            from: s - l_from,
                                            to: e - l_from,
                                            flags: r.flags,
                                            size_pt: r.size_pt,
                                            color_argb: r.color_argb,
                                            // E-2：底線形態隨段透傳（交集不改形態）。
                                            underline: r.underline.clone(),
                                        })
                                    })
                                    .collect()
                            };
                            texts.push(CellText {
                                x_pt: cg.x + cg.text_x_off,
                                y_pt: (shift + pad_delta + (cur - win0) as f32 * tl.line_h)
                                    .max(0.0),
                                text: ln.text.clone(),
                                size_pt: *size_pt,
                                runs: line_runs,
                                // T4AA（格內 caret）三標注：canonical 段錨定
                                // ＋行首 cp＋行跨度帶數。座標換算仍全部走
                                // 繪製口徑（本檔零新尺），這裡只補「哪一段、
                                // 第幾個 cp、佔幾帶」的索引面。
                                text_ord: *ord,
                                char_offset: ln.char_offset,
                                bands: *line_bands,
                            });
                        }
                        // K6：逐 block 宣告行高（細尺下）或全域 lref（舊行為）。
                        cur = cur.saturating_add(*line_bands);
                    }
                    // bands 可多於 lines（空段佔帶）：游標補到 block 尾。
                    cur = cur.max(start.saturating_add(*bands));
                }
                CellBlockGeom::Table {
                    layout,
                    bands,
                    ord_base,
                } => {
                    let nb0 = cur;
                    let nb1 = cur.saturating_add(*bands);
                    // 根因 5：子表只在與切片視窗相交的帶段發射——外層
                    // win0..win1 換算成子表的 (inner_start, inner_budget)，
                    // 完全在視窗外＝整塊不發射（第 2 頁不再從頭重畫子表）。
                    if nb1 > win0 && nb0 < win1 {
                        let vis0 = nb0.max(win0);
                        let vis1 = nb1.min(win1);
                        // 根因 7：子表左緣加本格左內邊距（cg.text_x_off，
                        // 預設 5.4pt），不再貼死外層格左框線。
                        let (sr, sb) = layout.cursor_at_band(vis0 - nb0);
                        let (mut f, _, _) = layout.fragment(
                            sr,
                            sb,
                            (vis1 - vis0).max(1),
                            false,
                            cg.x + cg.text_x_off,
                        );
                        // T4AA：子表切片的 text_ord 是**子表自身樹序**，加
                        // ord_base 換算成外層樹序（巢狀在巢狀由函式內遞迴
                        // 逐層累加），發射端與 caret 反查據此一路加到根槽。
                        shift_frag_ords(&mut f, *ord_base);
                        nested.push((shift + pad_delta + (vis0 - win0) as f32 * tl.line_h, f));
                    }
                    cur = nb1;
                }
                CellBlockGeom::Image { w_pt, h_pt, bands } => {
                    // 跨頁切片（同子表根因 5 策略）：只在與切片視窗相交的
                    // 帶段發射，Rect 高＝可見帶段（續頁不重複整張）。
                    let ib0 = cur;
                    let ib1 = cur.saturating_add(*bands);
                    if ib1 > win0 && ib0 < win1 {
                        let vis0 = ib0.max(win0);
                        let vis1 = ib1.min(win1);
                        // extent 高與帶量化取小者（帶向上取整的餘量不虛構成圖）。
                        let full_h = h_pt.min(*bands as f32 * tl.line_h);
                        let frac = (vis1 - vis0) as f32 / *bands as f32;
                        images.push(CellImage {
                            x_pt: cg.x + cg.text_x_off,
                            y_pt: (shift + pad_delta + (vis0 - win0) as f32 * tl.line_h).max(0.0),
                            w_pt: *w_pt,
                            h_pt: full_h * frac,
                        });
                    }
                    cur = ib1;
                }
            }
        }
    }
    CellFrag {
        x_pt: cg.x,
        w_pt: cg.w,
        edges,
        fill_argb: cg.fill_argb,
        texts,
        nested,
        images,
    }
}

fn valign_shift(v: Valign, frag_h: f32, content_h: f32) -> f32 {
    match v {
        Valign::Top => 0.0,
        Valign::Center => ((frag_h - content_h) * 0.5).max(0.0),
        Valign::Bottom => (frag_h - content_h).max(0.0),
    }
}

// ---------------------------------------------------------------------------
// 主函數：TableInput → TableLayout
// ---------------------------------------------------------------------------

const DEFAULT_SIDE_MARGIN_PT: f32 = 5.4; // 108 twip（Word TableNormal 預設）
/// 巢狀表深度上限（防惡意深巢狀爆堆疊；超過即略過子表——老實不虛構）。
const MAX_NEST_DEPTH: usize = 8;
/// 單表最大欄數上限（防惡意 gridSpan/grid_pt 觸發天量分配或 OOM）。
const MAX_TABLE_COLS: usize = 1024;

/// 高度→帶數量化（ceil，至少 0）＋上限鉗制（t_c1fb4c69 S1-4）：非有限值
/// （inf/NaN）與天量高度一律鉗到 [`MAX_PAGE_BANDS`]，負值歸 0——`as u32`
/// 直轉在病態輸入下會溢出/爆量，拖垮切片與分頁迴圈。正常輸入與
/// `(h/line_h).ceil() as u32` 逐位元組同值（golden 鐵律）。
fn quant_bands(h_pt: f32, line_h: f32) -> u32 {
    let b = (h_pt / line_h).ceil();
    if !b.is_finite() {
        return crate::MAX_PAGE_BANDS;
    }
    (b.max(0.0) as u32).min(crate::MAX_PAGE_BANDS)
}

/// 精確垂直邊距鉗制（S1-4 同口徑）：非有限值歸 0，負值歸 0，天量值鉗到
/// [`MAX_PAGE_BANDS`] 個帶高——避免 `f32::MAX` 之類病態值讓列高／繪製
/// 座標變成 inf，同時與 `quant_bands` 的帶數上限保持一致。
fn clamp_margin_pt(v: f32, line_h: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    v.max(0.0).min(crate::MAX_PAGE_BANDS as f32 * line_h)
}

/// 排版一張表格。`avail_w`＝可用寬（pt；頂層＝版心寬，巢狀＝儲存格內寬）；
/// `line_h`＝行網格高度（pt）；`m`＝文字量測器；`depth`＝巢狀深度。
pub fn layout_table(
    input: &TableInput,
    avail_w: f32,
    line_h: f32,
    m: &TextMeasurer,
    depth: usize,
) -> TableLayout {
    // U4f 根因 A（跑版）：舊 `line_h.max(1.0)` 是 Phase3-1b（粗帶尺時代，帶尺
    // 恆 ≥16.8pt）的防呆鉗，當時恆等 noop。K6 帶尺細化後全域帶尺可低至 0.25pt
    // （用戶實測檔 0.69285715pt/帶），本鉗把表格**內部**帶尺無條件復辟成
    // 1pt/帶，而 pack_run 用**全域**帶尺換算切片 y 並按帶數計帳（lib.rs
    // pack_run FlowItem::Table 分支）——同一帶數、兩套單位：表格按 1pt/帶畫高、
    // 按 0.69pt/帶計帳 ⇒ 高度少計 30.7%，表格之後的正文行從「表格還沒畫完」
    // 的 y 起排 ⇒ 表格列與正文段同 y 區交疊發射（用戶截圖實態）。
    // 修法＝表格內部帶尺與全域同源（嚴禁平行另造尺）；防呆改擋非有限/非正值
    // （原鉗的真正防呆語義），細帶尺原樣穿透。粗帶尺（≥1pt）路徑逐位元組不變。
    // 回塞鎖（比照 R2_BUGGY／R6_CLIP_BUGGY 口徑）：`U4F_TABLE_LINEH_BUGGY=1`
    // ⇒ 整支退回修前 `max(1.0)` 復辟 ⇒ u4f 燈 1／燈 2 必紅（鑑別力證據）。
    let buggy_revert = std::env::var_os("U4F_TABLE_LINEH_BUGGY").is_some();
    let line_h = if !line_h.is_finite() || line_h <= 0.0 {
        1.0
    } else if buggy_revert {
        line_h.max(1.0)
    } else {
        line_h
    };
    // M1-band：格內一行文字的帶數（細尺下＝宣告行高等分份數；粗尺＝1＝舊行為）。
    let lref = input.line_ref_bands.clamp(1, crate::MAX_PAGE_BANDS);
    let avail_w = if avail_w.is_finite() {
        avail_w.max(1.0)
    } else {
        1.0
    };
    let cols = resolve_columns(input, avail_w);
    let width = cols.iter().sum::<f32>().max(1.0);
    let x_off = table_x_off(input, width, avail_w);

    // ---- pass 1：逐格斷行＋邊框/填色/邊距解析（欄位座標先定） ----
    let n_rows = input.rows.len();
    // T4AA（格內 caret）：本表輸入樹的文字 block 文件序游標，**跨列跨格
    // 連續**（與 [`retext_walk`] 逐字同口徑：`Text` 計 1 含協定填充段、
    // `Table` 遞迴計子樹全數、`Image` 不計；深度超限跳過的子表照計，因
    // retext_walk 對快照原樹仍計）。`TableSlot.para_start ＋ 本游標值＝
    // canonical 段索引（table_locator_json 同一索引空間，PM 定案第 1 條）。
    let mut ord_cursor = 0usize;
    let mut rows: Vec<RowGeom> = Vec::with_capacity(n_rows);
    for (ri, row) in input.rows.iter().enumerate() {
        let n_cells = row.cells.len().max(1);
        let mut col_cursor = 0usize;
        let mut cells: Vec<CellGeom> = Vec::with_capacity(row.cells.len());
        for (ci, cell) in row.cells.iter().enumerate() {
            let span = (cell.grid_span.max(1) as usize)
                .min(cols.len().saturating_sub(col_cursor))
                .max(1);
            let x: f32 = cols[..col_cursor].iter().sum();
            let mut w: f32 = cols[col_cursor..(col_cursor + span).min(cols.len())]
                .iter()
                .sum();
            if w <= 0.0 {
                // 無 grid 且首列推導失敗時兜底：tcW → 平均分配。
                w = cell
                    .width
                    .map(|s| s.resolve(avail_w).min(avail_w).max(1.0))
                    .unwrap_or_else(|| (avail_w / n_cells as f32).max(1.0));
            }
            let col = col_cursor;
            col_cursor = (col_cursor + span).min(cols.len());

            let margins = resolve_margins(
                cell.margins.as_ref(),
                input.cell_margins.as_ref(),
                input.style_cell_margins.as_ref(),
            );
            let inner_w = (w - margins.left - margins.right).max(8.0);
            // 垂直邊距雙軌：精確 pt 供內容起點與列高（Word／LO 口徑），
            // 量化帶數供分頁容量；垃圾值一律先鉗上限（S1-4 同口徑）。
            let pad_top_pt = clamp_margin_pt(margins.top, line_h);
            let pad_bottom_pt = clamp_margin_pt(margins.bottom, line_h);
            let pad_top_bands = quant_bands(pad_top_pt, line_h);
            let pad_bottom_bands = quant_bands(pad_bottom_pt, line_h);
            // 級聯字級（t_5dfc8ac7）：有宣告→本格斷行按自身尺量測（None＝
            // 全域 m，既有檔案逐位元組不變）。
            // K7-cal：格內水平尺（None/1.0＝沿用全域尺＝舊行為）。
            let cell_adv = cell.text_advance_scale.unwrap_or(1.0);
            // E1-C 卡 C：格內標點覆寫臂（None/0＝舊行為；與 cell_adv 同段同族）。
            let cell_arm = cell.text_punct_arm.unwrap_or(crate::PUNCT_ARM_NONE);
            let cell_m = match cell.text_size_pt {
                Some(s) if s > 0.0 => TextMeasurer::with_scale_and_punct(s, cell_adv, cell_arm),
                _ if cell_adv != 1.0 || cell_arm != crate::PUNCT_ARM_NONE => {
                    TextMeasurer::with_scale_and_punct(m.size_pt(), cell_adv, cell_arm)
                }
                _ => *m,
            };

            // 格內 block 流式堆疊（根因 1/2/3）：段落與子表按文件序逐塊排版，
            // 帶高**累加**而非 max()。ECMA-376 §17.4.66 要求「以子表結尾的 tc
            // 必須補一個空 w:p」——該尾部空段（最後一個 block、文字空、且前方
            // 有子表）是協定填充，**不佔帶高**；填錯會把 7 份正常檔案與 golden
            // 全多撐 1 帶（評審陷阱，測試鎖死）。
            let mut blocks: Vec<CellBlockGeom> = Vec::new();
            // run_spans 以「文字 block 出現序」為尺：text 分支專用游標。
            let mut text_i = 0usize;
            // K6：文字 block 的逐行帶數——有宣告行高且已細化時按
            // `round(宣告行高／帶尺)`，否則落全域 `lref`（舊行為）。
            let line_bands_for = |idx: usize| -> u32 {
                match cell.text_line_h_pt.get(idx) {
                    Some(h) if lref > 1 && h.is_finite() && *h > 0.0 => {
                        let v = (*h / line_h).round();
                        if !v.is_finite() {
                            crate::MAX_PAGE_BANDS
                        } else {
                            (v.max(1.0) as u32).min(crate::MAX_PAGE_BANDS)
                        }
                    }
                    _ => lref,
                }
            };
            if cell.blocks.is_empty() {
                // 合成空 block（空格外殼）：無 canonical 段落可錨，ord 誠實
                // None——caret 反查對它回 None，絕不把游標錯掛到別的段。
                blocks.push(CellBlockGeom::Text {
                    lines: break_lines("", inner_w, &cell_m),
                    bands: lref,
                    line_bands: lref,
                    size_pt: cell.text_size_pt,
                    runs: Vec::new(),
                    ord: None,
                });
            } else {
                let has_table = cell.blocks.iter().any(|b| matches!(b, CellBlock::Table(_)));
                let last_i = cell.blocks.len() - 1;
                for (bi, b) in cell.blocks.iter().enumerate() {
                    match b {
                        CellBlock::Text(t) => {
                            let filler = has_table && bi == last_i && t.trim().is_empty();
                            // T4AA：協定填充段（ECMA-376 §17.4.66 的尾部空
                            // w:p）是**真實段落**——它在 canonical 索引空間佔
                            // 一個位置（retext_walk 對它照計），故 ord 照發、
                            // cursor 照進；只是不佔帶高（bands=0）。
                            let ord = ord_cursor;
                            ord_cursor += 1;
                            if filler {
                                blocks.push(CellBlockGeom::Text {
                                    lines: Vec::new(),
                                    bands: 0,
                                    line_bands: lref,
                                    size_pt: cell.text_size_pt,
                                    runs: Vec::new(),
                                    ord: Some(ord),
                                });
                            } else {
                                let ls = break_lines(t, inner_w, &cell_m);
                                // K6：細尺下按本段宣告行高佔帶；無宣告／
                                // 未細化＝lref（M1 口徑，粗尺＝1 舊行為）。
                                let line_bands = line_bands_for(text_i);
                                let bands = u32::try_from(ls.len().max(1))
                                    .unwrap_or(u32::MAX)
                                    .saturating_mul(line_bands);
                                // run 標注（L2-cellruns）：run_spans 以「文字
                                // block 出現序」為尺（跳過非文字 block），
                                // 缺位＝空＝單樣式舊行為。
                                let spans = cell
                                    .run_spans
                                    .get(text_i)
                                    .filter(|v| !v.is_empty())
                                    .cloned()
                                    .unwrap_or_default();
                                if !spans.is_empty() {
                                    debug_assert!(
                                        spans.iter().all(|r| r.to <= t.chars().count()),
                                        "run_spans 越界（畸形輸入）：{t:?}"
                                    );
                                }
                                blocks.push(CellBlockGeom::Text {
                                    lines: ls,
                                    bands,
                                    line_bands,
                                    size_pt: cell.text_size_pt,
                                    runs: spans,
                                    ord: Some(ord),
                                });
                            }
                            text_i += 1;
                        }
                        CellBlock::Table(n) => {
                            // T4AA：子樹在**外層樹**佔用連續 ord 區間（起點＝
                            // 當前游標，長度＝子樹文字 block 數，與
                            // retext_walk 對快照原樹的計數逐字同口徑）。深度
                            // 超限跳過幾何時游標照進——否則後方 block 的 ord
                            // 會錯掛到子樹段號上。
                            let ord_base = ord_cursor;
                            if depth < MAX_NEST_DEPTH {
                                ord_cursor += count_text_blocks(n, depth + 1);
                                let nl = layout_table(n, inner_w, line_h, m, depth + 1);
                                let bands = nl.total_bands.max(1);
                                blocks.push(CellBlockGeom::Table {
                                    layout: nl,
                                    bands,
                                    ord_base,
                                });
                            }
                            // 深度超限：老實略過子表（不虛構幾何）。
                        }
                        CellBlock::Image { w_pt, h_pt } => {
                            // 圖片＝atomic block：帶高 ceil(h/line_h)（至少 1，
                            // 鉗上限 S1-4）；寬只縮不放大（超出可用寬＝老實鉗進
                            // 格寬，不虛構溢出）。
                            let h_clamped = if h_pt.is_finite() { h_pt.max(0.0) } else { 0.0 };
                            let w_clamped = if w_pt.is_finite() {
                                w_pt.min(inner_w).max(1.0)
                            } else {
                                1.0
                            };
                            let bands = quant_bands(h_clamped, line_h).max(1);
                            blocks.push(CellBlockGeom::Image {
                                w_pt: w_clamped,
                                h_pt: h_clamped,
                                bands,
                            });
                        }
                    }
                }
            }
            // 帶數總和也鉗上限：單邊 margin 已各自鉗制，但「上＋內容＋下」
            // 相加仍可能越過 MAX_PAGE_BANDS（病態輸入），一併收斂。
            let content_bands = pad_top_bands
                .saturating_add(
                    blocks
                        .iter()
                        .map(|b| b.bands())
                        .fold(0u32, u32::saturating_add),
                )
                .saturating_add(pad_bottom_bands)
                .clamp(1, crate::MAX_PAGE_BANDS);

            let edges = resolve_cell_edges(cell, input, ri, ci, n_rows, n_cells);
            cells.push(CellGeom {
                col,
                col_span: span,
                x,
                w,
                text_x_off: margins.left,
                pad_top_bands,
                pad_bottom_bands,
                pad_top_pt,
                pad_bottom_pt,
                pad_right_pt: clamp_margin_pt(margins.right, line_h),
                blocks,
                content_bands,
                edges,
                fill_argb: parse_fill(cell.fill.as_deref()),
                valign: match cell.valign.as_deref() {
                    Some("center") => Valign::Center,
                    Some("bottom") => Valign::Bottom,
                    _ => Valign::Top,
                },
                merge: cell.vmerge.map(|restart| (usize::MAX, restart)), // 序號 pass 2 填
                block_head_row: ri,
                block_end_row: ri,
                block_tail: false,
            });
        }
        rows.push(RowGeom {
            bands: 1,
            extra_pt: 0.0,
            cant_split: row.cant_split,
            header: row.header,
            cells,
        });
    }

    // ---- pass 2：vMerge block（串接文字＋邊框搬移） ----
    assign_merge_blocks(&mut rows);

    // ---- pass 3：列高（自然高＋trHeight＋vMerge 餘額補列） ----
    let mut tl = TableLayout {
        x_off,
        width,
        row_units: Vec::new(),
        rows,
        row_base: Vec::new(),
        total_bands: 0,
        line_h,
        line_ref: lref,
        // t_c2bbcb38：留存建槽輸入（打字落地時重播同一條排版管線的資料來源）。
        // 僅頂層表（depth == 0）保留快照：巢狀表重播由外層快照遞迴重建，不逐層深拷貝。
        src: if depth == 0 {
            Some(Box::new(TableSrc {
                input: input.clone(),
                avail_w,
                m: *m,
                depth,
            }))
        } else {
            None
        },
    };
    compute_row_heights(&mut tl, input);
    tl.rebuild_base();
    tl
}

/// 找 vMerge block（同欄 col==c 且同跨欄數 col_span==head_span 參與合併）：
/// - head（restart）：保留自身 block 序列；底框搬給末參加格（block 底邊），
///   自身底邊清空。
/// - continue：清空自身 blocks（ECMA-376＋LO ground truth：continue
///   格內容在渲染時被忽略——實測 LO 不顯現 continue 段落，串接顯示是錯的）；
///   頂邊清空；末參加格 block_tail=true 並承接 head 底框。
fn assign_merge_blocks(rows: &mut [RowGeom]) {
    struct ActiveMerge {
        block: usize,
        head_row: usize,
        head_cell: usize,
        col_span: usize,
        last_row: usize,
        cont_cells: Vec<(usize, usize)>,
    }

    // continue 格內容在渲染時被忽略（ECMA-376）：不需串接參加格段落；
    // head 保留自身 block 序列，content_bands 維持 pass1 值。
    let finalize = |rows: &mut [RowGeom], m: ActiveMerge| {
        let head = m.head_row;
        let last = m.last_row;
        let block = m.block;
        // block 底邊交給末格（末格無明確底邊時繼承 head 底邊）；head 自身底邊清空（內部橫線不畫）。
        let bottom = {
            let hg = &mut rows[head].cells[m.head_cell];
            hg.merge = Some((block, true));
            hg.block_head_row = head;
            hg.block_end_row = last;
            hg.block_tail = last == head;
            let bottom = hg.edges[EDGE_BOTTOM].clone();
            if last > head {
                hg.edges[EDGE_BOTTOM] = None;
            }
            bottom
        };
        if let Some(&(_, last_cell)) = m.cont_cells.last() {
            let tg = &mut rows[last].cells[last_cell];
            if tg.edges[EDGE_BOTTOM].is_none() {
                tg.edges[EDGE_BOTTOM] = bottom;
            }
        }
        for (rr, ci) in m.cont_cells {
            let g = &mut rows[rr].cells[ci];
            g.merge = Some((block, false));
            g.block_head_row = head;
            g.block_end_row = last;
            g.block_tail = rr == last;
            g.blocks.clear();
            g.content_bands = g.pad_top_bands.saturating_add(g.pad_bottom_bands).max(1);
            g.edges[EDGE_TOP] = None; // block 內部橫線
            if rr != last {
                g.edges[EDGE_BOTTOM] = None;
            }
        }
    };

    let n_rows = rows.len();
    let max_col = rows
        .iter()
        .flat_map(|r| r.cells.iter().map(|g| g.col))
        .max()
        .map(|m| m + 1)
        .unwrap_or(0);
    let mut active: Vec<Option<ActiveMerge>> = (0..max_col).map(|_| None).collect();
    let mut next_block = 0usize;

    for r in 0..n_rows {
        let n_cells = rows[r].cells.len();
        for ci in 0..n_cells {
            let (c, col_span, merge) = {
                let g = &rows[r].cells[ci];
                (g.col, g.col_span, g.merge)
            };
            if let Some(done) = active[c].take_if(|m| m.last_row + 1 < r) {
                finalize(rows, done);
            }
            match merge {
                Some((_, true)) => {
                    if active[c].as_ref().is_some_and(|m| m.head_row == r) {
                        continue;
                    }
                    if let Some(done) = active[c].take() {
                        finalize(rows, done);
                    }
                    let block = next_block;
                    next_block += 1;
                    active[c] = Some(ActiveMerge {
                        block,
                        head_row: r,
                        head_cell: ci,
                        col_span,
                        last_row: r,
                        cont_cells: Vec::new(),
                    });
                }
                Some((_, false)) => {
                    if let Some(m) = active[c].as_mut() {
                        if m.last_row + 1 == r && m.col_span == col_span {
                            m.last_row = r;
                            m.cont_cells.push((r, ci));
                        }
                    }
                }
                None => {
                    if let Some(done) =
                        active[c].take_if(|m| m.last_row + 1 == r && m.col_span == col_span)
                    {
                        finalize(rows, done);
                    }
                }
            }
        }
    }
    for done in active.into_iter().flatten() {
        finalize(rows, done);
    }
}

/// 列高分配：自然帶高＝非 continue 格的最大 content_bands；
/// trHeight atLeast 取大、exact 以宣告為準；vMerge block 不足額平均分給 continue 列。
fn compute_row_heights(tl: &mut TableLayout, input: &TableInput) {
    let line_h = tl.line_h;
    let line_ref = tl.line_ref.max(1);
    for (ri, rg) in tl.rows.iter_mut().enumerate() {
        // 自然帶高仍取非 continue 格的最大 content_bands（分頁容量）；
        // 精確高度另取「content_bands×line_h＋格餘量」的最大值，差額記在
        // 列的 extra_pt——垂直邊距因此以 pt 貢獻列高，不再被 ceil 撐大。
        // M1-band：自然地板＝**一行文字**（細尺下＝line_ref 帶，非 1 帶；
        // 粗尺 line_ref=1 時與舊值逐位元組相同）。
        let mut natural = line_ref;
        let mut natural_pt = line_ref as f32 * line_h;
        for g in rg
            .cells
            .iter()
            .filter(|g| !matches!(g.merge, Some((_, false))))
            // vMerge head（跨多行列）的內容對**整個 merge 塊**負責，不是
            // 首列（ECMA-376＋LO ground truth：tdf127814 首欄旋轉文字豎排
            // 滿全表，首列仍 15.75pt）；不足額由尾部的 vMerge 餘額補列邏輯
            // 平均分配。單行塊（block_end_row==block_head_row）無 continue
            // 列可補，維持計入首列自然高（舊行為不變）。
            .filter(|g| !matches!(g.merge, Some((_, true))) || g.block_end_row == g.block_head_row)
        {
            natural = natural.max(g.content_bands);
            natural_pt = natural_pt.max(g.content_bands as f32 * line_h + g.extra_pt(line_h));
        }
        let mut bands = natural;
        let mut extra = natural_pt - natural as f32 * line_h;
        if let Some(row) = input.rows.get(ri) {
            if let Some(h) = row.height_pt {
                // 帶量化鉗上限（S1-4）：垃圾 trHeight 不得量化出天量帶數。
                let need = quant_bands(h, line_h);
                if row.height_exact {
                    // exact 以宣告為準（沿用既有「ceil 後帶高」口徑）。
                    bands = need.max(1);
                    extra = 0.0;
                } else {
                    // atLeast（含無 rule 屬性預設）：宣告高是**地板不是天花板**
                    // （LO 實測 tdf127814：列內文字折 3 行仍佔滿宣告 15.75pt，
                    // 27 列×15.0＝LO pitch）。vMerge 塊的格內容被 continue 列
                    // 吸收後自然高可低於宣告（首列實測 3 帶 < ceil(15.75)＝5 帶），
                    // 舊 `need > bands` 才抬的條件漏掉此情形→每列欠 2 帶、
                    // 28 列共欠 56 帶虛構出第 3 頁。粗尺下 natural 地板 ≥
                    // ceil(h) 恆成立（1 帶 ≥ 16.8pt、宣告列高 ≤16.8 時同值），
                    // 此修正為細尺專屬；exact 支路不動（鐵律）。
                    bands = bands.max(need);
                    extra = (natural_pt - bands as f32 * line_h).max(0.0);
                }
            }
        }
        // K17：錨定框撐列地板（grow = posV + eff_h，規格 docs/k18-lo-rowgrow-
        // calibration.md §6；engine 層算好送入）。**地板不是天花板**：只在
        // 高於自然高時抬升（比照 trHeight atLeast 紀律，絕不壓低）。精確
        // 口徑：bands/extra 同步換算（ceil 帶數＋負餘量，與垂直邊距同款），
        // 橫線 y＝bands×line_h＋extra 直接命中 posV+eff_h＋ε（ε≤0.6 由紅燈
        // ±1 容差吸收，勿把 ε 寫進實作——K18 §6 防過度擬合警示）。
        if let Some(grow) = input
            .rows
            .get(ri)
            .and_then(|r| r.grow_floor_pt)
            .filter(|g| g.is_finite() && *g > 0.0)
        {
            let grow = grow.min(crate::MAX_PAGE_BANDS as f32 * line_h);
            let cur_pt = bands as f32 * line_h + extra;
            if grow > cur_pt + 0.01 {
                let need = quant_bands(grow, line_h);
                bands = need.max(bands);
                extra = grow - bands as f32 * line_h;
            }
        }
        rg.bands = bands;
        rg.extra_pt = extra;
    }
    // vMerge 餘額：head 內容帶高 > 參加列帶高總和→餘額補到 continue 列。
    // 直接使用 assign_merge_blocks 以 (col, col_span) 精確定出的 block_end_row。
    let heads: Vec<(usize, usize, u32)> = tl
        .rows
        .iter()
        .enumerate()
        .flat_map(|(r, rg)| {
            rg.cells.iter().filter_map(move |g| {
                matches!(g.merge, Some((_, true))).then_some((r, g.block_end_row, g.content_bands))
            })
        })
        .collect();
    for (head, last, need) in heads {
        if last <= head || last >= tl.rows.len() {
            continue;
        }
        let sum: u32 = tl.rows[head..=last]
            .iter()
            .map(|g| g.bands)
            .fold(0u32, u32::saturating_add);
        if need > sum {
            let extra = need - sum;
            let k = (last - head) as u32;
            let share = extra / k;
            let rem = extra % k;
            for row in tl.rows.iter_mut().skip(head + 1).take(last - head) {
                row.bands = row.bands.saturating_add(share);
            }
            tl.rows[last].bands = tl.rows[last].bands.saturating_add(rem);
        }
    }
}

impl TableLayout {
    fn rebuild_base(&mut self) {
        self.row_base = Vec::with_capacity(self.rows.len());
        let mut acc = 0u32;
        for rg in &self.rows {
            self.row_base.push(acc);
            acc = acc.saturating_add(rg.bands);
        }
        self.total_bands = acc;
        self.row_units = self.rows.iter().map(|r| r.bands as f32).collect();
    }
}

// ---------------------------------------------------------------------------
// 欄寬、x 偏移、邊距、框線
// ---------------------------------------------------------------------------

/// 欄寬分配：tblGrid 優先（總寬≠宣告寬→等比縮放）；無 grid→首列 tcW 推導；
/// 都没有→單欄佔滿。最後總寬 > 可用寬→等比壓回（不越版心）。
///
/// K28（幽靈網格欄）：解析器把 `w:tblGridChange`（修訂歷史網格）內層欄一併
/// 收進 `t.grid`，`w:tblGrid` 有效欄數可 **多於** 各列實際使用欄數（Σ
/// `w:gridSpan` 最大值）——多出的「幽靈欄」不得參與 `w:tblW` 等比歸一。
/// LO 25.8 ground truth（詳 `docs/k28-mixed-break.md`）：用戶檔 §七預算表
/// （併入後 12×1560、列用 6、tblW 9360）LO 格線 raw 78.0pt／欄；`RA001-
/// Tracked-Revisions-01/02`（併入後 6 欄用 3、tblW 8970＝直屬和≠併入和）
/// LO 6 頁＝raw 節距態（舊歸一 k＝0.5 灌水 7 頁）。修復前我方把**全欄**
/// 歸一到宣告寬（12 欄→每欄 39pt、內寬 21pt）⇒ 拉丁/數字 atom 比行寬寬
/// ⇒ KP 緊急切分逐字鋸開（用戶 11/01 截圖 `Clo/udfl`、`$10./00`、逐字
/// 直排）。處方＝**先截斷（取前 N 欄）＋幽靈態跳過等比歸一**（一般表
/// N＝欄數 ⇒ 既有路徑逐位元組不變；corpus 400 檔 A/B 頁數僅 RA001 兩檔
/// 變動 7→6＝LO）。`K28_GHOST_GRID_BUGGY=1` 回退全欄歸一舊路徑（紅燈
/// k28 燈 6 回塞鎖）。
fn resolve_columns(input: &TableInput, avail_w: f32) -> Vec<f32> {
    let mut cols: Vec<f32> = Vec::new();
    // K28：幽靈網格欄態（僅 tblGrid 路徑可判；回塞鎖下視同非幽靈）。
    let mut ghost = false;
    if !input.grid_pt.is_empty() {
        cols = input
            .grid_pt
            .iter()
            .take(MAX_TABLE_COLS)
            .map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 })
            .collect();
        let n_used = input
            .rows
            .iter()
            .map(|r| {
                r.cells
                    .iter()
                    .map(|c| (c.grid_span.max(1) as usize).min(MAX_TABLE_COLS))
                    .fold(0usize, usize::saturating_add)
                    .min(MAX_TABLE_COLS)
            })
            .max()
            .unwrap_or(0)
            .min(cols.len());
        if n_used > 0 && n_used < cols.len() && std::env::var_os("K28_GHOST_GRID_BUGGY").is_none() {
            ghost = true;
            cols.truncate(n_used);
        }
    } else if let Some(row0) = input.rows.first() {
        let n_cols: usize = row0
            .cells
            .iter()
            .map(|c| (c.grid_span.max(1) as usize).min(MAX_TABLE_COLS))
            .fold(0usize, usize::saturating_add)
            .min(MAX_TABLE_COLS);
        if n_cols > 0 {
            cols = vec![0.0; n_cols];
            let mut idx = 0usize;
            for cell in &row0.cells {
                if idx >= n_cols {
                    break;
                }
                let span = (cell.grid_span.max(1) as usize).min(MAX_TABLE_COLS);
                if let Some(w) = cell.width {
                    let wpt = w.resolve(avail_w);
                    let wpt = if wpt.is_finite() { wpt.max(1.0) } else { 1.0 };
                    for k in 0..span {
                        if idx + k < n_cols {
                            cols[idx + k] = wpt / span as f32;
                        } else {
                            break;
                        }
                    }
                }
                idx = idx.saturating_add(span);
            }
            if cols.iter().sum::<f32>() <= 0.0 {
                cols = vec![avail_w / n_cols as f32; n_cols];
            }
        }
    }
    if cols.is_empty() {
        cols = vec![avail_w];
    }
    if let Some(w) = input.width {
        let target = w.resolve(avail_w);
        let natural: f32 = cols.iter().sum();
        // K28：幽靈態跳過等比歸一——LO 對「有效網格欄＞已用欄」的表按 raw
        // gridCol 排版（用戶檔 §七表 raw 78.0pt≠歸一 39pt；RA001 raw
        // [158.1,105.6,184.8]pt≠歸一 50%）。非幽靈態維持舊路徑逐位元組。
        if !ghost && target > 1.0 && natural > 1.0 && (target - natural).abs() > 0.5 {
            let k = target / natural;
            for c in cols.iter_mut() {
                *c *= k;
            }
        }
    }
    let total: f32 = cols.iter().sum();
    // K7-wrapwidth：無宣告 `w:tblW`（auto/缺）時 LO **不壓自然寬**——格線總寬
    // 超版心照排（置中越界；fdo68607 鐵證：LO 格線 30.1/580.9，自然 550.8pt
    // 原封不動）。壓回 avail 會縮窄儲存格內寬（fdo68607 右欄 414.2→405.9pt）
    // → 早換行 → 頁數膨脹。宣告寬（dxa/pct）維持舊路徑（含上面等比縮放）。
    let k7_buggy = std::env::var("K7_WRAP_WIDTH_BUGGY").is_ok();
    if total > avail_w && total > 0.0 && (input.width.is_some() || k7_buggy) {
        let k = avail_w / total;
        for c in cols.iter_mut() {
            *c *= k;
        }
    }
    cols
}

/// K7c：tblInd「視為無縮排」容差（pt）。1 twip＝0.05pt 是 OOXML 整數網格
/// 的最小非零值（`w:w` 以 twip 計，round-trip 後縮排必然落在 0.05pt 整數倍
/// 上，不會出現亞 twip 真值），取 2 twip＝0.1pt 做容差：低於此值的顯式
/// tblInd 在 LO/Word 視覺上不可辨（0.05pt≪1px），若仍用 `== 0.0` 精確比較
/// 會造成位移函數在 ind 0→0.05 處 20pt 級階躍（K7 均分臂整臂失效）。
const INDENT_EPS_PT: f32 = 0.1;

fn table_x_off(input: &TableInput, width: f32, avail_w: f32) -> f32 {
    // K7c-2：負 tblInd 合法（Word 常以負縮排讓表格對齊正文邊界外側，
    // corpus 命中 8 檔，如 tdf102466 −9.15pt）——不再 `.max(0.0)` 截斷。
    let ind = input.indent_pt.unwrap_or(0.0);
    let ind_none = ind.abs() < INDENT_EPS_PT;
    match input.justify.as_deref() {
        // K7c-1：center 超寬（width＞avail_w）時置中偏移為**負值**，允許
        // 越界——LO/Word 口徑：center 必左右對稱越界。舊式 `.max(0.0)` 把
        // 負偏移截 0 → 貼左緣單邊右溢，且與 K7 未宣告 jc 自然寬均分臂方向
        // 倒置（宣告 center 的貼左、沒宣告的反而置中）。K7c-2 後 ind 可為
        // 負：縮排顯式時（|ind|≧容差）以 ind 為準（max(ind) 語義保留），
        // 否則純置中。right 同族口徑取捨：右緣釘版心右界（avail−width），
        // 超寬時往**左**溢出、不再被 `.max(0.0)`／`.max(ind)` 鉗回貼左
        // （LO 對 right 超寬表同樣兩側外溢、以右界為準）。
        Some("center") => {
            let c = (avail_w - width) * 0.5;
            if ind_none {
                c
            } else {
                c.max(ind)
            }
        }
        Some("right") => {
            let r = avail_w - width;
            if ind_none {
                r
            } else {
                r.max(ind)
            }
        }
        // K7-wrapwidth：無宣告寬的自然寬表超版心時，LO 把越界量**左右均分**
        // （fdo68607 鐵證：自然 550.8pt、版心 540pt，格線 30.1/580.9＝兩側
        // 各越界 ~5.4pt；我方舊路逕貼左緣＝整表右移半個越界量）。僅預設
        // 左對齊且無顯式 tblInd（容差比較，見 INDENT_EPS_PT；舊 `== 0.0`
        // 精確比較讓 1 twip 縮排整臂失效——K7c-2）時套用（宣告寬表走上兩支路）。
        // K7_WRAP_WIDTH_BUGGY=1 回塞舊徑（貼左緣），紅燈 k7_wrap_width 必紅。
        _ if width > avail_w
            && ind_none
            && input.width.is_none()
            && std::env::var("K7_WRAP_WIDTH_BUGGY").is_err() =>
        {
            (avail_w - width) * 0.5
        }
        // K7c-2：負 ind 直送（左移越界合法）；正值維持「不越右版心」舊鉗制。
        _ => {
            if ind < 0.0 {
                ind
            } else {
                ind.min(avail_w.max(0.0))
            }
        }
    }
}

struct SolvedMargins {
    top: f32,
    left: f32,
    bottom: f32,
    right: f32,
}

/// K23 回塞鎖：`K23_STYLE_CELL_MAR_BUGGY=1` ⇒ 樣式級 `w:tblCellMar` 整級不參與
/// 級聯（回退「tcMar ＞ tblPr 直宣告 ＞ ECMA 預設」的舊三級）。測試進程內不設
/// env（避免平行污染），由外部執行驗證（紅燈 k23 燈 3 必紅）。
fn style_cell_mar_enabled() -> bool {
    std::env::var_os("K23_STYLE_CELL_MAR_BUGGY").is_none()
}

/// 邊距級聯（逐側）：直接 `w:tcMar` ＞ `w:tblPr/w:tblCellMar` ＞
/// 表格樣式級 `w:tblCellMar`（K23；回塞鎖關掉此級）＞ ECMA 預設。
fn resolve_margins(
    cell: Option<&CellMarginInput>,
    table: Option<&CellMarginInput>,
    style: Option<&CellMarginInput>,
) -> SolvedMargins {
    let style = if style_cell_mar_enabled() {
        style
    } else {
        None
    };
    let side = |c: Option<f32>, t: Option<f32>, s: Option<f32>, dflt: f32| {
        c.or(t).or(s).unwrap_or(dflt).max(0.0)
    };
    SolvedMargins {
        top: side(
            cell.and_then(|c| c.top),
            table.and_then(|t| t.top),
            style.and_then(|s| s.top),
            0.0,
        ),
        left: side(
            cell.and_then(|c| c.left),
            table.and_then(|t| t.left),
            style.and_then(|s| s.left),
            DEFAULT_SIDE_MARGIN_PT,
        ),
        bottom: side(
            cell.and_then(|c| c.bottom),
            table.and_then(|t| t.bottom),
            style.and_then(|s| s.bottom),
            0.0,
        ),
        right: side(
            cell.and_then(|c| c.right),
            table.and_then(|t| t.right),
            style.and_then(|s| s.right),
            DEFAULT_SIDE_MARGIN_PT,
        ),
    }
}

/// 儲存格四邊合成（宣告即贏：tc 有 `@w:val` 就到此為止，none 亦為有效宣告）。
/// 列/欄首末走 top/bottom/left/right 方位，內部走 inside_h/inside_v。
fn resolve_cell_edges(
    cell: &CellInput,
    input: &TableInput,
    ri: usize,
    ci: usize,
    n_rows: usize,
    n_cells: usize,
) -> [Option<Pen>; 4] {
    let tc = cell.borders.clone().unwrap_or_default();
    let first_row = ri == 0;
    let last_row = ri + 1 == n_rows;
    let first_col = ci == 0;
    let last_col = ci + 1 == n_cells;
    [
        edge(tc.top.as_ref(), input, first_row, true, true),
        edge(tc.left.as_ref(), input, first_col, false, true),
        edge(tc.bottom.as_ref(), input, last_row, true, false),
        edge(tc.right.as_ref(), input, last_col, false, false),
    ]
}

/// `own`＝tcBorders 該邊；`on_outer`＝該邊落在表格外框（true 用 tbl/style 的
/// 外框方位，false 用 inside 方位）。
fn edge(
    own: Option<&PenInput>,
    input: &TableInput,
    on_outer: bool,
    horizontal: bool,
    leading: bool,
) -> Option<Pen> {
    if let Some(p) = own {
        return solve_pen(p); // 宣告即贏（val=none → None）
    }
    let tbl = tbl_side(input.borders.as_ref(), on_outer, horizontal, leading);
    let st = tbl_side(input.style_borders.as_ref(), on_outer, horizontal, leading);
    tbl.or(st).and_then(solve_pen)
}

fn tbl_side(
    set: Option<&EdgeSetInput>,
    on_outer: bool,
    horizontal: bool,
    leading: bool,
) -> Option<&PenInput> {
    let s = set?;
    let side = if !on_outer {
        if horizontal {
            s.inside_h.as_ref()
        } else {
            s.inside_v.as_ref()
        }
    } else if horizontal {
        if leading {
            s.top.as_ref()
        } else {
            s.bottom.as_ref()
        }
    } else if leading {
        s.left.as_ref()
    } else {
        s.right.as_ref()
    };
    side.filter(|p| p.val.is_some())
}

/// 原字串 → Pen；val 缺/none/nil/hidden → None（不畫）。
pub fn solve_pen(p: &PenInput) -> Option<Pen> {
    match p.val.as_deref() {
        None | Some("none") | Some("nil") | Some("hidden") => return None,
        Some(_) => {}
    }
    let sz =
        p.sz.as_deref()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(4.0);
    let width_pt = (sz / 8.0).max(0.25);
    let dash = match p.val.as_deref()? {
        "dashed" | "dashSmallGap" | "dashedEmphasis" | "longDash" | "heavyDash" => {
            Some("3 2".to_string())
        }
        "dotted" | "dotDash" | "dotDotDash" | "dottedEmphasis" | "roundDot" => {
            Some("1 2".to_string())
        }
        _ => None,
    };
    Some(Pen {
        width_pt,
        color_argb: parse_color(p.color.as_deref()),
        dash,
    })
}

fn parse_color(c: Option<&str>) -> u32 {
    match c {
        None | Some("auto") => 0xFF00_0000,
        Some(s) => parse_hex6(s)
            .map(|rgb| 0xFF00_0000 | rgb)
            .unwrap_or(0xFF00_0000),
    }
}

fn parse_fill(f: Option<&str>) -> Option<u32> {
    let s = f?;
    if s.eq_ignore_ascii_case("auto") {
        return None;
    }
    parse_hex6(s).map(|rgb| 0xFF00_0000 | rgb)
}

fn parse_hex6(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

// ---------------------------------------------------------------------------
// 測試
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn measurer() -> TextMeasurer {
        TextMeasurer::new(12.0)
    }

    fn cell(text: &str) -> CellInput {
        CellInput {
            blocks: vec![CellBlock::Text(text.to_string())],
            ..Default::default()
        }
    }

    fn simple_input() -> TableInput {
        TableInput {
            grid_pt: vec![100.0, 100.0],
            rows: vec![
                RowInput {
                    cells: vec![cell("甲"), cell("乙")],
                    ..Default::default()
                },
                RowInput {
                    cells: vec![cell("丙"), cell("丁")],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn columns_from_grid_scale_to_declared_width_and_cap_avail() {
        let mut inp = simple_input();
        inp.width = Some(WidthSpec::Pt(300.0));
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!((t.width - 300.0).abs() < 0.01, "宣告 300pt 等比放大");
        let mut inp2 = simple_input();
        inp2.width = Some(WidthSpec::Pt(1000.0));
        let t2 = layout_table(&inp2, 400.0, 16.8, &measurer(), 0);
        assert!((t2.width - 400.0).abs() < 0.01, "超出可用寬被壓回");
    }

    #[test]
    fn width_pct_resolves_against_avail() {
        let mut inp = simple_input();
        inp.width = Some(WidthSpec::Pct(50.0));
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!((t.width - 200.0).abs() < 0.01, "50% 可用寬＝200pt");
    }

    #[test]
    fn no_grid_falls_back_to_first_row_tcw() {
        let mut inp = simple_input();
        inp.grid_pt.clear();
        inp.rows[0].cells[0].width = Some(WidthSpec::Pt(200.0));
        inp.rows[0].cells[1].width = Some(WidthSpec::Pt(100.0));
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!((t.width - 300.0).abs() < 0.01, "首列 tcW 推導 200+100");
    }

    #[test]
    fn no_grid_no_tcw_equal_divides() {
        let mut inp = simple_input();
        inp.grid_pt.clear();
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!((t.width - 400.0).abs() < 0.01, "無任何宣告→佔滿可用寬");
    }

    #[test]
    fn grid_span_cell_spans_columns_width() {
        let mut inp = simple_input();
        inp.rows[0].cells.truncate(1);
        inp.rows[0].cells[0].grid_span = 2;
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, 99, true, 72.0);
        let c = &f.rows[0].cells[0];
        assert!((c.w_pt - 200.0).abs() < 0.01, "跨兩欄＝200pt");
        assert!((c.x_pt - 0.0).abs() < 0.01);
    }

    #[test]
    fn row_bands_quantize_content_and_trheight_atleast() {
        let mut inp = simple_input();
        inp.rows[0].height_pt = Some(40.0); // 40/16.8 → ceil 3 帶
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.row_units[0], 3.0, "atLeast 取大");
        inp.rows[0].height_exact = true;
        inp.rows[0].height_pt = Some(8.0); // exact：以宣告為準（1 帶）
        let t2 = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert_eq!(t2.row_units[0], 1.0, "exact 以宣告為準");
    }

    #[test]
    fn cant_split_row_splits_like_others_until_packer_supports_atomic_rows() {
        // v1 取捨（模組頭）：cantSplit 的「整列搬頁」屬 packer 職責，占位行
        // 設計下尚未實作——切片層一律按帶拆列；flag 保留供 packer 後續使用。
        let mut inp = simple_input();
        inp.rows[0].cant_split = true;
        inp.rows[0].height_pt = Some(40.0); // 3 帶
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.row_units[0], 3.0);
        let (f, next, used) = t.fragment(0, 0, 1, false, 72.0);
        assert_eq!(used, 1, "v1：預算 1 帶就取 1 帶");
        assert_eq!(next, (0, 1));
        // whole_row_only（巢狀表路徑）仍保證整列輸出。
        let (f2, next2, used2) = t.fragment(0, 0, 1, true, 72.0);
        assert_eq!(used2, 3);
        assert_eq!(next2, (1, 0));
        assert!(f2.rows[0].ends_row && f.rows[0].starts_row);
    }

    #[test]
    fn splittable_row_splits_at_band_window() {
        let mut inp = simple_input();
        inp.rows[0].height_pt = Some(40.0); // 3 帶
        inp.borders = Some(EdgeSetInput {
            top: Some(PenInput {
                val: Some("single".into()),
                ..Default::default()
            }),
            ..Default::default()
        });
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.row_units[0], 3.0);
        let (f, next, used) = t.fragment(0, 0, 2, false, 72.0);
        assert_eq!(used, 2, "受容量限制只取 2 帶");
        assert_eq!(next, (0, 2), "游標停在列 0 帶 2");
        assert!(!f.rows[0].ends_row);
        assert!(
            f.rows[0].cells[0].edges[EDGE_TOP].is_some(),
            "列頂切片保留頂邊"
        );
        let (f2, _, _) = t.fragment(0, 2, 5, false, 72.0);
        assert!(
            f2.rows[0].cells[0].edges[EDGE_TOP].is_none(),
            "列中切片不畫頂邊"
        );
    }

    #[test]
    fn borders_resolution_order_and_none() {
        let mut inp = simple_input();
        inp.borders = Some(EdgeSetInput {
            top: Some(PenInput {
                val: Some("single".into()),
                sz: Some("8".into()),
                color: Some("FF0000".into()),
            }),
            bottom: Some(PenInput {
                val: Some("single".into()),
                sz: Some("8".into()),
                color: None,
            }),
            left: Some(PenInput {
                val: Some("single".into()),
                sz: Some("8".into()),
                color: None,
            }),
            right: Some(PenInput {
                val: Some("single".into()),
                sz: Some("8".into()),
                color: None,
            }),
            inside_h: Some(PenInput {
                val: Some("dotted".into()),
                sz: Some("4".into()),
                color: None,
            }),
            inside_v: Some(PenInput {
                val: Some("dashed".into()),
                sz: Some("4".into()),
                color: None,
            }),
        });
        // 列0格0：tc 宣告 top=none——有效宣告，覆寫表格級單線（宣告即贏）。
        inp.rows[0].cells[0].borders = Some(EdgeSetInput {
            top: Some(PenInput {
                val: Some("none".into()),
                ..Default::default()
            }),
            ..Default::default()
        });
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, 99, true, 0.0);
        assert!(
            f.rows[0].cells[0].edges[EDGE_TOP].is_none(),
            "tc none 覆寫成功"
        );
        let top1 = f.rows[0].cells[1].edges[EDGE_TOP]
            .as_ref()
            .expect("第二格吃表格級單線");
        assert!((top1.width_pt - 1.0).abs() < 0.001, "sz=8 → 1pt");
        assert_eq!(top1.color_argb, 0xFFFF0000);
        let lv = f.rows[0].cells[1].edges[EDGE_LEFT]
            .as_ref()
            .expect("內部直線存在");
        assert_eq!(lv.dash.as_deref(), Some("3 2"), "dashed→dasharray");
        // 列間內部橫線（列1 頂邊＝內部→dotted）
        let ih = f.rows[1].cells[0].edges[EDGE_TOP]
            .as_ref()
            .expect("列1 頂邊是內部橫線");
        assert_eq!(ih.dash.as_deref(), Some("1 2"));
    }

    #[test]
    fn style_borders_are_lowest_precedence() {
        let mut inp = simple_input();
        inp.style_borders = Some(EdgeSetInput {
            inside_v: Some(PenInput {
                val: Some("single".into()),
                sz: Some("4".into()),
                color: None,
            }),
            ..Default::default()
        });
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, 99, true, 0.0);
        assert!(
            f.rows[0].cells[1].edges[EDGE_LEFT].is_some(),
            "樣式框線兜底"
        );
        assert!(
            f.rows[0].cells[0].edges[EDGE_TOP].is_none(),
            "無宣告→外框不畫"
        );
    }

    #[test]
    fn fill_parsed_to_argb() {
        let mut inp = simple_input();
        inp.rows[0].cells[0].fill = Some("D9E2F3".into());
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, 99, true, 0.0);
        assert_eq!(f.rows[0].cells[0].fill_argb, Some(0xFFD9E2F3));
    }

    #[test]
    fn nested_table_adds_height_and_is_emitted() {
        let mut inp = simple_input();
        let inner = TableInput {
            grid_pt: vec![40.0, 40.0],
            rows: vec![
                RowInput {
                    cells: vec![cell("內A"), cell("內B")],
                    ..Default::default()
                },
                RowInput {
                    cells: vec![cell("內C"), cell("內D")],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        inp.rows[0].cells[0]
            .blocks
            .push(CellBlock::Table(Box::new(inner)));
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(t.row_units[0] >= 2.0, "巢狀表把列撐高到 ≥2 帶");
        let (f, _, _) = t.fragment(0, 0, 99, true, 0.0);
        assert_eq!(f.rows[0].cells[0].nested.len(), 1);
        assert_eq!(f.rows[0].cells[0].nested[0].1.rows[0].cells.len(), 2);
    }

    #[test]
    fn vmerge_continue_cell_content_is_ignored() {
        // ECMA-376＋LO ground truth：vMerge continue 格的段落在渲染時被忽略，
        // 只有 restart 格內容顯現（實測 LO PDF：continue 文字不出現）。
        let mk = |restart: bool, text: &[&str]| CellInput {
            blocks: text
                .iter()
                .map(|s| CellBlock::Text(s.to_string()))
                .collect(),
            vmerge: Some(restart),
            ..Default::default()
        };
        let mut inp = TableInput {
            grid_pt: vec![100.0, 100.0],
            rows: vec![
                RowInput {
                    cells: vec![mk(true, &["合併甲"]), cell("右1")],
                    height_pt: Some(8.0),
                    height_exact: true, // 1 帶
                    ..Default::default()
                },
                RowInput {
                    cells: vec![mk(false, &["合併乙"]), cell("右2")],
                    height_pt: Some(8.0),
                    height_exact: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        inp.rows[0].height_exact = false;
        inp.rows[1].height_exact = false;
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, 99, true, 72.0);
        assert_eq!(f.rows.len(), 2);
        let all: Vec<&str> = f
            .rows
            .iter()
            .flat_map(|rf| rf.cells[0].texts.iter().map(|t| t.text.as_str()))
            .collect();
        assert!(all.contains(&"合併甲"), "restart 格內容顯現");
        assert!(
            !all.contains(&"合併乙"),
            "continue 格內容被忽略（ECMA-376），不得出現：{all:?}"
        );
        // continue 格不畫水平內邊。
        let last_row = &f.rows[f.rows.len() - 1];
        assert!(last_row.cells[0].edges[EDGE_TOP].is_none());
    }

    #[test]
    fn vmerge_extra_height_goes_to_continue_rows() {
        let mk = |restart: bool, text: &[&str]| CellInput {
            blocks: text
                .iter()
                .map(|s| CellBlock::Text(s.to_string()))
                .collect(),
            vmerge: Some(restart),
            ..Default::default()
        };
        let inp = TableInput {
            grid_pt: vec![100.0, 100.0],
            rows: vec![
                RowInput {
                    cells: vec![mk(true, &["一", "二", "三"]), cell("右1")],
                    height_pt: Some(8.0),
                    height_exact: true, // 1 帶
                    ..Default::default()
                },
                RowInput {
                    cells: vec![mk(false, &[]), cell("右2")],
                    height_pt: Some(8.0),
                    height_exact: true, // 1 帶
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.row_units[0], 1.0, "restart 列保持宣告高");
        assert_eq!(
            t.row_units[1], 2.0,
            "block 3 帶 > 參加列 2 帶→餘額補 continue"
        );
    }

    #[test]
    fn vmerge_bottom_edge_moves_from_head_to_tail() {
        let mk = |restart: bool| CellInput {
            blocks: vec![CellBlock::Text("x".into())],
            vmerge: Some(restart),
            borders: if restart {
                Some(EdgeSetInput {
                    bottom: Some(PenInput {
                        val: Some("thick".into()),
                        sz: Some("24".into()),
                        color: None,
                    }),
                    ..Default::default()
                })
            } else {
                None
            },
            ..Default::default()
        };
        let inp = TableInput {
            grid_pt: vec![100.0],
            rows: vec![
                RowInput {
                    cells: vec![mk(true)],
                    ..Default::default()
                },
                RowInput {
                    cells: vec![mk(false)],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, 99, true, 0.0);
        assert!(
            f.rows[0].cells[0].edges[EDGE_BOTTOM].is_none(),
            "head 底邊清空"
        );
        let bottom = f.rows[1].cells[0].edges[EDGE_BOTTOM]
            .as_ref()
            .expect("末格承接 block 底邊");
        assert!((bottom.width_pt - 3.0).abs() < 0.001, "thick sz=24 → 3pt");
    }

    #[test]
    fn valign_center_offsets_text_down() {
        let mut inp = simple_input();
        inp.rows[0].height_pt = Some(100.0); // ~6 帶
        inp.rows[0].cells[0].valign = Some("center".into());
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, 99, true, 0.0);
        let top_text = f.rows[0].cells[1].texts[0].y_pt;
        let mid_text = f.rows[0].cells[0].texts[0].y_pt;
        assert!(
            mid_text > top_text,
            "center 應低於 top：{mid_text} vs {top_text}"
        );
    }

    #[test]
    fn empty_cell_still_occupies_one_band() {
        let mut inp = simple_input();
        inp.rows[0].cells[0].blocks.clear();
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(t.row_units[0] >= 1.0);
    }

    #[test]
    fn empty_table_is_empty() {
        let t = layout_table(&TableInput::default(), 400.0, 16.8, &measurer(), 0);
        assert!(t.is_empty());
    }

    #[test]
    fn justify_center_offsets_table() {
        let mut inp = simple_input();
        inp.justify = Some("center".into());
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(
            (t.x_off - 100.0).abs() < 0.01,
            "200 寬置中於 400 可用寬 → x=100"
        );
    }

    /// K7c-1：center 超版心自然寬表→置中**負偏移**保留（左右對稱越界）。
    /// 舊式 `.max(0.0)` 截 0→x_off=0 貼左單邊右溢＝紅。
    #[test]
    fn k7c_center_oversized_keeps_negative_offset() {
        let mut inp = simple_input(); // grid 200pt
        inp.grid_pt = vec![300.0, 300.0]; // 自然 600pt ＞ 400 版心
        inp.justify = Some("center".into());
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(
            (t.x_off + 100.0).abs() < 0.01,
            "600 寬置中於 400：(400-600)/2 = -100（左右各越界 100pt），實得 {}",
            t.x_off
        );
    }

    /// K7c-1（right 臂口徑取捨）：right 超版心→右緣釘版心右界（x=avail−width
    /// 為負、往左溢出），不再被 `.max(0.0)` 鉗回貼左。
    #[test]
    fn k7c_right_oversized_pins_right_edge() {
        let mut inp = simple_input();
        inp.grid_pt = vec![250.0, 250.0]; // 自然 500pt
        inp.justify = Some("right".into());
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(
            (t.x_off + 100.0).abs() < 0.01,
            "500 寬 right 於 400：右緣釘 400、左溢 → x=-100，實得 {}",
            t.x_off
        );
    }

    /// K7c-2：合法負 tblInd（宣告寬表預設左對齊）→ x_off 負值直送。
    /// 舊 `ind.max(0.0)` 吞負縮排→0 貼左＝紅（corpus 負 tblInd 8 檔）。
    #[test]
    fn k7c_negative_indent_shifts_left() {
        let mut inp = simple_input();
        inp.grid_pt = vec![150.0, 150.0]; // 300pt＜400，走預設臂
        inp.indent_pt = Some(-18.0);
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(
            (t.x_off + 18.0).abs() < 0.01,
            "tblInd −18pt 應左移 18pt，實得 {}",
            t.x_off
        );
    }

    /// K7c-2（容差）：1 twip＝0.05pt 微縮排仍屬「無顯式縮排」→K7 自然寬
    /// 均分臂生效。舊 `== 0.0` 精確比較→整臂失效→x=0.05pt（20pt 級階躍）＝紅。
    #[test]
    fn k7c_sub_tolerance_indent_keeps_even_split() {
        let mut inp = simple_input();
        inp.grid_pt = vec![280.0, 280.0]; // 自然 560pt ＞ 400
        inp.indent_pt = Some(0.05); // 1 twip
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(
            (t.x_off + 80.0).abs() < 0.01,
            "0.05pt 縮排應仍在容差內→均分越界 (400-560)/2=-80，實得 {}",
            t.x_off
        );
    }

    /// K7c-2（邊界）：縮排 ≥ 容差（0.1pt）視為顯式→走預設臂（負值左移）。
    #[test]
    fn k7c_indent_at_tolerance_counts_as_explicit() {
        let mut inp = simple_input();
        inp.grid_pt = vec![280.0, 280.0];
        inp.indent_pt = Some(-0.2); // 4 twip：超容差
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(
            (t.x_off + 0.2).abs() < 0.01,
            "−0.2pt（超容差）顯式縮排→預設臂直送，實得 {}",
            t.x_off
        );
    }

    #[test]
    fn fragment_carries_page_coordinates_and_flags() {
        let t = layout_table(&simple_input(), 400.0, 16.8, &measurer(), 0);
        let (f, next, used) = t.fragment(1, 0, 1, false, 72.0);
        assert_eq!(used, 1);
        assert_eq!(next, (2, 0), "末列之後游標出界＝表排完");
        assert!(!f.starts_table && !f.continues);
        assert!((f.x_pt - 72.0).abs() < 0.01, "可用區左緣傳入");
    }

    #[test]
    fn long_cell_text_grows_row_bands() {
        let mut inp = simple_input();
        inp.rows[0].cells[0].blocks = vec![CellBlock::Text(
            "這是一段很長很長需要斷行很多次才會排完的中文段落文字內容".repeat(4),
        )];
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(t.row_units[0] > 1.0, "長文斷行撐高列帶");
        // 斷出的每一行都要落在切片裡
        let (f, _, _) = t.fragment(0, 0, t.total_bands, false, 0.0);
        let n_frag_lines = f.rows.iter().map(|r| r.cells[0].texts.len()).sum::<usize>();
        let n_geom_lines = t.total_bands as usize; // 此表只有列0 撐高
        assert!(n_frag_lines >= 2 && n_frag_lines <= n_geom_lines);
    }

    // ---------------- t_f5d47469：儲存格流式 block ＋ 表格疊印七點根因鎖 ----------------

    /// 1×1 外殼表，單格內容自訂（跨頁/流式測試共用）。
    fn shell_table(cell: CellInput) -> TableInput {
        TableInput {
            grid_pt: vec![300.0],
            width: Some(WidthSpec::Pt(300.0)),
            rows: vec![RowInput {
                cells: vec![cell],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// 單欄 n 列子表（每列 1 帶；「內{off+i}」文字供跨頁/多表比對）。
    fn inner_table(rows: usize) -> TableInput {
        inner_table_at(0, rows)
    }

    fn inner_table_at(off: usize, rows: usize) -> TableInput {
        TableInput {
            grid_pt: vec![80.0],
            width: Some(WidthSpec::Pt(80.0)),
            rows: (0..rows)
                .map(|i| RowInput {
                    cells: vec![cell(&format!("內{}", off + i))],
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn cell_mixed_paragraphs_and_nested_table_do_not_overlap() {
        // 根因 1/2/4：單格內 Text → Table → Text 三段，各 block y 嚴格遞增、
        // 互不重疊（評審骨架 A-2；子表高 4 帶＝4×16.8＝67.2pt）。
        let c = CellInput {
            blocks: vec![
                CellBlock::Text("Title Before Table".into()),
                CellBlock::Table(Box::new(inner_table(4))),
                CellBlock::Text("Footer After Table".into()),
            ],
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, u32::MAX, true, 0.0);
        let fc = &f.rows[0].cells[0];
        assert_eq!(fc.texts.len(), 2, "兩段文字都要發射");
        assert_eq!(fc.nested.len(), 1, "子表發射一次");
        let text_before_y = fc.texts[0].y_pt;
        let nested_y = fc.nested[0].0;
        let text_after_y = fc.texts[1].y_pt;
        let nested_h = fc.nested[0].1.rows.iter().map(|r| r.height_pt).sum::<f32>();
        assert!(
            nested_y >= text_before_y + 16.8 - 0.01,
            "子表必須在 Title 之下：{nested_y} vs {text_before_y}"
        );
        assert!(
            text_after_y >= nested_y + nested_h - 0.01,
            "Footer 必須在整張子表之下：{text_after_y} vs {nested_y}+{nested_h}"
        );
        // 帶高＝累加：1(Title)＋4(子表)＋1(Footer)＝6 帶（無 pad 宣告）。
        assert_eq!(t.row_units[0], 6.0, "垂直累加而非 max 並列");
    }

    #[test]
    fn two_nested_tables_in_one_cell_stack_vertically() {
        // 根因 3：同格兩張子表必須 `+=` 累加（max 假設會整張重疊）。
        let c = CellInput {
            blocks: vec![
                CellBlock::Table(Box::new(inner_table_at(0, 3))),
                CellBlock::Table(Box::new(inner_table_at(3, 2))),
            ],
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.row_units[0], 5.0, "3 帶＋2 帶＝5 帶（max 誤設會得 3）");
        let (f, _, _) = t.fragment(0, 0, u32::MAX, true, 0.0);
        let fc = &f.rows[0].cells[0];
        assert_eq!(fc.nested.len(), 2);
        let (y1, f1) = &fc.nested[0];
        let (y2, f2) = &fc.nested[1];
        let h1 = f1.rows.iter().map(|r| r.height_pt).sum::<f32>();
        assert!(*y2 >= *y1 + h1 - 0.01, "第二張子表必須排在第一張之下");
        // 第二張確實是「內3/內4」而非第一張的重畫。
        let t2: Vec<&str> = f2
            .rows
            .iter()
            .flat_map(|r| r.cells[0].texts.iter().map(|t| t.text.as_str()))
            .collect();
        assert_eq!(t2, vec!["內3", "內4"], "第二張子表內容不得是第一張重畫");
    }

    #[test]
    fn cross_page_container_slices_nested_table_by_window() {
        // 根因 5（最致命）：外層跨頁時，子表只在視窗內的列被發射，第 2 頁
        // 不得出現子表第 0 列重複，第 1 頁子表不得衝破切片底。
        // 構造：段前 1＋子表 6＋段後 1＝8 帶；切片預算 3 帶 → 3 頁。
        let c = CellInput {
            blocks: vec![
                CellBlock::Text("段前".into()),
                CellBlock::Table(Box::new(inner_table(6))),
                CellBlock::Text("段後".into()),
            ],
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.total_bands, 8);
        let mut cur = (0usize, 0u32);
        let mut slices = Vec::new();
        while cur.0 < t.row_count() {
            let (f, next, used) = t.fragment(cur.0, cur.1, 3, false, 72.0);
            if used == 0 {
                break;
            }
            slices.push(f);
            if next == cur {
                break;
            }
            cur = next;
        }
        assert_eq!(slices.len(), 3, "8 帶÷3 → 3 片");
        // 切片 0（帶 0..3）：段前＋子表帶 0..2（內0/內1）。
        let s0c = &slices[0].rows[0].cells[0];
        let s0_inner: Vec<&str> = s0c
            .nested
            .iter()
            .flat_map(|(_, nf)| {
                nf.rows
                    .iter()
                    .flat_map(|r| r.cells[0].texts.iter().map(|t| t.text.as_str()))
            })
            .collect();
        assert_eq!(s0_inner, vec!["內0", "內1"], "第 1 片只發射視窗內的子表列");
        let s0_nested_bottom = s0c.nested[0].0
            + s0c.nested[0]
                .1
                .rows
                .iter()
                .map(|r| r.height_pt)
                .sum::<f32>();
        assert!(
            s0_nested_bottom <= slices[0].rows[0].height_pt + 0.01,
            "子表不得衝破切片底：{s0_nested_bottom} vs {}",
            slices[0].rows[0].height_pt
        );
        // 切片 1（帶 3..6＝內2/內3/內4，段前佔帶 0）：無「內0/內1」重畫。
        let s1c = &slices[1].rows[0].cells[0];
        let s1_inner: Vec<&str> = s1c
            .nested
            .iter()
            .flat_map(|(_, nf)| {
                nf.rows
                    .iter()
                    .flat_map(|r| r.cells[0].texts.iter().map(|t| t.text.as_str()))
            })
            .collect();
        assert_eq!(
            s1_inner,
            vec!["內2", "內3", "內4"],
            "第 2 片只接排視窗內子表列"
        );
        assert!(
            !s1_inner.contains(&"內0"),
            "跨頁續片重複子表頭列＝根因 5 復發：{s1_inner:?}"
        );
        // 切片 2（帶 6..8）：子表帶 6..7（內6？不存在→內5）＋段後。
        let s2c = &slices[2].rows[0].cells[0];
        let s2_inner: Vec<&str> = s2c
            .nested
            .iter()
            .flat_map(|(_, nf)| {
                nf.rows
                    .iter()
                    .flat_map(|r| r.cells[0].texts.iter().map(|t| t.text.as_str()))
            })
            .collect();
        assert_eq!(s2_inner, vec!["內5"]);
        assert_eq!(s2c.texts.last().map(|t| t.text.as_str()), Some("段後"));
    }

    #[test]
    fn trailing_empty_para_after_nested_table_occupies_no_band() {
        // ECMA-376 §17.4.66 陷阱鎖死：以子表結尾的 tc 必補空 w:p——該協定填充
        // 段落**不佔帶高**（若 +1 會把 7 份正常檔與 golden 全撐高 1 帶）。
        let with_filler = CellInput {
            blocks: vec![
                CellBlock::Table(Box::new(inner_table(2))),
                CellBlock::Text(String::new()), // §17.4.66 強制填充
            ],
            ..Default::default()
        };
        let t = layout_table(&shell_table(with_filler), 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.row_units[0], 2.0, "尾部空段不佔帶：只算子表 2 帶");
        // 但「子表＋非空尾段」與「子表＋中間空段」都必須如實佔帶。
        let real_tail = CellInput {
            blocks: vec![
                CellBlock::Table(Box::new(inner_table(2))),
                CellBlock::Text("尾註".into()),
            ],
            ..Default::default()
        };
        let t2 = layout_table(&shell_table(real_tail), 400.0, 16.8, &measurer(), 0);
        assert_eq!(t2.row_units[0], 3.0, "非空尾段照樣佔 1 帶");
        let mid_empty = CellInput {
            blocks: vec![
                CellBlock::Text("上".into()),
                CellBlock::Text(String::new()),
                CellBlock::Table(Box::new(inner_table(2))),
            ],
            ..Default::default()
        };
        let t3 = layout_table(&shell_table(mid_empty), 400.0, 16.8, &measurer(), 0);
        assert_eq!(t3.row_units[0], 4.0, "中間空段仍佔 1 帶（Word 空段佔行）");
    }

    #[test]
    fn nested_table_left_inset_uses_cell_side_margin() {
        // 根因 7：子表左緣＝cg.x＋text_x_off（5.4pt 預設），不再貼死外層框線。
        let c = CellInput {
            blocks: vec![CellBlock::Table(Box::new(inner_table(1)))],
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, u32::MAX, true, 0.0);
        let fc = &f.rows[0].cells[0];
        let nested_x = fc.nested[0].1.x_pt;
        assert!(
            (nested_x - 5.4).abs() < 0.01,
            "子表左緣應含左內邊距 5.4pt，實得 {nested_x}"
        );
    }

    #[test]
    fn valign_shift_anchors_on_full_block_across_slices() {
        // 根因 6：center 對齊跨頁時，各切片的 shift 以整個 block 高度為基準，
        // 續片 y 從 (cur-win0) 換算——同一條帶在兩頁的頁內偏移差 = take×line_h。
        let mut c = CellInput {
            blocks: vec![
                CellBlock::Text("甲".into()),
                CellBlock::Text("乙".into()),
                CellBlock::Text("丙".into()),
                CellBlock::Text("丁".into()),
            ],
            valign: Some("center".into()),
            ..Default::default()
        };
        c.margins = Some(CellMarginInput {
            top: Some(0.0),
            bottom: Some(0.0),
            ..Default::default()
        });
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.total_bands, 4);
        let (f1, _, _) = t.fragment(0, 0, 2, false, 0.0);
        let (f2, _, _) = t.fragment(0, 2, 2, false, 0.0);
        // content_bands=4 → 全高 67.2；block 高也 67.2 → shift=0（無偏移錯位）。
        let y1 = f1.rows[0].cells[0].texts[0].y_pt;
        let y2 = f2.rows[0].cells[0].texts[0].y_pt;
        assert!(y1 < 1.0, "無剩餘空間時 center 不該憑空下移：{y1}");
        assert!(y2 < 1.0, "續頁首條文字不疊加 pad：{y2}");
        // 同帶（帶 2）在兩片中的換算一致：第二片的「丙」就在頂。
        assert_eq!(f2.rows[0].cells[0].texts[0].text, "丙");
    }

    // ---------------- t_a1397522：CellBlock::Image（格內圖片佔位） ----------------

    #[test]
    fn cell_image_adds_ceil_bands_and_stacks_after_text() {
        // 文字 1 帶＋圖 ceil(50/16.8)=3 帶＝4 帶；圖 y 接在文字帶之後。
        let c = CellInput {
            blocks: vec![
                CellBlock::Text("圖上文字".into()),
                CellBlock::Image {
                    w_pt: 120.0,
                    h_pt: 50.0,
                },
            ],
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.total_bands, 4, "1＋ceil(50/16.8)=4 帶");
        let (f, _, _) = t.fragment(0, 0, t.total_bands, false, 0.0);
        let cf = &f.rows[0].cells[0];
        assert_eq!(cf.texts.len(), 1);
        assert_eq!(cf.images.len(), 1);
        let im = &cf.images[0];
        assert!(
            (im.y_pt - (cf.texts[0].y_pt + 16.8)).abs() < 0.01,
            "圖 y 接在文字行帶之後：{} vs {}",
            im.y_pt,
            cf.texts[0].y_pt
        );
        assert!((im.w_pt - 120.0).abs() < 0.01);
        // 發射高＝extent（50pt；帶量化餘量不虛構成圖高）。
        assert!(
            (im.h_pt - 50.0).abs() < 0.01,
            "整片可見→高＝extent：{}",
            im.h_pt
        );
    }

    /// S1-4（t_c1fb4c69）：病態巨大 trHeight（w:trHeight val 垃圾→天量 pt）
    /// ——列帶量化 `(h/line_h).ceil() as u32` 飽和成 u32::MAX 會拖垮切片與
    /// 分頁迴圈：老實鉗到 [`crate::MAX_PAGE_BANDS`]。
    #[test]
    fn row_giant_trheight_clamps_bands() {
        let c = CellInput {
            blocks: vec![CellBlock::Text("列內文".into())],
            ..Default::default()
        };
        let t = layout_table(
            &TableInput {
                grid_pt: vec![300.0],
                width: Some(WidthSpec::Pt(300.0)),
                rows: vec![RowInput {
                    cells: vec![c],
                    height_pt: Some(f32::MAX),
                    height_exact: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            400.0,
            16.8,
            &measurer(),
            0,
        );
        assert!(
            t.total_bands <= crate::MAX_PAGE_BANDS,
            "巨 trHeight 列帶數必鉗上限：{}",
            t.total_bands
        );
        let (_f, _next, used) = t.fragment(0, 0, 8, false, 0.0);
        assert!(used > 0);
    }

    /// S1-4（t_c1fb4c69）：病態巨大圖高（h＝1e39→f32 inf 或天量 pt）進格內
    /// ——帶數量化 `(h/line_h).ceil() as u32` 不得溢出/爆量：老實鉗到上限
    /// （debug 下不 panic，切片迴圈有限步終止）。
    #[test]
    fn cell_image_giant_height_clamps_bands() {
        let c = CellInput {
            blocks: vec![CellBlock::Image {
                w_pt: 100.0,
                h_pt: f32::MAX / 2.0, // ~1e38：ceil(h/16.8) 遠超 u32 值域
            }],
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        assert!(
            t.total_bands <= crate::MAX_PAGE_BANDS,
            "格內巨圖帶數必鉗上限：{}",
            t.total_bands
        );
        // 切片可正常取出（不 OOM、不死迴圈）。
        let (_f, _next, used) = t.fragment(0, 0, 8, false, 0.0);
        assert!(used > 0);
    }

    #[test]
    fn cell_image_width_clamps_to_cell_inner_width() {
        // 極寬圖（1000pt）進 300pt 欄：老實鉗進格內寬，不虛構溢出。
        let c = CellInput {
            blocks: vec![CellBlock::Image {
                w_pt: 1000.0,
                h_pt: 20.0,
            }],
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, t.total_bands, false, 0.0);
        let im = &f.rows[0].cells[0].images[0];
        assert!(im.w_pt < 300.0, "寬必被鉗進格內：{}", im.w_pt);
        assert!(im.w_pt > 200.0, "鉗到格內可用寬而非任意小：{}", im.w_pt);
    }

    #[test]
    fn cell_image_cross_page_slice_emits_visible_fraction_only() {
        // 單格：文字 1 帶＋圖 ceil(100/16.8)=6 帶＝7 帶；切片預算 3 帶。
        // 首片帶 0..3（文字＋圖前 2 帶）、續片帶 3..7（圖剩 4/6 高）。
        let c = CellInput {
            blocks: vec![
                CellBlock::Text("首".into()),
                CellBlock::Image {
                    w_pt: 100.0,
                    h_pt: 100.0,
                },
            ],
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.total_bands, 7);
        let (f1, next, _) = t.fragment(0, 0, 3, false, 0.0);
        let i1 = &f1.rows[0].cells[0].images[0];
        assert!(
            (i1.h_pt - 100.0 * 2.0 / 6.0).abs() < 0.5,
            "首片只發可見 2/6 帶高：{}",
            i1.h_pt
        );
        assert!(i1.y_pt > 0.0, "首片圖接在文字帶後：{}", i1.y_pt);
        let (f2, _, _) = t.fragment(0, 3, 4, false, 0.0);
        let i2 = &f2.rows[0].cells[0].images[0];
        assert!(
            (i2.h_pt - 100.0 * 4.0 / 6.0).abs() < 0.5,
            "續片發剩餘 4/6 帶高：{}",
            i2.h_pt
        );
        assert!(i2.y_pt < 1.0, "續片圖頂對齊切片頂：{}", i2.y_pt);
        // 兩片帶數和＝圖全高，不重不跳。
        assert!((i1.h_pt + i2.h_pt - 100.0).abs() < 1.0);
        assert_eq!((next.0, next.1), (0, 3), "單列表續排游標＝同列帶 3");
    }

    // ---------------- 卡片 C：儲存格垂直邊距精確化（tblCellMar／tcMar） ----------------

    /// 卡片 C(a)：tblCellMar top=288twip（14.4pt）＋bottom=4.2pt——文字起點
    /// 精確下推 14.4pt；列高＝內容 1 帶 16.8＋14.4＋4.2＝35.4pt，而非把
    /// 上下邊距各自 ceil 成整帶的 50.4pt。
    #[test]
    fn cell_margin_top_pushes_text_exactly_and_row_height_is_exact_pt() {
        let mut inp = shell_table(cell("垂直邊距"));
        inp.cell_margins = Some(CellMarginInput {
            top: Some(14.4),
            bottom: Some(4.2),
            ..Default::default()
        });
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, u32::MAX, true, 0.0);
        let cf = &f.rows[0].cells[0];
        assert!(
            (cf.texts[0].y_pt - 14.4).abs() < 0.01,
            "首列文字起點應精確下推 14.4pt，實得 {}",
            cf.texts[0].y_pt
        );
        assert!(
            (f.rows[0].height_pt - 35.4).abs() < 0.01,
            "列高應為 16.8＋14.4＋4.2＝35.4pt，實得 {}",
            f.rows[0].height_pt
        );
    }

    /// 卡片 C(b)：tcMar 宣告即贏——表格級 top=14.4pt、該格 top=7.2pt，
    /// 只有該格下推 7.2pt（不是兩者相加、也不是表格級 14.4pt）。
    #[test]
    fn cell_mar_overrides_table_mar_for_vertical_margins() {
        let mut c = cell("覆寫");
        c.margins = Some(CellMarginInput {
            top: Some(7.2),
            ..Default::default()
        });
        let mut inp = shell_table(c);
        inp.cell_margins = Some(CellMarginInput {
            top: Some(14.4),
            ..Default::default()
        });
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, u32::MAX, true, 0.0);
        let cf = &f.rows[0].cells[0];
        assert!(
            (cf.texts[0].y_pt - 7.2).abs() < 0.01,
            "tcMar top 應覆蓋 tblCellMar（下推 7.2pt），實得 {}",
            cf.texts[0].y_pt
        );
        assert!(
            (f.rows[0].height_pt - 24.0).abs() < 0.01,
            "列高應為 16.8＋7.2＝24.0pt，實得 {}",
            f.rows[0].height_pt
        );
    }

    /// 卡片 C(c)：top/bottom 宣告 0 與完全未宣告的幾何必須完全相同（防回歸；
    /// 搭配 render 前後輸出 diff 鎖住既有檔案逐位元組不變）。
    #[test]
    fn zero_vertical_margins_match_undeclared_geometry() {
        let base = layout_table(&shell_table(cell("防回歸")), 400.0, 16.8, &measurer(), 0);
        let mut inp = shell_table(cell("防回歸"));
        inp.cell_margins = Some(CellMarginInput {
            top: Some(0.0),
            bottom: Some(0.0),
            ..Default::default()
        });
        let zero = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert_eq!(base, zero, "top/bottom=0 與未宣告必須產出相同幾何");
        let (f, _, _) = base.fragment(0, 0, u32::MAX, true, 0.0);
        assert!((f.rows[0].height_pt - 16.8).abs() < 0.001);
        assert!(f.rows[0].cells[0].texts[0].y_pt.abs() < 0.001);
    }

    /// 卡片 C(d)：巢狀表——外格 top=14.4pt 時子表起點隨內容盒精確下推。
    #[test]
    fn nested_table_start_shifts_by_outer_cell_top_margin() {
        let c = CellInput {
            blocks: vec![CellBlock::Table(Box::new(inner_table(1)))],
            margins: Some(CellMarginInput {
                top: Some(14.4),
                ..Default::default()
            }),
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        let (f, _, _) = t.fragment(0, 0, u32::MAX, true, 0.0);
        let cf = &f.rows[0].cells[0];
        assert_eq!(cf.nested.len(), 1);
        assert!(
            (cf.nested[0].0 - 14.4).abs() < 0.01,
            "子表起點應隨外格 top 下推 14.4pt，實得 {}",
            cf.nested[0].0
        );
    }

    /// 卡片 C（跨頁斷列）：上邊距只隨列首切片出現，續片不重複下推；
    /// 兩片高度和＝整列精確高度（4 帶內容＋top 14.4＝81.6pt）。
    #[test]
    fn split_row_top_margin_only_on_first_slice() {
        let c = CellInput {
            blocks: vec![
                CellBlock::Text("一".into()),
                CellBlock::Text("二".into()),
                CellBlock::Text("三".into()),
                CellBlock::Text("四".into()),
            ],
            margins: Some(CellMarginInput {
                top: Some(14.4),
                ..Default::default()
            }),
            ..Default::default()
        };
        let t = layout_table(&shell_table(c), 400.0, 16.8, &measurer(), 0);
        assert_eq!(t.total_bands, 5, "上邊距 1 帶＋內容 4 帶");
        let (f1, next, _) = t.fragment(0, 0, 3, false, 0.0);
        let (f2, _, _) = t.fragment(next.0, next.1, u32::MAX, false, 0.0);
        let y1 = f1.rows[0].cells[0].texts[0].y_pt;
        assert!(
            (y1 - 14.4).abs() < 0.01,
            "首片首行應精確落在 top 14.4pt，實得 {y1}"
        );
        let y2 = f2.rows[0].cells[0].texts[0].y_pt;
        assert!(y2.abs() < 0.01, "續片不得重複套用 top margin，實得 {y2}");
        let h = f1.rows[0].height_pt + f2.rows[0].height_pt;
        assert!(
            (h - 81.6).abs() < 0.01,
            "兩片高度和應＝14.4＋4×16.8＝81.6pt，實得 {h}"
        );
    }

    /// 卡片 C(e)：病態巨大 top margin（9999pt）不得 panic、帶數必須鉗在上限內。
    #[test]
    fn giant_cell_vertical_margin_is_clamped_without_panic() {
        let mut inp = shell_table(cell("巨邊距"));
        inp.cell_margins = Some(CellMarginInput {
            top: Some(9999.0),
            ..Default::default()
        });
        let t = layout_table(&inp, 400.0, 16.8, &measurer(), 0);
        assert!(
            t.total_bands <= crate::MAX_PAGE_BANDS,
            "巨 margin 列帶數必鉗上限：{}",
            t.total_bands
        );
        assert!(t.total_bands < 1000, "9999pt 不該量化成天量帶");
        let (f, _next, used) = t.fragment(0, 0, 8, false, 0.0);
        assert!(used > 0);
        assert!(f.rows[0].height_pt.is_finite(), "列切片高必為有限值");
    }
}
