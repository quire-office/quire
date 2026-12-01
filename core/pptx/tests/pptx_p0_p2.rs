//! P0–P2 整合考卷：PPTX 無損往返、真實頁序 `p:sldIdLst`、非 PPTX 拒絕（H1）、
//! 深巢狀群組防 DoS（C1）、XML 實體保留（H3）、DrawingML 主題色與修飾子（H4/H6）、
//! `p:style`/`p:bgRef`（H5）、分層佔位符繼承（H7）、表格／圖表分類（H8）、
//! 群組複合仿射變換（H2/M9），以及真實語料逐檔真值預言機驗證。

use std::path::Path;

use quick_xml::events::{BytesRef, Event};
use quire_pptx::{
    AutofitMode, Fill, NodeKind, PptxError, PresentationPackage, SceneNode, SlideScene,
    MAX_GROUP_DEPTH, SLIDE_SCENE_SCHEMA_VERSION,
};

fn make_store_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if (c & 1) != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    let mut locals = Vec::new();
    let mut centrals = Vec::new();
    for &(name, data) in entries {
        let off = locals.len() as u32;
        let nb = name.as_bytes();
        let crc = crc32(data);
        let sz = data.len() as u32;
        locals.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        locals.extend_from_slice(&20u16.to_le_bytes());
        locals.extend_from_slice(&0u16.to_le_bytes());
        locals.extend_from_slice(&0u16.to_le_bytes());
        locals.extend_from_slice(&0u16.to_le_bytes());
        locals.extend_from_slice(&0u16.to_le_bytes());
        locals.extend_from_slice(&crc.to_le_bytes());
        locals.extend_from_slice(&sz.to_le_bytes());
        locals.extend_from_slice(&sz.to_le_bytes());
        locals.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        locals.extend_from_slice(&0u16.to_le_bytes());
        locals.extend_from_slice(nb);
        locals.extend_from_slice(data);

        centrals.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        centrals.extend_from_slice(&20u16.to_le_bytes());
        centrals.extend_from_slice(&20u16.to_le_bytes());
        centrals.extend_from_slice(&0u16.to_le_bytes());
        centrals.extend_from_slice(&0u16.to_le_bytes());
        centrals.extend_from_slice(&0u16.to_le_bytes());
        centrals.extend_from_slice(&0u16.to_le_bytes());
        centrals.extend_from_slice(&crc.to_le_bytes());
        centrals.extend_from_slice(&sz.to_le_bytes());
        centrals.extend_from_slice(&sz.to_le_bytes());
        centrals.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        centrals.extend_from_slice(&0u16.to_le_bytes());
        centrals.extend_from_slice(&0u16.to_le_bytes());
        centrals.extend_from_slice(&0u16.to_le_bytes());
        centrals.extend_from_slice(&0u16.to_le_bytes());
        centrals.extend_from_slice(&0u32.to_le_bytes());
        centrals.extend_from_slice(&off.to_le_bytes());
        centrals.extend_from_slice(nb);
    }
    let cd_off = locals.len() as u32;
    let cd_sz = centrals.len() as u32;
    let n = entries.len() as u16;
    let mut out = locals;
    out.extend_from_slice(&centrals);
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(&cd_sz.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// 最小單頁 PPTX 建構器（方便構造各種針對性紅燈考卷）。
fn build_single_slide_pptx(
    slide_xml: &str,
    slide_rels_xml: Option<&str>,
    theme_xml: Option<&str>,
    master_xml: Option<&str>,
    layout_xml: Option<&str>,
) -> Vec<u8> {
    let default_theme = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="QuireTheme">
  <a:themeElements>
    <a:clrScheme name="Quire">
      <a:dk1><a:srgbClr val="111827"/></a:dk1>
      <a:lt1><a:srgbClr val="F1F5F9"/></a:lt1>
      <a:dk2><a:srgbClr val="1F497D"/></a:dk2>
      <a:lt2><a:srgbClr val="EEECE1"/></a:lt2>
      <a:accent1><a:srgbClr val="4F81BD"/></a:accent1>
      <a:accent2><a:srgbClr val="C43E1C"/></a:accent2>
      <a:accent3><a:srgbClr val="9BBB59"/></a:accent3>
      <a:accent4><a:srgbClr val="8064A2"/></a:accent4>
      <a:accent5><a:srgbClr val="4BACC6"/></a:accent5>
      <a:accent6><a:srgbClr val="F79646"/></a:accent6>
      <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
      <a:folHlink><a:srgbClr val="800080"/></a:folHlink>
    </a:clrScheme>
    <a:fontScheme name="QuireFonts">
      <a:majorFont><a:latin typeface="IBM Plex Sans"/><a:ea typeface="Noto Sans TC"/></a:majorFont>
      <a:minorFont><a:latin typeface="IBM Plex Sans"/><a:ea typeface="Noto Sans TC"/></a:minorFont>
    </a:fontScheme>
    <a:fmtScheme name="QuireFmt">
      <a:fillStyleLst>
        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
        <a:gradFill><a:gsLst><a:gs pos="0"><a:schemeClr val="phClr"><a:tint val="50000"/></a:schemeClr></a:gs></a:gsLst></a:gradFill>
        <a:gradFill><a:gsLst><a:gs pos="0"><a:schemeClr val="phClr"><a:tint val="100000"/><a:shade val="100000"/><a:satMod val="130000"/></a:schemeClr></a:gs></a:gsLst></a:gradFill>
      </a:fillStyleLst>
      <a:lnStyleLst>
        <a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"><a:shade val="95000"/></a:schemeClr></a:solidFill></a:ln>
      </a:lnStyleLst>
      <a:bgFillStyleLst>
        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
      </a:bgFillStyleLst>
    </a:fmtScheme>
  </a:themeElements>
</a:theme>"#;

    let default_master = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg>
    <p:spTree/>
  </p:cSld>
  <p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>
</p:sldMaster>"#;

    let default_layout = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree/></p:cSld>
</p:sldLayout>"#;

    let default_slide_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
</Relationships>"#;

    let entries: Vec<(&str, &[u8])> = vec![
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
</Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
</Relationships>"#,
        ),
        (
            "ppt/presentation.xml",
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst>
  <p:sldSz cx="12192000" cy="6858000"/>
</p:presentation>"#,
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
</Relationships>"#,
        ),
        ("ppt/theme/theme1.xml", theme_xml.unwrap_or(default_theme).as_bytes()),
        (
            "ppt/slideMasters/slideMaster1.xml",
            master_xml.unwrap_or(default_master).as_bytes(),
        ),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/>
</Relationships>"#,
        ),
        (
            "ppt/slideLayouts/slideLayout1.xml",
            layout_xml.unwrap_or(default_layout).as_bytes(),
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>
</Relationships>"#,
        ),
        ("ppt/slides/slide1.xml", slide_xml.as_bytes()),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            slide_rels_xml.unwrap_or(default_slide_rels).as_bytes(),
        ),
    ];
    make_store_zip(&entries)
}

