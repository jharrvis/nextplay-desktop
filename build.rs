// build.rs — NextPlay Desktop: data tertanam (embedded) untuk exe tunggal.
//
// Dua hal disiapkan di sini (SEMUA dari file lokal di repo, tanpa jaringan):
//   1. Portal key API: dibaca dari `nextplay-api-key.txt` (file yang sama
//      dengan override runtime), lalu di-XOR dengan keystream compile-time
//      sehingga nilai key TIDAK PERNAH muncul sebagai plaintext di dalam
//      binary (tidak ditemukan oleh `strings`). File override di samping
//      exe tetap diprioritaskan saat runtime (rotasi key tanpa rebuild).
//      Obfuskasi ini BUKAN perlindungan kriptografis — hanya menyembunyikan
//      key dari pandangan biasa; exe yang dibagikan tetap bisa dibedah.
//   2. Hash SHA-256 + panjang `mpv/libmpv-2.dll` — dipakai runtime
//      untuk memverifikasi DLL hasil ekstrak dari binary (bila belum
//      ada atau berbeda, ekstrak ulang). SHA-256 menggantikan FNV-1a
//      sebagai verifikasi keamanan (FNV-1a bukan fungsi hash
//      kriptografis — tabrakan bisa dibuat sengaja); FNV-1a hanya
//      dipertahankan untuk NAMA folder cache (`mpv-<fnv:016x>`) supaya
//      cache lama tetap dipakai ulang tanpa unduh ulang.
//   3. DLL terkompres (zstd level 19) ditulis ke OUT_DIR/libmpv-2.dll.zst
//      dan ditanam ke binary lewat `include_bytes!` di src/mpv.rs — BUKAN
//      DLL mentah. Ukuran terukur (2026-12-06): DLL 123.031.552 byte
//      (strip tidak membantu — sudah stripped) -> zstd -19 = 38.460.608
//      byte (31,3%), dekompres ~0,5 dtk; gzip -9 = 47.733.742, xz -9 =
//      33.967.076 (lebih kecil tapi tanpa crate Rust offline yang aman
//      untuk target Windows). Level 22/--ultra tidak memberi hasil
//      lebih kecil pada file ini (hasil identik 38.460.608 byte).
//
//   4. Konstanta unduhan DLL (exe kecil): URL publik file .zst yang
//      SAMA (dibuat dari DLL yang sama) + hash/panjang DLL yang
//      diharapkan. Bila DLL ada saat build, nilainya dihitung dari file
//      itu; bila tidak ada, dipakai nilai terverifikasi di bawah —
//      file .zst di URL itu terverifikasi 2026-12-09: 38.460.608 byte,
//      SHA-256 9902b9fb1b71b9f062936fd43c3622f82743e9a3e07b46cd494a92ab299d8373,
//      dekompres -> DLL 123.031.552 byte, FNV-1a 0xd14b86e931341798,
//      SHA-256 c9df787df3da482524d5156819b5dbd348fc7daa9b93f2d35f5dad234b1eb1ea
//      (dihitung ulang dari DLL asli 2026-12-11; FNV + panjang cocok).
//      JANGAN menebak angka ini — bila DLL di-host berubah, ukur ulang
//      dan perbarui semua nilai sekaligus (URL + SHA-256 + FNV +
//      panjang + SHA-256 .zst).
//
// build.rs TIDAK PERNAH mencetak nilai key (atau potongannya) ke stdout.
// Bila file key tidak ada / kosong saat build, konstanta tertanam kosong
// dan aplikasi hanya mengandalkan file override di samping exe.

use std::fs;
use std::path::{Path, PathBuf};

/// Keystream XOR (konstanta compile-time; bukan rahasia, hanya pengacak).
/// Dipakai juga oleh `deobfuscate_key` di src/main.rs — kedua sisi HARUS
/// sama; unit test `embedded_test_vector_round_trips` menangkap bila drift.
const KEYSTREAM: &[u8] = b"NextPlayDesktopObfuscation2026";

