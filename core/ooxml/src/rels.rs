//! OPC relationships（`word/_rels/document.xml.rels`）——rId → part 路徑查表。
//!
//! ECMA-376 §15 / OPC §3：`headerReference`／`footerReference` 只帶 `r:id`，
//! 真正的 part 路徑住在包裝層的 `.rels` 檔案。本模組只做查表與路徑正規化
//! （相對於 `word/` 基準解析、`..` 折回、%XX 解碼），不做內容解析。
//!
//! 容錯鐵律（查不到的東西一概 None，不猜、不虛構）：
//! - rId 不存在 → None；
//! - `TargetMode="External"`（http 目標）→ None（不是 zip 內 part）；
//! - 查表結果是否真的是 zip 內 part，由呼叫端以 `parts` 成員檢查決定
//!   （指向不存在 part 的懸空 rId 由此容錯跳過）。

use quick_xml::events::Event;

/// 一個 `Relationship` 條目（只保留查表需要的三欄）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relationship {
    /// `Id`（"rId7" 等，不透明字串）。
    pub id: String,
    /// `Target` 正規化後的 zip part 路徑（相對包装根，如 `word/header1.xml`）。
    /// External 目標＝None。
    pub target_part: Option<String>,
}

/// 含 `Type` 的通用 OPC `Relationship` 條目（供 PPTX／XLSX／DOCX 跨目錄解析使用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelEntry {
    pub id: String,
    pub rel_type: Option<String>,
    pub target_part: Option<String>,
    pub external: bool,
    /// `TargetMode="External"` 時保留的原始外部目標（例如超連結 URL）；內部目標為 `None`。
    pub external_target: Option<String>,
}

/// 依指定來源目錄 `base_dir`（例如 `""`、`"word"`、`"ppt"`、`"ppt/slides"`）解析 `.rels`。
pub fn read_rel_entries_from(xml: &[u8], base_dir: &str) -> Vec<RelEntry> {
    let text = String::from_utf8_lossy(xml);
    let mut re = quick_xml::Reader::from_str(&text);
    let mut out = Vec::new();
    while let Ok(ev) = re.read_event() {
        match ev {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) => {
                if e.local_name().as_ref() != b"Relationship" {
                    continue;
                }
                let id = match attr(&e, b"Id") {
                    Some(v) => v,
                    None => continue,
                };
                let rel_type = attr(&e, b"Type");
                let external = matches!(
                    attr(&e, b"TargetMode").as_deref(),
                    Some(m) if m.trim().eq_ignore_ascii_case("external")
                );
                let raw_target = attr(&e, b"Target");
                let (target_part, external_target) = if external {
                    (None, raw_target)
                } else {
                    let norm = raw_target
                        .map(|t| normalize_part_path_from(base_dir, &t))
                        .filter(|p| !p.is_empty());
                    (norm, None)
                };
                out.push(RelEntry {
                    id,
                    rel_type,
                    target_part,
                    external,
                    external_target,
                });
            }
            _ => {}
        }
    }
    out
}

/// 依指定來源目錄 `base_dir` 解析 `.rels` 為 rId → 正規化 part 路徑列表。
pub fn read_rels_from(xml: &[u8], base_dir: &str) -> Vec<Relationship> {
    read_rel_entries_from(xml, base_dir)
        .into_iter()
        .map(|e| Relationship {
            id: e.id,
            target_part: e.target_part,
        })
        .collect()
}

/// 解析一份 `.rels` XML 明文為 rId → 正規化 part 路徑的查表（預設基準為 `word/`）。
/// 重複 Id 後者勝（畸形容錯）；XML 錯誤＝盡力回報已讀條目。
pub fn read_rels(xml: &[u8]) -> Vec<Relationship> {
    read_rels_from(xml, "word")
}

/// 由 `word/_rels/document.xml.rels` 的查表把 rId 換算成 part 路徑。
/// `base_dir`＝來源 part 的目錄（document.xml 在 `word/`）。
/// rId 缺失／External → None。
pub fn resolve_relationship(rels: &[Relationship], rid: &str) -> Option<String> {
    rels.iter()
        .rev()
        .find(|r| r.id == rid)
        .and_then(|r| r.target_part.clone())
}

