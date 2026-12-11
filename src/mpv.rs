// ============================================================================
// libmpv — pemutar video tertanam (embedded) via render API (software).
// ============================================================================
// libmpv dimuat dinamis saat runtime (dlopen) dari mpv/libmpv-2.dll di
// samping executable (fallback: nama sistem libmpv). Tidak ada dependensi
// link-time ke libmpv, jadi build Windows tidak butuh file .lib/.a.
//
// Video dirender oleh mpv ke buffer RGBA di memori (MPV_RENDER_API_TYPE_SW),
// lalu buffer itu diubah menjadi Slint Image dan ditampilkan DI DALAM
// jendela aplikasi (bukan jendela mpv terpisah). Audio ditangani langsung
// oleh mpv.
//
// Konstanta di bawah diambil dari mpv/client.h + mpv/render.h (build
// shinchiro 20261204); JANGAN ubah tanpa memeriksa header itu lagi.
// ============================================================================

use libloading::Library;
use slint::Weak;
use std::ffi::{c_char, c_double, c_int, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

// ============================================================================
// DLL tertanam (exe tunggal, Windows) — lihat build.rs.
// ============================================================================
// libmpv TIDAK bisa di-static-link (mpv/ffmpeg adalah library dinamis),
// jadi ada dua varian distribusi (lihat build.rs + README):
//   - Exe tunggal: DLL ditanam ke dalam exe dalam bentuk TERKOMPRES
//     (zstd level 19, dibuat build.rs di OUT_DIR/libmpv-2.dll.zst —
//     123 MB -> ~38,5 MB), lalu DIDEKOMPRES saat runtime ke cache
//     per-pengguna bila belum ada atau hash-nya berbeda.
//   - Exe kecil: tanpa DLL tertanam; DLL diunduh sekali saat pertama
//     memutar (download_dll_zst, dari URL publik di build.rs) lalu
//     disimpan di cache yang sama.
// Cache per-pengguna: %LOCALAPPDATA%\NextPlay\mpv-<hash>\libmpv-2.dll
// (fallback %TEMP% bila LOCALAPPDATA tidak ada). Dekompresi streaming
// langsung ke file (tidak menahan 123 MB di RAM); hasil diverifikasi
// panjang + hash FNV-1a sebelum dipakai. Folder mpv/ di samping exe
// tetap dikenali sebagai fallback (mis. DLL diperbarui tanpa rebuild).
// Di luar Windows tidak ada byte tertanam yang dipakai saat runtime —
// blob tetap disertakan agar unit test bisa memverifikasi dekompresi
// (binary Linux uji saja, bukan deliverable).
/// Byte DLL libmpv tertanam TERKOMPRES zstd (lihat build.rs).
/// Kosong bila DLL tidak ada saat build.
#[allow(dead_code)] // Dipakai jalur Windows + unit test (di Linux non-test tidak terpakai).
pub const EMBEDDED_DLL_ZSTD: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/libmpv-2.dll.zst"));

/// FNV-1a 64-bit — HARUS sama dengan implementasi di build.rs.
#[allow(dead_code)] // Dipakai jalur Windows + unit test.
pub fn fnv1a(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Direktori cache DLL per-pengguna (Windows): %LOCALAPPDATA%\NextPlay\mpv-<hash>,
/// fallback %TEMP% bila LOCALAPPDATA tidak ada. Di luar Windows: temp_dir.
/// Satu lokasi dipakai jalur ekstrak-tertanam dan jalur unduhan, supaya DLL
/// yang sudah diekstrak/diunduh dipakai ulang tanpa ekstrak/unduh lagi.
/// Alasan LOCALAPPDATA: pembersih temp Windows bisa menghapus cache dan
/// memaksa unduh ulang 38,5 MB; LOCALAPPDATA tidak dibersihkan otomatis.
pub fn dll_cache_dir(fnv: u64) -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.is_empty() {
                return PathBuf::from(local)
                    .join("NextPlay")
                    .join(format!("mpv-{fnv:016x}"));
            }
        }
    }
    std::env::temp_dir()
        .join("NextPlay")
        .join(format!("mpv-{fnv:016x}"))
}

/// Cek file DLL di `path`: panjang + hash FNV-1a harus cocok.
pub fn verify_dll_file(path: &Path, fnv: u64, len: u64) -> bool {
    if len == 0 {
        return false;
    }
    std::fs::read(path)
        .map(|b| b.len() as u64 == len && fnv1a(&b) == fnv)
        .unwrap_or(false)
}

/// Path DLL di cache bila sudah ada dan terverifikasi, None bila belum.
pub fn cached_dll_path(fnv: u64, len: u64) -> Option<PathBuf> {
    if fnv == 0 || len == 0 {
        return None;
    }
    let path = dll_cache_dir(fnv).join("libmpv-2.dll");
    if verify_dll_file(&path, fnv, len) {
        Some(path)
    } else {
        None
    }
}

/// Path DLL hasil unduhan di cache (bila sudah terunduh + terverifikasi).
/// Hanya bermakna bila build menanam konstanta unduhan (exe kecil).
#[allow(dead_code)] // Dipakai jalur Windows + unit test.
pub fn downloaded_dll_path() -> Option<PathBuf> {
    cached_dll_path(crate::MPV_DOWNLOAD_FNV, crate::MPV_DOWNLOAD_LEN)
}

/// Pastikan file di `dir/libmpv-2.dll` berisi tepat `bytes` (panjang +
/// hash cocok); bila belum ada / berbeda, tulis ulang. Mengembalikan path
/// bila file akhir terverifikasi, None bila tidak bisa ditulis/diverifikasi.
#[allow(dead_code)] // Dipakai jalur Windows + unit test.
pub fn ensure_extracted(bytes: &[u8], fnv: u64, len: u64, dir: &Path) -> Option<PathBuf> {
    if bytes.is_empty() || len == 0 {
        return None;
    }
    let path = dir.join("libmpv-2.dll");
    if verify_dll_file(&path, fnv, len) {
        return Some(path);
    }
    if std::fs::create_dir_all(dir).is_err() {
        return None;
    }
    if std::fs::write(&path, bytes).is_err() {
        return None;
    }
    if verify_dll_file(&path, fnv, len) {
        Some(path)
    } else {
        let _ = std::fs::remove_file(&path);
        None
    }
}

