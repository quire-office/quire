//! X3 公式引擎（Formula Engine）：詞法分析、遞迴下降語法解析（AST）與跨表求值器。
//!
//! 定位：承接 X1b（儲存格五態投影）與 X2（樣式級聯），在純讀取無損層上提供
//! **可求值、可跨表、具循環引用防護**的試算表公式引擎，零 `unsafe`、零外部檔案相依
//! （`wasm32-unknown-unknown` 友善）。
//!
//! 設計鐵律（對齊 quire-xlsx 一貫口徑）：
//! - **誠實回報**：遇到尚未實作的函式或語法，回傳 `FormulaError::Unsupported(...)`，
//!   絕不靜默回傳 0 或偽造結果；
//! - **安全上限**：語法遞迴深度（128）、跨格不歸零的總幀預算（512，唯一硬閘門；
//!   單式 AST 與跨格鏈的有效上限皆由它推導）、未有界整欄／整列範圍自動夾緊至
//!   工作表實掃外框（避免 `SUM(A:A)` 迭代百萬空列導致 OOM/DoS）；
//! - **記憶化與循環偵測**：每個 `(sheet_idx, row, col)` 求值一次並快取，正在求值棧上
//!   重入時立即回報 `FormulaError::Circular`。

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::cells::{
    col_letters, parse_cell_ref, Cell, CellValue, FormulaType, SheetCells, GRID_MAX_COL,
    GRID_MAX_ROW,
};
use crate::styles::{parse_date_serial, ParsedDateTime};
use crate::XlsxBundle;

/// 語法解析遞迴深度上限（括號／單目嵌套）。
const MAX_PARSE_DEPTH: usize = 128;
/// **總呼叫棧預算**：跨格不歸零的單調計數上限，也是唯一真正生效的硬閘門。
/// `cell_depth` 與 `ast_depth` 各自獨立時，惡意檔可用「深相依鏈 × 每格深 AST」
/// 疊出數十萬層真實 Rust 棧幀而爆棧；這裡用一條總量閘門同時封住乘積爆炸。
///
/// 選值 512 的安全論證（PM 崩潰曲面實測，IFERROR 型每跳 2 幀的重函式鏈，
/// binary 直跑、RUST_MIN_STACK 控制棧；重鏈每跳耗 `eval_cell`＋`eval_call`
/// 兩個棧框，是幀／真實幀比最 1:1 的近最壞形態）：
/// - release @1MB 棧（wasm32 出貨代理）：500 真實層全過（≈2KB/層）。
///   512 幀 ≈ 260 重鏈層 × ~2KB ≪ 1MB —— 出貨面安全，故 512 不縮。
/// - debug @2MiB（libtest 預設）：60 層過／70 層爆（≈30KB/層，巨型
///   `eval_call` match 的 debug 棧框遠大於 release）。
/// - debug @8MiB：≤200 過／255 爆；debug @16MiB：300 全過。
///
/// 結論：預算數值校準以 release/wasm 出貨面為準；debug 面「70+ 層重鏈在
/// 預設棧 SIGABRT」是建置形態的天然棧深、非引擎缺陷，故守門考卷
/// （`pm_heavy_function_chain_honest_under_big_stack`）必須顯式在大棧
/// 執行緒跑，測「預算邏輯誠實回 DepthLimit」而非 debug 建置的天然棧深。
/// 合法 100 列巢狀 IF 鏈（每跳 4 幀 ≈ 401 幀）在 512 下留 111 幀餘裕；
/// `IF` 已移出巨型 `eval_call` 走 `eval_if` 輕量路徑。乘積爆棧考卷
/// （150 格 × 400 項）在第 512 幀前即由本閘門回 `DepthLimit`。
const MAX_EVAL_FRAMES: usize = 512;
/// 單次求值呼叫鏈深度有效上限：與總幀同源，數學上永不先於 `MAX_EVAL_FRAMES`
/// 觸發（保留獨立檢查只為防未來有人改動增量規則時失去防線）。
const MAX_EVAL_DEPTH: usize = MAX_EVAL_FRAMES;
/// 跨格相依深度有效上限：同樣由總幀推導，只作第二道對稱檢查。
const MAX_CELL_DEPTH: usize = MAX_EVAL_FRAMES;
/// 單一範圍展開上限。
const MAX_RANGE_CELLS: usize = 200_000;
/// 單次 `collect_arg_values`／矩陣展開的**累計**展開上限：防
/// `=SUM(A1:A200000, A1:A200000, ...)` 以重複參數繞過單參數上限吃滿記憶體。
const MAX_TOTAL_EXPANDED_CELLS: usize = 400_000;
/// Excel 儲存格文字上限（ECMA-376：32,767 字元）。`&`／`CONCAT`／`SUBSTITUTE`
/// 一律在此夾斷，回 `#VALUE!`，防 `A(n)=A(n-1)&A(n-1)` 指數膨脹 OOM。
const MAX_TEXT_LEN: usize = 32_767;
/// 詞法 token 總量上限。選值理由：語料實測最長公式 276 字元（corpus 全 80 檔
/// 掃描），token 數遠低於 1,000；4,096 高於任何真實公式一個數量級以上，同時把
/// `=1+1+...`（5 萬項）這類線性鏈在建構出足以爆棧的 `Box<Expr>` 鏈**之前**擋掉
/// （每節點約 2 token，4,096 token ≈ 2,048 節點，遞迴 Drop 與求值遞迴深度
/// 都遠低於預設棧的安全線）。
const MAX_TOKENS: usize = 4_096;
/// AST 節點總量上限（與 token 上限雙重保險：`1%%%...` 這類單 token 重複的
/// 後綴鏈 token 數不大但節點數線性成長）。
const MAX_AST_NODES: usize = 2_048;

// ---------------------------------------------------------------- Error & Value

/// Excel 標準錯誤碼與引擎誠實錯誤分類。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FormulaError {
    Div0,
    Na,
    Name,
    Null,
    Num,
    Ref,
    Value,
    Circular,
    /// 求值深度／節點預算超限（引擎診斷錯誤，不得寫入快取、不得被
    /// `IFERROR` 吞掉）。與 Excel 執行期的 `#VALUE!` 嚴格分家。
    DepthLimit,
    /// 單一公式的累計範圍展開預算超限（引擎診斷錯誤，不得寫入快取）。
    /// 與單一範圍超過 Excel 網格語意的 `#NUM!` 分家：這是引擎資源上限，
    /// 不是「這個公式算出來就是 #NUM!」，故不得永久汙染快取。
    ExpansionLimit,
    Unsupported(String),
    ParseError(String),
}

impl FormulaError {
    /// 是否為「引擎診斷錯誤」：這五者代表「本引擎還沒算出答案」，
    /// 不是 Excel 會顯示的執行期錯誤碼。它們必須穿透
    /// `IFERROR`／`ISERROR`／`ISERR`，且不得與 Excel 快取值判為吻合
    /// （P1-4／P1-12：否則未實作就被灌進準確率）。
    pub fn is_diagnostic(&self) -> bool {
        matches!(
            self,
            Self::Unsupported(_)
                | Self::ParseError(_)
                | Self::Circular
                | Self::DepthLimit
                | Self::ExpansionLimit
        )
    }

    /// 標準 Excel 顯示碼。
    pub fn as_str(&self) -> &str {
        match self {
            Self::Div0 => "#DIV/0!",
            Self::Na => "#N/A",
            Self::Name => "#NAME?",
            Self::Null => "#NULL!",
            Self::Num => "#NUM!",
            Self::Ref => "#REF!",
            Self::Value => "#VALUE!",
            Self::Circular => "#CIRC!",
            Self::DepthLimit => "#DEPTH!",
            Self::ExpansionLimit => "#LIMIT!",
            Self::Unsupported(_) => "#NAME?",
            Self::ParseError(_) => "#VALUE!",
        }
    }

    /// 由 Excel 錯誤字串（如 `#N/A`、`#DIV/0!`）解析。
    pub fn from_code(code: &str) -> Self {
        match code.trim().to_ascii_uppercase().as_str() {
            "#DIV/0!" => Self::Div0,
            "#N/A" => Self::Na,
            "#NAME?" => Self::Name,
            "#NULL!" => Self::Null,
            "#NUM!" => Self::Num,
            "#REF!" => Self::Ref,
            "#VALUE!" => Self::Value,
            "#CIRC!" => Self::Circular,
            "#LIMIT!" => Self::ExpansionLimit,
            other => Self::Unsupported(other.to_string()),
        }
    }
}

/// 公式求值結果值型別。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum EvalValue {
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    Error(FormulaError),
}

impl EvalValue {
    /// Excel 執行期錯誤（`#DIV/0!`～`#VALUE!`）：這是 Excel 自己會顯示的錯誤碼，
    /// `IFERROR`／`ISERROR` 可以抓。引擎診斷錯誤（Unsupported／ParseError／
    /// Circular／DepthLimit）**不**算 in-error（P1-4：不得被偽造吞掉）。
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Error(e) if !e.is_diagnostic())
    }

    /// 是否為引擎診斷錯誤（尚未算出答案，不是 Excel 的錯）。
    pub fn is_diagnostic(&self) -> bool {
        matches!(self, Self::Error(e) if e.is_diagnostic())
    }

    /// 任何錯誤態（Excel 執行期錯誤＋引擎診斷錯誤）。查表／邏輯入口要「只要
    /// 是錯就傳播」時用它，別用 `is_error()`（那只代表 Excel 執行期錯誤）。
    pub fn is_any_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    pub fn is_na(&self) -> bool {
        matches!(self, Self::Error(FormulaError::Na))
    }

    /// 數值轉型（Excel 算術規則：Empty→0、Bool→1/0、可解析數字字串→f64）。
    pub fn to_number(&self) -> Result<f64, FormulaError> {
        match self {
            Self::Empty => Ok(0.0),
            Self::Number(n) => Ok(*n),
            Self::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Self::Text(s) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    return Err(FormulaError::Value);
                }
                trimmed
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .ok_or(FormulaError::Value)
            }
            Self::Error(e) => Err(e.clone()),
        }
    }

    /// 布林轉型（Excel 邏輯規則：Empty→false、Number→!=0、Text "TRUE"/"FALSE"）。
    pub fn to_bool(&self) -> Result<bool, FormulaError> {
        match self {
            Self::Empty => Ok(false),
            Self::Bool(b) => Ok(*b),
            Self::Number(n) => Ok(*n != 0.0),
            Self::Text(s) => match s.trim().to_ascii_uppercase().as_str() {
                "TRUE" => Ok(true),
                "FALSE" => Ok(false),
                _ => Err(FormulaError::Value),
            },
            Self::Error(e) => Err(e.clone()),
        }
    }

    /// 文字轉型（`&` 串接與文字函式）。
    pub fn to_text(&self) -> Result<String, FormulaError> {
        match self {
            Self::Empty => Ok(String::new()),
            Self::Text(s) => Ok(s.clone()),
            Self::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.to_string()),
            Self::Number(n) => Ok(format_number(*n)),
            Self::Error(e) => Err(e.clone()),
        }
    }

    /// 顯示用字串（錯誤回傳標準錯誤碼）。
    pub fn display_string(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Number(n) => format_number(*n),
            Self::Text(s) => s.clone(),
            Self::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
            Self::Error(e) => e.as_str().to_string(),
        }
    }
}

fn format_number(n: f64) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn finite_num(n: f64) -> EvalValue {
    if n.is_finite() {
        EvalValue::Number(if n == 0.0 { 0.0 } else { n })
    } else {
        EvalValue::Error(FormulaError::Num)
    }
}

// ---------------------------------------------------------------- AST

/// 儲存格參考（可帶工作表名稱）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellRef {
    pub sheet: Option<String>,
    pub row: u32,
    pub col: u32,
}

/// 範圍參考（支援 A1:B10、整欄 A:C、整列 1:5）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeRef {
    pub sheet: Option<String>,
    /// None 表示整欄範圍（如 A:A）。
    pub start_row: Option<u32>,
    /// None 表示整列範圍（如 1:5）。
    pub start_col: Option<u32>,
    pub end_row: Option<u32>,
    pub end_col: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnaryOp {
    Plus,
    Neg,
    Percent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// 公式抽象語法樹。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Expr {
    Number(f64),
    Text(String),
    Bool(bool),
    Error(FormulaError),
    EmptyArg,
    Cell(CellRef),
    Range(RangeRef),
    Name(String),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        name: String,
        args: Vec<Expr>,
    },
}

// ---------------------------------------------------------------- Lexer

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Text(String),
    Error(FormulaError),
    Ident(String),
    QuotedSheet(String),
    LParen,
    RParen,
    Comma,
    Colon,
    Bang,
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Amp,
    Percent,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Eof,
}

fn tokenize(src: &str) -> Result<Vec<Token>, FormulaError> {
    let mut tokens = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;

    // 跳過前置空白與選用的 '='
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'=' {
        i += 1;
    }

    while i < bytes.len() {
        // token 總量上限（P0-2）：`=1+1+...`（5 萬項）這類線性鏈在建構出
        // 足以爆棧的 `Box<Expr>` 鏈之前直接擋掉，誠實回 ParseError。
        if tokens.len() >= MAX_TOKENS {
            return Err(FormulaError::ParseError(
                "formula token count exceeds limit".into(),
            ));
        }
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            b',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            b':' => {
                tokens.push(Token::Colon);
                i += 1;
            }
            b'!' => {
                tokens.push(Token::Bang);
                i += 1;
            }
            b'+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            b'*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            b'/' => {
                tokens.push(Token::Slash);
                i += 1;
            }
            b'^' => {
                tokens.push(Token::Caret);
                i += 1;
            }
            b'&' => {
                tokens.push(Token::Amp);
                i += 1;
            }
            b'%' => {
                tokens.push(Token::Percent);
                i += 1;
            }
            b'=' => {
                tokens.push(Token::Eq);
                i += 1;
            }
            b'<' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'>' {
                    tokens.push(Token::Ne);
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Le);
                    i += 2;
                } else {
                    tokens.push(Token::Lt);
                    i += 1;
                }
            }
            b'>' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Ge);
                    i += 2;
                } else {
                    tokens.push(Token::Gt);
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'"' {
                        if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                            s.push('"');
                            i += 2;
                        } else {
                            i += 1;
                            closed = true;
                            break;
                        }
                    } else {
                        let ch = src[i..].chars().next().unwrap();
                        s.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if !closed {
                    return Err(FormulaError::ParseError("unterminated string".into()));
                }
                tokens.push(Token::Text(s));
            }
            b'\'' => {
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\'' {
                        if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                            s.push('\'');
                            i += 2;
                        } else {
                            i += 1;
                            closed = true;
                            break;
                        }
                    } else {
                        let ch = src[i..].chars().next().unwrap();
                        s.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if !closed {
                    return Err(FormulaError::ParseError("unterminated quoted sheet".into()));
                }
                tokens.push(Token::QuotedSheet(s));
            }
            b'#' => {
                let start = i;
                i += 1;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric()
                        || bytes[i] == b'/'
                        || bytes[i] == b'!'
                        || bytes[i] == b'?')
                {
                    let ch = bytes[i];
                    i += 1;
                    if ch == b'!' || ch == b'?' {
                        break;
                    }
                }
                tokens.push(Token::Error(FormulaError::from_code(&src[start..i])));
            }
            b'0'..=b'9' | b'.' => {
                let start = i;
                let mut has_dot = b == b'.';
                i += 1;
                while i < bytes.len() {
                    let c = bytes[i];
                    if c.is_ascii_digit() {
                        i += 1;
                    } else if c == b'.' && !has_dot {
                        has_dot = true;
                        i += 1;
                    } else if (c == b'e' || c == b'E') && i + 1 < bytes.len() {
                        let next = bytes[i + 1];
                        if next.is_ascii_digit()
                            || ((next == b'+' || next == b'-')
                                && i + 2 < bytes.len()
                                && bytes[i + 2].is_ascii_digit())
                        {
                            i += 2;
                            while i < bytes.len() && bytes[i].is_ascii_digit() {
                                i += 1;
                            }
                        }
                        break;
                    } else {
                        break;
                    }
                }
                let raw = &src[start..i];
                let num = raw
                    .parse::<f64>()
                    .map_err(|_| FormulaError::ParseError(format!("invalid number: {raw}")))?;
                tokens.push(Token::Number(num));
            }
            b'$' | b'_' | b'A'..=b'Z' | b'a'..=b'z' => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric()
                        || matches!(bytes[i], b'_' | b'.' | b'$' | b'\\'))
                {
                    i += 1;
                }
                tokens.push(Token::Ident(src[start..i].to_string()));
            }
            _ => {
                // 非 ASCII 識別字（例如中文工作表名或定義名稱）
                let ch = src[i..].chars().next().unwrap();
                if ch.is_alphabetic() || ch == '_' {
                    let start = i;
                    while i < bytes.len() {
                        let c = src[i..].chars().next().unwrap();
                        if c.is_alphanumeric() || matches!(c, '_' | '.' | '$') {
                            i += c.len_utf8();
                        } else {
                            break;
                        }
                    }
                    tokens.push(Token::Ident(src[start..i].to_string()));
                } else {
                    return Err(FormulaError::ParseError(format!(
                        "unexpected character: '{ch}'"
                    )));
                }
            }
        }
    }

    tokens.push(Token::Eof);
    Ok(tokens)
}

