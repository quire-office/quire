//! 獨立版本化簡報場景契約（`SlideScene v1`）與屬性級繼承／畫布投影器（P2）。
//!
//! 座標系約定（防雙重變換）：
//! - 所有 `SceneNode::transform`（包含 `NodeKind::Group` 及其 `children` 內每一層子節點）
//!   皆已烘焙至**投影片絕對座標系（pt）**；下游渲染器不得再對子節點重複套用父群組之 `transform`。
//! - `TextBody` 與 `AutofitMode` 僅保存 OOXML 原始宣告，尚未經 `quire-layout` 量測／斷行／縮放。

use std::collections::{BTreeMap, BTreeSet};

use quick_xml::events::{BytesRef, BytesStart, Event};
use quire_ooxml::{read_rel_entries_from, RelEntry, ThemeColors, ThemeFonts};
use serde::{Deserialize, Serialize};

use crate::{
    emu_to_pt, find_rel_external_target, find_rel_target, parse_clr_map_override, xml_attr,
    ClrMapOverride, PptxError, PresentationPackage,
};

/// 現行 `SlideScene` schema 版本（消費端依此欄位進行能力協商）。
pub const SLIDE_SCENE_SCHEMA_VERSION: u32 = 1;

/// 群組（`p:grpSp`）最大允許巢狀深度。
/// 參考 ECMA-376／PowerPoint 實務上限設為 512 層，防止惡意深巢狀 `.pptx` 觸發堆疊溢位（DoS）。
pub const MAX_GROUP_DEPTH: usize = 512;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlideScene {
    pub schema_version: u32,
    pub slide_index: usize,
    pub width_pt: f32,
    pub height_pt: f32,
    pub background: Fill,
    pub nodes: Vec<SceneNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
}

/// 2D 幾何變換（已烘焙至投影片絕對座標系，單位 pt）。
///
/// 下游渲染器繪製 `SceneNode::children` 時，**不得**再疊加父 `NodeKind::Group` 的 `transform`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Transform2D {
    pub x_pt: f32,
    pub y_pt: f32,
    pub w_pt: f32,
    pub h_pt: f32,
    #[serde(default)]
    pub rotation_deg: f32,
    #[serde(default)]
    pub flip_h: bool,
    #[serde(default)]
    pub flip_v: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fill {
    None,
    Solid { argb: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub width_pt: f32,
    pub color_argb: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Geometry {
    Rect,
    RoundRect,
    Ellipse,
    Preset(String),
}

/// 文字框自動縮放模式（**僅原始 OOXML 宣告，尚未經 `quire-layout` 量測縮放**）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutofitMode {
    #[default]
    None,
    /// `a:normAutofit`：縮小字級以符合框體。
    Normal {
        /// OOXML 十萬分比（千分之一百分比，例如 `90000` = `90.0%`；ECMA-376 `ST_TextFontScalePercentOrPercentString`）。
        /// 僅保存原始宣告值，尚未套用於 `SlideRun::size_pt`。
        #[serde(alias = "font_scale_pct")]
        font_scale_permille: Option<u32>,
    },
    /// `a:spAutoFit`：框體高度依文字自動擴展（原始宣告，尚未計算新高度）。
    Shape,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlideRun {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_pt: Option<f32>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_argb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hyperlink: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlideParagraph {
    pub runs: Vec<SlideRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    #[serde(default)]
    pub level: u8,
}

/// 文字框內容（僅保留段落、run 與原始 `autofit` 宣告；實際斷行與量測交由 `quire-layout` 單一尺處理）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TextBody {
    pub paragraphs: Vec<SlideParagraph>,
    #[serde(default)]
    pub autofit: AutofitMode,
}

fn default_span_one() -> u32 {
    1
}

/// 表格單一儲存格（保留文字內容、合併起點跨距與合併延續旗標）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TableCell {
    pub text_body: TextBody,
    /// 水平跨欄數（`a:tc/@gridSpan`，預設 1）。
    #[serde(default = "default_span_one")]
    pub col_span: u32,
    /// 垂直跨列數（`a:tc/@rowSpan`，預設 1）。
    #[serde(default = "default_span_one")]
    pub row_span: u32,
    /// 是否為水平合併延續格（`a:tc/@hMerge="1"`）。
    #[serde(default)]
    pub h_merge: bool,
    /// 是否為垂直合併延續格（`a:tc/@vMerge="1"`）。
    #[serde(default)]
    pub v_merge: bool,
}

/// 表格結構化投影（保留欄寬、列高與二維列×欄儲存格矩陣）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TableData {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub col_widths_pt: Vec<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub row_heights_pt: Vec<f32>,
    pub rows: Vec<Vec<TableCell>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeKind {
    Shape,
    Picture,
    Group,
    Table,
    Chart,
    SmartArt,
    OleObject,
    UnknownGraphic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneNode {
    pub id: u32,
    pub name: String,
    pub kind: NodeKind,
    /// 已烘焙至投影片座標系（pt），下游不得再套用父群組（`NodeKind::Group`）之變換。
    pub transform: Transform2D,
    pub fill: Fill,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Stroke>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<Geometry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_body: Option<TextBody>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<TableData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_part: Option<String>,
    /// 子節點（其 `transform` 亦已烘焙至投影片絕對座標系，下游不得再套父變換）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SceneNode>,
}

// ---------------------------------------------------------------- 主題格式樣式表（a:fmtScheme）

/// 色彩修飾子（ECMA-376 DrawingML §20.1.2.3）。
/// 數值單位為十萬分比比例（`1.0` = `100000` = `100%`）。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ColorMod {
    Tint(f32),
    Shade(f32),
    LumMod(f32),
    LumOff(f32),
    Alpha(f32),
    Unsupported(String),
}

/// 色彩定義（可含 `phClr` 佔位色＋修飾子序列）。
#[derive(Debug, Clone)]
pub(crate) enum ColorBase {
    Srgb(u32),
    Scheme(String),
    PhClr,
}

#[derive(Debug, Clone)]
pub(crate) struct ColorSpec {
    pub base: ColorBase,
    pub mods: Vec<ColorMod>,
}

#[derive(Debug, Clone)]
pub(crate) enum StyleFillDef {
    None,
    Solid(ColorSpec),
    /// 漸層樣式以首個色標（`a:gs[0]`）近似純色，發射時必記診斷。
    GradientFirstStop(ColorSpec),
    Unsupported(&'static str),
}

#[derive(Debug, Clone)]
pub(crate) struct StyleLineDef {
    pub width_pt: f32,
    pub fill: StyleFillDef,
}

/// 主題 `a:fmtScheme` 解析結果（`fillStyleLst`、`lnStyleLst`、`bgFillStyleLst`）。
#[derive(Debug, Clone, Default)]
pub(crate) struct ThemeFormatScheme {
    pub fill_styles: Vec<StyleFillDef>,
    pub ln_styles: Vec<StyleLineDef>,
    pub bg_fill_styles: Vec<StyleFillDef>,
}

impl ThemeFormatScheme {
    pub(crate) fn parse(xml: &[u8]) -> Self {
        let text = String::from_utf8_lossy(xml);
        let mut reader = quick_xml::Reader::from_str(&text);
        let mut out = Self::default();
        let mut in_fmt = false;

        while let Ok(ev) = reader.read_event() {
            match ev {
                Event::Eof => break,
                Event::Start(e) => match e.local_name().as_ref() {
                    b"fmtScheme" => in_fmt = true,
                    b"fillStyleLst" if in_fmt => {
                        out.fill_styles = parse_fill_style_list(&mut reader, b"fillStyleLst");
                    }
                    b"bgFillStyleLst" if in_fmt => {
                        out.bg_fill_styles = parse_fill_style_list(&mut reader, b"bgFillStyleLst");
                    }
                    b"lnStyleLst" if in_fmt => {
                        out.ln_styles = parse_ln_style_list(&mut reader);
                    }
                    _ => {}
                },
                Event::End(e) if e.local_name().as_ref() == b"fmtScheme" => {
                    in_fmt = false;
                }
                _ => {}
            }
        }
        out
    }

    fn fill_by_ref_idx(&self, idx: usize) -> Option<&StyleFillDef> {
        if idx == 0 {
            None
        } else if idx >= 1001 {
            self.bg_fill_styles.get(idx - 1001)
        } else {
            self.fill_styles.get(idx - 1)
        }
    }

    fn line_by_ref_idx(&self, idx: usize) -> Option<&StyleLineDef> {
        if idx == 0 {
            None
        } else {
            self.ln_styles.get(idx - 1)
        }
    }
}

fn parse_fill_style_list(
    reader: &mut quick_xml::Reader<&[u8]>,
    end_tag: &[u8],
) -> Vec<StyleFillDef> {
    let mut out = Vec::new();
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) if e.local_name().as_ref() == end_tag => break,
            Event::Start(e) => match e.local_name().as_ref() {
                b"solidFill" => {
                    let spec = parse_color_inside_container(reader, b"solidFill");
                    out.push(spec.map_or(StyleFillDef::None, StyleFillDef::Solid));
                }
                b"gradFill" => {
                    let spec = parse_first_grad_stop_color(reader, b"gradFill");
                    out.push(spec.map_or(
                        StyleFillDef::Unsupported("gradFill"),
                        StyleFillDef::GradientFirstStop,
                    ));
                }
                b"noFill" => {
                    consume_until_end(reader, b"noFill");
                    out.push(StyleFillDef::None);
                }
                b"blipFill" => {
                    consume_until_end(reader, b"blipFill");
                    out.push(StyleFillDef::Unsupported("blipFill"));
                }
                b"pattFill" => {
                    consume_until_end(reader, b"pattFill");
                    out.push(StyleFillDef::Unsupported("pattFill"));
                }
                b"grpFill" => {
                    consume_until_end(reader, b"grpFill");
                    out.push(StyleFillDef::Unsupported("grpFill"));
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"noFill" => out.push(StyleFillDef::None),
                b"solidFill" => out.push(StyleFillDef::None),
                b"gradFill" => out.push(StyleFillDef::Unsupported("gradFill")),
                b"blipFill" => out.push(StyleFillDef::Unsupported("blipFill")),
                b"pattFill" => out.push(StyleFillDef::Unsupported("pattFill")),
                b"grpFill" => out.push(StyleFillDef::Unsupported("grpFill")),
                _ => {}
            },
            _ => {}
        }
    }
    out
}