/// Dekompres blob zstd `compressed` ke `dir/libmpv-2.dll` dan verifikasi
/// (panjang + hash FNV-1a harus cocok dengan `fnv`/`len` DLL mentah).
/// Cache yang sudah benar dipakai ulang tanpa dekompres. Dekompresi
/// streaming ke file `.tmp` lalu di-rename — bila gagal / terpotong,
/// file `.tmp` dibersihkan dan None dikembalikan. Mengembalikan path
/// bila file akhir terverifikasi.
#[allow(dead_code)] // Dipakai jalur Windows + unit test.
pub fn ensure_extracted_zstd(
    compressed: &[u8],
    fnv: u64,
    len: u64,
    dir: &Path,
) -> Option<PathBuf> {
    if compressed.is_empty() || len == 0 {
        return None;
    }
    let path = dir.join("libmpv-2.dll");
    if verify_dll_file(&path, fnv, len) {
        return Some(path);
    }
    if std::fs::create_dir_all(dir).is_err() {
        return None;
    }
    let tmp_path = dir.join("libmpv-2.dll.tmp");
    let out_file = match std::fs::File::create(&tmp_path) {
        Ok(f) => f,
        Err(_) => return None,
    };
    // copy_decode: streaming, satu frame zstd -> file (tanpa menahan
    // 123 MB hasil dekompres di RAM). Terukur: ~0,5 dtk untuk DLL ini.
    let mut writer = std::io::BufWriter::new(out_file);
    if zstd::stream::copy_decode(compressed, &mut writer).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return None;
    }
    if std::io::Write::flush(&mut writer).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return None;
    }
    drop(writer);
    if !verify_dll_file(&tmp_path, fnv, len) {
        let _ = std::fs::remove_file(&tmp_path);
        return None;
    }
    if std::fs::rename(&tmp_path, &path).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return None;
    }
    Some(path)
}

/// Dekompres file .zst di `zst_path` ke `dir/libmpv-2.dll` dan verifikasi
/// (panjang + hash FNV-1a). Dipakai jalur unduhan setelah file .zst
/// selesai diunduh; juga bisa diuji tanpa jaringan. File .zst dibiarkan
/// apa adanya oleh fungsi ini (pemanggil yang menghapusnya).
#[allow(dead_code)] // Dipakai jalur unduhan + unit test.
pub fn extract_zst_file(zst_path: &Path, fnv: u64, len: u64, dir: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(zst_path).ok()?;
    ensure_extracted_zstd(&bytes, fnv, len, dir)
}

/// Hasil unduhan .zst yang berhasil diverifikasi.
// Field dibaca oleh unit test (bukan oleh pemanggil produksi).
#[allow(dead_code)]
pub struct DownloadOutcome {
    /// Path DLL terverifikasi di cache.
    pub path: PathBuf,
    /// Byte .zst yang diunduh pada panggilan ini (0 bila pakai cache).
    pub downloaded_bytes: u64,
}

/// Kegagalan unduhan DLL. `Cancelled` dibedakan supaya pemanggil bisa
/// diam saja (pengguna menutup pemutar saat mengunduh), bukan menampilkan
/// error.
#[derive(Debug)]
pub enum DownloadError {
    Cancelled,
    Failed(String),
}

/// Client HTTP khusus unduhan DLL (timeout total 10 menit — timeout
/// 15 dtk `api_client()` terlalu pendek untuk unduhan 38,5 MB).
/// Proxy sistem (env HTTP_PROXY / HTTPS_PROXY) dipakai otomatis oleh
/// reqwest. Bila `SSL_CERT_FILE` disetel (VM ini / jaringan korporat
/// dengan proxy TLS-intercept), CA tambahan dari file itu ikut
/// dipercaya — perilaku standar curl/Python. Di Windows user variabel
/// ini umumnya tidak ada sehingga tidak berpengaruh.
fn download_client() -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(600))
        .connect_timeout(Duration::from_secs(30))
        .user_agent("NextPlay-Desktop/1.0");
    if let Ok(ca_path) = std::env::var("SSL_CERT_FILE") {
        if let Ok(pem) = std::fs::read(&ca_path) {
            if let Ok(certs) = reqwest::Certificate::from_pem_bundle(&pem) {
                for cert in certs {
                    builder = builder.add_root_certificate(cert);
                }
            }
        }
    }
    builder
        .build()
        .map_err(|e| format!("gagal membuat HTTP client: {e}"))
}

/// Rangkai pesan error reqwest + seluruh rantai penyebabnya, plus
/// klasifikasi penyebabnya.
///
/// `Display` milik `reqwest::Error` hanya mencetak
/// "error sending request for url (...)" dan membuang penyebabnya
/// (DNS / connect / TLS) — persis yang membuat diagnosis bug unduhan
/// DLL 2026-12-11 sulit. Rantai ini yang membedakan "sertifikat tidak
/// cocok" dari "DNS gagal" dan "tidak bisa terhubung".
fn error_chain_text(e: &reqwest::Error) -> String {
    use std::error::Error as _;
    let mut parts: Vec<String> = vec![e.to_string()];
    let mut src = e.source();
    while let Some(s) = src {
        parts.push(s.to_string());
        src = s.source();
    }
    let joined = parts.join(" | ");
    let lower = joined.to_lowercase();
    let kind = if lower.contains("certificate")
        || lower.contains("tls")
        || lower.contains("ssl")
    {
        "sertifikat TLS"
    } else if lower.contains("dns")
        || lower.contains("failed to lookup")
        || lower.contains("name resolution")
    {
        "DNS"
    } else if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("deadline")
    {
        "timeout"
    } else if lower.contains("connection refused") || lower.contains("connect") {
        "tidak bisa terhubung"
    } else {
        "jaringan"
    };
    format!("{joined} (penyebab: {kind})")
}

