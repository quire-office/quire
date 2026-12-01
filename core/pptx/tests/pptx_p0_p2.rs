//! P0–P2 整合考卷：PPTX 無損往返、真實頁序 `p:sldIdLst`、佔位符繼承、主題色解析、
//! 群組仿射變換、異常檔拒絕，以及台灣政府公開簡報真實語料實測（環境變數門控）。

use std::path::Path;

use quire_pptx::{Fill, NodeKind, PresentationPackage, SLIDE_SCENE_SCHEMA_VERSION};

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
        // 刻意讓 slide2.xml 排在 slide1.xml 之前，驗證不依檔名排序
        (
            "ppt/presentation.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId2"/>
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
        (
            "ppt/theme/theme1.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="QuireTheme">
  <a:themeElements>
    <a:clrScheme name="Quire">
      <a:dk1><a:srgbClr val="111827"/></a:dk1>
      <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
      <a:accent1><a:srgbClr val="C43E1C"/></a:accent1>
    </a:clrScheme>
    <a:fontScheme name="QuireFonts">
      <a:majorFont><a:latin typeface="IBM Plex Sans"/></a:majorFont>
      <a:minorFont><a:latin typeface="Noto Sans TC"/></a:minorFont>
    </a:fontScheme>
  </a:themeElements>
</a:theme>"#,
        ),
        (
            "ppt/slideMasters/slideMaster1.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree/></p:cSld>
  <p:clrMap bg1="lt1" tx1="dk1" accent1="accent1"/>
</p:sldMaster>"#,
        ),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/>
</Relationships>"#,
        ),
        (
            "ppt/slideLayouts/slideLayout1.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Title Placeholder"/><p:nvPr><p:ph type="title" idx="0"/></p:nvPr></p:nvSpPr>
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
        // slide2 是第 0 頁：含繼承佔位符（無自有 xfrm）、主題色填色與群組仿射變換
        (
            "ppt/slides/slide2.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld>
    <p:bg><p:bgPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill></p:bgPr></p:bg>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="10" name="主標題"/><p:nvPr><p:ph type="title" idx="0"/></p:nvPr></p:nvSpPr>
        <p:spPr><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></p:spPr>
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

#[test]
fn pptx_lossless_roundtrip_slide_order_inheritance_and_group_affine() {
    let raw = build_synthetic_pptx();
    let pkg = PresentationPackage::from_bytes(&raw).expect("解析合成 PPTX 失敗");

    // 1. 無損往返：未修改位元組完全一致
    assert!(pkg.is_byte_identical().expect("save_bytes 失敗"));

    // 2. 頁數、16:9 尺寸、真實頁序（slide2 在 slide1 之前）
    assert_eq!(pkg.slide_count(), 2);
    let (w, h) = pkg.slide_size_pt();
    assert!((w - 960.0).abs() < 0.01 && (h - 540.0).abs() < 0.01);
    assert_eq!(pkg.slide_parts()[0].part_path, "ppt/slides/slide2.xml");
    assert_eq!(pkg.slide_parts()[1].part_path, "ppt/slides/slide1.xml");

    // 3. SlideScene v1 投影驗證
    let sc0 = pkg.slide_scene(0).expect("投影第 0 頁失敗");
    assert_eq!(sc0.schema_version, SLIDE_SCENE_SCHEMA_VERSION);
    assert_eq!(sc0.background, Fill::Solid { argb: 0xFFFF_FFFF });
    assert_eq!(sc0.nodes.len(), 3);

    // 佔位符繼承（無自有 xfrm → 繼承 Layout Title 50pt, 30pt, 860pt, 90pt）＋主題色 accent1 (#C43E1C)
    let title = &sc0.nodes[0];
    assert!((title.transform.x_pt - 50.0).abs() < 0.1);
    assert!((title.transform.y_pt - 30.0).abs() < 0.1);
    assert!((title.transform.w_pt - 860.0).abs() < 0.1);
    assert_eq!(title.fill, Fill::Solid { argb: 0xFFC4_3E1C });
    assert_eq!(
        title.text_body.as_ref().unwrap().paragraphs[0].runs[0].text,
        "Quire 簡報第一頁"
    );

    // 群組仿射縮放（2x）：子框 (10,10,50,20) → (100+20, 200+20, 100, 40) = (120, 220, 100, 40)
    let grp = &sc0.nodes[1];
    assert_eq!(grp.kind, NodeKind::Group);
    let child = &grp.children[0];
    assert!((child.transform.x_pt - 120.0).abs() < 0.1);
    assert!((child.transform.y_pt - 220.0).abs() < 0.1);
    assert!((child.transform.w_pt - 100.0).abs() < 0.1);
    assert!((child.transform.h_pt - 40.0).abs() < 0.1);

    // 圖片關係解析（../media/img1.png → ppt/media/img1.png）
    let pic = &sc0.nodes[2];
    assert_eq!(pic.kind, NodeKind::Picture);
    assert_eq!(pic.image_part.as_deref(), Some("ppt/media/img1.png"));

    // JSON 序列化帶 schema_version=1
    let json = pkg.slide_scene_json(0).expect("JSON 序列化失敗");
    assert!(json.contains("\"schema_version\":1"));
}

#[test]
fn pptx_rejects_corrupt_or_non_pptx_archive() {
    assert!(PresentationPackage::from_bytes(b"not a zip").is_err());
    let empty_zip = make_store_zip(&[("hello.txt", b"hi")]);
    assert!(PresentationPackage::from_bytes(&empty_zip).is_err());
}

#[test]
fn pptx_real_taiwan_gov_corpus_when_env_set() {
    let Ok(dir) = std::env::var("QUIRE_GOV_PPTX_DIR") else {
        return;
    };
    let mut tested = 0usize;
    for entry in std::fs::read_dir(Path::new(&dir)).expect("讀取 QUIRE_GOV_PPTX_DIR 失敗") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("pptx") {
            continue;
        }
        let bytes = std::fs::read(&path).expect("讀取政府 PPTX 失敗");
        let pkg = PresentationPackage::from_bytes(&bytes)
            .unwrap_or_else(|e| panic!("解析 {} 失敗: {e}", path.display()));
        assert!(
            pkg.is_byte_identical().expect("save_bytes 失敗"),
            "{} 無損往返不一致",
            path.display()
        );
        assert!(pkg.slide_count() > 0, "{} 投影片數為 0", path.display());
        let mut total_chars = 0usize;
        for i in 0..pkg.slide_count() {
            let sc = pkg
                .slide_scene(i)
                .unwrap_or_else(|e| panic!("投影 {} 第 {i} 頁失敗: {e}", path.display()));
            assert_eq!(sc.schema_version, SLIDE_SCENE_SCHEMA_VERSION);
            for n in &sc.nodes {
                if let Some(tb) = &n.text_body {
                    for p in &tb.paragraphs {
                        for r in &p.runs {
                            total_chars += r.text.chars().count();
                        }
                    }
                }
            }
        }
        assert!(
            total_chars > 50,
            "{} 萃取文字過少（{total_chars} 字元）",
            path.display()
        );
        tested += 1;
    }
    assert!(tested >= 1, "QUIRE_GOV_PPTX_DIR 內應至少有 1 份 .pptx");
}