fn build_synthetic_pptx() -> Vec<u8> {
    let entries: Vec<(&str, &str)> = vec![
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
</Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
</Relationships>"#,
        ),
        // 刻意讓 slide2 排在 slide1 之前，並把第一條屬性序反置（r:id 在 id 之前）以鎖 H9
        (
            "ppt/presentation.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId r:id="rId2" id="256"/>
    <p:sldId id="257" r:id="rId1"/>
  </p:sldIdLst>
  <p:sldSz cx="12192000" cy="6858000"/>
</p:presentation>"#,
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
</Relationships>"#,
        ),
        // 刻意將 lt1 設為非白色 F1F5F9（避免被預設白色退回遮罩），且 accent1=00FF00、accent2=C43E1C
        (
            "ppt/theme/theme1.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="QuireTheme">
  <a:themeElements>
    <a:clrScheme name="Quire">
      <a:dk1><a:srgbClr val="111827"/></a:dk1>
      <a:lt1><a:srgbClr val="F1F5F9"/></a:lt1>
      <a:accent1><a:srgbClr val="00FF00"/></a:accent1>
      <a:accent2><a:srgbClr val="C43E1C"/></a:accent2>
      <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
    </a:clrScheme>
    <a:fontScheme name="QuireFonts">
      <a:majorFont><a:latin typeface="IBM Plex Sans"/></a:majorFont>
      <a:minorFont><a:latin typeface="Noto Sans TC"/></a:minorFont>
    </a:fontScheme>
  </a:themeElements>
</a:theme>"#,
        ),
        // Master 有 title idx=0（舊座標 y=90pt）與 dt idx=2（底部日期），且 clrMap 做非恆等映射 accent1→accent2
        (
            "ppt/slideMasters/slideMaster1.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Master Title"/><p:nvPr><p:ph type="title" idx="0"/></p:nvPr></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="635000" y="1143000"/><a:ext cx="10922000" cy="1143000"/></a:xfrm></p:spPr>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="3" name="Master Body"/><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="635000" y="2000000"/><a:ext cx="10000000" cy="3000000"/></a:xfrm></p:spPr>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="4" name="Master Date"/><p:nvPr><p:ph type="dt" idx="2"/></p:nvPr></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="635000" y="6350000"/><a:ext cx="2000000" cy="300000"/></a:xfrm></p:spPr>
      </p:sp>
    </p:spTree>
  </p:cSld>
  <p:clrMap bg1="lt1" tx1="dk1" accent1="accent2" hlink="hlink"/>
</p:sldMaster>"#,
        ),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/>
</Relationships>"#,
        ),
        // Layout 只以 type="title"（不寫 idx）覆寫 y=30pt（鎖 H7：不可回讀 Master idx=0 的 y=90pt）
        (
            "ppt/slideLayouts/slideLayout1.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Title Placeholder"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="635000" y="381000"/><a:ext cx="10922000" cy="1143000"/></a:xfrm></p:spPr>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sldLayout>"#,
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>
</Relationships>"#,
        ),
        // slide2 是第 0 頁：含繼承佔位符（type="title" idx="0" 無自有 xfrm）、非恆等主題色、群組仿射變換與 cxnSp
        (
            "ppt/slides/slide2.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld>
    <p:bg><p:bgPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill></p:bgPr></p:bg>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="10" name="主標題"/><p:nvPr><p:ph type="title" idx="0"/></p:nvPr></p:nvSpPr>
        <p:spPr><a:solidFill><a:schemeClr val="accent1"/></a:solidFill><a:ln><a:noFill/></a:ln></p:spPr>
        <p:txBody>
          <a:bodyPr><a:normAutofit fontScale="90000"/></a:bodyPr>
          <a:p><a:r><a:rPr sz="3200" b="1"/><a:t>Quire 簡報第一頁</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
      <p:grpSp>
        <p:nvGrpSpPr><p:cNvPr id="20" name="群組1"/></p:nvGrpSpPr>
        <p:grpSpPr>
          <a:xfrm>
            <a:off x="1270000" y="2540000"/><a:ext cx="2540000" cy="1270000"/>
            <a:chOff x="0" y="0"/><a:chExt cx="1270000" cy="635000"/>
          </a:xfrm>
        </p:grpSpPr>
        <p:sp>
          <p:nvSpPr><p:cNvPr id="21" name="子框"/></p:nvSpPr>
          <p:spPr><a:xfrm><a:off x="127000" y="127000"/><a:ext cx="635000" cy="254000"/></a:xfrm><a:prstGeom prst="roundRect"/></p:spPr>
          <p:txBody><a:p><a:r><a:t>縮放兩倍</a:t></a:r></a:p></p:txBody>
        </p:sp>
        <p:cxnSp>
          <p:nvCxnSpPr><p:cNvPr id="22" name="群組連接線"/></p:nvCxnSpPr>
          <p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="127000" cy="127000"/></a:xfrm><a:ln w="12700"><a:solidFill><a:srgbClr val="112233"/></a:solidFill></a:ln></p:spPr>
        </p:cxnSp>
      </p:grpSp>
      <p:pic>
        <p:nvPicPr><p:cNvPr id="30" name="圖示"/></p:nvPicPr>
        <p:blipFill><a:blip r:embed="rId2"/></p:blipFill>
        <p:spPr><a:xfrm><a:off x="5080000" y="2540000"/><a:ext cx="1270000" cy="1270000"/></a:xfrm></p:spPr>
      </p:pic>
    </p:spTree>
  </p:cSld>
</p:sld>"#,
        ),
        (
            "ppt/slides/_rels/slide2.xml.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/img1.png"/>
</Relationships>"#,
        ),
        (
            "ppt/slides/slide1.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp>
      <p:nvSpPr><p:cNvPr id="40" name="第二頁文字"/></p:nvSpPr>
      <p:spPr><a:xfrm><a:off x="635000" y="635000"/><a:ext cx="5080000" cy="1270000"/></a:xfrm></p:spPr>
      <p:txBody><a:p><a:r><a:t>第二頁內容</a:t></a:r></a:p></p:txBody>
    </p:sp>
  </p:spTree></p:cSld>
</p:sld>"#,
        ),
        ("ppt/media/img1.png", "PNG_PLACEHOLDER"),
    ];

    let pairs: Vec<(&str, &[u8])> = entries.iter().map(|(n, s)| (*n, s.as_bytes())).collect();
    make_store_zip(&pairs)
}