/// Unduh .zst libmpv dari daftar `urls` (mirror, dicoba berurutan),
/// dekompres + verifikasi (panjang + hash FNV-1a) ke direktori cache
/// `dll_cache_dir(fnv)`, dan kembalikan DLL terverifikasi.
///
/// - Cache yang sudah valid dipakai ulang tanpa mengunduh.
/// - Unduhan ditulis streaming ke file `.zst.tmp` (bukan ke RAM), dengan
///   callback progres `on_progress(downloaded, total)` per chunk;
///   `is_cancelled` diperiksa tiap chunk.
/// - File `.zst` hasil unduhan dihapus setelah dekompres (atau bila gagal).
/// - Gagal (jaringan / HTTP / tidak lengkap / hash tidak cocok /
///   dibatalkan) -> Err, tanpa panic dan tanpa file setengah jadi di cache.
///
/// Client memakai timeout total 10 menit — timeout 15 dtk `api_client()`
/// terlalu pendek untuk unduhan 38,5 MB. Proxy sistem (env HTTP_PROXY /
/// HTTPS_PROXY) dipakai otomatis oleh reqwest.
#[allow(dead_code)] // Dipakai jalur Windows (exe kecil) + unit test.
pub fn download_dll_zst(
    urls: &[&str],
    fnv: u64,
    len: u64,
    on_progress: &dyn Fn(u64, Option<u64>),
    is_cancelled: &dyn Fn() -> bool,
) -> Result<DownloadOutcome, DownloadError> {
    if fnv == 0 || len == 0 || urls.is_empty() || urls.iter().all(|u| u.is_empty()) {
        return Err(DownloadError::Failed(
            "unduhan pemutar tidak tersedia untuk build ini".to_string(),
        ));
    }
    // Cache valid -> pakai ulang, tanpa jaringan.
    if let Some(p) = cached_dll_path(fnv, len) {
        return Ok(DownloadOutcome {
            path: p,
            downloaded_bytes: 0,
        });
    }
    let dir = dll_cache_dir(fnv);
    if std::fs::create_dir_all(&dir).is_err() {
        return Err(DownloadError::Failed(
            "tidak bisa membuat folder cache pemutar".to_string(),
        ));
    }
    let client = download_client().map_err(DownloadError::Failed)?;
    // Coba tiap mirror berurutan; hanya gagal total bila semua gagal.
    // (Kasus 2026-12-11: R2 publik gagal di jaringan user karena
    // sertifikat `*.r2.dev` dicegat, tapi mirror custom domain lolos.)
    let mut attempts: Vec<String> = Vec::new();
    let mut resp: Option<reqwest::blocking::Response> = None;
    for url in urls {
        if url.is_empty() {
            continue;
        }
        match client.get(*url).send() {
            Ok(r) => {
                let status = r.status();
                if status.is_success() {
                    resp = Some(r);
                    break;
                }
                attempts.push(format!("{url}: HTTP {status}"));
            }
            Err(e) => {
                attempts.push(format!("{url}: {}", error_chain_text(&e)));
            }
        }
        if is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
    }
    let mut resp = match resp {
        Some(r) => r,
        None => {
            return Err(DownloadError::Failed(format!(
                "gagal mengunduh pemutar dari semua mirror: {}",
                attempts.join("; ")
            )))
        }
    };
    let total = resp.content_length();
    let zst_tmp = dir.join("libmpv-2.dll.zst.tmp");
    let mut out = match std::fs::File::create(&zst_tmp) {
        Ok(f) => f,
        Err(_) => {
            return Err(DownloadError::Failed(
                "tidak bisa menulis file unduhan".to_string(),
            ))
        }
    };
    // Baca streaming per 64 KB (blocking::Response implements Read):
    // progres per chunk, pembatalan diperiksa tiap chunk.
    use std::io::Read;
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    loop {
        if is_cancelled() {
            drop(out);
            let _ = std::fs::remove_file(&zst_tmp);
            return Err(DownloadError::Cancelled);
        }
        match resp.read(&mut buf) {
            Ok(0) => break, // EOF: unduhan selesai.
            Ok(n) => {
                use std::io::Write;
                downloaded += n as u64;
                if out.write_all(&buf[..n]).is_err() {
                    drop(out);
                    let _ = std::fs::remove_file(&zst_tmp);
                    return Err(DownloadError::Failed(
                        "tidak bisa menulis file unduhan".to_string(),
                    ));
                }
                on_progress(downloaded, total);
            }
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(&zst_tmp);
                return Err(DownloadError::Failed(format!(
                    "unduhan pemutar terputus: {e}"
                )));
            }
        }
    }
    drop(out);
    // Bila server memberi Content-Length, ukuran harus cocok.
    if let Some(t) = total {
        if downloaded != t {
            let _ = std::fs::remove_file(&zst_tmp);
            return Err(DownloadError::Failed(
                "unduhan pemutar tidak lengkap".to_string(),
            ));
        }
    }
    // Dekompres + verifikasi lewat jalur yang sama dengan blob tertanam.
    let path = match extract_zst_file(&zst_tmp, fnv, len, &dir) {
        Some(p) => p,
        None => {
            let _ = std::fs::remove_file(&zst_tmp);
            return Err(DownloadError::Failed(
                "verifikasi pemutar gagal (hash tidak cocok)".to_string(),
            ));
        }
    };
    let _ = std::fs::remove_file(&zst_tmp);
    Ok(DownloadOutcome {
        path,
        downloaded_bytes: downloaded,
    })
}

/// Path DLL hasil ekstrak dari binary (Windows saja).
#[cfg(windows)]
fn embedded_dll_path() -> Option<PathBuf> {
    if crate::EMBEDDED_MPV_LEN == 0 || crate::EMBEDDED_MPV_FNV == 0 {
        return None;
    }
    ensure_extracted_zstd(
        EMBEDDED_DLL_ZSTD,
        crate::EMBEDDED_MPV_FNV,
        crate::EMBEDDED_MPV_LEN,
        &dll_cache_dir(crate::EMBEDDED_MPV_FNV),
    )
}

// --- Konstanta libmpv ---
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
pub const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;
pub const MPV_RENDER_UPDATE_FRAME: u64 = 1;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_DOUBLE: c_int = 5;

pub type MpvHandle = *mut c_void;
pub type MpvRenderContext = *mut c_void;

