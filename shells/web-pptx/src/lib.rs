//! quire-web-pptx —— PPTX 延遲分塊的 wasm 殼：只做綁定，零業務邏輯。
//!
//! 拆包鐵律：主殼 `shells/web` **不依賴**本 crate、也不帶 engine 的 `pptx` feature；
//! PPTX 解析與 `SlideScene v1` 投影物理上只存在於本分塊，由 `editor/slides.html`
//! 在開啟 `.pptx` 時按需動態 import。

use quire_engine::PptxDoc;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct WasmPptxDoc {
    inner: PptxDoc,
}

#[wasm_bindgen]
impl WasmPptxDoc {
    /// 由 `.pptx` 位元組開啟無損簡報（非法／加密／非簡報容器一律誠實拋錯）。
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8]) -> Result<WasmPptxDoc, JsError> {
        console_error_panic_hook::set_once();
        let inner = PptxDoc::from_pptx_bytes(bytes).map_err(|e| JsError::new(&e.to_string()))?;
        Ok(Self { inner })
    }

    pub fn slide_count(&self) -> usize {
        self.inner.slide_count()
    }

    pub fn width_pt(&self) -> f32 {
        self.inner.slide_size_pt().0
    }

    pub fn height_pt(&self) -> f32 {
        self.inner.slide_size_pt().1
    }

    /// 簡報封裝中繼資訊 JSON（尺寸、頁數、媒體清單、診斷訊息）。
    pub fn info_json(&self) -> String {
        self.inner.info_json()
    }

    /// 讀取第 `index` 張投影片（0-based）的 `SlideScene v1` JSON。
    pub fn slide_scene_json(&self, index: usize) -> Result<String, JsError> {
        self.inner
            .slide_scene_json(index)
            .map_err(|e| JsError::new(&e.to_string()))
    }

    /// 一次投影全部投影片為 `SlideScene v1` JSON 陣列。
    pub fn all_scenes_json(&self) -> Result<String, JsError> {
        self.inner
            .all_scenes_json()
            .map_err(|e| JsError::new(&e.to_string()))
    }

    /// 讀取內嵌媒體位元組（僅限 `ppt/media/` 路徑）。
    pub fn read_media(&self, part_path: &str) -> Result<Vec<u8>, JsError> {
        self.inner
            .read_media(part_path)
            .map_err(|e| JsError::new(&e.to_string()))
    }

    /// 無損寫回 `.pptx` 位元組（未修改 entry 逐位元組直通）。
    pub fn save_pptx_bytes(&self) -> Result<Vec<u8>, JsError> {
        self.inner
            .save_pptx()
            .map_err(|e| JsError::new(&e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use quire_engine::PptxDoc;

    #[test]
    fn rejects_non_pptx_bytes_honestly() {
        let err = PptxDoc::from_pptx_bytes(b"not a zip at all").err();
        assert!(err.is_some(), "非 ZIP 位元組必須誠實拒絕");
    }

    #[test]
    fn rejects_ole2_encrypted_magic() {
        let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];
        let err = PptxDoc::from_pptx_bytes(&ole2).err();
        assert!(err.is_some(), "OLE2 加密容器必須誠實拒絕");
    }
}
