//! 獨立版本化簡報場景契約（`SlideScene v1`）與屬性級繼承／畫布投影器（P2 MVP）。

use std::collections::BTreeMap;

use quick_xml::events::{BytesStart, Event};
use quire_ooxml::{read_rel_entries_from, RelEntry, ThemeColors};
use serde::{Deserialize, Serialize};

use crate::{find_rel_target, parse_clr_map, xml_attr, PptxError, PresentationPackage, EMU_PER_PT};

/// 現行 `SlideScene` schema 版本（消費端依此欄位進行能力協商）。
pub const SLIDE_SCENE_SCHEMA_VERSION: u32 = 1;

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutofitMode {
    #[default]
    None,
    Normal {
        font_scale_pct: Option<u32>,
    },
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
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlideParagraph {
    pub runs: Vec<SlideRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    #[serde(default)]
    pub level: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TextBody {
    pub paragraphs: Vec<SlideParagraph>,
    #[serde(default)]
    pub autofit: AutofitMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeKind {
    Shape,
    Picture,
    Group,
    Table,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneNode {
    pub id: u32,
    pub name: String,
    pub kind: NodeKind,
    pub transform: Transform2D,
    pub fill: Fill,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Stroke>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<Geometry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_body: Option<TextBody>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_part: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SceneNode>,
}

/// 佔位符幾何查詢鍵（`idx` 優先、次選 `type`）。
#[derive(Debug, Clone, Default)]
struct PlaceholderIndex {
    by_idx: BTreeMap<String, Transform2D>,
    by_type: BTreeMap<String, Transform2D>,
}

impl PlaceholderIndex {
    fn lookup(&self, idx: Option<&str>, ph_type: Option<&str>) -> Option<Transform2D> {
        if let Some(i) = idx {
            if let Some(t) = self.by_idx.get(i) {
                return Some(*t);
            }
        }
        if let Some(ty) = ph_type {
            if let Some(t) = self.by_type.get(ty) {
                return Some(*t);
            }
        }
        None
    }
}

struct ColorContext<'a> {
    theme: Option<&'a ThemeColors>,
    clr_map: BTreeMap<String, String>,
}

impl<'a> ColorContext<'a> {
    fn resolve_scheme(&self, token: &str) -> Option<u32> {
        let mapped = self.clr_map.get(token).map(String::as_str).unwrap_or(token);
        self.theme.and_then(|t| t.resolve(mapped))
    }
}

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
    let (width_pt, height_pt) = pkg.slide_size_pt();

    // 組合色彩上下文：Master `p:clrMap` + Slide `p:clrMapOvr` + Theme `clrScheme`
    let mut clr_map = pkg
        .master_clr_map(slide_ref.master_path.as_deref())
        .cloned()
        .unwrap_or_default();
    let slide_ovr = parse_clr_map(&slide_xml);
    for (k, v) in slide_ovr {
        clr_map.insert(k, v);
    }
    let theme_colors = pkg.theme_for(slide_ref.theme_path.as_deref()).map(|t| &t.0);
    let cctx = ColorContext {
        theme: theme_colors,
        clr_map,
    };

    // 佔位符幾何索引：Master → Layout（Layout 覆寫 Master）
    let mut ph_index = PlaceholderIndex::default();
    if let Some(ref mp) = slide_ref.master_path {
        if let Ok(mxml) = pkg.read_part(mp) {
            collect_placeholders(&mxml, &mut ph_index);
        }
    }
    if let Some(ref lp) = slide_ref.layout_path {
        if let Ok(lxml) = pkg.read_part(lp) {
            collect_placeholders(&lxml, &mut ph_index);
        }
    }

    // 背景色彩級聯：Slide → Layout → Master → 白色預設
    let background = parse_background_fill(&slide_xml, &cctx)
        .or_else(|| {
            slide_ref
                .layout_path
                .as_deref()
                .and_then(|p| pkg.read_part(p).ok())
                .and_then(|x| parse_background_fill(&x, &cctx))
        })
        .or_else(|| {
            slide_ref
                .master_path
                .as_deref()
                .and_then(|p| pkg.read_part(p).ok())
                .and_then(|x| parse_background_fill(&x, &cctx))
        })
        .unwrap_or(Fill::Solid { argb: 0xFFFF_FFFF });

    let slide_rels = read_part_rels_from_pkg(pkg, &slide_ref.part_path);
    let mut diagnostics = Vec::new();
    let nodes = parse_sp_tree(&slide_xml, &slide_rels, &cctx, &ph_index, &mut diagnostics);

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
        diagnostics,
    })
}