#[repr(C)]
pub struct MpvRenderParam {
    pub type_: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

type UpdateCallback = extern "C" fn(*mut c_void);

// Tipe fungsi libmpv (tanda tangan dari mpv/client.h + mpv/render.h).
type FnCreate = unsafe extern "C" fn() -> MpvHandle;
type FnInitialize = unsafe extern "C" fn(MpvHandle) -> c_int;
type FnTerminateDestroy = unsafe extern "C" fn(MpvHandle);
type FnSetOptionString = unsafe extern "C" fn(MpvHandle, *const c_char, *const c_char) -> c_int;
type FnCommandString = unsafe extern "C" fn(MpvHandle, *const c_char) -> c_int;
type FnSetPropertyString =
    unsafe extern "C" fn(MpvHandle, *const c_char, *const c_char) -> c_int;
type FnGetProperty = unsafe extern "C" fn(MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnObserveProperty = unsafe extern "C" fn(MpvHandle, u64, *const c_char, c_int) -> c_int;
type FnWaitEvent = unsafe extern "C" fn(MpvHandle, c_double) -> *mut MpvEvent;
type FnErrorString = unsafe extern "C" fn(c_int) -> *const c_char;
type FnRenderCreate =
    unsafe extern "C" fn(*mut MpvRenderContext, MpvHandle, *mut MpvRenderParam) -> c_int;
type FnRenderUpdate = unsafe extern "C" fn(MpvRenderContext) -> u64;
type FnRenderSetUpdateCallback =
    unsafe extern "C" fn(MpvRenderContext, UpdateCallback, *mut c_void);
type FnRenderRender = unsafe extern "C" fn(MpvRenderContext, *mut MpvRenderParam) -> c_int;
type FnRenderFree = unsafe extern "C" fn(MpvRenderContext);

/// API libmpv yang dimuat dinamis. Library disimpan di sini agar simbol
/// fungsi tetap valid selama API dipakai.
pub struct MpvApi {
    _lib: Library,
    create: FnCreate,
    initialize: FnInitialize,
    terminate_destroy: FnTerminateDestroy,
    set_option_string: FnSetOptionString,
    command_string: FnCommandString,
    set_property_string: FnSetPropertyString,
    get_property: FnGetProperty,
    observe_property: FnObserveProperty,
    wait_event: FnWaitEvent,
    error_string: FnErrorString,
    render_create: FnRenderCreate,
    render_update: FnRenderUpdate,
    render_set_update_callback: FnRenderSetUpdateCallback,
    render_render: FnRenderRender,
    render_free: FnRenderFree,
}

impl MpvApi {
    /// Muat libmpv. Urutan kandidat (Windows): DLL hasil ekstrak dari
    /// binary tertanam dulu, lalu DLL hasil unduhan di cache, lalu
    /// mpv/libmpv-2.dll di samping exe, lalu nama sistem. Di luar
    /// Windows: DLL hasil unduhan di cache, folder mpv/ di samping exe,
    /// lalu nama sistem (libmpv.so.*).
    pub fn load() -> Result<Arc<MpvApi>, String> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        #[cfg(windows)]
        if let Some(extracted) = embedded_dll_path() {
            candidates.push(extracted);
        }
        if let Some(downloaded) = downloaded_dll_path() {
            candidates.push(downloaded);
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("mpv").join("libmpv-2.dll"));
                candidates.push(dir.join("libmpv-2.dll"));
            }
        }
        for name in ["libmpv-2.dll", "libmpv.so.2", "libmpv.so.1", "libmpv.so"] {
            candidates.push(PathBuf::from(name));
        }
        let mut last_err = String::new();
        for path in candidates {
            match unsafe { Library::new(&path) } {
                Ok(lib) => return Self::from_library(lib),
                Err(e) => last_err = format!("{e}"),
            }
        }
        Err(format!("libmpv tidak ditemukan ({last_err})"))
    }

    fn from_library(lib: Library) -> Result<Arc<MpvApi>, String> {
        macro_rules! sym {
            ($name:literal, $ty:ty) => {
                unsafe {
                    *lib.get::<$ty>($name)
                        .map_err(|e| format!("simbol {}: {e}", stringify!($name)))?
                }
            };
        }
        let api = MpvApi {
            create: sym!(b"mpv_create", FnCreate),
            initialize: sym!(b"mpv_initialize", FnInitialize),
            terminate_destroy: sym!(b"mpv_terminate_destroy", FnTerminateDestroy),
            set_option_string: sym!(b"mpv_set_option_string", FnSetOptionString),
            command_string: sym!(b"mpv_command_string", FnCommandString),
            set_property_string: sym!(b"mpv_set_property_string", FnSetPropertyString),
            get_property: sym!(b"mpv_get_property", FnGetProperty),
            observe_property: sym!(b"mpv_observe_property", FnObserveProperty),
            wait_event: sym!(b"mpv_wait_event", FnWaitEvent),
            error_string: sym!(b"mpv_error_string", FnErrorString),
            render_create: sym!(b"mpv_render_context_create", FnRenderCreate),
            render_update: sym!(b"mpv_render_context_update", FnRenderUpdate),
            render_set_update_callback: sym!(
                b"mpv_render_context_set_update_callback",
                FnRenderSetUpdateCallback
            ),
            render_render: sym!(b"mpv_render_context_render", FnRenderRender),
            render_free: sym!(b"mpv_render_context_free", FnRenderFree),
            _lib: lib,
        };
        Ok(Arc::new(api))
    }

    fn err_str(&self, code: c_int) -> String {
        if code >= 0 {
            return String::new();
        }
        let ptr = unsafe { (self.error_string)(code) };
        if ptr.is_null() {
            return format!("mpv error {code}");
        }
        unsafe {
            std::ffi::CStr::from_ptr(ptr)
                .to_string_lossy()
                .into_owned()
        }
    }

    fn check(&self, code: c_int) -> Result<(), String> {
        if code < 0 {
            Err(self.err_str(code))
        } else {
            Ok(())
        }
    }
}

/// Status frame yang dibagikan antara callback update libmpv, thread render,
/// dan thread event.
pub struct FrameState {
    dirty: Mutex<bool>,
    dirty_cv: Condvar,
    aspect: Mutex<Option<f64>>,
}

impl FrameState {
    fn new() -> Self {
        FrameState {
            dirty: Mutex::new(false),
            dirty_cv: Condvar::new(),
            aspect: Mutex::new(None),
        }
    }

    fn mark_dirty(&self) {
        let mut d = self.dirty.lock().unwrap();
        *d = true;
        self.dirty_cv.notify_one();
    }

    fn wake(&self) {
        self.mark_dirty();
    }

    /// Ukuran render dari aspek video (maks 960 px di sisi panjang).
    fn render_size(&self) -> (u32, u32) {
        match *self.aspect.lock().unwrap() {
            Some(a) if a < 1.0 => (540, 960),
            _ => (960, 540),
        }
    }
}

/// Callback dari libmpv saat ada frame baru (dipanggil dari thread internal
/// libmpv; hanya menandai dirty — render dilakukan thread render).
extern "C" fn render_update_callback(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let state = unsafe { &*(ctx as *const FrameState) };
    state.mark_dirty();
}

/// Pembungkus pointer mentah libmpv agar bisa dikirim ke thread pekerja.
/// Aman karena akses ke handle/render context hanya dari thread event dan
/// render yang ditentukan, dan keduanya dimusnahkan setelah thread di-join.
struct SendPtr<T>(*mut T);
unsafe impl<T> Send for SendPtr<T> {}

/// Pemutar video tertanam. Memegang handle libmpv (raw pointer) + thread.
/// Semua akses ke handle dilakukan dari thread yang sudah ditentukan
/// (event/render/UI) dan handle dimusnahkan hanya setelah kedua thread
/// di-join, jadi aman dikirim antar thread.
pub struct Player {
    api: Arc<MpvApi>,
    handle: MpvHandle,
    render_ctx: MpvRenderContext,
    frame_state: Arc<FrameState>,
    stop: Arc<AtomicBool>,
    event_thread: Option<std::thread::JoinHandle<()>>,
    render_thread: Option<std::thread::JoinHandle<()>>,
    pub duration: Arc<Mutex<Option<f64>>>,
    pub position: Arc<Mutex<f64>>,
    pub paused: Arc<AtomicBool>,
    last_seek: Arc<Mutex<Instant>>,
}

unsafe impl Send for Player {}

impl Player {
    /// Buat pemutar baru dan mulai memuat URL stream. UI pemutar (overlay)
    /// ditampilkan oleh pemanggil; frame pertama muncul begitu mpv merender.
    /// `start_pos` (detik, 0 = dari awal) dipakai untuk "Lanjutkan
    /// Menonton" (resume); `subtitle_url` (VTT, bila ada) dimuat via
    /// `sub-add` agar tombol CC di bar pemutar bisa menampilkan subtitle.
    pub fn start(
        api: Arc<MpvApi>,
        ui_weak: Weak<crate::AppWindow>,
        url: &str,
        start_pos: f64,
        subtitle_url: Option<&str>,
    ) -> Result<Player, String> {
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("mpv_create gagal".to_string());
        }
        let set_opt = |name: &str, value: &str| -> Result<(), String> {
            let n = CString::new(name).unwrap();
            let v = CString::new(value).unwrap();
            api.check(unsafe { (api.set_option_string)(handle, n.as_ptr(), v.as_ptr()) })
        };
        // vo=libmpv WAJIB untuk render API; config=no agar perilaku deterministik.
        set_opt("vo", "libmpv")?;
        set_opt("config", "no")?;
        set_opt("hwdec", "no")?;
        set_opt("audio-display", "no")?;
        // Resume: mulai dari posisi tersimpan (hanya bila > 5 detik).
        if start_pos > 5.0 {
            set_opt("start", &format!("{start_pos:.1}"))?;
        }
        api.check(unsafe { (api.initialize)(handle) })?;