/// 通用 OPC Target → zip part 路徑正規化。
///
/// - 剝離 `#fragment` 片段並將反斜線 `\` 正規化為 `/`；
/// - 空目標或純根斜線 `/` 回傳空字串（呼叫端轉為 `None`）；
/// - 絕對目標（`/…`）：相對包裝根；
/// - 相對目標：以 `base_dir` 為基準拼接，`..` 折回上一層、`.` 與空段丟棄；
/// - **先切 `/` 再逐段 `%XX` 解碼**（避免 `%2F` 被當目錄分隔、`%2E%2E` 被當上層折回）。
pub fn normalize_part_path_from(base_dir: &str, target: &str) -> String {
    let no_frag = target.split('#').next().unwrap_or("");
    let norm_target = no_frag.replace('\\', "/");
    if norm_target.is_empty() {
        return String::new();
    }
    let absolute = norm_target.starts_with('/');
    let mut segs: Vec<String> = Vec::new();
    if !absolute {
        let norm_base = base_dir.replace('\\', "/");
        for seg in norm_base.trim_matches('/').split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    segs.pop();
                }
                s => segs.push(s.to_string()),
            }
        }
    }
    let mut pushed_any_target = false;
    for raw_seg in norm_target.trim_start_matches('/').split('/') {
        match raw_seg {
            "" | "." => {}
            ".." => {
                pushed_any_target = true;
                segs.pop();
            }
            s => {
                pushed_any_target = true;
                segs.push(percent_decode_segment(s));
            }
        }
    }
    if !pushed_any_target {
        return String::new();
    }
    segs.join("/")
}

#[cfg(test)]
fn normalize_part_path(target: &str) -> String {
    normalize_part_path_from("word", target)
}