fn parse_ln_style_list(reader: &mut quick_xml::Reader<&[u8]>) -> Vec<StyleLineDef> {
    let mut out = Vec::new();
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) if e.local_name().as_ref() == b"lnStyleLst" => break,
            Event::Start(e) if e.local_name().as_ref() == b"ln" => {
                let width_pt = parse_ln_width_pt(&e).unwrap_or(1.0);
                let mut fill = StyleFillDef::None;
                while let Ok(iev) = reader.read_event() {
                    match iev {
                        Event::Eof => break,
                        Event::End(ie) if ie.local_name().as_ref() == b"ln" => break,
                        Event::Start(ie) => match ie.local_name().as_ref() {
                            b"solidFill" => {
                                if let Some(spec) =
                                    parse_color_inside_container(reader, b"solidFill")
                                {
                                    fill = StyleFillDef::Solid(spec);
                                }
                            }
                            b"gradFill" => {
                                if let Some(spec) = parse_first_grad_stop_color(reader, b"gradFill")
                                {
                                    fill = StyleFillDef::GradientFirstStop(spec);
                                }
                            }
                            b"noFill" => {
                                consume_until_end(reader, b"noFill");
                                fill = StyleFillDef::None;
                            }
                            _ => {}
                        },
                        Event::Empty(ie) if ie.local_name().as_ref() == b"noFill" => {
                            fill = StyleFillDef::None;
                        }
                        _ => {}
                    }
                }
                out.push(StyleLineDef { width_pt, fill });
            }
            Event::Empty(e) if e.local_name().as_ref() == b"ln" => {
                let width_pt = parse_ln_width_pt(&e).unwrap_or(1.0);
                out.push(StyleLineDef {
                    width_pt,
                    fill: StyleFillDef::None,
                });
            }
            _ => {}
        }
    }
    out
}

/// 讀取 `solidFill`／`fillRef`／`lnRef`／`bgRef` 容器內首個色彩子元素（含其修飾子）直到 `end_tag`。
fn parse_color_inside_container(
    reader: &mut quick_xml::Reader<&[u8]>,
    end_tag: &[u8],
) -> Option<ColorSpec> {
    let mut found: Option<ColorSpec> = None;
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) if e.local_name().as_ref() == end_tag => break,
            Event::Start(e) => match e.local_name().as_ref() {
                b"srgbClr" => {
                    let base = parse_srgb(&e).map(ColorBase::Srgb);
                    let mods = parse_color_mods_until(reader, b"srgbClr");
                    if found.is_none() {
                        if let Some(b) = base {
                            found = Some(ColorSpec { base: b, mods });
                        }
                    }
                }
                b"schemeClr" => {
                    let tok = xml_attr(&e, b"val");
                    let mods = parse_color_mods_until(reader, b"schemeClr");
                    if found.is_none() {
                        if let Some(t) = tok {
                            let base = if t == "phClr" {
                                ColorBase::PhClr
                            } else {
                                ColorBase::Scheme(t)
                            };
                            found = Some(ColorSpec { base, mods });
                        }
                    }
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"srgbClr" if found.is_none() => {
                    if let Some(argb) = parse_srgb(&e) {
                        found = Some(ColorSpec {
                            base: ColorBase::Srgb(argb),
                            mods: Vec::new(),
                        });
                    }
                }
                b"schemeClr" if found.is_none() => {
                    if let Some(t) = xml_attr(&e, b"val") {
                        let base = if t == "phClr" {
                            ColorBase::PhClr
                        } else {
                            ColorBase::Scheme(t)
                        };
                        found = Some(ColorSpec {
                            base,
                            mods: Vec::new(),
                        });
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    found
}

/// 讀取 `a:gradFill` 內第一個 `<a:gs>` 色標顏色，並消耗到 `end_tag` 結束。
fn parse_first_grad_stop_color(
    reader: &mut quick_xml::Reader<&[u8]>,
    end_tag: &[u8],
) -> Option<ColorSpec> {
    let mut found: Option<ColorSpec> = None;
    let mut in_gs = false;
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => {
                let ln = e.local_name();
                if ln.as_ref() == end_tag {
                    break;
                }
                if ln.as_ref() == b"gs" {
                    in_gs = false;
                }
            }
            Event::Start(e) => match e.local_name().as_ref() {
                b"gs" => in_gs = true,
                b"srgbClr" if in_gs => {
                    let base = parse_srgb(&e).map(ColorBase::Srgb);
                    let mods = parse_color_mods_until(reader, b"srgbClr");
                    if found.is_none() {
                        if let Some(b) = base {
                            found = Some(ColorSpec { base: b, mods });
                        }
                    }
                }
                b"schemeClr" if in_gs => {
                    let tok = xml_attr(&e, b"val");
                    let mods = parse_color_mods_until(reader, b"schemeClr");
                    if found.is_none() {
                        if let Some(t) = tok {
                            let base = if t == "phClr" {
                                ColorBase::PhClr
                            } else {
                                ColorBase::Scheme(t)
                            };
                            found = Some(ColorSpec { base, mods });
                        }
                    }
                }
                _ => {}
            },
            Event::Empty(e) if in_gs && found.is_none() => match e.local_name().as_ref() {
                b"srgbClr" => {
                    if let Some(argb) = parse_srgb(&e) {
                        found = Some(ColorSpec {
                            base: ColorBase::Srgb(argb),
                            mods: Vec::new(),
                        });
                    }
                }
                b"schemeClr" => {
                    if let Some(t) = xml_attr(&e, b"val") {
                        let base = if t == "phClr" {
                            ColorBase::PhClr
                        } else {
                            ColorBase::Scheme(t)
                        };
                        found = Some(ColorSpec {
                            base,
                            mods: Vec::new(),
                        });
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    found
}

fn parse_color_mods_until(reader: &mut quick_xml::Reader<&[u8]>, end_tag: &[u8]) -> Vec<ColorMod> {
    let mut mods = Vec::new();
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) if e.local_name().as_ref() == end_tag => break,
            Event::Start(e) | Event::Empty(e) => {
                if let Some(m) = parse_color_mod_tag(&e) {
                    mods.push(m);
                }
            }
            _ => {}
        }
    }
    mods
}

fn parse_ooxml_ratio(e: &BytesStart<'_>) -> Option<f32> {
    let raw = xml_attr(e, b"val")?;
    let trimmed = raw.trim();
    if let Some(pct) = trimmed.strip_suffix('%') {
        pct.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 100.0) as f32)
    } else {
        trimmed
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 100_000.0) as f32)
    }
}

fn parse_color_mod_tag(e: &BytesStart<'_>) -> Option<ColorMod> {
    match e.local_name().as_ref() {
        b"tint" => parse_ooxml_ratio(e).map(ColorMod::Tint),
        b"shade" => parse_ooxml_ratio(e).map(ColorMod::Shade),
        b"lumMod" => parse_ooxml_ratio(e).map(ColorMod::LumMod),
        b"lumOff" => parse_ooxml_ratio(e).map(ColorMod::LumOff),
        b"alpha" => parse_ooxml_ratio(e).map(ColorMod::Alpha),
        b"hueMod" | b"hueOff" | b"satMod" | b"satOff" | b"alphaMod" | b"alphaOff" | b"comp"
        | b"inv" | b"gray" | b"gamma" | b"invGamma" | b"redMod" | b"redOff" | b"greenMod"
        | b"greenOff" | b"blueMod" | b"blueOff" => {
            let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
            Some(ColorMod::Unsupported(name))
        }
        _ => None,
    }
}

/// 套用色彩修飾子序列（sRGB 空間 HSL 近似；誤差通常在 scRGB ±1~2 LSB 內）。
fn apply_color_mods(argb: u32, mods: &[ColorMod], diag: &mut DiagCollector) -> u32 {
    if mods.is_empty() {
        return argb;
    }
    let mut a = ((argb >> 24) & 0xFF) as f32 / 255.0;
    let mut r = ((argb >> 16) & 0xFF) as f32 / 255.0;
    let mut g = ((argb >> 8) & 0xFF) as f32 / 255.0;
    let mut b = (argb & 0xFF) as f32 / 255.0;

    for m in mods {
        match m {
            // ECMA-376 §20.1.2.3.34：tint=1.0 為原色，tint=0.0 為純白。
            ColorMod::Tint(t) => {
                let t = t.clamp(0.0, 1.0);
                r = (r * t + (1.0 - t)).clamp(0.0, 1.0);
                g = (g * t + (1.0 - t)).clamp(0.0, 1.0);
                b = (b * t + (1.0 - t)).clamp(0.0, 1.0);
            }
            // ECMA-376 §20.1.2.3.31：shade=1.0 為原色，shade=0.0 為純黑。
            ColorMod::Shade(s) => {
                let s = s.clamp(0.0, 1.0);
                r = (r * s).clamp(0.0, 1.0);
                g = (g * s).clamp(0.0, 1.0);
                b = (b * s).clamp(0.0, 1.0);
            }
            // sRGB HSL 亮度縮放／偏移近似（與 scRGB 規格存在微小線性化誤差）。
            ColorMod::LumMod(lm) => {
                let (h, s, l) = rgb_to_hsl(r, g, b);
                let nl = (l * lm).clamp(0.0, 1.0);
                (r, g, b) = hsl_to_rgb(h, s, nl);
            }
            ColorMod::LumOff(lo) => {
                let (h, s, l) = rgb_to_hsl(r, g, b);
                let nl = (l + lo).clamp(0.0, 1.0);
                (r, g, b) = hsl_to_rgb(h, s, nl);
            }
            ColorMod::Alpha(al) => {
                a = al.clamp(0.0, 1.0);
            }
            ColorMod::Unsupported(name) => {
                diag.push_once(format!(
                    "色彩修飾子 a:{name} 尚未實作，保留未套用該項的近似色"
                ));
            }
        }
    }

    let ai = (a * 255.0).round().clamp(0.0, 255.0) as u32;
    let ri = (r * 255.0).round().clamp(0.0, 255.0) as u32;
    let gi = (g * 255.0).round().clamp(0.0, 255.0) as u32;
    let bi = (b * 255.0).round().clamp(0.0, 255.0) as u32;
    (ai << 24) | (ri << 16) | (gi << 8) | bi
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d.abs() < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - r).abs() < 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s.abs() < 1e-6 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue2rgb = |mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (hue2rgb(h + 1.0 / 3.0), hue2rgb(h), hue2rgb(h - 1.0 / 3.0))
}