        // Render context (software).
        let api_type = CString::new("sw").unwrap();
        let mut render_ctx: MpvRenderContext = std::ptr::null_mut();
        let mut create_params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                type_: 0,
                data: std::ptr::null_mut(),
            },
        ];
        api.check(unsafe {
            (api.render_create)(&mut render_ctx, handle, create_params.as_mut_ptr())
        })?;

        // Amati properti pemutaran.
        let observe = |userdata: u64, name: &str, format: c_int| {
            let n = CString::new(name).unwrap();
            unsafe { (api.observe_property)(handle, userdata, n.as_ptr(), format) }
        };
        observe(1, "time-pos", MPV_FORMAT_DOUBLE);
        observe(2, "duration", MPV_FORMAT_DOUBLE);
        observe(3, "pause", MPV_FORMAT_FLAG);
        observe(4, "eof-reached", MPV_FORMAT_FLAG);

        let frame_state = Arc::new(FrameState::new());
        unsafe {
            (api.render_set_update_callback)(
                render_ctx,
                render_update_callback,
                Arc::as_ptr(&frame_state) as *mut c_void,
            );
        }

        let stop = Arc::new(AtomicBool::new(false));
        let duration = Arc::new(Mutex::new(None));
        let position = Arc::new(Mutex::new(0.0));
        let paused = Arc::new(AtomicBool::new(false));

        let event_thread = {
            let api = Arc::clone(&api);
            let stop = Arc::clone(&stop);
            let ui_weak = ui_weak.clone();
            let duration = Arc::clone(&duration);
            let position = Arc::clone(&position);
            let paused = Arc::clone(&paused);
            let frame_state = Arc::clone(&frame_state);
            let handle_ptr = SendPtr(handle);
            std::thread::spawn(move || {
                event_loop(
                    api,
                    handle_ptr,
                    stop,
                    ui_weak,
                    duration,
                    position,
                    paused,
                    frame_state,
                )
            })
        };
        let render_thread = {
            let api = Arc::clone(&api);
            let stop = Arc::clone(&stop);
            let ui_weak = ui_weak.clone();
            let frame_state = Arc::clone(&frame_state);
            let ctx_ptr = SendPtr(render_ctx);
            std::thread::spawn(move || {
                render_loop(api, ctx_ptr, stop, ui_weak, frame_state)
            })
        };

        // Muat file (URL stream bertoken dari API).
        let cmd =
            CString::new(format!("loadfile {url}")).map_err(|_| "URL tidak valid".to_string())?;
        let rc = unsafe { (api.command_string)(handle, cmd.as_ptr()) };
        if rc < 0 {
            stop.store(true, Ordering::Relaxed);
            frame_state.wake();
            let _ = event_thread.join();
            let _ = render_thread.join();
            unsafe { (api.render_free)(render_ctx) };
            unsafe { (api.terminate_destroy)(handle) };
            return Err(format!("loadfile gagal: {}", api.err_str(rc)));
        }
        // Subtitle (VTT) bila ada: muat sebagai track tambahan; gagal
        // memuat subtitle tidak menggagalkan pemutaran video.
        if let Some(sub_url) = subtitle_url {
            if !sub_url.is_empty() {
                let sub_cmd = CString::new(format!("sub-add {sub_url} auto"));
                if let Ok(c) = sub_cmd {
                    unsafe { (api.command_string)(handle, c.as_ptr()) };
                }
            }
        }

        Ok(Player {
            api,
            handle,
            render_ctx,
            frame_state,
            stop,
            event_thread: Some(event_thread),
            render_thread: Some(render_thread),
            duration,
            position,
            paused,
            last_seek: Arc::new(Mutex::new(Instant::now() - Duration::from_secs(10))),
        })
    }

    pub fn set_paused(&self, paused: bool) {
        let v = CString::new(if paused { "yes" } else { "no" }).unwrap();
        let n = CString::new("pause").unwrap();
        unsafe { (self.api.set_property_string)(self.handle, n.as_ptr(), v.as_ptr()) };
    }

    /// Balik status jeda; mengembalikan status baru (true = dijeda).
    pub fn toggle_pause(&self) -> bool {
        let now = !self.paused.load(Ordering::Relaxed);
        self.set_paused(now);
        now
    }

    /// Seek absolut (detik). Di-throttle: abaikan bila <300ms sejak seek
    /// terakhir atau target <1 detik dari posisi saat ini (mencegah umpan
    /// balik dari slider yang diperbarui programatik).
    pub fn seek(&self, seconds: f64) {
        let mut last = self.last_seek.lock().unwrap();
        if last.elapsed() < Duration::from_millis(300) {
            return;
        }
        let pos = *self.position.lock().unwrap();
        if (seconds - pos).abs() < 1.0 {
            return;
        }
        *last = Instant::now();
        let cmd = CString::new(format!("seek {seconds:.2} absolute")).unwrap();
        unsafe { (self.api.command_string)(self.handle, cmd.as_ptr()) };
    }

    /// Tampilkan / sembunyikan subtitle (tombol CC di bar pemutar).
    pub fn set_sub_visibility(&self, visible: bool) {
        let v = CString::new(if visible { "yes" } else { "no" }).unwrap();
        let n = CString::new("sub-visibility").unwrap();
        unsafe { (self.api.set_property_string)(self.handle, n.as_ptr(), v.as_ptr()) };
    }

    /// Hentikan pemutaran dan bebaskan semua sumber daya libmpv.
    /// Urutan penting: gabung thread dulu, lalu bebas render context,
    /// baru musnahkan handle.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.frame_state.wake();
        if let Some(t) = self.event_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.render_thread.take() {
            let _ = t.join();
        }
        unsafe { (self.api.render_free)(self.render_ctx) };
        unsafe { (self.api.terminate_destroy)(self.handle) };
    }
}

fn get_property_double(api: &MpvApi, handle: MpvHandle, name: &str) -> Option<f64> {
    let n = CString::new(name).unwrap();
    let mut out: c_double = 0.0;
    let rc = unsafe {
        (api.get_property)(
            handle,
            n.as_ptr(),
            MPV_FORMAT_DOUBLE,
            &mut out as *mut c_double as *mut c_void,
        )
    };
    if rc < 0 {
        None
    } else {
        Some(out)
    }
}