// ---------------------------------------------------------------- Parser

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    /// 已建構的 AST 節點總數（P0-2 雙重保險：`1%%%...` 後綴鏈 token 少但
    /// 節點線性成長，兩者都要守）。
    nodes: usize,
}

/// 解析公式字串（有無前置 `=` 皆可）成 [`Expr`] AST。
pub fn parse_formula(input: &str) -> Result<Expr, FormulaError> {
    let tokens = tokenize(input)?;
    let mut p = Parser {
        tokens,
        pos: 0,
        depth: 0,
        nodes: 0,
    };
    let expr = p.parse_comparison()?;
    if !matches!(p.peek(), Token::Eof) {
        return Err(FormulaError::ParseError(format!(
            "unexpected trailing token: {:?}",
            p.peek()
        )));
    }
    Ok(expr)
}

impl Parser {
    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens.get(self.pos + offset).unwrap_or(&Token::Eof)
    }

    fn advance(&mut self) -> Token {
        let t = self.peek().clone();
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn enter(&mut self) -> Result<(), FormulaError> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err(FormulaError::ParseError("formula nesting too deep".into()));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// 動態：每建一個節點計一次，超過 `MAX_AST_NODES` 立即誠實失敗。
    fn node(&mut self) -> Result<(), FormulaError> {
        self.nodes += 1;
        if self.nodes > MAX_AST_NODES {
            return Err(FormulaError::ParseError(
                "formula node count exceeds limit".into(),
            ));
        }
        Ok(())
    }

    fn parse_comparison(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_concat()?;
        loop {
            let op = match self.peek() {
                Token::Eq => BinaryOp::Eq,
                Token::Ne => BinaryOp::Ne,
                Token::Lt => BinaryOp::Lt,
                Token::Le => BinaryOp::Le,
                Token::Gt => BinaryOp::Gt,
                Token::Ge => BinaryOp::Ge,
                _ => break,
            };
            self.advance();
            let right = self.parse_concat()?;
            self.node()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_concat(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_add_sub()?;
        while matches!(self.peek(), Token::Amp) {
            self.advance();
            let right = self.parse_add_sub()?;
            self.node()?;
            left = Expr::Binary {
                op: BinaryOp::Concat,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_add_sub(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_mul_div()?;
        loop {
            let op = match self.peek() {
                Token::Plus => BinaryOp::Add,
                Token::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_mul_div()?;
            self.node()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_mul_div(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_power()?;
        loop {
            let op = match self.peek() {
                Token::Star => BinaryOp::Mul,
                Token::Slash => BinaryOp::Div,
                _ => break,
            };
            self.advance();
            let right = self.parse_power()?;
            self.node()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_unary()?;
        while matches!(self.peek(), Token::Caret) {
            self.advance();
            let right = self.parse_unary()?;
            self.node()?;
            left = Expr::Binary {
                op: BinaryOp::Pow,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, FormulaError> {
        match self.peek() {
            Token::Plus => {
                self.advance();
                self.enter()?;
                let inner = self.parse_unary()?;
                self.leave();
                self.node()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Plus,
                    expr: Box::new(inner),
                })
            }
            Token::Minus => {
                self.advance();
                self.enter()?;
                let inner = self.parse_unary()?;
                self.leave();
                self.node()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(inner),
                })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, FormulaError> {
        let mut expr = self.parse_primary()?;
        while matches!(self.peek(), Token::Percent) {
            self.advance();
            self.node()?;
            expr = Expr::Unary {
                op: UnaryOp::Percent,
                expr: Box::new(expr),
            };
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, FormulaError> {
        self.enter()?;
        let res = self.parse_primary_inner();
        self.leave();
        res
    }

    fn parse_primary_inner(&mut self) -> Result<Expr, FormulaError> {
        match self.peek().clone() {
            Token::Number(n) => {
                // 檢查是否為整列範圍，例如 1:5
                if matches!(self.peek_at(1), Token::Colon) && n >= 1.0 && n.fract() == 0.0 {
                    if let Token::Number(end_n) = self.peek_at(2).clone() {
                        if end_n >= 1.0
                            && end_n.fract() == 0.0
                            && n <= f64::from(GRID_MAX_ROW)
                            && end_n <= f64::from(GRID_MAX_ROW)
                        {
                            self.advance();
                            self.advance();
                            self.advance();
                            let r1 = n as u32;
                            let r2 = end_n as u32;
                            return Ok(Expr::Range(RangeRef {
                                sheet: None,
                                start_row: Some(r1.min(r2)),
                                start_col: None,
                                end_row: Some(r1.max(r2)),
                                end_col: None,
                            }));
                        }
                    }
                }
                self.advance();
                Ok(Expr::Number(n))
            }
            Token::Text(s) => {
                self.advance();
                Ok(Expr::Text(s))
            }
            Token::Error(e) => {
                self.advance();
                Ok(Expr::Error(e))
            }
            Token::LParen => {
                self.advance();
                let inner = self.parse_comparison()?;
                if !matches!(self.peek(), Token::RParen) {
                    return Err(FormulaError::ParseError("expected ')'".into()));
                }
                self.advance();
                Ok(inner)
            }
            Token::QuotedSheet(sheet) => {
                self.advance();
                if !matches!(self.peek(), Token::Bang) {
                    return Err(FormulaError::ParseError(
                        "expected '!' after quoted sheet name".into(),
                    ));
                }
                self.advance();
                self.parse_ref_after_sheet(Some(sheet))
            }
            Token::Ident(ident) => {
                // 1) 函式呼叫：IDENT(...)
                if matches!(self.peek_at(1), Token::LParen) {
                    self.advance();
                    self.advance(); // '('
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Token::RParen) {
                        loop {
                            if matches!(self.peek(), Token::Comma | Token::RParen) {
                                args.push(Expr::EmptyArg);
                            } else {
                                args.push(self.parse_comparison()?);
                            }
                            if matches!(self.peek(), Token::Comma) {
                                self.advance();
                            } else {
                                break;
                            }
                        }
                    }
                    if !matches!(self.peek(), Token::RParen) {
                        return Err(FormulaError::ParseError(
                            "expected ')' in function call".into(),
                        ));
                    }
                    self.advance();
                    self.node()?;
                    return Ok(Expr::Call {
                        name: normalize_fn_name(&ident),
                        args,
                    });
                }

                // 2) 跨表參照：Sheet1!A1 或 Sheet1!A1:B2
                if matches!(self.peek_at(1), Token::Bang) {
                    self.advance();
                    self.advance(); // '!'
                    return self.parse_ref_after_sheet(Some(ident));
                }

                // 3) 布林字面值
                if ident.eq_ignore_ascii_case("TRUE") {
                    self.advance();
                    return Ok(Expr::Bool(true));
                }
                if ident.eq_ignore_ascii_case("FALSE") {
                    self.advance();
                    return Ok(Expr::Bool(false));
                }

                // 4) 本表儲存格／範圍參照，或定義名稱
                self.parse_ref_after_sheet(None)
            }
            other => Err(FormulaError::ParseError(format!(
                "unexpected token: {other:?}"
            ))),
        }
    }

    fn parse_ref_after_sheet(&mut self, sheet: Option<String>) -> Result<Expr, FormulaError> {
        match self.peek().clone() {
            Token::Ident(first) => {
                self.advance();
                // 範圍 A1:B2 或 A:C
                if matches!(self.peek(), Token::Colon) {
                    self.advance();
                    let second = match self.advance() {
                        Token::Ident(s) => s,
                        other => {
                            return Err(FormulaError::ParseError(format!(
                                "expected range end, got {other:?}"
                            )))
                        }
                    };
                    return parse_range_tokens(sheet, &first, &second);
                }
                // 單格 A1（網格邊界政策見 classify_ref_token）
                match classify_ref_token(&first) {
                    RefToken::Cell { row, col } => {
                        return Ok(Expr::Cell(CellRef { sheet, row, col }));
                    }
                    RefToken::OutOfGrid => {
                        // 形如 A0／A1048577：欄合法但列越界——Excel 對位移出界
                        // 的引用正是 #REF!（不是靜默 0，也不是 #NUM!）。
                        return Err(FormulaError::Ref);
                    }
                    RefToken::NotARef => {}
                }
                if let Some(sh) = sheet {
                    // `Sheet1!TaxRate` 是 sheet-scoped 定義名稱：本引擎尚未實作
                    // 名稱表，誠實 Unsupported（P1-3：不得偽報 #REF!）。
                    return Ok(Expr::Name(format!("{sh}!{first}")));
                }
                Ok(Expr::Name(first))
            }
            Token::Number(n) if n >= 1.0 && n.fract() == 0.0 => {
                self.advance();
                if matches!(self.peek(), Token::Colon) {
                    self.advance();
                    if let Token::Number(n2) = self.advance() {
                        if n2 >= 1.0
                            && n2.fract() == 0.0
                            && n <= f64::from(GRID_MAX_ROW)
                            && n2 <= f64::from(GRID_MAX_ROW)
                        {
                            let r1 = n as u32;
                            let r2 = n2 as u32;
                            return Ok(Expr::Range(RangeRef {
                                sheet,
                                start_row: Some(r1.min(r2)),
                                start_col: None,
                                end_row: Some(r1.max(r2)),
                                end_col: None,
                            }));
                        }
                    }
                }
                Err(FormulaError::ParseError("invalid row reference".into()))
            }
            Token::Error(e) => {
                self.advance();
                Ok(Expr::Error(e))
            }
            other => Err(FormulaError::ParseError(format!(
                "expected cell reference, got {other:?}"
            ))),
        }
    }
}

/// `parse_ref_after_sheet` 的分類結果：真參考／形似參考但越出網格／非參考。
enum RefToken {
    Cell { row: u32, col: u32 },
    OutOfGrid,
    NotARef,
}

/// 把 Ident token 分類為 A1 參考（依 Excel 網格邊界）。
///
/// 判讀準則（P0-1／P1-3 的共同源頭）：
/// - 「字母段＋數字段」且欄 ≤ XFD、列 ∈ `1..=1_048_576` → 真儲存格參考；
/// - 欄 ≤ XFD 但列為 0 或超過 1,048,576（如 `A0`、`A4294967295`）→ 這**意圖**
///   是參考卻越出網格 → `#REF!`（Excel 對位移出界引用的顯示行為）；
/// - 欄本身就超過 XFD（如 `RATE1`＝col 317335、`TOTAL1`）→ 這不可能是 A1
///   參考，是定義名稱 → `NotARef`，由上層落到 `Expr::Name` →
///   `Unsupported("name:...")`，絕不得靜默回 `Empty`/0。
fn classify_ref_token(token: &str) -> RefToken {
    let cleaned: String = token.trim().chars().filter(|&c| c != '$').collect();
    if cleaned.is_empty() {
        return RefToken::NotARef;
    }
    let split = match cleaned.find(|c: char| c.is_ascii_digit()) {
        Some(i) => i,
        None => return RefToken::NotARef,
    };
    let (col_part, row_part) = (&cleaned[..split], &cleaned[split..]);
    if col_part.is_empty()
        || !col_part.bytes().all(|b| b.is_ascii_alphabetic())
        || row_part.is_empty()
        || !row_part.bytes().all(|b| b.is_ascii_digit())
    {
        return RefToken::NotARef;
    }
    let mut col: u64 = 0;
    for b in col_part.bytes().map(|b| u64::from((b | 0x20) - b'a' + 1)) {
        col = match col.checked_mul(26).and_then(|v| v.checked_add(b)) {
            Some(v) => v,
            None => return RefToken::NotARef, // 溢 u64：連名稱都算不上的亂碼
        };
        if col > u64::from(GRID_MAX_COL) {
            // 欄已超過 XFD：不是參考（多半是 RATE1 這類名稱）。
            return RefToken::NotARef;
        }
    }
    let row: u64 = match row_part.parse() {
        Ok(v) => v,
        Err(_) => return RefToken::OutOfGrid, // 溢 u64：意圖是參考、數值爆表
    };
    if (1..=u64::from(GRID_MAX_ROW)).contains(&row) {
        RefToken::Cell {
            row: row as u32,
            col: col as u32,
        }
    } else {
        RefToken::OutOfGrid
    }
}

fn parse_col_only(s: &str) -> Option<u32> {
    let cleaned: String = s.trim().chars().filter(|&c| c != '$').collect();
    if cleaned.is_empty() || !cleaned.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let mut col: u32 = 0;
    for b in cleaned.bytes().map(|b| (b | 0x20) - b'a' + 1) {
        col = col.checked_mul(26)?.checked_add(u32::from(b))?;
    }
    // 超出 XFD 的「欄號」不是整欄範圍（多半是 TOTAL:TOTAL 這類名稱）。
    (col <= GRID_MAX_COL).then_some(col)
}

fn parse_range_tokens(sheet: Option<String>, a: &str, b: &str) -> Result<Expr, FormulaError> {
    // 任一端「形似參考卻越出網格」（A0:A4294967295）→ 整個範圍誠實 #REF!，
    // 不得退化成只算合法那一端。
    if matches!(classify_ref_token(a), RefToken::OutOfGrid)
        || matches!(classify_ref_token(b), RefToken::OutOfGrid)
    {
        return Err(FormulaError::Ref);
    }
    if let ((Some(r1), Some(c1)), (Some(r2), Some(c2))) = (parse_cell_ref(a), parse_cell_ref(b)) {
        return Ok(Expr::Range(RangeRef {
            sheet,
            start_row: Some(r1.min(r2)),
            start_col: Some(c1.min(c2)),
            end_row: Some(r1.max(r2)),
            end_col: Some(c1.max(c2)),
        }));
    }
    if let (Some(c1), Some(c2)) = (parse_col_only(a), parse_col_only(b)) {
        return Ok(Expr::Range(RangeRef {
            sheet,
            start_row: None,
            start_col: Some(c1.min(c2)),
            end_row: None,
            end_col: Some(c1.max(c2)),
        }));
    }
    Err(FormulaError::ParseError(format!("invalid range: {a}:{b}")))
}

fn normalize_fn_name(raw: &str) -> String {
    let upper = raw.to_ascii_uppercase();
    upper
        .strip_prefix("_XLFN._XLWS.")
        .or_else(|| upper.strip_prefix("_XLFN."))
        .unwrap_or(&upper)
        .to_string()
}

// ---------------------------------------------------------------- Evaluator

/// 單格求值投影（供 CLI / 前端網格消費）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluatedCell {
    pub reference: String,
    pub row: u32,
    pub col: u32,
    pub formula: Option<String>,
    pub value: EvalValue,
    pub display: String,
    pub cached_matches: Option<bool>,
}

/// 單張工作表求值摘要與結果（可序列化過 WASM/CLI 邊界）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluatedSheet {
    pub name: String,
    pub dimension: Option<String>,
    pub formula_count: usize,
    pub evaluated_ok: usize,
    pub evaluated_err: usize,
    pub cached_checked: usize,
    pub cached_matched: usize,
    pub cells: Vec<EvaluatedCell>,
}

/// 求值上下文：兩條深度計數與一條真正生效的總幀預算（P1-6、第四輪修復 2）。
///
/// - `ast_depth`：單一公式內 AST 遞迴深度（每層運算元 +1，跨格時歸零）；
/// - `cell_depth`：跨格相依跳數（每跳一格 +1，不隨公式內層數膨脹）；
/// - `total_frames`：跨格不歸零的單調總幀數，上限 `MAX_EVAL_FRAMES`，
///   是唯一實際綁定的硬閘門；前兩者的上限皆由它推導。
///
/// 舊實作把兩者混計，導致 `A1 = A2 + 1` 這種單跳消耗 3 層、42 格鏈就爆，
/// 並把 `#VALUE!` 永久寫進祖先格快取。
#[derive(Debug, Clone, Copy)]
struct Ctx {
    sheet_idx: usize,
    origin: (u32, u32),
    ast_depth: usize,
    cell_depth: usize,
    /// 本次頂層求值至今的總呼叫幀數（跨格不歸零）。`ast_depth` 與
    /// `cell_depth` 各自有上限時，兩者乘積仍可疊出數十萬層真實 Rust 棧；
    /// 這條單調遞增的預算把「深鏈 × 深 AST」一起封住（第二輪必修 2）。
    total_frames: usize,
}

impl Ctx {
    /// 同格內下層運算元：AST 深度 +1、總幀數 +1（saturating：超限後停在
    /// > MAX 的值，由 `eval_expr` 開頭的預算檢查統一回 `DepthLimit`）。
    fn ast(self) -> Ctx {
        Ctx {
            ast_depth: self.ast_depth.saturating_add(1),
            total_frames: self.total_frames.saturating_add(1),
            ..self
        }
    }

    /// 跳到另一格求值：跨格深度 +1、AST 深度歸零、總幀數 +1、origin 換成
    /// 目標格。回 None 代表跨格相依或總幀數超預算（上層必須回
    /// `DepthLimit` 且不寫快取）。
    fn cell_child(self, sheet_idx: usize, origin: (u32, u32)) -> Option<Ctx> {
        let cell_depth = self.cell_depth + 1;
        let total_frames = self.total_frames.saturating_add(1);
        (cell_depth <= MAX_CELL_DEPTH && total_frames <= MAX_EVAL_FRAMES).then_some(Ctx {
            sheet_idx,
            origin,
            ast_depth: 0,
            cell_depth,
            total_frames,
        })
    }
}

struct SheetIndex {
    name: String,
    cells: HashMap<(u32, u32), Cell>,
    max_row: u32,
    max_col: u32,
    dimension: Option<String>,
}

/// 活頁簿級跨表公式求值器（帶記憶化快取與循環引用防護）。
pub struct WorkbookEvaluator {
    sheets: Vec<SheetIndex>,
    sheet_name_map: HashMap<String, usize>,
    cache: HashMap<(usize, u32, u32), EvalValue>,
    visiting: HashSet<(usize, u32, u32)>,
    /// **單一公式**已展開的矩陣格累計數（第二輪必修 3、第四輪修復 1）：
    /// `SUMPRODUCT`／`COUNTIFS`／`*IFS` 會多次呼叫 `eval_range_matrix`，單一
    /// 範圍上限擋不住重複參數的累計展開，這裡逐次累加並受
    /// `MAX_TOTAL_EXPANDED_CELLS` 守。`eval_cell` 進入子格公式時會歸零並在
    /// 離開時還原，故絕不跨格外洩到無關公式。
    expanded_cells: usize,
    /// 本次求值子樹是否遇過任何引擎診斷錯誤（第二輪必修 4）：即使某條函式
    /// 路徑把診斷錯誤吞成 `false`／`0`／`#N/A`，只要碰過就不得把結果寫入快取。
    diagnostic_touched: bool,
    date1904: bool,
}

impl WorkbookEvaluator {
    /// 從 [`XlsxBundle`] 建立求值器（載入所有具 worksheet part 的工作表）。
    pub fn from_bundle(bundle: &XlsxBundle) -> Self {
        let model = bundle.workbook_model();
        let sst = bundle.shared_strings();
        let styles = bundle.styles();
        let mut map = BTreeMap::new();
        let mut order = Vec::new();
        for s in &model.sheets {
            if let Some(part) = &s.part {
                if let Some(xml) = bundle.part(part) {
                    let sc = crate::cells::read_sheet_cells_with_styles(
                        &xml,
                        sst.as_ref(),
                        Some(&styles),
                    );
                    order.push(s.name.clone());
                    map.insert(s.name.clone(), sc);
                }
            }
        }
        Self::from_ordered_sheets(order, map, model.date1904)
    }

    /// 由工作表集合直接建立求值器（適合單元測試與離線合成工作表）。
    pub fn from_sheets(sheets: BTreeMap<String, SheetCells>, date1904: bool) -> Self {
        let order: Vec<String> = sheets.keys().cloned().collect();
        Self::from_ordered_sheets(order, sheets, date1904)
    }

    fn from_ordered_sheets(
        order: Vec<String>,
        mut map: BTreeMap<String, SheetCells>,
        date1904: bool,
    ) -> Self {
        let mut sheets = Vec::new();
        let mut sheet_name_map = HashMap::new();
        for name in order {
            if let Some(sc) = map.remove(&name) {
                let mut cells = HashMap::new();
                let mut max_row = 0u32;
                let mut max_col = 0u32;
                for row in sc.rows {
                    for cell in row.cells {
                        if let (Some(r), Some(c)) = (cell.row, cell.col) {
                            max_row = max_row.max(r);
                            max_col = max_col.max(c);
                            cells.insert((r, c), cell);
                        }
                    }
                }
                let idx = sheets.len();
                sheet_name_map.insert(name.to_ascii_lowercase(), idx);
                sheets.push(SheetIndex {
                    name,
                    cells,
                    max_row,
                    max_col,
                    dimension: sc.dimension,
                });
            }
        }
        Self {
            sheets,
            sheet_name_map,
            cache: HashMap::new(),
            visiting: HashSet::new(),
            expanded_cells: 0,
            diagnostic_touched: false,
            date1904,
        }
    }

    /// 列出已載入的工作表名稱。
    pub fn sheet_names(&self) -> Vec<&str> {
        self.sheets.iter().map(|s| s.name.as_str()).collect()
    }

    /// 目前快取中的儲存格數量（供測試與診斷觀察；不影響求值語意）。
    pub fn cached_cell_count(&self) -> usize {
        self.cache.len()
    }

    fn resolve_sheet_idx(&self, name: &str) -> Option<usize> {
        self.sheet_name_map.get(&name.to_ascii_lowercase()).copied()
    }

    /// 求值指定工作表與 A1 座標的儲存格（如 `("Sheet1", "C2")`）。
    pub fn evaluate_cell_ref(&mut self, sheet_name: &str, a1: &str) -> EvalValue {
        let Some(sheet_idx) = self.resolve_sheet_idx(sheet_name) else {
            return EvalValue::Error(FormulaError::Ref);
        };
        let (Some(row), Some(col)) = parse_cell_ref(a1) else {
            // 越出網格邊界的 A1 字串（含 row 0／> 1048576／> XFD）誠實 #REF!。
            return EvalValue::Error(FormulaError::Ref);
        };
        self.expanded_cells = 0;
        let root = Ctx {
            sheet_idx,
            origin: (row, col),
            ast_depth: 0,
            cell_depth: 0,
            total_frames: 0,
        };
        self.eval_cell(root, sheet_idx, row, col)
    }

    /// 直接在指定工作表上下文求值任意公式字串（如 `"=SUM(A1:A5)"`）。
    pub fn evaluate_formula_str(&mut self, sheet_name: &str, formula: &str) -> EvalValue {
        let Some(sheet_idx) = self.resolve_sheet_idx(sheet_name) else {
            return EvalValue::Error(FormulaError::Ref);
        };
        match parse_formula(formula) {
            Ok(expr) => {
                self.expanded_cells = 0;
                let root = Ctx {
                    sheet_idx,
                    origin: (1, 1),
                    ast_depth: 0,
                    cell_depth: 0,
                    total_frames: 0,
                };
                self.eval_expr(&expr, root)
            }
            Err(e) => EvalValue::Error(e),
        }
    }

    /// 求值整張工作表並回傳結構化投影與快取值對照統計。
    pub fn evaluate_sheet(&mut self, sheet_name: &str) -> Option<EvaluatedSheet> {
        let sheet_idx = self.resolve_sheet_idx(sheet_name)?;
        let name = self.sheets[sheet_idx].name.clone();
        let dimension = self.sheets[sheet_idx].dimension.clone();

        let mut coords: Vec<(u32, u32)> = self.sheets[sheet_idx].cells.keys().copied().collect();
        coords.sort_unstable();

        let mut formula_count = 0usize;
        let mut evaluated_ok = 0usize;
        let mut evaluated_err = 0usize;
        let mut cached_checked = 0usize;
        let mut cached_matched = 0usize;
        let mut out_cells = Vec::with_capacity(coords.len());

        for (r, c) in coords {
            let (formula_text, cached_val) = {
                let cell = &self.sheets[sheet_idx].cells[&(r, c)];
                (
                    cell.formula.as_ref().and_then(|f| f.text.clone()),
                    cell_value_to_eval(&cell.value, self.date1904),
                )
            };
            self.expanded_cells = 0;
            let root = Ctx {
                sheet_idx,
                origin: (r, c),
                ast_depth: 0,
                cell_depth: 0,
                total_frames: 0,
            };
            let val = self.eval_cell(root, sheet_idx, r, c);
            let mut cached_matches = None;
            if formula_text.is_some() {
                formula_count += 1;
                // 誠實分帳（F-2）：診斷錯誤（未實作／解析不出／環／深度超限）
                // 算 evaluated_err，不得混進 evaluated_ok。
                if val.is_any_error() {
                    evaluated_err += 1;
                } else {
                    evaluated_ok += 1;
                }
                if !matches!(cached_val, EvalValue::Empty) {
                    cached_checked += 1;
                    let eq = eval_values_approx_eq(&val, &cached_val);
                    if eq {
                        cached_matched += 1;
                    }
                    cached_matches = Some(eq);
                }
            }
            let display = val.display_string();
            out_cells.push(EvaluatedCell {
                reference: format!("{}{}", col_letters(c), r),
                row: r,
                col: c,
                formula: formula_text,
                value: val,
                display,
                cached_matches,
            });
        }

        Some(EvaluatedSheet {
            name,
            dimension,
            formula_count,
            evaluated_ok,
            evaluated_err,
            cached_checked,
            cached_matched,
            cells: out_cells,
        })
    }

    /// 求值單一儲存格。`from` 是呼叫端上下文（決定跨格相依深度），
    /// 進入本格後 `ast_depth` 歸零、`origin` 換成本格座標。
    ///
    /// 兩條深度預算分開計（P1-6）：
    /// - `cell_depth`：跨格相依跳數，每跳一格只加 **1**（不再因
    ///   `eval_cell → eval_expr(Binary) → eval_expr(Cell)` 三層疊加而在 42 格就爆）；
    /// - `ast_depth`：單一公式內的 AST 遞迴深度。
    ///
    /// 深度超限回 `DepthLimit`（引擎診斷錯誤），且**一律不寫入任何快取**
    /// （含祖先格），否則下層算完也永久恢復不了。空格（不存在於 `cells`）
    /// 同樣不寫快取，避免掃空欄把 HashMap 吃暴。
    fn eval_cell(&mut self, from: Ctx, sheet_idx: usize, row: u32, col: u32) -> EvalValue {
        let Some(ctx) = from.cell_child(sheet_idx, (row, col)) else {
            // 幀閘門本身就是診斷錯誤：與快取命中／子樹求值路徑一致，
            // 標記祖先不得把吞錯後的假值落地。
            self.diagnostic_touched = true;
            return EvalValue::Error(FormulaError::DepthLimit);
        };
        let key = (sheet_idx, row, col);
        if let Some(cached) = self.cache.get(&key) {
            // 快取中的診斷錯誤也算「本子樹碰過診斷」，祖先不得落地。
            if cached.is_diagnostic() {
                self.diagnostic_touched = true;
            }
            return cached.clone();
        }
        if !self.visiting.insert(key) {
            // 環是本次求值路徑的狀態，不是可重用的答案：一律不落地快取。
            // 順序無關由 `diagnostic_touched` 阻止吞錯祖先落地、各入口重算保證。
            self.diagnostic_touched = true;
            return EvalValue::Error(FormulaError::Circular);
        }

        // 累計展開預算的作用域是「單一條公式」：進入本格公式前歸零，離開
        // 時還原呼叫端額度，避免跨格子公式互相吃掉額度（P1 修復 1）。
        let outer_expanded = self.expanded_cells;
        self.expanded_cells = 0;
        // 診斷錯誤追蹤只涵蓋本格子樹：外層旗標先保存，子樹求值完再合併。
        let outer_touched = self.diagnostic_touched;
        self.diagnostic_touched = false;
        let mut cacheable = true;
        let val = match self
            .sheets
            .get(sheet_idx)
            .and_then(|s| s.cells.get(&(row, col)))
        {
            None => {
                // 根本不存在這格：不寫快取（P1-7 DoS），值仍是誠實的 Empty。
                cacheable = false;
                EvalValue::Empty
            }
            Some(cell) => {
                if let Some(f) = &cell.formula {
                    // 陣列／資料表公式未實作：誠實 Unsupported，不得只算左上格。
                    let honest = match f.formula_type {
                        FormulaType::Array => Some(EvalValue::Error(FormulaError::Unsupported(
                            "array formula (CSE)".into(),
                        ))),
                        FormulaType::DataTable => Some(EvalValue::Error(
                            FormulaError::Unsupported("dataTable formula".into()),
                        )),
                        _ => None,
                    };
                    if let Some(v) = honest {
                        v
                    } else if let Some(text) = f.text.clone() {
                        match parse_formula(&text) {
                            Ok(expr) => self.eval_expr(&expr, ctx),
                            Err(e) => EvalValue::Error(e),
                        }
                    } else {
                        cell_value_to_eval(&cell.value, self.date1904)
                    }
                } else {
                    cell_value_to_eval(&cell.value, self.date1904)
                }
            }
        };

        self.visiting.remove(&key);
        self.expanded_cells = outer_expanded;
        // 不經 `eval_expr` 就得到診斷值的路徑（陣列／dataTable／解析失敗）
        // 也要標記本子樹碰過診斷，與 `eval_expr` 的入口追蹤對稱。
        if val.is_diagnostic() {
            self.diagnostic_touched = true;
        }
        let touched = self.diagnostic_touched;
        self.diagnostic_touched = outer_touched || touched;
        // 診斷錯誤（DepthLimit／ExpansionLimit／Unsupported／ParseError／
        // Circular）在任何祖先格都不得落地：它們是「暫時算不下去」而非
        // 「算出的答案」。只要本格子樹碰過診斷錯誤（即使被 ISNUMBER／COUNT
        // 等吞成假值），整格都不寫快取，下層之後算完才能重新得到正確答案
        // （第二輪必修 4）。
        //
        // 例外：本格的最終值若本身就是「確定性」的 Unsupported／ParseError，
        // 快取它是誠實的（同一份活頁簿不會突然支援該語法），可避免 corpus
        // 反覆重算。DepthLimit／ExpansionLimit／Circular 仍一律不落地：
        // 深度與展開是資源狀態、環是本次求值路徑狀態，之後都可能算得出來。
        let cache_own_diagnostic = match &val {
            EvalValue::Error(e) if e.is_diagnostic() => matches!(
                e,
                FormulaError::Unsupported(_) | FormulaError::ParseError(_)
            ),
            _ => false,
        };
        if cacheable && (cache_own_diagnostic || (!touched && !val.is_diagnostic())) {
            self.cache.insert(key, val.clone());
        }
        val
    }

    /// 對外求值入口：統一把「結果是診斷錯誤」記進本格子樹的追蹤旗標，
    /// 讓任何吞掉診斷錯誤的函式路徑也無法把假值寫進快取。
    fn eval_expr(&mut self, expr: &Expr, ctx: Ctx) -> EvalValue {
        let v = self.eval_expr_inner(expr, ctx);
        if v.is_diagnostic() {
            self.diagnostic_touched = true;
        }
        v
    }

    fn eval_expr_inner(&mut self, expr: &Expr, ctx: Ctx) -> EvalValue {
        let sheet_idx = ctx.sheet_idx;
        let origin = ctx.origin;
        // 單式 AST 深度、跨格鏈深度、總幀數三重預算：任一超頂即回
        // DepthLimit（引擎診斷錯誤，上層不得寫入快取）。
        if ctx.ast_depth > MAX_EVAL_DEPTH
            || ctx.cell_depth > MAX_CELL_DEPTH
            || ctx.total_frames > MAX_EVAL_FRAMES
        {
            return EvalValue::Error(FormulaError::DepthLimit);
        }
        match expr {
            Expr::Number(n) => finite_num(*n),
            Expr::Text(s) => EvalValue::Text(s.clone()),
            Expr::Bool(b) => EvalValue::Bool(*b),
            Expr::Error(e) => EvalValue::Error(e.clone()),
            Expr::EmptyArg => EvalValue::Empty,
            Expr::Cell(cr) => {
                let target_sheet = match &cr.sheet {
                    Some(name) => match self.resolve_sheet_idx(name) {
                        Some(idx) => idx,
                        None => return EvalValue::Error(FormulaError::Ref),
                    },
                    None => sheet_idx,
                };
                self.eval_cell(ctx, target_sheet, cr.row, cr.col)
            }
            Expr::Range(rr) => {
                // 純量語境：依 `origin` 做舊式隱式交集（同列取交、同欄取交，
                // 取不到交集就誠實 Unsupported，不得靜默拿左上格冒充）。
                let Ok(bounds) = self.resolve_range_bounds(rr, sheet_idx) else {
                    return EvalValue::Error(FormulaError::Ref);
                };
                match implicit_intersection_cell(&bounds, origin) {
                    Some((r, c)) => self.eval_cell(ctx, bounds.sheet_idx, r, c),
                    None => EvalValue::Error(FormulaError::Unsupported(
                        "implicit intersection out of range".into(),
                    )),
                }
            }
            Expr::Name(n) => EvalValue::Error(FormulaError::Unsupported(format!("name:{n}"))),
            Expr::Unary { op, expr } => {
                let v = self.eval_expr(expr, ctx.ast());
                match op {
                    UnaryOp::Plus => match v.to_number() {
                        Ok(n) => finite_num(n),
                        Err(e) => EvalValue::Error(e),
                    },
                    UnaryOp::Neg => match v.to_number() {
                        Ok(n) => finite_num(-n),
                        Err(e) => EvalValue::Error(e),
                    },
                    UnaryOp::Percent => match v.to_number() {
                        Ok(n) => finite_num(n / 100.0),
                        Err(e) => EvalValue::Error(e),
                    },
                }
            }
            Expr::Binary { op, left, right } => {
                let l = self.eval_expr(left, ctx.ast());
                if let EvalValue::Error(e) = l {
                    return EvalValue::Error(e);
                }
                let r = self.eval_expr(right, ctx.ast());
                if let EvalValue::Error(e) = r {
                    return EvalValue::Error(e);
                }
                eval_binary(*op, &l, &r)
            }
            // `IF` 走獨立輕量路徑：`eval_call` 的巨型 match 每層約 28KB 棧框，
            // 深層巢狀 IF 鏈會在幀閘門之前先耗盡 libtest／wasm 棧。把最常見的
            // IF 移出後，100 列鏈 debug 實測約 0.94MB（1MB 棧可過），不再於
            // 65 列就爆棧或誤回 DepthLimit（第四輪修復 2）。
            Expr::Call { name, args } if name.eq_ignore_ascii_case("IF") => {
                self.eval_if(args, ctx.ast())
            }
            Expr::Call { name, args } => self.eval_call(name, args, ctx.ast()),
        }
    }

    fn resolve_range_bounds(
        &self,
        rr: &RangeRef,
        cur_sheet: usize,
    ) -> Result<ResolvedRange, FormulaError> {
        let target_sheet = match &rr.sheet {
            Some(name) => self.resolve_sheet_idx(name).ok_or(FormulaError::Ref)?,
            None => cur_sheet,
        };
        let sheet = self.sheets.get(target_sheet).ok_or(FormulaError::Ref)?;
        // 顯式端點必須已落在網格內（parse 層已擋越界；這裡是防其他建構路徑
        // 漏網的第二道閘門）。整欄／整列（None 端）才由工作表實際外框決定，
        // 並夾緊在 Excel 網格上界內——顯式 `Some(end)` 一值不動（P1-5：
        // ROWS(A1:A10) 在單列工作表也要回 10）。
        for (v, max) in [
            (rr.start_row, GRID_MAX_ROW),
            (rr.end_row, GRID_MAX_ROW),
            (rr.start_col, GRID_MAX_COL),
            (rr.end_col, GRID_MAX_COL),
        ] {
            if let Some(v) = v {
                if v == 0 || v > max {
                    return Err(FormulaError::Ref);
                }
            }
        }
        let r1 = rr.start_row.unwrap_or(1);
        let c1 = rr.start_col.unwrap_or(1);
        let r2 = rr.end_row.unwrap_or_else(|| {
            // 整列範圍 fallback：工作表實際高度，不超過網格上界。
            sheet.max_row.clamp(1, GRID_MAX_ROW).max(r1)
        });
        let c2 = rr.end_col.unwrap_or_else(|| {
            // 整欄範圍 fallback：同上，不超過 XFD。
            sheet.max_col.clamp(1, GRID_MAX_COL).max(c1)
        });
        Ok(ResolvedRange {
            sheet_idx: target_sheet,
            r1,
            c1,
            r2,
            c2,
        })
    }

    fn collect_arg_values(
        &mut self,
        args: &[Expr],
        ctx: Ctx,
    ) -> Result<Vec<EvalValue>, FormulaError> {
        let sheet_idx = ctx.sheet_idx;
        let mut out = Vec::new();
        for arg in args {
            match arg {
                Expr::Range(rr) => {
                    let b = self.resolve_range_bounds(rr, sheet_idx)?;
                    // 範圍大小一律 u64 算術（P0-1：u32 差值 +1 可溢位）。
                    let count = (u64::from(b.r2) - u64::from(b.r1) + 1)
                        .saturating_mul(u64::from(b.c2) - u64::from(b.c1) + 1);
                    // 累計上限（P1-7）：不只單參數，整條引數列加總也要守，
                    // 否則 =SUM(A1:A200000, A1:A200000, ...) 可重複繞過。
                    if count > MAX_RANGE_CELLS as u64
                        || out.len() as u64 + count > MAX_TOTAL_EXPANDED_CELLS as u64
                    {
                        return Err(FormulaError::Num);
                    }
                    for r in b.r1..=b.r2 {
                        for c in b.c1..=b.c2 {
                            out.push(self.eval_cell(ctx, b.sheet_idx, r, c));
                        }
                    }
                }
                other => out.push(self.eval_expr(other, ctx.ast())),
            }
        }
        Ok(out)
    }

    fn eval_range_matrix(
        &mut self,
        expr: &Expr,
        ctx: Ctx,
    ) -> Result<(usize, usize, Vec<EvalValue>), FormulaError> {
        let sheet_idx = ctx.sheet_idx;
        match expr {
            Expr::Range(rr) => {
                let b = self.resolve_range_bounds(rr, sheet_idx)?;
                let rows = u64::from(b.r2) - u64::from(b.r1) + 1;
                let cols = u64::from(b.c2) - u64::from(b.c1) + 1;
                let cells = rows.saturating_mul(cols);
                // 單範圍上限＋單一公式的累計上限（第二輪必修 3、第四輪修復 1）：
                // SUMPRODUCT／COUNTIFS／*IFS 會多次呼叫本函式，若只守單一
                // 範圍，重複 20 萬格引數仍可繞過。單一範圍過大仍是 Excel
                // 語意的 #NUM!；**累計**超限則是引擎資源診斷錯誤，不得落地。
                if cells > MAX_RANGE_CELLS as u64 {
                    return Err(FormulaError::Num);
                }
                if self.expanded_cells as u64 + cells > MAX_TOTAL_EXPANDED_CELLS as u64 {
                    return Err(FormulaError::ExpansionLimit);
                }
                self.expanded_cells = self.expanded_cells.saturating_add(cells as usize);
                let rows = rows as usize;
                let cols = cols as usize;
                let mut vals = Vec::with_capacity(rows * cols);
                for r in b.r1..=b.r2 {
                    for c in b.c1..=b.c2 {
                        vals.push(self.eval_cell(ctx, b.sheet_idx, r, c));
                    }
                }
                Ok((rows, cols, vals))
            }
            other => {
                // 第五輪修復 4：單格引數也要受累計上限守，否則
                // 「399,999 格範圍＋兩個單格引數」可把累計推過上限。
                if self.expanded_cells as u64 + 1 > MAX_TOTAL_EXPANDED_CELLS as u64 {
                    return Err(FormulaError::ExpansionLimit);
                }
                self.expanded_cells = self.expanded_cells.saturating_add(1);
                Ok((1, 1, vec![self.eval_expr(other, ctx.ast())]))
            }
        }
    }

    /// SUBTOTAL 自身的巢狀排除（第二輪必修 1／1b）：只走訪**直接範圍引數**
    /// 內已存在的稀疏儲存格，跳過本身是 `SUBTOTAL(...)` 的格。不設全域
    /// `skip_cells`，因此絕不外洩到 `eval_range_matrix` 或子格 `eval_cell`。
    fn collect_subtotal_values(
        &mut self,
        args: &[Expr],
        ctx: Ctx,
    ) -> Result<Vec<EvalValue>, FormulaError> {
        let sheet_idx = ctx.sheet_idx;
        let mut out = Vec::new();
        for arg in args {
            match arg {
                Expr::Range(rr) => {
                    let b = self.resolve_range_bounds(rr, sheet_idx)?;
                    let mut coords: Vec<(u32, u32)> = Vec::new();
                    if let Some(sheet) = self.sheets.get(b.sheet_idx) {
                        // 稀疏遍歷：複雜度 O(|sheet.cells|)，不是 O(範圍面積)。
                        // `SUBTOTAL(9,A1:XFD1048576)` 因此不會跑 171 億次。
                        for (&(r, c), cell) in &sheet.cells {
                            if r < b.r1 || r > b.r2 || c < b.c1 || c > b.c2 {
                                continue;
                            }
                            if cell_is_subtotal(cell) {
                                continue;
                            }
                            coords.push((r, c));
                        }
                    }
                    coords.sort_unstable();
                    if out.len() as u64 + coords.len() as u64 > MAX_TOTAL_EXPANDED_CELLS as u64 {
                        return Err(FormulaError::Num);
                    }
                    for (r, c) in coords {
                        out.push(self.eval_cell(ctx, b.sheet_idx, r, c));
                    }
                }
                // 直接單格引數（含跨表）若本身是巢狀 SUBTOTAL，也要排除，
                // 與範圍分支的 `cell_is_subtotal` 語意一致。
                Expr::Cell(cr) => {
                    let target_sheet = match &cr.sheet {
                        Some(name) => self.resolve_sheet_idx(name),
                        None => Some(sheet_idx),
                    };
                    let nested_subtotal = target_sheet
                        .and_then(|idx| self.sheets.get(idx))
                        .and_then(|sheet| sheet.cells.get(&(cr.row, cr.col)))
                        .is_some_and(cell_is_subtotal);
                    if !nested_subtotal {
                        out.push(self.eval_expr(arg, ctx.ast()));
                    }
                }
                other => out.push(self.eval_expr(other, ctx.ast())),
            }
        }
        Ok(out)
    }

    /// `IF` 的輕量求值路徑（語意與原 `eval_call` 的 IF 分支完全相同），
    /// 獨立成小函式以避免深層巢狀 IF 每層背負 `eval_call` 的巨型棧框。
    fn eval_if(&mut self, args: &[Expr], ctx: Ctx) -> EvalValue {
        if args.len() < 2 || args.len() > 3 {
            return EvalValue::Error(FormulaError::Value);
        }
        match self.eval_expr(&args[0], ctx).to_bool() {
            Ok(true) => self.eval_expr(&args[1], ctx),
            Ok(false) => {
                if args.len() == 3 {
                    self.eval_expr(&args[2], ctx)
                } else {
                    EvalValue::Bool(false)
                }
            }
            Err(e) => EvalValue::Error(e),
        }
    }

    fn eval_call(&mut self, name: &str, args: &[Expr], ctx: Ctx) -> EvalValue {
        let sheet_idx = ctx.sheet_idx;
        let origin = ctx.origin;
        match name {
            // ---------------- 邏輯 ----------------
            "TRUE" => EvalValue::Bool(true),
            "FALSE" => EvalValue::Bool(false),
            "NA" => EvalValue::Error(FormulaError::Na),
            "PI" => EvalValue::Number(std::f64::consts::PI),
            "NOT" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                match self.eval_expr(&args[0], ctx).to_bool() {
                    Ok(b) => EvalValue::Bool(!b),
                    Err(e) => EvalValue::Error(e),
                }
            }
            "IFERROR" => {
                if args.len() != 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let v = self.eval_expr(&args[0], ctx);
                // 只有 Excel 執行期錯誤可被抓取；引擎診斷錯誤一律穿透
                // （P1-4：IFERROR(UNKNOWN_FN(1),0) 不得偽造成 0）。
                if v.is_error() {
                    self.eval_expr(&args[1], ctx)
                } else {
                    v
                }
            }
            "IFNA" => {
                if args.len() != 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let v = self.eval_expr(&args[0], ctx);
                if v.is_na() {
                    self.eval_expr(&args[1], ctx)
                } else {
                    v
                }
            }
            "IFS" => {
                if args.len() < 2 || !args.len().is_multiple_of(2) {
                    return EvalValue::Error(FormulaError::Value);
                }
                for pair in args.as_chunks::<2>().0 {
                    match self.eval_expr(&pair[0], ctx).to_bool() {
                        Ok(true) => return self.eval_expr(&pair[1], ctx),
                        Ok(false) => {}
                        Err(e) => return EvalValue::Error(e),
                    }
                }
                EvalValue::Error(FormulaError::Na)
            }
            "SWITCH" => {
                if args.len() < 3 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let target = self.eval_expr(&args[0], ctx);
                if target.is_any_error() {
                    return target;
                }
                let mut i = 1;
                while i + 1 < args.len() {
                    let cand = self.eval_expr(&args[i], ctx);
                    if cand.is_diagnostic() {
                        return cand;
                    }
                    if eval_values_equal(&target, &cand) {
                        return self.eval_expr(&args[i + 1], ctx);
                    }
                    i += 2;
                }
                if i < args.len() {
                    self.eval_expr(&args[i], ctx)
                } else {
                    EvalValue::Error(FormulaError::Na)
                }
            }
            "AND" | "OR" | "XOR" => {
                let vals = match self.collect_arg_values(args, ctx) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let mut any_logical = false;
                let mut acc_and = true;
                let mut acc_or = false;
                let mut true_count = 0usize;
                for v in vals {
                    match v {
                        EvalValue::Error(e) => return EvalValue::Error(e),
                        EvalValue::Bool(b) => {
                            any_logical = true;
                            acc_and &= b;
                            acc_or |= b;
                            if b {
                                true_count += 1;
                            }
                        }
                        EvalValue::Number(n) => {
                            any_logical = true;
                            let b = n != 0.0;
                            acc_and &= b;
                            acc_or |= b;
                            if b {
                                true_count += 1;
                            }
                        }
                        _ => {}
                    }
                }
                if !any_logical {
                    return EvalValue::Error(FormulaError::Value);
                }
                EvalValue::Bool(match name {
                    "AND" => acc_and,
                    "OR" => acc_or,
                    _ => true_count % 2 == 1,
                })
            }

            // ---------------- 聚合與統計 ----------------
            "SUM" => {
                let vals = match self.collect_arg_values(args, ctx) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let mut sum = 0.0;
                for v in vals {
                    match v {
                        EvalValue::Error(e) => return EvalValue::Error(e),
                        EvalValue::Number(n) => sum += n,
                        _ => {}
                    }
                }
                finite_num(sum)
            }
            "AVERAGE" => {
                let vals = match self.collect_arg_values(args, ctx) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let mut sum = 0.0;
                let mut count = 0usize;
                for v in vals {
                    match v {
                        EvalValue::Error(e) => return EvalValue::Error(e),
                        EvalValue::Number(n) => {
                            sum += n;
                            count += 1;
                        }
                        _ => {}
                    }
                }
                if count == 0 {
                    EvalValue::Error(FormulaError::Div0)
                } else {
                    finite_num(sum / count as f64)
                }
            }
            "MIN" | "MAX" => {
                let vals = match self.collect_arg_values(args, ctx) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let mut best: Option<f64> = None;
                for v in vals {
                    match v {
                        EvalValue::Error(e) => return EvalValue::Error(e),
                        EvalValue::Number(n) => {
                            best = Some(match best {
                                None => n,
                                Some(b) => {
                                    if name == "MIN" {
                                        b.min(n)
                                    } else {
                                        b.max(n)
                                    }
                                }
                            });
                        }
                        _ => {}
                    }
                }
                finite_num(best.unwrap_or(0.0))
            }
            "COUNT" => {
                let vals = match self.collect_arg_values(args, ctx) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                if let Some(d) = first_diagnostic(&vals) {
                    return d;
                }
                let c = vals
                    .iter()
                    .filter(|v| matches!(v, EvalValue::Number(_)))
                    .count();
                EvalValue::Number(c as f64)
            }
            "COUNTA" => {
                let vals = match self.collect_arg_values(args, ctx) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                if let Some(d) = first_diagnostic(&vals) {
                    return d;
                }
                let c = vals
                    .iter()
                    .filter(|v| !matches!(v, EvalValue::Empty))
                    .count();
                EvalValue::Number(c as f64)
            }
            "COUNTBLANK" => {
                let vals = match self.collect_arg_values(args, ctx) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                if let Some(d) = first_diagnostic(&vals) {
                    return d;
                }
                let c = vals
                    .iter()
                    .filter(|v| {
                        matches!(v, EvalValue::Empty)
                            || matches!(v, EvalValue::Text(s) if s.is_empty())
                    })
                    .count();
                EvalValue::Number(c as f64)
            }
            "PRODUCT" => {
                let vals = match self.collect_arg_values(args, ctx) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let mut prod = 1.0;
                let mut any = false;
                for v in vals {
                    match v {
                        EvalValue::Error(e) => return EvalValue::Error(e),
                        EvalValue::Number(n) => {
                            prod *= n;
                            any = true;
                        }
                        _ => {}
                    }
                }
                finite_num(if any { prod } else { 0.0 })
            }
            "SUMPRODUCT" => {
                if args.is_empty() {
                    return EvalValue::Error(FormulaError::Value);
                }
                let mut arrays = Vec::with_capacity(args.len());
                for a in args {
                    match self.eval_range_matrix(a, ctx) {
                        Ok((r, c, v)) => arrays.push((r, c, v)),
                        Err(e) => return EvalValue::Error(e),
                    }
                }
                let (r0, c0, _) = &arrays[0];
                if arrays.iter().any(|(r, c, _)| r != r0 || c != c0) {
                    return EvalValue::Error(FormulaError::Value);
                }
                let len = r0 * c0;
                let mut total = 0.0;
                for i in 0..len {
                    let mut p = 1.0;
                    for (_, _, v) in &arrays {
                        match &v[i] {
                            EvalValue::Error(e) => return EvalValue::Error(e.clone()),
                            EvalValue::Number(n) => p *= *n,
                            _ => p = 0.0,
                        }
                    }
                    total += p;
                }
                finite_num(total)
            }
            "SUBTOTAL" => {
                if args.len() < 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let code = match self.eval_expr(&args[0], ctx).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return EvalValue::Error(e),
                };
                // 101..111（忽略隱藏列）未實作：`SheetIndex` 目前沒保存
                // `row/@hidden`，靜默減 100 等於對含隱藏列的工作表算錯，
                // 誠實 Unsupported（P1-10）。
                if (101..=111).contains(&code) {
                    return EvalValue::Error(FormulaError::Unsupported(format!(
                        "SUBTOTAL({code}): hidden-row filtering"
                    )));
                }
                let delegated = match code {
                    1 => "AVERAGE",
                    2 => "COUNT",
                    3 => "COUNTA",
                    4 => "MAX",
                    5 => "MIN",
                    6 => "PRODUCT",
                    9 => "SUM",
                    _ => {
                        return EvalValue::Error(FormulaError::Unsupported(format!(
                            "SUBTOTAL({code})"
                        )))
                    }
                };
                // SUBTOTAL(1..11) 必須排除範圍內的巢狀 SUBTOTAL 格（總計列
                // 不重複加總）：在收集直接範圍引數時就地過濾，不設全域狀態。
                match self.collect_subtotal_values(&args[1..], ctx) {
                    Ok(vals) => subtotal_aggregate(delegated, &vals),
                    Err(e) => EvalValue::Error(e),
                }
            }

            // ---------------- 條件聚合 ----------------
            "COUNTIF" => {
                if args.len() != 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let (_, _, vals) = match self.eval_range_matrix(&args[0], ctx) {
                    Ok(m) => m,
                    Err(e) => return EvalValue::Error(e),
                };
                if let Some(d) = first_diagnostic(&vals) {
                    return d;
                }
                let crit = self.eval_expr(&args[1], ctx);
                if crit.is_diagnostic() {
                    return crit;
                }
                let count = vals.iter().filter(|v| matches_criteria(v, &crit)).count();
                EvalValue::Number(count as f64)
            }
            "SUMIF" | "AVERAGEIF" => {
                if args.len() < 2 || args.len() > 3 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let (_, _, crit_vals) = match self.eval_range_matrix(&args[0], ctx) {
                    Ok(m) => m,
                    Err(e) => return EvalValue::Error(e),
                };
                if let Some(d) = first_diagnostic(&crit_vals) {
                    return d;
                }
                let crit = self.eval_expr(&args[1], ctx);
                if crit.is_diagnostic() {
                    return crit;
                }
                let sum_vals = if args.len() == 3 {
                    match self.eval_range_matrix(&args[2], ctx) {
                        Ok((_, _, v)) => v,
                        Err(e) => return EvalValue::Error(e),
                    }
                } else {
                    crit_vals.clone()
                };
                if let Some(d) = first_diagnostic(&sum_vals) {
                    return d;
                }
                let mut sum = 0.0;
                let mut cnt = 0usize;
                for (cv, sv) in crit_vals.iter().zip(sum_vals.iter()) {
                    if matches_criteria(cv, &crit) {
                        if let EvalValue::Number(n) = sv {
                            sum += n;
                            cnt += 1;
                        }
                    }
                }
                if name == "SUMIF" {
                    finite_num(sum)
                } else if cnt == 0 {
                    EvalValue::Error(FormulaError::Div0)
                } else {
                    finite_num(sum / cnt as f64)
                }
            }
            "COUNTIFS" => {
                if args.len() < 2 || !args.len().is_multiple_of(2) {
                    return EvalValue::Error(FormulaError::Value);
                }
                let mut pairs = Vec::new();
                for ch in args.as_chunks::<2>().0 {
                    let (_, _, vals) = match self.eval_range_matrix(&ch[0], ctx) {
                        Ok(m) => m,
                        Err(e) => return EvalValue::Error(e),
                    };
                    if let Some(d) = first_diagnostic(&vals) {
                        return d;
                    }
                    let crit = self.eval_expr(&ch[1], ctx);
                    if crit.is_diagnostic() {
                        return crit;
                    }
                    pairs.push((vals, crit));
                }
                let len = pairs[0].0.len();
                if pairs.iter().any(|(v, _)| v.len() != len) {
                    return EvalValue::Error(FormulaError::Value);
                }
                let mut count = 0usize;
                for i in 0..len {
                    if pairs.iter().all(|(v, c)| matches_criteria(&v[i], c)) {
                        count += 1;
                    }
                }
                EvalValue::Number(count as f64)
            }
            "SUMIFS" | "AVERAGEIFS" | "MINIFS" | "MAXIFS" => {
                if args.len() < 3 || !(args.len() - 1).is_multiple_of(2) {
                    return EvalValue::Error(FormulaError::Value);
                }
                let (_, _, target_vals) = match self.eval_range_matrix(&args[0], ctx) {
                    Ok(m) => m,
                    Err(e) => return EvalValue::Error(e),
                };
                if let Some(d) = first_diagnostic(&target_vals) {
                    return d;
                }
                let mut pairs = Vec::new();
                for ch in args[1..].as_chunks::<2>().0 {
                    let (_, _, vals) = match self.eval_range_matrix(&ch[0], ctx) {
                        Ok(m) => m,
                        Err(e) => return EvalValue::Error(e),
                    };
                    if let Some(d) = first_diagnostic(&vals) {
                        return d;
                    }
                    let crit = self.eval_expr(&ch[1], ctx);
                    if crit.is_diagnostic() {
                        return crit;
                    }
                    pairs.push((vals, crit));
                }
                let len = target_vals.len();
                if pairs.iter().any(|(v, _)| v.len() != len) {
                    return EvalValue::Error(FormulaError::Value);
                }
                let mut matched = Vec::new();
                for i in 0..len {
                    if pairs.iter().all(|(v, c)| matches_criteria(&v[i], c)) {
                        if let EvalValue::Number(n) = target_vals[i] {
                            matched.push(n);
                        }
                    }
                }
                match name {
                    "SUMIFS" => finite_num(matched.iter().sum()),
                    "AVERAGEIFS" => {
                        if matched.is_empty() {
                            EvalValue::Error(FormulaError::Div0)
                        } else {
                            finite_num(matched.iter().sum::<f64>() / matched.len() as f64)
                        }
                    }
                    "MINIFS" => finite_num(matched.into_iter().reduce(f64::min).unwrap_or(0.0)),
                    _ => finite_num(matched.into_iter().reduce(f64::max).unwrap_or(0.0)),
                }
            }

            // ---------------- 數學函式 ----------------
            "ABS" => self.unary_num(args, ctx, f64::abs),
            "INT" => self.unary_num(args, ctx, f64::floor),
            "SIGN" => self.unary_num(args, ctx, |x| {
                if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    0.0
                }
            }),
            "SQRT" => self.unary_num(args, ctx, |x| if x < 0.0 { f64::NAN } else { x.sqrt() }),
            "RADIANS" => self.unary_num(args, ctx, f64::to_radians),
            "DEGREES" => self.unary_num(args, ctx, f64::to_degrees),
            "SIN" => self.unary_num(args, ctx, f64::sin),
            "COS" => self.unary_num(args, ctx, f64::cos),
            "TAN" => self.unary_num(args, ctx, f64::tan),
            "EXP" => self.unary_num(args, ctx, f64::exp),
            "LN" => self.unary_num(args, ctx, |x| if x <= 0.0 { f64::NAN } else { x.ln() }),
            "LOG10" => self.unary_num(args, ctx, |x| if x <= 0.0 { f64::NAN } else { x.log10() }),
            "LOG" => {
                if args.is_empty() || args.len() > 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let x = match self.eval_expr(&args[0], ctx).to_number() {
                    Ok(n) if n > 0.0 => n,
                    Ok(_) => return EvalValue::Error(FormulaError::Num),
                    Err(e) => return EvalValue::Error(e),
                };
                let base = if args.len() == 2 {
                    match self.eval_expr(&args[1], ctx).to_number() {
                        Ok(b) if b > 0.0 && b != 1.0 => b,
                        Ok(_) => return EvalValue::Error(FormulaError::Num),
                        Err(e) => return EvalValue::Error(e),
                    }
                } else {
                    10.0
                };
                finite_num(x.log(base))
            }
            "ROUND" | "ROUNDUP" | "ROUNDDOWN" | "TRUNC" => {
                if args.is_empty() || args.len() > 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let x = match self.eval_expr(&args[0], ctx).to_number() {
                    Ok(n) => n,
                    Err(e) => return EvalValue::Error(e),
                };
                let digits = if args.len() == 2 {
                    match self.eval_expr(&args[1], ctx).to_number() {
                        Ok(d) => d.trunc() as i32,
                        Err(e) => return EvalValue::Error(e),
                    }
                } else {
                    0
                };
                let factor = 10f64.powi(digits);
                let scaled = x * factor;
                let res = match name {
                    "ROUND" => scaled.round() / factor,
                    "ROUNDUP" => {
                        let r = if scaled >= 0.0 {
                            scaled.ceil()
                        } else {
                            scaled.floor()
                        };
                        r / factor
                    }
                    _ => scaled.trunc() / factor,
                };
                finite_num(res)
            }
            "MOD" => {
                if args.len() != 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let n = match self.eval_expr(&args[0], ctx).to_number() {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let d = match self.eval_expr(&args[1], ctx).to_number() {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                if d == 0.0 {
                    return EvalValue::Error(FormulaError::Div0);
                }
                finite_num(n - d * (n / d).floor())
            }
            "POWER" => {
                if args.len() != 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let a = match self.eval_expr(&args[0], ctx).to_number() {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let b = match self.eval_expr(&args[1], ctx).to_number() {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                finite_num(a.powf(b))
            }

            // ---------------- 查詢與參照 ----------------
            "ROW" => {
                if args.is_empty() {
                    return EvalValue::Number(origin.0 as f64);
                }
                match &args[0] {
                    Expr::Cell(c) => EvalValue::Number(c.row as f64),
                    Expr::Range(r) => EvalValue::Number(r.start_row.unwrap_or(1) as f64),
                    _ => EvalValue::Error(FormulaError::Value),
                }
            }
            "COLUMN" => {
                if args.is_empty() {
                    return EvalValue::Number(origin.1 as f64);
                }
                match &args[0] {
                    Expr::Cell(c) => EvalValue::Number(c.col as f64),
                    Expr::Range(r) => EvalValue::Number(r.start_col.unwrap_or(1) as f64),
                    _ => EvalValue::Error(FormulaError::Value),
                }
            }
            "ROWS" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                match &args[0] {
                    Expr::Cell(_) => EvalValue::Number(1.0),
                    Expr::Range(r) => match self.resolve_range_bounds(r, sheet_idx) {
                        Ok(b) => EvalValue::Number((u64::from(b.r2) - u64::from(b.r1) + 1) as f64),
                        Err(e) => EvalValue::Error(e),
                    },
                    _ => EvalValue::Error(FormulaError::Value),
                }
            }
            "COLUMNS" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                match &args[0] {
                    Expr::Cell(_) => EvalValue::Number(1.0),
                    Expr::Range(r) => match self.resolve_range_bounds(r, sheet_idx) {
                        Ok(b) => EvalValue::Number((u64::from(b.c2) - u64::from(b.c1) + 1) as f64),
                        Err(e) => EvalValue::Error(e),
                    },
                    _ => EvalValue::Error(FormulaError::Value),
                }
            }
            "INDIRECT" => {
                if args.is_empty() || args.len() > 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let text = match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(s) => s,
                    Err(e) => return EvalValue::Error(e),
                };
                // 第二參數 `a1` 必須真求值（P1-11）：錯誤不得吞；false（R1C1）
                // 本引擎未實作 → 誠實 Unsupported，不得把 R1C1 字串當 A1 解。
                if args.len() == 2 {
                    match self.eval_expr(&args[1], ctx.ast()).to_bool() {
                        Ok(true) => {}
                        Ok(false) => {
                            return EvalValue::Error(FormulaError::Unsupported(
                                "INDIRECT:R1C1".into(),
                            ));
                        }
                        Err(e) => return EvalValue::Error(e),
                    }
                }
                match parse_formula(&text) {
                    Ok(Expr::Cell(cr)) => self.eval_expr(&Expr::Cell(cr), ctx),
                    Ok(Expr::Range(rr)) => self.eval_expr(&Expr::Range(rr), ctx),
                    _ => EvalValue::Error(FormulaError::Ref),
                }
            }
            "CHOOSE" => {
                if args.len() < 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let idx = match self.eval_expr(&args[0], ctx).to_number() {
                    Ok(n) if n >= 1.0 && (n.trunc() as usize) < args.len() => n.trunc() as usize,
                    Ok(_) => return EvalValue::Error(FormulaError::Value),
                    Err(e) => return EvalValue::Error(e),
                };
                self.eval_expr(&args[idx], ctx)
            }
            "VLOOKUP" => {
                if args.len() < 3 || args.len() > 4 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let needle = self.eval_expr(&args[0], ctx);
                if needle.is_any_error() {
                    return needle;
                }
                let (rows, cols, table) = match self.eval_range_matrix(&args[1], ctx) {
                    Ok(m) => m,
                    Err(e) => return EvalValue::Error(e),
                };
                if let Some(d) = first_diagnostic(&table) {
                    return d;
                }
                let col_idx = match self.eval_expr(&args[2], ctx).to_number() {
                    Ok(n) if n >= 1.0 => n.trunc() as usize,
                    Ok(_) => return EvalValue::Error(FormulaError::Value),
                    Err(e) => return EvalValue::Error(e),
                };
                if col_idx > cols {
                    return EvalValue::Error(FormulaError::Ref);
                }
                let approx = if args.len() == 4 {
                    match self.eval_expr(&args[3], ctx).to_bool() {
                        Ok(b) => b,
                        Err(e) => return EvalValue::Error(e),
                    }
                } else {
                    true
                };
                if !approx {
                    for r in 0..rows {
                        if eval_values_equal(&table[r * cols], &needle) {
                            return table[r * cols + (col_idx - 1)].clone();
                        }
                    }
                    EvalValue::Error(FormulaError::Na)
                } else {
                    let mut best: Option<usize> = None;
                    for r in 0..rows {
                        let k = &table[r * cols];
                        if let Some(ord) = compare_same_type(k, &needle) {
                            if ord <= std::cmp::Ordering::Equal {
                                best = Some(r);
                            } else {
                                break;
                            }
                        }
                    }
                    match best {
                        Some(r) => table[r * cols + (col_idx - 1)].clone(),
                        None => EvalValue::Error(FormulaError::Na),
                    }
                }
            }
            "HLOOKUP" => {
                if args.len() < 3 || args.len() > 4 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let needle = self.eval_expr(&args[0], ctx);
                if needle.is_any_error() {
                    return needle;
                }
                let (rows, cols, table) = match self.eval_range_matrix(&args[1], ctx) {
                    Ok(m) => m,
                    Err(e) => return EvalValue::Error(e),
                };
                if let Some(d) = first_diagnostic(&table) {
                    return d;
                }
                let row_idx = match self.eval_expr(&args[2], ctx).to_number() {
                    Ok(n) if n >= 1.0 => n.trunc() as usize,
                    Ok(_) => return EvalValue::Error(FormulaError::Value),
                    Err(e) => return EvalValue::Error(e),
                };
                if row_idx > rows {
                    return EvalValue::Error(FormulaError::Ref);
                }
                let approx = if args.len() == 4 {
                    match self.eval_expr(&args[3], ctx).to_bool() {
                        Ok(b) => b,
                        Err(e) => return EvalValue::Error(e),
                    }
                } else {
                    true
                };
                if !approx {
                    for c in 0..cols {
                        if eval_values_equal(&table[c], &needle) {
                            return table[(row_idx - 1) * cols + c].clone();
                        }
                    }
                    EvalValue::Error(FormulaError::Na)
                } else {
                    let mut best: Option<usize> = None;
                    for (c, cell_v) in table.iter().enumerate().take(cols) {
                        if let Some(ord) = compare_same_type(cell_v, &needle) {
                            if ord <= std::cmp::Ordering::Equal {
                                best = Some(c);
                            } else {
                                break;
                            }
                        }
                    }
                    match best {
                        Some(c) => table[(row_idx - 1) * cols + c].clone(),
                        None => EvalValue::Error(FormulaError::Na),
                    }
                }
            }
            "INDEX" => {
                if args.len() < 2 || args.len() > 3 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let (rows, cols, table) = match self.eval_range_matrix(&args[0], ctx) {
                    Ok(m) => m,
                    Err(e) => return EvalValue::Error(e),
                };
                let r_num = match self.eval_expr(&args[1], ctx).to_number() {
                    Ok(n) if n >= 1.0 => n.trunc() as usize,
                    Ok(_) => return EvalValue::Error(FormulaError::Value),
                    Err(e) => return EvalValue::Error(e),
                };
                let c_num = if args.len() == 3 && !matches!(args[2], Expr::EmptyArg) {
                    match self.eval_expr(&args[2], ctx).to_number() {
                        Ok(n) if n >= 1.0 => n.trunc() as usize,
                        Ok(_) => return EvalValue::Error(FormulaError::Value),
                        Err(e) => return EvalValue::Error(e),
                    }
                } else {
                    1
                };
                if rows == 1 && args.len() == 2 {
                    if r_num > cols {
                        return EvalValue::Error(FormulaError::Ref);
                    }
                    return table[r_num - 1].clone();
                }
                if r_num > rows || c_num > cols {
                    return EvalValue::Error(FormulaError::Ref);
                }
                table[(r_num - 1) * cols + (c_num - 1)].clone()
            }
            "MATCH" => {
                if args.len() < 2 || args.len() > 3 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let needle = self.eval_expr(&args[0], ctx);
                if needle.is_any_error() {
                    return needle;
                }
                let (_, _, vals) = match self.eval_range_matrix(&args[1], ctx) {
                    Ok(m) => m,
                    Err(e) => return EvalValue::Error(e),
                };
                if let Some(d) = first_diagnostic(&vals) {
                    return d;
                }
                let match_type = if args.len() == 3 {
                    match self.eval_expr(&args[2], ctx).to_number() {
                        Ok(n) => n.trunc() as i32,
                        Err(e) => return EvalValue::Error(e),
                    }
                } else {
                    1
                };
                if match_type == 0 {
                    for (i, v) in vals.iter().enumerate() {
                        if eval_values_equal(v, &needle) {
                            return EvalValue::Number((i + 1) as f64);
                        }
                    }
                    EvalValue::Error(FormulaError::Na)
                } else if match_type > 0 {
                    let mut best = None;
                    for (i, v) in vals.iter().enumerate() {
                        if let Some(ord) = compare_same_type(v, &needle) {
                            if ord <= std::cmp::Ordering::Equal {
                                best = Some(i + 1);
                            } else {
                                break;
                            }
                        }
                    }
                    best.map(|i| EvalValue::Number(i as f64))
                        .unwrap_or(EvalValue::Error(FormulaError::Na))
                } else {
                    let mut best = None;
                    for (i, v) in vals.iter().enumerate() {
                        if let Some(ord) = compare_same_type(v, &needle) {
                            if ord >= std::cmp::Ordering::Equal {
                                best = Some(i + 1);
                            } else {
                                break;
                            }
                        }
                    }
                    best.map(|i| EvalValue::Number(i as f64))
                        .unwrap_or(EvalValue::Error(FormulaError::Na))
                }
            }

            // ---------------- 資訊函式 ----------------
            "ISBLANK" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let v = self.eval_expr(&args[0], ctx);
                if v.is_diagnostic() {
                    return v;
                }
                EvalValue::Bool(matches!(v, EvalValue::Empty))
            }
            "ISERROR" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let v = self.eval_expr(&args[0], ctx);
                // 診斷錯誤先穿透（不得把 Unsupported 偽造成 TRUE），僅 Excel
                // 執行期錯誤回 TRUE。
                if v.is_diagnostic() {
                    return v;
                }
                EvalValue::Bool(v.is_error())
            }
            "ISERR" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let v = self.eval_expr(&args[0], ctx);
                if v.is_diagnostic() {
                    return v;
                }
                EvalValue::Bool(v.is_error() && !v.is_na())
            }
            "ISNA" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let v = self.eval_expr(&args[0], ctx);
                if v.is_diagnostic() {
                    return v;
                }
                EvalValue::Bool(v.is_na())
            }
            "ISNUMBER" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let v = self.eval_expr(&args[0], ctx);
                if v.is_diagnostic() {
                    return v;
                }
                EvalValue::Bool(matches!(v, EvalValue::Number(_)))
            }
            "ISTEXT" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let v = self.eval_expr(&args[0], ctx);
                if v.is_diagnostic() {
                    return v;
                }
                EvalValue::Bool(matches!(v, EvalValue::Text(_)))
            }
            "ISLOGICAL" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let v = self.eval_expr(&args[0], ctx);
                if v.is_diagnostic() {
                    return v;
                }
                EvalValue::Bool(matches!(v, EvalValue::Bool(_)))
            }
            "N" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                match self.eval_expr(&args[0], ctx) {
                    EvalValue::Number(n) => EvalValue::Number(n),
                    EvalValue::Bool(b) => EvalValue::Number(if b { 1.0 } else { 0.0 }),
                    EvalValue::Error(e) => EvalValue::Error(e),
                    _ => EvalValue::Number(0.0),
                }
            }

            // ---------------- 文字函式 ----------------
            "LEN" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(s) => EvalValue::Number(s.chars().count() as f64),
                    Err(e) => EvalValue::Error(e),
                }
            }
            "UPPER" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(s) => EvalValue::Text(s.to_uppercase()),
                    Err(e) => EvalValue::Error(e),
                }
            }
            "LOWER" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(s) => EvalValue::Text(s.to_lowercase()),
                    Err(e) => EvalValue::Error(e),
                }
            }
            "TRIM" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(s) => {
                        let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
                        EvalValue::Text(collapsed)
                    }
                    Err(e) => EvalValue::Error(e),
                }
            }
            "LEFT" | "RIGHT" => {
                if args.is_empty() || args.len() > 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let s = match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let n = if args.len() == 2 {
                    match self.eval_expr(&args[1], ctx).to_number() {
                        Ok(v) if v >= 0.0 => v.trunc() as usize,
                        Ok(_) => return EvalValue::Error(FormulaError::Value),
                        Err(e) => return EvalValue::Error(e),
                    }
                } else {
                    1
                };
                let chars: Vec<char> = s.chars().collect();
                let res: String = if name == "LEFT" {
                    chars.into_iter().take(n).collect()
                } else {
                    let skip = chars.len().saturating_sub(n);
                    chars.into_iter().skip(skip).collect()
                };
                EvalValue::Text(res)
            }
            "MID" => {
                if args.len() != 3 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let s = match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let start = match self.eval_expr(&args[1], ctx).to_number() {
                    Ok(v) if v >= 1.0 => v.trunc() as usize,
                    Ok(_) => return EvalValue::Error(FormulaError::Value),
                    Err(e) => return EvalValue::Error(e),
                };
                let len = match self.eval_expr(&args[2], ctx).to_number() {
                    Ok(v) if v >= 0.0 => v.trunc() as usize,
                    Ok(_) => return EvalValue::Error(FormulaError::Value),
                    Err(e) => return EvalValue::Error(e),
                };
                let res: String = s.chars().skip(start - 1).take(len).collect();
                EvalValue::Text(res)
            }
            "CONCAT" | "CONCATENATE" => {
                let vals = match self.collect_arg_values(args, ctx) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let mut parts = Vec::with_capacity(vals.len());
                for v in vals {
                    match v.to_text() {
                        Ok(s) => parts.push(s),
                        Err(e) => return EvalValue::Error(e),
                    }
                }
                capped_text(&parts)
            }
            "EXACT" => {
                if args.len() != 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let a = match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(s) => s,
                    Err(e) => return EvalValue::Error(e),
                };
                let b = match self.eval_expr(&args[1], ctx).to_text() {
                    Ok(s) => s,
                    Err(e) => return EvalValue::Error(e),
                };
                EvalValue::Bool(a == b)
            }
            "FIND" | "SEARCH" => {
                if args.len() < 2 || args.len() > 3 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let needle = match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(s) => s,
                    Err(e) => return EvalValue::Error(e),
                };
                let haystack = match self.eval_expr(&args[1], ctx).to_text() {
                    Ok(s) => s,
                    Err(e) => return EvalValue::Error(e),
                };
                let start = if args.len() == 3 {
                    match self.eval_expr(&args[2], ctx).to_number() {
                        Ok(n) if n >= 1.0 => n.trunc() as usize,
                        Ok(_) => return EvalValue::Error(FormulaError::Value),
                        Err(e) => return EvalValue::Error(e),
                    }
                } else {
                    1
                };
                let sub: String = haystack.chars().skip(start - 1).collect();
                let found = if name == "FIND" {
                    sub.find(&needle)
                        .map(|byte_idx| sub[..byte_idx].chars().count())
                } else {
                    let sub_l = sub.to_lowercase();
                    let n_l = needle.to_lowercase();
                    sub_l
                        .find(&n_l)
                        .map(|byte_idx| sub_l[..byte_idx].chars().count())
                };
                match found {
                    Some(offset) => EvalValue::Number((start + offset) as f64),
                    None => EvalValue::Error(FormulaError::Value),
                }
            }
            "SUBSTITUTE" => {
                if args.len() < 3 || args.len() > 4 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let text = match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(s) => s,
                    Err(e) => return EvalValue::Error(e),
                };
                let old = match self.eval_expr(&args[1], ctx).to_text() {
                    Ok(s) => s,
                    Err(e) => return EvalValue::Error(e),
                };
                let new_s = match self.eval_expr(&args[2], ctx).to_text() {
                    Ok(s) => s,
                    Err(e) => return EvalValue::Error(e),
                };
                if old.is_empty() {
                    return EvalValue::Text(text);
                }
                if args.len() == 4 {
                    let inst = match self.eval_expr(&args[3], ctx).to_number() {
                        Ok(n) if n >= 1.0 => n.trunc() as usize,
                        Ok(_) => return EvalValue::Error(FormulaError::Value),
                        Err(e) => return EvalValue::Error(e),
                    };
                    let mut out = String::new();
                    let mut out_chars = 0usize;
                    let mut rest = text.as_str();
                    let mut count = 0usize;
                    while let Some(pos) = rest.find(&old) {
                        count += 1;
                        let head = &rest[..pos];
                        out.push_str(head);
                        out_chars = out_chars.saturating_add(head.chars().count());
                        if count == inst {
                            // 第 inst 次命中也必須守 MAX_TEXT_LEN（第二輪必修 3）：
                            // 舊實作在此提早 return，繞過長度檢查造成指數 OOM。
                            out.push_str(&new_s);
                            out_chars = out_chars.saturating_add(new_s.chars().count());
                            let tail = &rest[pos + old.len()..];
                            out_chars = out_chars.saturating_add(tail.chars().count());
                            if out_chars > MAX_TEXT_LEN {
                                return EvalValue::Error(FormulaError::Value);
                            }
                            out.push_str(tail);
                            return EvalValue::Text(out);
                        }
                        out.push_str(&old);
                        out_chars = out_chars.saturating_add(old.chars().count());
                        if out_chars > MAX_TEXT_LEN {
                            return EvalValue::Error(FormulaError::Value);
                        }
                        rest = &rest[pos + old.len()..];
                    }
                    let tail = rest;
                    out.push_str(tail);
                    out_chars = out_chars.saturating_add(tail.chars().count());
                    if out_chars > MAX_TEXT_LEN {
                        return EvalValue::Error(FormulaError::Value);
                    }
                    EvalValue::Text(out)
                } else {
                    // 先以算術估結果長度（次數×(new-old)），超頂直接回錯，
                    // 不讓 replace 先把記憶體吃下去。
                    let hits = text.matches(old.as_str()).count();
                    let est = text.chars().count()
                        + hits.saturating_mul(
                            new_s.chars().count().saturating_sub(old.chars().count()),
                        );
                    if est > MAX_TEXT_LEN {
                        return EvalValue::Error(FormulaError::Value);
                    }
                    EvalValue::Text(text.replace(&old, &new_s))
                }
            }
            "VALUE" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                match self.eval_expr(&args[0], ctx).to_number() {
                    Ok(n) => finite_num(n),
                    Err(e) => EvalValue::Error(e),
                }
            }
            "REPT" => {
                if args.len() != 2 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let s = match self.eval_expr(&args[0], ctx).to_text() {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
                let n = match self.eval_expr(&args[1], ctx).to_number() {
                    Ok(v) if (0.0..=32767.0).contains(&v) => v.trunc() as usize,
                    Ok(_) => return EvalValue::Error(FormulaError::Value),
                    Err(e) => return EvalValue::Error(e),
                };
                if s.len().saturating_mul(n) > 32767 {
                    return EvalValue::Error(FormulaError::Value);
                }
                EvalValue::Text(s.repeat(n))
            }

            // ---------------- 日期函式 ----------------
            "YEAR" | "MONTH" | "DAY" => {
                if args.len() != 1 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let serial = match self.eval_expr(&args[0], ctx).to_number() {
                    Ok(n) => n,
                    Err(e) => return EvalValue::Error(e),
                };
                match parse_date_serial(serial, self.date1904) {
                    Ok(ParsedDateTime::DateTime {
                        year, month, day, ..
                    }) => EvalValue::Number(match name {
                        "YEAR" => year as f64,
                        "MONTH" => month as f64,
                        _ => day as f64,
                    }),
                    Ok(ParsedDateTime::TimeOnly { .. }) => EvalValue::Number(match name {
                        "YEAR" => {
                            if self.date1904 {
                                1904.0
                            } else {
                                1900.0
                            }
                        }
                        "MONTH" => 1.0,
                        _ => 0.0,
                    }),
                    Ok(_) => EvalValue::Number(match name {
                        "YEAR" => 1900.0,
                        "MONTH" => 2.0,
                        _ => 29.0,
                    }),
                    Err(_) => EvalValue::Error(FormulaError::Num),
                }
            }
            "DATE" => {
                if args.len() != 3 {
                    return EvalValue::Error(FormulaError::Value);
                }
                let y = match self.eval_expr(&args[0], ctx).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return EvalValue::Error(e),
                };
                let m = match self.eval_expr(&args[1], ctx).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return EvalValue::Error(e),
                };
                let d = match self.eval_expr(&args[2], ctx).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return EvalValue::Error(e),
                };
                let year = if (0..1900).contains(&y) { 1900 + y } else { y };
                match ymd_to_serial(year, m, d, self.date1904) {
                    Some(s) => EvalValue::Number(s as f64),
                    None => EvalValue::Error(FormulaError::Num),
                }
            }

            other => EvalValue::Error(FormulaError::Unsupported(format!("fn:{other}"))),
        }
    }

    fn unary_num(&mut self, args: &[Expr], ctx: Ctx, f: fn(f64) -> f64) -> EvalValue {
        if args.len() != 1 {
            return EvalValue::Error(FormulaError::Value);
        }
        match self.eval_expr(&args[0], ctx).to_number() {
            Ok(n) => finite_num(f(n)),
            Err(e) => EvalValue::Error(e),
        }
    }
}

