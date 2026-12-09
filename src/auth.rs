// ============================================================================
// Login Google (SSO) untuk NextPlay Desktop — RFC 8252, alur loopback.
// ============================================================================
// Cara website login (diverifikasi dari repo drama-app +
// konfigurasi GoTrue di VPS):
//   - GoTrue: https://api.nextplay.my.id/auth/v1
//   - Website: GET {auth}/auth/v1/authorize?provider=google&redirect_to=...
//     (alur IMPLICIT: token di fragment URL, dibaca JavaScript di halaman
//     callback). Alur implicit TIDAK bisa dipakai aplikasi desktop karena
//     fragment URL tidak pernah sampai ke HTTP listener lokal.
//   - Aplikasi ini memakai alur PKCE: authorize dengan code_challenge
//     (S256) -> GoTrue redirect ke http://127.0.0.1:8765/callback?code=...
//     -> tukar code + code_verifier di /auth/v1/token?grant_type=pkce.
//     GoTrue v2.197.0 menerima code_challenge di /authorize (terverifikasi
//     live: 302 ke accounts.google.com) dan mengabaikan param `state`
//     dari klien (state di URL Google selalu UUID buatan GoTrue) — jadi
//     pengikat keamanan di sini adalah PKCE (code tanpa verifier tidak
//     bisa ditukar), bukan state. Listener hanya berjalan selama login
//     berlangsung (maks 5 menit).
//   - Referer TIDAK dipakai sebagai pengaman: browser nyata mengirim
//     `Referer: https://accounts.google.com/` pada rantai redirect OAuth,
//     sehingga callback sah sempat ditolak listener lama (cek Referer
//     hanya menerima api.nextplay.my.id / kosong) — terkonfirmasi
//     2026-12-05 lewat uji curl (403 DENIED pada code yang valid).
//     Pengikat keamanan adalah PKCE + listener sekali pakai yang hanya
//     hidup sebentar. Callback yang ditolak/gagal dicatat (alasan +
//     asal Referer saja, TANPA nilai code/token) di file
//     `nextplay-login-debug.log` di samping exe.
//   - URI loopback http://127.0.0.1:8765/callback SUDAH masuk
//     GOTRUE_URI_ALLOW_LIST (ditambahkan 2026-12-05; GoTrue di-restart).
//   - Endpoint token GoTrue bisa dipanggil tanpa header apikey
//     (terverifikasi live: grant password palsu -> 422 GoTrue,
//     refresh_token palsu -> 400 GoTrue).
//
// Token TIDAK PERNAH dicetak ke log. Sesi disimpan di file
// `nextplay-session.json` di samping executable (mode 600 di Unix).
// ============================================================================

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const AUTH_BASE: &str = "https://api.nextplay.my.id/auth/v1";
pub const LOOPBACK_PORT: u16 = 8765;
pub const LOOPBACK_CALLBACK: &str = "http://127.0.0.1:8765/callback";
pub const SESSION_FILENAME: &str = "nextplay-session.json";

/// Sesi login pengguna (GoTrue). `expires_at` = detik Unix saat
/// access_token kedaluwarsa (GoTrue: 3600 detik).
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: u64,
    pub email: String,
}