/// 遞迴統計場景節點內全部萃取文字字元數（含 `text_body`、表格 `table.rows` 與群組 `children`）。
fn count_scene_chars(nodes: &[SceneNode]) -> usize {
    let count_tb = |tb: &quire_pptx::TextBody| -> usize {
        tb.paragraphs
            .iter()
            .flat_map(|p| p.runs.iter())
            .map(|r| r.text.chars().filter(|&c| c != '\n').count())
            .sum()
    };
    nodes
        .iter()
        .map(|n| {
            let own = n.text_body.as_ref().map_or(0, count_tb);
            let tbl: usize = n.table.as_ref().map_or(0, |t| {
                t.rows
                    .iter()
                    .flat_map(|r| r.iter())
                    .map(|c| count_tb(&c.text_body))
                    .sum()
            });
            own + tbl + count_scene_chars(&n.children)
        })
        .sum()
}

/// 獨立 XML `<a:t>` 真值預言機：直接掃描投影片 XML 的 `<a:t>` 總字元數（跳過 `mc:AlternateContent`）。
fn count_slide_xml_t_chars(xml: &[u8]) -> usize {
    fn decode_ref(r: &BytesRef<'_>) -> Option<String> {
        if r.is_char_ref() {
            if let Ok(Some(ch)) = r.resolve_char_ref() {
                return Some(ch.to_string());
            }
        }
        let name = r.decode().ok()?;
        if let Some(s) = quick_xml::escape::resolve_predefined_entity(&name) {
            return Some(s.to_string());
        }
        quick_xml::escape::unescape(&format!("&{name};"))
            .ok()
            .map(|s| s.into_owned())
    }

    let text = String::from_utf8_lossy(xml);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut in_t = false;
    let mut skip_ac = 0usize;
    let mut count = 0usize;
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) => match e.local_name().as_ref() {
                b"AlternateContent" => skip_ac += 1,
                b"t" if skip_ac == 0 => in_t = true,
                _ => {}
            },
            Event::End(e) => match e.local_name().as_ref() {
                b"AlternateContent" => skip_ac = skip_ac.saturating_sub(1),
                b"t" => in_t = false,
                _ => {}
            },
            Event::Text(t) if in_t && skip_ac == 0 => {
                if let Ok(s) = t.decode() {
                    count += s.chars().count();
                }
            }
            Event::GeneralRef(g) if in_t && skip_ac == 0 => {
                if let Some(s) = decode_ref(&g) {
                    count += s.chars().count();
                }
            }
            Event::CData(c) if in_t && skip_ac == 0 => {
                count += String::from_utf8_lossy(c.as_ref()).chars().count();
            }
            _ => {}
        }
    }
    count
}

fn assert_all_transforms_finite(nodes: &[SceneNode], ctx: &str) {
    for n in nodes {
        let t = n.transform;
        assert!(
            t.x_pt.is_finite()
                && t.y_pt.is_finite()
                && t.w_pt.is_finite()
                && t.h_pt.is_finite()
                && t.rotation_deg.is_finite(),
            "{ctx} 節點「{}」含非有限座標：{t:?}",
            n.name
        );
        assert_all_transforms_finite(&n.children, ctx);
    }
}