// ---------------------------------------------------------------- 診斷去重收集器

#[derive(Default)]
struct DiagCollector {
    items: Vec<String>,
    seen: BTreeSet<String>,
}

impl DiagCollector {
    fn push(&mut self, msg: String) {
        self.items.push(msg);
    }

    fn push_once(&mut self, msg: String) {
        if self.seen.insert(msg.clone()) {
            self.items.push(msg);
        }
    }

    fn into_vec(self) -> Vec<String> {
        self.items
    }
}

// ---------------------------------------------------------------- 分層佔位符幾何索引（H7）

#[derive(Debug, Clone, Default)]
struct PlaceholderLayer {
    /// 具備幾何的佔位符：`idx -> Transform2D`
    by_idx: BTreeMap<String, Transform2D>,
    /// 具備幾何的佔位符：`type -> Transform2D`
    by_type: BTreeMap<String, Transform2D>,
    /// 即使未自帶 `xfrm`，亦記錄 `idx -> 宣告的 type` 供跨層級聯至 Master。
    idx_to_type: BTreeMap<String, String>,
}

/// 分層佔位符繼承鏈：先查 Layout，再依 ECMA-376 型別相容規則退回 Master。
#[derive(Debug, Clone, Default)]
struct PlaceholderChain {
    layout: PlaceholderLayer,
    master: PlaceholderLayer,
}

impl PlaceholderChain {
    /// 依 ECMA-376 §19.3.1.36 佔位符型別歸一至 Master 基準型別。
    fn master_canonical_type(ph_type: &str) -> &str {
        match ph_type {
            "ctrTitle" | "title" => "title",
            "subTitle" | "body" | "obj" | "tbl" | "chart" | "pic" | "dgm" | "media" | "clipArt" => {
                "body"
            }
            other => other,
        }
    }

    fn lookup(&self, idx: Option<&str>, ph_type: Option<&str>) -> Option<Transform2D> {
        // 1. Layout 層優先：idx 精確命中 → type 精確命中（不跨層混查，避免 Master 舊 idx 蓋過 Layout type 覆寫）。
        if let Some(i) = idx {
            if let Some(t) = self.layout.by_idx.get(i) {
                return Some(*t);
            }
        }
        if let Some(ty) = ph_type {
            if let Some(t) = self.layout.by_type.get(ty) {
                return Some(*t);
            }
        }

        // 2. 推導有效佔位符型別（若 Slide 省略 type，先查 Layout 同 idx 所宣告的 type，否則依 ECMA 預設為 obj→body）。
        let effective_type: Option<&str> = ph_type
            .or_else(|| idx.and_then(|i| self.layout.idx_to_type.get(i).map(String::as_str)));

        // 3. Master 層回退：優先依正規化型別查表（避免跨層 idx 撞號，例如 Master dt idx=2 vs Layout body idx=2）。
        if let Some(ty) = effective_type {
            if let Some(t) = self.master.by_type.get(ty) {
                return Some(*t);
            }
            let canon = Self::master_canonical_type(ty);
            if let Some(t) = self.master.by_type.get(canon) {
                return Some(*t);
            }
        } else if idx.is_some() {
            // Slide 與 Layout 皆僅有 idx、未宣告 type（ECMA-376 §19.3.1.36 預設 type="obj" → Master "body"）。
            // 先驗 Master 同 idx 是否非頁腳/日期/頁碼類；否則優先退回 Master body。
            if let Some(i) = idx {
                let master_idx_type = self.master.idx_to_type.get(i).map(String::as_str);
                let is_non_body_slot = matches!(master_idx_type, Some("dt" | "ftr" | "sldNum"));
                if !is_non_body_slot {
                    if let Some(t) = self.master.by_idx.get(i) {
                        return Some(*t);
                    }
                }
            }
            if let Some(t) = self.master.by_type.get("body") {
                return Some(*t);
            }
        }

        // 4. 最後兜底：若 Master 仍有同 idx 條目且型別不衝突則回傳。
        if let Some(i) = idx {
            if let Some(t) = self.master.by_idx.get(i) {
                return Some(*t);
            }
        }
        None
    }
}

// ---------------------------------------------------------------- DrawingML 色彩與樣式上下文（H4/H5/H6）

struct ColorContext<'a> {
    theme: Option<&'a ThemeColors>,
    theme_fonts: Option<&'a ThemeFonts>,
    fmt_scheme: Option<&'a ThemeFormatScheme>,
    clr_map: BTreeMap<String, String>,
}

impl<'a> ColorContext<'a> {
    /// DrawingML scheme token → Theme 12 槽位（完全獨立於 Word `theme_slot_for`，支援 `hlink`/`folHlink`/`tx1`/`tx2` 與 `clrMap` 方向翻轉）。
    fn resolve_scheme(&self, token: &str) -> Option<u32> {
        let mapped = self
            .clr_map
            .get(token)
            .map(String::as_str)
            .unwrap_or_else(|| default_drawingml_clr_map(token));
        let slot = drawingml_theme_slot(mapped)?;
        self.theme.and_then(|t| t.slot(slot))
    }

    fn resolve_color_spec(
        &self,
        spec: &ColorSpec,
        ph_clr: Option<u32>,
        diag: &mut DiagCollector,
    ) -> Option<u32> {
        let base_argb = match &spec.base {
            ColorBase::Srgb(c) => Some(*c),
            ColorBase::Scheme(tok) => self.resolve_scheme(tok),
            ColorBase::PhClr => ph_clr,
        }?;
        Some(apply_color_mods(base_argb, &spec.mods, diag))
    }

    fn resolve_style_fill_ref(
        &self,
        idx: usize,
        ref_color: Option<u32>,
        label: &str,
        diag: &mut DiagCollector,
    ) -> Fill {
        if idx == 0 {
            return Fill::None;
        }
        if let Some(fmt) = self.fmt_scheme {
            if let Some(def) = fmt.fill_by_ref_idx(idx) {
                return match def {
                    StyleFillDef::None => Fill::None,
                    StyleFillDef::Solid(spec) => self
                        .resolve_color_spec(spec, ref_color, diag)
                        .map_or(Fill::None, |argb| Fill::Solid { argb }),
                    StyleFillDef::GradientFirstStop(spec) => {
                        diag.push_once(format!(
                            "{label} idx={idx} 使用漸層樣式（gradFill），已以首色標＋phClr 近似為純色填滿"
                        ));
                        self.resolve_color_spec(spec, ref_color, diag)
                            .map_or(Fill::None, |argb| Fill::Solid { argb })
                    }
                    StyleFillDef::Unsupported(kind) => {
                        diag.push_once(format!(
                            "{label} idx={idx} 使用未實作填滿樣式（{kind}），退回無填滿"
                        ));
                        Fill::None
                    }
                };
            }
        }
        // 主題缺少 fmtScheme 或索引越界時，若 ref 帶有色彩則以原色近似並誠實記診斷。
        if let Some(argb) = ref_color {
            diag.push_once(format!(
                "{label} idx={idx} 查無主題 fmtScheme 對應項，以 phClr 原色近似填滿"
            ));
            Fill::Solid { argb }
        } else {
            diag.push_once(format!(
                "{label} idx={idx} 查無主題 fmtScheme 對應項與參考色"
            ));
            Fill::None
        }
    }

    fn resolve_style_line_ref(
        &self,
        idx: usize,
        ref_color: Option<u32>,
        diag: &mut DiagCollector,
    ) -> Option<Stroke> {
        if idx == 0 {
            return None;
        }
        if let Some(fmt) = self.fmt_scheme {
            if let Some(def) = fmt.line_by_ref_idx(idx) {
                let color_argb = match &def.fill {
                    StyleFillDef::None => return None,
                    StyleFillDef::Solid(spec) => self.resolve_color_spec(spec, ref_color, diag),
                    StyleFillDef::GradientFirstStop(spec) => {
                        diag.push_once(format!(
                            "lnRef idx={idx} 使用漸層框線，已以首色標＋phClr 近似純色框線"
                        ));
                        self.resolve_color_spec(spec, ref_color, diag)
                    }
                    StyleFillDef::Unsupported(kind) => {
                        diag.push_once(format!(
                            "lnRef idx={idx} 使用未實作框線填滿（{kind}），退回參考色"
                        ));
                        ref_color
                    }
                };
                return color_argb.map(|c| Stroke {
                    width_pt: def.width_pt,
                    color_argb: c,
                });
            }
        }
        if let Some(c) = ref_color {
            diag.push_once(format!(
                "lnRef idx={idx} 查無主題 fmtScheme 對應項，以 1pt 參考色近似框線"
            ));
            Some(Stroke {
                width_pt: 1.0,
                color_argb: c,
            })
        } else {
            None
        }
    }

    fn resolve_theme_font(&self, typeface: &str) -> Option<String> {
        let tf = self.theme_fonts?;
        match typeface {
            "+mj-lt" => tf.major_ascii.clone(),
            "+mn-lt" => tf.minor_ascii.clone(),
            "+mj-ea" => tf.major_east_asia.clone(),
            "+mn-ea" => tf.minor_east_asia.clone(),
            _ => None,
        }
    }
}

fn default_drawingml_clr_map(token: &str) -> &str {
    match token {
        "bg1" | "background1" => "lt1",
        "tx1" | "text1" | "t1" => "dk1",
        "bg2" | "background2" => "lt2",
        "tx2" | "text2" | "t2" => "dk2",
        "hlink" | "hyperlink" => "hlink",
        "folHlink" | "followedHyperlink" => "folHlink",
        other => other,
    }
}