/// Daftar mirror unduhan DLL (dicoba berurutan). Mirror pertama custom
/// domain di bucket R2 yang sama; mirror kedua R2 publik — urutan ini
/// dibalik dari sebelumnya (2026-12-11, PR #6) karena jaringan user
/// mencegat sertifikat `*.r2.dev` (NET::ERR_CERT_COMMON_NAME_INVALID),
/// sementara dl.nextplay.my.id lolos.
const MPV_DOWNLOAD_URLS: &[&str] = &[
    "https://dl.nextplay.my.id/libmpv-2.dll.zst",
    "https://pub-f60d397782494b2daf5adc841d1c40f3.r2.dev/libmpv-2.dll.zst",
];
const MPV_DOWNLOAD_FNV: u64 = 0xd14b86e931341798;
const MPV_DOWNLOAD_LEN: u64 = 123031552;
/// SHA-256 DLL hasil dekompres (123.031.552 byte) — terverifikasi
/// 2026-12-11 dari DLL asli (FNV + panjang cocok).
const MPV_DOWNLOAD_SHA256: [u8; 32] = [
    201, 223, 120, 125, 243, 218, 72, 37, 36, 213, 21, 104, 25, 181, 219, 211, 72, 252, 125, 170,
    155, 147, 242, 211, 95, 93, 173, 35, 75, 30, 177, 234,
];
/// SHA-256 file .zst hasil unduhan (38.460.608 byte) — terverifikasi
/// 2026-12-09; dipakai runtime untuk memverifikasi arsip sebelum
/// dekompres (lapisan kedua setelah SHA-256 DLL hasil dekompres).
const MPV_DOWNLOAD_ZST_SHA256: [u8; 32] = [
    153, 2, 185, 251, 27, 113, 185, 240, 98, 147, 111, 212, 60, 54, 34, 248, 39, 67, 233, 163,
    224, 123, 70, 205, 73, 74, 146, 171, 41, 157, 131, 115,
];

fn obfuscate(data: &[u8]) -> Vec<u8> {
    data.iter()
        .enumerate()
        .map(|(i, &b)| {
            b ^ KEYSTREAM[i % KEYSTREAM.len()] ^ ((i as u8).wrapping_mul(31))
        })
        .collect()
}

/// FNV-1a 64-bit (dipakai juga di src/mpv.rs — implementasi harus sama).
fn fnv1a(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn rust_array(bytes: &[u8]) -> String {
    let mut s = String::from("&[");
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str(&b.to_string());
    }
    s.push(']');
    s
}