#[test]
fn pptx_lossless_roundtrip_slide_order_inheritance_and_group_affine() {
    let raw = build_synthetic_pptx();
    let pkg = PresentationPackage::from_bytes(&raw).expect("解析合成 PPTX 失敗");

    // 1. 無損往返：未修改位元組完全一致（同時驗摘要與直接 slice 比對）
    assert!(pkg.is_byte_identical().expect("save_bytes 失敗"));
    assert!(pkg.is_byte_identical_to(&raw).expect("save_bytes 失敗"));

    // 2. 頁數、16:9 尺寸、真實頁序與反置屬性序的 slide_id=256（鎖 H9）
    assert_eq!(pkg.slide_count(), 2);
    let (w, h) = pkg.slide_size_pt();
    assert!((w - 960.0).abs() < 0.01 && (h - 540.0).abs() < 0.01);
    assert_eq!(
        pkg.slide_parts()[0].slide_id,
        256,
        "r:id 在 id 之前時仍須正確讀出 slide_id=256"
    );
    assert_eq!(pkg.slide_parts()[0].part_path, "ppt/slides/slide2.xml");
    assert_eq!(pkg.slide_parts()[1].part_path, "ppt/slides/slide1.xml");

    // 3. SlideScene v1 投影驗證：背景必須是非白 F1F5F9（防白底預設退回假綠）
    let sc0 = pkg.slide_scene(0).expect("投影第 0 頁失敗");
    assert_eq!(sc0.schema_version, SLIDE_SCENE_SCHEMA_VERSION);
    assert_eq!(sc0.background, Fill::Solid { argb: 0xFFF1_F5F9 });
    assert_eq!(sc0.nodes.len(), 3);

    // 佔位符分層繼承（鎖 H7：Layout y=30pt 勝過 Master idx=0 y=90pt）＋非恆等 clrMap（accent1→accent2=#C43E1C）
    let title = &sc0.nodes[0];
    assert!((title.transform.x_pt - 50.0).abs() < 0.1);
    assert!(
        (title.transform.y_pt - 30.0).abs() < 0.1,
        "必須繼承 Layout 覆寫的 y=30pt 而非 Master 舊值 90pt"
    );
    assert!((title.transform.w_pt - 860.0).abs() < 0.1);
    assert!((title.transform.h_pt - 90.0).abs() < 0.1);
    assert_eq!(title.fill, Fill::Solid { argb: 0xFFC4_3E1C });
    assert_eq!(
        title.stroke, None,
        "<a:ln><a:noFill/></a:ln> 不得產出預設黑框"
    );
    let tb = title.text_body.as_ref().unwrap();
    assert_eq!(
        tb.autofit,
        AutofitMode::Normal {
            font_scale_permille: Some(90000)
        }
    );
    assert_eq!(tb.paragraphs[0].runs[0].text, "Quire 簡報第一頁");
    assert_eq!(tb.paragraphs[0].runs[0].size_pt, Some(32.0));
    assert!(tb.paragraphs[0].runs[0].bold);

    // 群組仿射縮放（2x）＋ H2 檢查：群組自身 id/name 不被子框／子連接線覆寫，且 cxnSp 被正確收錄
    let grp = &sc0.nodes[1];
    assert_eq!(grp.kind, NodeKind::Group);
    assert_eq!(grp.id, 20, "群組 id 不得被子元件 cNvPr 覆寫");
    assert_eq!(grp.name, "群組1", "群組 name 不得被子元件 cNvPr 覆寫");
    assert_eq!(grp.children.len(), 2, "群組內 sp 與 cxnSp 皆須保留");
    let child = &grp.children[0];
    assert!((child.transform.x_pt - 120.0).abs() < 0.1);
    assert!((child.transform.y_pt - 220.0).abs() < 0.1);
    assert!((child.transform.w_pt - 100.0).abs() < 0.1);
    assert!((child.transform.h_pt - 40.0).abs() < 0.1);
    assert_eq!(
        child.text_body.as_ref().unwrap().paragraphs[0].runs[0].text,
        "縮放兩倍"
    );
    let cxn = &grp.children[1];
    assert_eq!(cxn.name, "群組連接線");
    assert_eq!(cxn.stroke.as_ref().unwrap().color_argb, 0xFF11_2233);

    // 圖片關係解析（../media/img1.png → ppt/media/img1.png）
    let pic = &sc0.nodes[2];
    assert_eq!(pic.kind, NodeKind::Picture);
    assert_eq!(pic.image_part.as_deref(), Some("ppt/media/img1.png"));

    // 第 1 頁亦須正常投影
    let sc1 = pkg.slide_scene(1).expect("投影第 1 頁失敗");
    assert_eq!(count_scene_chars(&sc1.nodes), 5);

    // JSON 序列化往返驗證
    let json = pkg.slide_scene_json(0).expect("JSON 序列化失敗");
    assert!(json.contains("\"schema_version\":1"));
    let decoded: SlideScene = serde_json::from_str(&json).expect("SlideScene JSON 反序列化失敗");
    assert_eq!(decoded, sc0);
}

#[test]
fn pptx_rejects_corrupt_encrypted_and_non_pptx_archives_h1() {
    // 1. 非 ZIP
    assert!(PresentationPackage::from_bytes(b"not a zip").is_err());

    // 2. OLE2/CFB 密碼加密封裝必須報 Encrypted
    let mut ole = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    ole.extend_from_slice(&[0u8; 64]);
    assert!(matches!(
        PresentationPackage::from_bytes(&ole),
        Err(PptxError::Encrypted)
    ));

    // 3. 一般非 OPC ZIP
    let empty_zip = make_store_zip(&[("hello.txt", b"hi")]);
    assert!(matches!(
        PresentationPackage::from_bytes(&empty_zip),
        Err(PptxError::NotPresentation(_))
    ));

    // 4. H1：合成最小 DOCX（同樣走 /officeDocument）必須被拒回 NotPresentation
    let fake_docx = make_store_zip(&[
        (
            "[Content_Types].xml",
            br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
              <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
            </Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
              <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
            </Relationships>"#,
        ),
        (
            "word/document.xml",
            br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body/></w:document>"#,
        ),
    ]);
    assert!(
        matches!(
            PresentationPackage::from_bytes(&fake_docx),
            Err(PptxError::NotPresentation(_))
        ),
        "DOCX 不得假成功開啟為 PPTX"
    );

    // 5. H1：合成最小 XLSX 必須被拒回 NotPresentation
    let fake_xlsx = make_store_zip(&[
        (
            "[Content_Types].xml",
            br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
              <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
            </Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
              <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
            </Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
        ),
    ]);
    assert!(
        matches!(
            PresentationPackage::from_bytes(&fake_xlsx),
            Err(PptxError::NotPresentation(_))
        ),
        "XLSX 不得假成功開啟為 PPTX"
    );

    // 6. H1：即使偽造 [Content_Types].xml 含 presentationml，但主檔根標籤不是 <p:presentation> 亦須拒
    let spoofed_root = make_store_zip(&[
        (
            "[Content_Types].xml",
            br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
              <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
            </Types>"#,
        ),
        (
            "ppt/presentation.xml",
            br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#,
        ),
    ]);
    assert!(matches!(
        PresentationPackage::from_bytes(&spoofed_root),
        Err(PptxError::NotPresentation(_))
    ));

    // 7. 實檔驗收：若倉庫內有真實 corpus DOCX/XLSX，一律必須被拒
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();
    for dir_rel in ["corpus/ooxmlexport", "corpus-xlsx/lo"] {
        let dir = repo_root.join(dir_rel);
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for ent in rd.flatten().take(3) {
                let p = ent.path();
                if matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("docx" | "xlsx")
                ) {
                    let bytes = std::fs::read(&p).expect("讀取真實非 PPTX 檔失敗");
                    assert!(
                        matches!(
                            PresentationPackage::from_bytes(&bytes),
                            Err(PptxError::NotPresentation(_))
                        ),
                        "真實非 PPTX 檔 {} 必須被誠實拒絕",
                        p.display()
                    );
                }
            }
        }
    }
}