fn drawingml_theme_slot(token: &str) -> Option<&'static str> {
    match token {
        "dk1" | "dark1" | "tx1" | "text1" | "t1" => Some("dk1"),
        "lt1" | "light1" | "bg1" | "background1" => Some("lt1"),
        "dk2" | "dark2" | "tx2" | "text2" | "t2" => Some("dk2"),
        "lt2" | "light2" | "bg2" | "background2" => Some("lt2"),
        "accent1" => Some("accent1"),
        "accent2" => Some("accent2"),
        "accent3" => Some("accent3"),
        "accent4" => Some("accent4"),
        "accent5" => Some("accent5"),
        "accent6" => Some("accent6"),
        "hlink" | "hyperlink" => Some("hlink"),
        "folHlink" | "followedHyperlink" => Some("folHlink"),
        _ => None,
    }
}

// ---------------------------------------------------------------- 主入口

pub(crate) fn build_slide_scene(
    pkg: &PresentationPackage,
    slide_index: usize,
) -> Result<SlideScene, PptxError> {
    let slide_ref = pkg.slide_parts().get(slide_index).ok_or_else(|| {
        PptxError::Malformed(format!(
            "投影片索引 {slide_index} 超出範圍（共 {} 張）",
            pkg.slide_count()
        ))
    })?;

    let slide_xml = pkg.read_part(&slide_ref.part_path)?;
    let layout_xml = slide_ref
        .layout_path
        .as_deref()
        .and_then(|p| pkg.read_part(p).ok());
    let master_xml = slide_ref
        .master_path
        .as_deref()
        .and_then(|p| pkg.read_part(p).ok());
    let (width_pt, height_pt) = pkg.slide_size_pt();

    // 三層色彩映射級聯：Master `p:clrMap` → Layout `p:clrMapOvr` → Slide `p:clrMapOvr`
    let master_map = pkg
        .master_clr_map(slide_ref.master_path.as_deref())
        .cloned()
        .unwrap_or_default();
    let mut clr_map = master_map.clone();
    if let Some(ref lxml) = layout_xml {
        apply_clr_map_override(&mut clr_map, &master_map, parse_clr_map_override(lxml));
    }
    apply_clr_map_override(
        &mut clr_map,
        &master_map,
        parse_clr_map_override(&slide_xml),
    );

    let theme_pair = pkg.theme_for(slide_ref.theme_path.as_deref());
    let theme_colors = theme_pair.map(|t| &t.0);
    let theme_fonts = theme_pair.map(|t| &t.1);
    let fmt_scheme = pkg.theme_fmt_scheme_for(slide_ref.theme_path.as_deref());
    let cctx = ColorContext {
        theme: theme_colors,
        theme_fonts,
        fmt_scheme,
        clr_map,
    };

    // 分層佔位符幾何索引：Master 與 Layout 分開建表（H7）
    let mut ph_chain = PlaceholderChain::default();
    if let Some(ref mxml) = master_xml {
        collect_placeholders(mxml, &mut ph_chain.master);
    }
    if let Some(ref lxml) = layout_xml {
        collect_placeholders(lxml, &mut ph_chain.layout);
    }

    let mut diag = DiagCollector::default();

    // 背景色彩級聯：Slide → Layout → Master → 白色預設（支援 solidFill 與 bgRef）
    let background = parse_background_fill(&slide_xml, &cctx, &mut diag)
        .or_else(|| {
            layout_xml
                .as_deref()
                .and_then(|x| parse_background_fill(x, &cctx, &mut diag))
        })
        .or_else(|| {
            master_xml
                .as_deref()
                .and_then(|x| parse_background_fill(x, &cctx, &mut diag))
        })
        .unwrap_or(Fill::Solid { argb: 0xFFFF_FFFF });

    let slide_rels = read_part_rels_from_pkg(pkg, &slide_ref.part_path);
    let nodes = parse_sp_tree(&slide_xml, &slide_rels, &cctx, &ph_chain, &mut diag)?;

    let notes_text = slide_ref
        .notes_path
        .as_deref()
        .and_then(|np| pkg.read_part(np).ok())
        .map(|nxml| extract_all_text(&nxml))
        .filter(|s| !s.trim().is_empty());

    Ok(SlideScene {
        schema_version: SLIDE_SCENE_SCHEMA_VERSION,
        slide_index,
        width_pt,
        height_pt,
        background,
        nodes,
        notes_text,
        diagnostics: diag.into_vec(),
    })
}

fn apply_clr_map_override(
    cur: &mut BTreeMap<String, String>,
    master: &BTreeMap<String, String>,
    ovr: ClrMapOverride,
) {
    match ovr {
        ClrMapOverride::Inherit => {}
        ClrMapOverride::Master => {
            *cur = master.clone();
        }
        ClrMapOverride::Override(map) => {
            for (k, v) in map {
                cur.insert(k, v);
            }
        }
    }
}

fn read_part_rels_from_pkg(pkg: &PresentationPackage, part_path: &str) -> Vec<RelEntry> {
    let rp = crate::rels_path_for(part_path);
    let base = crate::parent_dir(part_path);
    pkg.read_part(&rp)
        .ok()
        .map(|b| read_rel_entries_from(&b, base))
        .unwrap_or_default()
}

// ---------------------------------------------------------------- 群組仿射變換（M9）

#[derive(Debug, Clone, Copy)]
struct GroupMap {
    off_x: f32,
    off_y: f32,
    ext_w: f32,
    ext_h: f32,
    ch_x: f32,
    ch_y: f32,
    ch_w: f32,
    ch_h: f32,
    rotation_deg: f32,
    flip_h: bool,
    flip_v: bool,
}

impl GroupMap {
    fn map_transform(&self, child: Transform2D) -> Transform2D {
        let sx = if self.ch_w.abs() > f32::EPSILON {
            self.ext_w / self.ch_w
        } else {
            1.0
        };
        let sy = if self.ch_h.abs() > f32::EPSILON {
            self.ext_h / self.ch_h
        } else {
            1.0
        };
        let mut x = self.off_x + (child.x_pt - self.ch_x) * sx;
        let mut y = self.off_y + (child.y_pt - self.ch_y) * sy;
        let w = child.w_pt * sx;
        let h = child.h_pt * sy;

        if self.flip_h {
            x = self.off_x + self.ext_w - ((x - self.off_x) + w);
        }
        if self.flip_v {
            y = self.off_y + self.ext_h - ((y - self.off_y) + h);
        }

        let mut rot = child.rotation_deg;
        if self.rotation_deg.abs() > f32::EPSILON {
            // 繞群組幾何中心旋轉子節點中心（無剪切近似）
            let gcx = self.off_x + self.ext_w * 0.5;
            let gcy = self.off_y + self.ext_h * 0.5;
            let ccx = x + w * 0.5;
            let ccy = y + h * 0.5;
            let rad = self.rotation_deg.to_radians();
            let (sin_r, cos_r) = rad.sin_cos();
            let dx = ccx - gcx;
            let dy = ccy - gcy;
            let ncx = gcx + dx * cos_r - dy * sin_r;
            let ncy = gcy + dx * sin_r + dy * cos_r;
            x = ncx - w * 0.5;
            y = ncy - h * 0.5;
            rot = (rot + self.rotation_deg).rem_euclid(360.0);
        }

        Transform2D {
            x_pt: x,
            y_pt: y,
            w_pt: w,
            h_pt: h,
            rotation_deg: rot,
            flip_h: child.flip_h ^ self.flip_h,
            flip_v: child.flip_v ^ self.flip_v,
        }
    }
}

fn make_group_map(
    transform: Transform2D,
    ch_x: f32,
    ch_y: f32,
    ch_w: f32,
    ch_h: f32,
    parent_map: Option<GroupMap>,
) -> GroupMap {
    let eff = match parent_map {
        Some(pm) => pm.map_transform(transform),
        None => transform,
    };
    GroupMap {
        off_x: eff.x_pt,
        off_y: eff.y_pt,
        ext_w: eff.w_pt,
        ext_h: eff.h_pt,
        ch_x,
        ch_y,
        ch_w: if ch_w > 0.0 { ch_w } else { eff.w_pt },
        ch_h: if ch_h > 0.0 { ch_h } else { eff.h_pt },
        rotation_deg: eff.rotation_deg,
        flip_h: eff.flip_h,
        flip_v: eff.flip_v,
    }
}

// ---------------------------------------------------------------- spTree 與群組迭代解析（C1/H2：顯式堆棧零遞迴防堆疊溢位）

#[derive(Default)]
struct GroupFrame {
    id: u32,
    name: String,
    transform: Transform2D,
    ch_x: f32,
    ch_y: f32,
    ch_w: f32,
    ch_h: f32,
    in_nv_grp_sp_pr: bool,
    in_grp_sp_pr: bool,
    parent_map: Option<GroupMap>,
    children: Vec<SceneNode>,
}

fn current_group_map(stack: &[GroupFrame]) -> Option<GroupMap> {
    stack
        .last()
        .map(|f| make_group_map(f.transform, f.ch_x, f.ch_y, f.ch_w, f.ch_h, f.parent_map))
}

fn push_scene_node(root: &mut Vec<SceneNode>, stack: &mut [GroupFrame], node: SceneNode) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else {
        root.push(node);
    }
}

fn parse_sp_tree(
    xml: &[u8],
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    ph_chain: &PlaceholderChain,
    diag: &mut DiagCollector,
) -> Result<Vec<SceneNode>, PptxError> {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => return Ok(Vec::new()),
            Event::Start(e) if e.local_name().as_ref() == b"spTree" => {
                return parse_sp_tree_iterative(&mut reader, rels, cctx, ph_chain, diag);
            }
            _ => {}
        }
    }
    Ok(Vec::new())
}