#[allow(clippy::too_many_arguments)]
fn event_loop(
    api: Arc<MpvApi>,
    handle: SendPtr<c_void>,
    stop: Arc<AtomicBool>,
    ui_weak: Weak<crate::AppWindow>,
    duration: Arc<Mutex<Option<f64>>>,
    position: Arc<Mutex<f64>>,
    paused: Arc<AtomicBool>,
    frame_state: Arc<FrameState>,
) {
    let handle = handle.0;
    let mut last_time_sent = Instant::now() - Duration::from_secs(10);
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let ev_ptr = unsafe { (api.wait_event)(handle, 0.1) };
        if ev_ptr.is_null() {
            continue;
        }
        let ev = unsafe { &*ev_ptr };
        match ev.event_id {
            MPV_EVENT_SHUTDOWN => break,
            MPV_EVENT_FILE_LOADED | MPV_EVENT_VIDEO_RECONFIG => {
                if let Some(aspect) = get_property_double(&api, handle, "video-params/aspect") {
                    if aspect > 0.0 {
                        *frame_state.aspect.lock().unwrap() = Some(aspect);
                        frame_state.mark_dirty();
                    }
                }
            }
            MPV_EVENT_END_FILE => {
                let ui_weak = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_player_paused(true);
                        ui.set_player_status("Video selesai.".into());
                    }
                });
            }
            MPV_EVENT_PROPERTY_CHANGE => {
                if ev.data.is_null() {
                    continue;
                }
                let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
                if prop.name.is_null() || prop.data.is_null() {
                    continue;
                }
                let name = unsafe {
                    std::ffi::CStr::from_ptr(prop.name)
                        .to_string_lossy()
                        .into_owned()
                };
                match (name.as_str(), prop.format) {
                    ("time-pos", MPV_FORMAT_DOUBLE) => {
                        let v = unsafe { *(prop.data as *const c_double) };
                        *position.lock().unwrap() = v;
                        if last_time_sent.elapsed() >= Duration::from_millis(500) {
                            last_time_sent = Instant::now();
                            let dur = *duration.lock().unwrap();
                            let ui_weak = ui_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_weak.upgrade() {
                                    ui.set_player_time(format_time_range(v, dur).into());
                                    if let Some(d) = dur {
                                        if d > 0.0 {
                                            ui.set_player_progress(
                                                (v / d).clamp(0.0, 1.0) as f32,
                                            );
                                        }
                                    }
                                }
                            });
                        }
                    }
                    ("duration", MPV_FORMAT_DOUBLE) => {
                        let v = unsafe { *(prop.data as *const c_double) };
                        *duration.lock().unwrap() = Some(v);
                        let pos = *position.lock().unwrap();
                        let ui_weak = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak.upgrade() {
                                ui.set_player_time(format_time_range(pos, Some(v)).into());
                            }
                        });
                    }
                    ("pause", MPV_FORMAT_FLAG) => {
                        let v = unsafe { *(prop.data as *const c_int) } != 0;
                        paused.store(v, Ordering::Relaxed);
                        let ui_weak = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak.upgrade() {
                                ui.set_player_paused(v);
                                // Jangan timpa status loading / "Video selesai.".
                                if !ui.get_player_loading()
                                    && ui.get_player_status().as_str() != "Video selesai."
                                {
                                    ui.set_player_status(if v {
                                        "Dijeda".into()
                                    } else {
                                        "Memutar".into()
                                    });
                                }
                            }
                        });
                    }
                    ("eof-reached", MPV_FORMAT_FLAG) => {
                        let v = unsafe { *(prop.data as *const c_int) } != 0;
                        if v {
                            let ui_weak = ui_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_weak.upgrade() {
                                    ui.set_player_paused(true);
                                    ui.set_player_status("Video selesai.".into());
                                }
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn render_loop(
    api: Arc<MpvApi>,
    render_ctx: SendPtr<c_void>,
    stop: Arc<AtomicBool>,
    ui_weak: Weak<crate::AppWindow>,
    frame_state: Arc<FrameState>,
) {
    let render_ctx = render_ctx.0;
    let format = CString::new("rgba").unwrap();
    let mut first_frame = true;
    loop {
        // Tunggu frame baru.
        {
            let mut dirty = frame_state.dirty.lock().unwrap();
            while !*dirty {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let (guard, _timeout) = frame_state
                    .dirty_cv
                    .wait_timeout(dirty, Duration::from_millis(200))
                    .unwrap();
                dirty = guard;
            }
            *dirty = false;
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let flags = unsafe { (api.render_update)(render_ctx) };
        if flags & MPV_RENDER_UPDATE_FRAME == 0 {
            continue;
        }
        let (w, h) = frame_state.render_size();
        // Render LANGSUNG ke SharedPixelBuffer Slint (0 salinan CPU):
        // mpv menulis frame ke memori buffer; buffer itu lalu dipindah
        // ke thread UI sebagai Image. Sebelumnya ada 2 salinan penuh
        // per frame (surface.data.clone() ~2 MB + clone_from_slice).
        // `new` mengisi-nol buffer (~2 MB memset) lalu mpv menimpa
        // seluruhnya; `make_mut_bytes` tidak menyalin karena buffer
        // baru dibuat (refcount 1). Buffer dibuat baru tiap frame
        // karena Image yang sedang tampil masih memegang buffer lama
        // (memakai ulang buffer yang sama = race dengan UI).
        let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
        let rc = {
            let bytes = buf.make_mut_bytes();
            let ptr = bytes.as_mut_ptr() as *mut c_void;
            let mut size = [w as c_int, h as c_int];
            let mut stride = (w * 4) as c_int;
            let mut params = [
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_SW_SIZE,
                    data: size.as_mut_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_SW_FORMAT,
                    data: format.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_SW_STRIDE,
                    data: &mut stride as *mut c_int as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_SW_POINTER,
                    data: ptr,
                },
                MpvRenderParam {
                    type_: 0,
                    data: std::ptr::null_mut(),
                },
            ];
            unsafe { (api.render_render)(render_ctx, params.as_mut_ptr()) }
        };
        if rc < 0 {
            continue;
        }
        let is_first = first_frame;
        if is_first {
            first_frame = false;
        }
        let ui_weak = ui_weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_player_frame(slint::Image::from_rgba8(buf));
                if is_first {
                    // Frame pertama tiba: loading selesai -> "Memutar".
                    ui.set_player_loading(false);
                    ui.set_player_status("Memutar".into());
                }
            }
        });
    }
}

/// Format detik -> "mm:ss" (atau "h:mm:ss" bila >= 1 jam).
pub fn format_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "--:--".to_string();
    }
    let total = secs as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// "posisi / durasi"; durasi None -> "--:--".
