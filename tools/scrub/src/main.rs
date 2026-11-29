//! corpus 個資消毒工具（開源公開發布用）。
//!
//! stdin 吃一個 JSON：{"in": path, "out": path, "parts": {"path": "hex新內容"}}
//! 未列出的 zip entry 由引擎的 byte-level 無損機制原樣搬運——本工具的正確性
//! 直接站在 roundtrip --check 閘門的肩膀上（dogfooding）。
use std::io::Read;
use std::path::Path;

const MAX_INPUT_FILE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct Job {
    r#in: String,
    out: String,
    parts: std::collections::BTreeMap<String, String>,
}

fn read_file_bounded(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > MAX_INPUT_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "檔案超過上限（{} bytes > {} bytes）",
                meta.len(),
                MAX_INPUT_FILE_BYTES
            ),
        ));
    }
    let cap = usize::try_from(meta.len())
        .unwrap_or(0)
        .min(16 * 1024 * 1024);
    let mut buf = Vec::with_capacity(cap);
    let mut limited = file.take(MAX_INPUT_FILE_BYTES + 1);
    limited.read_to_end(&mut buf)?;
    if u64::try_from(buf.len()).unwrap_or(u64::MAX) > MAX_INPUT_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("檔案超過上限（> {MAX_INPUT_FILE_BYTES} bytes）"),
        ));
    }
    Ok(buf)
}

fn validate_part_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.split('/').any(|seg| seg == "..")
    {
        return Err(format!("非法的 part 路徑: {name:?}"));
    }
    Ok(())
}

fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(2) {
        return Err("hex 長度非偶數".into());
    }
    let nib = |c: u8| -> Result<u8, String> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err(format!("非法 hex 字元: {}", c as char)),
        }
    };
    let mut out = Vec::with_capacity(b.len() / 2);
    for pair in b.chunks(2) {
        out.push(nib(pair[0])? << 4 | nib(pair[1])?);
    }
    Ok(out)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf)?;
    let job: Job = serde_json::from_str(&buf)?;
    let bytes = read_file_bounded(Path::new(&job.r#in))?;
    let mut doc = quire_ooxml::parse(&bytes)?;
    for (name, hexv) in &job.parts {
        validate_part_name(name)?;
        doc.set_part(name, hex_decode(hexv)?);
    }
    let out = doc.save()?;
    std::fs::write(&job.out, &out)?;
    eprintln!("scrubbed {} parts -> {}", job.parts.len(), job.out);
    Ok(())
}