struct ResolvedRange {
    sheet_idx: usize,
    r1: u32,
    c1: u32,
    r2: u32,
    c2: u32,
}

/// 舊式隱式交集（ECMA-376 §18.6 / OOXML "implicit intersection"）：純量語境
/// （如 `=A1:A10+1` 寫在第 5 列）取範圍中與 `origin` **同列**的那格。
///
/// 只實作兩種交集明確的情形，其餘（二維範圍、無交集）誠實回 None 讓上層
/// 轉 `Unsupported`——絕對不得靜默拿左上格冒充（P1-8）。
fn implicit_intersection_cell(b: &ResolvedRange, origin: (u32, u32)) -> Option<(u32, u32)> {
    let same_row = b.r1 <= origin.0 && origin.0 <= b.r2;
    let same_col = b.c1 <= origin.1 && origin.1 <= b.c2;
    if b.c1 == b.c2 && same_row {
        // 條列範圍且 origin 落在跨度內：唯一交點。
        Some((origin.0, b.c1))
    } else if b.r1 == b.r2 && same_col {
        // 條列（row-vector）範圍且 origin 欄落在跨度內。
        Some((b.r1, origin.1))
    } else {
        None
    }
}

/// ISO-8601 日期字串（`t="d"`，如 `2024-03-15`）→ Excel 序號。解析失敗
/// 回 None（上層誠實 Unsupported，不降成文字）。
///
/// 含時間部分（`T` 或空白後接時刻）一律回 None：本引擎沒有可靠的時間→
/// 日期分數換算，靜默截斷會少算 0.5 天而與註解矛盾（第二輪必修 7）。
/// 月／日範圍也在此檢核，避免 `2024-13-45` 被 `ymd_to_serial` 正規化成
/// 看似合法的其他日期。
fn iso_date_to_serial(raw: &str, date1904: bool) -> Option<f64> {
    let s = raw.trim();
    if s.contains(['T', ' ']) {
        return None;
    }
    let mut it = s.split('-');
    let y: i32 = it.next()?.parse().ok()?;
    let m: i32 = it.next()?.parse().ok()?;
    let d: i32 = it.next()?.parse().ok()?;
    if it.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    ymd_to_serial(y, m, d, date1904).map(|v| v as f64)
}