/// C1 紅燈考卷：4000 層巢狀 `<p:grpSp>` 必須誠實回 `GroupDepthExceeded`，絕不得堆疊溢位或靜默截斷。
#[test]
fn pptx_rejects_deeply_nested_groups_without_stack_overflow_c1() {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>"#,
    );
    for i in 0..4000 {
        xml.push_str(&format!(
            r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="{i}" name="G{i}"/></p:nvGrpSpPr><p:grpSpPr/>"#
        ));
    }
    for _ in 0..4000 {
        xml.push_str("</p:grpSp>");
    }
    xml.push_str("</p:spTree></p:cSld></p:sld>");

    let raw = build_single_slide_pptx(&xml, None, None, None, None);
    let pkg = PresentationPackage::from_bytes(&raw).expect("外層封裝仍為合法 PPTX");
    assert!(pkg.is_byte_identical().expect("無損往返失敗"));
    let err = pkg
        .slide_scene(0)
        .expect_err("4000 層巢狀群組必須回 GroupDepthExceeded");
    assert!(
        matches!(
            err,
            PptxError::GroupDepthExceeded {
                limit
            } if limit == MAX_GROUP_DEPTH
        ),
        "預期 GroupDepthExceeded({MAX_GROUP_DEPTH})，實得：{err:?}"
    );
}

/// H3 紅燈考卷：60 字元含 18 個 XML 實體（`&amp;`/`&lt;`/`&gt;`/`&quot;`/`&apos;`/`&#x4E2D;`/`&#65;`）與 CDATA 必須完整保留。
#[test]
fn pptx_preserves_xml_entities_and_cdata_losslessly_h3() {
    // 共 60 字元，其中 18 個來自 XML 實體：
    // "預算 & 風險 <2026> \"A'B\" 中A & < > \" ' & < > \" ' & < > 完畢"
    let expected = "預算 & 風險 <2026> \"A'B\" 中A & < > \" ' & < > \" ' & < > 完畢";
    // 補齊至精確 60 字元（含 18 個實體字元）
    let expected_60 = format!("{expected}12345678");
    assert_eq!(expected_60.chars().count(), 60);

    let slide_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp>
      <p:nvSpPr><p:cNvPr id="2" name="R&amp;D &lt;標題&gt;"/></p:nvSpPr>
      <p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="635000"/></a:xfrm></p:spPr>
      <p:txBody>
        <a:p><a:r><a:t>預算 &amp; 風險 &lt;2026&gt; &quot;A&apos;B&quot; &#x4E2D;&#65; &amp; &lt; &gt; &quot; &apos; &amp; &lt; &gt; &quot; &apos; &amp; &lt; &gt; <![CDATA[完畢12345678]]></a:t></a:r></a:p>
      </p:txBody>
    </p:sp>
  </p:spTree></p:cSld>
</p:sld>"#;

    let raw = build_single_slide_pptx(slide_xml, None, None, None, None);
    let pkg = PresentationPackage::from_bytes(&raw).expect("解析實體 PPTX 失敗");
    assert!(pkg.is_byte_identical().expect("無損往返失敗"));
    let sc = pkg.slide_scene(0).expect("投影失敗");
    let node = &sc.nodes[0];
    assert_eq!(node.name, "R&D <標題>", "屬性值 XML 實體亦須還原");
    let got = &node.text_body.as_ref().unwrap().paragraphs[0].runs[0].text;
    assert_eq!(
        got, &expected_60,
        "60 字元（含 18 個實體字元）不得遺失任何字元"
    );
    assert_eq!(got.chars().count(), 60);
}

/// H4 + H5 + H6 紅燈考卷：DrawingML `hlink`/`tx1` 翻轉、`p:style` `fillRef`/`lnRef`、`p:bgRef`、色彩修飾子與診斷。
#[test]
fn pptx_resolves_drawingml_scheme_colors_style_refs_bgref_and_color_mods_h4_h5_h6() {
    let slide_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="樣式形狀"/></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="635000"/></a:xfrm></p:spPr>
        <p:style>
          <a:lnRef idx="1"><a:schemeClr val="accent1"/></a:lnRef>
          <a:fillRef idx="3"><a:schemeClr val="accent1"/></a:fillRef>
        </p:style>
        <p:txBody>
          <a:p>
            <a:r>
              <a:rPr><a:solidFill><a:schemeClr val="hlink"/></a:solidFill></a:rPr>
              <a:t>顯式超連結色</a:t>
            </a:r>
            <a:r>
              <a:rPr i="1"><a:hlinkClick r:id="rId2"/></a:rPr>
              <a:t>隱式超連結色</a:t>
            </a:r>
            <a:r>
              <a:rPr><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:rPr>
              <a:t>反轉深底白字</a:t>
            </a:r>
          </a:p>
        </p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="3" name="修飾子色塊"/></p:nvSpPr>
        <p:spPr>
          <a:xfrm><a:off x="0" y="635000"/><a:ext cx="1270000" cy="635000"/></a:xfrm>
          <a:solidFill>
            <a:srgbClr val="804020">
              <a:shade val="50000"/>
              <a:alpha val="50000"/>
            </a:srgbClr>
          </a:solidFill>
        </p:spPr>
      </p:sp>
    </p:spTree>
  </p:cSld>
  <p:clrMapOvr>
    <a:overrideClrMapping bg1="dk1" tx1="lt1" bg2="dk2" tx2="lt2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>
  </p:clrMapOvr>
</p:sld>"#;

    let slide_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/x" TargetMode="External"/>
</Relationships>"#;

    let raw = build_single_slide_pptx(slide_xml, Some(slide_rels), None, None, None);
    let pkg = PresentationPackage::from_bytes(&raw).expect("解析失敗");
    assert!(pkg.is_byte_identical().expect("無損往返失敗"));
    let sc = pkg.slide_scene(0).expect("投影失敗");

    // H5 + H4：母片 <p:bgRef idx="1001"> 經 Slide clrMapOvr (bg1=dk1) 解析為深色 #111827（非預設白）
    assert_eq!(sc.background, Fill::Solid { argb: 0xFF11_1827 });

    // H5：p:style fillRef idx=3 解析成非 Fill::None，lnRef idx=1 解析成非 None Stroke，且漸層／satMod 留診斷
    let styled = &sc.nodes[0];
    assert_ne!(
        styled.fill,
        Fill::None,
        "p:style fillRef 不得落成 Fill::None"
    );
    assert!(styled.stroke.is_some(), "p:style lnRef 必須產出有效 Stroke");
    assert!(
        sc.diagnostics.iter().any(|d| d.contains("gradFill")),
        "漸層近似必須留下誠實診斷：{:?}",
        sc.diagnostics
    );
    assert!(
        sc.diagnostics.iter().any(|d| d.contains("satMod")),
        "未實作的 satMod 必須留下誠實診斷：{:?}",
        sc.diagnostics
    );

    // H4：schemeClr val="hlink"、hlinkClick 隱式超連結色、以及 clrMapOvr 把 tx1 映射到 lt1 (#F1F5F9)
    let runs = &styled.text_body.as_ref().unwrap().paragraphs[0].runs;
    assert_eq!(
        runs[0].color_argb,
        Some(0xFF05_63C1),
        "schemeClr val=hlink 必須解出主題 hlink 色"
    );
    assert_eq!(
        runs[1].color_argb,
        Some(0xFF05_63C1),
        "hlinkClick 未設色時預設走主題 hlink 色"
    );
    assert_eq!(runs[1].hyperlink.as_deref(), Some("https://example.com/x"));
    assert_eq!(
        runs[2].color_argb,
        Some(0xFFF1_F5F9),
        "clrMapOvr 把 tx1 映射到 lt1 時必須解出 lt1"
    );

    // H6：srgbClr 804020 套用 shade 50% + alpha 50% → alpha≈0x80, rgb≈402010
    let modded = &sc.nodes[1];
    match modded.fill {
        Fill::Solid { argb } => {
            let a = (argb >> 24) & 0xFF;
            let r = (argb >> 16) & 0xFF;
            let g = (argb >> 8) & 0xFF;
            let b = argb & 0xFF;
            assert!(
                (a as i32 - 128).abs() <= 1,
                "alpha=50% 應接近 128，實得 {a}"
            );
            assert!(
                (r as i32 - 64).abs() <= 1,
                "shade=50% R 應接近 64，實得 {r}"
            );
            assert!(
                (g as i32 - 32).abs() <= 1,
                "shade=50% G 應接近 32，實得 {g}"
            );
            assert!(
                (b as i32 - 16).abs() <= 1,
                "shade=50% B 應接近 16，實得 {b}"
            );
        }
        Fill::None => panic!("修飾子色塊不應為 Fill::None"),
    }
}

