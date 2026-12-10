# NextPlay Desktop

Aplikasi desktop NextPlay — Short Drama, Drama Series & Movie — dibangun dengan
Rust + Slint (native UI, tanpa WebView).

> **Fokus Windows.** Build yang dibagikan adalah Windows (`nextplay.exe`).
> Kode tetap cross-platform, tetapi ronde ini tidak ada build Linux.

## Menjalankan (Windows)

Jalankan `nextplay.exe` (klik ganda). Tidak perlu instalasi. **Cukup satu file
ini saja** — ukuran **63.120.384 byte (~60 MB)**, turun dari 167 MB
(2026-12-06): DLL pemutar video kini disimpan TERKOMPRES (zstd level 19)
di dalam exe, dan binary aplikasi dioptimasi untuk ukuran (`opt-level="z"`,
`strip = true`).

- **Download yang gagal karena ukuran?** Unduh arsipnya saja (lebih kecil):
  **`nextplay.zip` (~47 MB)** — dibuka langsung di Windows tanpa aplikasi
  tambahan — atau **`nextplay.7z` (~43 MB)** (butuh 7-Zip). Keduanya berisi
  `nextplay.exe` + README ini. Bila unduhan masih gagal, kirim pesan error
  persis yang muncul (tangkapan layar lebih baik) — kemungkinan batas
  ukuran/timeout dari layanan pengiriman file, bukan dari exe-nya.