/// 字串膨脹閘門（P1-7 DoS）：任何 `&`／`CONCAT`／`SUBSTITUTE` 產出超過
/// Excel 上限 32,767 字元一律 `#VALUE!`，防 `A(n)=A(n-1)&A(n-1)` 指數爆炸。
fn capped_text(parts: &[String]) -> EvalValue {
    let total: usize = parts.iter().map(|s| s.chars().count()).sum();
    if total > MAX_TEXT_LEN {
        return EvalValue::Error(FormulaError::Value);
    }
    let mut out = String::with_capacity(total);
    for s in parts {
        out.push_str(s);
    }
    EvalValue::Text(out)
}

fn cell_value_to_eval(v: &CellValue, date1904: bool) -> EvalValue {
    match v {
        CellValue::Empty => EvalValue::Empty,
        CellValue::Number { raw } => {
            // `<c r="A1"><v/></c>` → raw 空字串：這是「有值標籤但零文字」的
            // 數值格，語意就是空白（P1-13：不得落成 Text("") 讓 A1+1 變
            // #VALUE!、COUNTA 變 1）。
            if raw.trim().is_empty() {
                return EvalValue::Empty;
            }
            raw.trim()
                .parse::<f64>()
                .map(finite_num)
                .unwrap_or_else(|_| EvalValue::Text(raw.clone()))
        }
        CellValue::SharedString { text: Some(t), .. } => EvalValue::Text(t.clone()),
        CellValue::SharedString { text: None, .. } => EvalValue::Error(FormulaError::Ref),
        CellValue::InlineString { text, .. } => EvalValue::Text(text.clone()),
        CellValue::FormulaString { raw } => EvalValue::Text(raw.clone()),
        CellValue::DateSerial { raw } => {
            // `t="d"` 是 ISO-8601 日期序列：解析成日期序號（P1-13：降成
            // Text 會讓 ISTEXT 誤判 TRUE、YEAR 誤回 #VALUE!）；解析不動
            // 就誠實 Unsupported，不猜。
            match iso_date_to_serial(raw, date1904) {
                Some(serial) => EvalValue::Number(serial),
                None => EvalValue::Error(FormulaError::Unsupported(format!("date serial:{raw}"))),
            }
        }
        CellValue::Boolean { raw } => {
            let t = raw.trim();
            EvalValue::Bool(t == "1" || t.eq_ignore_ascii_case("true"))
        }
        CellValue::Error { code } => EvalValue::Error(FormulaError::from_code(code)),
        CellValue::Unknown { raw, .. } => match raw {
            Some(s) => EvalValue::Text(s.clone()),
            None => EvalValue::Empty,
        },
    }
}