/// 以顯式 heap 棧迭代解析 `spTree` 及其巢狀 `p:grpSp`：
/// - 單一呼叫幀（O(1) Rust 呼叫棧），debug/wasm32 皆不會堆疊溢位；
/// - 嚴格守住 `MAX_GROUP_DEPTH`（512 層），超限誠實回 `PptxError::GroupDepthExceeded`；
/// - 頂層與群組內共用同一套 `sp`/`pic`/`grpSp`/`graphicFrame`/`cxnSp`/`AlternateContent` 分派，徹底杜絕漏件與 `cNvPr` 覆寫。
fn parse_sp_tree_iterative(
    reader: &mut quick_xml::Reader<&[u8]>,
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    ph_chain: &PlaceholderChain,
    diag: &mut DiagCollector,
) -> Result<Vec<SceneNode>, PptxError> {
    let mut root_nodes = Vec::new();
    let mut stack: Vec<GroupFrame> = Vec::new();

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => match e.local_name().as_ref() {
                b"spTree" if stack.is_empty() => break,
                b"grpSp" => {
                    if let Some(f) = stack.pop() {
                        let final_transform = match f.parent_map {
                            Some(pm) => pm.map_transform(f.transform),
                            None => f.transform,
                        };
                        let node = SceneNode {
                            id: f.id,
                            name: f.name,
                            kind: NodeKind::Group,
                            transform: final_transform,
                            fill: Fill::None,
                            stroke: None,
                            geometry: None,
                            text_body: None,
                            table: None,
                            image_part: None,
                            children: f.children,
                        };
                        push_scene_node(&mut root_nodes, &mut stack, node);
                    }
                }
                b"nvGrpSpPr" => {
                    if let Some(f) = stack.last_mut() {
                        f.in_nv_grp_sp_pr = false;
                    }
                }
                b"grpSpPr" => {
                    if let Some(f) = stack.last_mut() {
                        f.in_grp_sp_pr = false;
                    }
                }
                _ => {}
            },
            Event::Start(e) => match e.local_name().as_ref() {
                b"grpSp" => {
                    if stack.len() + 1 > MAX_GROUP_DEPTH {
                        return Err(PptxError::GroupDepthExceeded {
                            limit: MAX_GROUP_DEPTH,
                        });
                    }
                    let pm = current_group_map(&stack);
                    stack.push(GroupFrame {
                        parent_map: pm,
                        ..Default::default()
                    });
                }
                b"nvGrpSpPr" => {
                    if let Some(f) = stack.last_mut() {
                        f.in_nv_grp_sp_pr = true;
                    }
                }
                // H2(a)：僅在 nvGrpSpPr 上下文讀取群組自身 cNvPr，禁止子元件覆寫群組 id/name。
                b"cNvPr" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_nv_grp_sp_pr) {
                        f.id = xml_attr(&e, b"id")
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0);
                        f.name = xml_attr(&e, b"name").unwrap_or_default();
                    }
                }
                b"grpSpPr" => {
                    if let Some(f) = stack.last_mut() {
                        f.in_grp_sp_pr = true;
                    }
                }
                b"xfrm" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        apply_xfrm_attrs(&e, &mut f.transform);
                    }
                }
                b"off" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        apply_off_attrs(&e, &mut f.transform);
                    }
                }
                b"ext" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        apply_ext_attrs(&e, &mut f.transform);
                    }
                }
                b"chOff" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        f.ch_x = attr_emu_pt(&e, b"x").unwrap_or(0.0);
                        f.ch_y = attr_emu_pt(&e, b"y").unwrap_or(0.0);
                    }
                }
                b"chExt" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        f.ch_w = attr_emu_pt(&e, b"cx").unwrap_or(0.0);
                        f.ch_h = attr_emu_pt(&e, b"cy").unwrap_or(0.0);
                    }
                }
                b"sp" => {
                    let mut node = parse_shape(reader, rels, cctx, ph_chain, diag);
                    if let Some(gm) = current_group_map(&stack) {
                        node.transform = gm.map_transform(node.transform);
                    }
                    push_scene_node(&mut root_nodes, &mut stack, node);
                }
                b"pic" => {
                    let mut node = parse_picture(reader, rels, ph_chain);
                    if let Some(gm) = current_group_map(&stack) {
                        node.transform = gm.map_transform(node.transform);
                    }
                    push_scene_node(&mut root_nodes, &mut stack, node);
                }
                b"graphicFrame" => {
                    let mut node = parse_graphic_frame(reader, rels, cctx, ph_chain, diag);
                    if let Some(gm) = current_group_map(&stack) {
                        node.transform = gm.map_transform(node.transform);
                    }
                    push_scene_node(&mut root_nodes, &mut stack, node);
                }
                b"cxnSp" => {
                    let mut node =
                        parse_shape_with_end(reader, b"cxnSp", rels, cctx, ph_chain, diag);
                    if let Some(gm) = current_group_map(&stack) {
                        node.transform = gm.map_transform(node.transform);
                    }
                    push_scene_node(&mut root_nodes, &mut stack, node);
                }
                b"AlternateContent" => {
                    if stack.is_empty() {
                        diag.push("遇到 mc:AlternateContent，依安全退化跳過未支援擴充".into());
                    } else {
                        diag.push(
                            "群組內遇到 mc:AlternateContent，依安全退化跳過未支援擴充".into(),
                        );
                    }
                    consume_until_end(reader, b"AlternateContent");
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"grpSp" => {
                    if stack.len() + 1 > MAX_GROUP_DEPTH {
                        return Err(PptxError::GroupDepthExceeded {
                            limit: MAX_GROUP_DEPTH,
                        });
                    }
                    let final_transform = current_group_map(&stack)
                        .map_or_else(Transform2D::default, |pm| {
                            pm.map_transform(Transform2D::default())
                        });
                    push_scene_node(
                        &mut root_nodes,
                        &mut stack,
                        SceneNode {
                            id: 0,
                            name: String::new(),
                            kind: NodeKind::Group,
                            transform: final_transform,
                            fill: Fill::None,
                            stroke: None,
                            geometry: None,
                            text_body: None,
                            table: None,
                            image_part: None,
                            children: Vec::new(),
                        },
                    );
                }
                b"cNvPr" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_nv_grp_sp_pr) {
                        f.id = xml_attr(&e, b"id")
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0);
                        f.name = xml_attr(&e, b"name").unwrap_or_default();
                    }
                }
                b"xfrm" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        apply_xfrm_attrs(&e, &mut f.transform);
                    }
                }
                b"off" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        apply_off_attrs(&e, &mut f.transform);
                    }
                }
                b"ext" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        apply_ext_attrs(&e, &mut f.transform);
                    }
                }
                b"chOff" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        f.ch_x = attr_emu_pt(&e, b"x").unwrap_or(0.0);
                        f.ch_y = attr_emu_pt(&e, b"y").unwrap_or(0.0);
                    }
                }
                b"chExt" => {
                    if let Some(f) = stack.last_mut().filter(|f| f.in_grp_sp_pr) {
                        f.ch_w = attr_emu_pt(&e, b"cx").unwrap_or(0.0);
                        f.ch_h = attr_emu_pt(&e, b"cy").unwrap_or(0.0);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    // 畸形 XML 若提前 EOF 仍將已收群組收斂回父層
    while let Some(f) = stack.pop() {
        let final_transform = match f.parent_map {
            Some(pm) => pm.map_transform(f.transform),
            None => f.transform,
        };
        let node = SceneNode {
            id: f.id,
            name: f.name,
            kind: NodeKind::Group,
            transform: final_transform,
            fill: Fill::None,
            stroke: None,
            geometry: None,
            text_body: None,
            table: None,
            image_part: None,
            children: f.children,
        };
        push_scene_node(&mut root_nodes, &mut stack, node);
    }
    Ok(root_nodes)
}

fn parse_shape(
    reader: &mut quick_xml::Reader<&[u8]>,
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    ph_chain: &PlaceholderChain,
    diag: &mut DiagCollector,
) -> SceneNode {
    parse_shape_with_end(reader, b"sp", rels, cctx, ph_chain, diag)
}

fn parse_shape_with_end(
    reader: &mut quick_xml::Reader<&[u8]>,
    end_tag: &[u8],
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    ph_chain: &PlaceholderChain,
    diag: &mut DiagCollector,
) -> SceneNode {
    let mut id = 0u32;
    let mut name = String::new();
    let mut ph_idx: Option<String> = None;
    let mut ph_type: Option<String> = None;
    let mut has_off = false;
    let mut has_ext = false;
    let mut transform = Transform2D::default();
    let mut fill = Fill::None;
    let mut has_explicit_fill = false;
    let mut stroke: Option<Stroke> = None;
    let mut has_explicit_ln = false;
    let mut geometry: Option<Geometry> = None;
    let mut text_body: Option<TextBody> = None;
    let mut style_fill_ref: Option<(usize, Option<u32>)> = None;
    let mut style_ln_ref: Option<(usize, Option<u32>)> = None;

    let mut in_nv_pr_group = false;
    let mut in_sp_pr = false;
    let mut in_ln = false;
    let mut in_style = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => {
                let ln = e.local_name();
                if ln.as_ref() == end_tag {
                    break;
                }
                match ln.as_ref() {
                    b"nvSpPr" | b"nvCxnSpPr" => in_nv_pr_group = false,
                    b"spPr" => in_sp_pr = false,
                    b"ln" => in_ln = false,
                    b"style" => in_style = false,
                    _ => {}
                }
            }
            Event::Start(e) => match e.local_name().as_ref() {
                b"nvSpPr" | b"nvCxnSpPr" => in_nv_pr_group = true,
                b"cNvPr" if in_nv_pr_group => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"ph" if in_nv_pr_group => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"spPr" => in_sp_pr = true,
                b"xfrm" if in_sp_pr => {
                    apply_xfrm_attrs(&e, &mut transform);
                }
                b"off" if in_sp_pr => {
                    apply_off_attrs(&e, &mut transform);
                    has_off = true;
                }
                b"ext" if in_sp_pr => {
                    apply_ext_attrs(&e, &mut transform);
                    has_ext = true;
                }
                b"prstGeom" if in_sp_pr => {
                    geometry = xml_attr(&e, b"prst").map(map_preset_geom);
                }
                b"noFill" if in_sp_pr => {
                    consume_until_end(reader, b"noFill");
                    if in_ln {
                        stroke = None;
                    } else {
                        fill = Fill::None;
                        has_explicit_fill = true;
                    }
                }
                b"ln" if in_sp_pr => {
                    in_ln = true;
                    has_explicit_ln = true;
                    let w_pt = parse_ln_width_pt(&e).unwrap_or(1.0);
                    stroke = Some(Stroke {
                        width_pt: w_pt,
                        color_argb: 0xFF00_0000,
                    });
                }
                b"solidFill" if in_sp_pr => {
                    if let Some(spec) = parse_color_inside_container(reader, b"solidFill") {
                        if let Some(argb) = cctx.resolve_color_spec(&spec, None, diag) {
                            if in_ln {
                                if let Some(ref mut st) = stroke {
                                    st.color_argb = argb;
                                }
                            } else {
                                fill = Fill::Solid { argb };
                                has_explicit_fill = true;
                            }
                        }
                    }
                }
                b"gradFill" if in_sp_pr => {
                    if let Some(spec) = parse_first_grad_stop_color(reader, b"gradFill") {
                        if let Some(argb) = cctx.resolve_color_spec(&spec, None, diag) {
                            if in_ln {
                                if let Some(ref mut st) = stroke {
                                    st.color_argb = argb;
                                }
                            } else {
                                diag.push_once(
                                    "形狀使用漸層填滿（gradFill），已以首色標近似純色".into(),
                                );
                                fill = Fill::Solid { argb };
                                has_explicit_fill = true;
                            }
                        }
                    }
                }
                b"style" => in_style = true,
                b"fillRef" if in_style => {
                    let idx = xml_attr(&e, b"idx")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    let ref_color = parse_color_inside_container(reader, b"fillRef")
                        .and_then(|spec| cctx.resolve_color_spec(&spec, None, diag));
                    style_fill_ref = Some((idx, ref_color));
                }
                b"lnRef" if in_style => {
                    let idx = xml_attr(&e, b"idx")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    let ref_color = parse_color_inside_container(reader, b"lnRef")
                        .and_then(|spec| cctx.resolve_color_spec(&spec, None, diag));
                    style_ln_ref = Some((idx, ref_color));
                }
                b"txBody" => {
                    text_body = Some(parse_tx_body(reader, rels, cctx, diag));
                }
                b"AlternateContent" => {
                    diag.push("形狀內遇到 mc:AlternateContent，依安全退化跳過".into());
                    consume_until_end(reader, b"AlternateContent");
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"cNvPr" if in_nv_pr_group => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"ph" if in_nv_pr_group => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"xfrm" if in_sp_pr => {
                    apply_xfrm_attrs(&e, &mut transform);
                }
                b"off" if in_sp_pr => {
                    apply_off_attrs(&e, &mut transform);
                    has_off = true;
                }
                b"ext" if in_sp_pr => {
                    apply_ext_attrs(&e, &mut transform);
                    has_ext = true;
                }
                b"prstGeom" if in_sp_pr => {
                    geometry = xml_attr(&e, b"prst").map(map_preset_geom);
                }
                b"noFill" if in_sp_pr => {
                    if in_ln {
                        stroke = None;
                    } else {
                        fill = Fill::None;
                        has_explicit_fill = true;
                    }
                }
                b"ln" if in_sp_pr => {
                    has_explicit_ln = true;
                    let w_pt = parse_ln_width_pt(&e).unwrap_or(1.0);
                    stroke = Some(Stroke {
                        width_pt: w_pt,
                        color_argb: 0xFF00_0000,
                    });
                }
                b"fillRef" if in_style => {
                    let idx = xml_attr(&e, b"idx")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    style_fill_ref = Some((idx, None));
                }
                b"lnRef" if in_style => {
                    let idx = xml_attr(&e, b"idx")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    style_ln_ref = Some((idx, None));
                }
                _ => {}
            },
            _ => {}
        }
    }

    // H7：off 與 ext 分別繼承，避免只覆寫位置時寬高歸零。
    if !has_off || !has_ext {
        if let Some(inherited) = ph_chain.lookup(ph_idx.as_deref(), ph_type.as_deref()) {
            if !has_off {
                transform.x_pt = inherited.x_pt;
                transform.y_pt = inherited.y_pt;
            }
            if !has_ext {
                transform.w_pt = inherited.w_pt;
                transform.h_pt = inherited.h_pt;
            }
        }
    }

    // H5：spPr 未顯式宣告填滿／框線時，依 `<p:style>` 的 `fillRef`／`lnRef` 查主題 `fmtScheme`。
    if !has_explicit_fill {
        if let Some((idx, ref_color)) = style_fill_ref {
            fill = cctx.resolve_style_fill_ref(idx, ref_color, "fillRef", diag);
        }
    }
    if !has_explicit_ln {
        if let Some((idx, ref_color)) = style_ln_ref {
            stroke = cctx.resolve_style_line_ref(idx, ref_color, diag);
        }
    }

    SceneNode {
        id,
        name,
        kind: NodeKind::Shape,
        transform,
        fill,
        stroke,
        geometry,
        text_body,
        table: None,
        image_part: None,
        children: Vec::new(),
    }
}

