//! 顯示列表 → SVG（render-lab 跨引擎比對用；骨架級，逐 DrawItem 直出）。
//!
//! 注意：這是「幾何直譯」而非排版——座標全來自 layout，SVG 只負責把它畫出來。
//! 目的：headless 環境下不需要任何字型 shaping 就能拿到位圖/向量輸出，供 LO 基線對照。

use quire_engine::{
    DrawItem, PageDisplayList, TextMeasurer, Underline, FLAG_BOLD, FLAG_DIR_VERT, FLAG_DIR_VERT270,
    FLAG_ITALIC, FLAG_STRIKE, FLAG_UNDERLINE,
};
use std::fmt::Write as _;

/// 底線幾何參數（pt，相對字級）：基線偏移＋筆寬＋dash 圖樣。
/// 數值取自 Word/LO 視覺常態（12pt 字：單線 ≈0.7pt、粗線 ≈1.8pt）。
struct ULineGeom {
    /// 距基線的下偏移倍率（×字級）。
    offsets: &'static [f32],
    /// 筆寬倍率（×字級）。
    width: f32,
    /// `stroke-dasharray` 圖樣（None＝實線）。
    dash: Option<(f32, f32)>,
}

fn uline_geom(kind: &Underline) -> Option<ULineGeom> {
    // BUGGY 回塞鎖（同 e2_underline_kind 的 `E2_UNDERLINE_BUGGY`；隨貨
    // scripts/e2_underline_buggy_replay.sh）：置位時本函式一律回 None＝修前
    // 全形態走 `text-decoration="underline"` 單線的舊行為。發射層考卷
    // e2_underline_emit 燈 2（double 雙 path／dotted 點級 dash／dashed 段級
    // dash／thick 加粗）必紅，證明那四條斷言真在比幾何、不是比旗標。
    if std::env::var_os("E2_UNDERLINE_BUGGY").is_some() {
        return None;
    }
    match kind {
        // Single 走 `text-decoration="underline"` 舊路徑（零位移），不發幾何。
        Underline::Single | Underline::Off => None,
        // double：雙平行線。SVG 1.1 的 text-decoration 對重複值渲染未定義
        // （瀏覽器只畫一條），故走幾何——這是本渲染器「座標全來自 layout」
        // 哲學下的唯一老實畫法。
        Underline::Double => Some(ULineGeom {
            offsets: &[0.13, 0.25],
            width: 0.055,
            dash: None,
        }),
        // thick：SVG 無粗底線語法，幾何單線加粗（≈單線 2.4 倍）。
        Underline::Thick => Some(ULineGeom {
            offsets: &[0.15],
            width: 0.13,
            dash: None,
        }),
        // dotted：點狀——dash 段長＝筆寬（點），間距兩倍。
        Underline::Dotted => Some(ULineGeom {
            offsets: &[0.15],
            width: 0.09,
            dash: Some((1.0, 2.0)),
        }),
        // dashed：段狀——段長 4 倍筆寬、間距 2 倍。
        Underline::Dashed => Some(ULineGeom {
            offsets: &[0.15],
            width: 0.075,
            dash: Some((4.0, 2.0)),
        }),
        // TODO(E-2 後續卡)：ECMA 全集其餘形態（wavy/words/dottedHeavy/
        // dashLongHeavy/thinThick…）缺繪製配方。鐵律：降級單線＋不 panic，
        // 原字面已在 `Underline::Raw` 保形（顯示列表欄不折損），渲染端此處
        // 回 None＝交回 `text-decoration="underline"` 舊單線路徑（＝修前
        // 全形態的舊行為，老實降級），待配方落地直接在 uline_geom 接上。
        Underline::Raw(_) => None,
    }
}

/// 真正發射底線 `<path>`（在對應 `<text>` 行之後）。
fn emit_underline_paths(
    s: &mut String,
    x: f32,
    baseline: f32,
    size_pt: f32,
    text_w: f32,
    color_argb: u32,
    kind: &Underline,
) {
    let Some(g) = uline_geom(kind) else {
        return;
    };
    let w = text_w.max(size_pt * 0.3); // 空段保底：至少一個字寬
    let a = (color_argb >> 24) & 0xFF;
    let r = (color_argb >> 16) & 0xFF;
    let gg = (color_argb >> 8) & 0xFF;
    let b = color_argb & 0xFF;
    let sw = (g.width * size_pt).max(0.35);
    for off in g.offsets {
        let y = baseline + off * size_pt;
        let _ = write!(
            s,
            "<path d=\"M {x:.1} {y:.1} H {:.1}\" fill=\"none\" stroke=\"#{r:02x}{gg:02x}{b:02x}\" stroke-width=\"{sw:.2}\"",
            x + w
        );
        if let Some((d, gap)) = g.dash {
            // dash 尺隨筆寬縮放（倍率常數在 uline_geom）。
            let _ = write!(s, " stroke-dasharray=\"{:.2} {:.2}\"", d * sw, gap * sw);
        }
        if a < 255 {
            let _ = write!(s, " stroke-opacity=\"{:.3}\"", a as f64 / 255.0);
        }
        s.push_str("/>\n");
    }
}