- Folder **`mpv/`** dan file **`nextplay-api-key.txt` tidak lagi diperlukan**
  dan boleh dihapus: DLL `libmpv-2.dll` (123 MB) disimpan terkompres
  (~38,5 MB) di dalam exe, lalu **didekompres sekali** saat aplikasi
  berjalan ke cache `%TEMP%\NextPlay\mpv-<hash>\` bila belum ada (atau bila
  hash-nya berbeda), lalu dimuat dari sana. Dekompres pertama terukur
  ~0,8 detik; start berikutnya memakai cache (tanpa dekompres — hanya
  verifikasi hash, jauh di bawah 2 detik). Jadi start pertama bisa
  terasa ~1 detik lebih lama; start berikutnya normal. Folder `mpv/` di
  samping exe tetap dikenali sebagai cadangan bila ada.
- File sesi (`nextplay-session.json`), riwayat (`nextplay-history.json`),
  dan log (`nextplay-login-debug.log`) tetap dibuat terpisah di samping exe
  (state runtime yang harus bisa ditulis).
- **Jangan membagikan file exe ini ke orang lain**: key yang tertanam hanya
  ter-obfuskasi (bukan enkripsi), jadi dengan usaha key di dalamnya tetap
  bisa diekstrak dari exe yang dibagikan.

## Portal key

Aplikasi memakai portal key API NextPlay yang **tertanam di dalam exe dalam
bentuk ter-obfuskasi** (XOR dengan konstanta compile-time), sehingga `strings`
pada exe tidak menemukan key dalam bentuk plaintext. File
**`nextplay-api-key.txt`** di samping executable **tidak lagi wajib** — file
itu hanya berfungsi sebagai override bila ada (untuk rotasi key tanpa
rebuild; isi file selalu menang atas key tertanam).

- Bila key tertanam maupun file override tidak ada / kosong / tidak terbaca,
  aplikasi tetap berjalan dengan katalog kosong dan menampilkan pesan:
  *"Masukkan portal key di nextplay-api-key.txt di samping aplikasi."*
- Key **tidak pernah** dicetak ke log, dan tidak pernah ditulis di dalam
  kode dalam bentuk plaintext.
- Jangan membagikan file exe ini (lihat batasan di atas) maupun file
  `nextplay-api-key.txt` ke orang lain.

## Redesign — layout sama seperti website NextPlay (2026-12-05)

Tampilan aplikasi mengikuti layout website `nextplay.my.id` (desain visual
tetap: tema gelap + aksen merah; sidebar tetap ada):

- **Beranda** — hero carousel di atas area konten (maks 6 slide, banner
  16:9 dari `banner_local`, auto-advance 9 detik, jeda saat kursor di atas
  hero, badge sumber Viral / Sedang Naik Daun / Paling Populer / Pilihan
  Editor, judul, meta, sinopsis, tombol "Tonton Sekarang" + "Detail Drama",
  indikator pill + counter + prev/next). Sumber hero: fallback otomatis
  viral → trending → populer (bukan daftar kurasi manual website yang
  berubah tiap minggu). Di bawah hero: grid **Semua Koleksi**, lalu
  seksi website berurutan — Viral & Trending, koleksi (Balas Dendam,
  Fantasi, Romansa, Pilihan Editor, Drakor, Film, Film Rating Tinggi),
  Lanjutkan Menonton, Lagi Naik Daun, Video Populer, Film Populer,
  Drakor Populer, Drama Terbaru.
- **Sidebar** dipetakan dari nav header website: Beranda, Semua Koleksi,
  Short Drama, Drama Series, Movie, Viral, Genre, Provider, Daftar Saya,
  Riwayat, pencarian, login/logout.
- **Detail film** — dibangun ulang 2026-12-06 mengikuti mockup HTML
  pengguna (bukan dari website): hero 450px dengan backdrop + poster
  192×288 + judul + rating bintang IMDb + sinopsis singkat + tombol
  **Mulai menonton** / **Trailer** / **Daftar Saya** / **Bagikan**, lalu
  tiga kartu (**Informasi Film**, **Sinopsis** dengan tombol
  "Baca Selengkapnya", **Tag & Genre**) dan **Rekomendasi untuk Anda**
  (6 kartu 16/10 + panah geser 2 halaman + "Lihat Semua →" ke daftar
  Movie). Semua nilai dari API live. **Catatan konversi:** file HTML
  **tidak** bisa dikonversi otomatis ke Rust/Slint dan tidak bisa
  dijalankan langsung di aplikasi (tidak ada WebView) — desainnya
  dibangun ulang manual di Slint; ikon SVG diekstrak dari file HTML
  mockup itu sendiri (gaya Feather/stroke, tersimpan di
  `src/assets/icons/`); font Plus Jakarta Sans dibundel
  (`src/assets/fonts/PlusJakartaSans.ttf`). Pill **4K/HD** di mockup
  **dihilangkan** — website tidak menampilkannya dan API tidak punya
  field kualitas, jadi menampilkannya berarti klaim palsu. **Player:**
  saat "Mulai menonton" diklik, area hero berubah menjadi player
  tertanam libmpv (tinggi hero dipertahankan; poster/judul/tombol
  disembunyikan selama memutar; tombol tutup mengembalikan tampilan
  detail). Bila film terkunci (butuh login), hero menampilkan **panel
  gembok** ("Film ini khusus member") dengan tombol "Masuk untuk
  menonton", "Buka di Browser", dan "Tutup" — film tidak lagi langsung
  dibuka di browser. **Trailer** membuka YouTube di browser luar dari
  `omdb_data.youtube_trailer_id` (tombol disembunyikan bila tidak ada
  trailer). **Daftar Saya** toggle watch-later lokal (state aktif
  "Disimpan"). **Bagikan** menyalin URL film
  `https://www.nextplay.my.id/film/<slug>/1` ke clipboard (Windows:
  crate `arboard`; bila clipboard tidak tersedia, toast menampilkan
  link-nya). Lonceng membuka panel "Belum ada notifikasi"; gear membuka
  panel Pengaturan berisi toggle **autoplay** yang sudah ada (bukan
  pengaturan baru). Toast kanan-bawah tampil ~2,8 detik untuk feedback
  Daftar Saya / link disalin. **Perbaikan 2026-12-06:** saklar autoplay
  (panel gear + halaman tonton) sebelumnya hanya mengubah state di
  Rust, tidak menggerakkan saklar di UI — sekarang properti UI ikut
  disinkronkan, jadi saklar benar-benar berpindah dan berubah warna.