/// H8 紅燈考卷：真表格保留行列與合併起點結構；圖表／SmartArt／OLE 誠實分類並附診斷，不再冒充 Table。
#[test]
fn pptx_graphic_frame_classifies_table_chart_smartart_ole_honestly_h8() {
    let slide_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld><p:spTree>
    <p:graphicFrame>
      <p:nvGraphicFramePr><p:cNvPr id="2" name="測試表格"/></p:nvGraphicFramePr>
      <p:xfrm><a:off x="127000" y="254000"/><a:ext cx="2540000" cy="1270000"/></p:xfrm>
      <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table">
        <a:tbl>
          <a:tblGrid><a:gridCol w="1270000"/><a:gridCol w="1270000"/></a:tblGrid>
          <a:tr h="635000">
            <a:tc gridSpan="2"><a:txBody><a:p><a:r><a:t>合併標題</a:t></a:r></a:p></a:txBody></a:tc>
            <a:tc hMerge="1"><a:txBody><a:p/></a:txBody></a:tc>
          </a:tr>
          <a:tr h="635000">
            <a:tc><a:txBody><a:p><a:r><a:t>左下</a:t></a:r></a:p></a:txBody></a:tc>
            <a:tc><a:txBody><a:p><a:r><a:t>右下</a:t></a:r></a:p></a:txBody></a:tc>
          </a:tr>
        </a:tbl>
      </a:graphicData></a:graphic>
    </p:graphicFrame>
    <p:graphicFrame>
      <p:nvGraphicFramePr><p:cNvPr id="3" name="銷售圖表"/></p:nvGraphicFramePr>
      <p:xfrm><a:off x="3000000" y="254000"/><a:ext cx="2540000" cy="1270000"/></p:xfrm>
      <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart">
        <c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rId2"/>
      </a:graphicData></a:graphic>
    </p:graphicFrame>
    <p:graphicFrame>
      <p:nvGraphicFramePr><p:cNvPr id="4" name="組織圖"/></p:nvGraphicFramePr>
      <p:xfrm><a:off x="0" y="2000000"/><a:ext cx="1270000" cy="635000"/></p:xfrm>
      <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram"/></a:graphic>
    </p:graphicFrame>
  </p:spTree></p:cSld>
</p:sld>"#;

    let raw = build_single_slide_pptx(slide_xml, None, None, None, None);
    let pkg = PresentationPackage::from_bytes(&raw).expect("解析失敗");
    let sc = pkg.slide_scene(0).expect("投影失敗");
    assert_eq!(sc.nodes.len(), 3);

    // 表格保留 2×2 結構與 gridSpan/hMerge
    let tbl_node = &sc.nodes[0];
    assert_eq!(tbl_node.kind, NodeKind::Table);
    let td = tbl_node.table.as_ref().expect("表格節點必須帶 TableData");
    assert_eq!(td.col_widths_pt.len(), 2);
    assert_eq!(td.rows.len(), 2);
    assert_eq!(td.rows[0].len(), 2);
    assert_eq!(td.rows[0][0].col_span, 2);
    assert!(td.rows[0][1].h_merge);
    assert_eq!(
        td.rows[0][0].text_body.paragraphs[0].runs[0].text,
        "合併標題"
    );
    assert_eq!(td.rows[1][0].text_body.paragraphs[0].runs[0].text, "左下");
    assert_eq!(td.rows[1][1].text_body.paragraphs[0].runs[0].text, "右下");

    // 圖表與 SmartArt 誠實分類且帶診斷
    assert_eq!(sc.nodes[1].kind, NodeKind::Chart);
    assert_eq!(sc.nodes[2].kind, NodeKind::SmartArt);
    assert!(sc
        .diagnostics
        .iter()
        .any(|d| d.contains("銷售圖表") && d.contains("尚未實作投影")));
    assert!(sc
        .diagnostics
        .iter()
        .any(|d| d.contains("組織圖") && d.contains("尚未實作投影")));
}