fn eval_binary(op: BinaryOp, l: &EvalValue, r: &EvalValue) -> EvalValue {
    match op {
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Pow => {
            let a = match l.to_number() {
                Ok(n) => n,
                Err(e) => return EvalValue::Error(e),
            };
            let b = match r.to_number() {
                Ok(n) => n,
                Err(e) => return EvalValue::Error(e),
            };
            match op {
                BinaryOp::Add => finite_num(a + b),
                BinaryOp::Sub => finite_num(a - b),
                BinaryOp::Mul => finite_num(a * b),
                BinaryOp::Div => {
                    if b == 0.0 {
                        EvalValue::Error(FormulaError::Div0)
                    } else {
                        finite_num(a / b)
                    }
                }
                BinaryOp::Pow => finite_num(a.powf(b)),
                _ => unreachable!(),
            }
        }
        BinaryOp::Concat => {
            let a = match l.to_text() {
                Ok(s) => s,
                Err(e) => return EvalValue::Error(e),
            };
            let b = match r.to_text() {
                Ok(s) => s,
                Err(e) => return EvalValue::Error(e),
            };
            capped_text(&[a, b])
        }
        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            let ord = compare_excel(l, r);
            let res = match op {
                BinaryOp::Eq => ord == std::cmp::Ordering::Equal,
                BinaryOp::Ne => ord != std::cmp::Ordering::Equal,
                BinaryOp::Lt => ord == std::cmp::Ordering::Less,
                BinaryOp::Le => ord != std::cmp::Ordering::Greater,
                BinaryOp::Gt => ord == std::cmp::Ordering::Greater,
                BinaryOp::Ge => ord != std::cmp::Ordering::Less,
                _ => unreachable!(),
            };
            EvalValue::Bool(res)
        }
    }
}

