//! Quire PresentationML（PPTX）核心 crate（P0–P2：無損 OPC 容器＋關係圖＋版本化 `SlideScene` 投影）。
//!
//! 設計原則：
//! - 零 `unsafe`（`#![forbid(unsafe_code)]`）與 release 整數溢位保護。
//! - 復用 `quire_ooxml::zip_struct::ZipBundle` 做未觸動 entry 位元組級直通往返。
//! - 復用 `quire_ooxml::rels::read_rel_entries_from`（任意 `base_dir`）建立完整 `PresentationPackage` 關係圖。
//! - 簡報渲染契約採獨立版本化 `SlideScene`（`schema_version = 1`），不污染 DOCX/ODT 的 `DrawItem`。

#![forbid(unsafe_code)]

pub mod scene;

use std::collections::BTreeMap;

use quick_xml::events::{BytesStart, Event};
use quire_ooxml::{read_rel_entries_from, RelEntry, ZipBundle, ZipError};
use quire_ooxml::{ThemeColors, ThemeFonts};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use scene::{
    AutofitMode, Fill, Geometry, NodeKind, SceneNode, SlideParagraph, SlideRun, SlideScene, Stroke,
    TextBody, Transform2D, SLIDE_SCENE_SCHEMA_VERSION,
};

/// EMU 轉 pt 除數（ECMA-376：1 inch = 914,400 EMU = 72 pt ⇒ 1 pt = 12,700 EMU）。
pub const EMU_PER_PT: f32 = 12_700.0;

/// 預設 16:9 寬螢幕簡報尺寸（12,192,000 × 6,858,000 EMU = 960 × 540 pt）。
pub const DEFAULT_SLIDE_CX_EMU: i64 = 12_192_000;
pub const DEFAULT_SLIDE_CY_EMU: i64 = 6_858_000;

/// 單份 XML part 解壓上限（防 ZIP bomb）。
const MAX_PART_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum PptxError {
    #[error("ZIP 容器解析失敗：{0}")]
    Zip(#[from] ZipError),
    #[error("此 PPTX 檔案已加密，目前不支援開啟加密封裝")]
    Encrypted,
    #[error("缺少必要的簡報 part：{0}")]
    MissingPart(String),
    #[error("簡報結構異常：{0}")]
    Malformed(String),
}

/// 單張投影片在 OPC 封裝內的關聯參考。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlidePartRef {
    /// `p:sldId/@id`（若缺則為 0）。
    pub slide_id: u32,
    /// `presentation.xml.rels` 中的 `rId`。
    pub rel_id: String,
    /// 正規化後的投影片 XML 路徑（如 `ppt/slides/slide1.xml`）。
    pub part_path: String,
    /// 對應之 `slideLayout` 路徑（由 `slideN.xml.rels` 解析）。
    pub layout_path: Option<String>,
    /// 對應之 `slideMaster` 路徑（由 `slideLayoutN.xml.rels` 解析）。
    pub master_path: Option<String>,
    /// 對應之 `theme` 路徑（由 `slideMasterN.xml.rels` 解析）。
    pub theme_path: Option<String>,
    /// 對應之 `notesSlide` 路徑（由 `slideN.xml.rels` 解析）。
    pub notes_path: Option<String>,
}

/// PPTX 封裝關係圖與無損容器（P1）。
#[derive(Debug, Clone)]
pub struct PresentationPackage {
    bundle: ZipBundle,
    original_bytes: Vec<u8>,
    presentation_path: String,
    slide_cx_emu: i64,
    slide_cy_emu: i64,
    slides: Vec<SlidePartRef>,
    themes: BTreeMap<String, (ThemeColors, ThemeFonts)>,
    master_clr_maps: BTreeMap<String, BTreeMap<String, String>>,
    media_parts: Vec<String>,
}