fn esc(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
}

fn is_allowed_raster_mime(mime: &str) -> bool {
    matches!(
        mime.trim().to_ascii_lowercase().as_str(),
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/tiff"
    )
}

fn is_valid_base64(data: &str) -> bool {
    !data.is_empty()
        && data.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'+' | b'/' | b'=')
                || b.is_ascii_whitespace()
        })
}

fn is_valid_dasharray(dash: &str) -> bool {
    !dash.trim().is_empty()
        && dash
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b',') || b.is_ascii_whitespace())
}

/// 單頁顯示列表 → 完整 SVG 字串（座標單位即 pt，viewBox 與頁面同尺寸）。
pub fn page_to_svg(dl: &PageDisplayList) -> String {
    let mut s = String::new();
    let _ = write!(
        s,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}pt\" height=\"{h:.0}pt\" \
viewBox=\"0 0 {w:.0} {h:.0}\">\n<rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>\n",
        w = dl.width_pt,
        h = dl.height_pt
    );
    for item in &dl.items {
        match item {
            DrawItem::Text {
                x,
                y,
                size_pt,
                flags,
                color_argb,
                family,
                underline,
                text,
            } => {
                // baseline = y + 字級：讓 y 語義接近「行頂」，與 display list 座標系一致。
                let baseline = y + size_pt;
                let a = (*color_argb >> 24) & 0xFF;
                let r = (*color_argb >> 16) & 0xFF;
                let g = (*color_argb >> 8) & 0xFF;
                let b = *color_argb & 0xFF;
                if flags & FLAG_DIR_VERT270 != 0 {
                    // E2b：直排旋轉 270 度（btlr，由下而上）。基線設於右邊界 x + size_pt，逆時針旋轉 90 度（ADT109119）。
                    let base_x = x + size_pt;
                    let base_y = *y;
                    let _ = write!(
                        s,
                        "<text x=\"{base_x:.1}\" y=\"{base_y:.1}\" font-size=\"{size_pt:.1}\" fill=\"#{r:02x}{g:02x}{b:02x}\" transform=\"rotate(-90 {base_x:.1} {base_y:.1})\"",
                    );
                } else if flags & FLAG_DIR_VERT != 0 {
                    // E2b：直排旋轉 90 度（tbrl，由上而下）。以起點順時針旋轉 90 度（ADT109119）。
                    let base_x = *x;
                    let base_y = *y;
                    let _ = write!(
                        s,
                        "<text x=\"{base_x:.1}\" y=\"{base_y:.1}\" font-size=\"{size_pt:.1}\" fill=\"#{r:02x}{g:02x}{b:02x}\" transform=\"rotate(90 {base_x:.1} {base_y:.1})\"",
                    );
                } else {
                    // E2b：FLAG_DIR_EAVERT（逐字直排）不在此處發任何自報屬性。度量閘門只准讀**真實幾何**
                    // （旋轉 transform 或逐字座標推進），自報屬性會讓「旗標報直排、像素畫橫排」從屬性通道
                    // 再次分家，且該屬性不參與繪製、屬污染出貨產物的度量專用 token（ADT109119）。
                    let _ = write!(
                        s,
                        "<text x=\"{x:.1}\" y=\"{:.1}\" font-size=\"{size_pt:.1}\" fill=\"#{r:02x}{g:02x}{b:02x}\"",
                        y + size_pt
                    );
                }
                if a < 255 {
                    let _ = write!(s, " fill-opacity=\"{:.3}\"", a as f64 / 255.0);
                }
                // 文件宣告了字型族才寫屬性；`None` 時輸出與舊版逐位元組相同。
                if let Some(family) = family {
                    s.push_str(" font-family=\"");
                    esc(family, &mut s);
                    s.push('"');
                }
                if flags & FLAG_BOLD != 0 {
                    s.push_str(" font-weight=\"bold\"");
                }
                if flags & FLAG_ITALIC != 0 {
                    s.push_str(" font-style=\"italic\"");
                }
                // E-2：形態底線走幾何 `<path>`（本渲染器哲學：座標全來自
                // layout，繪製不依賴渲染器對 text-decoration 重複值的未定義
                // 行為）。`Single`/未宣告/Raw 回 None＝舊宣告式路徑逐位元組
                // 保持（零位移鐵律）。豎排三口徑不發幾何：底線方向需隨行向
                // 旋轉，屬另卡範圍，維持修前 text-decoration 行為。
                let vertical =
                    flags & (FLAG_DIR_VERT | FLAG_DIR_VERT270 | quire_engine::FLAG_DIR_EAVERT) != 0;
                let geo = if vertical {
                    None
                } else {
                    underline.as_ref().and_then(uline_geom)
                };
                match (
                    flags & FLAG_UNDERLINE != 0 && geo.is_none(),
                    flags & FLAG_STRIKE != 0,
                ) {
                    (true, true) => s.push_str(" text-decoration=\"underline line-through\""),
                    (true, false) => s.push_str(" text-decoration=\"underline\""),
                    (false, true) => s.push_str(" text-decoration=\"line-through\""),
                    (false, false) => {}
                }
                s.push_str(" xml:space=\"preserve\">");
                esc(text, &mut s);
                s.push_str("</text>\n");
                if let Some(kind) = underline.as_ref().filter(|_| geo.is_some()) {
                    // 段寬取排版同尺的 TextMeasurer（分層鐵律：經 quire-engine
                    // re-export 取用，殼層不直接 import quire-layout）。
                    let tw = TextMeasurer::new(*size_pt).text_width(text);
                    emit_underline_paths(&mut s, *x, baseline, *size_pt, tw, *color_argb, kind);
                }
            }
            DrawItem::Rect {
                x,
                y,
                w,
                h,
                fill_argb,
            } => {
                // R34：alpha-0 的矩形在 SVG 仍 hit-testable（透明≠不存在），
                // 會無形中吃掉上層事件的 pointer 命中 ⇒ 填色全透明的 Rect
                // 一律不輸出（發射層 R34 起對表內無填充框根已改「不發 Rect」，
                // 此處是兜底閂：任何其他來源的 alpha-0 矩形同樣不落 SVG）。
                if (*fill_argb >> 24) == 0 {
                    continue;
                }
                let a = ((*fill_argb >> 24) & 0xFF) as f64 / 255.0;
                let r = (fill_argb >> 16) & 0xFF;
                let g = (fill_argb >> 8) & 0xFF;
                let b = fill_argb & 0xFF;
                let _ = writeln!(
                    s,
                    "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" \
fill=\"#{r:02x}{g:02x}{b:02x}\" fill-opacity=\"{a:.3}\"/>"
                );
            }
            DrawItem::Image {
                x,
                y,
                w,
                h,
                mime,
                data_b64,
                alt,
                duotone: _, // K19：data_b64 已是變換後像素（宣告欄僅診斷透傳）。
            } => {
                if !is_allowed_raster_mime(mime) || !is_valid_base64(data_b64) {
                    // 安全護欄：拒絕非白名單 MIME（含 image/svg+xml）或非法 base64，回退灰底佔位框。
                    let _ = writeln!(
                        s,
                        "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"#f0f0f0\" stroke=\"#cccccc\" stroke-width=\"0.5\"/>"
                    );
                    continue;
                }
                // K4c-image：真像素直出（取代同位灰底佔位框）。
                // preserveAspectRatio="none"＝像素拉伸到 extent 框（LO 同款
                // 近似：wp:extent 就是渲染框，不管源圖像素_aspect_）。
                s.push_str("<image ");
                let _ = write!(
                    s,
                    "x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" "
                );
                s.push_str("preserveAspectRatio=\"none\" href=\"data:");
                esc(mime.trim(), &mut s);
                s.push_str(";base64,");
                esc(data_b64, &mut s);
                s.push('"');
                if let Some(a) = alt {
                    s.push_str(" alt=\"");
                    esc(a, &mut s);
                    s.push('"');
                }
                s.push_str("/>\n");
            }
            DrawItem::Rule {
                x1,
                y1,
                x2,
                y2,
                width_pt,
                color_argb,
                dash,
            } => {
                // argb → #rrggbb + fill-opacity（與 Rect 分支同一口徑）。
                let a = ((*color_argb >> 24) & 0xFF) as f64 / 255.0;
                let r = (color_argb >> 16) & 0xFF;
                let g = (color_argb >> 8) & 0xFF;
                let b = color_argb & 0xFF;
                let _ = write!(
                    s,
                    "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" \
stroke=\"#{r:02x}{g:02x}{b:02x}\" stroke-opacity=\"{a:.3}\" stroke-width=\"{width_pt:.2}\""
                );
                if let Some(d) = dash.as_deref().filter(|d| is_valid_dasharray(d)) {
                    s.push_str(" stroke-dasharray=\"");
                    esc(d, &mut s);
                    s.push('"');
                }
                // 線段座標已由 layout 端做半線內收，這裡只 crisp 繪出。
                s.push_str(" shape-rendering=\"crispEdges\"/>\n");
            }
        }
    }
    s.push_str("</svg>\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use quire_engine::Engine;

    const SAMPLE: &[u8] = include_bytes!("../../../fixtures/sample.docx");
    const INLINE_IMG: &[u8] = include_bytes!("../../../fixtures/inline_image.docx");

    /// K4c-image：inline 圖真像素落地 SVG——`<image href="data:image/png;
    /// base64,…">`（PNG magic 前綴 iVBORw0KGgo）、尺寸＝extent（200×100pt）、
    /// preserveAspectRatio="none"（extent 框拉伸口徑）。灰底佔位框退位。
    #[test]
    fn svg_emits_embedded_image_pixels() {
        let engine = Engine::from_docx_bytes(INLINE_IMG).unwrap();
        let svg = page_to_svg(&engine.page_display_list(0).unwrap());
        assert!(svg.contains("<image "), "SVG 應含 <image> 真像素項：{svg}");
        assert!(
            svg.contains("href=\"data:image/png;base64,iVBORw0KGgo"),
            "data URI 帶 PNG magic 像素：{svg}"
        );
        assert!(
            svg.contains("width=\"200.0\" height=\"100.0\""),
            "image 尺寸＝extent 200×100：{svg}"
        );
        assert!(
            svg.contains("preserveAspectRatio=\"none\""),
            "extent 框拉伸口徑：{svg}"
        );
        assert!(
            !svg.contains("fill=\"#f0f0f0\""),
            "真像素處不再發灰底佔位框：{svg}"
        );
    }

    /// t_a1397522 負向臂（K4c 改掛 EMF 檔）：不可渲染格式（EMF 浮水印）仍
    /// 走灰底 Rect（#f0f0f0）＋四邊淺灰 Rule（#cccccc）佔位——誠實近似。
    #[test]
    fn svg_emits_image_placeholder_rect_and_rules() {
        const EMF: &[u8] = include_bytes!("../../../corpus/ooxmlexport/n779834.docx");
        let engine = Engine::from_docx_bytes(EMF).unwrap();
        let mut saw_rect = false;
        let mut saw_rules = false;
        for page in 0..engine.page_count() {
            let svg = page_to_svg(&engine.page_display_list(page).unwrap());
            saw_rect |= svg.contains("fill=\"#f0f0f0\"");
            saw_rules |= svg.split("stroke=\"#cccccc\"").count() - 1 == 4;
            assert!(
                !svg.contains("<image "),
                "EMF 不可渲染 ⇒ 第 {page} 頁不得發 <image>：{svg}"
            );
        }
        assert!(saw_rect, "EMF 浮水印必須維持灰底佔位 Rect");
        assert!(saw_rules, "佔位框四邊各一條 #cccccc Rule");
    }

    #[test]
    fn svg_outputs_red_fill_bold_and_text_decorations_from_fixture() {
        let mut base = Engine::from_docx_bytes(SAMPLE).expect("開啟 sample.docx");
        let xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:r>
        <w:rPr>
          <w:b/>
          <w:color w:val="FF0000"/>
        </w:rPr>
        <w:t>紅字粗體標題</w:t>
      </w:r>
      <w:r>
        <w:rPr>
          <w:u w:val="single"/>
        </w:rPr>
        <w:t>底線段</w:t>
      </w:r>
      <w:r>
        <w:rPr>
          <w:strike/>
        </w:rPr>
        <w:t>刪除線段</w:t>
      </w:r>
    </w:p>
  </w:body>
</w:document>"#
            .as_bytes();
        base.set_part("word/document.xml", xml.to_vec());
        let docx = base.save_docx().unwrap();
        let engine = Engine::from_docx_bytes(&docx).unwrap();
        let dl = engine.page_display_list(0).unwrap();
        let svg = page_to_svg(&dl);
        assert!(
            svg.contains("fill=\"#ff0000\""),
            "SVG 應含紅色 fill：{}",
            svg
        );
        assert!(
            svg.contains("font-weight=\"bold\""),
            "SVG 粗體段應含 font-weight=\"bold\"：{}",
            svg
        );
        assert!(
            svg.contains("text-decoration=\"underline\""),
            "SVG 底線段應含 text-decoration=\"underline\"：{}",
            svg
        );
        assert!(
            svg.contains("text-decoration=\"line-through\""),
            "SVG 刪除線段應含 text-decoration=\"line-through\"：{}",
            svg
        );
    }

    /// (e) XML 轉義涵蓋 `& < > " '`（font-family 屬性值同用此函式）。
    #[test]
    fn svg_escapes_xml_special_characters() {
        let mut out = String::new();
        esc("A&B<C>D\"E'F", &mut out);
        assert_eq!(out, "A&amp;B&lt;C&gt;D&quot;E&apos;F");
    }

    /// (c) 無字型宣告的文件：SVG 完全不寫 font-family。
    #[test]
    fn svg_omits_font_family_without_declaration() {
        let engine = Engine::from_docx_bytes(SAMPLE).expect("開啟 sample.docx");
        let svg = page_to_svg(&engine.page_display_list(0).unwrap());
        assert!(
            !svg.contains("font-family"),
            "無 w:rFonts 宣告時不得輸出 font-family：{svg}"
        );
    }

    /// 字型名含 XML 特殊字元時，font-family 屬性必須完整跳脫且不破壞標籤。
    #[test]
    fn svg_escapes_font_family_attribute() {
        let mut base = Engine::from_docx_bytes(SAMPLE).expect("開啟 sample.docx");
        let xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:r>
        <w:rPr>
          <w:rFonts w:ascii="A&amp;B&lt;C&gt;D&quot;E&apos;F"/>
        </w:rPr>
        <w:t>特殊字元字型名</w:t>
      </w:r>
    </w:p>
  </w:body>
</w:document>"#;
        base.set_part("word/document.xml", xml.as_bytes().to_vec());
        let docx = base.save_docx().expect("存回 docx 失敗");
        let engine = Engine::from_docx_bytes(&docx).expect("開啟測試 docx 失敗");
        let svg = page_to_svg(&engine.page_display_list(0).unwrap());
        assert!(
            svg.contains("font-family=\"A&amp;B&lt;C&gt;D&quot;E&apos;F\""),
            "font-family 屬性值必須跳脫 &<>\"'：{svg}"
        );
    }

    /// 有字型宣告的文件：`<text>` 寫出 font-family 屬性。
    #[test]
    fn svg_emits_font_family_from_declaration() {
        let engine = Engine::from_docx_bytes(INLINE_IMG).expect("開啟 inline_image.docx");
        let svg = page_to_svg(&engine.page_display_list(0).unwrap());
        assert!(
            svg.contains("font-family=\"Calibri\""),
            "docDefaults 宣告 w:ascii=Calibri → SVG 應寫 font-family：{svg}"
        );
    }

    /// R34 兜底閂：alpha-0（全透明）Rect 一律不落 SVG——SVG 的透明 fill 仍
    /// hit-testable（透明≠不存在），會無形中吃掉上層 pointer 命中。本測直接
    /// 構造顯示列表餵 `page_to_svg`（不依賴特定 corpus 檔的發射態）。
    #[test]
    fn svg_skips_fully_transparent_rects() {
        let dl = PageDisplayList {
            page: 0,
            width_pt: 400.0,
            height_pt: 300.0,
            items: vec![
                DrawItem::Rect {
                    x: 10.0,
                    y: 10.0,
                    w: 100.0,
                    h: 50.0,
                    fill_argb: 0x0000_0000, // alpha=0：幽靈矩形
                },
                DrawItem::Rect {
                    x: 20.0,
                    y: 20.0,
                    w: 60.0,
                    h: 30.0,
                    fill_argb: 0x0111_2233, // alpha=1：仍算可見，照常輸出
                },
                DrawItem::Rect {
                    x: 30.0,
                    y: 30.0,
                    w: 40.0,
                    h: 20.0,
                    fill_argb: 0xFF44_72C4, // 不透明：照常輸出
                },
            ],
        };
        let svg = page_to_svg(&dl);
        let n = svg.matches("<rect ").count();
        // 頁背景白底 1 個＋可見 Rect 2 個＝3；alpha-0 幽靈被跳過。
        assert_eq!(
            n, 3,
            "alpha-0 Rect 不得輸出（SVG 透明 rect 仍 hit-testable）：{svg}"
        );
        assert!(
            !svg.contains("fill-opacity=\"0.000\""),
            "不得殘留 fill-opacity=0.000 的矩形：{svg}"
        );
        assert!(svg.contains("#4472c4"), "不透明 Rect 照常輸出：{svg}");
        assert!(
            svg.contains("#112233"),
            "alpha=1 的可見 Rect 照常輸出：{svg}"
        );
    }
}