impl Session {
    /// Kedaluwarsa (dengan margin 60 detik agar refresh sempat jalan).
    pub fn is_expired(&self) -> bool {
        now_unix() + 60 >= self.expires_at
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Direktori executable (fallback: direktori kerja saat ini).
fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

pub fn session_path() -> PathBuf {
    match exe_dir() {
        Some(dir) => dir.join(SESSION_FILENAME),
        None => PathBuf::from(SESSION_FILENAME),
    }
}

/// Baca sesi tersimpan; None bila file tidak ada / rusak / kosong.
pub fn load_session() -> Option<Session> {
    let content = std::fs::read_to_string(session_path()).ok()?;
    let sess: Session = serde_json::from_str(&content).ok()?;
    if sess.access_token.is_empty() || sess.refresh_token.is_empty() {
        return None;
    }
    Some(sess)
}

/// Simpan sesi ke file lokal (mode 600 di Unix).
pub fn save_session(sess: &Session) -> Result<(), String> {
    let json = serde_json::to_string(sess).map_err(|e| format!("sesi: {e}"))?;
    let path = session_path();
    std::fs::write(&path, json).map_err(|e| format!("simpan sesi: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Hapus file sesi tersimpan.
pub fn delete_session() {
    let _ = std::fs::remove_file(session_path());
}

// ---------------------------------------------------------------------------
// PKCE (RFC 7636)
// ---------------------------------------------------------------------------

/// String acak dari karakter unreserved (untuk code_verifier).
fn random_unreserved(n: usize) -> String {
    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut bytes = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|b| CHARSET[(*b as usize) % CHARSET.len()] as char)
        .collect()
}

/// code_verifier baru (64 karakter) + code_challenge S256-nya.
pub fn new_pkce() -> (String, String) {
    let verifier = random_unreserved(64);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

/// URL authorize GoTrue untuk login Google (dibuka di browser sistem).
pub fn authorize_url(code_challenge: &str) -> String {
    let mut url = reqwest::Url::parse(&format!("{AUTH_BASE}/authorize"))
        .expect("URL authorize GoTrue tidak valid");
    url.query_pairs_mut()
        .append_pair("provider", "google")
        .append_pair("redirect_to", LOOPBACK_CALLBACK)
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256");
    url.to_string()
}

// ---------------------------------------------------------------------------
// Pertukaran token dengan GoTrue
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
    user: Option<UserJson>,
}

#[derive(Deserialize)]
struct UserJson {
    email: Option<String>,
}

/// Pesan error GoTrue: {"msg": "..."}.
fn gotrue_error(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("msg")
                .and_then(|m| m.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "respons GoTrue tak dikenal".to_string())
}

fn token_request(
    client: &reqwest::blocking::Client,
    grant_type: &str,
    body: serde_json::Value,
) -> Result<TokenResponse, String> {
    let resp = client
        .post(format!("{AUTH_BASE}/token?grant_type={grant_type}"))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .map_err(|e| format!("jaringan GoTrue: {e}"))?;
    let status = resp.status();
    let text = resp.text().map_err(|e| format!("baca respons GoTrue: {e}"))?;
    if !status.is_success() {
        return Err(gotrue_error(&text));
    }
    serde_json::from_str::<TokenResponse>(&text)
        .map_err(|e| format!("respons token tak dikenal: {e}"))
}

/// Body request penukaran code PKCE. GoTrue mengharuskan field
/// `auth_code` (bukan `code`) — dengan `code` GoTrue menjawab 400
/// "both auth code and code verifier should be non-empty", jadi
/// penukaran selalu gagal.
fn pkce_exchange_body(code: &str, verifier: &str) -> serde_json::Value {
    serde_json::json!({"auth_code": code, "code_verifier": verifier})
}

/// Tukar authorization code (PKCE) menjadi sesi.
pub fn exchange_code(
    client: &reqwest::blocking::Client,
    code: &str,
    verifier: &str,
) -> Result<Session, String> {
    let token = match token_request(client, "pkce", pkce_exchange_body(code, verifier)) {
        Ok(t) => {
            log_auth_event("penukaran code berhasil");
            t
        }
        Err(e) => {
            // `e` hanya berisi pesan GoTrue (`msg`) / pesan jaringan —
            // tidak pernah nilai code/token.
            log_auth_event(&format!("penukaran code gagal: {e}"));
            return Err(e);
        }
    };
    let mut email = token
        .user
        .and_then(|u| u.email)
        .unwrap_or_default();
    if email.is_empty() {
        // Cadangan: ambil email dari /user bila respons token tak membawanya.
        email = fetch_user_email(client, &token.access_token).unwrap_or_default();
    }
    Ok(Session {
        access_token: token.access_token,
        refresh_token: token.refresh_token,
        expires_at: now_unix() + token.expires_in,
        email,
    })
}

/// Perbarui access token memakai refresh token. GoTrue bisa merotasi
/// refresh token — pakai yang baru bila ada, bila tidak pertahankan lama.
pub fn refresh_session(
    client: &reqwest::blocking::Client,
    sess: &Session,
) -> Result<Session, String> {
    log_auth_event("refresh token: percobaan refresh (token akses kedaluwarsa/ditolak)");
    let token = match token_request(
        client,
        "refresh_token",
        serde_json::json!({"refresh_token": sess.refresh_token}),
    ) {
        Ok(t) => {
            log_auth_event("refresh token: berhasil, sesi diperbarui");
            t
        }
        Err(e) => {
            // `e` hanya pesan GoTrue (`msg`) / jaringan — tanpa nilai token.
            log_auth_event(&format!("refresh token: GAGAL: {e}"));
            return Err(e);
        }
    };
    let email = token
        .user
        .and_then(|u| u.email)
        .unwrap_or_else(|| sess.email.clone());
    Ok(Session {
        access_token: token.access_token,
        refresh_token: if token.refresh_token.is_empty() {
            sess.refresh_token.clone()
        } else {
            token.refresh_token
        },
        expires_at: now_unix() + token.expires_in,
        email,
    })
}

/// Ambil email pengguna dari /auth/v1/user.
pub fn fetch_user_email(
    client: &reqwest::blocking::Client,
    access_token: &str,
) -> Result<String, String> {
    let resp = client
        .get(format!("{AUTH_BASE}/user"))
        .header("Authorization", format!("Bearer {access_token}"))
        .send()
        .map_err(|e| format!("jaringan GoTrue: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GoTrue HTTP {}", resp.status()));
    }
    let body: serde_json::Value = resp
        .json()
        .map_err(|e| format!("respons user tak dikenal: {e}"))?;
    body.get("email")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "email tidak ada di respons".to_string())
}

/// Cabut sesi di GoTrue (best-effort; abaikan hasilnya).
pub fn revoke_token(client: &reqwest::blocking::Client, access_token: &str) {
    let _ = client
        .post(format!("{AUTH_BASE}/logout"))
        .header("Authorization", format!("Bearer {access_token}"))
        .send();
}

// ---------------------------------------------------------------------------
// Listener loopback: tunggu redirect GoTrue berisi ?code=...
// ---------------------------------------------------------------------------

const SUCCESS_HTML: &str = r#"<!DOCTYPE html><html lang="id"><head><meta charset="utf-8"><title>Login berhasil — NextPlay</title></head><body style="font-family:sans-serif;background:#0F1115;color:#F9FAFB;text-align:center;padding:64px 16px"><h1>Login berhasil</h1><p>Kamu sudah masuk. Kembali ke aplikasi NextPlay — tab ini boleh ditutup.</p></body></html>"#;

/// Ditampilkan bila Google mengembalikan `error` (mis. pengguna
/// membatalkan login di halaman Google).
const DENIED_GOOGLE_HTML: &str = r#"<!DOCTYPE html><html lang="id"><head><meta charset="utf-8"><title>Login dibatalkan — NextPlay</title></head><body style="font-family:sans-serif;background:#0F1115;color:#F9FAFB;text-align:center;padding:64px 16px"><h1>Login dibatalkan di Google</h1><p>Login Google dibatalkan atau ditolak di halaman Google. Tab ini boleh ditutup; coba lagi dari aplikasi bila perlu.</p></body></html>"#;

/// Ditampilkan bila callback sampai tanpa `code` maupun `error`
/// (request tidak lengkap / bukan dari alur login) — penolakan di sisi
/// aplikasi, dibedakan dari pembatalan di Google.
const DENIED_APP_HTML: &str = r#"<!DOCTYPE html><html lang="id"><head><meta charset="utf-8"><title>Login gagal diproses — NextPlay</title></head><body style="font-family:sans-serif;background:#0F1115;color:#F9FAFB;text-align:center;padding:64px 16px"><h1>Login gagal diproses</h1><p>Aplikasi menerima callback tanpa kode login. Tab ini boleh ditutup; coba lagi dari aplikasi. Bila terus gagal, kirim file nextplay-login-debug.log di samping aplikasi.</p></body></html>"#;

/// File log diagnostik login (di samping exe). Berisi alasan
/// penolakan/kegagalan callback + asal Referer SAJA — TIDAK PERNAH
/// nilai code/token/key.
pub const LOGIN_DEBUG_LOG: &str = "nextplay-login-debug.log";

fn login_debug_log_path() -> PathBuf {
    match exe_dir() {
        Some(dir) => dir.join(LOGIN_DEBUG_LOG),
        None => PathBuf::from(LOGIN_DEBUG_LOG),
    }
}

/// Tulis satu baris diagnostik login ke file lokal (append).
/// `msg` tidak boleh berisi nilai code/token/key. Publik agar jalur
/// refresh token di main.rs juga bisa mencatat percobaan + hasilnya
/// (sukses/gagal + pesan GoTrue) ke file diagnostik yang sama.
pub fn log_auth_event(msg: &str) {
    let line = format!("[{}] {}\n", now_unix(), msg);
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(login_debug_log_path())
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Ambil asal (host) dari nilai header Referer — hanya untuk log.
/// URL lengkap tidak dicatat (bisa berisi parameter sensitif).
fn referer_origin(referer: &str) -> String {
    let r = referer.trim();
    let after_scheme = r.split("://").nth(1).unwrap_or(r);
    let host = after_scheme.split('/').next().unwrap_or("");
    if host.is_empty() {
        "tidak-dikenal".to_string()
    } else {
        host.to_string()
    }
}

/// Ambil nilai header Referer dari request HTTP mentah (bila ada).
fn request_referer(req: &str) -> Option<String> {
    req.lines()
        .find(|l| l.to_ascii_lowercase().starts_with("referer:"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_string())
}

/// Ambil nilai satu parameter query dari target request (mis. "/callback?code=...").
fn query_param(target: &str, name: &str) -> Option<String> {
    let query = target.split_once('?')?.1;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == name {
                return Some(url_decode(v));
            }
        }
    }
    None
}

/// Decode persen sederhana (%XX + '+' -> spasi).
fn url_decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Jalankan listener loopback sekali; tunggu redirect GoTrue.
/// Mengembalikan authorization code, atau error (timeout 5 menit,
/// login ditolak di Google, port sudah dipakai). Menjawab request
/// browser dengan halaman sukses/penolakan yang sederhana.
///
/// Keamanan: pengikatnya adalah PKCE (code tanpa code_verifier tidak
/// bisa ditukar) + listener sekali pakai yang hanya hidup selama login
/// berlangsung. Referer TIDAK diperiksa — browser nyata mengirim
/// `Referer: https://accounts.google.com/` pada rantai redirect OAuth,
/// dan memeriksa Referer justru menolak callback yang sah. Callback
/// yang ditolak/gagal dicatat di `nextplay-login-debug.log` (alasan +
/// asal Referer saja, tanpa nilai code/token).
pub fn wait_for_code() -> Result<String, String> {
    let listener = TcpListener::bind(("127.0.0.1", LOOPBACK_PORT))
        .map_err(|e| format!("tidak bisa membuka port {LOOPBACK_PORT}: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("listener gagal: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        if Instant::now() > deadline {
            log_auth_event("timeout: tidak ada callback dalam 5 menit");
            return Err("waktu login habis (5 menit) — coba lagi".to_string());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let line = req.lines().next().unwrap_or("");
                let target = line.split_whitespace().nth(1).unwrap_or("");
                let referer = request_referer(&req)
                    .map(|r| referer_origin(&r))
                    .unwrap_or_else(|| "tanpa-referer".to_string());
                let (status, body, outcome) = if let Some(code) = query_param(target, "code") {
                    log_auth_event(&format!("code diterima (referer: {referer})"));
                    ("HTTP/1.1 200 OK", SUCCESS_HTML.to_string(), Some(Ok(code)))
                } else if let Some(err) = query_param(target, "error") {
                    log_auth_event(&format!(
                        "login dibatalkan di Google: error={err} (referer: {referer})"
                    ));
                    (
                        "HTTP/1.1 200 OK",
                        DENIED_GOOGLE_HTML.to_string(),
                        Some(Err(format!("login dibatalkan di Google ({err})"))),
                    )
                } else {
                    log_auth_event(&format!(
                        "callback ditolak aplikasi: tanpa code/error (referer: {referer})"
                    ));
                    (
                        "HTTP/1.1 400 Bad Request",
                        DENIED_APP_HTML.to_string(),
                        None,
                    )
                };
                let resp = format!(
                    "{status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                if let Some(result) = outcome {
                    return result;
                }
                // Request lain (mis. favicon, callback tanpa code): tetap menunggu.
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(format!("listener gagal: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn pkce_challenge_matches_sha256() {
        let (verifier, challenge) = new_pkce();
        assert_eq!(verifier.len(), 64);
        assert!(verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b)));
        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert_eq!(challenge, expected);
        assert_eq!(challenge.len(), 43); // base64url dari 32 byte SHA-256
    }

    #[test]
    fn authorize_url_matches_website_pattern() {
        let (_, challenge) = new_pkce();
        let url = authorize_url(&challenge);
        assert!(url.starts_with("https://api.nextplay.my.id/auth/v1/authorize?"));
        assert!(url.contains("provider=google"));
        assert!(url.contains("redirect_to=http%3A%2F%2F127.0.0.1%3A8765%2Fcallback"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains(&format!("code_challenge={challenge}")));
    }

    #[test]
    fn pkce_exchange_body_uses_auth_code() {
        // Regresi 2026-12-05: body lama memakai field `code` sehingga
        // GoTrue selalu menjawab 400 "both auth code and code verifier
        // should be non-empty". Grant PKCE GoTrue mengharuskan `auth_code`.
        let body = pkce_exchange_body("SOMECODE", "SOMEVERIFIER");
        assert_eq!(body["auth_code"], "SOMECODE");
        assert_eq!(body["code_verifier"], "SOMEVERIFIER");
        assert!(
            body.get("code").is_none(),
            "body penukaran tidak boleh berisi field `code`, dapat: {body}"
        );
    }

    #[test]
    fn loopback_listener_accepts_code_any_referer_and_distinguishes_denials() {
        // Skenario 1: code dengan Referer accounts.google.com — kasus nyata
        // yang dulu ditolak listener lama (403 DENIED). Harus diterima.
        let handle = std::thread::spawn(|| wait_for_code());
        std::thread::sleep(Duration::from_millis(300));
        let mut good = TcpStream::connect(("127.0.0.1", LOOPBACK_PORT)).unwrap();
        good.write_all(b"GET /callback?code=GOOGLECODE HTTP/1.1\r\nHost: 127.0.0.1\r\nReferer: https://accounts.google.com/\r\n\r\n")
            .unwrap();
        let mut buf = [0u8; 4096];
        let n = good.read(&mut buf).unwrap_or(0);
        let resp = String::from_utf8_lossy(&buf[..n]).into_owned();
        assert!(
            resp.contains("200 OK"),
            "code dgn Referer Google harus 200, dapat: {resp}"
        );
        assert!(resp.contains("Login berhasil"));
        assert_eq!(handle.join().unwrap().unwrap(), "GOOGLECODE");

        // Skenario 2: error=access_denied — pembatalan di Google.
        // Halaman + pesan error harus menyebut Google.
        let handle = std::thread::spawn(|| wait_for_code());
        std::thread::sleep(Duration::from_millis(300));
        let mut denied = TcpStream::connect(("127.0.0.1", LOOPBACK_PORT)).unwrap();
        denied
            .write_all(b"GET /callback?error=access_denied HTTP/1.1\r\nHost: 127.0.0.1\r\nReferer: https://accounts.google.com/\r\n\r\n")
            .unwrap();
        let n = denied.read(&mut buf).unwrap_or(0);
        let resp = String::from_utf8_lossy(&buf[..n]).into_owned();
        assert!(
            resp.contains("Login dibatalkan di Google"),
            "error harus tampil halaman dibatalkan di Google, dapat: {resp}"
        );
        let err = handle.join().unwrap().unwrap_err();
        assert!(
            err.contains("dibatalkan di Google"),
            "pesan error harus menyebut Google, dapat: {err}"
        );

        // Skenario 3: callback tanpa code/error — 400 + halaman penolakan
        // aplikasi, listener tetap menunggu, lalu code tanpa Referer diterima.
        let handle = std::thread::spawn(|| wait_for_code());
        std::thread::sleep(Duration::from_millis(300));
        let mut junk = TcpStream::connect(("127.0.0.1", LOOPBACK_PORT)).unwrap();
        junk.write_all(b"GET /callback HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let n = junk.read(&mut buf).unwrap_or(0);
        let resp = String::from_utf8_lossy(&buf[..n]).into_owned();
        assert!(
            resp.contains("400 Bad Request"),
            "callback tanpa code harus 400, dapat: {resp}"
        );
        assert!(resp.contains("gagal diproses"));
        let mut good = TcpStream::connect(("127.0.0.1", LOOPBACK_PORT)).unwrap();
        good.write_all(b"GET /callback?code=FAKECODE123 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let _ = good.read(&mut buf);
        assert_eq!(handle.join().unwrap().unwrap(), "FAKECODE123");
    }
}