fn read_part_rels_from_pkg(pkg: &PresentationPackage, part_path: &str) -> Vec<RelEntry> {
    let rp = crate::rels_path_for(part_path);
    let base = crate::parent_dir(part_path);
    pkg.read_part(&rp)
        .ok()
        .map(|b| read_rel_entries_from(&b, base))
        .unwrap_or_default()
}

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
        Transform2D {
            x_pt: self.off_x + (child.x_pt - self.ch_x) * sx,
            y_pt: self.off_y + (child.y_pt - self.ch_y) * sy,
            w_pt: child.w_pt * sx,
            h_pt: child.h_pt * sy,
            rotation_deg: child.rotation_deg,
            flip_h: child.flip_h,
            flip_v: child.flip_v,
        }
    }
}

fn parse_sp_tree(
    xml: &[u8],
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    ph_index: &PlaceholderIndex,
    diagnostics: &mut Vec<String>,
) -> Vec<SceneNode> {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => return Vec::new(),
            Event::Start(e) if e.local_name().as_ref() == b"spTree" => {
                return parse_container_children(
                    &mut reader,
                    b"spTree",
                    rels,
                    cctx,
                    ph_index,
                    None,
                    diagnostics,
                );
            }
            _ => {}
        }
    }
    Vec::new()
}

fn parse_container_children(
    reader: &mut quick_xml::Reader<&[u8]>,
    end_tag: &[u8],
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    ph_index: &PlaceholderIndex,
    parent_map: Option<GroupMap>,
    diagnostics: &mut Vec<String>,
) -> Vec<SceneNode> {
    let mut out = Vec::new();
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) if e.local_name().as_ref() == end_tag => break,
            Event::Start(e) => match e.local_name().as_ref() {
                b"sp" => {
                    let mut node = parse_shape(reader, cctx, ph_index);
                    if let Some(gm) = parent_map {
                        node.transform = gm.map_transform(node.transform);
                    }
                    out.push(node);
                }
                b"pic" => {
                    let mut node = parse_picture(reader, rels);
                    if let Some(gm) = parent_map {
                        node.transform = gm.map_transform(node.transform);
                    }
                    out.push(node);
                }
                b"grpSp" => {
                    let node = parse_group(reader, rels, cctx, ph_index, parent_map, diagnostics);
                    out.push(node);
                }
                b"graphicFrame" => {
                    let mut node = parse_graphic_frame(reader, cctx);
                    if let Some(gm) = parent_map {
                        node.transform = gm.map_transform(node.transform);
                    }
                    out.push(node);
                }
                b"cxnSp" => {
                    let mut node = parse_shape_with_end(reader, b"cxnSp", cctx, ph_index);
                    if let Some(gm) = parent_map {
                        node.transform = gm.map_transform(node.transform);
                    }
                    out.push(node);
                }
                b"AlternateContent" => {
                    diagnostics.push("遇到 mc:AlternateContent，依安全退化跳過未支援擴充".into());
                    consume_until_end(reader, b"AlternateContent");
                }
                _ => {}
            },
            _ => {}
        }
    }
    out
}

fn parse_shape(
    reader: &mut quick_xml::Reader<&[u8]>,
    cctx: &ColorContext<'_>,
    ph_index: &PlaceholderIndex,
) -> SceneNode {
    parse_shape_with_end(reader, b"sp", cctx, ph_index)
}