- **Detail drama & drakor** — header + daftar episode **datar** seperti
  website (tidak ada konsep season di API maupun website) + aside +
  terkait. Tahun rilis diambil dari judul/slug, negara drakor dari tag.
- **Halaman tonton drama/drakor** — layout 2 kolom seperti website:
  kiri player + info + navigasi episode + subtitle, kanan 390px daftar
  episode datar (auto-scroll ke episode aktif; drakor memakai grid
  nomor). Halaman tonton film satu kolom + info + rekomendasi.
- **Player** — pemutar tertanam di dalam jendela (zona video 16:9, bukan
  overlay layar penuh; fullscreen bila diminta) dengan loading states,
  resume dari posisi tersimpan, countdown autoplay 5 detik ke episode
  berikutnya, toggle autoplay, tombol CC (subtitle), dan **age-gate**
  untuk judul 16+/18+ (konfirmasi sekali per judul, tersimpan selama
  aplikasi berjalan). Tombol cast **dihilangkan** untuk fase ini
  (tombol cast website tidak pernah muncul di perangkat pengguna).
  Pemutaran selalu berhenti dan frame video dibersihkan saat meninggalkan
  halaman tonton/detail (tombol Kembali, Beranda, ganti kategori,
  pencarian, membuka judul lain, menutup player).
- **Lanjutkan Menonton** — riwayat tersimpan lokal di file
  `nextplay-history.json` di samping executable (judul, episode,
  posisi, durasi, cover); posisi diperbarui tiap 2 detik saat memutar.
- Jendela mengikuti ukuran: area konten melebar bila jendela
  diperbesar/di-maximize (grid menambah kolom, hero dan player ikut
  melebar).

## Yang berfungsi

- Katalog asli dari API NextPlay (`https://api.nextplay.my.id`):
  - **Semua** — 16 + 16 + 16 judul di awal; halaman berikutnya lewat
    kontrol halaman (‹ Sebelumnya / Halaman X dari Y / Berikutnya ›).
  - **Short Drama / Drama Series / Movie** — 48 judul per halaman,
    kontrol halaman di bawah grid; filter genre + urutan
    (Standar/Terbaru/Populer/Judul A–Z/Rating — Rating hanya untuk film).
  - **Pencarian** — `GET /api/search?q=<kata>&per_page=48&type=all`,
    aktif bila kata kunci kosong (reset ke daftar kategori) atau minimal
    2 karakter.
  - **Favorit** — filter lokal atas judul yang sudah diambil; favorit hanya
    tersimpan selama aplikasi berjalan (belum disinkronkan).
  - Label header menampilkan jumlah termuat vs total, mis.
    *"48 dari 3.159 judul"* (total dari `pagination.total`).
- **Cover asli.** Poster/cover dimuat dari
  `https://api.nextplay.my.id/api/media/covers/<nama-file>` (dibentuk dari
  `cover_local` API; terverifikasi 200 image/jpeg tanpa key). Cover diunduh
  di thread latar, di-cache di memori; warna flat tetap tampil sebagai
  fallback saat cover belum termuat / gagal. Ikon bintang rating
  disembunyikan bila tidak ada data rating ("–").
- Detail judul + daftar episode lengkap (datar, tanpa batas 8 episode).
- Ikon SVG di seluruh UI — tanpa emoji. Ikon halaman detail film
  diekstrak dari file HTML mockup pengguna (gaya Feather/stroke);
  ikon lain memakai Lucide. Ikon disejajarkan dengan layout Slint
  (`VerticalLayout { alignment: center; }`), tanpa offset x/y manual.