/// M9 紅燈考卷：三層巢狀群組（含非平凡偏移＋縮放），最深層葉節點絕對座標必須等於手算複合仿射值。
#[test]
fn pptx_three_level_nested_group_composite_affine_m9() {
    // G1: off=(100,50), ext=(400,200), chOff=(10,20), chExt=(200,100)  => sx1=2, sy1=2
    // G2 (in G1): off=(30,40), ext=(100,50), chOff=(0,0), chExt=(50,50)
    //   => G2 in slide: x = 100 + (30-10)*2 = 140, y = 50 + (40-20)*2 = 90, w = 200, h = 100
    //   => G2 scale to slide: sx2 = 200/50 = 4, sy2 = 100/50 = 2
    // G3 (in G2): off=(5,10), ext=(25,25), chOff=(0,0), chExt=(50,25)
    //   => G3 in slide: x = 140 + 5*4 = 160, y = 90 + 10*2 = 110, w = 100, h = 50
    //   => G3 scale to slide: sx3 = 100/50 = 2, sy3 = 50/25 = 2
    // Leaf (in G3): off=(10,5), ext=(20,10)
    //   => Leaf in slide: x = 160 + 10*2 = 180, y = 110 + 5*2 = 120, w = 40, h = 20
    let e = |pt: i64| pt * 12_700;
    let slide_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:grpSp>
      <p:nvGrpSpPr><p:cNvPr id="201" name="G1"/></p:nvGrpSpPr>
      <p:grpSpPr><a:xfrm>
        <a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/>
        <a:chOff x="{}" y="{}"/><a:chExt cx="{}" cy="{}"/>
      </a:xfrm></p:grpSpPr>
      <p:grpSp>
        <p:nvGrpSpPr><p:cNvPr id="202" name="G2"/></p:nvGrpSpPr>
        <p:grpSpPr><a:xfrm>
          <a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/>
          <a:chOff x="0" y="0"/><a:chExt cx="{}" cy="{}"/>
        </a:xfrm></p:grpSpPr>
        <p:grpSp>
          <p:nvGrpSpPr><p:cNvPr id="203" name="G3"/></p:nvGrpSpPr>
          <p:grpSpPr><a:xfrm>
            <a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/>
            <a:chOff x="0" y="0"/><a:chExt cx="{}" cy="{}"/>
          </a:xfrm></p:grpSpPr>
          <p:sp>
            <p:nvSpPr><p:cNvPr id="301" name="L3leaf"/></p:nvSpPr>
            <p:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm></p:spPr>
            <p:txBody><a:p><a:r><a:t>三層最深</a:t></a:r></a:p></p:txBody>
          </p:sp>
        </p:grpSp>
      </p:grpSp>
    </p:grpSp>
  </p:spTree></p:cSld>
</p:sld>"#,
        e(100),
        e(50),
        e(400),
        e(200),
        e(10),
        e(20),
        e(200),
        e(100),
        e(30),
        e(40),
        e(100),
        e(50),
        e(50),
        e(50),
        e(5),
        e(10),
        e(25),
        e(25),
        e(50),
        e(25),
        e(10),
        e(5),
        e(20),
        e(10),
    );
    let raw = build_single_slide_pptx(&slide_xml, None, None, None, None);
    let pkg = PresentationPackage::from_bytes(&raw).expect("解析三層群組失敗");
    let sc = pkg.slide_scene(0).expect("投影三層群組失敗");
    let leaf = &sc.nodes[0].children[0].children[0].children[0];
    assert_eq!(leaf.name, "L3leaf");
    assert!(
        (leaf.transform.x_pt - 180.0).abs() < 0.01,
        "x 應為 180，實得 {}",
        leaf.transform.x_pt
    );
    assert!(
        (leaf.transform.y_pt - 120.0).abs() < 0.01,
        "y 應為 120，實得 {}",
        leaf.transform.y_pt
    );
    assert!(
        (leaf.transform.w_pt - 40.0).abs() < 0.01,
        "w 應為 40，實得 {}",
        leaf.transform.w_pt
    );
    assert!(
        (leaf.transform.h_pt - 20.0).abs() < 0.01,
        "h 應為 20，實得 {}",
        leaf.transform.h_pt
    );
    // 遞迴文字統計必須抓到最深層 4 字元
    assert_eq!(count_scene_chars(&sc.nodes), 4);
}

