#[cfg(feature = "uniffi")]
fn main() {
    uniffi::uniffi_bindgen_main();
}

#[cfg(not(feature = "uniffi"))]
fn main() {
    eprintln!("Aktifkan fitur uniffi: cargo run --features uniffi --example uniffi-bindgen -- ...");
}
