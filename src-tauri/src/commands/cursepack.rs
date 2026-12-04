use cursepack::{decode_theme, encode_theme, inspect};
use std::path::PathBuf;

#[tauri::command]
pub fn inspect_cursepack(path: String) -> Result<cursepack::Metadata, String> {
    inspect(path).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn decode_cursepack(
    input: String,
    output: String,
) -> Result<Vec<String>, String> {
    decode_theme(input, output)
        .map(|files| {
            files.into_iter()
                .map(|file| file.to_string_lossy().into_owned())
                .collect()
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn encode_cursepack(
    input: String,
    output: String,
) -> Result<cursepack::Metadata, String> {
    encode_theme(
        PathBuf::from(input),
        PathBuf::from(output)
    )
    .map_err(|e| e.to_string())
}