- Pengambilan data di thread latar (UI tidak membeku); bila jaringan/API
  gagal, aplikasi menampilkan pesan singkat di banner status dan tetap
  menunjukkan daftar sebelumnya.

## Putar (Play) — pemutar tertanam di dalam aplikasi

Tombol **Putar** berubah sesuai akses episode:

- **"Putar Episode X di Aplikasi"** — bila API mengembalikan stream URL
  untuk episode itu (episode gratis 1–3 drama/drakor, atau episode 4+ /
  film bila sudah login Google). Video diputar **tertanam di dalam
  jendela aplikasi** (bukan jendela baru): libmpv render API (software)
  → frame RGBA → gambar Slint, dengan kontrol Slint (tombol jeda/lanjut,
  slider seek, tampilan waktu, tombol tutup, tombol CC, fullscreen).
  Audio ditangani langsung oleh mpv. Di halaman detail film, player
  muncul **di dalam hero** (menggantikan backdrop/poster/judul selama
  memutar); di halaman tonton drama/drakor, player ada di kolom kiri
  dengan daftar episode di kanan.
- **"Putar Episode X di Browser"** — bila episode terkunci (episode 4+
  drama/drakor) atau bila pemutar tidak tersedia / gagal. Halaman tonton
  dibuka di browser sistem, tempat login website NextPlay pengguna
  berlaku, lengkap dengan keterangan status di aplikasi. **Film yang
  terkunci tidak lagi langsung dibuka di browser** — mulai 2026-12-06
  film terkunci menampilkan panel gembok di hero halaman detail (dengan
  tombol "Buka di Browser" di dalam panel itu).

Pola URL browser (diverifikasi dari halaman live `nextplay.my.id`):

- Short drama: `https://www.nextplay.my.id/watch/<slug>/<episode>`
- Drama series: `https://www.nextplay.my.id/drakor/<slug>/<episode>`
- Film: `https://www.nextplay.my.id/film/<slug>/1`

Stream URL diambil segar dari endpoint episode saat Putar ditekan
(cache akses berlaku 10 menit; token stream ~30 menit). Bila libmpv tidak
bisa dimuat (baik dari DLL tertanam maupun folder `mpv/` di samping exe),
aplikasi tidak crash — ia membuka browser dan menjelaskan alasannya di
banner status.

## Login Google

Tombol **Login dengan Google** ada di sidebar (bawah). Login memakai
Google SSO lewat browser sistem **sekali saja** (alur loopback RFC 8252
+ PKCE):

1. Klik tombol — browser terbuka ke halaman login Google.
2. Pilih akun Google — browser menampilkan "Login berhasil" dan boleh
   ditutup; aplikasi menerima sesi.
3. Setelah itu aplikasi **tidak pernah membuka browser lagi** untuk
   login: sesi tersimpan di file **`nextplay-session.json`** di samping
   executable dan diperbarui diam-diam (refresh token) saat startup
   maupun saat Putar ditekan.

Yang dibuka login di aplikasi:

- **Episode 4+ drama/drakor dan semua film bisa diputar tertanam di
  aplikasi** (sesi login membuka paywall website lewat header Bearer).
  Tanpa login, episode 4+ drama/drakor tetap dibuka di browser,
  sedangkan film menampilkan panel gembok di hero detail (dengan tombol
  "Buka di Browser" di panel itu).
- Email akun yang login tampil di sidebar; tombol **Keluar** menghapus
  sesi (file sesi dihapus, token dicabut di server).

Catatan:

- File `nextplay-session.json` berisi token login — jangan dibagikan,
  seperti file key.
- Bila sesi berakhir (mis. token dicabut), aplikasi menampilkan pesan
  dan kembali ke keadaan belum login; silakan login lagi.
- Login pertama membutuhkan koneksi ke `api.nextplay.my.id/auth/v1`
  dan browser sistem. Bila browser tidak terbuka, periksa banner status
  untuk pesan kesalahannya.