impl PresentationPackage {
    /// 從原始 `.pptx` 位元組建立無損 `PresentationPackage` 關係圖。
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PptxError> {
        let bundle = ZipBundle::open(bytes).map_err(|e| match e {
            ZipError::Encrypted { .. } => PptxError::Encrypted,
            other => PptxError::Zip(other),
        })?;

        // 1. 透過根 `_rels/.rels` 定位 presentation.xml（退回慣例路徑 `ppt/presentation.xml`）。
        let presentation_path = locate_presentation_part(&bundle)?;
        let pres_xml = read_part_bounded(&bundle, &presentation_path)?;
        let pres_dir = parent_dir(&presentation_path);
        let pres_rels_path = rels_path_for(&presentation_path);
        let pres_rels = bundle
            .entry(&pres_rels_path)
            .and_then(|e| e.decoded_with_limit(MAX_PART_BYTES).ok())
            .map(|b| read_rel_entries_from(&b, pres_dir))
            .unwrap_or_default();

        // 2. 解析 `p:sldSz` 與 `p:sldIdLst`（投影片真實順序只認 `p:sldIdLst`，禁依檔名排序）。
        let (slide_cx_emu, slide_cy_emu, sld_ids) = parse_presentation_xml(&pres_xml);

        let mut slides = Vec::with_capacity(sld_ids.len());
        let mut themes: BTreeMap<String, (ThemeColors, ThemeFonts)> = BTreeMap::new();
        let mut master_clr_maps: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

        for (slide_id, rel_id) in sld_ids {
            let Some(part_path) = find_rel_target(&pres_rels, &rel_id) else {
                continue;
            };
            if bundle.entry(&part_path).is_none() {
                continue;
            }
            let s_rels = read_part_rels(&bundle, &part_path);
            let layout_path = find_rel_by_type_suffix(&s_rels, "/slideLayout");
            let notes_path = find_rel_by_type_suffix(&s_rels, "/notesSlide");

            let master_path = layout_path.as_deref().and_then(|lp| {
                let l_rels = read_part_rels(&bundle, lp);
                find_rel_by_type_suffix(&l_rels, "/slideMaster")
            });

            let theme_path = master_path
                .as_deref()
                .and_then(|mp| {
                    let m_rels = read_part_rels(&bundle, mp);
                    find_rel_by_type_suffix(&m_rels, "/theme")
                })
                .or_else(|| find_rel_by_type_suffix(&pres_rels, "/theme"));

            if let Some(ref tp) = theme_path {
                if !themes.contains_key(tp) {
                    if let Ok(txml) = read_part_bounded(&bundle, tp) {
                        themes.insert(
                            tp.clone(),
                            (ThemeColors::parse(&txml), ThemeFonts::parse(&txml)),
                        );
                    }
                }
            }

            if let Some(ref mp) = master_path {
                if !master_clr_maps.contains_key(mp) {
                    if let Ok(mxml) = read_part_bounded(&bundle, mp) {
                        master_clr_maps.insert(mp.clone(), parse_clr_map(&mxml));
                    }
                }
            }

            slides.push(SlidePartRef {
                slide_id,
                rel_id,
                part_path,
                layout_path,
                master_path,
                theme_path,
                notes_path,
            });
        }

        let media_parts: Vec<String> = bundle
            .part_names()
            .into_iter()
            .filter(|n| n.starts_with("ppt/media/"))
            .collect();

        Ok(Self {
            bundle,
            original_bytes: bytes.to_vec(),
            presentation_path,
            slide_cx_emu,
            slide_cy_emu,
            slides,
            themes,
            master_clr_maps,
            media_parts,
        })
    }

    /// 無損寫回 `.pptx` 位元組（未修改的 entry 逐位元組直通保留）。
    pub fn save_bytes(&self) -> Result<Vec<u8>, PptxError> {
        Ok(self.bundle.serialize(&BTreeMap::new(), &BTreeMap::new())?)
    }

    /// 驗證未修改狀態下 `save_bytes()` 是否與原始輸入逐位元組一致。
    pub fn is_byte_identical(&self) -> Result<bool, PptxError> {
        Ok(self.save_bytes()? == self.original_bytes)
    }

    pub fn presentation_path(&self) -> &str {
        &self.presentation_path
    }

    pub fn slide_size_emu(&self) -> (i64, i64) {
        (self.slide_cx_emu, self.slide_cy_emu)
    }

    pub fn slide_size_pt(&self) -> (f32, f32) {
        (
            self.slide_cx_emu as f32 / EMU_PER_PT,
            self.slide_cy_emu as f32 / EMU_PER_PT,
        )
    }

    pub fn slide_count(&self) -> usize {
        self.slides.len()
    }

    pub fn slide_parts(&self) -> &[SlidePartRef] {
        &self.slides
    }

    pub fn media_parts(&self) -> &[String] {
        &self.media_parts
    }

    pub fn read_part(&self, part_path: &str) -> Result<Vec<u8>, PptxError> {
        read_part_bounded(&self.bundle, part_path)
    }

    pub fn theme_for(&self, theme_path: Option<&str>) -> Option<&(ThemeColors, ThemeFonts)> {
        theme_path.and_then(|tp| self.themes.get(tp))
    }

    pub fn master_clr_map(&self, master_path: Option<&str>) -> Option<&BTreeMap<String, String>> {
        master_path.and_then(|mp| self.master_clr_maps.get(mp))
    }

    /// 讀取第 `index` 張投影片（0-based）並投影為版本化 `SlideScene v1`。
    pub fn slide_scene(&self, index: usize) -> Result<SlideScene, PptxError> {
        scene::build_slide_scene(self, index)
    }