fn parse_picture(
    reader: &mut quick_xml::Reader<&[u8]>,
    rels: &[RelEntry],
    ph_chain: &PlaceholderChain,
) -> SceneNode {
    let mut id = 0u32;
    let mut name = String::new();
    let mut ph_idx: Option<String> = None;
    let mut ph_type: Option<String> = None;
    let mut has_off = false;
    let mut has_ext = false;
    let mut transform = Transform2D::default();
    let mut image_part = None;
    let mut in_nv_pic_pr = false;
    let mut in_sp_pr = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => {
                let ln = e.local_name();
                if ln.as_ref() == b"pic" {
                    break;
                }
                match ln.as_ref() {
                    b"nvPicPr" => in_nv_pic_pr = false,
                    b"spPr" => in_sp_pr = false,
                    _ => {}
                }
            }
            Event::Start(e) => match e.local_name().as_ref() {
                b"nvPicPr" => in_nv_pic_pr = true,
                b"cNvPr" if in_nv_pic_pr => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"ph" if in_nv_pic_pr => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"blip" => {
                    if let Some(rid) = xml_attr(&e, b"embed") {
                        image_part = find_rel_target(rels, &rid);
                    }
                }
                b"spPr" => in_sp_pr = true,
                b"xfrm" if in_sp_pr => apply_xfrm_attrs(&e, &mut transform),
                b"off" if in_sp_pr => {
                    apply_off_attrs(&e, &mut transform);
                    has_off = true;
                }
                b"ext" if in_sp_pr => {
                    apply_ext_attrs(&e, &mut transform);
                    has_ext = true;
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"cNvPr" if in_nv_pic_pr => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"ph" if in_nv_pic_pr => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"blip" => {
                    if let Some(rid) = xml_attr(&e, b"embed") {
                        image_part = find_rel_target(rels, &rid);
                    }
                }
                b"xfrm" if in_sp_pr => apply_xfrm_attrs(&e, &mut transform),
                b"off" if in_sp_pr => {
                    apply_off_attrs(&e, &mut transform);
                    has_off = true;
                }
                b"ext" if in_sp_pr => {
                    apply_ext_attrs(&e, &mut transform);
                    has_ext = true;
                }
                _ => {}
            },
            _ => {}
        }
    }

    if !has_off || !has_ext {
        if let Some(inherited) = ph_chain.lookup(ph_idx.as_deref(), ph_type.as_deref()) {
            if !has_off {
                transform.x_pt = inherited.x_pt;
                transform.y_pt = inherited.y_pt;
            }
            if !has_ext {
                transform.w_pt = inherited.w_pt;
                transform.h_pt = inherited.h_pt;
            }
        }
    }

    SceneNode {
        id,
        name,
        kind: NodeKind::Picture,
        transform,
        fill: Fill::None,
        stroke: None,
        geometry: Some(Geometry::Rect),
        text_body: None,
        table: None,
        image_part,
        children: Vec::new(),
    }
}

// ---------------------------------------------------------------- graphicFrame（H8：表格／圖表／SmartArt／OLE 細分）

fn parse_graphic_frame(
    reader: &mut quick_xml::Reader<&[u8]>,
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    ph_chain: &PlaceholderChain,
    diag: &mut DiagCollector,
) -> SceneNode {
    let mut id = 0u32;
    let mut name = String::new();
    let mut ph_idx: Option<String> = None;
    let mut ph_type: Option<String> = None;
    let mut has_off = false;
    let mut has_ext = false;
    let mut transform = Transform2D::default();
    let mut graphic_uri: Option<String> = None;
    let mut table_data: Option<TableData> = None;

    let mut in_nv_pr = false;
    let mut in_outer_xfrm = false;
    let mut in_graphic = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => {
                let ln = e.local_name();
                if ln.as_ref() == b"graphicFrame" {
                    break;
                }
                match ln.as_ref() {
                    b"nvGraphicFramePr" => in_nv_pr = false,
                    b"xfrm" if !in_graphic => in_outer_xfrm = false,
                    b"graphic" => in_graphic = false,
                    _ => {}
                }
            }
            Event::Start(e) => match e.local_name().as_ref() {
                b"nvGraphicFramePr" => in_nv_pr = true,
                b"cNvPr" if in_nv_pr => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"ph" if in_nv_pr => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"xfrm" if !in_graphic => {
                    in_outer_xfrm = true;
                    apply_xfrm_attrs(&e, &mut transform);
                }
                b"off" if in_outer_xfrm => {
                    apply_off_attrs(&e, &mut transform);
                    has_off = true;
                }
                b"ext" if in_outer_xfrm => {
                    apply_ext_attrs(&e, &mut transform);
                    has_ext = true;
                }
                b"graphic" => in_graphic = true,
                b"graphicData" if in_graphic => {
                    graphic_uri = xml_attr(&e, b"uri");
                }
                b"tbl" if in_graphic => {
                    table_data = Some(parse_table(reader, rels, cctx, diag));
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"cNvPr" if in_nv_pr => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"ph" if in_nv_pr => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"xfrm" if !in_graphic => apply_xfrm_attrs(&e, &mut transform),
                b"off" if in_outer_xfrm => {
                    apply_off_attrs(&e, &mut transform);
                    has_off = true;
                }
                b"ext" if in_outer_xfrm => {
                    apply_ext_attrs(&e, &mut transform);
                    has_ext = true;
                }
                b"graphicData" if in_graphic => {
                    graphic_uri = xml_attr(&e, b"uri");
                }
                _ => {}
            },
            _ => {}
        }
    }

    if !has_off || !has_ext {
        if let Some(inherited) = ph_chain.lookup(ph_idx.as_deref(), ph_type.as_deref()) {
            if !has_off {
                transform.x_pt = inherited.x_pt;
                transform.y_pt = inherited.y_pt;
            }
            if !has_ext {
                transform.w_pt = inherited.w_pt;
                transform.h_pt = inherited.h_pt;
            }
        }
    }

    let uri_str = graphic_uri.as_deref().unwrap_or("");
    let kind = if table_data.is_some() || uri_str.ends_with("/table") {
        NodeKind::Table
    } else if uri_str.ends_with("/chart") || uri_str.contains("drawingml/2006/chart") {
        diag.push(format!(
            "圖表（Chart）節點「{name}」尚未實作投影（uri={uri_str}）"
        ));
        NodeKind::Chart
    } else if uri_str.ends_with("/diagram") || uri_str.contains("drawingml/2006/diagram") {
        diag.push(format!(
            "SmartArt 節點「{name}」尚未實作投影（uri={uri_str}）"
        ));
        NodeKind::SmartArt
    } else if uri_str.ends_with("/ole")
        || uri_str.ends_with("/oleObject")
        || uri_str.contains("presentationml/2006/ole")
    {
        diag.push(format!(
            "OLE 物件節點「{name}」尚未實作投影（uri={uri_str}）"
        ));
        NodeKind::OleObject
    } else {
        diag.push(format!(
            "未知 graphicFrame 節點「{name}」尚未實作投影（uri={uri_str}）"
        ));
        NodeKind::UnknownGraphic
    };

    SceneNode {
        id,
        name,
        kind,
        transform,
        fill: Fill::None,
        stroke: None,
        geometry: Some(Geometry::Rect),
        text_body: None,
        table: table_data,
        image_part: None,
        children: Vec::new(),
    }
}