- **Perbaikan 2026-12-05:** login pertama sempat gagal dengan halaman
  "Login dibatalkan" padahal Google sudah mengeluarkan kode. Penyebabnya
  listener lama menolak callback yang Referer-nya
  `accounts.google.com` — browser nyata mengirim Referer itu pada rantai
  redirect OAuth. Sekarang callback diterima apa pun Referer-nya;
  pengaman yang dipakai adalah PKCE (code tanpa verifier tidak bisa
  ditukar). Bila login gagal, alasannya dicatat di file
  **`nextplay-login-debug.log`** di samping executable (hanya alasan +
  asal Referer, tanpa nilai code/token) — kirim isi file itu bila meminta
  bantuan.
- **Perbaikan 2026-12-06 (episode 4 tetap terkunci padahal sudah login):**
  penyebabnya cache akses episode yang basi — daftar episode yang diambil
  sebagai tamu (episode 4+ terkunci) dipakai ulang saat pindah episode
  tanpa pernah mengirim Bearer / me-refresh token. Sekarang: cache tamu
  untuk episode terkunci tidak dipakai bila sesi login ada; pindah episode
  selalu me-refresh token kedaluwarsa lalu mengulang request dengan
  Bearer; bila Bearer ditolak (401) token di-refresh paksa dan request
  diulang sekali. Percobaan refresh + hasil akses episode dicatat di
  **`nextplay-login-debug.log`** (sukses/gagal + pesan GoTrue, tanpa nilai
  token/key) — bila episode 4 masih terkunci setelah login, kirim isi
  file itu.

## Batasan yang perlu diketahui

- **Kunci sistem & paywall.** Aplikasi memakai kunci sistem "NextPlay
  Desktop" (kuota unlimited, katalog/metadata/pencarian lengkap). Kunci
  sistem **tidak** membuka episode 4+ maupun film di respons API — itu
  keputusan API (`portal_paid_access()` mengembalikan false untuk kunci
  sistem). Tanpa login, episode 4+ drama/drakor tetap dibuka di browser
  dan film menampilkan panel gembok di hero detail, tempat paywall
  website berlaku. Ini bukan bug aplikasi.
  **Login dengan Google** (lihat bagian di atas) membuka episode
  tersebut untuk diputar tertanam di aplikasi.
- **Favorit belum tersimpan permanen** dan belum tersinkron ke akun.
- **Tahun rilis** diambil dari judul/slug (pola `(YYYY)` atau
  `-YYYY`); bila tidak ada, pill tahun tidak tampil.
- **Rating** memakai `rating_average` bila > 0, lalu `imdb_rating`, lalu
  "–" bila keduanya kosong.
- Sinopsis memakai `description` API apa adanya — untuk sebagian judul
  isinya hanya judul itu sendiri.
- **Jendela dibuka di ukuran 1024×748** (minimum 1024×680) — perbesar /
  maximize sendiri bila mau tampilan lebih lebar; konten ikut melebar.

## Build dari source (Windows)

### Persiapan clone baru (sekali saja)

Repo ini sengaja **tidak** berisi tiga hal berikut — siapkan dulu sebelum
build pertama:

1. **Font** `src/assets/fonts/PlusJakartaSans.ttf` — unduh Plus Jakarta
   Sans (Regular) dari Google Fonts dan simpan sebagai file itu. Tanpa
   file ini build gagal (Slint mengimpor font saat compile).
2. **DLL pemutar** `mpv/libmpv-2.dll` — unduh build mpv Windows
   (mis. rilis shinchiro `mpv-winbuild-cmake` di GitHub), ekstrak
   `libmpv-2.dll` ke folder `mpv/`. Build tetap jalan tanpa DLL ini:
   exe hasil build menjadi **exe kecil** (~24 MB) yang mengunduh DLL
   saat pertama memutar (lihat "Exe kecil + unduhan DLL" di bawah).
