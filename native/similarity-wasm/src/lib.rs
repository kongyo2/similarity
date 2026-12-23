use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn analyze_project(input_json: &str) -> Result<String, JsError> {
    similarity_core_ts::analyze_project_json(input_json).map_err(|message| JsError::new(&message))
}

#[wasm_bindgen]
#[must_use]
pub fn check_source(file_path: &str, content: &str) -> Option<String> {
    similarity_core_ts::check_source(file_path, content).err()
}