fn parse_table(
    reader: &mut quick_xml::Reader<&[u8]>,
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    diag: &mut DiagCollector,
) -> TableData {
    let mut col_widths_pt = Vec::new();
    let mut row_heights_pt = Vec::new();
    let mut rows: Vec<Vec<TableCell>> = Vec::new();
    let mut cur_row: Option<Vec<TableCell>> = None;
    let mut cur_cell: Option<TableCell> = None;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => match e.local_name().as_ref() {
                b"tbl" => break,
                b"tc" => {
                    if let (Some(r), Some(c)) = (cur_row.as_mut(), cur_cell.take()) {
                        r.push(c);
                    }
                }
                b"tr" => {
                    if let Some(r) = cur_row.take() {
                        rows.push(r);
                    }
                }
                _ => {}
            },
            Event::Start(e) => match e.local_name().as_ref() {
                b"gridCol" => {
                    if let Some(w) = attr_emu_pt(&e, b"w") {
                        col_widths_pt.push(w);
                    }
                }
                b"tr" => {
                    row_heights_pt.push(attr_emu_pt(&e, b"h").unwrap_or(0.0));
                    cur_row = Some(Vec::new());
                }
                b"tc" => {
                    cur_cell = Some(table_cell_from_attrs(&e));
                }
                b"txBody" => {
                    let tb = parse_tx_body(reader, rels, cctx, diag);
                    if let Some(c) = cur_cell.as_mut() {
                        c.text_body = tb;
                    }
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"gridCol" => {
                    if let Some(w) = attr_emu_pt(&e, b"w") {
                        col_widths_pt.push(w);
                    }
                }
                b"tr" => {
                    row_heights_pt.push(attr_emu_pt(&e, b"h").unwrap_or(0.0));
                    rows.push(Vec::new());
                }
                b"tc" => {
                    if let Some(r) = cur_row.as_mut() {
                        r.push(table_cell_from_attrs(&e));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    TableData {
        col_widths_pt,
        row_heights_pt,
        rows,
    }
}

fn table_cell_from_attrs(e: &BytesStart<'_>) -> TableCell {
    let col_span = xml_attr(e, b"gridSpan")
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&v| v >= 1)
        .unwrap_or(1);
    let row_span = xml_attr(e, b"rowSpan")
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&v| v >= 1)
        .unwrap_or(1);
    let h_merge = is_ooxml_true(xml_attr(e, b"hMerge").as_deref());
    let v_merge = is_ooxml_true(xml_attr(e, b"vMerge").as_deref());
    TableCell {
        text_body: TextBody::default(),
        col_span,
        row_span,
        h_merge,
        v_merge,
    }
}

// ---------------------------------------------------------------- txBody 文字解析（H3/H4/H6/M8）

fn parse_tx_body(
    reader: &mut quick_xml::Reader<&[u8]>,
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    diag: &mut DiagCollector,
) -> TextBody {
    let mut paragraphs = Vec::new();
    let mut autofit = AutofitMode::None;
    let mut cur_para: Option<SlideParagraph> = None;
    let mut cur_run: Option<SlideRun> = None;
    let mut in_rpr = false;
    let mut in_rpr_ln = false;
    let mut in_t = false;
    let mut run_has_hlink = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => match e.local_name().as_ref() {
                b"txBody" => break,
                b"p" => {
                    if let Some(p) = cur_para.take() {
                        paragraphs.push(p);
                    }
                }
                b"r" | b"fld" => {
                    if let (Some(p), Some(mut r)) = (cur_para.as_mut(), cur_run.take()) {
                        // 若 run 帶有超連結且未顯式設色，依 ECMA-376 預設走主題 `hlink` 色。
                        if run_has_hlink && r.color_argb.is_none() {
                            r.color_argb = cctx.resolve_scheme("hlink");
                        }
                        p.runs.push(r);
                    }
                    run_has_hlink = false;
                }
                b"rPr" => {
                    in_rpr = false;
                    in_rpr_ln = false;
                }
                b"ln" if in_rpr => in_rpr_ln = false,
                b"t" => in_t = false,
                _ => {}
            },
            Event::Start(e) => match e.local_name().as_ref() {
                b"normAutofit" => {
                    autofit = AutofitMode::Normal {
                        font_scale_permille: parse_font_scale_permille(&e),
                    };
                }
                b"spAutoFit" => autofit = AutofitMode::Shape,
                b"noAutofit" => autofit = AutofitMode::None,
                b"p" => cur_para = Some(SlideParagraph::default()),
                b"pPr" => {
                    if let Some(p) = cur_para.as_mut() {
                        p.align = xml_attr(&e, b"algn");
                        if let Some(lvl) = xml_attr(&e, b"lvl").and_then(|s| s.parse::<u8>().ok()) {
                            p.level = lvl;
                        }
                    }
                }
                b"r" | b"fld" => {
                    cur_run = Some(SlideRun::default());
                    run_has_hlink = false;
                }
                b"rPr" => {
                    in_rpr = true;
                    in_rpr_ln = false;
                    if let Some(r) = cur_run.as_mut() {
                        apply_rpr_attrs(&e, r);
                    }
                }
                b"ln" if in_rpr => in_rpr_ln = true,
                b"solidFill" if in_rpr && !in_rpr_ln => {
                    if let Some(spec) = parse_color_inside_container(reader, b"solidFill") {
                        if let (Some(r), Some(argb)) =
                            (cur_run.as_mut(), cctx.resolve_color_spec(&spec, None, diag))
                        {
                            r.color_argb = Some(argb);
                        }
                    }
                }
                b"hlinkClick" if in_rpr => {
                    run_has_hlink = true;
                    if let (Some(r), Some(rid)) = (cur_run.as_mut(), xml_attr(&e, b"id")) {
                        r.hyperlink = find_rel_external_target(rels, &rid)
                            .or_else(|| find_rel_target(rels, &rid));
                    }
                }
                b"latin" | b"ea" if in_rpr => {
                    apply_font_typeface(&e, cur_run.as_mut(), cctx);
                }
                b"br" => {
                    if let Some(p) = cur_para.as_mut() {
                        p.runs.push(SlideRun {
                            text: "\n".into(),
                            ..Default::default()
                        });
                    }
                }
                b"t" => in_t = true,
                b"AlternateContent" => {
                    diag.push("文字框內遇到 mc:AlternateContent，依安全退化跳過".into());
                    consume_until_end(reader, b"AlternateContent");
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"normAutofit" => {
                    autofit = AutofitMode::Normal {
                        font_scale_permille: parse_font_scale_permille(&e),
                    };
                }
                b"spAutoFit" => autofit = AutofitMode::Shape,
                b"noAutofit" => autofit = AutofitMode::None,
                b"p" => paragraphs.push(SlideParagraph::default()),
                b"pPr" => {
                    if let Some(p) = cur_para.as_mut() {
                        p.align = xml_attr(&e, b"algn");
                        if let Some(lvl) = xml_attr(&e, b"lvl").and_then(|s| s.parse::<u8>().ok()) {
                            p.level = lvl;
                        }
                    }
                }
                b"rPr" => {
                    if let Some(r) = cur_run.as_mut() {
                        apply_rpr_attrs(&e, r);
                    }
                }
                b"hlinkClick" if in_rpr => {
                    run_has_hlink = true;
                    if let (Some(r), Some(rid)) = (cur_run.as_mut(), xml_attr(&e, b"id")) {
                        r.hyperlink = find_rel_external_target(rels, &rid)
                            .or_else(|| find_rel_target(rels, &rid));
                    }
                }
                b"latin" | b"ea" if in_rpr => {
                    apply_font_typeface(&e, cur_run.as_mut(), cctx);
                }
                b"br" => {
                    if let Some(p) = cur_para.as_mut() {
                        p.runs.push(SlideRun {
                            text: "\n".into(),
                            ..Default::default()
                        });
                    }
                }
                _ => {}
            },
            Event::Text(t) if in_t => {
                if let Some(r) = cur_run.as_mut() {
                    if let Ok(decoded) = t.decode() {
                        r.text.push_str(&decoded);
                    }
                }
            }
            // H3：補齊 quick-xml 0.41 的實體參照與 CDATA 還原，不再吞字。
            Event::GeneralRef(g) if in_t => {
                if let (Some(r), Some(resolved)) = (cur_run.as_mut(), resolve_general_ref(&g)) {
                    r.text.push_str(&resolved);
                }
            }
            Event::CData(c) if in_t => {
                if let Some(r) = cur_run.as_mut() {
                    r.text.push_str(&String::from_utf8_lossy(c.as_ref()));
                }
            }
            _ => {}
        }
    }

    TextBody {
        paragraphs,
        autofit,
    }
}

fn apply_font_typeface(
    e: &BytesStart<'_>,
    cur_run: Option<&mut SlideRun>,
    cctx: &ColorContext<'_>,
) {
    let Some(r) = cur_run else { return };
    let Some(tf) = xml_attr(e, b"typeface") else {
        return;
    };
    let trimmed = tf.trim();
    if trimmed.is_empty() {
        return;
    }
    if r.font_family.is_none() {
        if trimmed.starts_with('+') {
            r.font_family = cctx.resolve_theme_font(trimmed);
        } else {
            r.font_family = Some(trimmed.to_string());
        }
    }
}

fn parse_font_scale_permille(e: &BytesStart<'_>) -> Option<u32> {
    let raw = xml_attr(e, b"fontScale")?;
    let trimmed = raw.trim();
    if let Some(pct) = trimmed.strip_suffix('%') {
        pct.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| (v * 1000.0).round() as u32)
    } else {
        trimmed.parse::<u32>().ok()
    }
}