3. **Portal key** `nextplay-api-key.txt` (opsional saat build) — bila
   tidak ada, key tertanam kosong dan aplikasi memakai file key di
   samping exe saat runtime. File ini **tidak pernah** di-commit.

```sh
cargo build --release --target x86_64-pc-windows-gnu
# -> target/x86_64-pc-windows-gnu/release/nextplay.exe
```

Butuh Rust 1.100.1+ dan linker MinGW `x86_64-w64-mingw32-gcc` (sudah
diatur di `.cargo/config.toml`). Build target 0 warning. DLL pemutar
`libmpv-2.dll` (build shinchiro mpv-winbuild-cmake 20261204, 123.031.552
byte, sudah stripped — `strip` tidak mengurangi lagi) **tertanam di
dalam exe dalam bentuk terkompres zstd level 19** (~38,5 MB; dibuat
`build.rs` dengan crate `zstd`, ditulis ke `OUT_DIR/libmpv-2.dll.zst`);
saat runtime didekompres streaming ke cache
`%LOCALAPPDATA%\NextPlay\mpv-<hash>\` (fallback `%TEMP%` bila
LOCALAPPDATA tidak ada) dan dimuat dinamis dari sana (dlopen), jadi
build tidak butuh file `.lib`/`.a`. Hasil dekompres diverifikasi panjang
+ hash FNV-1a sebelum dipakai. Portal key dibaca saat build dari
`nextplay-api-key.txt` dan disimpan ter-obfuskasi di dalam exe
(`build.rs`, tidak pernah dicetak); file key yang sama tetap berfungsi
sebagai override saat runtime.
Profil release: `opt-level = "z"`, `strip = true` (LTO /
`codegen-units = 1` sengaja tidak dipakai — risiko OOM saat link di VM
RAM ketat). Hasil build: satu file
`target/x86_64-pc-windows-gnu/release/nextplay.exe` (**63.120.384 byte,
~60 MB**; sebelumnya 167.141.401 byte). Arsip unduhan:
`nextplay.zip` ~47 MB (deflate) dan `nextplay.7z` ~43 MB (LZMA2).

### Exe kecil + unduhan DLL saat pertama memutar

Build **tanpa** `mpv/libmpv-2.dll` menghasilkan exe kecil (~24 MB)
yang tidak menanam DLL. Saat pertama kali memutar, aplikasi mengunduh
file `libmpv-2.dll.zst` (~38,5 MB) dari hosting NextPlay (R2,
`https://pub-f60d397782494b2daf5adc841d1c40f3.r2.dev/libmpv-2.dll.zst`),
lalu mendekompres + memverifikasinya (panjang 123.031.552 byte +
hash FNV-1a) sebelum dipakai. Detail perilaku:

- **Progres:** status pemutar menampilkan "Mengunduh pemutar… x%"
  selama unduhan; menutup panel pemutar membatalkan unduhan.