/// 單一路徑段 `%XX` 解碼（只處理 ASCII hex；保留 `%2F`/`%5C` 避免路徑分隔注入；非法序列原樣保留，不 panic）。
fn percent_decode_segment(s: &str) -> String {
    let b = s.as_bytes();
    if !b.contains(&b'%') {
        return s.to_string();
    }
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hi = (b[i + 1] as char).to_digit(16);
            let lo = (b[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                let byte = (h * 16 + l) as u8;
                // 保留編碼後的斜線／反斜線，避免 %2F/%5C 在重組後變成分隔符。
                if byte == b'/' || byte == b'\\' {
                    out.extend_from_slice(&b[i..i + 3]);
                } else {
                    out.push(byte);
                }
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    // 解碼後非法 UTF-8（畸形 Target）：退回原字串，老實不崩潰。
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn attr(e: &quick_xml::events::BytesStart, key: &[u8]) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        if a.key.local_name().as_ref() == key {
            crate::qx::decode_and_unescape_attr(&a)
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
  <Relationship Id="rId7" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rId8" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer2.xml"/>
  <Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/x" TargetMode="External"/>
  <Relationship Id="rId10" Type="x" Target="../customXml/item1.xml"/>
</Relationships>"#;

    fn rels() -> Vec<Relationship> {
        read_rels(RELS)
    }

    #[test]
    fn resolves_header_and_footer_targets() {
        let r = rels();
        assert_eq!(
            resolve_relationship(&r, "rId7").as_deref(),
            Some("word/header1.xml")
        );
        assert_eq!(
            resolve_relationship(&r, "rId8").as_deref(),
            Some("word/footer2.xml")
        );
        assert_eq!(
            resolve_relationship(&r, "rId1").as_deref(),
            Some("word/styles.xml")
        );
    }

    /// rId 缺失 → None（呼叫端據此容錯跳過）。
    #[test]
    fn missing_rid_is_none() {
        let r = rels();
        assert_eq!(resolve_relationship(&r, "rId999"), None);
    }

    /// External 目標（超連結）不是 part → None。
    #[test]
    fn external_target_is_none() {
        let r = rels();
        assert_eq!(resolve_relationship(&r, "rId9"), None);
    }

    /// `../` 折回與 `%XX` 解碼。
    #[test]
    fn relative_parent_and_percent_targets() {
        let r = rels();
        assert_eq!(
            resolve_relationship(&r, "rId10").as_deref(),
            Some("customXml/item1.xml")
        );
        assert_eq!(
            normalize_part_path("media/my%20logo.png"),
            "word/media/my logo.png"
        );
        assert_eq!(normalize_part_path("/word/header3.xml"), "word/header3.xml");
        // 過度 `..`（逃離包装根）：pop 到空仍留在根內，不產生 "../" 路徑。
        assert_eq!(normalize_part_path("../../evil.xml"), "evil.xml");
    }

    /// 重複 Id：後者勝（畸形容錯）。
    #[test]
    fn duplicate_id_last_wins() {
        let xml = br#"<Relationships><Relationship Id="rId1" Target="a.xml"/><Relationship Id="rId1" Target="b.xml"/></Relationships>"#;
        let r = read_rels(xml);
        assert_eq!(
            resolve_relationship(&r, "rId1").as_deref(),
            Some("word/b.xml")
        );
    }

    /// M2(a)：反斜線 `\` 正規化為 `/`。
    #[test]
    fn normalizes_backslash_targets() {
        assert_eq!(
            normalize_part_path_from("ppt/slides", r"..\media\image1.png"),
            "ppt/media/image1.png"
        );
        assert_eq!(
            normalize_part_path_from("ppt", r".\slides\slide1.xml"),
            "ppt/slides/slide1.xml"
        );
    }

    /// M2(b)：空 Target 與純 `/` 回傳 None（不回傳目錄或空字串）。
    #[test]
    fn empty_or_root_target_is_none() {
        let xml = br##"<Relationships>
          <Relationship Id="rId1" Target=""/>
          <Relationship Id="rId2" Target="/"/>
          <Relationship Id="rId3" Target="#onlyfrag"/>
        </Relationships>"##;
        let entries = read_rel_entries_from(xml, "ppt/slides");
        assert_eq!(entries[0].target_part, None);
        assert_eq!(entries[1].target_part, None);
        assert_eq!(entries[2].target_part, None);
    }

    /// M2(c)：先切 `/` 再逐段 decode，`%2F` 不被當成目錄分隔、`%2E%2E` 不折回上層。
    #[test]
    fn splits_before_percent_decoding() {
        // `%2F` 視為單段字面，後接 `..` 會整段彈出而非只彈 `b`
        assert_eq!(
            normalize_part_path_from("ppt", "a%2Fb/../c.xml"),
            "ppt/c.xml"
        );
        assert_eq!(
            normalize_part_path_from("ppt", "media/a%2Fb.png"),
            "ppt/media/a%2Fb.png"
        );
        // `%2E%2E` 不執行父目錄折回（不會把 ppt 彈出）
        assert_eq!(
            normalize_part_path_from("ppt", "%2E%2E/secret.xml"),
            "ppt/../secret.xml"
        );
    }

    /// M2(d)：剝離 `#fragment` 片段。
    #[test]
    fn strips_url_fragment_from_target() {
        assert_eq!(
            normalize_part_path_from("ppt/slides", "slide2.xml#256,1,Title"),
            "ppt/slides/slide2.xml"
        );
    }

    /// M2(f)：`TargetMode=" External "` 含空白仍判為外部，並以 `external_target` 保留原始 URL。
    #[test]
    fn external_target_trims_mode_and_preserves_url() {
        let xml = br#"<Relationships>
          <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/x?a=1#top" TargetMode=" External "/>
        </Relationships>"#;
        let entries = read_rel_entries_from(xml, "ppt/slides");
        assert_eq!(entries.len(), 1);
        assert!(entries[0].external);
        assert_eq!(entries[0].target_part, None);
        assert_eq!(
            entries[0].external_target.as_deref(),
            Some("https://example.com/x?a=1#top")
        );
        // 既有 Word API 仍維持 None（語意不變）。
        let word_rels = read_rels(xml);
        assert_eq!(resolve_relationship(&word_rels, "rId2"), None);
    }
}
