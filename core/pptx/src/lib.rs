//! Quire PresentationML（PPTX）核心 crate（P0–P2：無損 OPC 容器＋關係圖＋版本化 `SlideScene` 投影）。
//!
//! 設計原則：
//! - 零 `unsafe`（`#![forbid(unsafe_code)]`）與 release 整數溢位保護。
//! - 復用 `quire_ooxml::zip_struct::ZipBundle` 做未觸動 entry 位元組級直通往返。
//! - 復用 `quire_ooxml::rels::read_rel_entries_from`（任意 `base_dir`）建立完整 `PresentationPackage` 關係圖。
//! - 簡報渲染契約採獨立版本化 `SlideScene`（`schema_version = 1`），作為引擎內部中介表示（IR），不污染 DOCX/ODT 的 `DrawItem`。

#![forbid(unsafe_code)]

pub mod scene;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use quick_xml::events::{BytesStart, Event};
use quire_ooxml::{
    read_rel_entries_from, RelEntry, ThemeColors, ThemeFonts, ZipBundle, ZipError,
    MAX_ENTRY_DECOMPRESSED_SIZE,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use scene::{
    AutofitMode, Fill, Geometry, NodeKind, SceneNode, SlideParagraph, SlideRun, SlideScene, Stroke,
    TableCell, TableData, TextBody, Transform2D, MAX_GROUP_DEPTH, SLIDE_SCENE_SCHEMA_VERSION,
};

/// EMU 轉 pt 除數（ECMA-376：1 inch = 914,400 EMU = 72 pt ⇒ 1 pt = 12,700 EMU）。
pub const EMU_PER_PT: f32 = 12_700.0;
const EMU_PER_PT_F64: f64 = 12_700.0;

/// 16:9 寬螢幕簡報尺寸（12,192,000 × 6,858,000 EMU = 960 × 540 pt）。
pub const DEFAULT_SLIDE_CX_EMU: i64 = 12_192_000;
pub const DEFAULT_SLIDE_CY_EMU: i64 = 6_858_000;

/// ECMA-376 傳統 4:3 簡報尺寸（9,144,000 × 6,858,000 EMU = 720 × 540 pt）。
pub const ECMA_DEFAULT_SLIDE_CX_EMU: i64 = 9_144_000;
pub const ECMA_DEFAULT_SLIDE_CY_EMU: i64 = 6_858_000;

/// 單份 XML part 解壓上限（32 MiB，防 XML ZIP bomb）。
const MAX_XML_PART_BYTES: usize = 32 * 1024 * 1024;
/// 單份媒體 part 解壓上限（沿用 `quire-ooxml` 平台上限：native 128 MiB／wasm32 64 MiB）。
const MAX_MEDIA_PART_BYTES: usize = MAX_ENTRY_DECOMPRESSED_SIZE;
/// 整份封裝累計解壓上限（256 MiB，防多 part 疊加 ZIP bomb）。
pub const MAX_TOTAL_DECOMPRESSED_BYTES: usize = 256 * 1024 * 1024;

/// OLE2 / CFB 魔數（PowerPoint 密碼加密之 `.pptx` 以此容器封裝，而非明文 ZIP）。
const OLE2_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// EMU 精確換算 pt（先以 `f64` 除再轉 `f32`，避免 `|v| > 2^24` EMU 先掉精度）。
#[inline]
pub(crate) fn emu_to_pt(v: i64) -> f32 {
    (v as f64 / EMU_PER_PT_F64) as f32
}

#[derive(Debug, Error)]
pub enum PptxError {
    #[error("ZIP 容器解析失敗：{0}")]
    Zip(#[from] ZipError),
    #[error("此 PPTX 檔案已加密，目前不支援開啟加密封裝")]
    Encrypted,
    #[error("此封裝不是有效的簡報（PPTX）：{0}")]
    NotPresentation(String),
    #[error("缺少必要的簡報 part：{0}")]
    MissingPart(String),
    #[error("簡報結構異常：{0}")]
    Malformed(String),
    #[error("群組巢狀層數超過安全上限（{limit} 層），誠實拒絕解析")]
    GroupDepthExceeded { limit: usize },
}

/// 色彩映射覆寫（`p:clrMapOvr`）三態語意（ECMA-376 §19.3.1.7）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClrMapOverride {
    /// 未宣告 `p:clrMapOvr`（沿用上一層映射）。
    Inherit,
    /// `<a:masterClrMapping/>`（明示重設回母片 `p:clrMap`）。
    Master,
    /// `<a:overrideClrMapping .../>`（以新表覆寫）。
    Override(BTreeMap<String, String>),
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
///
/// 記憶體紀律：不額外保留一份 `original_bytes` 拷貝（避免 2× 常駐記憶體），
/// 僅保存原始位元組長度與 SHA-256 摘要（40 bytes）以驗證 `is_byte_identical()`。
#[derive(Debug)]
pub struct PresentationPackage {
    bundle: ZipBundle,
    decoded_bytes: AtomicUsize,
    original_len: usize,
    original_sha256: [u8; 32],
    presentation_path: String,
    slide_cx_emu: i64,
    slide_cy_emu: i64,
    slides: Vec<SlidePartRef>,
    themes: BTreeMap<String, (ThemeColors, ThemeFonts)>,
    theme_fmt_schemes: BTreeMap<String, scene::ThemeFormatScheme>,
    master_clr_maps: BTreeMap<String, BTreeMap<String, String>>,
    media_parts: Vec<String>,
    diagnostics: Vec<String>,
}

impl Clone for PresentationPackage {
    fn clone(&self) -> Self {
        Self {
            bundle: self.bundle.clone(),
            decoded_bytes: AtomicUsize::new(self.decoded_bytes.load(Ordering::Relaxed)),
            original_len: self.original_len,
            original_sha256: self.original_sha256,
            presentation_path: self.presentation_path.clone(),
            slide_cx_emu: self.slide_cx_emu,
            slide_cy_emu: self.slide_cy_emu,
            slides: self.slides.clone(),
            themes: self.themes.clone(),
            theme_fmt_schemes: self.theme_fmt_schemes.clone(),
            master_clr_maps: self.master_clr_maps.clone(),
            media_parts: self.media_parts.clone(),
            diagnostics: self.diagnostics.clone(),
        }
    }
}

impl PresentationPackage {
    /// 從原始 `.pptx` 位元組建立無損 `PresentationPackage` 關係圖。
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PptxError> {
        // Office 密碼加密之 `.pptx` 以 OLE2/CFB 封裝，非 ZIP；提前誠實回報 Encrypted。
        if bytes.starts_with(&OLE2_MAGIC) {
            return Err(PptxError::Encrypted);
        }

        let bundle = ZipBundle::open(bytes).map_err(|e| match e {
            ZipError::Encrypted { .. } => PptxError::Encrypted,
            other => PptxError::Zip(other),
        })?;
        let decoded_bytes = AtomicUsize::new(0);
        let mut diagnostics = Vec::new();

        // 0. H1：交叉核對 `[Content_Types].xml` 必須宣告 PresentationML 簡報主型別，
        //    避免 `.docx`／`.xlsx` 因共用 `/officeDocument` 關係型別而假成功開啟。
        let ct_xml = read_part_with_budget(
            &bundle,
            &decoded_bytes,
            "[Content_Types].xml",
            MAX_XML_PART_BYTES,
        )
        .map_err(|e| match e {
            PptxError::MissingPart(_) => {
                PptxError::NotPresentation("缺少 [Content_Types].xml".into())
            }
            other => other,
        })?;
        if !content_types_has_presentation(&ct_xml) {
            return Err(PptxError::NotPresentation(
                "[Content_Types].xml 未宣告 PresentationML 簡報主型別".into(),
            ));
        }

        // 1. 透過根 `_rels/.rels` 定位 presentation.xml（退回慣例路徑 `ppt/presentation.xml`）。
        let presentation_path = locate_presentation_part(&bundle, &decoded_bytes)?;
        let pres_xml = read_part_with_budget(
            &bundle,
            &decoded_bytes,
            &presentation_path,
            MAX_XML_PART_BYTES,
        )?;
        let pres_dir = parent_dir(&presentation_path);
        let pres_rels_path = rels_path_for(&presentation_path);
        let pres_rels =
            read_part_rels_with_budget(&bundle, &decoded_bytes, &pres_rels_path, pres_dir);

        // 2. 解析 `p:sldSz` 與 `p:sldIdLst`，並驗證根標籤必須是 `<p:presentation>`。
        let parsed = parse_presentation_xml(&pres_xml)?;
        let slide_cx_emu = parsed.cx_emu;
        let slide_cy_emu = parsed.cy_emu;
        diagnostics.extend(parsed.diagnostics);

        let mut slides = Vec::with_capacity(parsed.slides.len());
        let mut themes: BTreeMap<String, (ThemeColors, ThemeFonts)> = BTreeMap::new();
        let mut theme_fmt_schemes: BTreeMap<String, scene::ThemeFormatScheme> = BTreeMap::new();
        let mut master_clr_maps: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut layout_master_cache: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut master_theme_cache: BTreeMap<String, Option<String>> = BTreeMap::new();

        for (slide_id, rel_id) in parsed.slides {
            let Some(part_path) = find_rel_target(&pres_rels, &rel_id) else {
                diagnostics.push(format!(
                    "p:sldId（id={slide_id}, rId={rel_id}）在 presentation.xml.rels 中無有效目標，已略過"
                ));
                continue;
            };
            if bundle.entry_ci(&part_path).is_none() {
                diagnostics.push(format!(
                    "投影片目標 part 不存在：{part_path}（id={slide_id}, rId={rel_id}），已略過"
                ));
                continue;
            }
            let s_rels = read_part_rels_of(&bundle, &decoded_bytes, &part_path);
            let layout_path = find_rel_by_type_suffix(&s_rels, "/slideLayout");
            let notes_path = find_rel_by_type_suffix(&s_rels, "/notesSlide");

            let master_path = layout_path.as_deref().and_then(|lp| {
                if let Some(cached) = layout_master_cache.get(lp) {
                    return cached.clone();
                }
                let l_rels = read_part_rels_of(&bundle, &decoded_bytes, lp);
                let mp = find_rel_by_type_suffix(&l_rels, "/slideMaster");
                layout_master_cache.insert(lp.to_string(), mp.clone());
                mp
            });

            let theme_path = master_path
                .as_deref()
                .and_then(|mp| {
                    if let Some(cached) = master_theme_cache.get(mp) {
                        return cached.clone();
                    }
                    let m_rels = read_part_rels_of(&bundle, &decoded_bytes, mp);
                    let tp = find_rel_by_type_suffix(&m_rels, "/theme");
                    master_theme_cache.insert(mp.to_string(), tp.clone());
                    tp
                })
                .or_else(|| find_rel_by_type_suffix(&pres_rels, "/theme"));

            if let Some(ref tp) = theme_path {
                if !themes.contains_key(tp) {
                    if let Ok(txml) =
                        read_part_with_budget(&bundle, &decoded_bytes, tp, MAX_XML_PART_BYTES)
                    {
                        themes.insert(
                            tp.clone(),
                            (ThemeColors::parse(&txml), ThemeFonts::parse(&txml)),
                        );
                        theme_fmt_schemes
                            .insert(tp.clone(), scene::ThemeFormatScheme::parse(&txml));
                    }
                }
            }

            if let Some(ref mp) = master_path {
                if !master_clr_maps.contains_key(mp) {
                    if let Ok(mxml) =
                        read_part_with_budget(&bundle, &decoded_bytes, mp, MAX_XML_PART_BYTES)
                    {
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
            .filter(|n| is_media_part(n))
            .collect();

        Ok(Self {
            bundle,
            decoded_bytes,
            original_len: bytes.len(),
            original_sha256: sha256(bytes),
            presentation_path,
            slide_cx_emu,
            slide_cy_emu,
            slides,
            themes,
            theme_fmt_schemes,
            master_clr_maps,
            media_parts,
            diagnostics,
        })
    }

    /// 無損寫回 `.pptx` 位元組（未修改的 entry 逐位元組直通保留）。
    pub fn save_bytes(&self) -> Result<Vec<u8>, PptxError> {
        Ok(self.bundle.serialize(&BTreeMap::new(), &BTreeMap::new())?)
    }

    /// 驗證未修改狀態下 `save_bytes()` 是否與原始輸入逐位元組一致（以長度＋SHA-256 核對，不雙份常駐原檔）。
    pub fn is_byte_identical(&self) -> Result<bool, PptxError> {
        let saved = self.save_bytes()?;
        Ok(saved.len() == self.original_len && sha256(&saved) == self.original_sha256)
    }

    /// 直接與呼叫端持有的原始位元組逐位元組比對無損往返。
    pub fn is_byte_identical_to(&self, original: &[u8]) -> Result<bool, PptxError> {
        Ok(self.save_bytes()? == original)
    }

    pub fn presentation_path(&self) -> &str {
        &self.presentation_path
    }

    pub fn slide_size_emu(&self) -> (i64, i64) {
        (self.slide_cx_emu, self.slide_cy_emu)
    }

    pub fn slide_size_pt(&self) -> (f32, f32) {
        (emu_to_pt(self.slide_cx_emu), emu_to_pt(self.slide_cy_emu))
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

    /// 封裝層級診斷訊息（例如缺 `p:sldSz`、懸空 `rId`、重複 `p:sldId`）。
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }

    /// 檢查指定 part 是否存在（先精確比對，再以 ASCII 大小寫不敏感回退）。
    pub fn has_part(&self, part_path: &str) -> bool {
        self.bundle.entry_ci(part_path).is_some()
    }

    /// 讀取並解壓指定 part：XML 採 32 MiB 上限、媒體採平台單 entry 上限，並共守 256 MiB 累計總上限。
    pub fn read_part(&self, part_path: &str) -> Result<Vec<u8>, PptxError> {
        let cap = if is_media_part(part_path) {
            MAX_MEDIA_PART_BYTES
        } else {
            MAX_XML_PART_BYTES
        };
        read_part_with_budget(&self.bundle, &self.decoded_bytes, part_path, cap)
    }

    pub fn theme_for(&self, theme_path: Option<&str>) -> Option<&(ThemeColors, ThemeFonts)> {
        theme_path.and_then(|tp| self.themes.get(tp))
    }

    pub(crate) fn theme_fmt_scheme_for(
        &self,
        theme_path: Option<&str>,
    ) -> Option<&scene::ThemeFormatScheme> {
        theme_path.and_then(|tp| self.theme_fmt_schemes.get(tp))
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

fn is_media_part(part_path: &str) -> bool {
    part_path
        .get(..10)
        .is_some_and(|p| p.eq_ignore_ascii_case("ppt/media/"))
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

fn read_part_rels_with_budget(
    bundle: &ZipBundle,
    decoded_bytes: &AtomicUsize,
    rels_path: &str,
    base_dir: &str,
) -> Vec<RelEntry> {
    read_part_with_budget(bundle, decoded_bytes, rels_path, MAX_XML_PART_BYTES)
        .ok()
        .map(|b| read_rel_entries_from(&b, base_dir))
        .unwrap_or_default()
}

fn read_part_rels_of(
    bundle: &ZipBundle,
    decoded_bytes: &AtomicUsize,
    part_path: &str,
) -> Vec<RelEntry> {
    let rp = rels_path_for(part_path);
    let base = parent_dir(part_path);
    read_part_rels_with_budget(bundle, decoded_bytes, &rp, base)
}

fn read_part_with_budget(
    bundle: &ZipBundle,
    decoded_bytes: &AtomicUsize,
    part_path: &str,
    single_limit: usize,
) -> Result<Vec<u8>, PptxError> {
    let entry = bundle
        .entry_ci(part_path)
        .ok_or_else(|| PptxError::MissingPart(part_path.to_string()))?;
    let used = decoded_bytes.load(Ordering::Relaxed);
    let remaining = MAX_TOTAL_DECOMPRESSED_BYTES.saturating_sub(used);
    let limit = single_limit.min(remaining);
    let bytes = entry.decoded_with_limit(limit).map_err(|e| match e {
        ZipError::TooLarge { name, .. } if remaining < single_limit => {
            PptxError::Zip(ZipError::TooLarge {
                name,
                limit: MAX_TOTAL_DECOMPRESSED_BYTES,
            })
        }
        other => PptxError::Zip(other),
    })?;
    let prev = decoded_bytes.fetch_add(bytes.len(), Ordering::Relaxed);
    if prev.saturating_add(bytes.len()) > MAX_TOTAL_DECOMPRESSED_BYTES {
        return Err(PptxError::Zip(ZipError::TooLarge {
            name: part_path.to_string(),
            limit: MAX_TOTAL_DECOMPRESSED_BYTES,
        }));
    }
    Ok(bytes)
}

pub(crate) fn find_rel_target(rels: &[RelEntry], rid: &str) -> Option<String> {
    rels.iter()
        .rev()
        .find(|r| r.id == rid && !r.external)
        .and_then(|r| r.target_part.clone())
}

pub(crate) fn find_rel_external_target(rels: &[RelEntry], rid: &str) -> Option<String> {
    rels.iter()
        .rev()
        .find(|r| r.id == rid && r.external)
        .and_then(|r| r.external_target.clone())
}

fn find_rel_by_type_suffix(rels: &[RelEntry], suffix: &str) -> Option<String> {
    rels.iter()
        .rev()
        .find(|r| {
            !r.external
                && r.rel_type
                    .as_deref()
                    .is_some_and(|t| t.trim().ends_with(suffix))
        })
        .and_then(|r| r.target_part.clone())
}

/// 核對 `[Content_Types].xml` 是否宣告 PresentationML 簡報主型別。
fn content_types_has_presentation(xml: &[u8]) -> bool {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) => {
                if matches!(e.local_name().as_ref(), b"Override" | b"Default") {
                    if let Some(ct) = xml_attr(&e, b"ContentType") {
                        let lower = ct.trim().to_ascii_lowercase();
                        let is_pres = lower.contains("presentationml.presentation")
                            || lower.contains("presentationml.slideshow")
                            || lower.contains("presentationml.template");
                        if is_pres && lower.ends_with("+xml") {
                            return true;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    false
}

fn locate_presentation_part(
    bundle: &ZipBundle,
    decoded_bytes: &AtomicUsize,
) -> Result<String, PptxError> {
    if let Ok(root_rels) =
        read_part_with_budget(bundle, decoded_bytes, "_rels/.rels", MAX_XML_PART_BYTES)
    {
        let entries = read_rel_entries_from(&root_rels, "");
        if let Some(target) = find_rel_by_type_suffix(&entries, "/officeDocument") {
            if bundle.entry_ci(&target).is_some() {
                return Ok(target);
            }
        }
    }
    if bundle.entry_ci("ppt/presentation.xml").is_some() {
        return Ok("ppt/presentation.xml".to_string());
    }
    Err(PptxError::MissingPart("ppt/presentation.xml".to_string()))
}

/// 讀取屬性值並還原 XML 實體（`&amp;`／`&lt;`／`&#x...;` 等）。
pub(crate) fn xml_attr(e: &BytesStart<'_>, local: &[u8]) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.local_name().as_ref() == local {
            let raw = String::from_utf8_lossy(a.value.as_ref());
            return Some(
                quick_xml::escape::unescape(&raw)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| raw.into_owned()),
            );
        }
    }
    None
}

/// 僅讀取「無前綴」的屬性（避免 `id` 與 `r:id` 撞名）。
fn xml_attr_unprefixed(e: &BytesStart<'_>, local: &[u8]) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.prefix().is_none() && a.key.local_name().as_ref() == local {
            let raw = String::from_utf8_lossy(a.value.as_ref());
            return Some(
                quick_xml::escape::unescape(&raw)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| raw.into_owned()),
            );
        }
    }
    None
}

/// 僅讀取「帶前綴」的關係屬性（例如 `r:id`）。
fn xml_attr_prefixed(e: &BytesStart<'_>, local: &[u8]) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.prefix().is_some() && a.key.local_name().as_ref() == local {
            let raw = String::from_utf8_lossy(a.value.as_ref());
            return Some(
                quick_xml::escape::unescape(&raw)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| raw.into_owned()),
            );
        }
    }
    None
}

struct ParsedPresentation {
    cx_emu: i64,
    cy_emu: i64,
    slides: Vec<(u32, String)>,
    diagnostics: Vec<String>,
}

/// 依 ECMA-376 §19.7.17 `ST_SlideSizeType` 將 `p:sldSz/@type` 映射為 (cx, cy) EMU。
fn slide_size_from_type(ty: &str) -> Option<(i64, i64)> {
    match ty.trim() {
        "screen4x3" | "letter" | "letterPaper" | "overhead" => Some((9_144_000, 6_858_000)),
        "screen16x9" => Some((12_192_000, 6_858_000)),
        "screen16x10" => Some((9_144_000, 5_715_000)),
        "A4" | "a4" => Some((9_906_000, 6_858_000)),
        "A3" | "a3" => Some((12_801_600, 9_601_200)),
        "B4ISO" => Some((10_826_750, 8_120_063)),
        "B5ISO" => Some((7_169_150, 5_376_863)),
        "35mm" => Some((10_287_000, 6_858_000)),
        "banner" => Some((7_315_200, 914_400)),
        _ => None,
    }
}

fn parse_presentation_xml(xml: &[u8]) -> Result<ParsedPresentation, PptxError> {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut root_tag: Option<String> = None;
    let mut cx_opt: Option<i64> = None;
    let mut cy_opt: Option<i64> = None;
    let mut sz_type: Option<String> = None;
    let mut in_sld_id_lst = false;
    let mut slides = Vec::new();
    let mut seen_ids: BTreeSet<u32> = BTreeSet::new();
    let mut seen_rids: BTreeSet<String> = BTreeSet::new();
    let mut diagnostics = Vec::new();

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) => {
                let ln = e.local_name();
                if root_tag.is_none() {
                    root_tag = Some(String::from_utf8_lossy(ln.as_ref()).into_owned());
                }
                match ln.as_ref() {
                    b"sldIdLst" => in_sld_id_lst = true,
                    b"sldSz" => {
                        if let Some(v) = xml_attr(&e, b"cx").and_then(|s| s.parse::<i64>().ok()) {
                            if v > 0 {
                                cx_opt = Some(v);
                            }
                        }
                        if let Some(v) = xml_attr(&e, b"cy").and_then(|s| s.parse::<i64>().ok()) {
                            if v > 0 {
                                cy_opt = Some(v);
                            }
                        }
                        sz_type = xml_attr(&e, b"type");
                    }
                    b"sldId" if in_sld_id_lst => {
                        collect_sld_id(
                            &e,
                            &mut slides,
                            &mut seen_ids,
                            &mut seen_rids,
                            &mut diagnostics,
                        );
                    }
                    _ => {}
                }
            }
            Event::Empty(e) => {
                let ln = e.local_name();
                if root_tag.is_none() {
                    root_tag = Some(String::from_utf8_lossy(ln.as_ref()).into_owned());
                }
                match ln.as_ref() {
                    b"sldSz" => {
                        if let Some(v) = xml_attr(&e, b"cx").and_then(|s| s.parse::<i64>().ok()) {
                            if v > 0 {
                                cx_opt = Some(v);
                            }
                        }
                        if let Some(v) = xml_attr(&e, b"cy").and_then(|s| s.parse::<i64>().ok()) {
                            if v > 0 {
                                cy_opt = Some(v);
                            }
                        }
                        sz_type = xml_attr(&e, b"type");
                    }
                    b"sldId" if in_sld_id_lst => {
                        collect_sld_id(
                            &e,
                            &mut slides,
                            &mut seen_ids,
                            &mut seen_rids,
                            &mut diagnostics,
                        );
                    }
                    _ => {}
                }
            }
            Event::End(e) if e.local_name().as_ref() == b"sldIdLst" => {
                in_sld_id_lst = false;
            }
            _ => {}
        }
    }

    match root_tag.as_deref() {
        Some("presentation") => {}
        Some(other) => {
            return Err(PptxError::NotPresentation(format!(
                "主文件根標籤不是 <p:presentation>（實得 <{other}>）"
            )));
        }
        None => {
            return Err(PptxError::NotPresentation(
                "presentation.xml 為空或非有效 XML".into(),
            ));
        }
    }

    // 尺寸解析優先序：顯式 cx/cy > p:sldSz/@type > ECMA-376 預設 4:3（並記診斷）。
    let (cx_emu, cy_emu) = match (cx_opt, cy_opt) {
        (Some(cx), Some(cy)) => (cx, cy),
        (cx_o, cy_o) => {
            if let Some((tcx, tcy)) = sz_type.as_deref().and_then(slide_size_from_type) {
                (cx_o.unwrap_or(tcx), cy_o.unwrap_or(tcy))
            } else {
                diagnostics.push(
                    "presentation.xml 缺少有效 p:sldSz 尺寸與可辨識 @type，退回 ECMA-376 預設 4:3（720×540 pt）"
                        .into(),
                );
                (
                    cx_o.unwrap_or(ECMA_DEFAULT_SLIDE_CX_EMU),
                    cy_o.unwrap_or(ECMA_DEFAULT_SLIDE_CY_EMU),
                )
            }
        }
    };

    Ok(ParsedPresentation {
        cx_emu,
        cy_emu,
        slides,
        diagnostics,
    })
}