    /// 讀取第 `index` 張投影片並序列化為 `SlideScene v1` JSON。
    pub fn slide_scene_json(&self, index: usize) -> Result<String, PptxError> {
        let sc = self.slide_scene(index)?;
        serde_json::to_string(&sc).map_err(|e| PptxError::Malformed(e.to_string()))
    }
}

pub(crate) fn parent_dir(part_path: &str) -> &str {
    match part_path.rfind('/') {
        Some(idx) => &part_path[..idx],
        None => "",
    }
}

pub(crate) fn rels_path_for(part_path: &str) -> String {
    match part_path.rfind('/') {
        Some(idx) => format!("{}/_rels/{}.rels", &part_path[..idx], &part_path[idx + 1..]),
        None => format!("_rels/{part_path}.rels"),
    }
}

pub(crate) fn read_part_rels(bundle: &ZipBundle, part_path: &str) -> Vec<RelEntry> {
    let rp = rels_path_for(part_path);
    let base = parent_dir(part_path);
    bundle
        .entry(&rp)
        .and_then(|e| e.decoded_with_limit(MAX_PART_BYTES).ok())
        .map(|b| read_rel_entries_from(&b, base))
        .unwrap_or_default()
}

pub(crate) fn read_part_bounded(bundle: &ZipBundle, part_path: &str) -> Result<Vec<u8>, PptxError> {
    let entry = bundle
        .entry(part_path)
        .ok_or_else(|| PptxError::MissingPart(part_path.to_string()))?;
    let bytes = entry.decoded_with_limit(MAX_PART_BYTES)?;
    Ok(bytes)
}

pub(crate) fn find_rel_target(rels: &[RelEntry], rid: &str) -> Option<String> {
    rels.iter()
        .rev()
        .find(|r| r.id == rid && !r.external)
        .and_then(|r| r.target_part.clone())
}

fn find_rel_by_type_suffix(rels: &[RelEntry], suffix: &str) -> Option<String> {
    rels.iter()
        .find(|r| !r.external && r.rel_type.as_deref().is_some_and(|t| t.ends_with(suffix)))
        .and_then(|r| r.target_part.clone())
}

fn locate_presentation_part(bundle: &ZipBundle) -> Result<String, PptxError> {
    if let Some(root_rels) = bundle
        .entry("_rels/.rels")
        .and_then(|e| e.decoded_with_limit(MAX_PART_BYTES).ok())
    {
        let entries = read_rel_entries_from(&root_rels, "");
        if let Some(target) = find_rel_by_type_suffix(&entries, "/officeDocument") {
            if bundle.entry(&target).is_some() {
                return Ok(target);
            }
        }
    }
    if bundle.entry("ppt/presentation.xml").is_some() {
        return Ok("ppt/presentation.xml".to_string());
    }
    Err(PptxError::MissingPart("ppt/presentation.xml".to_string()))
}

pub(crate) fn xml_attr(e: &BytesStart<'_>, local: &[u8]) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.local_name().as_ref() == local {
            return Some(String::from_utf8_lossy(a.value.as_ref()).into_owned());
        }
    }
    None
}

fn parse_presentation_xml(xml: &[u8]) -> (i64, i64, Vec<(u32, String)>) {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut cx = DEFAULT_SLIDE_CX_EMU;
    let mut cy = DEFAULT_SLIDE_CY_EMU;
    let mut slides = Vec::new();

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                b"sldSz" => {
                    if let Some(v) = xml_attr(&e, b"cx").and_then(|s| s.parse::<i64>().ok()) {
                        if v > 0 {
                            cx = v;
                        }
                    }
                    if let Some(v) = xml_attr(&e, b"cy").and_then(|s| s.parse::<i64>().ok()) {
                        if v > 0 {
                            cy = v;
                        }
                    }
                }
                b"sldId" => {
                    let id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(0);
                    if let Some(rid) = xml_attr(&e, b"id").and_then(|_| {
                        // 區分 `id` 與 `r:id`：掃描帶前綴屬性取 `r:id`
                        e.attributes().flatten().find_map(|a| {
                            if a.key.as_ref() == b"r:id" || a.key.as_ref().ends_with(b":id") {
                                Some(String::from_utf8_lossy(a.value.as_ref()).into_owned())
                            } else {
                                None
                            }
                        })
                    }) {
                        slides.push((id, rid));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    (cx, cy, slides)
}

pub(crate) fn parse_clr_map(xml: &[u8]) -> BTreeMap<String, String> {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut map = BTreeMap::new();
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) => {
                if matches!(e.local_name().as_ref(), b"clrMap" | b"overrideClrMapping") {
                    for a in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned();
                        map.insert(k, String::from_utf8_lossy(a.value.as_ref()).into_owned());
                    }
                }
            }
            _ => {}
        }
    }
    map
}
