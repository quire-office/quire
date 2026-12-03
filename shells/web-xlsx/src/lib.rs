//! quire-web-xlsx —— XLSX 延遲分塊的 wasm 殼：只做綁定，零業務邏輯。
//!
//! 拆包鐵律：主殼 `shells/web` **不依賴**本 crate、也不帶 engine 的 `xlsx` feature；
//! XLSX 容器解析與公式求值物理上只存在於本分塊，由 `editor/sheet.html`
//! 在開啟 `.xlsx` 時按需動態 import。

use quire_engine::XlsxDoc;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct WasmXlsxDoc {
    inner: XlsxDoc,
}

#[wasm_bindgen]
impl WasmXlsxDoc {
    /// 由 `.xlsx`／`.xlsm` 位元組開啟無損活頁簿。
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8]) -> Result<WasmXlsxDoc, JsError> {
        console_error_panic_hook::set_once();
        let inner = XlsxDoc::from_xlsx_bytes(bytes).map_err(|e| JsError::new(&e.to_string()))?;
        Ok(Self { inner })
    }

    pub fn sheet_count(&self) -> usize {
        self.inner.sheet_count()
    }

    /// 活頁簿結構模型 JSON（工作表清單與 part 路徑）。
    pub fn workbook_model_json(&self) -> String {
        self.inner.workbook_model_json()
    }

    /// 指定工作表的儲存格／公式／樣式／欄寬／合併格 JSON。
    pub fn sheet_cells_json(&self, sheet_name: &str) -> Option<String> {
        self.inner.sheet_cells_json(sheet_name)
    }

    /// 求值指定工作表的公式並回傳 JSON。
    pub fn evaluate_sheet_json(&self, sheet_name: &str) -> Option<String> {
        self.inner.evaluate_sheet_json(sheet_name)
    }

    /// 求值整份活頁簿全部工作表並回傳 JSON 陣列。
    pub fn evaluate_workbook_json(&self) -> String {
        self.inner.evaluate_workbook_json()
    }

    /// 求值單一儲存格（如 `("Sheet1", "C4")`）並回傳 `EvalValue` JSON。
    pub fn evaluate_cell_json(&self, sheet_name: &str, cell_ref: &str) -> String {
        self.inner.evaluate_cell_json(sheet_name, cell_ref)
    }

    /// 無損寫回 `.xlsx` 位元組（未修改 entry 原樣保留）。
    pub fn save_xlsx_bytes(&self) -> Result<Vec<u8>, JsError> {
        self.inner
            .save_xlsx()
            .map_err(|e| JsError::new(&e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use quire_engine::XlsxDoc;

    #[test]
    fn rejects_non_xlsx_bytes_honestly() {
        let err = XlsxDoc::from_xlsx_bytes(b"invalid xlsx payload").err();
        assert!(err.is_some(), "非 ZIP 位元組必須誠實拒絕");
    }
}