pub fn format_time_range(pos: f64, dur: Option<f64>) -> String {
    let d = dur.map(format_time).unwrap_or_else(|| "--:--".to_string());
    format!("{} / {}", format_time(pos), d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_matches_known_vectors() {
        // Vektor uji FNV-1a 64-bit (offset basis + "a").
        assert_eq!(fnv1a(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a(b"libmpv-2.dll"), fnv1a(b"libmpv-2.dll"));
        assert_ne!(fnv1a(b"libmpv-2.dll"), fnv1a(b"libmpv-2.dlX"));
    }

    #[test]
    fn ensure_extracted_writes_and_reuses_verified_copy() {
        let dir = std::env::temp_dir().join(format!(
            "nextplay-test-extract-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bytes = b"DLL-PALSU-UNTUK-UJI-EKSTRAK";
        let hash = fnv1a(bytes);
        let len = bytes.len() as u64;
        // Tulis pertama kali.
        let p1 = ensure_extracted(bytes, hash, len, &dir).expect("ekstrak pertama");
        assert_eq!(std::fs::read(&p1).unwrap(), bytes);
        // Panggilan kedua memakai ulang tanpa menulis ulang.
        let p2 = ensure_extracted(bytes, hash, len, &dir).expect("ekstrak kedua");
        assert_eq!(p1, p2);
        // File rusak -> ditulis ulang dan terverifikasi lagi.
        std::fs::write(&p1, b"RUSAK").unwrap();
        let p3 = ensure_extracted(bytes, hash, len, &dir).expect("ekstrak setelah rusak");
        assert_eq!(std::fs::read(&p3).unwrap(), bytes);
        // Byte kosong / panjang 0 -> tidak ada ekstraksi.
        assert!(ensure_extracted(b"", 0, 0, &dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zstd_round_trip_small_payload() {
        // Codec yang sama dengan jalur produksi (build.rs kompres level 19,
        // runtime dekompres streaming). Payload kecil + berulang.
        let payload = b"NextPlay-libmpv-".repeat(1000);
        let compressed = zstd::bulk::compress(&payload, 19).expect("kompres");
        assert!(compressed.len() < payload.len());
        let back = zstd::bulk::decompress(&compressed, payload.len()).expect("dekompres");
        assert_eq!(back, payload);
        // Data terpotong -> dekompres gagal. (Satu byte terbalik di tengah
        // TIDAK selalu gagal tanpa checksum frame — zstd tanpa checksum
        // bisa menghasilkan output salah tanpa error; integritas
        // ujung-ke-ujung dijamin oleh verifikasi hash FNV-1a di
        // ensure_extracted_zstd, bukan oleh codec.)
        let mut truncated = compressed.clone();
        truncated.truncate(truncated.len() / 2);
        assert!(zstd::bulk::decompress(&truncated, payload.len()).is_err());
    }

    #[test]
    fn zstd_embedded_blob_decompresses_to_verified_dll() {
        // Blob zstd ASLI yang tertanam di binary (dibuat build.rs dari
        // mpv/libmpv-2.dll) harus terdekompres menjadi DLL yang hash +
        // panjangnya cocok dengan konstanta build.rs. Ini menguji jalur
        // produksi persis (minus dlopen — DLL Windows tidak bisa
        // dimuat di Linux).
        //
        // Build TANPA DLL tertanam (exe kecil): blob kosong — tes ini
        // dilewati; jalur unduhan diuji terpisah (lihat
        // download_real_zst_* yang di-ignore + QA headless).
        if EMBEDDED_DLL_ZSTD.is_empty() || crate::EMBEDDED_MPV_LEN == 0 {
            eprintln!("zstd_embedded_blob: dilewati (build tanpa DLL tertanam)");
            return;
        }
        use std::time::Instant;
        assert!(!EMBEDDED_DLL_ZSTD.is_empty(), "blob zstd tertanam kosong");
        assert!(crate::EMBEDDED_MPV_LEN > 0, "panjang DLL 0");
        let dir = std::env::temp_dir().join(format!(
            "nextplay-test-zstd-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let start = Instant::now();
        let p1 = ensure_extracted_zstd(
            EMBEDDED_DLL_ZSTD,
            crate::EMBEDDED_MPV_FNV,
            crate::EMBEDDED_MPV_LEN,
            &dir,
        )
        .expect("dekompres blob tertanam");
        let first_secs = start.elapsed().as_secs_f64();
        let bytes = std::fs::read(&p1).unwrap();
        assert_eq!(bytes.len() as u64, crate::EMBEDDED_MPV_LEN);
        assert_eq!(fnv1a(&bytes), crate::EMBEDDED_MPV_FNV);
        eprintln!(
            "zstd: blob {} byte -> DLL {} byte dalam {:.2} dtk (start pertama)",
            EMBEDDED_DLL_ZSTD.len(),
            bytes.len(),
            first_secs
        );
        // Panggilan kedua memakai cache tanpa dekompres (harus cepat).
        let start2 = Instant::now();
        let p2 = ensure_extracted_zstd(
            EMBEDDED_DLL_ZSTD,
            crate::EMBEDDED_MPV_FNV,
            crate::EMBEDDED_MPV_LEN,
            &dir,
        )
        .expect("pakai ulang cache");
        assert_eq!(p1, p2);
        assert!(
            start2.elapsed().as_millis() < 2000,
            "cache kedua lambat: {:?}",
            start2.elapsed()
        );
        // File cache rusak -> didekompres ulang dan terverifikasi lagi.
        std::fs::write(&p1, b"RUSAK").unwrap();
        let p3 = ensure_extracted_zstd(
            EMBEDDED_DLL_ZSTD,
            crate::EMBEDDED_MPV_FNV,
            crate::EMBEDDED_MPV_LEN,
            &dir,
        )
        .expect("dekompres ulang setelah rusak");
        assert_eq!(std::fs::read(&p3).unwrap().len() as u64, crate::EMBEDDED_MPV_LEN);
        // Blob kosong -> tidak ada ekstraksi.
        assert!(ensure_extracted_zstd(b"", 0, 0, &dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_time_helpers() {
        assert_eq!(format_time(0.0), "00:00");
        assert_eq!(format_time(65.0), "01:05");
        assert_eq!(format_time(3661.0), "1:01:01");
        assert_eq!(format_time_range(65.0, Some(120.0)), "01:05 / 02:00");
        assert_eq!(format_time_range(0.0, None), "00:00 / --:--");
    }

    fn unique_test_dir(prefix: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "nextplay-test-{prefix}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn verify_dll_file_accepts_good_and_rejects_bad() {
        let dir = unique_test_dir("verify");
        let _ = std::fs::create_dir_all(&dir);
        let bytes = b"DLL-PALSU-UNTUK-UJI-VERIFIKASI";
        let hash = fnv1a(bytes);
        let len = bytes.len() as u64;
        let path = dir.join("libmpv-2.dll");
        std::fs::write(&path, bytes).unwrap();
        assert!(verify_dll_file(&path, hash, len));
        // Isi rusak -> ditolak.
        std::fs::write(&path, b"RUSAK").unwrap();
        assert!(!verify_dll_file(&path, hash, len));
        // Panjang salah -> ditolak.
        std::fs::write(&path, bytes).unwrap();
        assert!(!verify_dll_file(&path, hash, len + 1));
        // Hash salah -> ditolak.
        assert!(!verify_dll_file(&path, hash ^ 1, len));
        // File tidak ada -> ditolak; panjang 0 -> ditolak.
        assert!(!verify_dll_file(&dir.join("tidak-ada.dll"), hash, len));
        assert!(!verify_dll_file(&path, hash, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dll_cache_dir_has_hash_suffix() {
        let dir = dll_cache_dir(0xd14b86e931341798);
        assert!(dir.ends_with("mpv-d14b86e931341798"));
        assert!(dir.to_string_lossy().contains("NextPlay"));
        // Hash 0 tetap membentuk nama folder yang valid.
        assert!(dll_cache_dir(0).ends_with("mpv-0000000000000000"));
    }

    #[test]
    fn cached_dll_path_round_trip() {
        let bytes = b"DLL-CACHE-UJI";
        let len = bytes.len() as u64;
        let hash = fnv1a(bytes);
        let dir = dll_cache_dir(hash);
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("libmpv-2.dll");
        assert!(cached_dll_path(hash, len).is_none());
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(cached_dll_path(hash, len), Some(path.clone()));
        // Isi rusak -> cache dianggap kosong.
        std::fs::write(&path, b"RUSAK").unwrap();
        assert!(cached_dll_path(hash, len).is_none());
        // Konstanta kosong -> tidak ada cache.
        assert!(cached_dll_path(0, 0).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_zst_file_round_trip_without_network() {
        // Paruh pasca-unduhan (dekompres file .zst + verifikasi) diuji
        // tanpa jaringan: buat .zst lokal, ekstrak, periksa isinya.
        let dir = unique_test_dir("zstfile");
        let _ = std::fs::create_dir_all(&dir);
        let payload = b"DLL-PALSU-DARI-FILE-ZST-".repeat(200);
        let hash = fnv1a(&payload);
        let len = payload.len() as u64;
        let compressed = zstd::bulk::compress(&payload, 19).expect("kompres");
        let zst_path = dir.join("libmpv-2.dll.zst");
        std::fs::write(&zst_path, &compressed).unwrap();
        let out_dir = dir.join("cache");
        let p = extract_zst_file(&zst_path, hash, len, &out_dir).expect("ekstrak");
        assert_eq!(std::fs::read(&p).unwrap(), payload);
        // Hash salah -> ekstraksi gagal dan tidak ada file hasil.
        let out_dir2 = dir.join("cache-salah-hash");
        assert!(extract_zst_file(&zst_path, hash ^ 1, len, &out_dir2).is_none());
        assert!(!out_dir2.join("libmpv-2.dll").exists());
        // File .zst rusak -> gagal (pakai cache kosong yang baru, supaya
        // tidak tertolong oleh DLL valid dari ekstraksi sebelumnya).
        std::fs::write(&zst_path, b"bukan-zstd").unwrap();
        let out_dir3 = dir.join("cache-rusak");
        assert!(extract_zst_file(&zst_path, hash, len, &out_dir3).is_none());
        assert!(!out_dir3.join("libmpv-2.dll").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Unduhan .zst ASLI dari URL publik (R2) — butuh jaringan + proxy
    /// bila di VM. Dijalankan eksplisit: `cargo test --release
    /// download_real_zst -- --ignored`. Membuktikan ujung-ke-ujung:
    /// GET 200 -> streaming -> dekompres -> hash cocok dengan konstanta
    /// build.rs. Bukan bagian dari `cargo test` biasa (lambat, ~38 MB).
    #[test]
    #[ignore]
    fn download_real_zst_from_r2() {
        // Bersihkan cache dulu supaya panggilan pertama benar-benar
        // mengunduh (tes idempotent); bersihkan lagi di akhir.
        let cache_dir = dll_cache_dir(crate::MPV_DOWNLOAD_FNV);
        let _ = std::fs::remove_dir_all(&cache_dir);
        let outcome = download_dll_zst(
            crate::MPV_DOWNLOAD_URLS,
            crate::MPV_DOWNLOAD_FNV,
            crate::MPV_DOWNLOAD_LEN,
            &|downloaded, total| {
                if let Some(t) = total {
                    eprintln!("unduh {downloaded}/{t}");
                }
            },
            &|| false,
        )
        .expect("unduhan .zst asli");
        assert_eq!(outcome.downloaded_bytes, 38_460_608);
        let bytes = std::fs::read(&outcome.path).unwrap();
        assert_eq!(bytes.len() as u64, crate::MPV_DOWNLOAD_LEN);
        assert_eq!(fnv1a(&bytes), crate::MPV_DOWNLOAD_FNV);
        // File .zst sementara harus sudah dibersihkan.
        assert!(!cache_dir.join("libmpv-2.dll.zst.tmp").exists());
        // Panggilan kedua memakai cache tanpa mengunduh.
        let again = download_dll_zst(
            crate::MPV_DOWNLOAD_URLS,
            crate::MPV_DOWNLOAD_FNV,
            crate::MPV_DOWNLOAD_LEN,
            &|_, _| {},
            &|| false,
        )
        .expect("pakai ulang cache");
        assert_eq!(again.downloaded_bytes, 0);
        assert_eq!(again.path, outcome.path);
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    /// Fallback mirror: URL pertama mati (port tertutup -> send error),
    /// URL kedua (custom domain dl.nextplay.my.id) live. Membuktikan
    /// loop mirror bekerja ujung-ke-ujung — persis jalur yang dipakai
    /// user yang jaringannya mencegat `*.r2.dev`.
    /// Dijalankan eksplisit (`cargo test --release
    /// download_falls_back -- --ignored`) — mengunduh ~38 MB.
    #[test]
    #[ignore]
    fn download_falls_back_to_second_url() {
        let cache_dir = dll_cache_dir(crate::MPV_DOWNLOAD_FNV);
        let _ = std::fs::remove_dir_all(&cache_dir);
        let urls = [
            "http://127.0.0.1:9/libmpv-2.dll.zst",
            crate::MPV_DOWNLOAD_URLS[1],
        ];
        let outcome = download_dll_zst(
            &urls,
            crate::MPV_DOWNLOAD_FNV,
            crate::MPV_DOWNLOAD_LEN,
            &|_, _| {},
            &|| false,
        )
        .expect("fallback ke mirror kedua");
        assert_eq!(outcome.downloaded_bytes, 38_460_608);
        let bytes = std::fs::read(&outcome.path).unwrap();
        assert_eq!(bytes.len() as u64, crate::MPV_DOWNLOAD_LEN);
        assert_eq!(fnv1a(&bytes), crate::MPV_DOWNLOAD_FNV);
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    /// Klasifikasi rantai error: koneksi ditolak harus dikenali sebagai
    /// "tidak bisa terhubung", bukan sekadar "error sending request".
    #[test]
    fn error_chain_classifies_connection_refused() {
        let client = download_client().expect("client");
        let err = client
            .get("http://127.0.0.1:9/tes")
            .send()
            .expect_err("port 9 tertutup, harus gagal");
        let text = error_chain_text(&err);
        assert!(text.contains("tidak bisa terhubung"), "{text}");
        assert!(text.contains("127.0.0.1:9"), "{text}");
    }
}