fn eval_values_equal(a: &EvalValue, b: &EvalValue) -> bool {
    compare_excel(a, b) == std::cmp::Ordering::Equal
}

fn eval_values_approx_eq(a: &EvalValue, b: &EvalValue) -> bool {
    // P1-12：引擎診斷錯誤（Unsupported→"#NAME?"、ParseError→"#VALUE!"）與
    // Excel 快取的真實錯誤碼字面相同，絕不等於算對。先擋診斷，假匹配率歸零。
    if a.is_diagnostic() || b.is_diagnostic() {
        return false;
    }
    match (a, b) {
        (EvalValue::Number(x), EvalValue::Number(y)) => {
            let diff = (x - y).abs();
            diff <= 1e-9 || diff <= 1e-9 * x.abs().max(y.abs())
        }
        (EvalValue::Text(x), EvalValue::Text(y)) => x == y,
        (EvalValue::Bool(x), EvalValue::Bool(y)) => x == y,
        (EvalValue::Empty, EvalValue::Empty) => true,
        (EvalValue::Empty, EvalValue::Number(n)) | (EvalValue::Number(n), EvalValue::Empty) => {
            n.abs() <= 1e-9
        }
        (EvalValue::Error(x), EvalValue::Error(y)) => x.as_str() == y.as_str(),
        _ => false,
    }
}