fn collect_sld_id(
    e: &BytesStart<'_>,
    slides: &mut Vec<(u32, String)>,
    seen_ids: &mut BTreeSet<u32>,
    seen_rids: &mut BTreeSet<String>,
    diagnostics: &mut Vec<String>,
) {
    let id = xml_attr_unprefixed(e, b"id")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let Some(rid) = xml_attr_prefixed(e, b"id") else {
        diagnostics.push(format!("p:sldId（id={id}）缺少 r:id 屬性，已略過"));
        return;
    };
    if id != 0 && !seen_ids.insert(id) {
        diagnostics.push(format!("p:sldIdLst 發現重複的投影片 id={id}"));
    }
    if !seen_rids.insert(rid.clone()) {
        diagnostics.push(format!("p:sldIdLst 發現重複的投影片 r:id={rid}"));
    }
    slides.push((id, rid));
}

const VALID_CLR_MAP_KEYS: [&str; 12] = [
    "bg1", "tx1", "bg2", "tx2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
    "hlink", "folHlink",
];

fn extract_clr_map_attrs(e: &BytesStart<'_>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for a in e.attributes().flatten() {
        if a.key.prefix().is_some() {
            continue;
        }
        let k = String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned();
        if VALID_CLR_MAP_KEYS.contains(&k.as_str()) {
            let v = String::from_utf8_lossy(a.value.as_ref()).into_owned();
            map.insert(k, v);
        }
    }
    map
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
                    map.extend(extract_clr_map_attrs(&e));
                }
            }
            _ => {}
        }
    }
    map
}

pub(crate) fn parse_clr_map_override(xml: &[u8]) -> ClrMapOverride {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut in_ovr = false;
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) => match e.local_name().as_ref() {
                b"clrMapOvr" => in_ovr = true,
                b"masterClrMapping" if in_ovr => return ClrMapOverride::Master,
                b"overrideClrMapping" if in_ovr => {
                    return ClrMapOverride::Override(extract_clr_map_attrs(&e));
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"masterClrMapping" if in_ovr => return ClrMapOverride::Master,
                b"overrideClrMapping" if in_ovr => {
                    return ClrMapOverride::Override(extract_clr_map_attrs(&e));
                }
                _ => {}
            },
            Event::End(e) if e.local_name().as_ref() == b"clrMapOvr" => {
                in_ovr = false;
            }
            _ => {}
        }
    }
    ClrMapOverride::Inherit
}

/// 精簡純 Rust FIPS 180-4 SHA-256（零外掛、零 unsafe，供無損往返摘要比對，避免常駐雙份原檔）。
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9 + 63) & !63);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let (chunks, _) = padded.as_chunks::<64>();
    for chunk in chunks {
        let mut w = [0u32; 64];
        let (words, _) = chunk.as_chunks::<4>();
        for (i, word) in words.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}