- **Cache:** DLL tersimpan di `%LOCALAPPDATA%\NextPlay\mpv-<hash>\`
  (fallback `%TEMP%`) — pemutaran berikutnya tidak mengunduh lagi.
  Satu lokasi cache dipakai exe tunggal (ekstrak) dan exe kecil
  (unduhan).
- **Gagal / offline:** panel menampilkan pesan Indonesia + ajakan
  tekan Putar lagi untuk mencoba; di luar mode tonton, video dibuka
  di browser seperti bila mpv tidak ditemukan. Tidak ada crash.
- **Fallback:** folder `mpv/libmpv-2.dll` di samping exe tetap
  dikenali dan dipakai sebelum mengunduh — letakkan DLL di sana
  untuk memutar tanpa internet.
- **Keamanan:** hanya DLL yang panjang + hash-nya cocok dengan
  konstanta build (`build.rs`) yang dipakai; unduhan yang hash-nya
  tidak cocok dibuang. URL + hash di `build.rs` hanya boleh diubah
  bila file DLL di-host berubah (ukur ulang ketiganya sekaligus).

## Verifikasi pemutar (headless, VM)

Jalur render software libmpv divalidasi dengan probe sementara (bukan
bagian aplikasi): `mpv::Player::start` pada file MP4 drakor episode 1
(139 MB, durasi 44:24) di bawah Xvfb — frame RGBA 960×540 sampai ke
Slint Image dan posisi pemutaran maju (11,81 dtk dalam 12 dtk uji).
`mpv` CLI juga memutar 30 frame dari file yang sama tanpa error.
Pemutaran nyata di Windows (jaringan + audio + tampilan) tetap butuh uji
pengguna — VM tidak bisa menguji streaming jaringan (proxy egress
memutus TLS ffmpeg) maupun audio.

**Verifikasi 2026-12-06 (exe terkompres zstd):** `cargo test --release`
13/13 lolos, termasuk `zstd_embedded_blob_decompresses_to_verified_dll`
— blob zstd 38.460.608 byte terdekompres menjadi DLL 123.031.552 byte
yang hash + panjangnya cocok, dalam 0,78 dtk (start pertama); start
berikutnya memakai cache (tanpa dekompres, hanya verifikasi hash).
Uji Xvfb dari direktori bersih (tanpa file key, tanpa folder `mpv/`):
katalog termuat penuh ("48 dari 3.159 judul", tanpa banner key hilang)
dan Mata X-Ray Menembus Hatimu Episode 1 memutar (frame + waktu maju
00:04 → 00:13 / 02:57). Bukti: `qa/10-clean-dir-catalog-zstd.png`,
`qa/11-watch-playing-a.png`, `qa/12-watch-playing-b.png`. Catatan uji:
**klik mouse via `xdotool` di Xvfb mendarat TEPAT di posisi yang diminta**
(kalibrasi 2026-12-06; catatan lama "mendarat ~20px di atas, kompensasi
+20px Y" sudah terbukti salah untuk setup ini); ketikan keyboard
XTest tidak sampai ke aplikasi — keterbatasan lingkungan uji, bukan bug
aplikasi.

**Verifikasi halaman detail film 2026-12-06 (I Am Legend, tamu/belum
login, Xvfb):** hero + poster + rating ★ 7.2 (889,896) + 3 kartu +
rekomendasi 6 kartu 16/10 tampil sesuai mockup (bukti:
`qa/13-film-detail-full-page.png`, pembanding mockup
`qa/20-mockup-reference.png`). Tombol teruji: Daftar Saya (→ "Disimpan"
+ toast), Bagikan (toast berisi link film), Baca Selengkapnya
(mengembang + "Sembunyikan"), lonceng (panel "Belum ada notifikasi."),
gear (panel Pengaturan + toggle autoplay), Mulai menonton sebagai tamu
(→ panel gembok di hero + tombol "Tutup" kembali ke detail;
`qa/17-lock-panel-guest.png`), panah rekomendasi (halaman 1 ⇄ 2,
`qa/14-rec-page2.png`), Lihat Semua (→ daftar Movie;
`qa/15-see-all-movie-list.png`), Kembali (→ kembali ke daftar Movie;
`qa/16-back-to-movie-list.png`). Belum teruji di VM (butuh Windows +
login): pemutaran film tertanam di hero dengan sesi login, Trailer
membuka YouTube, dan Bagikan via clipboard Windows (arboard).
Pelajaran Slint yang dicatat di kode: `content-x` ScrollView bernilai
**negatif** saat digeser ke kanan (terikat ke nilai ScrollBar yang
dijepit ke `[-maximum, 0]`); ScrollView butuh tinggi eksplisit agar
kartu 16/10 tidak terpotong; TouchArea inline di blok detail film
tidak ter-hit-test dengan benar — dipakai komponen (`HeroCircleButton`,
`FilmRecHeader`).