/// Excel 跨型別排序規則：Number < Text < Bool（Empty 視對方型別轉型為 0 / "" / false）。
fn compare_excel(a: &EvalValue, b: &EvalValue) -> std::cmp::Ordering {
    match (a, b) {
        (EvalValue::Empty, EvalValue::Empty) => std::cmp::Ordering::Equal,
        (EvalValue::Empty, EvalValue::Number(n)) => 0.0_f64.total_cmp(n),
        (EvalValue::Number(n), EvalValue::Empty) => n.total_cmp(&0.0),
        (EvalValue::Empty, EvalValue::Text(s)) => "".cmp(s.as_str()),
        (EvalValue::Text(s), EvalValue::Empty) => s.as_str().cmp(""),
        (EvalValue::Empty, EvalValue::Bool(v)) => false.cmp(v),
        (EvalValue::Bool(v), EvalValue::Empty) => v.cmp(&false),
        (EvalValue::Number(x), EvalValue::Number(y)) => x.total_cmp(y),
        (EvalValue::Text(x), EvalValue::Text(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (EvalValue::Bool(x), EvalValue::Bool(y)) => x.cmp(y),
        _ => {
            let rank = |v: &EvalValue| match v {
                EvalValue::Number(_) | EvalValue::Empty => 0,
                EvalValue::Text(_) => 1,
                EvalValue::Bool(_) => 2,
                EvalValue::Error(_) => 3,
            };
            rank(a).cmp(&rank(b))
        }
    }
}

fn compare_same_type(a: &EvalValue, b: &EvalValue) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (EvalValue::Number(x), EvalValue::Number(y)) => Some(x.total_cmp(y)),
        (EvalValue::Text(x), EvalValue::Text(y)) => Some(x.to_lowercase().cmp(&y.to_lowercase())),
        (EvalValue::Bool(x), EvalValue::Bool(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

/// 該格公式是否「本身就是 SUBTOTAL 呼叫」（巢狀小計排除用）。
/// 以 AST 頂層函式名判定，不用字串 `contains`，避免含 `"SUBTOTAL"` 字面量
/// 的公式被誤跳。
fn cell_is_subtotal(cell: &Cell) -> bool {
    let Some(f) = &cell.formula else {
        return false;
    };
    let Some(text) = f.text.as_deref() else {
        return false;
    };
    matches!(
        parse_formula(text),
        Ok(Expr::Call { name, .. }) if name.eq_ignore_ascii_case("SUBTOTAL")
    )
}

/// SUBTOTAL 委派聚合（值已由 `collect_subtotal_values` 收集並排除巢狀小計）。
fn subtotal_aggregate(name: &str, vals: &[EvalValue]) -> EvalValue {
    match name {
        "SUM" => {
            let mut sum = 0.0;
            for v in vals {
                match v {
                    EvalValue::Error(e) => return EvalValue::Error(e.clone()),
                    EvalValue::Number(n) => sum += *n,
                    _ => {}
                }
            }
            finite_num(sum)
        }
        "AVERAGE" => {
            let mut sum = 0.0;
            let mut count = 0usize;
            for v in vals {
                match v {
                    EvalValue::Error(e) => return EvalValue::Error(e.clone()),
                    EvalValue::Number(n) => {
                        sum += *n;
                        count += 1;
                    }
                    _ => {}
                }
            }
            if count == 0 {
                EvalValue::Error(FormulaError::Div0)
            } else {
                finite_num(sum / count as f64)
            }
        }
        "COUNT" => {
            if let Some(d) = first_diagnostic(vals) {
                return d;
            }
            EvalValue::Number(
                vals.iter()
                    .filter(|v| matches!(v, EvalValue::Number(_)))
                    .count() as f64,
            )
        }
        "COUNTA" => {
            if let Some(d) = first_diagnostic(vals) {
                return d;
            }
            EvalValue::Number(
                vals.iter()
                    .filter(|v| !matches!(v, EvalValue::Empty))
                    .count() as f64,
            )
        }
        "MAX" | "MIN" => {
            let mut best: Option<f64> = None;
            for v in vals {
                match v {
                    EvalValue::Error(e) => return EvalValue::Error(e.clone()),
                    EvalValue::Number(n) => {
                        best = Some(match best {
                            None => *n,
                            Some(b) => {
                                if name == "MIN" {
                                    b.min(*n)
                                } else {
                                    b.max(*n)
                                }
                            }
                        });
                    }
                    _ => {}
                }
            }
            finite_num(best.unwrap_or(0.0))
        }
        "PRODUCT" => {
            let mut prod = 1.0;
            let mut any = false;
            for v in vals {
                match v {
                    EvalValue::Error(e) => return EvalValue::Error(e.clone()),
                    EvalValue::Number(n) => {
                        prod *= *n;
                        any = true;
                    }
                    _ => {}
                }
            }
            finite_num(if any { prod } else { 0.0 })
        }
        _ => EvalValue::Error(FormulaError::Unsupported(format!("SUBTOTAL:{name}"))),
    }
}

/// 取序列中第一個引擎診斷錯誤（供聚合／查表路徑誠實穿透）。
fn first_diagnostic(vals: &[EvalValue]) -> Option<EvalValue> {
    vals.iter().find(|v| v.is_diagnostic()).cloned()
}

/// 條件聚合比對（支援 `>`, `>=`, `<`, `<=`, `<>`, `=`, 萬用字元 `*`/`?`）。
fn matches_criteria(val: &EvalValue, crit: &EvalValue) -> bool {
    // 診斷錯誤不得參與任何條件配對（第二輪必修 4）：否則
    // `COUNTIF(range,"#NAME?")` 的 `?` 會假配對 Unsupported，
    // `COUNTIF(range,"#N/A")` 會假配對全部診斷錯誤。
    if val.is_diagnostic() || crit.is_diagnostic() {
        return false;
    }
    match crit {
        EvalValue::Text(s) => {
            for (prefix, op) in [
                (">=", BinaryOp::Ge),
                ("<=", BinaryOp::Le),
                ("<>", BinaryOp::Ne),
                (">", BinaryOp::Gt),
                ("<", BinaryOp::Lt),
                ("=", BinaryOp::Eq),
            ] {
                if let Some(rest) = s.strip_prefix(prefix) {
                    let rhs = if let Ok(n) = rest.trim().parse::<f64>() {
                        EvalValue::Number(n)
                    } else if rest.is_empty() {
                        EvalValue::Empty
                    } else {
                        EvalValue::Text(rest.to_string())
                    };
                    if matches!(val, EvalValue::Error(_)) {
                        return false;
                    }
                    return matches!(eval_binary(op, val, &rhs), EvalValue::Bool(true));
                }
            }
            if s.contains('*') || s.contains('?') {
                let text = val.display_string().to_lowercase();
                return wildcard_match(&s.to_lowercase(), &text);
            }
            eval_values_equal(val, crit)
        }
        _ => eval_values_equal(val, crit),
    }
}

fn wildcard_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_p: Option<usize> = None;
    let mut star_t = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// 由 `(year, month, day)` 換算 Excel 日期序號（支援 1900 含 Lotus 閏日與 1904 系統）。
fn ymd_to_serial(year: i32, month: i32, day: i32, date1904: bool) -> Option<i64> {
    // 支援月份溢位／負數（Excel DATE(2024, 13, 1) -> 2025-01-01）
    let total_months = (year as i64) * 12 + (month as i64 - 1);
    let y = total_months.div_euclid(12);
    let m = total_months.rem_euclid(12) + 1;
    // Civil from Howard Hinnant algorithm: days since 1970-01-01
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5; // 1st of month (day=1 → doy + 0)
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days_since_1970 = era * 146097 + doe - 719468 + (day as i64 - 1);

    if date1904 {
        // 1904-01-01 is -24107 days from 1970-01-01
        let s = days_since_1970 + 24107;
        if s >= 0 {
            Some(s)
        } else {
            None
        }
    } else {
        // 1899-12-31 is -25568 days from 1970-01-01; Excel 1900 bug adds 1 for >= 1900-03-01 (serial >= 60)
        let raw = days_since_1970 + 25568;
        if raw < 0 {
            return None;
        }
        Some(if raw >= 60 { raw + 1 } else { raw })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::read_sheet_cells;

    fn eval_single_sheet(xml: &[u8]) -> WorkbookEvaluator {
        let sc = read_sheet_cells(xml, None);
        let mut map = BTreeMap::new();
        map.insert("Sheet1".to_string(), sc);
        WorkbookEvaluator::from_sheets(map, false)
    }

    #[test]
    fn parses_and_evaluates_arithmetic_and_precedence() {
        let mut ev = eval_single_sheet(b"<worksheet><sheetData/></worksheet>");
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", "=1+2*3"),
            EvalValue::Number(7.0)
        );
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", "=(1+2)*3"),
            EvalValue::Number(9.0)
        );
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", "=2^3+1"),
            EvalValue::Number(9.0)
        );
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", "=50% * 200"),
            EvalValue::Number(100.0)
        );
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", r#"="Hello" & " " & "Quire""#),
            EvalValue::Text("Hello Quire".into())
        );
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", "=1/0"),
            EvalValue::Error(FormulaError::Div0)
        );
    }

    #[test]
    fn evaluates_cross_cell_and_shared_formulas() {
        let xml = br#"<worksheet><sheetData>
          <row r="1">
            <c r="A1"><v>10</v></c>
            <c r="B1"><v>20</v></c>
            <c r="C1"><f t="shared" ref="C1:C3" si="0">A1+B1</f><v>30</v></c>
          </row>
          <row r="2">
            <c r="A2"><v>5</v></c>
            <c r="B2"><v>15</v></c>
            <c r="C2"><f t="shared" si="0"/><v>20</v></c>
          </row>
          <row r="3">
            <c r="A3"><v>100</v></c>
            <c r="B3"><v>25</v></c>
            <c r="C3"><f t="shared" si="0"/><v>125</v></c>
          </row>
          <row r="4">
            <c r="C4"><f>SUM(C1:C3)</f><v>175</v></c>
            <c r="D4"><f>AVERAGE(C1:C3)</f></c>
          </row>
        </sheetData></worksheet>"#;
        let mut ev = eval_single_sheet(xml);
        assert_eq!(
            ev.evaluate_cell_ref("Sheet1", "C1"),
            EvalValue::Number(30.0)
        );
        assert_eq!(
            ev.evaluate_cell_ref("Sheet1", "C2"),
            EvalValue::Number(20.0)
        );
        assert_eq!(
            ev.evaluate_cell_ref("Sheet1", "C3"),
            EvalValue::Number(125.0)
        );
        assert_eq!(
            ev.evaluate_cell_ref("Sheet1", "C4"),
            EvalValue::Number(175.0)
        );
        assert_eq!(
            ev.evaluate_cell_ref("Sheet1", "D4"),
            EvalValue::Number(175.0 / 3.0)
        );
    }

    #[test]
    fn detects_circular_reference_honestly() {
        let xml = br#"<worksheet><sheetData>
          <row r="1">
            <c r="A1"><f>B1+1</f></c>
            <c r="B1"><f>A1+1</f></c>
          </row>
        </sheetData></worksheet>"#;
        let mut ev = eval_single_sheet(xml);
        assert_eq!(
            ev.evaluate_cell_ref("Sheet1", "A1"),
            EvalValue::Error(FormulaError::Circular)
        );
    }

    #[test]
    fn evaluates_vlookup_index_match_if_and_conditional_agg() {
        let xml = br#"<worksheet><sheetData>
          <row r="1">
            <c r="A1" t="inlineStr"><is><t>Apple</t></is></c>
            <c r="B1"><v>10</v></c>
          </row>
          <row r="2">
            <c r="A2" t="inlineStr"><is><t>Banana</t></is></c>
            <c r="B2"><v>25</v></c>
          </row>
          <row r="3">
            <c r="A3" t="inlineStr"><is><t>Cherry</t></is></c>
            <c r="B3"><v>40</v></c>
          </row>
        </sheetData></worksheet>"#;
        let mut ev = eval_single_sheet(xml);
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", r#"=VLOOKUP("Banana", A1:B3, 2, FALSE)"#),
            EvalValue::Number(25.0)
        );
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", r#"=INDEX(B1:B3, MATCH("Cherry", A1:A3, 0))"#),
            EvalValue::Number(40.0)
        );
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", r#"=SUMIF(B1:B3, ">15")"#),
            EvalValue::Number(65.0)
        );
        assert_eq!(
            ev.evaluate_formula_str("Sheet1", r#"=COUNTIF(A1:A3, "*a*")"#),
            EvalValue::Number(2.0)
        );
        assert_eq!(
            ev.evaluate_formula_str(
                "Sheet1",
                r#"=IFERROR(VLOOKUP("Missing", A1:B3, 2, FALSE), "N/F")"#
            ),
            EvalValue::Text("N/F".into())
        );
    }
}