fn rust_u8_array32(bytes: &[u8; 32]) -> String {
    let mut s = String::from("[");
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str(&b.to_string());
    }
    s.push(']');
    s
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed=nextplay-api-key.txt");
    println!("cargo:rerun-if-changed=mpv/libmpv-2.dll");
    println!("cargo:rerun-if-changed=build.rs");

    // 1. Key tertanam (obfuskasi) — baris pertama file, dipangkas.
    let key_path = manifest.join("nextplay-api-key.txt");
    let key = fs::read_to_string(&key_path)
        .ok()
        .and_then(|c| {
            let k = c.lines().next().unwrap_or("").trim().to_string();
            if k.is_empty() {
                None
            } else {
                Some(k)
            }
        })
        .unwrap_or_default();
    let key_obf = obfuscate(key.as_bytes());
    // Vektor uji: bila algoritma build.rs dan main.rs drift, unit test
    // di main.rs (yang mendekode vektor ini) akan gagal di `cargo test`.
    let test_obf = obfuscate(b"NEXTPLAY-TEST-VECTOR");

    // 2. Hash + panjang DLL (0 bila file tidak ada — mis. build non-Windows
    //    tanpa DLL di repo; ekstraksi runtime akan dilewati). Bila file
    //    tidak ada, konstanta unduhan memakai nilai terverifikasi
    //    MPV_DOWNLOAD_* di atas (exe kecil mengunduh DLL yang sama).
    let dll_path = manifest.join("mpv").join("libmpv-2.dll");
    let (dll_fnv, dll_sha256, dll_len, dll_zstd_len, dl_fnv, dl_sha256, dl_len) =
        match fs::read(&dll_path) {
        Ok(bytes) => {
            let fnv = fnv1a(&bytes);
            // SHA-256 dihitung dari byte yang sama yang dikompres —
            // satu sumber kebenaran untuk konstanta tertanam + unduhan.
            use sha2::{Digest, Sha256};
            let sha256: [u8; 32] = Sha256::digest(&bytes).into();
            let len = bytes.len() as u64;
            // Kompres sekali saat build (rerun-if-changed di atas menjaga
            // agar ini hanya jalan bila DLL berubah; ~75 dtk untuk 123 MB).
            // Level 19 = titik temu ukuran/waktu; dekompres runtime ~0,5 dtk.
            let compressed = zstd::bulk::compress(&bytes, 19)
                .expect("gagal mengompres libmpv-2.dll dengan zstd");
            let zstd_len = compressed.len() as u64;
            let out_dir = std::env::var("OUT_DIR").unwrap();
            fs::write(
                Path::new(&out_dir).join("libmpv-2.dll.zst"),
                &compressed,
            )
            .unwrap();
            // JANGAN pernah mencetak isi/potongan DLL atau key ke stdout.
            eprintln!(
                "build.rs: libmpv-2.dll {} byte -> zstd level 19 = {} byte",
                len, zstd_len
            );
            (fnv, sha256, len, zstd_len, fnv, sha256, len)
        }
        Err(_) => {
            let out_dir = std::env::var("OUT_DIR").unwrap();
            fs::write(Path::new(&out_dir).join("libmpv-2.dll.zst"), b"").unwrap();
            (
                0u64,
                [0u8; 32],
                0u64,
                0u64,
                MPV_DOWNLOAD_FNV,
                MPV_DOWNLOAD_SHA256,
                MPV_DOWNLOAD_LEN,
            )
        }
    };

    let out = format!(
        "// Generated by build.rs — JANGAN edit manual; berisi key ter-obfuskasi\n\
         // (bukan plaintext) + hash DLL. Jangan pernah mencetak isinya ke log.\n\
         pub const EMBEDDED_API_KEY_OBF: &[u8] = {};\n\
         pub const EMBEDDED_KEY_TEST_VECTOR_OBF: &[u8] = {};\n\
         pub const EMBEDDED_KEY_TEST_VECTOR_PLAIN: &[u8] = b\"NEXTPLAY-TEST-VECTOR\";\n\
         pub const EMBEDDED_MPV_FNV: u64 = {};\n\
         pub const EMBEDDED_MPV_SHA256: [u8; 32] = {};\n\
         pub const EMBEDDED_MPV_LEN: u64 = {};\n\
         pub const EMBEDDED_MPV_ZSTD_LEN: u64 = {};\n\
         pub const MPV_DOWNLOAD_URLS: &[&str] = &[{}];\n\
         pub const MPV_DOWNLOAD_FNV: u64 = {};\n\
         pub const MPV_DOWNLOAD_SHA256: [u8; 32] = {};\n\
         pub const MPV_DOWNLOAD_LEN: u64 = {};\n\
         pub const MPV_DOWNLOAD_ZST_SHA256: [u8; 32] = {};\n",
        rust_array(&key_obf),
        rust_array(&test_obf),
        dll_fnv,
        rust_u8_array32(&dll_sha256),
        dll_len,
        dll_zstd_len,
        MPV_DOWNLOAD_URLS
            .iter()
            .map(|u| format!("\"{u}\""))
            .collect::<Vec<_>>()
            .join(", "),
        dl_fnv,
        rust_u8_array32(&dl_sha256),
        dl_len,
        rust_u8_array32(&MPV_DOWNLOAD_ZST_SHA256),
    );
    let out_dir = std::env::var("OUT_DIR").unwrap();
    fs::write(Path::new(&out_dir).join("embedded.rs"), out).unwrap();
}