fn parse_shape_with_end(
    reader: &mut quick_xml::Reader<&[u8]>,
    end_tag: &[u8],
    cctx: &ColorContext<'_>,
    ph_index: &PlaceholderIndex,
) -> SceneNode {
    let mut id = 0u32;
    let mut name = String::new();
    let mut ph_idx: Option<String> = None;
    let mut ph_type: Option<String> = None;
    let mut has_xfrm = false;
    let mut transform = Transform2D::default();
    let mut fill = Fill::None;
    let mut stroke: Option<Stroke> = None;
    let mut geometry: Option<Geometry> = None;
    let mut text_body: Option<TextBody> = None;

    let mut in_sp_pr = false;
    let mut in_ln = false;
    let mut in_solid_fill = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => {
                let ln = e.local_name();
                if ln.as_ref() == end_tag {
                    break;
                }
                match ln.as_ref() {
                    b"spPr" => in_sp_pr = false,
                    b"ln" => in_ln = false,
                    b"solidFill" => in_solid_fill = false,
                    _ => {}
                }
            }
            Event::Start(e) => match e.local_name().as_ref() {
                b"cNvPr" => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"ph" => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"spPr" => in_sp_pr = true,
                b"xfrm" if in_sp_pr => {
                    apply_xfrm_attrs(&e, &mut transform);
                }
                b"off" if in_sp_pr => {
                    apply_off_attrs(&e, &mut transform);
                    has_xfrm = true;
                }
                b"ext" if in_sp_pr => {
                    apply_ext_attrs(&e, &mut transform);
                    has_xfrm = true;
                }
                b"prstGeom" if in_sp_pr => {
                    geometry = xml_attr(&e, b"prst").map(map_preset_geom);
                }
                b"ln" if in_sp_pr => {
                    in_ln = true;
                    let w_pt = xml_attr(&e, b"w")
                        .and_then(|s| s.parse::<f32>().ok())
                        .map(|emu| emu / EMU_PER_PT)
                        .unwrap_or(1.0);
                    stroke = Some(Stroke {
                        width_pt: w_pt,
                        color_argb: 0xFF00_0000,
                    });
                }
                b"solidFill" if in_sp_pr => in_solid_fill = true,
                b"srgbClr" if in_solid_fill => {
                    if let Some(argb) = parse_srgb(&e) {
                        if in_ln {
                            if let Some(ref mut st) = stroke {
                                st.color_argb = argb;
                            }
                        } else {
                            fill = Fill::Solid { argb };
                        }
                    }
                }
                b"schemeClr" if in_solid_fill => {
                    if let Some(tok) = xml_attr(&e, b"val") {
                        if let Some(argb) = cctx.resolve_scheme(&tok) {
                            if in_ln {
                                if let Some(ref mut st) = stroke {
                                    st.color_argb = argb;
                                }
                            } else {
                                fill = Fill::Solid { argb };
                            }
                        }
                    }
                }
                b"txBody" => {
                    text_body = Some(parse_tx_body(reader, cctx));
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"cNvPr" => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"ph" => {
                    ph_idx = xml_attr(&e, b"idx");
                    ph_type = xml_attr(&e, b"type");
                }
                b"off" if in_sp_pr => {
                    apply_off_attrs(&e, &mut transform);
                    has_xfrm = true;
                }
                b"ext" if in_sp_pr => {
                    apply_ext_attrs(&e, &mut transform);
                    has_xfrm = true;
                }
                b"prstGeom" if in_sp_pr => {
                    geometry = xml_attr(&e, b"prst").map(map_preset_geom);
                }
                b"srgbClr" if in_solid_fill => {
                    if let Some(argb) = parse_srgb(&e) {
                        if in_ln {
                            if let Some(ref mut st) = stroke {
                                st.color_argb = argb;
                            }
                        } else {
                            fill = Fill::Solid { argb };
                        }
                    }
                }
                b"schemeClr" if in_solid_fill => {
                    if let Some(tok) = xml_attr(&e, b"val") {
                        if let Some(argb) = cctx.resolve_scheme(&tok) {
                            if in_ln {
                                if let Some(ref mut st) = stroke {
                                    st.color_argb = argb;
                                }
                            } else {
                                fill = Fill::Solid { argb };
                            }
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    if !has_xfrm {
        if let Some(inherited) = ph_index.lookup(ph_idx.as_deref(), ph_type.as_deref()) {
            transform = inherited;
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
        image_part: None,
        children: Vec::new(),
    }
}

fn parse_picture(reader: &mut quick_xml::Reader<&[u8]>, rels: &[RelEntry]) -> SceneNode {
    let mut id = 0u32;
    let mut name = String::new();
    let mut transform = Transform2D::default();
    let mut image_part = None;
    let mut in_sp_pr = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => {
                let ln = e.local_name();
                if ln.as_ref() == b"pic" {
                    break;
                }
                if ln.as_ref() == b"spPr" {
                    in_sp_pr = false;
                }
            }
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                b"cNvPr" => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"blip" => {
                    if let Some(rid) = xml_attr(&e, b"embed") {
                        image_part = find_rel_target(rels, &rid);
                    }
                }
                b"spPr" => in_sp_pr = true,
                b"xfrm" if in_sp_pr => apply_xfrm_attrs(&e, &mut transform),
                b"off" if in_sp_pr => apply_off_attrs(&e, &mut transform),
                b"ext" if in_sp_pr => apply_ext_attrs(&e, &mut transform),
                _ => {}
            },
            _ => {}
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
        image_part,
        children: Vec::new(),
    }
}

fn parse_group(
    reader: &mut quick_xml::Reader<&[u8]>,
    rels: &[RelEntry],
    cctx: &ColorContext<'_>,
    ph_index: &PlaceholderIndex,
    parent_map: Option<GroupMap>,
    _diagnostics: &mut Vec<String>,
) -> SceneNode {
    let mut id = 0u32;
    let mut name = String::new();
    let mut transform = Transform2D::default();
    let mut ch_x = 0.0f32;
    let mut ch_y = 0.0f32;
    let mut ch_w = 0.0f32;
    let mut ch_h = 0.0f32;
    let mut in_grp_sp_pr = false;
    let mut children = Vec::new();

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => {
                let ln = e.local_name();
                if ln.as_ref() == b"grpSp" {
                    break;
                }
                if ln.as_ref() == b"grpSpPr" {
                    in_grp_sp_pr = false;
                }
            }
            Event::Start(e) => match e.local_name().as_ref() {
                b"cNvPr" => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"grpSpPr" => in_grp_sp_pr = true,
                b"xfrm" if in_grp_sp_pr => apply_xfrm_attrs(&e, &mut transform),
                b"off" if in_grp_sp_pr => apply_off_attrs(&e, &mut transform),
                b"ext" if in_grp_sp_pr => apply_ext_attrs(&e, &mut transform),
                b"chOff" if in_grp_sp_pr => {
                    ch_x = attr_emu_pt(&e, b"x").unwrap_or(0.0);
                    ch_y = attr_emu_pt(&e, b"y").unwrap_or(0.0);
                }
                b"chExt" if in_grp_sp_pr => {
                    ch_w = attr_emu_pt(&e, b"cx").unwrap_or(0.0);
                    ch_h = attr_emu_pt(&e, b"cy").unwrap_or(0.0);
                }
                b"sp" => {
                    let local_map = make_group_map(transform, ch_x, ch_y, ch_w, ch_h, parent_map);
                    let mut n = parse_shape(reader, cctx, ph_index);
                    n.transform = local_map.map_transform(n.transform);
                    children.push(n);
                }
                b"pic" => {
                    let local_map = make_group_map(transform, ch_x, ch_y, ch_w, ch_h, parent_map);
                    let mut n = parse_picture(reader, rels);
                    n.transform = local_map.map_transform(n.transform);
                    children.push(n);
                }
                b"grpSp" => {
                    let local_map = make_group_map(transform, ch_x, ch_y, ch_w, ch_h, parent_map);
                    let n =
                        parse_group(reader, rels, cctx, ph_index, Some(local_map), _diagnostics);
                    children.push(n);
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"cNvPr" => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"off" if in_grp_sp_pr => apply_off_attrs(&e, &mut transform),
                b"ext" if in_grp_sp_pr => apply_ext_attrs(&e, &mut transform),
                b"chOff" if in_grp_sp_pr => {
                    ch_x = attr_emu_pt(&e, b"x").unwrap_or(0.0);
                    ch_y = attr_emu_pt(&e, b"y").unwrap_or(0.0);
                }
                b"chExt" if in_grp_sp_pr => {
                    ch_w = attr_emu_pt(&e, b"cx").unwrap_or(0.0);
                    ch_h = attr_emu_pt(&e, b"cy").unwrap_or(0.0);
                }
                _ => {}
            },
            _ => {}
        }
    }

    let final_transform = match parent_map {
        Some(pm) => pm.map_transform(transform),
        None => transform,
    };

    SceneNode {
        id,
        name,
        kind: NodeKind::Group,
        transform: final_transform,
        fill: Fill::None,
        stroke: None,
        geometry: None,
        text_body: None,
        image_part: None,
        children,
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
    }
}

fn parse_graphic_frame(
    reader: &mut quick_xml::Reader<&[u8]>,
    cctx: &ColorContext<'_>,
) -> SceneNode {
    let mut id = 0u32;
    let mut name = String::new();
    let mut transform = Transform2D::default();
    let mut paragraphs = Vec::new();
    let mut in_xfrm = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::End(e) => {
                let ln = e.local_name();
                if ln.as_ref() == b"graphicFrame" {
                    break;
                }
                if ln.as_ref() == b"xfrm" {
                    in_xfrm = false;
                }
            }
            Event::Start(e) => match e.local_name().as_ref() {
                b"cNvPr" => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"xfrm" => {
                    in_xfrm = true;
                    apply_xfrm_attrs(&e, &mut transform);
                }
                b"off" if in_xfrm => apply_off_attrs(&e, &mut transform),
                b"ext" if in_xfrm => apply_ext_attrs(&e, &mut transform),
                b"txBody" => {
                    let tb = parse_tx_body(reader, cctx);
                    paragraphs.extend(tb.paragraphs);
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"cNvPr" => {
                    id = xml_attr(&e, b"id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    name = xml_attr(&e, b"name").unwrap_or_default();
                }
                b"off" if in_xfrm => apply_off_attrs(&e, &mut transform),
                b"ext" if in_xfrm => apply_ext_attrs(&e, &mut transform),
                _ => {}
            },
            _ => {}
        }
    }

    SceneNode {
        id,
        name,
        kind: NodeKind::Table,
        transform,
        fill: Fill::None,
        stroke: None,
        geometry: Some(Geometry::Rect),
        text_body: if paragraphs.is_empty() {
            None
        } else {
            Some(TextBody {
                paragraphs,
                autofit: AutofitMode::None,
            })
        },
        image_part: None,
        children: Vec::new(),
    }
}

fn parse_tx_body(reader: &mut quick_xml::Reader<&[u8]>, cctx: &ColorContext<'_>) -> TextBody {
    let mut paragraphs = Vec::new();
    let mut autofit = AutofitMode::None;
    let mut cur_para: Option<SlideParagraph> = None;
    let mut cur_run: Option<SlideRun> = None;
    let mut in_rpr = false;
    let mut in_solid_fill = false;
    let mut in_t = false;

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
                    if let (Some(p), Some(r)) = (cur_para.as_mut(), cur_run.take()) {
                        p.runs.push(r);
                    }
                }
                b"rPr" => in_rpr = false,
                b"solidFill" => in_solid_fill = false,
                b"t" => in_t = false,
                _ => {}
            },
            Event::Start(e) => match e.local_name().as_ref() {
                b"normAutofit" => {
                    let pct = xml_attr(&e, b"fontScale").and_then(|s| s.parse::<u32>().ok());
                    autofit = AutofitMode::Normal {
                        font_scale_pct: pct,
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
                b"r" | b"fld" => cur_run = Some(SlideRun::default()),
                b"rPr" => {
                    in_rpr = true;
                    if let Some(r) = cur_run.as_mut() {
                        apply_rpr_attrs(&e, r);
                    }
                }
                b"solidFill" if in_rpr => in_solid_fill = true,
                b"srgbClr" if in_rpr && in_solid_fill => {
                    if let (Some(r), Some(argb)) = (cur_run.as_mut(), parse_srgb(&e)) {
                        r.color_argb = Some(argb);
                    }
                }
                b"schemeClr" if in_rpr && in_solid_fill => {
                    if let (Some(r), Some(tok)) = (cur_run.as_mut(), xml_attr(&e, b"val")) {
                        if let Some(argb) = cctx.resolve_scheme(&tok) {
                            r.color_argb = Some(argb);
                        }
                    }
                }
                b"latin" | b"ea" if in_rpr => {
                    if let (Some(r), Some(tf)) = (cur_run.as_mut(), xml_attr(&e, b"typeface")) {
                        if r.font_family.is_none() && !tf.starts_with('+') {
                            r.font_family = Some(tf);
                        }
                    }
                }
                b"t" => in_t = true,
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"normAutofit" => {
                    let pct = xml_attr(&e, b"fontScale").and_then(|s| s.parse::<u32>().ok());
                    autofit = AutofitMode::Normal {
                        font_scale_pct: pct,
                    };
                }
                b"spAutoFit" => autofit = AutofitMode::Shape,
                b"noAutofit" => autofit = AutofitMode::None,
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
                b"srgbClr" if in_rpr && in_solid_fill => {
                    if let (Some(r), Some(argb)) = (cur_run.as_mut(), parse_srgb(&e)) {
                        r.color_argb = Some(argb);
                    }
                }
                b"schemeClr" if in_rpr && in_solid_fill => {
                    if let (Some(r), Some(tok)) = (cur_run.as_mut(), xml_attr(&e, b"val")) {
                        if let Some(argb) = cctx.resolve_scheme(&tok) {
                            r.color_argb = Some(argb);
                        }
                    }
                }
                b"latin" | b"ea" if in_rpr => {
                    if let (Some(r), Some(tf)) = (cur_run.as_mut(), xml_attr(&e, b"typeface")) {
                        if r.font_family.is_none() && !tf.starts_with('+') {
                            r.font_family = Some(tf);
                        }
                    }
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
            _ => {}
        }
    }

    TextBody {
        paragraphs,
        autofit,
    }
}

fn collect_placeholders(xml: &[u8], out: &mut PlaceholderIndex) {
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

fn parse_background_fill(xml: &[u8], cctx: &ColorContext<'_>) -> Option<Fill> {
    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut in_bg = false;
    let mut in_solid = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) => match e.local_name().as_ref() {
                b"bg" => in_bg = true,
                b"solidFill" if in_bg => in_solid = true,
                b"srgbClr" if in_solid => {
                    if let Some(argb) = parse_srgb(&e) {
                        return Some(Fill::Solid { argb });
                    }
                }
                b"schemeClr" if in_solid => {
                    if let Some(tok) = xml_attr(&e, b"val") {
                        if let Some(argb) = cctx.resolve_scheme(&tok) {
                            return Some(Fill::Solid { argb });
                        }
                    }
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"srgbClr" if in_solid => {
                    if let Some(argb) = parse_srgb(&e) {
                        return Some(Fill::Solid { argb });
                    }
                }
                b"schemeClr" if in_solid => {
                    if let Some(tok) = xml_attr(&e, b"val") {
                        if let Some(argb) = cctx.resolve_scheme(&tok) {
                            return Some(Fill::Solid { argb });
                        }
                    }
                }
                _ => {}
            },
            Event::End(e) => match e.local_name().as_ref() {
                b"bg" => return None,
                b"solidFill" => in_solid = false,
                _ => {}
            },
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

fn attr_emu_pt(e: &BytesStart<'_>, attr: &[u8]) -> Option<f32> {
    xml_attr(e, attr)
        .and_then(|s| s.parse::<i64>().ok())
        .map(|v| v as f32 / EMU_PER_PT)
}

fn apply_xfrm_attrs(e: &BytesStart<'_>, tr: &mut Transform2D) {
    if let Some(rot) = xml_attr(e, b"rot").and_then(|s| s.parse::<i64>().ok()) {
        tr.rotation_deg = rot as f32 / 60_000.0;
    }
    if xml_attr(e, b"flipH").as_deref() == Some("1") {
        tr.flip_h = true;
    }
    if xml_attr(e, b"flipV").as_deref() == Some("1") {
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
    if let Some(sz) = xml_attr(e, b"sz").and_then(|s| s.parse::<f32>().ok()) {
        run.size_pt = Some(sz / 100.0);
    }
    if xml_attr(e, b"b").as_deref() == Some("1") {
        run.bold = true;
    }
    if xml_attr(e, b"i").as_deref() == Some("1") {
        run.italic = true;
    }
}

fn parse_srgb(e: &BytesStart<'_>) -> Option<u32> {
    let val = xml_attr(e, b"val")?;
    if val.len() == 6 {
        u32::from_str_radix(&val, 16)
            .ok()
            .map(|rgb| 0xFF00_0000 | rgb)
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
