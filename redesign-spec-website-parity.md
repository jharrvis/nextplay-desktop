# Spesifikasi Redesign — Paritas Layout Website NextPlay

**Tujuan:** aplikasi desktop Rust + Slint di `~/workspace/rust-velostream` dibuat **alur dan layout-nya SAMA PERSIS**
dengan website NextPlay (https://www.nextplay.my.id).
**Desain visual TETAP seperti sekarang** (tema gelap, aksen merah, gaya yang sudah ada — sudah mirip website).
Yang disamakan adalah **layout**: urutan seksi, posisi elemen, lebar kolom, dan alur halaman.

- **Tanggal riset:** 2026-12-05 (data live saat itu; total katalog bisa berubah)
- **Sumber:** HTML live situs + kode repo `jharrvis/drama-app` (branch `master`) + respons live API
  `https://api.nextplay.my.id` (pakai system key; nilai key tidak dicantumkan di sini)
- **Sifat dokumen:** riset READ-ONLY. Tidak ada kode yang diubah, tidak ada build, tidak ada perubahan
  database/GoTrue/live site selama riset ini.
- **Konvensi penanda:**
  - ✅ = tersedia di API / terkonfirmasi dari kode website
  - ⚠️ = ada di website tapi TIDAK ada field-nya di API (dihitung/diturunkan di sisi client, atau statis)
  - ❓ = belum terkonfirmasi (tidak ketemu di sumber yang dibaca — jangan ditebak)

---

## 0. Peta situs website (ringkas)

| Rute website | Halaman | Komponen utama (repo) |
|---|---|---|
| `/` | Beranda | `src/app/page.tsx` + `src/app/home-sections.tsx` + `src/components/home/hero-carousel.tsx` |
| `/drama/[slug]` | Detail drama | `src/app/drama/[slug]/page.tsx` |
| `/watch/[slug]/[ep]` | Tonton drama (player + episode) | `src/app/watch/[slug]/[ep]/page.tsx` → `WatchClient` |
| `/drakor/[slug]` | Detail drakor | `src/app/drakor/[slug]/page.tsx` |
| `/drakor/[slug]/[ep]` | Tonton drakor | `src/app/drakor/[slug]/[ep]/page.tsx` → `DrakorWatchClient` |
| `/film/[slug]` | Detail film | `src/app/film/[slug]/page.tsx` |
| `/film/[slug]/[ep]` | Tonton film | `src/app/film/[slug]/[ep]/page.tsx` → `FilmWatchClient` |
| `/trending-viral` | Chart viral | `GET /api/viral-trending` |
| `/drama`, `/drakor`, `/film` | Listing per tipe | grid + filter |
| `/genre`, `/providers`, `/search`, `/koleksi/[slug]`, `/watchlist`, `/history` | Halaman pendukung | — |

**Lebar kontainer website (patokan layout):**

| Area | Lebar maks |
|---|---|
| Beranda & halaman detail (seksi dalam kontainer) | `max-w-7xl` (1280 px), `px-4` |
| Hero | full-width (di luar kontainer), tinggi `min-h-[620px]` / `lg:min-h-[85vh]` |
| Halaman tonton (drama/drakor/film) | `max-w-[1440px]`, `px-4 py-5 sm:px-6 lg:px-8 lg:py-6` |
| Kolom kanan halaman tonton drama/drakor | `390px` (hanya di breakpoint `xl` ≥ 1280 px; di bawah itu semua menumpuk vertikal) |
| Aside halaman detail (film/drama/drakor) | `280px`, grid `lg:grid-cols-[minmax(0,1fr)_280px]` |

**Catatan breakpoint penting:** layout 2 kolom website hanya aktif di `lg`/`xl` (≥ 1024/1280 px).
Di bawah itu konten menumpuk satu kolom. Aplikasi desktop (jendela lebar) memakai varian `lg`/`xl`.

**Chrome website vs sidebar aplikasi:**

Website tidak punya sidebar — ia punya **header atas** (`src/components/layout/header.tsx`):

- Di beranda: `fixed` transparan mengambang di atas hero, berubah jadi solid setelah scroll > 24 px.
  Di halaman lain: `sticky top-0 z-50`, `bg-[#08090c]/95`, `backdrop-blur-xl`, border bawah.
- Isi header (kiri → kanan): logo "NextPlay" (link `/`) · nav desktop (hanya `lg` ke atas):
  **Beranda** (`/`) · **Drama** (dropdown: Viral → `/trending-viral`, Genre → `/genre`,
  Provider → `/providers`) · **Drakor** (`/drakor`) · **Film** (dropdown: "Semua Film" → `/film`
  + 10 genre OMDb — Action, Adventure, Animation, Comedy, Crime, Drama, Horror, Mystery, Romance,
  Thriller — masing-masing → `/film?genre=<nama>` + tautan "Genre lainnya lewat filter di halaman film →")
  · kolom pencarian `SearchAutocomplete` (lebar `md:260px lg:320px xl:360px`, placeholder "Cari drama...")
  · **Daftar Saya** (`/watchlist`) · **Riwayat** (`/history`) · tombol login/akun (`AuthButton`)
  · toggle tema gelap/terang · tombol hamburger (hanya `< lg`).
- Menu mobile: pencarian + Beranda, Drakor, seksi "Drama" (Viral/Genre/Provider), seksi "Film"
  (Semua Film + 10 genre), Daftar Saya, Riwayat.
- **Pemetaan ke aplikasi (sidebar TETAP ADA):** isi nav header di atas menjadi item sidebar aplikasi
  (Beranda, Drama, Drakor, Film, Viral, Genre, Provider, Daftar Saya/Favorit, Riwayat, pencarian di atas).
  Header website **tidak** dibuat ulang sebagai bar atas di aplikasi — sidebar menggantikannya.

---

## 1. BERANDA — urutan seksi persis + hero

### 1.1 Urutan seksi dari atas ke bawah (`src/app/page.tsx`, `revalidate = 300`)

```
┌─────────────────────────────────────────────────────────────────┐
│ HEADER (fixed transparan di atas hero; solid setelah scroll)    │
├─────────────────────────────────────────────────────────────────┤
│ HERO CAROUSEL  (full-width, di LUAR kontainer max-w-7xl)        │
├─────────────────────────────────────────────────────────────────┤
│ kontainer max-w-7xl px-4 py-6:                                  │
│  1. ViralTrendingSection  "Viral & Trending"                    │
│  2. CollectionsSection    "Koleksi" (8 kartu koleksi statis)    │
│  3. ContinueWatchingSection  (client; TERSEMBUNYI bila belum    │
│     ada riwayat tonton — pengunjung pertama tidak melihatnya)   │
│  4. ForYouSection        (client; dari riwayat tonton lokal)    │
│  5. TrendingSection      "Lagi Naik Daun"                       │
│  6. PopularSection       "Video Populer" (Top 10)               │
│  7. FeaturedSection      "Unggulan"                             │
│  8. FilmSection          "Film Populer" → /film                 │
│  9. DrakorSection        "Drakor Populer" → /drakor             │
│ 10. LatestSection        "Drama Terbaru" → /drama (grid +       │
│     tombol muat-lebih)                                          │
│ 11. Seksi teks SEO "Nonton Short Drama Subtitle Indonesia di     │
│     NextPlay" (max-w-4xl, mt-12, border-t, pt-10)               │
│ 12. FaqSection (5 pertanyaan)                                   │
├─────────────────────────────────────────────────────────────────┤
│ FOOTER — kolom: Navigasi, Genre, Legal, Tag Populer,            │
│ "Koleksi NextPlay"                                              │
└─────────────────────────────────────────────────────────────────┘
```

### 1.2 Hero carousel — struktur lengkap (`src/components/home/hero-carousel.tsx`, 386 baris)

**Posisi:** paling atas halaman, full-width, di luar kontainer. Di aplikasi: **paling atas area konten,
di samping kanan sidebar** (sidebar tetap di kiri, tidak dihilangkan). Grid "Semua Koleksi" tetap
**di bawah hero**, bukan di sampingnya.

**Data (BUKAN `/api/featured`):**

- Daftar kurasi `HERO_CURATED_SLUGS` di `src/lib/hero-curated.ts` — periode berjalan
  (Kamis 3 Des – Minggu 6 Des 2026): `mata-x-ray-menembus-hatimu`,
  `think-again-i-m-the-hidden-boss-mom`, `agen-bayangan`, `desainer-top-balik-ke-era-95`,
  `musuh-kecilku-jadi-suamiku`, `ksatria-bertangan-satu`. Di-resolve berurutan via `getDrama(slug)`
  (`GET /api/dramas/{slug}`), maks **6 slide**; slug yang gagal di-skip.
- Fallback bila tidak ada yang resolve: hero otomatis dari chart viral (`/api/viral-trending`,
  6 pertama yang `has_nextplay`) + `getTrending(30)` + `getDramas({page:1, per_page:30, sort:"popular"})`,
  round-robin antar grup [viral, trending, popular], dedup per slug, maks 6, skip `total_episodes <= 0`.
- ⚠️ `/api/featured` adalah sumber rail "Unggulan" yang terpisah — **saat riset live mengembalikan
  `total: 0`, data kosong**. Jangan pakai endpoint ini untuk hero.

**Isi tiap slide (kiri bawah, kontainer `mx-auto max-w-7xl px-4 pb-14 pt-28`, konten `max-w-2xl lg:max-w-[46%]`):**

| Elemen | Isi / perilaku | Sumber field |
|---|---|---|
| Gambar latar | banner 16:9, `object-cover object-right` / `lg:object-[center_75%]` | ✅ `drama.banner_local` → `/api/media/banners/<basename>` |
| Fallback gambar | cover yang di-blur (`scale-125 blur-2xl brightness-0.5`) selalu di-render di bawah banner; bila banner gagal load, yang terlihat adalah cover blur | ✅ `drama.cover_local` / `cover_url` |
| Gradien | kiri-ke-kanan gelap + bawah 55% + strip atas `h-28` (untuk header transparan) | — |
| Baris badge | badge sumber (lihat bawah) + pill "Subtitle Indonesia" + pill "Sorotan {n}/{total}" (disembunyikan di mobile) | ✅ sumber dari grup asal slide |
| Judul | `h2`, selalu tampil, `text-3xl sm:4xl lg:5xl xl:6xl font-black` | ✅ `drama.title` |
| Baris meta | "{N} Episode" + ★ `rating_average` (hanya bila > 0) + views terformat ("132 jt" / "45 rb") + " ditonton" + pill provider (huruf besar) | ✅ `total_episodes`, `rating_average`, `view_count`, `provider` |
| Sinopsis | `line-clamp-3`, `max-w-xl` | ✅ `drama.description` |
| CTA 1 | "▶ Tonton Sekarang" (bg putih, teks hitam) → `/watch/<slug>/1` | ✅ `drama.slug` |
| CTA 2 | "ⓘ Detail Drama" (putih/20 translusen) → `/drama/<slug>` | ✅ `drama.slug` |
| Label maturity | di tepi kanan, vertikal tengah (`border-l-[3px] border-white bg-black/45`), **hanya bila ada** | ✅ `drama.maturity_rating` |
| Indikator | tombol pill (aktif `w-8` putih, non-aktif `w-4` putih/30) + counter "01 / 06" (`tabular-nums`) + tombol prev/next bulat (`h-10 w-10`, `ml-auto`) | — |
| Perilaku putar | auto-advance tiap **9 detik** (`AUTO_ADVANCE_MS = 9000`); **jeda** saat hover, focus, tab tersembunyi, atau `prefers-reduced-motion` | — |
| Slide kosong | bila 0 slide → `StaticHero` generik: "Nonton Short Drama Gratis, Subtitle Indonesia", tombol "Mulai Nonton" → `#populer`, "Lihat Provider" → `/providers` | — |

**Badge sumber per slide:**

| Grup | Label | Ikon | Warna |
|---|---|---|---|
| viral | "Viral" | Sparkles | violet |
| trending | "Sedang Naik Daun" | TrendingUp | oranye |
| popular | "Paling Populer" | Flame | rose |
| curated | "Pilihan Editor" | Star | amber |

**Interaksi hero dengan grid di bawahnya:** hero adalah seksi mandiri full-width; semua seksi §1.1
(termasuk grid "Semua Koleksi" / rail-rail) berada di bawahnya di dalam kontainer `max-w-7xl`.
Di aplikasi: hero di atas area konten, lalu urutan seksi website §1.1 mengikuti di bawahnya.
Grid "Semua Koleksi" yang sudah ada di aplikasi (gabungan drama+drakor+film) tetap dipakai sebagai
blok grid di bawah hero — posisinya setara dengan blok Latest/rail di website, bukan menggantikan hero.

### 1.3 Seksi demi seksi — endpoint + isi kartu

| # | Seksi (judul tampil) | Endpoint | Limit live | Isi kartu |
|---|---|---|---|---|
| 1 | Viral & Trending | ✅ `GET /api/viral-trending` (live: `total: 20`, `chart_date: 2026-12-03`) | semua 20 | kartu `w-[268px]` vertikal: cover 88×118 + judul + provider + views + tombol rose "Tonton" (penuh) atau status disabled "Belum tersedia". Field item: `rank, title_en, title_id, provider, episodes, views_text, genre, synopsis, why_viral, chart_evidence, dub_status, nextplay_slug, has_nextplay, cover_url, cover_local` |
| 2 | Koleksi | ⚠️ **statis** — 8 koleksi di `src/lib/collections.ts` (Balas Dendam Terbaik, Fantasi Terbaik, Romansa Paling Ditonton, Pilihan Editor Minggu Ini, Drakor Pilihan Editor, Drakor Paling Ditonton, Film Pilihan Editor, Film Rating Tertinggi) | 8 | grid `sm:2 lg:4`; kartu → `/koleksi/<slug>` |
| 3 | Lanjutkan Menonton | ⚠️ **tanpa API** — riwayat tonton lokal (localStorage; tersinkron ke server bila login, Fase 3) | — | kartu progres tontonan; tersembunyi bila belum ada riwayat |
| 4 | Untuk Kamu / For You | ⚠️ **tanpa API** — dari riwayat tonton lokal | — | rekomendasi berbasis riwayat |
| 5 | Lagi Naik Daun (badge "Sedang Naik Daun" oranye + "Penonton baru 7 hari terakhir") | ✅ `GET /api/trending` (live `total: 20`) | 12 | kartu horizontal `w-[268px]`: cover 88×118 kiri + teks kanan, badge rank "01" + badge oranye; scroll horizontal |
| 6 | Video Populer (badge "Top 10" + "Paling banyak ditonton") | ✅ `GET /api/dramas?sort=popular&per_page=10` (live dramas `total: 1.140`) | 10 | kartu `w-[148px]`, cover `aspect-[3/4]`, angka rank + badge "Top {rank}", judul overlay di atas gambar (putih, drop-shadow); tombol panah prev/next `h-11 w-11` di atas 42%; scroll horizontal `snap-x` |
| 7 | Unggulan | ✅ `GET /api/featured?limit=10` | 10 | ⚠️ **live kosong (`total: 0`)** — seksi tampil kosong saat ini |
| 8 | Film Populer → `/film` | ✅ `GET /api/films?sort=popular&per_page=10` (live films `total: 1.702`) | 10 | kartu `w-[160px] sm:w-[180px] lg:w-[200px]`, panah prev/next `h-10 w-10`; scroll horizontal |
| 9 | Drakor Populer → `/drakor` | ✅ `GET /api/drakor?sort=popular&per_page=10` (live drakor `total: 316`) | 10 | sama seperti rail film |
| 10 | Drama Terbaru ("Lihat Semua →" `/drama`) | ✅ `GET /api/dramas?sort=latest&per_page=24` + muat-lebih | 24 + muat-lebih | **grid** (bukan rail): `grid-cols-2 sm:3 md:4 lg:5 xl:6`, `gap-3` |

**Field per kartu daftar (drama/drakor/film)** — dari respons list (terkonfirmasi live):
`id, slug, title, description, cover_url` (biasanya null), `cover_local`, `banner_local`,
`maturity_rating` (+`_source`/`_reason`/`_reviewed_at`), `total_episodes`, `tags`, `genres`,
`provider`, `content_type`, `is_featured`, `is_trending`, `url`, `view_count`, `like_count`,
`watch_later_count`, `rating_average`, `rating_count`, `imdb_rating`, `popular_score`, `recent_viewers`.
⚠️ **Tidak ada field tahun** di item list (lihat §6.3 — tahun diturunkan client-side dari judul/slug).

**Gambar cover:** ✅ `cover_local` seperti `covers/xxx.jpg` → `https://api.nextplay.my.id/api/media/covers/<basename>`
(200, tanpa key; host `media.nextplay.my.id` 404 untuk cover — jangan dipakai).
Fallback bila cover gagal: `/nextplay-fallback.png` (⚠️ file ini 404 di Worker live — gambar rusak tetap mungkin
terlihat bila cover dan fallback sama-sama gagal; ada perbaikan SafeImage di branch `fix/hero-fallback-broken-image`,
belum merge).

**Pola rail (semua rail horizontal):** `overflow-x-auto`, `flex gap-3`, kartu `shrink-0`, cover `aspect-[3/4]`
`rounded-xl`, judul `line-clamp-2` kecil tebal (rata tengah pada rail drama). Kartu drama rail:
`w-36 sm:w-40`.

---

## 2. HALAMAN DETAIL FILM — `/film/[slug]`

`src/app/film/[slug]/page.tsx` (305 baris; `revalidate = 1800`, `force-static`).
Endpoint: ✅ `GET /api/films/{slug}`. Contoh terverifikasi live: Inception (2010), id 5079.

### 2.1 Urutan layout persis (atas → bawah)

```
┌──────────────────────────────────────────────────────────────────┐
│ Latar: cover blur (opacity-15, blur-2xl) + gradien overlay      │
│ Kontainer max-w-7xl px-4 py-8 md:py-12                           │
│  ← "Kembali ke Film"  → /film                                    │
│  Grid lg:grid-cols-[240px_minmax(0,1fr)] lg:items-end lg:gap-10  │
│   ┌─────────────┐  ┌──────────────────────────────────────────┐  │
│   │ POSTER      │  │ Baris meta: [🎬 Film] [pill tahun]       │  │
│   │ aspect 3/4  │  │ [pill durasi + ikon Clock3] (rose,       │  │
│   │ w-52 mobile │  │ uppercase)                               │  │
│   │ (tengah) /  │  │ h1 JUDUL (max-w-4xl, text-3xl md:5xl     │  │
│   │ 240px di lg │  │ font-black)                              │  │
│   │ rounded-2xl │  │ Baris meta: label episode + ★ imdbRating │  │
│   │ shadow      │  │ (jumlah vote) + 👁 views "ditonton"      │  │
│   └─────────────┘  │ (dipisah titik)                          │  │
│                    │ Baris tombol (mt-7, gap-3):              │  │
│                    │ [▶ Mulai menonton] (rose) →              │  │
│                    │   /film/<slug>/<episode_number>          │  │
│                    │ [▶ Trailer] (border) — HANYA bila ada    │  │
│                    │   trailer (lihat §2.2)                   │  │
│                    │ DramaEngagement (watch-later saja)       │  │
│                    └──────────────────────────────────────────┘  │
├──────────────────────────────────────────────────────────────────┤
│ Main: mx-auto max-w-7xl px-4 py-10                               │
│ Grid lg:grid-cols-[minmax(0,1fr)_280px] gap-10                   │
│  KOLOM KIRI (1fr):                                               │
│   • "Sinopsis" (mb-10; p max-w-3xl leading-8)                    │
│     ← film.description                                           │
│   • "Info film" (mb-10):                                         │
│     - pill Rotten Tomatoes + Metacritic (bila ada)               │
│     - daftar dl, baris grid-cols-[120px_1fr] sm:[160px_1fr],     │
│       URUTAN: Sutradara → Pemeran → Penulis → Durasi →           │
│       Tanggal rilis → Negara → Bahasa → Klasifikasi →            │
│       Penghargaan → Box office → Produksi                        │
│       (hanya baris yang tidak kosong / bukan "N/A";              │
│       Sutradara & Pemeran berupa LINK ke /sutradara/<slug>      │
│       dan /aktor/<slug>)                                         │
│  ASIDE KANAN (280px):                                            │
│   • Kartu "Tag & genre" (rounded-2xl border p-5):                │
│     chip #genre / #tag                                           │
└──────────────────────────────────────────────────────────────────┘
```

**Yang TIDAK ada di halaman detail film website (penting):**

- ❌ **Tidak ada player di halaman detail.** Player hanya ada di halaman tonton terpisah
  `/film/<slug>/1` (lihat §5.3). Ini berbeda dari permintaan user ("player di atas, sinopsis di bawah") —
  lihat keputusan di §8.
- ❌ Tidak ada daftar episode (film selalu 1 episode).
- ❌ Tidak ada seksi film terkait di halaman detail (rekomendasi hanya ada di halaman tonton).

### 2.2 Tombol Trailer — sumber data & perilaku (TERKONFIRMASI)

| Aspek | Temuan |
|---|---|
| Sumber ID trailer | ✅ `omdb_data.youtube_trailer_id` di dalam `GET /api/films/{slug}` (Inception: ada; beserta `youtube_trailer_url`, `youtube_trailer_title`, `youtube_trailer_channel`). **Tidak ada field trailer di level atas respons.** |
| Posisi tombol | Di baris tombol header, **di samping kanan "Mulai menonton"**; hanya tampil bila `trailerId` ada. Label "▶ Trailer" (border, putih/gelap). Komponen: `src/components/film/film-trailer-button.tsx` (70 baris). |
| Setelah klik | Membuka **modal** (`fixed inset-0 z-50 bg-black/80`, `max-w-4xl`, `rounded-2xl`) berisi `FilmTrailerPlayer` (`src/components/film/film-trailer-player.tsx`, 199 baris) = **YouTube IFrame API**, host `https://www.youtube-nocookie.com`, `autoplay: 1, rel: 0`, `aspect-video`. |
| Bila trailer gagal | Watchdog 15 detik → tampil "Trailer tidak bisa diputar di sini." + tautan "Tonton di YouTube" (`https://www.youtube.com/watch?v=<id>`). |
| Menutup modal | Tombol X, klik backdrop, atau Escape; scroll body dikunci selama modal terbuka. |
| Drama / drakor | ❌ **Tidak ada tombol trailer** di halaman detail drama/drakor (tidak ditemukan di kode kedua halaman itu). Trailer hanya untuk film. |

**Field OMDb lengkap (Inception, contoh live)** — semua dari `omdb_data`:
`Year "2010"`, `Runtime "148 min"`, `Director "Christopher Nolan"`,
`Actors "Leonardo DiCaprio, Joseph Gordon-Levitt, Elliot Page"`,
`Language "English, Japanese, French"`, `Country "United Kingdom, United States"`,
`Rated "PG-13"`, `Awards "Won 4 Oscars…"`, `BoxOffice "$292,587,330"`,
`imdbRating 8.8`, `imdbVotes 2,877,173`, `imdbID tt1375666`.
`poster_url`/`poster_local` null; `genres ['Adventure','Sci-Fi','Thriller']`;
`rating_average 0.0`, `rating_count 0`. Durasi di baris meta header diambil dari
`episodes[0].duration_seconds` via `formatFilmDuration`. Episode film: 1 episode,
`is_locked: true`, `stream_url: null` (system key) — **film hanya untuk member login**.

### 2.3 Field map halaman detail film

| Elemen | Endpoint + field |
|---|---|
| Poster | ✅ `cover_local` / `cover_url` → `/api/media/covers/`; fallback `/nextplay-fallback.png` |
| Tahun (pill) | ⚠️ **bukan field API** — `filmFromApi()` di `src/lib/films.ts` mem-parsing judul dengan regex `/\((\d{4})\)\s*$/` atau slug `/-(\d{4})$/`. `omdb_data.Year` ada tapi TIDAK dipakai untuk pill ini |
| Durasi (pill + Info) | ✅ `omdb_data.Runtime` ("148 min"); durasi header dari `episodes[0].duration_seconds` |
| Judul | ✅ `title` |
| Rating IMDb + vote | ✅ `omdb_data.imdbRating`, `omdb_data.imdbVotes` |
| Views | ✅ `view_count` |
| Sinopsis | ✅ `description` |
| Info film (11 baris) | ✅ `omdb_data.Director/Actors/Writer/Runtime/Released/Country/Language/Rated/Awards/BoxOffice/Production` |
| Tag & genre | ✅ `tags`, `genres` |
| Trailer | ✅ `omdb_data.youtube_trailer_id` (+ `_url`, `_title`, `_channel`) |
| Tombol tonton | ✅ `episodes[0].episode_number` → `/film/<slug>/1` |

---

## 3. HALAMAN DETAIL DRAMA — `/drama/[slug]`

`src/app/drama/[slug]/page.tsx` (323 baris; `revalidate = 1800`, `force-static`).
Endpoint: ✅ `GET /api/dramas/{slug}` + ✅ `GET /api/dramas/{slug}/episodes?include_subtitles=`.

### 3.1 Urutan layout persis (atas → bawah)

```
Latar + kontainer sama seperti film (§2.1):
  ← "Kembali ke beranda"
  Grid lg:grid-cols-[240px_minmax(0,1fr)] lg:items-end lg:gap-10
   Poster 3/4 (w-52 mobile / 240px lg) | Baris meta: provider + pill "Trending"
     + pill "Unggulan" + pill maturity_rating
     h1 JUDUL
     Baris meta: 📅 tanggal updated_at (id-ID) • "{total_episodes} episode"
       • "{availableEpisodes} video siap diputar"
       (available = episode yang punya stream_url ATAU is_locked)
     Baris tombol: [▶ Mulai menonton] (rose → /watch/<slug>/<episode pertama>)
                   [Lihat episode] (outline → anchor #episodes)
     DramaEngagement (like + watch-later)

Main: mx-auto max-w-7xl px-4 py-10
Grid lg:grid-cols-[minmax(0,1fr)_280px] gap-10
  KOLOM KIRI (1fr):
   • DubTwinBanner (hanya bila ada kembaran sulih-suara)
   • "Sinopsis" (mb-10, max-w-3xl) ← description
   • "Daftar episode" (id="episodes"; eyebrow "Watchlist", h2 "Daftar episode",
     jumlah di kanan):
     grid sm:grid-cols-2 gap-3; kartu episode: rounded-2xl border p-3,
     ikon play 11×11 rose, judul truncate tebal, sub "Episode N",
     ikon kanan: LockKeyhole rose bila terkunci / CheckCircle2 emerald bila
     ada stream_url / teks "Segera" bila tidak ada keduanya
  ASIDE KANAN (280px):
   • Kartu "Tag & genre": chip → /genre/* atau /search?q=
Di BAWAH grid: RelatedDramas + BecauseYouWatched (Suspense)
JSON-LD: TVSeries dengan containsSeason seasonNumber 1 (hardcode — lihat §3.2)
```

### 3.2 TEMUAN KUNCI — "session" / season TIDAK ADA di API maupun website

| Pertanyaan | Jawaban (terkonfirmasi) |
|---|---|
| Apakah objek episode punya field `season`? | ❌ **Tidak.** Objek episode hanya punya key: `id, episode_number, title, is_locked, stream_url, stream_type, subtitle_urls`. Contoh live: "Dianggap Lemah Ternyata Raja Sihir" (id 1414): 42 episode, 3 terbuka / 39 terkunci; ep 1 `stream_url https://api.nextplay.my.id/api/stream/drama/<slug>/1`, `stream_type mp4`, `subtitle_urls` berisi URL bertanda tangan `https://api.nextplay.my.id/e/s/...` (id-ID default). |
| Apakah website mengelompokkan episode per season? | ❌ **Tidak.** Satu daftar datar (flat) semua episode sekaligus — di halaman detail (grid `sm:grid-cols-2`) maupun di halaman tonton (daftar vertikal, §5.1). Tidak ada tab, grup, atau pemisah season. |
| Apakah ada konsep season di mana pun? | ❌ Satu-satunya "season" adalah `seasonNumber: 1` yang di-hardcode di JSON-LD halaman detail — bukan data. |
| Lalu apa isi "kolom kanan session + episode" yang diminta user? | **Kolom kanan = daftar episode datar** (lihat §5.1 untuk bentuk persisnya di halaman tonton). Bila user tetap ingin pengelompokan "session", itu butuh konsep season baru di API + data — bukan meniru website, karena website tidak memilikinya. |

**Aturan kunci episode (drama & drakor):** `FREE_EPISODE_LIMIT = 3` — episode 1–3 gratis tanpa login;
episode 4+ terkunci bila tamu (`is_locked` ATAU `episodeNumber > 3 && !user`).
Server meneruskan session access token sehingga user login mendapat `stream_url` untuk episode 4+.

---

## 4. HALAMAN DETAIL DRAKOR — `/drakor/[slug]`

`src/app/drakor/[slug]/page.tsx` (272 baris). Pola header dan grid utama **sama persis** dengan drama (§3.1).
Endpoint: ✅ `GET /api/drakor/{slug}` + ✅ `GET /api/drakor/{slug}/episodes`.

Perbedaan dari detail drama:

| Elemen | Drakor |
|---|---|
| Baris meta header | "Drakor • Drama Asia" (ikon Clapperboard) + pill tahun + pill negara |
| Baris meta | `drakorEpisodeLabel` + "{available} video siap diputar" + views |
| Tombol | "Mulai menonton" → `/drakor/<slug>/<ep>`; "Lihat episode" → `#episodes` |
| Catatan di seksi episode | "Episode 1–3 gratis tanpa login; episode 4+ perlu login. Subtitle Bahasa Indonesia belum tersedia untuk judul drakor." |
| Tahun (pill) | ⚠️ sama seperti film — `drakorFromApi()` di `src/lib/drakor.ts` mem-parsing judul `/\((\d{4})\)\s*$/`; **bukan field API** |
| Negara (pill) | ⚠️ dari `tags` (cocok dengan daftar `KNOWN_COUNTRIES` di `src/lib/drakor.ts`); bukan field khusus |
| Episode | Contoh live: The Truth (2026), id 2453: 10 episode, 3 terbuka / 7 terkunci; `stream_url https://api.nextplay.my.id/api/drakor/<slug>/<n>/stream?t=v1....`; `subtitle_urls: []` |
| Trailer | ❌ tidak ada |

---

## 5. HALAMAN TONTON — di sinilah layout 2 kolom yang diminta user berada

> Klarifikasi penting: **layout 2 kolom "kiri player, kanan episode" bukan di halaman detail,
> melainkan di halaman TONTON** (`/watch/...`, `/drakor/...`). Halaman detail memakai grid
> konten + aside 280px (§3–§4). Di aplikasi, alur yang sama persis berarti:
> klik kartu/judul → halaman detail (§2–§4) → klik "Mulai menonton" → halaman tonton (§5).

Semua halaman tonton memakai latar gelap `bg-[#07080b]`, latar poster blur di atas
(`absolute inset-x-0 top-0 h-[620px] opacity-30 blur-2xl` + gradien), kontainer
`mx-auto max-w-[1440px] px-4 py-5 sm:px-6 lg:px-8 lg:py-6`, dan breadcrumb di atas
("Beranda / <judul> / Episode N", teks `xs/sm`, `zinc-500`).

### 5.1 Tonton drama — `/watch/[slug]/[ep]` (WatchClient, 1.464 baris)

```
Breadcrumb: Beranda / <judul drama> / Episode N

GRID 1: grid min-w-0 gap-6 xl:grid-cols-[minmax(0,1fr)_390px]
        (2 kolom hanya di xl ≥ 1280px; di bawah itu menumpuk)

┌─ KOLOM KIRI (1fr) ────────────────────────────────────────────┐
│ PLAYER (aspect-video, rounded-2xl, bg-black, shadow-2xl):     │
│  • Terkunci → panel kunci: ikon LockKeyhole,                   │
│    "Episode N khusus member", "Episode 1 sampai 3 gratis.     │
│    Masuk dengan Google untuk melanjutkan tontonan.",            │
│    tombol "Masuk untuk menonton" → /login?next=/watch/<slug>/<ep> │
│  • Age-gate → spinner "Memeriksa batas usia..." / panel        │
│    "Konten untuk usia {N} tahun ke atas."                      │
│  • Memutar → VideoPlayer + overlay hero di atas video          │
│    (gradien; badge "Episode N"; h1 judul; genre maks 2 •       │
│    total episode • "Subtitle Indonesia"; muncul/hilang halus)  │
│  • Memuat/gagal → spinner + frasa bergilir / pesan error +     │
│    tombol "Coba lagi"                                          │
│                                                               │
│ Pemberitahuan resume (bila ada posisi tersimpan):              │
│  "Dilanjutkan dari {mm:ss}" + [Mulai dari awal] + [X]          │
│                                                               │
│ Pemberitahuan autoplay countdown (bila aktif):                 │
│  "Episode berikutnya (Ep N) dalam {n} detik" +                 │
│  [Putar sekarang] + [X]                                        │
│                                                               │
│ KARTU INFO (mt-5, rounded-2xl, border white/8, bg-white/4,    │
│ p-5, backdrop-blur):                                           │
│  Eyebrow: "Episode N · {provider}"                             │
│  h1: judul episode (atau "{judul drama} - Episode N")          │
│  Chip: genre (maks 3) + "{total} episode" + "Subtitle Indonesia"│
│  Kanan atas: tombol "Muat subtitle" (ikon Captions;            │
│  menampilkan "{n} subtitle" bila sudah dimuat)                 │
│  Sinopsis (max-w-4xl, text-sm leading-7, zinc-300)             │
│  Baris meta: "Provider: {provider} · {ep} / {total}" +         │
│  "{n} menit" (bila duration_seconds ada)                       │
│                                                               │
│ DubTwinBanner (bila ada kembaran sulih-suara)                  │
│                                                               │
│ GRID 2: mt-4 grid gap-4 xl:grid-cols-[minmax(0,1fr)_360px]     │
│  ┌─ Kiri (1fr): kartu "Navigasi episode" ──────────────────┐   │
│  │ Eyebrow "Navigasi episode" + h2 "Pindah episode" +       │   │
│  │ badge "Episode N"                                        │   │
│  │ Grid sm:grid-cols-2: [‹ Prev | Ep N]  [Ep N | Next ›]     │   │
│  │   (tombol non-aktif menampilkan "--")                     │   │
│  │ Baris toggle: "Putar otomatis episode berikutnya" + switch│   │
│  │ [Laporkan masalah] (ReportProblemButton)                  │   │
│  └──────────────────────────────────────────────────────────┘   │
│  ┌─ Kanan (360px): kartu "Pilih subtitle" ─────────────────┐   │
│  │ Eyebrow "Subtitle" + h2 "Pilih subtitle" + tombol "Muat" │   │
│  │ Teks: "Subtitle akan tampil langsung di player. Jika      │   │
│  │ kualitas video tersedia di source HLS, kontrol kualitas   │   │
│  │ akan muncul di player otomatis."                          │   │
│  │ Bila ada subtitle: switch "Tampilkan subtitle" +          │   │
│  │ chip bahasa (label + language_code + badge "Default")     │   │
│  │ Bila tidak ada: kotak dashed "Belum ada subtitle yang     │   │
│  │ bisa dimuat untuk episode ini."                           │   │
│  └──────────────────────────────────────────────────────────┘   │
└───────────────────────────────────────────────────────────────┘
┌─ KOLOM KANAN (390px) ─────────────────────────────────────────┐
│ Kartu sticky (top-24, rounded-2xl, border, bg-white/4, p-4):  │
│  <EpisodeList> — h3 "Episode" (uppercase, tracking-wider,     │
│  zinc-500); daftar scroll max-h-[64vh], auto-scroll halus     │
│  supaya episode aktif di atas.                                │
│  Tiap baris (min-h-14, rounded-xl, px-3 py-2.5):               │
│   [ikon kotak 8×8: gembok bila terkunci / ▶ bila aktif /      │
│    nomor episode bila biasa]  Judul (truncate;                │
│    ep.title atau "Episode N")  sub-label "Terkunci"/"Tersedia" │
│   kanan: tag "Login" (rose, 10px tebal) bila terkunci,         │
│   ikon ✓ bila aktif. Baris aktif: bg rose + shadow.           │
│   Baris terkunci: opacity-60.                                 │
│  Aturan kunci: ep.is_locked ATAU (!login && ep > 3).           │
│  FLAT — semua episode sekaligus, tanpa grup/tab season.        │
└───────────────────────────────────────────────────────────────┘

DI BAWAH GRID 1 (lebar penuh, hanya bila TIDAK terkunci):
  Seksi "Rekomendasi untuk Anda" (mt-10, border-t, pt-7):
  eyebrow "Untuk kamu" + h2 + "Lihat semua →" (/search?q=<judul>);
  scroll horizontal kartu w-44 sm:w-52 (cover 3/4 + judul + genre pertama),
  maks 6 judul (getRelatedDramas(drama, 6), dimuat tunda 250 ms).

Modal (bila muncul):
  • "Maaf, video sedang bermasalah" (max-w-lg): teks + "Coba tonton judul
    lainnya" (grid 3/4 kolom) + tombol [Tutup] [Coba lagi].
  • AgeGate (bila requiredAge dan belum dikonfirmasi).
```

### 5.2 Tonton drakor — `/drakor/[slug]/[ep]` (DrakorWatchClient, 289 baris)

Grid 1 **sama** dengan drama (`xl:grid-cols-[minmax(0,1fr)_390px]`). Perbedaan isi:

| Bagian | Drakor |
|---|---|
| Kiri: player | Sama (panel kunci / VideoPlayer / "Video episode ini belum tersedia." + "Kembali ke detail"). **Tanpa** failover, tanpa subtitle, tanpa overlay hero, tanpa resume/autoplay notice. |
| Kiri: di bawah player | Baris tombol: [← Detail] (`/drakor/<slug>`) + [‹ Ep N] [Ep N ›] (Prev outline, Next rose). Lalu `h1 "{judul} — Episode N"` + catatan tamu "Menonton sebagai tamu. Episode 1–3 gratis; episode 4+ perlu login." |
| Kanan (390px): aside | Kartu "Daftar episode" (bukan komponen EpisodeList): **grid angka `grid-cols-5 gap-2`**, tiap tombol `min-h-11` berisi ikon + nomor: aktif = bg rose; terkunci = ikon gembok; biasa = ikon ▶ + nomor. |
| Rekomendasi / subtitle / autoplay / lapor masalah | ❌ **Tidak ada** di halaman tonton drakor. |

### 5.3 Tonton film — `/film/[slug]/[ep]` (FilmWatchClient, 398 baris)

**SATU KOLOM — tanpa grid 2 kolom.** Breadcrumb: Beranda / Film / `<judul>`.

```
Player (aspect-video): panel kunci "Film ini khusus member" → /login
  | VideoPlayer (showEpisodeHint=false; tanpa subtitle)
  | "Video film ini belum tersedia." + [Kembali ke detail]

Info "ala Netflix" (mt-6):
  Eyebrow: "Film" + pill tahun (rose) + badge klasifikasi (border)
  h1 judul (text-2xl sm:3xl font-black)
  Baris meta: ★ imdbRating (jumlah vote) • 🕐 runtime/durasi • 👁 views "ditonton"
    • pill "Rotten Tomatoes {nilai}" • pill "Metacritic {skor}/100"
  Sinopsis (max-w-3xl)
  Daftar dl (max-w-3xl, space-y-1.5): Pemeran: / Sutradara: / Penulis: /
    Tanggal rilis: / Genre:  — TEKS POLOS, bukan link (berbeda dari halaman detail)
  [← Detail film] (→ /film/<slug>)
  Bila tamu: "Film ini perlu login untuk menonton."

Rekomendasi "Film sejenis" → "Rekomendasi untuk Anda" (mt-10, border-t):
  kartu w-44 sm:w-52, cover aspect-[2/3] (bukan 3/4!), "Lihat semua film" → /film.
```

❌ Tidak ada tombol Trailer di halaman tonton film, tidak ada daftar episode, tidak ada panel subtitle.

### 5.4 Kontrol VideoPlayer (`src/components/player/video-player.tsx`, 1.637 baris)

- Tombol putar besar di tengah saat jeda (aria-label "Putar video").
- Bar bawah (gradien hitam, `p-4`, **auto-hide 3 detik** tanpa aktivitas): seek bar (klik; keyboard
  angka 0–9 = lompat 10%), "Mundur 10 detik", "Putar/Jeda", "Maju 10 detik", mute + slider volume,
  toggle tampilan waktu (berjalan/sisa), toggle CC ("Nyalakan/Matikan subtitle" — **hanya tampil bila
  ada subtitle**), Chromecast ("Putar di TV (Chromecast)"), AirPlay ("Putar di TV (AirPlay)" —
  hanya Safari + playback native), Picture-in-picture, Settings (menu "Kecepatan" + "Kualitas" —
  label "Auto" bila kualitas otomatis), "Layar penuh".
- Keyboard: spasi/K putar-jeda, F fullscreen, panah atas/bawah volume, angka seek.
- Swipe sentuh: geser ke episode berikut/sebelumnya (hanya drama).
- Subtitle digambar sebagai overlay di atas video; file subtitle diambil dari `download_url`
  (`/e/s/...`, dijaga paywall episode 4+ di sisi server).
- HLS via hls.js + sumber failover + refresh stream otomatis (`resolveSrc`).
- ⚠️ Chromecast: tombol ada di kode, tetapi **di perangkat user tombol tidak pernah muncul**
  (sudah diverifikasi: PR #88–#90 live; YouTube pun tak menampilkan tombol cast di desktop itu).
  Di aplikasi desktop, cast bukan prioritas — jangan jadikan blokir.

**Aturan kunci & stream (semua halaman tonton):**

| Kondisi | Hasil |
|---|---|
| Drama/drakor ep 1–3, tamu | Terbuka, `stream_url` ada |
| Drama/drakor ep 4+, tamu | `is_locked: true`, `stream_url: null` → panel kunci + login |
| Drama/drakor ep 4+, login | Terbuka (server meneruskan access token) |
| Film, tamu | Selalu terkunci (`is_locked: true`, `stream_url: null`) — film hanya member |
| Film, login | Terbuka |
| System key desktop (id 18) | ⚠️ **Tidak membuka ep 4+ / film** (`portal_paid_access()` false untuk `is_system`) — kuota + katalog saja. Stream berbayar penuh butuh portal key Pro atau perubahan API (butuh persetujuan user, belum dilakukan) |

---

## 6. PETA ENDPOINT + FIELD (master)

Website memanggil API lewat proxy same-origin `/api/np` di browser (`BROWSER_API_BASE = "/api/np"`);
aplikasi desktop memanggil `https://api.nextplay.my.id` langsung dengan header `X-API-Key` (system key)
dan `Authorization: Bearer <access_token>` bila login. Semua endpoint di bawah terkonfirmasi dari
`src/lib/api.ts` dan respons live.

### 6.1 Endpoint per halaman

| Halaman | Endpoint |
|---|---|
| Beranda — hero | `GET /api/dramas/{slug}` per slug kurasi (lihat §1.2); fallback `GET /api/viral-trending` + `GET /api/trending?limit=30` + `GET /api/dramas?page=1&per_page=30&sort=popular` |
| Beranda — viral | `GET /api/viral-trending` |
| Beranda — trending | `GET /api/trending?limit=12` |
| Beranda — populer | `GET /api/dramas?sort=popular&per_page=10` |
| Beranda — unggulan | `GET /api/featured?limit=10` (live kosong) |
| Beranda — film | `GET /api/films?sort=popular&per_page=10` |
| Beranda — drakor | `GET /api/drakor?sort=popular&per_page=10` |
| Beranda — terbaru | `GET /api/dramas?sort=latest&per_page=24` |
| Detail drama | `GET /api/dramas/{slug}` ; `GET /api/dramas/{slug}/episodes?include_subtitles=` |
| Detail drakor | `GET /api/drakor/{slug}` ; `GET /api/drakor/{slug}/episodes` |
| Detail film | `GET /api/films/{slug}` ; `GET /api/films/{slug}/episodes` |
| Tonton drama | `GET /api/dramas/{slug}` ; `GET /api/dramas/{slug}/episodes` ; stream `GET /api/episodes/drama/{slug}/{n}` ; refresh `GET /api/episodes/drama/{slug}/{n}/stream/refresh` ; subtitle `GET /api/dramas/{slug}/episodes/{n}/subtitles` ; terkait `getRelatedDramas(drama, 6)` |
| Tonton drakor | `GET /api/drakor/{slug}` ; `GET /api/drakor/{slug}/episodes` |
| Tonton film | `GET /api/films/{slug}` ; `GET /api/films/{slug}/episodes` ; terkait `getRelatedFilms(film, 6)` |
| Pencarian | `GET /api/search?q=&page=&per_page=&type=` |
| Lainnya | `GET /api/providers` ; `GET /api/dramas/stats` ; `GET /api/drakor/filters` ; `GET /api/films/filters` ; `GET /api/films/people` ; engagement `GET /api/engagement/...` (like/watch-later, berbasis client_key) ; genre `getGenreDramas`, `getGenreCounts` |

### 6.2 Field per objek (terkonfirmasi live)

**Item daftar drama/drakor/film:** `id, slug, title, description, cover_url` (biasanya null),
`cover_local, banner_local, maturity_rating` (+`_source`/`_reason`/`_reviewed_at`),
`total_episodes, tags, genres, provider, content_type, is_featured, is_trending, url`,
`view_count, like_count, watch_later_count, rating_average, rating_count, imdb_rating`,
`popular_score, recent_viewers`. ⚠️ Tanpa `year`, tanpa `omdb_data` di respons list.

**Detail film:** semua field list + `poster_url, poster_local, omdb_data` (lengkap, lihat §2.2),
`created_at, updated_at, detail_url`.

**Episode (drama/drakor/film):** `id, episode_number, title, is_locked, stream_url, stream_type,
subtitle_urls`. ❌ Tanpa `season`, tanpa `duration` di semua episode — kecuali
`duration_seconds` yang muncul pada episode film (dipakai untuk label durasi).

**Item viral-trending:** `rank, title_en, title_id, provider, episodes, views_text, genre, synopsis,
why_viral, chart_evidence, dub_status, nextplay_slug, has_nextplay, cover_url, cover_local`.

### 6.3 Yang TIDAK tersedia di API (⚠️/❓ — jangan ditebak)

| Elemen website | Status | Keterangan |
|---|---|---|
| Tahun (pill di detail film/drakor) | ⚠️ bukan field API | Diturunkan client-side: `filmFromApi` (`src/lib/films.ts`) regex judul `/\((\d{4})\)\s*$/` atau slug `/-(\d{4})$/`; `drakorFromApi` (`src/lib/drakor.ts`) regex judul saja. `omdb_data.Year` ada untuk film tapi tidak dipakai pill ini. Bila judul/slug tanpa tahun → pill tidak tampil. Aplikasi harus meniru regex yang sama. |
| Season / "session" | ❌ tidak ada | Tidak ada field `season` di episode, tidak ada grup season di UI mana pun. Satu-satunya "season" adalah `seasonNumber: 1` hardcode di JSON-LD. |
| Trailer drama/drakor | ❌ tidak ada | Tombol trailer hanya di detail film, dari `omdb_data.youtube_trailer_id`. |
| Field trailer di level atas film | ❌ tidak ada | Hanya di dalam `omdb_data` (`youtube_trailer_id`/`_url`/`_title`/`_channel`). |
| Koleksi beranda (8 koleksi) | ⚠️ statis | Daftar hardcode di `src/lib/collections.ts`, bukan endpoint. |
| Lanjutkan Menonton & Untuk Kamu | ⚠️ tanpa API | Dari riwayat tonton lokal (localStorage; sinkron server bila login). |
| Negara drakor (pill) | ⚠️ turunan | Dari `tags` (daftar `KNOWN_COUNTRIES`); bukan field khusus. |
| "Video siap diputar" (detail drama/drakor) | ⚠️ hitungan client | Jumlah episode dengan `stream_url` ATAU `is_locked` (bukan field API). |
| Durasi episode drama/drakor | ❓ belum terkonfirmasi | Label "{n} menit" di halaman tonton memakai `episode.duration_seconds`; field ini terkonfirmasi ada pada episode film, keberadaannya pada episode drama/drakor belum diperiksa di respons live. |
| Rating bintang di kartu/hero | ✅ ada tapi sering 0 | `rating_average` tampil hanya bila > 0 (banyak judul 0.0). |
| `/api/featured` (rail "Unggulan") | ✅ ada tapi kosong | Live `total: 0` saat riset — seksi tampil kosong. |
| Genre film di header | ⚠️ statis | 10 genre OMDb hardcode di header; filter halaman `/film` memakai `GET /api/films/filters`. |
| FAQ beranda (5 pertanyaan) | ⚠️ statis | Teks hardcode di komponen. |
| Teks SEO beranda | ⚠️ statis | Teks hardcode. |

---

## 7. SKETSA STRUKTUR DOM (ringkas, untuk fase build)

**Beranda:**
```
<body> <Header fixed/> <main>
  <section hero-carousel relative w-full overflow-hidden bg-zinc-950 min-h-[620px]>
    <img banner/> <div cover-blur/> <div gradients/>
    <div mx-auto max-w-7xl px-4 pb-14 pt-28> [badge] h2 [meta] p.synopsis [CTA1][CTA2] </div>
    <div indicators + counter + prev/next/>
  </section>
  <div mx-auto max-w-7xl px-4 py-6>
    <section viral/> <section collections grid sm:2 lg:4/>
    <section continue-watching/> <section for-you/>
    <section trending rail/> <section popular rail/> <section featured/>
    <section film rail/> <section drakor rail/>
    <section latest grid 2/3/4/5/6 + load-more/>
    <section seo max-w-4xl/> <section faq/>
  </div>
</main> <Footer/>
```

**Detail film/drama/drakor:**
```
<div min-w-0 bg-zinc-50 dark:bg-zinc-950>
  <header blurred-cover-bg> <div mx-auto max-w-7xl px-4 py-8 md:py-12>
    <a back/> <div grid lg:grid-cols-[240px_minmax(0,1fr)]>
      <poster 3/4/> <div> [meta-row] h1 [meta-line] [buttons] [engagement] </div>
  </div></header>
  <main mx-auto max-w-7xl px-4 py-10>
    <div grid lg:grid-cols-[minmax(0,1fr)_280px] gap-10>
      <div> [sinopsis] [info/dl ATAU daftar-episode] </div>
      <aside 280px> [tag & genre card] </aside>
    </div>
    [related / because-you-watched — hanya drama]
  </main>
</div>
```

**Tonton drama (pola 2 kolom — acuan utama "session + episode"):**
```
<div dark bg-[#07080b]> <div blurred-poster h-[620px] opacity-30/>
  <div mx-auto max-w-[1440px] px-4 py-5>
    <breadcrumb/>
    <div grid gap-6 xl:grid-cols-[minmax(0,1fr)_390px]>
      <div left> [player aspect-video] [resume-notice?] [countdown?]
        [info-card] [dub-twin?]
        <div grid gap-4 xl:grid-cols-[minmax(0,1fr)_360px]>
          [navigasi-episode card] [pilih-subtitle card]
        </div>
      </div>
      <div right 390px> <div sticky top-24 card> [EpisodeList flat] </div> </div>
    </div>
    <section rekomendasi mt-10 border-t/>
  </div>
</div>
```

---

## 8. URUTAN PENGERJAAN YANG DISARANKAN (fase build)

1. **Navigasi + kerangka:** sidebar aplikasi dipetakan dari nav header website (§0) — Beranda, Drama,
   Drakor, Film, Viral, Genre, Provider, Daftar Saya, Riwayat, pencarian, login/logout. Sidebar tetap;
   tidak ada bar atas ala website.
2. **Beranda + hero (prioritas user):** hero carousel di atas area konten (§1.2 — data kurasi +
   fallback, 6 slide, auto 9 detik, badge/CTA/indikator) → lalu seksi §1.1 berurutan.
   Grid "Semua Koleksi" tetap di bawah hero.
3. **Rail & grid + kartu:** pola kartu/rail §1.3 (ukuran kartu, scroll horizontal, panah, grid
   `2/3/4/5/6` untuk Terbaru). Cover via `/api/media/covers/` + fallback.
4. **Halaman detail film** (§2): header poster + meta + tombol (termasuk Trailer modal YouTube),
   sinopsis, Info film 11 baris, aside tag/genre. **Keputusan §8.1 harus diambil dulu.**
5. **Halaman detail drama & drakor** (§3–§4): pola header sama + daftar episode datar
   (grid `sm:grid-cols-2`) + aside + terkait.
6. **Halaman tonton drama** (§5.1): grid `1fr + 390px`, EpisodeList datar sticky, kartu navigasi +
   subtitle, rekomendasi. Inilah layout "session + episode" yang diminta.
7. **Halaman tonton drakor** (§5.2): sama, dengan grid angka `5 kolom` di aside.
8. **Halaman tonton film** (§5.3): satu kolom + info Netflix + rekomendasi.
9. **Player** (§5.4): kontrol lengkap (seek, ±10 dtk, volume, waktu, CC, kualitas Auto,
   kecepatan, PiP, fullscreen, keyboard, swipe); resume + autoplay countdown + age-gate +
   panel kunci + modal masalah playback.
10. **Fitur akun:** login Google (sudah ada, PKCE loopback), Lanjutkan Menonton + sinkron riwayat,
    like/watch-later, "Muat subtitle" + pilihan bahasa.

### 8.1 Pertanyaan yang masih butuh keputusan user

1. **Film: ikut website persis, atau gabung detail + player?**
   Website: halaman detail film **tidak punya player** — player ada di halaman tonton terpisah
   `/film/<slug>/1`. User meminta "player di atas, sinopsis di bawah" di halaman detail.
   Pilihan: (a) ikut website persis (detail → klik "Mulai menonton" → halaman tonton);
   (b) gabungkan — player tertanam di atas halaman detail film (menyimpang dari website,
   tapi sesuai permintaan awal). Perlu diputuskan sebelum build §2/§5.3.
2. **"Session" episode drama: daftar datar, atau grup season baru?**
   Website & API **tidak punya season** — kolom kanan hanya daftar episode datar (§3.2, §5.1).
   Bila user tetap ingin pengelompokan "session" (mis. Season 1 / Season 2), itu butuh
   konsep season baru di API + pengisian data — bukan sekadar meniru website. Atau terima
   daftar datar seperti website.
3. **Hero di aplikasi: sumber data kurasi manual atau otomatis?**
   Website memakai daftar kurasi manual per periode (`hero-curated.ts`, diganti 2× seminggu
   oleh cron kurasi hero). Aplikasi bisa memakai daftar yang sama (dibaca dari website/repo
   atau endpoint hero bila nanti dibuat) atau fallback otomatis (viral → trending → populer).
   Perlu diputuskan sumber daftar kurasinya untuk aplikasi.
4. **"Semua Koleksi" di bawah hero: grid gabungan yang sudah ada, atau rail-rail website?**
   Aplikasi saat ini punya satu grid gabungan (16+16+16, "Muat lebih"). Website punya
   10 seksi berurutan (§1.1). Rekomendasi: hero → seksi website berurutan, dan grid gabungan
   dipakai sebagai isi "Drama Terbaru" / tampilan "Semua Koleksi" — tapi perlu konfirmasi user.
5. **Trailer film di aplikasi:** trailer YouTube diputar via embed web (WebView) atau dibuka
   di browser luar? (Player video aplikasi memakai libmpv — YouTube IFrame butuh WebView;
   alternatif: tombol "Tonton di YouTube" membuka browser luar.) Perlu diputuskan.
6. **Chromecast/AirPlay di aplikasi:** tombol cast website tidak pernah muncul di perangkat user
   (lihat §5.4). Di aplikasi desktop, apakah cast tetap dibuat (libmpv tidak punya cast bawaan)
   atau dihilangkan? Rekomendasi: hilangkan untuk fase ini.
7. **Stream ep 4+ / film di dalam aplikasi:** system key desktop **tidak** membuka stream berbayar
   (§5.4). Apakah tetap seperti sekarang (tombol Putar membuka browser untuk konten terkunci),
   atau user menyetujui perubahan API / pemakaian portal key Pro agar bisa diputar di aplikasi?
   Ini keputusan paywall — jangan diubah tanpa persetujuan eksplisit.

---

*— Akhir spesifikasi. File riset pendukung (HTML live + respons API + kode repo) tersimpan di `/tmp/np/`
dan tidak termasuk deliverable ini.*
