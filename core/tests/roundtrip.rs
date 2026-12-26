use std::path::{Path, PathBuf};

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rust-compressor-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TestDir(dir)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn roundtrip(dir: &TestDir, file_name: &str, data: &[u8]) {
    let src = dir.path(file_name);
    std::fs::write(&src, data).unwrap();
    let archive = dir.path(&format!("{file_name}.rcz"));
    let restored = dir.path(&format!("{file_name}.restored"));

    let cstats = rust_compressor::compress_file(&src, &archive, rust_compressor::DEFAULT_LEVEL)
        .unwrap();
    assert_eq!(cstats.input_size, data.len() as u64);
    assert!(archive.exists());

    rust_compressor::decompress_file(&archive, &restored).unwrap();
    assert_eq!(std::fs::read(&restored).unwrap(), data);
}

#[test]
fn text_roundtrip() {
    let dir = TestDir::new("text");
    let data = "Halo dunia, ini teks yang sangat mudah dikompres. ".repeat(20_000);
    roundtrip(&dir, "teks.txt", data.as_bytes());
}

#[test]
fn empty_file_roundtrip() {
    let dir = TestDir::new("empty");
    roundtrip(&dir, "kosong.bin", b"");
}

#[test]
fn incompressible_roundtrip() {
    let dir = TestDir::new("random");
    // Deterministic pseudo-random bytes (LCG), no dev-dependency needed.
    let mut state: u64 = 0x1234_5678_9abc_def0;
    let mut data = vec![0u8; 512 * 1024];
    for b in &mut data {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *b = (state >> 33) as u8;
    }
    roundtrip(&dir, "acak.bin", &data);
}

#[test]
fn binary_pattern_roundtrip() {
    let dir = TestDir::new("binary");
    let mut data = Vec::with_capacity(1024 * 1024);
    for i in 0..1024 * 1024u32 {
        data.push((i % 251) as u8);
        data.push((i / 251 % 251) as u8);
    }
    roundtrip(&dir, "data.bin", &data);
}

/// Flipping a payload byte must be rejected, and must not leave an output.
#[test]
fn corrupt_archive_is_rejected() {
    let dir = TestDir::new("corrupt");
    let src = dir.path("asli.txt");
    std::fs::write(&src, "data penting ".repeat(10_000)).unwrap();
    let archive = dir.path("asli.txt.rcz");
    rust_compressor::compress_file(&src, &archive, rust_compressor::DEFAULT_LEVEL).unwrap();

    let mut bytes = std::fs::read(&archive).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    let corrupt = dir.path("korup.rcz");
    std::fs::write(&corrupt, &bytes).unwrap();

    let out = dir.path("hasil.txt");
    let result = rust_compressor::decompress_file(&corrupt, &out);
    assert!(result.is_err(), "arsip korup harus ditolak: {result:?}");
    assert!(!out.exists(), "tidak boleh ada file hasil dari arsip korup");
}

/// Existing destination must never be overwritten silently.
#[test]
fn refuses_to_overwrite() {
    let dir = TestDir::new("overwrite");
    let src = dir.path("a.txt");
    std::fs::write(&src, b"hello").unwrap();
    let archive: &Path = &dir.path("a.txt.rcz");
    rust_compressor::compress_file(&src, archive, 3).unwrap();
    let again = rust_compressor::compress_file(&src, archive, 3);
    assert!(again.is_err());
}

#[test]
fn folder_roundtrip() {
    let dir = TestDir::new("folder");
    let root = dir.path("proyek");
    std::fs::create_dir_all(root.join("sub/deep")).unwrap();
    std::fs::create_dir_all(root.join("kosong")).unwrap();
    std::fs::write(root.join("a.txt"), "halo folder ".repeat(5_000)).unwrap();
    std::fs::write(root.join("sub/data.bin"), (0..300_000u32).map(|i| (i % 251) as u8).collect::<Vec<_>>()).unwrap();
    std::fs::write(root.join("sub/deep/c.txt"), b"dalam sekali").unwrap();
    std::fs::write(root.join(".tersembunyi"), b"ikut juga").unwrap();

    let archive = dir.path("proyek.rcz");
    let restored = dir.path("pulihkan");
    rust_compressor::compress_path(&root, &archive, rust_compressor::DEFAULT_LEVEL).unwrap();
    rust_compressor::decompress_path(&archive, &restored).unwrap();

    assert_eq!(
        std::fs::read(restored.join("a.txt")).unwrap(),
        std::fs::read(root.join("a.txt")).unwrap()
    );
    assert_eq!(
        std::fs::read(restored.join("sub/data.bin")).unwrap(),
        std::fs::read(root.join("sub/data.bin")).unwrap()
    );
    assert_eq!(
        std::fs::read(restored.join("sub/deep/c.txt")).unwrap(),
        b"dalam sekali"
    );
    assert_eq!(
        std::fs::read(restored.join(".tersembunyi")).unwrap(),
        b"ikut juga"
    );
    assert!(restored.join("kosong").is_dir(), "folder kosong harus ikut");
}

#[test]
fn empty_folder_roundtrip() {
    let dir = TestDir::new("folder-empty");
    let root = dir.path("takadaisi");
    std::fs::create_dir_all(&root).unwrap();
    let archive = dir.path("takadaisi.rcz");
    let restored = dir.path("hasil");
    rust_compressor::compress_dir(&root, &archive, 3).unwrap();
    rust_compressor::decompress_dir(&archive, &restored).unwrap();
    assert!(restored.is_dir());
}

#[test]
fn corrupt_folder_archive_is_rejected() {
    let dir = TestDir::new("folder-corrupt");
    let root = dir.path("sumber");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("f.txt"), "penting ".repeat(20_000)).unwrap();
    let archive = dir.path("sumber.rcz");
    rust_compressor::compress_path(&root, &archive, 3).unwrap();

    let mut bytes = std::fs::read(&archive).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    let corrupt = dir.path("korup.rcz");
    std::fs::write(&corrupt, &bytes).unwrap();

    let out = dir.path("keluaran");
    let result = rust_compressor::decompress_path(&corrupt, &out);
    assert!(result.is_err(), "arsip folder korup harus ditolak: {result:?}");
    assert!(!out.exists(), "folder hasil tidak boleh ditinggalkan");
}