/// 還原 quick-xml 0.41 的 `Event::GeneralRef`（預定義實體 `&amp;/&lt;/&gt;/&quot;/&apos;` 與 `&#...;`/`&#x...;`）。
fn resolve_general_ref(r: &BytesRef<'_>) -> Option<String> {
    if r.is_char_ref() {
        if let Ok(Some(ch)) = r.resolve_char_ref() {
            return Some(ch.to_string());
        }
    }
    let name = r.decode().ok()?;
    if let Some(s) = quick_xml::escape::resolve_predefined_entity(&name) {
        return Some(s.to_string());
    }
    let formatted = format!("&{name};");
    quick_xml::escape::unescape(&formatted)
        .ok()
        .map(|s| s.into_owned())
}

// ---------------------------------------------------------------- 佔位符與背景解析

fn collect_placeholders(xml: &[u8], out: &mut PlaceholderLayer) {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut in_sp = false;
    let mut in_sp_pr = false;
    let mut ph_idx: Option<String> = None;
    let mut ph_type: Option<String> = None;
    let mut has_xfrm = false;
    let mut tr = Transform2D::default();

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) => match e.local_name().as_ref() {
                b"AlternateContent" => consume_until_end(&mut reader, b"AlternateContent"),
                b"sp" => {
                    in_sp = true;
                    in_sp_pr = false;
                    ph_idx = None;
                    ph_type = None;
                    has_xfrm = false;
                    tr = Transform2D::default();
                }
                b"ph" if in_sp => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"spPr" if in_sp => in_sp_pr = true,
                b"xfrm" if in_sp_pr => apply_xfrm_attrs(&e, &mut tr),
                b"off" if in_sp_pr => {
                    apply_off_attrs(&e, &mut tr);
                    has_xfrm = true;
                }
                b"ext" if in_sp_pr => {
                    apply_ext_attrs(&e, &mut tr);
                    has_xfrm = true;
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"ph" if in_sp => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"xfrm" if in_sp_pr => apply_xfrm_attrs(&e, &mut tr),
                b"off" if in_sp_pr => {
                    apply_off_attrs(&e, &mut tr);
                    has_xfrm = true;
                }
                b"ext" if in_sp_pr => {
                    apply_ext_attrs(&e, &mut tr);
                    has_xfrm = true;
                }
                _ => {}
            },
            Event::End(e) => match e.local_name().as_ref() {
                b"spPr" => in_sp_pr = false,
                b"sp" => {
                    if let (Some(i), Some(ty)) = (ph_idx.as_ref(), ph_type.as_ref()) {
                        out.idx_to_type.insert(i.clone(), ty.clone());
                    }
                    if has_xfrm {
                        if let Some(i) = ph_idx.take() {
                            out.by_idx.insert(i, tr);
                        }
                        if let Some(ty) = ph_type.take() {
                            out.by_type.insert(ty, tr);
                        }
                    }
                    in_sp = false;
                }
                _ => {}
            },
            _ => {}
        }
    }
}

fn parse_background_fill(
    xml: &[u8],
    cctx: &ColorContext<'_>,
    diag: &mut DiagCollector,
) -> Option<Fill> {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut in_bg = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) => match e.local_name().as_ref() {
                b"bg" => in_bg = true,
                b"solidFill" if in_bg => {
                    if let Some(spec) = parse_color_inside_container(&mut reader, b"solidFill") {
                        if let Some(argb) = cctx.resolve_color_spec(&spec, None, diag) {
                            return Some(Fill::Solid { argb });
                        }
                    }
                }
                b"gradFill" if in_bg => {
                    if let Some(spec) = parse_first_grad_stop_color(&mut reader, b"gradFill") {
                        if let Some(argb) = cctx.resolve_color_spec(&spec, None, diag) {
                            diag.push_once(
                                "背景使用漸層填滿（gradFill），已以首色標近似純色背景".into(),
                            );
                            return Some(Fill::Solid { argb });
                        }
                    }
                }
                // H5：支援 `<p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg>`
                b"bgRef" if in_bg => {
                    let idx = xml_attr(&e, b"idx")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    let ref_color = parse_color_inside_container(&mut reader, b"bgRef")
                        .and_then(|spec| cctx.resolve_color_spec(&spec, None, diag));
                    let resolved = cctx.resolve_style_fill_ref(idx, ref_color, "bgRef", diag);
                    if resolved != Fill::None {
                        return Some(resolved);
                    }
                }
                b"blipFill" if in_bg => {
                    consume_until_end(&mut reader, b"blipFill");
                    diag.push_once("背景使用圖片填滿（blipFill），尚未實作圖片背景投影".into());
                }
                _ => {}
            },
            Event::Empty(e) if in_bg => {
                if e.local_name().as_ref() == b"bgRef" {
                    let idx = xml_attr(&e, b"idx")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    let resolved = cctx.resolve_style_fill_ref(idx, None, "bgRef", diag);
                    if resolved != Fill::None {
                        return Some(resolved);
                    }
                }
            }
            Event::End(e) if e.local_name().as_ref() == b"bg" => return None,
            _ => {}
        }
    }
    None
}

fn extract_all_text(xml: &[u8]) -> String {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut out = String::new();
    let mut in_t = false;
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) if e.local_name().as_ref() == b"t" => in_t = true,
            Event::End(e) => match e.local_name().as_ref() {
                b"t" => in_t = false,
                b"p" if !out.is_empty() && !out.ends_with('\n') => out.push('\n'),
                _ => {}
            },
            Event::Text(t) if in_t => {
                if let Ok(decoded) = t.decode() {
                    out.push_str(&decoded);
                }
            }
            Event::GeneralRef(g) if in_t => {
                if let Some(resolved) = resolve_general_ref(&g) {
                    out.push_str(&resolved);
                }
            }
            Event::CData(c) if in_t => {
                out.push_str(&String::from_utf8_lossy(c.as_ref()));
            }
            _ => {}
        }
    }
    out.trim().to_string()
}

fn consume_until_end(reader: &mut quick_xml::Reader<&[u8]>, tag: &[u8]) {
    let mut depth = 1usize;
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) if e.local_name().as_ref() == tag => depth += 1,
            Event::End(e) if e.local_name().as_ref() == tag => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- 屬性解析 helpers

fn is_ooxml_true(val: Option<&str>) -> bool {
    matches!(val.map(str::trim), Some("1" | "true" | "TRUE" | "True"))
}

fn parse_ln_width_pt(e: &BytesStart<'_>) -> Option<f32> {
    xml_attr(e, b"w")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&v| v >= 0)
        .map(emu_to_pt)
}

fn attr_emu_pt(e: &BytesStart<'_>, attr: &[u8]) -> Option<f32> {
    xml_attr(e, attr)
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map(emu_to_pt)
}

fn apply_xfrm_attrs(e: &BytesStart<'_>, tr: &mut Transform2D) {
    if let Some(rot) = xml_attr(e, b"rot").and_then(|s| s.trim().parse::<i64>().ok()) {
        tr.rotation_deg = (rot as f64 / 60_000.0) as f32;
    }
    if is_ooxml_true(xml_attr(e, b"flipH").as_deref()) {
        tr.flip_h = true;
    }
    if is_ooxml_true(xml_attr(e, b"flipV").as_deref()) {
        tr.flip_v = true;
    }
}

fn apply_off_attrs(e: &BytesStart<'_>, tr: &mut Transform2D) {
    if let Some(x) = attr_emu_pt(e, b"x") {
        tr.x_pt = x;
    }
    if let Some(y) = attr_emu_pt(e, b"y") {
        tr.y_pt = y;
    }
}

fn apply_ext_attrs(e: &BytesStart<'_>, tr: &mut Transform2D) {
    if let Some(w) = attr_emu_pt(e, b"cx") {
        tr.w_pt = w;
    }
    if let Some(h) = attr_emu_pt(e, b"cy") {
        tr.h_pt = h;
    }
}

fn apply_rpr_attrs(e: &BytesStart<'_>, run: &mut SlideRun) {
    if let Some(sz) = xml_attr(e, b"sz")
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        run.size_pt = Some((sz / 100.0) as f32);
    }
    if is_ooxml_true(xml_attr(e, b"b").as_deref()) {
        run.bold = true;
    }
    if is_ooxml_true(xml_attr(e, b"i").as_deref()) {
        run.italic = true;
    }
}

fn parse_srgb(e: &BytesStart<'_>) -> Option<u32> {
    let val = xml_attr(e, b"val")?;
    let s = val.trim();
    if s.len() == 6 {
        u32::from_str_radix(s, 16).ok().map(|rgb| 0xFF00_0000 | rgb)
    } else {
        None
    }
}

fn map_preset_geom(prst: String) -> Geometry {
    match prst.as_str() {
        "rect" => Geometry::Rect,
        "roundRect" => Geometry::RoundRect,
        "ellipse" => Geometry::Ellipse,
        _ => Geometry::Preset(prst),
    }
}