/// M4 紅燈考卷：`p:sldSz/@type` 尺寸解析（無 cx/cy 時退回 @type；連 @type 也缺時退回 4:3 並記診斷）。
#[test]
fn pptx_slide_size_type_and_missing_fallback_m4() {
    let make_pres = |sld_sz: &str| {
        make_store_zip(&[
            (
                "[Content_Types].xml",
                br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
                  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
                </Types>"#,
            ),
            (
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">{sld_sz}</p:presentation>"#
                )
                .as_bytes(),
            ),
        ])
    };
    let pkg_4x3 = PresentationPackage::from_bytes(&make_pres(r#"<p:sldSz type="screen4x3"/>"#))
        .expect("screen4x3 應可解析");
    assert_eq!(pkg_4x3.slide_size_pt(), (720.0, 540.0));
    assert!(pkg_4x3.diagnostics().is_empty());

    let pkg_16x9 = PresentationPackage::from_bytes(&make_pres(r#"<p:sldSz type="screen16x9"/>"#))
        .expect("screen16x9 應可解析");
    assert_eq!(pkg_16x9.slide_size_pt(), (960.0, 540.0));

    let pkg_missing = PresentationPackage::from_bytes(&make_pres("")).expect("缺 sldSz 應退回 4:3");
    assert_eq!(pkg_missing.slide_size_pt(), (720.0, 540.0));
    assert!(
        !pkg_missing.diagnostics().is_empty(),
        "缺少 sldSz 必須記錄診斷"
    );
}

/// 真實／對抗 PPTX 語料考卷（環境變數 `QUIRE_GOV_PPTX_DIR` 門控）：
/// - 未設環境變數時誠實印出跳過訊息（不假裝已跑語料）；
/// - 逐檔以獨立 XML `<a:t>` 預言機核對萃取總字元數（含遞迴群組 `children` 與表格 `table.rows`）；
/// - 全數驗證無損往返 `is_byte_identical()`、有限座標與 JSON 往返。
#[test]
fn pptx_real_taiwan_gov_corpus_when_env_set() {
    let Ok(dir) = std::env::var("QUIRE_GOV_PPTX_DIR") else {
        eprintln!("[跳過] 未設定 QUIRE_GOV_PPTX_DIR，略過真實 PPTX 語料考卷");
        return;
    };
    let mut paths: Vec<_> = std::fs::read_dir(Path::new(&dir))
        .expect("讀取 QUIRE_GOV_PPTX_DIR 失敗")
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("pptx"))
        .collect();
    paths.sort();

    let mut tested = 0usize;
    for path in paths {
        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let bytes = std::fs::read(&path).expect("讀取 PPTX 失敗");
        let pkg = PresentationPackage::from_bytes(&bytes)
            .unwrap_or_else(|e| panic!("解析 {} 失敗: {e}", path.display()));

        // 無損回退鎖（所有語料必須逐位元組一致）
        assert!(
            pkg.is_byte_identical().expect("save_bytes 失敗"),
            "{} 無損往返摘要不一致",
            path.display()
        );
        assert!(
            pkg.is_byte_identical_to(&bytes).expect("save_bytes 失敗"),
            "{} 無損往返位元組不一致",
            path.display()
        );
        assert!(pkg.slide_count() > 0, "{} 投影片數為 0", path.display());

        let mut extracted_chars = 0usize;
        let mut oracle_chars = 0usize;
        for i in 0..pkg.slide_count() {
            let slide_part = &pkg.slide_parts()[i].part_path;
            let slide_xml = pkg
                .read_part(slide_part)
                .unwrap_or_else(|e| panic!("讀取 {} 失敗: {e}", slide_part));
            let xml_chars = count_slide_xml_t_chars(&slide_xml);
            oracle_chars += xml_chars;

            let sc = pkg
                .slide_scene(i)
                .unwrap_or_else(|e| panic!("投影 {} 第 {i} 頁失敗: {e}", path.display()));
            assert_eq!(sc.schema_version, SLIDE_SCENE_SCHEMA_VERSION);
            assert_all_transforms_finite(&sc.nodes, &format!("{}#slide{i}", path.display()));

            let slide_extracted = count_scene_chars(&sc.nodes);
            extracted_chars += slide_extracted;

            // 逐頁與 XML <a:t> 真值預言機比對（當頁無 AlternateContent 跳過時必須精確相等）
            let skipped_ac = sc
                .diagnostics
                .iter()
                .any(|d| d.contains("AlternateContent"));
            if !skipped_ac {
                assert_eq!(
                    slide_extracted, xml_chars,
                    "{} 第 {i} 頁萃取字元數 ({slide_extracted}) 與 XML <a:t> 真值 ({xml_chars}) 不符",
                    path.display()
                );
            }

            // 圖片 part 存在性與 JSON 序列化往返
            for n in &sc.nodes {
                if let Some(ref img) = n.image_part {
                    assert!(
                        pkg.has_part(img),
                        "{} 圖片節點引用不存在的 part：{img}",
                        path.display()
                    );
                }
            }
            let json = pkg.slide_scene_json(i).expect("JSON 序列化失敗");
            let round: SlideScene =
                serde_json::from_str(&json).expect("SlideScene JSON 反序列化失敗");
            assert_eq!(round, sc);

            // 針對已知對抗語料加掛專項語意斷言（H4/H5/H8/M9）
            if fname == "t2_media_shapes.pptx" && i == 0 {
                let shapes: Vec<_> = sc
                    .nodes
                    .iter()
                    .filter(|n| n.kind == NodeKind::Shape)
                    .collect();
                assert_eq!(shapes.len(), 2, "t2 應有兩個自訂形狀");
                for sh in shapes {
                    assert_ne!(
                        sh.fill,
                        Fill::None,
                        "t2 形狀「{}」由 p:style fillRef 上色，不得落成 Fill::None（H5）",
                        sh.name
                    );
                }
            } else if fname == "t3_table_chart.pptx" && i == 0 {
                let tbl = sc
                    .nodes
                    .iter()
                    .find(|n| n.kind == NodeKind::Table)
                    .expect("t3 必須有 Table 節點（H8）");
                let td = tbl.table.as_ref().expect("t3 Table 必須帶行列結構");
                assert_eq!(td.rows.len(), 3, "t3 表格應為 3 列");
                assert_eq!(td.rows[0].len(), 3, "t3 表格應為 3 欄");
                let chart = sc
                    .nodes
                    .iter()
                    .find(|n| n.kind == NodeKind::Chart)
                    .expect("t3 圖表必須分類為 NodeKind::Chart（H8）");
                assert!(
                    sc.diagnostics
                        .iter()
                        .any(|d| d.contains(&chart.name) && d.contains("尚未實作投影")),
                    "t3 圖表必須附帶誠實診斷：{:?}",
                    sc.diagnostics
                );
            } else if fname == "t5_props_hyperlink.pptx" && i == 0 {
                let tb = sc.nodes[0].text_body.as_ref().expect("t5 應有文字框");
                let hlink_run = &tb.paragraphs[1].runs[0];
                assert!(
                    hlink_run.color_argb.is_some(),
                    "t5 超連結 run 必須經主題 hlink 解出非 None 色（H4）"
                );
                assert_eq!(
                    hlink_run.hyperlink.as_deref(),
                    Some("https://example.com/x")
                );
            } else if fname == "t9_deep_group.pptx" && i == 0 {
                let g1 = sc
                    .nodes
                    .iter()
                    .find(|n| n.kind == NodeKind::Group && n.name == "G1")
                    .expect("t9 應有 G1 群組");
                let g2 = &g1.children[0];
                let g3 = &g2.children[0];
                let l3 = &g3.children[0];
                assert_eq!(l3.name, "L3leaf");
                // G1 off=(9144000,914400)=(720pt,72pt), G2/G3/L3 off=(0,0), scale=1
                assert!((l3.transform.x_pt - 720.0).abs() < 0.01);
                assert!((l3.transform.y_pt - 72.0).abs() < 0.01);
                assert!((l3.transform.w_pt - 144.0).abs() < 0.01);
                assert!((l3.transform.h_pt - 36.0).abs() < 0.01);
            }
        }
        assert_eq!(
            extracted_chars,
            oracle_chars,
            "{} 全檔萃取字元數 ({extracted_chars}) 與 XML 真值 ({oracle_chars}) 不符",
            path.display()
        );
        tested += 1;
    }
    assert!(tested >= 1, "QUIRE_GOV_PPTX_DIR 內應至少有 1 份 .pptx");
}
