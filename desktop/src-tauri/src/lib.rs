use std::path::Path;

use serde::Serialize;

#[derive(Serialize)]
struct StatsDto {
    input_size: u64,
    output_size: u64,
    elapsed_ms: u128,
    throughput_mib_s: f64,
}

impl From<&rust_compressor::Stats> for StatsDto {
    fn from(s: &rust_compressor::Stats) -> Self {
        StatsDto {
            input_size: s.input_size,
            output_size: s.output_size,
            elapsed_ms: s.elapsed.as_millis(),
            throughput_mib_s: s.throughput_bytes_s / (1024.0 * 1024.0),
        }
    }
}

#[tauri::command]
fn compress(input: String, output: String, level: i32) -> Result<StatsDto, String> {
    let stats = rust_compressor::compress_path(Path::new(&input), Path::new(&output), level)
        .map_err(|e| e.to_string())?;
    Ok((&stats).into())
}

#[tauri::command]
fn decompress(input: String, output: String) -> Result<StatsDto, String> {
    let stats = rust_compressor::decompress_path(Path::new(&input), Path::new(&output))
        .map_err(|e| e.to_string())?;
    Ok((&stats).into())
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![compress, decompress])
        .run(tauri::generate_context!())
        .expect("gagal menjalankan aplikasi");
}
