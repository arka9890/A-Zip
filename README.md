# A-Zip

Aplikasi kompres dan dekompresi file/folder yang **lossless** berbasis Rust
untuk Windows, Linux, dan Android (dalam rencana). Hasil decompress selalu
diverifikasi dengan hash BLAKE3 — jika hash tidak cocok, proses dinyatakan
gagal dan tidak ada file hasil yang ditinggalkan.

## Fitur

- Kompresi Zstd level 1–19 (default level 3: cepat dan rasio bagus).
- Satu arsip `.rcz` bisa berisi satu file atau satu folder utuh
  (file tersembunyi dan folder kosong ikut terbawa).
- Tulis atomik: output ditulis ke file temp, di-`fsync`, lalu di-rename —
  file asli tidak pernah ditimpa hasil yang belum terverifikasi.
- Symlink di dalam folder ditolak, bukan diikuti diam-diam.

## Struktur

- `core/` — crate Rust inti (kompresi/dekompresi) sekaligus CLI.
- `desktop/` — aplikasi desktop Tauri v2 untuk Windows dan Linux yang
  memakai core yang sama.

## Android

Aplikasi Android (Kotlin, di folder `android/`) memakai core yang sama
lewat binding UniFFI (`core` fitur `uniffi`, binding Kotlin ter-generate di
`android/app/src/main/java/uniffi/rust_compressor/`).

Versi Android saat ini menangani **satu file** lewat pemilih SAF bawaan
Android (file disalin ke cache app untuk diproses core, lalu hasilnya
disalin kembali ke tujuan pilihanmu). Dukungan folder menyusul.

Build APK butuh Android SDK (platform 35 + NDK 27), Java 17, dan Rust
target `aarch64-linux-android`:

```bash
export NDK=$ANDROID_HOME/ndk/27.0.12077973/toolchains/llvm/prebuilt/linux-x86_64/bin
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$NDK/aarch64-linux-android26-clang
export CC_aarch64_linux_android=$NDK/aarch64-linux-android26-clang
cargo build --release --features uniffi -p rust-compressor --target aarch64-linux-android
mkdir -p android/app/src/main/jniLibs/arm64-v8a
cp target/aarch64-linux-android/release/librust_compressor.so android/app/src/main/jniLibs/arm64-v8a/
cd android && ./gradlew :app:assembleDebug
```

Di CI (GitHub Actions workflow `Android`), APK arm64 dibangun otomatis
pada setiap push yang menyentuh `android/` atau `core/`.

## Build & jalankan CLI

```bash
cd core
cargo run --release -- compress <file-atau-folder> [output.rcz]
cargo run --release -- decompress <arsip.rcz> [output]
```

## Build aplikasi desktop

Butuh Rust dan dependensi Tauri v2 untuk sistem masing-masing
(Linux: WebKitGTK dan GTK; Windows: WebView2). Setelah itu:

```bash
cd desktop/src-tauri
npx -y @tauri-apps/cli@^2 build              # semua bundle untuk sistem ini
npx -y @tauri-apps/cli@^2 build --bundles deb # hanya .deb (Linux)
```

Di CI (GitHub Actions), setiap push menghasilkan artifact installer:
`.deb` untuk Linux dan `.msi` untuk Windows.

## Test

```bash
cd core
cargo test --release
```

## Lisensi

Belum ditentukan.
