#![windows_subsystem = "windows"]

// ============================================================================
// NextPlay Desktop v1 — Rust + Slint
// ============================================================================
// Aplikasi desktop untuk katalog NextPlay (https://www.nextplay.my.id).
//
// - Data katalog diambil LANGSUNG dari API NextPlay (https://api.nextplay.my.id)
//   memakai portal key yang dibaca saat startup dari file
//   `nextplay-api-key.txt` di samping executable. Key TIDAK PERNAH ditulis
//   di dalam kode, dan tidak pernah dicetak ke log.
// - Putar (Play): episode gratis (1–3 drama/drakor) yang API-nya memberi
//   stream URL diputar TERTANAM di dalam jendela aplikasi (libmpv render
//   API -> Slint Image, kontrol Slint). Episode 4+ dan film tetap dibuka
//   di browser sistem, tempat login website pengguna berlaku (kunci sistem
//   ini memberi kuota unlimited + metadata lengkap, tetapi BUKAN akses
//   stream episode berbayar).
// - Cover asli dimuat dari API sejak v1.1.
// - Sejak v1.2: grid memakai FlexboxLayout (wrap multi-baris — perbaikan
//   bug "Muat lebih" yang kartunya menempel di satu baris horizontal),
//   halaman Sebelumnya/Berikutnya + filter genre + sort, pemutar tertanam
//   di dalam tampilan utama (bukan overlay layar penuh) dengan tombol
//   fullscreen, dan status loading tahap demi tahap saat pertama putar.
// - Sejak v1.3: login Google (SSO loopback RFC 8252 + PKCE, lihat
//   src/auth.rs) — browser sistem dibuka SEKALI saat login pertama;
//   sesi tersimpan di nextplay-session.json dan diperbarui diam-diam.
//   Saat login, episode 4+ dan film bisa diputar tertanam di aplikasi
//   (Bearer membuka paywall website); tanpa login tetap lewat browser.
//
// Build:
//   cargo build --release                                  (Linux)
//   cargo build --release --target x86_64-pc-windows-gnu   (Windows)
// ============================================================================

use serde_json::Value;
use slint::{Color, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{
    Arc, Condvar, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

mod auth;
mod mpv;

// Konstanta hasil build.rs (key ter-obfuskasi + hash DLL tertanam).
// File ini digenerate saat build; tidak ada plaintext key di dalamnya.
include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

/// Keystream XOR — HARUS sama persis dengan build.rs (unit test vektor
/// menangkap bila drift). Membuka key tertanam; TIDAK PERNAH dipakai
/// untuk mencatat/menampilkan nilai key.
const KEYSTREAM: &[u8] = b"NextPlayDesktopObfuscation2026";

fn deobfuscate_key(data: &[u8]) -> Vec<u8> {
    data.iter()
        .enumerate()
        .map(|(i, &b)| {
            b ^ KEYSTREAM[i % KEYSTREAM.len()] ^ ((i as u8).wrapping_mul(31))
        })
        .collect()
}

/// Pasangan encode dari `deobfuscate_key` (dipakai unit test round-trip).
#[cfg(test)]
fn obfuscate_key(data: &[u8]) -> Vec<u8> {
    deobfuscate_key(data) // XOR simetris: encode == decode
}

// Definisi antarmuka pengguna (UI) deklaratif menggunakan Slint DSL
slint::slint! {
    #[edition = "1.19"]
    import { ComboBox, ScrollView, Slider } from "std-widgets.slint";
    // Font mockup (Plus Jakarta Sans, variable TTF di assets/fonts) —
    // dibundel ke dalam exe; bila file hilang, build gagal (bukan diam).
    import "assets/fonts/PlusJakartaSans.ttf";

    // Ikon Lucide (SVG, stroke putih) yang diwarnai lewat `colorize`.
    component Icon inherits Image {
        in property <color> tint: #9CA3AF;
        colorize: root.tint;
    }

    // Struktur data item media yang dibagikan antara Rust dan UI Slint
    export struct MediaItem {
        id: int,
        slug: string,
        title: string,
        category: string,      // "Short Drama", "Drama Series", "Movie"
        year: string,          // kosong bila API tidak menyediakan tahun
        rating: string,
        badge_text: string,    // Contoh: "72 Eps", "Movie"
        synopsis: string,
        accent_color: color,   // Warna dasar poster flat design
        is_favorite: bool,
        episodes_count: int,
        cover_url: string,     // URL cover lengkap (kosong bila tidak ada)
        backdrop_url: string,  // URL backdrop 16:9 film (kosong bila tidak ada)
        maturity: string,      // "16+", "18+", atau "" (untuk age-gate)
        provider: string,      // Nama provider (ReelShort, DramaBox, ...)
    }

    // Komponen tombol navigasi kategori pada Sidebar (Flat Pill Design)
    component CategoryPill inherits Rectangle {
        in property <string> label;
        in property <image> icon;
        in property <bool> active;
        callback clicked;

        height: 38px;
        border-radius: 8px;
        background: active ? #E11D48 : (touch.has-hover ? #1E222B : transparent);
        animate background { duration: 150ms; easing: ease-out; }

        touch := TouchArea {
            mouse-cursor: pointer;
            clicked => { root.clicked(); }
        }

        HorizontalLayout {
            padding-left: 14px;
            padding-right: 14px;
            spacing: 10px;
            alignment: start;

            VerticalLayout {
                alignment: center;
                Icon {
                    source: root.icon;
                    tint: active ? #FFFFFF : #9CA3AF;
                    width: 15px;
                    height: 15px;
                }
            }

            Text {
                text: label;
                color: active ? #FFFFFF : (touch.has-hover ? #F3F4F6 : #9CA3AF);
                font-size: 13px;
                font-weight: active ? 600 : 400;
                vertical-alignment: center;
            }
        }
    }

    // Komponen kartu media adaptif (Rasio vertikal 9:16 untuk Short Drama, Widescreen untuk Series/Movie)
    component MediaCard inherits Rectangle {
        in property <MediaItem> item;
        // Cover asli (model paralel `covers`, sejajar dengan `items`); kosong saat belum termuat.
        in property <image> cover;
        callback select-item(MediaItem, image);
        callback toggle-fav(int);

        property <bool> is-short: item.category == "Short Drama";
        width: 195px;
        height: 318px;
        border-radius: 12px;
        background: touch.has-hover ? #1E222B : #161920;
        border-width: 1px;
        border-color: touch.has-hover ? #333A48 : #1F242D;
        animate background, border-color { duration: 150ms; }

        touch := TouchArea {
            mouse-cursor: pointer;
            clicked => { root.select-item(root.item, root.cover); }
        }

        VerticalLayout {
            padding: 10px;
            spacing: 10px;

            // Area Poster Flat Design
            Rectangle {
                height: 228px;
                border-radius: 8px;
                background: item.accent_color;
                clip: true;

                // Poster utuh mengisi seluruh area poster untuk semua
                // kategori (Short Drama / Drama Series / Movie sama):
                // satu komponen kartu bersama di daftar, rail beranda,
                // dan semua rekomendasi. Warna flat tampil saat cover
                // belum termuat.
                if (cover.width > 0) : Image {
                    x: 0;
                    y: 0;
                    width: 100%;
                    height: 100%;
                    source: cover;
                    image-fit: ImageFit.cover;
                }

                // Ikon Play halus di tengah saat kursor diarahkan (hover)
                if (touch.has-hover) : Rectangle {
                    width: 42px;
                    height: 42px;
                    border-radius: 21px;
                    background: #E11D48E6;

                    Icon {
                        source: @image-url("assets/icons/play.svg");
                        tint: #FFFFFF;
                        width: 16px;
                        height: 16px;
                        x: 13px;
                        y: 13px;
                    }
                }

                // Badge Kategori di pojok kiri atas
                Rectangle {
                    x: 8px;
                    y: 8px;
                    height: 22px;
                    width: badge-txt.preferred-width + 14px;
                    border-radius: 6px;
                    background: #0F1115D9;

                    badge-txt := Text {
                        text: item.category;
                        color: #F9FAFB;
                        font-size: 10px;
                        font-weight: 600;
                        horizontal-alignment: center;
                        vertical-alignment: center;
                    }
                }

                // Tombol Favorit cepat di pojok kanan atas
                Rectangle {
                    x: parent.width - 34px;
                    y: 8px;
                    width: 26px;
                    height: 26px;
                    border-radius: 13px;
                    background: fav-touch.has-hover ? #262B36 : #0F1115D9;

                    fav-touch := TouchArea {
                        mouse-cursor: pointer;
                        clicked => { root.toggle-fav(root.item.id); }
                    }

                    Icon {
                        source: @image-url("assets/icons/heart.svg");
                        tint: item.is_favorite ? #E11D48 : #E5E7EB;
                        width: 13px;
                        height: 13px;
                        x: 6px;
                        y: 6px;
                    }
                }

                // Bar informasi episode/durasi & rating di bagian bawah poster
                Rectangle {
                    y: parent.height - 26px;
                    height: 26px;
                    width: parent.width;
                    background: #0F1115E6;

                    HorizontalLayout {
                        padding-left: 8px;
                        padding-right: 8px;
                        spacing: 4px;
                        Text {
                            text: item.badge_text;
                            color: #D1D5DB;
                            font-size: 10px;
                            vertical-alignment: center;
                        }
                        Rectangle { horizontal-stretch: 1; }
                        VerticalLayout {
                            alignment: center;
                            visible: item.rating != "–";
                            Icon {
                                source: @image-url("assets/icons/star.svg");
                                tint: #FBBF24;
                                width: 10px;
                                height: 10px;
                            }
                        }
                        Text {
                            text: item.rating;
                            color: #FBBF24;
                            font-size: 10px;
                            font-weight: 600;
                            vertical-alignment: center;
                            visible: item.rating != "–";
                        }
                    }
                }
            }

            // Judul & Metadata Ringkas
            VerticalLayout {
                spacing: 4px;
                Text {
                    text: item.title;
                    color: #F9FAFB;
                    font-size: 13px;
                    font-weight: 600;
                    // Judul utuh sampai 2 baris (tinggi tetap agar
                    // semua kartu sejajar); tanpa elide agar tidak
                    // terpotong sebaris.
                    height: 34px;
                    wrap: word-wrap;
                }
                Text {
                    text: item.year == "" ? (is-short ? "Vertikal Short" : "HD Widescreen") : item.year + " | " + (is-short ? "Vertikal Short" : "HD Widescreen");
                    color: #6B7280;
                    font-size: 11px;
                }
            }
        }
    }

    // Tombol nomor episode di modal detail
    component EpisodeButton inherits Rectangle {
        in property <int> ep;
        in property <int> active-episode;
        callback clicked(int);

        width: 46px;
        height: 34px;
        border-radius: 8px;
        background: root.active-episode == root.ep ? #E11D48 : (ep-touch.has-hover ? #282E3B : #1F242D);
        animate background { duration: 120ms; }

        ep-touch := TouchArea {
            mouse-cursor: pointer;
            clicked => { root.clicked(root.ep); }
        }
        Text {
            text: root.ep;
            color: #FFFFFF;
            font-size: 12px;
            font-weight: 600;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }

    // Area video pemutar: frame libmpv + overlay status (loading / error).
    // Dipakai dua kali: panel tertanam dan overlay fullscreen.
    component PlayerVideoArea inherits Rectangle {
        in property <image> frame;
        in property <bool> loading;
        in property <string> status;
        in property <string> error-text;

        background: #000000;
        clip: true;

        if (frame.width > 0) : Image {
            x: 0;
            y: 0;
            width: 100%;
            height: 100%;
            source: frame;
            image-fit: contain;
        }

        // Tahap loading: judul tahap (status) + keterangan.
        if (loading) : VerticalLayout {
            alignment: center;
            spacing: 8px;
            Text {
                text: "Memuat video…";
                color: #F9FAFB;
                font-size: 15px;
                font-weight: 600;
                horizontal-alignment: center;
            }
            Text {
                text: status;
                color: #9CA3AF;
                font-size: 12px;
                horizontal-alignment: center;
            }
        }

        // Pesan error yang jelas (bukan diam) bila pemutaran gagal.
        if (!loading && error-text != "") : VerticalLayout {
            alignment: center;
            spacing: 8px;
            Text {
                text: "Video gagal diputar";
                color: #F87171;
                font-size: 15px;
                font-weight: 600;
                horizontal-alignment: center;
            }
            Text {
                text: error-text;
                color: #D1D5DB;
                font-size: 12px;
                horizontal-alignment: center;
                wrap: word-wrap;
            }
        }

        // Status lain saat frame belum ada (mis. "Video selesai.").
        if (!loading && error-text == "" && frame.width == 0 && status != "") : Text {
            text: status;
            color: #9CA3AF;
            font-size: 14px;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }

    // Bar kontrol pemutar (jeda/lanjut, seek, waktu, fullscreen, tutup).
    // Dipakai di panel tertanam maupun overlay fullscreen.
    component PlayerBar inherits Rectangle {
        in property <bool> paused;
        in property <float> progress;
        in property <string> time-text;
        in property <bool> fullscreen;
        callback toggle-pause();
        callback seek(float);
        callback seek-by(float);
        callback toggle-fullscreen();
        in property <bool> has-subtitles: false;
        in property <bool> subtitles-on: true;
        callback toggle-subtitles();
        // Status scrub slider: saat user drag, knob mengikuti jari
        // (scrub-value) dan tidak ditarik balik oleh update progress.
        property <bool> scrubbing: false;
        property <float> scrub-value: 0;
        property <int> scrub-ticks: 0;

        height: 56px;
        background: #13161C;
        border-width: 1px;
        border-color: #1F242D;

        HorizontalLayout {
            // Baris 36 px di tengah bar 56 px. Layout mengisi penuh tinggi
            // parent bila tingginya tidak disebut (anak stretch ikut 56 px
            // sementara tombol 36 px menempel di atas) — jadi tinggi
            // disebut eksplisit 36 px lalu layout di-tengah-kan.
            height: 36px;
            y: (parent.height - self.height) / 2;
            padding-left: 16px;
            padding-right: 16px;
            spacing: 12px;

            // Mundur 10 detik
            Rectangle {
                width: 36px;
                height: 36px;
                border-radius: 18px;
                background: rw-touch.has-hover ? #282E3B : #1F242D;

                VerticalLayout {
                    alignment: center;
                    HorizontalLayout {
                        alignment: center;
                        Icon {
                            source: @image-url("assets/icons/rewind-10.svg");
                            tint: #FFFFFF;
                            width: 15px;
                            height: 15px;
                        }
                    }
                }

                rw-touch := TouchArea {
                    mouse-cursor: pointer;
                    clicked => { root.seek-by(-10); }
                }
            }

            // Tombol jeda / lanjut
            Rectangle {
                width: 36px;
                height: 36px;
                border-radius: 18px;
                background: playpause-touch.has-hover ? #282E3B : #1F242D;

                VerticalLayout {
                    alignment: center;
                    HorizontalLayout {
                        alignment: center;
                        Icon {
                            source: root.paused ? @image-url("assets/icons/play.svg") : @image-url("assets/icons/pause.svg");
                            tint: #FFFFFF;
                            width: 15px;
                            height: 15px;
                        }
                    }
                }

                playpause-touch := TouchArea {
                    mouse-cursor: pointer;
                    clicked => { root.toggle-pause(); }
                }
            }

            // Maju 10 detik
            Rectangle {
                width: 36px;
                height: 36px;
                border-radius: 18px;
                background: fw-touch.has-hover ? #282E3B : #1F242D;

                VerticalLayout {
                    alignment: center;
                    HorizontalLayout {
                        alignment: center;
                        Icon {
                            source: @image-url("assets/icons/forward-10.svg");
                            tint: #FFFFFF;
                            width: 15px;
                            height: 15px;
                        }
                    }
                }

                fw-touch := TouchArea {
                    mouse-cursor: pointer;
                    clicked => { root.seek-by(10); }
                }
            }

            // Slider seek (0..1 dari durasi). Nilai TIDAK di-bind ke
            // progress: drag pertama memutus binding Slint (Slider menulis
            // propertinya sendiri saat drag) sehingga knob membeku — yang
            // menulis nilai slider adalah drive-timer di bawah, tiap 200 ms
            // saat tidak scrubbing. Selama drag, knob mengikuti jari
            // (scrub-value) dan seek hanya sekali saat dilepas (released).
            slider := Slider {
                horizontal-stretch: 1;
                minimum: 0;
                maximum: 1;
                changed(value) => {
                    if (value > root.progress + 0.0005 || value < root.progress - 0.0005) {
                        root.scrubbing = true;
                        root.scrub-value = value;
                    }
                }
                released(value) => {
                    root.scrub-value = value;
                    root.scrubbing = true;
                    root.scrub-ticks = 0;
                    root.seek(value);
                }
            }

            Text {
                text: root.time-text;
                color: #D1D5DB;
                font-size: 12px;
                vertical-alignment: center;
            }

            // Tombol subtitle (CC) — hanya tampil bila ada subtitle.
            if (root.has-subtitles) : Rectangle {
                width: 36px;
                height: 36px;
                border-radius: 18px;
                background: root.subtitles-on ? #E11D48 : (cc-touch.has-hover ? #282E3B : #1F242D);

                VerticalLayout {
                    alignment: center;
                    HorizontalLayout {
                        alignment: center;
                        Text {
                            text: "CC";
                            color: #FFFFFF;
                            font-size: 11px;
                            font-weight: 700;
                        }
                    }
                }

                cc-touch := TouchArea {
                    mouse-cursor: pointer;
                    clicked => { root.toggle-subtitles(); }
                }
            }

            // Tombol fullscreen (masuk / keluar)
            Rectangle {
                width: 36px;
                height: 36px;
                border-radius: 18px;
                background: fs-touch.has-hover ? #282E3B : #1F242D;

                VerticalLayout {
                    alignment: center;
                    HorizontalLayout {
                        alignment: center;
                        Icon {
                            source: root.fullscreen ? @image-url("assets/icons/minimize.svg") : @image-url("assets/icons/maximize.svg");
                            tint: #E5E7EB;
                            width: 14px;
                            height: 14px;
                        }
                    }
                }

                fs-touch := TouchArea {
                    mouse-cursor: pointer;
                    clicked => { root.toggle-fullscreen(); }
                }
            }
        }

        // Menggerakkan knob mengikuti progress (tiap 200 ms) saat tidak
        // scrubbing; saat scrubbing, menahan posisi scrub sampai progress
        // menyusul seek (maks ~3 dtk), lalu knob kembali mengikuti progress.
        drive-timer := Timer {
            interval: 200ms;
            running: true;
            triggered => {
                if (!root.scrubbing) {
                    slider.value = root.progress;
                } else {
                    root.scrub-ticks += 1;
                    if ((root.progress > root.scrub-value - 0.002 && root.progress < root.scrub-value + 0.002) || root.scrub-ticks > 15) {
                        root.scrubbing = false;
                    }
                }
            }
        }
    }

    // Tombol kecil Sebelumnya / Berikutnya untuk kontrol halaman.
    component PagerButton inherits Rectangle {
        in property <string> label;
        in property <bool> enabled;
        callback clicked;

        width: 104px;
        height: 34px;
        border-radius: 8px;
        background: !root.enabled ? #161920 : (pager-touch.has-hover ? #232833 : #1F242D);
        border-width: 1px;
        border-color: #2C3340;

        pager-touch := TouchArea {
            mouse-cursor: pointer;
            enabled: root.enabled;
            clicked => { root.clicked(); }
        }

        Text {
            text: root.label;
            color: root.enabled ? #F3F4F6 : #4B5563;
            font-size: 12px;
            font-weight: 600;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }

    // === Struktur data redesign (paritas layout website) ===
    export struct HeroSlide {
        slug: string,
        title: string,
        synopsis: string,
        badge: string,        // "Viral" / "Sedang Naik Daun" / "Paling Populer"
        badge_color: color,
        episodes_text: string,
        rating: string,
        views_text: string,
        provider: string,
        maturity: string,
    }

    export struct ViralItem {
        rank: int,
        title: string,
        provider: string,
        views_text: string,
        episodes: int,
        has_nextplay: bool,
        slug: string,
        cover_url: string,
    }

    export struct EpisodeItem {
        number: int,
        title: string,
        locked: bool,
        available: bool,
    }

    export struct HistoryItem {
        item_id: int,
        slug: string,
        title: string,
        category: string,
        episode: int,
        position_text: string,
        duration_text: string,
        progress: float,
        cover_url: string,
    }

    export struct ProviderItem {
        slug: string,
        name: string,
        count: int,
    }

    // Detail film dari omdb_data (lihat spec §2.3). Semua string; "" = tidak ada.
    export struct FilmDetail {
        year: string,
        duration: string,
        imdb_rating: string,
        imdb_votes: string,
        views_text: string,
        director: string,
        actors: string,
        writer: string,
        released: string,
        country: string,
        language: string,
        rated: string,
        awards: string,
        boxoffice: string,
        production: string,
        trailer_id: string,
        trailer_url: string,
        rt_value: string,
        mc_value: string,
    }

    // Judul seksi + aksi "Lihat Semua" di kanan (seperti website).
    component SectionTitle inherits HorizontalLayout {
        in property <string> title;
        in property <string> action_label;
        callback action_clicked;

        spacing: 10px;

        Text {
            text: root.title;
            color: #F9FAFB;
            font-size: 17px;
            font-weight: 700;
            vertical-alignment: center;
        }

        Rectangle { horizontal-stretch: 1; }

        if (root.action_label != "") : Rectangle {
            width: action_txt.preferred-width + 8px;
            height: 20px;

            action_txt := Text {
                text: root.action_label;
                color: #E11D48;
                font-size: 12px;
                font-weight: 600;
                vertical-alignment: center;
            }

            TouchArea {
                width: 100%;
                height: 100%;
                mouse-cursor: pointer;
                clicked => { root.action_clicked(); }
            }
        }
    }

    // Satu baris "Label: Nilai" untuk Info film (spec §2.1, urutan 11 baris).
    component InfoRow inherits HorizontalLayout {
        in property <string> label;
        in property <string> value;

        spacing: 12px;

        Text {
            text: root.label;
            color: #6B7280;
            font-size: 12px;
            width: 140px;
            vertical-alignment: top;
        }
        Text {
            text: root.value;
            color: #D1D5DB;
            font-size: 12px;
            wrap: word-wrap;
            horizontal-stretch: 1;
        }
    }

    // Chip kecil (genre / tag / bahasa subtitle).
    component Chip inherits Rectangle {
        in property <string> label;
        callback clicked;

        height: 28px;
        width: chip_txt.preferred-width + 20px;
        border-radius: 14px;
        background: chip_touch.has-hover ? #282E3B : #1F242D;
        border-width: 1px;
        border-color: #2C3340;

        chip_touch := TouchArea {
            mouse-cursor: pointer;
            clicked => { root.clicked(); }
        }

        chip_txt := Text {
            text: "#" + root.label;
            color: #D1D5DB;
            font-size: 11px;
            font-weight: 600;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }

    // === Detail film ala mockup (reference/mockup-film-detail.html) ===
    // Ikon-ikon di bawah diekstrak dari file HTML itu (gaya Feather/stroke,
    // stroke-width 2, viewBox 24; beberapa filled: bintang, play) dan
    // tersimpan di src/assets/icons/ — bukan Lucide.

    // Satu baris "Label : Nilai" kartu Informasi Film (mockup: label 4 kolom
    // : 1 kolom : nilai 7 kolom).
    component FilmInfoRow inherits HorizontalLayout {
        in property <string> label;
        in property <image> icon;
        in property <string> value;

        spacing: 8px;

        HorizontalLayout {
            width: 33%;
            spacing: 8px;

            VerticalLayout {
                alignment: center;
                Icon {
                    source: root.icon;
                    tint: #6B7280;
                    width: 14px;
                    height: 14px;
                }
            }
            Text {
                text: root.label;
                color: #9CA3AF;
                font-size: 12px;
                vertical-alignment: center;
            }
        }
        Text {
            text: ":";
            color: #6B7280;
            font-size: 12px;
            vertical-alignment: center;
        }
        Text {
            text: root.value;
            color: #E5E7EB;
            font-size: 12px;
            font-weight: 500;
            wrap: word-wrap;
            vertical-alignment: top;
            horizontal-stretch: 1;
        }
    }

    // Chip tag/genre ala mockup (bg #1e233a, tanpa awalan "#").
    component TagChip inherits Rectangle {
        in property <string> label;
        callback clicked;

        height: 30px;
        width: chip-txt.preferred-width + 28px;
        border-radius: 15px;
        background: chip-touch.has-hover ? #E11D4833 : #1E233A;
        border-width: 1px;
        border-color: #FFFFFF1A;

        chip-touch := TouchArea {
            mouse-cursor: pointer;
            clicked => { root.clicked(); }
        }

        chip-txt := Text {
            text: root.label;
            color: #E5E7EB;
            font-size: 12px;
            font-weight: 500;
            font-family: "Plus Jakarta Sans";
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }

    // Kartu kaca "Informasi Film" (mockup): gradien 145deg, border putih 6%,
    // watermark film reel samar di kiri bawah.
    component FilmInfoCard inherits Rectangle {
        in property <string> genre;
        in property <string> duration;
        in property <string> year;
        in property <string> director;
        in property <string> actors;

        border-radius: 16px;
        background: @linear-gradient(145deg, #161A2CD9 0%, #101322F2 100%);
        border-width: 1px;
        border-color: #FFFFFF0F;
        clip: true;

        Icon {
            source: @image-url("assets/icons/film-reel.svg");
            tint: #FFFFFF0A;
            width: 112px;
            height: 112px;
            x: -16px;
            y: parent.height - 96px;
        }

        VerticalLayout {
            width: 100%;
            padding: 20px;
            spacing: 14px;

            HorizontalLayout {
                spacing: 10px;
                Rectangle {
                    width: 4px;
                    height: 16px;
                    border-radius: 2px;
                    background: #F43F5E;
                }
                Rectangle {
                    width: 20px;
                    height: 20px;
                    border-radius: 10px;
                    background: #FFFFFF1A;

                    Text {
                        text: "i";
                        color: #D1D5DB;
                        font-size: 12px;
                        font-weight: 700;
                        font-family: "Plus Jakarta Sans";
                        horizontal-alignment: center;
                        vertical-alignment: center;
                    }
                }
                Text {
                    text: "Informasi Film";
                    color: #FFFFFF;
                    font-size: 14px;
                    font-weight: 700;
                    font-family: "Plus Jakarta Sans";
                    vertical-alignment: center;
                }
            }

            VerticalLayout {
                spacing: 10px;
                if (root.genre != "") : FilmInfoRow {
                    label: "Genre";
                    icon: @image-url("assets/icons/tag.svg");
                    value: root.genre;
                }
                if (root.duration != "") : FilmInfoRow {
                    label: "Durasi";
                    icon: @image-url("assets/icons/clock.svg");
                    value: root.duration;
                }
                if (root.year != "") : FilmInfoRow {
                    label: "Tahun";
                    icon: @image-url("assets/icons/calendar.svg");
                    value: root.year;
                }
                if (root.director != "") : FilmInfoRow {
                    label: "Sutradara";
                    icon: @image-url("assets/icons/user.svg");
                    value: root.director;
                }
                if (root.actors != "") : FilmInfoRow {
                    label: "Pemeran";
                    icon: @image-url("assets/icons/users.svg");
                    value: root.actors;
                }
            }
        }
    }

    // Kartu kaca "Sinopsis" (mockup): teks + tombol "Baca Selengkapnya" yang
    // mengembangkan/menciutkan teks; tombol menempel di bawah kartu.
    component FilmSynopsisCard inherits Rectangle {
        in property <string> short-text;
        in property <string> full-text;
        in property <bool> expanded;
        in property <bool> can-expand;
        callback toggle();

        border-radius: 16px;
        background: @linear-gradient(145deg, #161A2CD9 0%, #101322F2 100%);
        border-width: 1px;
        border-color: #FFFFFF0F;
        clip: true;

        VerticalLayout {
            width: 100%;
            padding: 20px;
            spacing: 14px;

            HorizontalLayout {
                spacing: 10px;
                Rectangle {
                    width: 4px;
                    height: 16px;
                    border-radius: 2px;
                    background: #F43F5E;
                }
                VerticalLayout {
                    alignment: center;
                    Icon {
                        source: @image-url("assets/icons/file-text.svg");
                        tint: #D1D5DB;
                        width: 16px;
                        height: 16px;
                    }
                }
                Text {
                    text: "Sinopsis";
                    color: #FFFFFF;
                    font-size: 14px;
                    font-weight: 700;
                    font-family: "Plus Jakarta Sans";
                    vertical-alignment: center;
                }
            }

            Text {
                text: root.expanded ? root.full-text : root.short-text;
                color: #D1D5DB;
                font-size: 12px;
                font-family: "Plus Jakarta Sans";
                wrap: word-wrap;
                vertical-stretch: 1;
            }

            if (root.can-expand) : HorizontalLayout {
                alignment: center;
                Rectangle {
                    height: 28px;
                    width: toggle-txt.preferred-width + 40px;
                    border-radius: 14px;
                    background: toggle-touch.has-hover ? #FFFFFF1A : #FFFFFF0D;
                    border-width: 1px;
                    border-color: #FFFFFF1A;

                    toggle-touch := TouchArea {
                        mouse-cursor: pointer;
                        clicked => { root.toggle(); }
                    }

                    HorizontalLayout {
                        spacing: 6px;
                        alignment: center;
                        toggle-txt := Text {
                            text: root.expanded ? "Sembunyikan" : "Baca Selengkapnya";
                            color: #D1D5DB;
                            font-size: 11px;
                            font-weight: 500;
                            font-family: "Plus Jakarta Sans";
                            vertical-alignment: center;
                        }
                        VerticalLayout {
                            alignment: center;
                            Icon {
                                source: root.expanded ? @image-url("assets/icons/chevron-up.svg") : @image-url("assets/icons/chevron-down.svg");
                                tint: #D1D5DB;
                                width: 12px;
                                height: 12px;
                            }
                        }
                    }
                }
            }
        }
    }

    // Kartu kaca "Tag & Genre" (mockup): chip-chips + watermark clapperboard
    // samar di kanan bawah (miring -12deg).
    component FilmTagCard inherits Rectangle {
        in property <[string]> genres;
        in property <[string]> tags;
        callback chip-clicked(string);

        border-radius: 16px;
        background: @linear-gradient(145deg, #161A2CD9 0%, #101322F2 100%);
        border-width: 1px;
        border-color: #FFFFFF0F;
        clip: true;

        Icon {
            source: @image-url("assets/icons/clapperboard-filled.svg");
            tint: #FFFFFF0F;
            width: 96px;
            height: 96px;
            x: parent.width - 80px;
            y: parent.height - 84px;
            transform-rotation: -12deg;
        }

        VerticalLayout {
            width: 100%;
            padding: 20px;
            spacing: 14px;

            HorizontalLayout {
                spacing: 10px;
                Rectangle {
                    width: 4px;
                    height: 16px;
                    border-radius: 2px;
                    background: #F43F5E;
                }
                VerticalLayout {
                    alignment: center;
                    Icon {
                        source: @image-url("assets/icons/tag.svg");
                        tint: #D1D5DB;
                        width: 16px;
                        height: 16px;
                    }
                }
                Text {
                    text: "Tag & Genre";
                    color: #FFFFFF;
                    font-size: 14px;
                    font-weight: 700;
                    font-family: "Plus Jakarta Sans";
                    vertical-alignment: center;
                }
            }

            FlexboxLayout {
                spacing: 8px;
                for g in root.genres : TagChip {
                    label: g;
                    clicked => { root.chip-clicked(g); }
                }
                for t in root.tags : TagChip {
                    label: t;
                    clicked => { root.chip-clicked(t); }
                }
            }

            if (root.genres.length == 0 && root.tags.length == 0) : Text {
                text: "Tidak ada tag.";
                color: #6B7280;
                font-size: 12px;
            }
        }
    }



    // Tombol lingkaran 36px di bar atas hero (mockup: kembali, lonceng, gear).
    component HeroCircleButton inherits Rectangle {
        in property <image> icon;
        in property <color> icon-tint: #D1D5DB;
        callback clicked;

        width: 36px;
        height: 36px;
        border-radius: 18px;
        background: circle-touch.has-hover ? #FFFFFF26 : #161929CC;
        border-width: 1px;
        border-color: #FFFFFF1A;

        circle-touch := TouchArea {
            mouse-cursor: pointer;
            clicked => { root.clicked(); }
        }

        Icon {
            source: root.icon;
            tint: root.icon-tint;
            width: 16px;
            height: 16px;
            x: 10px;
            y: 10px;
        }
    }

    // Tombol pil rounded-full di hero (mockup: "Mulai menonton" gradien rose;
    // Trailer / Daftar Saya / Bagikan bg #1a1e32/80 border putih/10).
    component HeroPillButton inherits Rectangle {
        in property <string> label;
        in property <image> icon;
        in property <color> icon-tint: #D1D5DB;
        in property <bool> active: false;
        in property <bool> primary: false;
        callback clicked;

        height: 40px;
        width: pill-txt.preferred-width + 54px;
        border-radius: 20px;
        background: root.primary ? @linear-gradient(90deg, #FF1E56 0%, #E11D48 100%)
            : (pill-touch.has-hover ? #232842 : #1A1E32CC);
        border-width: 1px;
        border-color: root.primary ? #00000000 : (root.active ? #E11D48 : #FFFFFF1A);

        pill-touch := TouchArea {
            mouse-cursor: pointer;
            clicked => { root.clicked(); }
        }

        HorizontalLayout {
            spacing: 8px;
            alignment: center;
            VerticalLayout {
                alignment: center;
                Icon {
                    source: root.icon;
                    tint: root.primary ? #FFFFFF : root.icon-tint;
                    width: 16px;
                    height: 16px;
                }
            }
            pill-txt := Text {
                text: root.label;
                color: #FFFFFF;
                font-size: 12px;
                font-weight: root.primary ? 700 : 600;
                font-family: "Plus Jakarta Sans";
                vertical-alignment: center;
            }
        }
    }

    // Kartu koleksi statis beranda (spec §1.3 #2 — 8 koleksi, tanpa API).
    component CollectionCard inherits Rectangle {
        in property <string> title;
        in property <string> subtitle;
        in property <color> accent;
        callback clicked;

        height: 92px;
        border-radius: 12px;
        background: root.accent;
        border-width: 1px;
        border-color: #FFFFFF1A;
        clip: true;

        TouchArea {
            mouse-cursor: pointer;
            clicked => { root.clicked(); }
        }

        VerticalLayout {
            padding: 14px;
            spacing: 4px;
            Text {
                text: root.title;
                color: #FFFFFF;
                font-size: 14px;
                font-weight: 700;
                wrap: word-wrap;
            }
            Text {
                text: root.subtitle;
                color: #FFFFFFCC;
                font-size: 11px;
            }
        }
    }

    // Satu baris episode di kolom kanan halaman tonton (spec §5.1):
    // ikon kotak (gembok / ▶ / nomor), judul, sub-label, tag "Login".
    component EpisodeRow inherits Rectangle {
        in property <EpisodeItem> episode;
        in property <bool> active;
        callback clicked(int);

        height: 56px;
        border-radius: 10px;
        background: root.active ? #E11D48 : (row_touch.has-hover ? #1E222B : transparent);
        animate background { duration: 120ms; }

        row_touch := TouchArea {
            mouse-cursor: pointer;
            clicked => { root.clicked(root.episode.number); }
        }

        HorizontalLayout {
            padding-left: 12px;
            padding-right: 12px;
            spacing: 10px;

            // Chip ikon di tengah vertikal baris (tanpa pembungkus ini
            // chip menempel di atas dan teks/check ikut melayang).
            VerticalLayout {
                alignment: center;
                horizontal-stretch: 0;
                Rectangle {
                width: 32px;
                height: 32px;
                border-radius: 8px;
                background: root.active ? #FFFFFF26 : #1F242D;

                VerticalLayout {
                    alignment: center;
                    HorizontalLayout {
                        alignment: center;
                        if (root.episode.locked) : Icon {
                            source: @image-url("assets/icons/lock.svg");
                            tint: root.active ? #FFFFFF : #F87171;
                            width: 13px;
                            height: 13px;
                        }
                        if (!root.episode.locked && root.active) : Icon {
                            source: @image-url("assets/icons/play-filled.svg");
                            tint: #FFFFFF;
                            width: 14px;
                            height: 14px;
                        }
                        if (!root.episode.locked && !root.active) : Text {
                            text: root.episode.number;
                            color: #E5E7EB;
                            font-size: 12px;
                            font-weight: 600;
                            horizontal-alignment: center;
                            vertical-alignment: center;
                        }
                    }
                }
                }
            }

            VerticalLayout {
                alignment: center;
                spacing: 2px;
                Text {
                    text: root.episode.title;
                    color: root.active ? #FFFFFF : #F9FAFB;
                    font-size: 12px;
                    font-weight: 600;
                    overflow: elide;
                }
                Text {
                    text: root.episode.locked ? "Terkunci" : "Tersedia";
                    color: root.active ? #FFFFFFCC : #6B7280;
                    font-size: 11px;
                }
            }

            Rectangle { horizontal-stretch: 1; }

            // Check / label Login sejajar tengah-kanan baris.
            VerticalLayout {
                alignment: center;
                horizontal-stretch: 0;
                if (root.episode.locked) : Text {
                    text: "Login";
                    color: root.active ? #FFFFFF : #F87171;
                    font-size: 10px;
                    font-weight: 700;
                    vertical-alignment: center;
                }
                if (root.active) : Icon {
                    source: @image-url("assets/icons/check.svg");
                    tint: #FFFFFF;
                    width: 16px;
                    height: 16px;
                }
            }
        }
    }

    // Kartu episode di halaman detail drama/drakor (grid 2 kolom, spec §3.1).
    component DetailEpisodeCard inherits Rectangle {
        in property <EpisodeItem> episode;
        in property <bool> active;
        callback clicked(int);

        width: 320px;
        height: 64px;
        border-radius: 12px;
        background: card_touch.has-hover ? #1E222B : #161920;
        border-width: 1px;
        border-color: root.active ? #E11D48 : #1F242D;

        card_touch := TouchArea {
            mouse-cursor: pointer;
            clicked => { root.clicked(root.episode.number); }
        }

        HorizontalLayout {
            padding: 12px;
            spacing: 10px;

            Rectangle {
                width: 40px;
                height: 40px;
                border-radius: 10px;
                background: #E11D48;

                VerticalLayout {
                    alignment: center;
                    HorizontalLayout {
                        alignment: center;
                        Icon {
                            source: @image-url("assets/icons/play.svg");
                            tint: #FFFFFF;
                            width: 14px;
                            height: 14px;
                        }
                    }
                }
            }

            VerticalLayout {
                alignment: center;
                spacing: 2px;
                Text {
                    text: root.episode.title;
                    color: #F9FAFB;
                    font-size: 12px;
                    font-weight: 600;
                    overflow: elide;
                }
                Text {
                    text: "Episode " + root.episode.number;
                    color: #6B7280;
                    font-size: 11px;
                }
            }

            Rectangle { horizontal-stretch: 1; }

            VerticalLayout {
                alignment: center;
                if (root.episode.locked) : Icon {
                    source: @image-url("assets/icons/lock.svg");
                    tint: #F87171;
                    width: 14px;
                    height: 14px;
                }
                if (!root.episode.locked) : Icon {
                    source: @image-url("assets/icons/check.svg");
                    tint: #34D399;
                    width: 14px;
                    height: 14px;
                }
            }
        }
    }

    // Kartu chart viral (spec §1.3 #1): cover kiri + teks kanan + tombol penuh.
    component ViralCard inherits Rectangle {
        in property <ViralItem> item;
        in property <image> cover;
        callback open-item(string, bool);

        width: 268px;
        height: 176px;
        border-radius: 12px;
        background: #161920;
        border-width: 1px;
        border-color: #1F242D;

        VerticalLayout {
            padding: 12px;
            spacing: 10px;

            HorizontalLayout {
                spacing: 10px;

                Rectangle {
                    width: 88px;
                    height: 118px;
                    border-radius: 8px;
                    background: #232833;
                    clip: true;

                    if (root.cover.width > 0) : Image {
                        x: 0;
                        y: 0;
                        width: 100%;
                        height: 100%;
                        source: root.cover;
                        image-fit: ImageFit.cover;
                    }
                    if (root.cover.width == 0) : Text {
                        text: "#" + root.item.rank;
                        color: #E11D48;
                        font-size: 20px;
                        font-weight: 700;
                        horizontal-alignment: center;
                        vertical-alignment: center;
                    }
                }

                VerticalLayout {
                    spacing: 4px;
                    Text {
                        text: "#" + root.item.rank + "  " + root.item.title;
                        color: #F9FAFB;
                        font-size: 12px;
                        font-weight: 700;
                        wrap: word-wrap;
                    }
                    Text {
                        text: root.item.provider;
                        color: #9CA3AF;
                        font-size: 11px;
                    }
                    Text {
                        text: root.item.views_text + " ditonton • " + root.item.episodes + " episode";
                        color: #6B7280;
                        font-size: 11px;
                        wrap: word-wrap;
                    }
                }
            }

            Rectangle {
                height: 30px;
                border-radius: 8px;
                background: root.item.has_nextplay ? (viral_touch.has-hover ? #F43F5E : #E11D48) : #1F242D;

                viral_touch := TouchArea {
                    mouse-cursor: pointer;
                    enabled: root.item.has_nextplay;
                    clicked => { root.open-item(root.item.slug, root.item.has_nextplay); }
                }

                Text {
                    text: root.item.has_nextplay ? "Tonton" : "Belum tersedia";
                    color: root.item.has_nextplay ? #FFFFFF : #6B7280;
                    font-size: 12px;
                    font-weight: 600;
                    horizontal-alignment: center;
                    vertical-alignment: center;
                }
            }
        }
    }

    // Kartu Lanjutkan Menonton / Riwayat: poster + judul + bilah progres.
    component HistoryCard inherits Rectangle {
        in property <HistoryItem> item;
        in property <image> cover;
        callback resume-item(int, int, float);

        width: 268px;
        height: 176px;
        border-radius: 12px;
        background: #161920;
        border-width: 1px;
        border-color: #1F242D;

        TouchArea {
            mouse-cursor: pointer;
            clicked => { root.resume-item(root.item.item_id, root.item.episode, root.item.progress); }
        }

        VerticalLayout {
            padding: 12px;
            spacing: 10px;

            HorizontalLayout {
                spacing: 10px;

                Rectangle {
                    width: 88px;
                    height: 118px;
                    border-radius: 8px;
                    background: #232833;
                    clip: true;

                    if (root.cover.width > 0) : Image {
                        x: 0;
                        y: 0;
                        width: 100%;
                        height: 100%;
                        source: root.cover;
                        image-fit: ImageFit.cover;
                    }
                }

                VerticalLayout {
                    spacing: 4px;
                    Text {
                        text: root.item.title;
                        color: #F9FAFB;
                        font-size: 12px;
                        font-weight: 700;
                        wrap: word-wrap;
                    }
                    Text {
                        text: root.item.category + " • Episode " + root.item.episode;
                        color: #9CA3AF;
                        font-size: 11px;
                    }
                    Text {
                        text: "Lanjutkan dari " + root.item.position_text + " / " + root.item.duration_text;
                        color: #E11D48;
                        font-size: 11px;
                        font-weight: 600;
                    }
                }
            }

            // Bilah progres tontonan
            Rectangle {
                height: 6px;
                border-radius: 3px;
                background: #232833;

                Rectangle {
                    x: 0;
                    y: 0;
                    width: parent.width * root.item.progress;
                    height: 100%;
                    border-radius: 3px;
                    background: #E11D48;
                }
            }
        }
    }

    // Grid kartu media (dipakai beranda "Semua Koleksi" + halaman daftar).
    component MediaGrid inherits FlexboxLayout {
        in property <[MediaItem]> items;
        in property <[image]> covers;
        callback item_selected(MediaItem, image);
        callback item_toggle_fav(int);

        spacing: 16px;
        alignment: start;

        for item[index] in root.items : MediaCard {
            item: item;
            cover: root.covers[index];
            select-item(clicked-item, clicked-cover) => {
                root.item_selected(clicked-item, clicked-cover);
            }
            toggle-fav(id) => {
                root.item_toggle_fav(id);
            }
        }
    }

    // Rail horizontal website (spec §1.3): judul + kartu scroll horizontal.
    component RailSection inherits VerticalLayout {
        in property <string> title;
        in property <string> action_label;
        in property <[MediaItem]> items;
        in property <[image]> covers;
        callback see_all();
        callback item_selected(MediaItem, image);
        callback item_toggle_fav(int);

        spacing: 12px;

        SectionTitle {
            title: root.title;
            action_label: root.action_label;
            action_clicked => { root.see_all(); }
        }

        if (root.items.length == 0) : Text {
            text: "Memuat…";
            color: #6B7280;
            font-size: 12px;
        }

        if (root.items.length > 0) : HorizontalLayout {
            spacing: 12px;
            // Tinggi rail = kartu utuh (318px) + ruang scrollbar.
            // Tanpa tinggi eksplisit ScrollView mengecil ke tinggi
            // panah (~36px) dan poster terpotong hanya seiris.
            height: 330px;

            // Panah geser kiri (tengah vertikal rail)
            VerticalLayout {
                alignment: center;
                horizontal-stretch: 0;
                Rectangle {
                width: 36px;
                height: 36px;
                border-radius: 18px;
                background: rail_prev_touch.has-hover ? #282E3B : #1F242D;
                border-width: 1px;
                border-color: #2C3340;

                rail_prev_touch := TouchArea {
                    mouse-cursor: pointer;
                    clicked => { rail_scroll.content-x = (rail_scroll.content-x - 600px).max(0px); }
                }

                Icon {
                    source: @image-url("assets/icons/chevron-left.svg");
                    tint: #E5E7EB;
                    width: 15px;
                    height: 15px;
                    x: 10px;
                    y: 10px;
                }
                }
            }

            rail_scroll := ScrollView {
                horizontal-stretch: 1;
                height: 330px;
                content-x: 0px;

                HorizontalLayout {
                    spacing: 16px;

                    for item[index] in root.items : MediaCard {
                        item: item;
                        cover: root.covers[index];
                        select-item(clicked-item, clicked-cover) => {
                            root.item_selected(clicked-item, clicked-cover);
                        }
                        toggle-fav(id) => {
                            root.item_toggle_fav(id);
                        }
                    }
                }
            }

            // Panah geser kanan (tengah vertikal rail)
            VerticalLayout {
                alignment: center;
                horizontal-stretch: 0;
                Rectangle {
                width: 36px;
                height: 36px;
                border-radius: 18px;
                background: rail_next_touch.has-hover ? #282E3B : #1F242D;
                border-width: 1px;
                border-color: #2C3340;

                rail_next_touch := TouchArea {
                    mouse-cursor: pointer;
                    clicked => { rail_scroll.content-x = rail_scroll.content-x + 600px; }
                }

                Icon {
                    source: @image-url("assets/icons/chevron-right.svg");
                    tint: #E5E7EB;
                    width: 15px;
                    height: 15px;
                    x: 10px;
                    y: 10px;
                }
                }
            }
        }
    }

    // Carousel hero beranda (spec §1.2): banner 16:9 + badge + judul + meta
    // + sinopsis + CTA + indikator + counter + prev/next; auto 9 detik,
    // jeda saat kursor di atas hero. Di aplikasi: di atas area konten,
    // di samping kanan sidebar (sidebar tetap ada).
    component HeroCarousel inherits Rectangle {
        in property <[HeroSlide]> slides;
        in property <[image]> banners;
        in property <int> index;
        callback play_slide(string);
        callback detail_slide(string);
        callback index_changed(int);

        height: 420px;
        border-radius: 16px;
        background: #161920;
        clip: true;

        // Banner slide aktif (atau cover bila banner belum termuat)
        if (root.slides.length > 0 && root.index < root.banners.length && root.banners[root.index].width > 0) : Image {
            x: 0;
            y: 0;
            width: 100%;
            height: 100%;
            source: root.banners[root.index];
            image-fit: ImageFit.cover;
        }

        // Gradien kiri (teks terbaca) + bawah
        Rectangle {
            x: 0;
            y: 0;
            width: 100%;
            height: 100%;
            background: @linear-gradient(90deg, #0F1115E6, #0F111580 55%, #0F111500);
        }
        Rectangle {
            x: 0;
            y: parent.height - 160px;
            width: 100%;
            height: 160px;
            background: @linear-gradient(180deg, #0F111500, #0F1115);
        }

        // Area hover (di belakang konten agar tombol tetap bisa diklik);
        // auto-advance jeda saat kursor di atas hero.
        hero_touch := TouchArea {
            x: 0;
            y: 0;
            width: 100%;
            height: 100%;
        }

        hero_timer := Timer {
            interval: 9s;
            running: root.slides.length > 1 && !hero_touch.has-hover;
            triggered => {
                root.index_changed(Math.mod(root.index + 1, root.slides.length));
            }
        }

        if (root.slides.length == 0) : VerticalLayout {
            alignment: center;
            spacing: 10px;
            Text {
                text: "Nonton Short Drama Gratis, Subtitle Indonesia";
                color: #F9FAFB;
                font-size: 20px;
                font-weight: 700;
                horizontal-alignment: center;
            }
            Text {
                text: "Memuat hero…";
                color: #9CA3AF;
                font-size: 13px;
                horizontal-alignment: center;
            }
        }

        if (root.slides.length > 0) : VerticalLayout {
            x: 28px;
            y: 24px;
            width: 58%;
            height: parent.height - 80px;
            spacing: 10px;
            alignment: end;

            // Baris badge: sumber + Subtitle Indonesia + Sorotan n/total
            HorizontalLayout {
                spacing: 8px;
                Rectangle {
                    height: 24px;
                    width: hero_badge_txt.preferred-width + 18px;
                    border-radius: 12px;
                    background: root.slides[root.index].badge_color;

                    hero_badge_txt := Text {
                        text: root.slides[root.index].badge;
                        color: #FFFFFF;
                        font-size: 11px;
                        font-weight: 700;
                        horizontal-alignment: center;
                        vertical-alignment: center;
                    }
                }
                Rectangle {
                    height: 24px;
                    width: 128px;
                    border-radius: 12px;
                    background: #FFFFFF26;
                    Text {
                        text: "Subtitle Indonesia";
                        color: #FFFFFF;
                        font-size: 11px;
                        font-weight: 600;
                        horizontal-alignment: center;
                        vertical-alignment: center;
                    }
                }
                Text {
                    text: "Sorotan " + (root.index + 1) + "/" + root.slides.length;
                    color: #D1D5DB;
                    font-size: 11px;
                    vertical-alignment: center;
                }
            }

            Text {
                text: root.slides[root.index].title;
                color: #FFFFFF;
                font-size: 30px;
                font-weight: 800;
                wrap: word-wrap;
            }

            Text {
                text: root.slides[root.index].episodes_text
                    + (root.slides[root.index].rating != "–" ? "   ★ " + root.slides[root.index].rating : "")
                    + "   " + root.slides[root.index].views_text + " ditonton"
                    + "   " + root.slides[root.index].provider;
                color: #D1D5DB;
                font-size: 12px;
            }

            Text {
                text: root.slides[root.index].synopsis;
                color: #E5E7EB;
                font-size: 13px;
                wrap: word-wrap;
            }

            HorizontalLayout {
                spacing: 10px;

                Rectangle {
                    height: 40px;
                    width: 168px;
                    border-radius: 10px;
                    background: hero_play_touch.has-hover ? #F3F4F6 : #FFFFFF;

                    hero_play_touch := TouchArea {
                        mouse-cursor: pointer;
                        clicked => { root.play_slide(root.slides[root.index].slug); }
                    }

                    HorizontalLayout {
                        spacing: 8px;
                        alignment: center;
                        Icon {
                            source: @image-url("assets/icons/play.svg");
                            tint: #0F1115;
                            width: 13px;
                            height: 13px;
                        }
                        Text {
                            text: "Tonton Sekarang";
                            color: #0F1115;
                            font-size: 13px;
                            font-weight: 700;
                            vertical-alignment: center;
                        }
                    }
                }

                Rectangle {
                    height: 40px;
                    width: 140px;
                    border-radius: 10px;
                    background: hero_detail_touch.has-hover ? #FFFFFF33 : #FFFFFF1F;
                    border-width: 1px;
                    border-color: #FFFFFF40;

                    hero_detail_touch := TouchArea {
                        mouse-cursor: pointer;
                        clicked => { root.detail_slide(root.slides[root.index].slug); }
                    }

                    Text {
                        text: "Detail Drama";
                        color: #FFFFFF;
                        font-size: 13px;
                        font-weight: 600;
                        horizontal-alignment: center;
                        vertical-alignment: center;
                    }
                }
            }
        }

        // Label maturity di tepi kanan (hanya bila ada)
        if (root.slides.length > 0 && root.slides[root.index].maturity != "") : Rectangle {
            x: parent.width - 92px;
            y: (parent.height - 34px) / 2;
            width: 92px;
            height: 34px;
            background: #00000073;
            border-width: 1px;
            border-color: #FFFFFF40;

            Text {
                text: root.slides[root.index].maturity;
                color: #FFFFFF;
                font-size: 12px;
                font-weight: 700;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
        }

        // Indikator + counter + prev/next
        if (root.slides.length > 1) : HorizontalLayout {
            x: 28px;
            y: parent.height - 44px;
            spacing: 8px;

            for s[i] in root.slides : Rectangle {
                width: i == root.index ? 32px : 16px;
                height: 8px;
                border-radius: 4px;
                background: i == root.index ? #FFFFFF : #FFFFFF4D;
                animate width { duration: 200ms; }

                TouchArea {
                    mouse-cursor: pointer;
                    clicked => { root.index_changed(i); }
                }
            }

            Text {
                text: (root.index + 1) + " / " + root.slides.length;
                color: #D1D5DB;
                font-size: 12px;
                font-weight: 600;
                vertical-alignment: center;
            }

            Rectangle { horizontal-stretch: 1; }

            Rectangle {
                width: 36px;
                height: 36px;
                border-radius: 18px;
                background: hero_prev_touch.has-hover ? #FFFFFF33 : #FFFFFF1F;
                border-width: 1px;
                border-color: #FFFFFF40;

                hero_prev_touch := TouchArea {
                    mouse-cursor: pointer;
                    clicked => { root.index_changed(Math.mod(root.index - 1 + root.slides.length, root.slides.length)); }
                }

                Icon {
                    source: @image-url("assets/icons/chevron-left.svg");
                    tint: #FFFFFF;
                    width: 15px;
                    height: 15px;
                    x: 10px;
                    y: 10px;
                }
            }

            Rectangle {
                width: 36px;
                height: 36px;
                border-radius: 18px;
                background: hero_next_touch.has-hover ? #FFFFFF33 : #FFFFFF1F;
                border-width: 1px;
                border-color: #FFFFFF40;

                hero_next_touch := TouchArea {
                    mouse-cursor: pointer;
                    clicked => { root.index_changed(Math.mod(root.index + 1, root.slides.length)); }
                }

                Icon {
                    source: @image-url("assets/icons/chevron-right.svg");
                    tint: #FFFFFF;
                    width: 15px;
                    height: 15px;
                    x: 10px;
                    y: 10px;
                }
            }
        }
    }


    // Panel pemutar tertanam (dipakai di halaman detail film + halaman
    // tonton): area video + bar kontrol + baris judul. Fullscreen
    // ditangani overlay terpisah di AppWindow.
    component PlayerPanel inherits Rectangle {
        in property <image> frame;
        in property <bool> loading;
        in property <string> status;
        in property <string> error_text;
        in property <bool> paused;
        in property <float> progress;
        in property <string> time_text;
        in property <bool> has_subtitles;
        in property <bool> subtitles_on;
        in property <string> title;
        callback toggle_pause();
        callback seek(float);
        callback seek-by(float);
        callback toggle_fullscreen();
        callback toggle_subtitles();

        // Zona video 16:9 + bar kontrol 56px + bar judul 34px.
        // (Dulu tinggi tetap 464px — di jendela sempit panel jadi terlalu
        // tinggi dan tidak 16:9.)
        height: root.width * 9 / 16 + 90px;
        border-radius: 12px;
        background: #000000;
        border-width: 1px;
        border-color: #2C3340;
        clip: true;

        VerticalLayout {
            PlayerVideoArea {
                vertical-stretch: 1;
                frame: root.frame;
                loading: root.loading;
                status: root.status;
                error-text: root.error_text;
            }

            PlayerBar {
                paused: root.paused;
                progress: root.progress;
                time-text: root.time_text;
                fullscreen: false;
                has-subtitles: root.has-subtitles;
                subtitles-on: root.subtitles_on;
                toggle-pause => { root.toggle_pause(); }
                seek(value) => { root.seek(value); }
                seek-by(value) => { root.seek-by(value); }
                toggle-fullscreen => { root.toggle_fullscreen(); }
                toggle-subtitles => { root.toggle_subtitles(); }
            }

            Rectangle {
                height: 34px;
                background: #0F1115;

                HorizontalLayout {
                    padding-left: 16px;
                    padding-right: 16px;
                    spacing: 8px;
                    Text {
                        text: root.title;
                        color: #F9FAFB;
                        font-size: 12px;
                        font-weight: 600;
                        vertical-alignment: center;
                        overflow: elide;
                    }
                    Text {
                        text: root.error_text != "" ? "Gagal memutar" : root.status;
                        color: #6B7280;
                        font-size: 11px;
                        vertical-alignment: center;
                    }
                }
            }
        }
    }

    // Jendela Utama Aplikasi
    export component AppWindow inherits Window {
        title: "NextPlay";
        min-width: 1024px;
        min-height: 680px;
        background: #0F1115;

        in-out property <string> active-category: "Beranda";
        in-out property <string> search-query: "";
        in-out property <[MediaItem]> items;
        in-out property <bool> show-detail: false;
        in-out property <MediaItem> selected-item;
        in-out property <int> active-episode: 1;
        in-out property <string> status-banner: "";
        in-out property <string> count-label: "";
        in-out property <bool> loading: false;
        // Model cover paralel dengan `items` (baris ke-i = cover item ke-i).
        in-out property <[image]> covers;
        in-out property <image> selected-cover;
        // Backdrop 16:9 film terpilih (hero detail film); kosong = fallback cover.
        in-out property <image> selected-backdrop;
        // Apakah episode aktif bisa diputar di aplikasi (ada stream URL).
        in-out property <bool> selected-can-play-in-app: false;
        // Filter genre + sort (label tampil; nilai query dipetakan di Rust).
        in-out property <[string]> genre-options;
        in-out property <string> selected-genre: "Semua Genre";
        in-out property <[string]> sort-options: ["Standar", "Terbaru", "Populer", "Judul A–Z", "Rating"];
        in-out property <string> selected-sort: "Standar";
        // Kontrol halaman (Y dari pagination.total_pages API).
        in-out property <int> current-page: 1;
        in-out property <int> total-pages: 1;
        in-out property <bool> show-pagination: true;
        // Pemutar video tertanam di dalam tampilan utama (bukan overlay
        // layar penuh; fullscreen hanya bila player-fullscreen true).
        in-out property <image> player-frame;
        in-out property <bool> show-player: false;
        in-out property <bool> player-fullscreen: false;
        in-out property <string> player-title: "";
        in-out property <string> player-status: "";
        in-out property <string> player-error: "";
        in-out property <bool> player-loading: false;
        in-out property <string> player-time: "";
        in-out property <float> player-progress: 0;
        in-out property <bool> player-paused: false;
        // Login Google (SSO loopback): email kosong = belum login.
        in-out property <string> auth-email: "";
        in-out property <bool> auth-loading: false;
        // Pesan error login terakhir — menetap di sidebar sampai login
        // berikutnya dicoba atau diketuk untuk menutup (banner sesaat
        // mudah tertimpa banner lain, mis. saat membuka film).
        in-out property <string> auth-error: "";

        // === Redesign (paritas layout website): tampilan + data halaman ===
        // view: "home" | "list" | "detail" | "watch" | "viral" | "genre"
        //     | "provider" | "history"
        in-out property <string> view: "home";
        in-out property <string> detail-kind: ""; // "film" | "drama" | "drakor"
        // Hero beranda (spec §1.2)
        in-out property <[HeroSlide]> hero-slides;
        in-out property <[image]> hero-banners;
        in-out property <int> hero-index: 0;
        // Rail beranda (spec §1.3) — model covers paralel seperti items/covers
        in-out property <[MediaItem]> trending-rail-items;
        in-out property <[image]> trending-rail-covers;
        in-out property <[MediaItem]> popular-rail-items;
        in-out property <[image]> popular-rail-covers;
        in-out property <[MediaItem]> film-rail-items;
        in-out property <[image]> film-rail-covers;
        in-out property <[MediaItem]> drakor-rail-items;
        in-out property <[image]> drakor-rail-covers;
        in-out property <[MediaItem]> latest-items;
        in-out property <[image]> latest-covers;
        // Chart viral (spec §1.3 #1 + halaman /trending-viral)
        in-out property <[ViralItem]> viral-items;
        in-out property <[image]> viral-covers;
        // Lanjutkan Menonton / Riwayat (lokal, tanpa API)
        in-out property <[HistoryItem]> history-items;
        in-out property <[image]> history-covers;
        // Provider + genre (halaman pendukung)
        in-out property <[ProviderItem]> providers;
        in-out property <[string]> genre-drama;
        in-out property <[string]> genre-drakor;
        in-out property <[string]> genre-film;
        in-out property <string> current-provider: "";
        // Halaman detail (spec §2–§4)
        in-out property <FilmDetail> film-detail;
        in-out property <[EpisodeItem]> detail-episodes;
        in-out property <string> detail-views-text: "";
        in-out property <string> detail-updated-text: "";
        in-out property <string> detail-available-text: "";
        in-out property <string> detail-year: "";
        in-out property <string> detail-country: "";
        in-out property <[string]> detail-genres;
        in-out property <[string]> detail-tags;
        in-out property <bool> detail-loading: false;
        in-out property <string> detail-resume-text: "";
        in-out property <int> detail-resume-episode: 1;
        in-out property <float> detail-resume-position: 0;
        // Detail film ala mockup (reference/mockup-film-detail.html)
        in-out property <string> toast-text: "";
        in-out property <int> toast-seq: 0;
        in-out property <bool> synopsis-expanded: false;
        in-out property <string> detail-synopsis-short: "";
        in-out property <string> film-genre-text: "";
        in-out property <bool> film-hero-locked: false;
        in-out property <bool> show-notifications: false;
        in-out property <bool> show-settings: false;
        // Rekomendasi (detail + tonton)
        in-out property <[MediaItem]> related-items;
        in-out property <[image]> related-covers;
        // Halaman tonton (spec §5.1–§5.2)
        in-out property <string> watch-episode-title: "";
        in-out property <bool> watch-locked: false;
        in-out property <string> watch-subtitle-text: "";
        in-out property <bool> autoplay: true;
        in-out property <int> autoplay-countdown: 0;
        in-out property <int> autoplay-next-episode: 0;
        in-out property <string> watch-resume-text: "";
        in-out property <bool> player-has-subtitles: false;
        in-out property <bool> player-subtitles-on: true;
        // Age-gate (spec §5.4): "" = tidak ada; selain itu label batas usia
        in-out property <string> age-gate-required: "";

        callback filter-changed(string, string);
        callback toggle-favorite(int);
        callback page-prev();
        callback page-next();
        callback genre-changed(string);
        callback sort-changed(string);
        callback player-toggle-pause();
        callback player-seek(float);
        callback player-seek-by(float);
        callback player-toggle-fullscreen();
        callback login-requested();
        callback logout-requested();
        // Redesign: navigasi + halaman detail/tonton
        callback hero-play(string);
        callback hero-detail(string);
        callback open-collection(int);
        callback viral-open(string, bool);
        callback provider-opened(string);
        callback genre-chip(string, string);
        callback back-requested();
        callback scroll-to-top();
        scroll-to-top() => { main_scroll.content-y = 0px; }
        callback open-detail(int);
        callback detail-play();
        callback detail-episode-selected(int);
        callback detail-trailer();
        callback detail-resume();
        callback detail-share();
        callback film-rec-see-all();
        callback watch-episode-selected(int);
        callback watch-prev();
        callback watch-next();
        callback watch-open-browser();
        callback autoplay-toggled(bool);
        callback autoplay-cancelled();
        callback autoplay-now();
        callback subtitle-load-requested();
        callback age-gate-confirmed();
        callback age-gate-cancelled();
        callback player-toggle-subtitles();
        callback history-resume(int, int, float);
        callback history-cleared();
        callback watch-resume-from-start();
        callback watch-resume-dismissed();

        // Debounce pencarian (~300 ms): tiap ketikan me-restart timer
        // ini; fetch API baru jalan 300 ms setelah ketikan TERAKHIR,
        // bukan per ketikan (sebelumnya tiap ketikan = 1 thread + 1
        // client + 1 request API). Navigasi kategori tetap langsung
        // karena memanggil filter-changed tanpa lewat timer ini.
        // PENTING: satu tembakan (one-shot). Slint default
        // `running: true`, jadi tanpa `running: false` di sini
        // `triggered` menembak tiap 300 ms selamanya dan
        // `filter-changed` menendang halaman detail/tonton kembali
        // ke daftar (bug 2026-12-10). `edited` menghidupkannya
        // lagi via stop()+start().
        search-debounce := Timer {
            interval: 300ms;
            running: false;
            triggered => {
                self.running = false;
                root.filter-changed(root.active-category, root.search-query);
            }
        }

        HorizontalLayout {
            // 1. SIDEBAR NAVIGASI KIRI (Flat & Minimalis)
            Rectangle {
                width: 230px;
                background: #13161C;
                border-width: 1px;
                border-color: #1F242D;

                VerticalLayout {
                    padding: 20px;
                    spacing: 24px;

                    // Logo & Nama Aplikasi
                    HorizontalLayout {
                        spacing: 10px;
                        Rectangle {
                            width: 30px;
                            height: 30px;
                            border-radius: 8px;
                            background: #E11D48;
                            Icon {
                                source: @image-url("assets/icons/play.svg");
                                tint: #FFFFFF;
                                width: 13px;
                                height: 13px;
                                x: 8px;
                                y: 8px;
                            }
                        }
                        VerticalLayout {
                            alignment: center;
                            Text {
                                text: "NextPlay";
                                color: #F9FAFB;
                                font-size: 17px;
                                font-weight: 700;
                            }
                            Text {
                                text: "Short Drama • Series • Movie";
                                color: #6B7280;
                                font-size: 10px;
                            }
                        }
                    }

                    // Menu Navigasi (dipetakan dari header website, spec §0)
                    VerticalLayout {
                        spacing: 6px;
                        Text {
                            text: "MENU";
                            color: #4B5563;
                            font-size: 10px;
                            font-weight: 700;
                            letter-spacing: 1px;
                        }

                        CategoryPill {
                            icon: @image-url("assets/icons/zap.svg");
                            label: "Beranda";
                            active: root.active-category == "Beranda";
                            clicked => {
                                root.active-category = "Beranda";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }
                        CategoryPill {
                            icon: @image-url("assets/icons/layout-grid.svg");
                            label: "Semua Koleksi";
                            active: root.active-category == "Semua";
                            clicked => {
                                root.active-category = "Semua";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }
                        CategoryPill {
                            icon: @image-url("assets/icons/smartphone.svg");
                            label: "Short Drama";
                            active: root.active-category == "Short Drama";
                            clicked => {
                                root.active-category = "Short Drama";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }
                        CategoryPill {
                            icon: @image-url("assets/icons/tv.svg");
                            label: "Drama Series";
                            active: root.active-category == "Drama Series";
                            clicked => {
                                root.active-category = "Drama Series";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }
                        CategoryPill {
                            icon: @image-url("assets/icons/clapperboard.svg");
                            label: "Movie";
                            active: root.active-category == "Movie";
                            clicked => {
                                root.active-category = "Movie";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }
                        CategoryPill {
                            icon: @image-url("assets/icons/star.svg");
                            label: "Viral";
                            active: root.active-category == "Viral";
                            clicked => {
                                root.active-category = "Viral";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }

                        Text {
                            text: "JELAJAHI";
                            color: #4B5563;
                            font-size: 10px;
                            font-weight: 700;
                            letter-spacing: 1px;
                        }

                        CategoryPill {
                            icon: @image-url("assets/icons/tag.svg");
                            label: "Genre";
                            active: root.active-category == "Genre";
                            clicked => {
                                root.active-category = "Genre";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }
                        CategoryPill {
                            icon: @image-url("assets/icons/play.svg");
                            label: "Provider";
                            active: root.active-category == "Provider";
                            clicked => {
                                root.active-category = "Provider";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }
                        CategoryPill {
                            icon: @image-url("assets/icons/heart.svg");
                            label: "Daftar Saya";
                            active: root.active-category == "Favorit";
                            clicked => {
                                root.active-category = "Favorit";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }
                        CategoryPill {
                            icon: @image-url("assets/icons/history.svg");
                            label: "Riwayat";
                            active: root.active-category == "Riwayat";
                            clicked => {
                                root.active-category = "Riwayat";
                                root.search-query = "";
                                search-input.text = "";
                                root.filter-changed(root.active-category, root.search-query);
                            }
                        }
                    }

                    Rectangle { vertical-stretch: 1; }

                    // Login Google (SSO lewat browser sekali; sesi tersimpan
                    // di nextplay-session.json dan diperbarui diam-diam).
                    if (root.auth-email == "") : Rectangle {
                        height: 42px;
                        border-radius: 10px;
                        background: root.auth-loading ? #3F1D24 : (login-touch.has-hover ? #F43F5E : #E11D48);
                        animate background { duration: 150ms; }

                        login-touch := TouchArea {
                            mouse-cursor: pointer;
                            enabled: !root.auth-loading;
                            clicked => { root.login-requested(); }
                        }

                        HorizontalLayout {
                            spacing: 8px;
                            alignment: center;
                            Text {
                                text: root.auth-loading ? "Menghubungkan…" : "Login dengan Google";
                                color: #FFFFFF;
                                font-size: 13px;
                                font-weight: 600;
                                vertical-alignment: center;
                            }
                        }
                    }
                    // Pesan error login terakhir — menetap sampai login
                    // berikutnya dicoba atau diketuk untuk menutup.
                    if (root.auth-email == "" && root.auth-error != "") : Rectangle {
                        border-radius: 8px;
                        background: #3F1D24;
                        border-width: 1px;
                        border-color: #7F1D2D;

                        TouchArea {
                            mouse-cursor: pointer;
                            clicked => { root.auth-error = ""; }
                        }

                        VerticalLayout {
                            padding: 8px;
                            spacing: 2px;
                            Text {
                                text: root.auth-error;
                                color: #FCA5A5;
                                font-size: 11px;
                                wrap: word-wrap;
                            }
                            Text {
                                text: "Ketuk untuk menutup.";
                                color: #F87171;
                                font-size: 10px;
                            }
                        }
                    }
                    if (root.auth-email != "") : Rectangle {
                        border-radius: 10px;
                        background: #181C24;
                        border-width: 1px;
                        border-color: #232833;

                        VerticalLayout {
                            padding: 12px;
                            spacing: 8px;
                            Text {
                                text: root.auth-email;
                                color: #E5E7EB;
                                font-size: 11px;
                                font-weight: 600;
                                overflow: elide;
                            }
                            Rectangle {
                                height: 30px;
                                border-radius: 8px;
                                background: logout-touch.has-hover ? #232833 : #161920;
                                border-width: 1px;
                                border-color: #2C3340;

                                logout-touch := TouchArea {
                                    mouse-cursor: pointer;
                                    clicked => { root.logout-requested(); }
                                }

                                Text {
                                    text: "Keluar";
                                    color: #F3F4F6;
                                    font-size: 12px;
                                    font-weight: 600;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                            }
                        }
                    }

                }
            }

            // 2. AREA KONTEN UTAMA (redesign: tampilan berganti per `view`,
            //    mengikuti layout website — spec §0–§5).
            VerticalLayout {
                horizontal-stretch: 1;
                padding: 24px;
                spacing: 20px;

                // Header Bar: Judul Halaman + Kolom Pencarian
                // (disembunyikan di detail film — hero mockup jadi header)
                HorizontalLayout {
                    visible: !(root.view == "detail" && root.detail-kind == "film");
                    spacing: 16px;
                    VerticalLayout {
                        spacing: 3px;
                        Text {
                            text: root.search-query != "" ? "Hasil pencarian"
                                : root.view == "home" ? "Beranda"
                                : root.view == "detail" || root.view == "watch" ? root.selected-item.title
                                : root.active-category == "Semua" ? "Jelajahi Semua Koleksi"
                                : root.active-category == "Favorit" ? "Daftar Saya"
                                : root.active-category == "Viral" ? "Viral & Trending"
                                : root.active-category == "Riwayat" ? "Riwayat Tontonan"
                                : root.active-category;
                            color: #F9FAFB;
                            font-size: 22px;
                            font-weight: 700;
                        }
                        Text {
                            text: root.count-label;
                            color: #6B7280;
                            font-size: 12px;
                        }
                    }

                    Rectangle { horizontal-stretch: 1; }

                    // Kotak Pencarian Real-time (TextInput tanpa latar sendiri,
                    // agar hanya ada satu kotak: Rectangle induk ini)
                    Rectangle {
                        width: 290px;
                        height: 40px;
                        border-radius: 10px;
                        background: #161920;
                        border-width: 1px;
                        border-color: #262B36;

                        // Klik di area mana pun dalam kotak memfokuskan input teks
                        search-focus := TouchArea {
                            width: 100%;
                            height: 100%;
                            mouse-cursor: text;
                            clicked => { search-input.focus(); }
                        }

                        HorizontalLayout {
                            padding-left: 12px;
                            padding-right: 12px;
                            spacing: 8px;
                            VerticalLayout {
                                alignment: center;
                                Icon {
                                    source: @image-url("assets/icons/search.svg");
                                    tint: #9CA3AF;
                                    width: 13px;
                                    height: 13px;
                                }
                            }
                            Rectangle {
                                horizontal-stretch: 1;
                                // Teks placeholder (tampil saat query kosong)
                                Text {
                                    x: 0;
                                    y: 0;
                                    width: 100%;
                                    height: 100%;
                                    text: "Cari short drama, series, movie...";
                                    color: #6B7280;
                                    font-size: 12px;
                                    vertical-alignment: center;
                                    visible: root.search-query == "";
                                }
                                search-input := TextInput {
                                    x: 0;
                                    y: 0;
                                    width: 100%;
                                    height: 100%;
                                    text: root.search-query;
                                    color: #F3F4F6;
                                    font-size: 12px;
                                    vertical-alignment: center;
                                    edited => {
                                        root.search-query = self.text;
                                        // Mulai ulang hitung 300 ms dari
                                        // ketikan terakhir: stop() lalu
                                        // start() — restart() tidak jalan
                                        // bila timer belum pernah start.
                                        search-debounce.stop();
                                        search-debounce.start();
                                    }
                                }
                            }
                        }
                    }
                }

                // Bar Kembali (halaman detail / tonton)
                if (root.view == "watch" || (root.view == "detail" && root.detail-kind != "film")) : HorizontalLayout {
                    spacing: 10px;
                    Rectangle {
                        width: 110px;
                        height: 34px;
                        border-radius: 8px;
                        background: back-touch.has-hover ? #232833 : #1F242D;
                        border-width: 1px;
                        border-color: #2C3340;

                        back-touch := TouchArea {
                            mouse-cursor: pointer;
                            clicked => { root.back-requested(); }
                        }

                        Text {
                            text: "‹ Kembali";
                            color: #F3F4F6;
                            font-size: 12px;
                            font-weight: 600;
                            horizontal-alignment: center;
                            vertical-alignment: center;
                        }
                    }
                    Text {
                        text: root.view == "watch"
                            ? "Beranda / " + root.selected-item.title + " / Episode " + root.active-episode
                            : "Kembali ke " + (root.detail-kind == "film" ? "Film" : root.detail-kind == "drakor" ? "Drakor" : "Beranda");
                        color: #6B7280;
                        font-size: 12px;
                        vertical-alignment: center;
                    }
                }

                // Baris filter + halaman (hanya tampilan daftar; disembunyikan
                // untuk Favorit: favorit difilter lokal, tanpa genre/sort/API).
                if (root.view == "list" && root.active-category != "Favorit") : HorizontalLayout {
                    spacing: 10px;

                    Text {
                        text: "Genre:";
                        color: #9CA3AF;
                        font-size: 12px;
                        font-weight: 600;
                        vertical-alignment: center;
                    }
                    ComboBox {
                        width: 168px;
                        height: 34px;
                        model: root.genre-options;
                        current-value: root.selected-genre;
                        enabled: !root.loading;
                        selected(value) => {
                            root.selected-genre = value;
                            root.genre-changed(value);
                        }
                    }

                    Text {
                        text: "Urutkan:";
                        color: #9CA3AF;
                        font-size: 12px;
                        font-weight: 600;
                        vertical-alignment: center;
                    }
                    ComboBox {
                        width: 128px;
                        height: 34px;
                        model: root.sort-options;
                        current-value: root.selected-sort;
                        enabled: !root.loading;
                        selected(value) => {
                            root.selected-sort = value;
                            root.sort-changed(value);
                        }
                    }

                    Rectangle { horizontal-stretch: 1; }

                    // Kontrol halaman (menggantikan tombol "Muat lebih").
                    if (root.show-pagination) : HorizontalLayout {
                        spacing: 10px;
                        PagerButton {
                            label: "‹ Sebelumnya";
                            enabled: !root.loading && root.current-page > 1;
                            clicked => { root.page-prev(); }
                        }
                        Text {
                            text: "Halaman " + root.current-page + " dari " + root.total-pages;
                            color: #9CA3AF;
                            font-size: 12px;
                            font-weight: 600;
                            vertical-alignment: center;
                        }
                        PagerButton {
                            label: "Berikutnya ›";
                            enabled: !root.loading && root.current-page < root.total-pages;
                            clicked => { root.page-next(); }
                        }
                    }
                }

                // Banner Notifikasi / Status (jika ada pesan)
                if (root.status-banner != "") : Rectangle {
                    height: 36px;
                    border-radius: 8px;
                    background: #10B98126;
                    border-width: 1px;
                    border-color: #10B98166;

                    HorizontalLayout {
                        padding-left: 14px;
                        padding-right: 14px;
                        spacing: 8px;
                        Text {
                            text: root.status-banner;
                            color: #34D399;
                            font-size: 12px;
                            font-weight: 600;
                            vertical-alignment: center;
                        }
                        Rectangle { horizontal-stretch: 1; }
                        TouchArea {
                            width: 24px;
                            mouse-cursor: pointer;
                            clicked => { root.status-banner = ""; }
                            Icon {
                                source: @image-url("assets/icons/x.svg");
                                tint: #34D399;
                                width: 12px;
                                height: 12px;
                                x: 6px;
                                y: 6px;
                            }
                        }
                    }
                }

                // Age-gate (spec §5.4): konfirmasi usia sebelum memutar
                // konten 16+/18+. Ingatan hanya selama sesi aplikasi berjalan.
                if (root.age-gate-required != "") : Rectangle {
                    border-radius: 12px;
                    background: #3F1D24;
                    border-width: 1px;
                    border-color: #7F1D2D;

                    VerticalLayout {
                        padding: 16px;
                        spacing: 10px;
                        Text {
                            text: "Konten untuk usia " + root.age-gate-required + " tahun ke atas.";
                            color: #FCA5A5;
                            font-size: 14px;
                            font-weight: 700;
                        }
                        Text {
                            text: "Konfirmasi bahwa kamu sudah cukup umur untuk menonton judul ini.";
                            color: #FECACA;
                            font-size: 12px;
                            wrap: word-wrap;
                        }
                        HorizontalLayout {
                            spacing: 10px;
                            Rectangle {
                                width: 200px;
                                height: 36px;
                                border-radius: 8px;
                                background: age-ok-touch.has-hover ? #F43F5E : #E11D48;

                                age-ok-touch := TouchArea {
                                    mouse-cursor: pointer;
                                    clicked => { root.age-gate-confirmed(); }
                                }

                                Text {
                                    text: "Saya sudah cukup umur";
                                    color: #FFFFFF;
                                    font-size: 12px;
                                    font-weight: 600;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                            }
                            Rectangle {
                                width: 110px;
                                height: 36px;
                                border-radius: 8px;
                                background: #1F242D;
                                border-width: 1px;
                                border-color: #2C3340;

                                age-cancel-touch := TouchArea {
                                    mouse-cursor: pointer;
                                    clicked => { root.age-gate-cancelled(); }
                                }

                                Text {
                                    text: "Batal";
                                    color: #F3F4F6;
                                    font-size: 12px;
                                    font-weight: 600;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                            }
                        }
                    }
                }

                // Konten utama yang bisa di-scroll (berganti per `view`).
                main_scroll := ScrollView {
                    VerticalLayout {
                        // Lebar konten = lebar viewport ScrollView (bukan
                        // lebar-preferred konten): tanpanya lebar kartu film
                        // yang dihitung dari lebar baris jadi binding loop,
                        // dan konten yang lebih lebar dari viewport
                        // meluber ke kanan tanpa terlihat.
                        width: main_scroll.width;
                        alignment: start;
                        spacing: 20px;

                        // ===== BERANDA (spec §1) =====
                        if (root.view == "home") : VerticalLayout {
                            spacing: 24px;

                            HeroCarousel {
                                slides: root.hero-slides;
                                banners: root.hero-banners;
                                index: root.hero-index;
                                play-slide(slug) => { root.hero-play(slug); }
                                detail-slide(slug) => { root.hero-detail(slug); }
                                index-changed(i) => { root.hero-index = i; }
                            }

                            // Semua Koleksi — grid gabungan di bawah hero
                            VerticalLayout {
                                spacing: 12px;
                                SectionTitle {
                                    title: "Semua Koleksi";
                                    action_label: "Lihat Semua ›";
                                    action_clicked => {
                                        root.active-category = "Semua";
                                        root.search-query = "";
                                        search-input.text = "";
                                        root.filter-changed("Semua", root.search-query);
                                    }
                                }
                                if (root.items.length == 0) : Text {
                                    text: "Memuat koleksi…";
                                    color: #6B7280;
                                    font-size: 12px;
                                }
                                MediaGrid {
                                    items: root.items;
                                    covers: root.covers;
                                    item_selected(clicked-item, clicked-cover) => {
                                        root.open-detail(clicked-item.id);
                                    }
                                    item_toggle_fav(id) => { root.toggle-favorite(id); }
                                }
                                if (root.show-pagination) : HorizontalLayout {
                                    spacing: 10px;
                                    PagerButton {
                                        label: "‹ Sebelumnya";
                                        enabled: !root.loading && root.current-page > 1;
                                        clicked => { root.page-prev(); }
                                    }
                                    Text {
                                        text: "Halaman " + root.current-page + " dari " + root.total-pages;
                                        color: #9CA3AF;
                                        font-size: 12px;
                                        font-weight: 600;
                                        vertical-alignment: center;
                                    }
                                    PagerButton {
                                        label: "Berikutnya ›";
                                        enabled: !root.loading && root.current-page < root.total-pages;
                                        clicked => { root.page-next(); }
                                    }
                                }
                            }

                            // Viral & Trending (kartu chart, spec §1.3 #1)
                            VerticalLayout {
                                spacing: 12px;
                                SectionTitle {
                                    title: "Viral & Trending";
                                    action_label: "Lihat Chart ›";
                                    action_clicked => {
                                        root.active-category = "Viral";
                                        root.search-query = "";
                                        search-input.text = "";
                                        root.filter-changed("Viral", root.search-query);
                                    }
                                }
                                if (root.viral-items.length == 0) : Text {
                                    text: "Memuat chart viral…";
                                    color: #6B7280;
                                    font-size: 12px;
                                }
                                if (root.viral-items.length > 0) : ScrollView {
                                    height: 188px;
                                    HorizontalLayout {
                                        spacing: 16px;
                                        for v[i] in root.viral-items : ViralCard {
                                            item: v;
                                            cover: root.viral-covers[i];
                                            open-item(slug, has) => { root.viral-open(slug, has); }
                                        }
                                    }
                                }
                            }

                            // Koleksi statis (8 kartu, spec §1.3 #2)
                            VerticalLayout {
                                spacing: 12px;
                                SectionTitle {
                                    title: "Koleksi";
                                    action_label: "";
                                }
                                FlexboxLayout {
                                    spacing: 12px;
                                    CollectionCard {
                                        title: "Balas Dendam Terbaik";
                                        subtitle: "Short Drama";
                                        accent: #4A2A52;
                                        clicked => { root.open-collection(0); }
                                    }
                                    CollectionCard {
                                        title: "Fantasi Terbaik";
                                        subtitle: "Short Drama";
                                        accent: #244254;
                                        clicked => { root.open-collection(1); }
                                    }
                                    CollectionCard {
                                        title: "Romansa Paling Ditonton";
                                        subtitle: "Short Drama";
                                        accent: #582C30;
                                        clicked => { root.open-collection(2); }
                                    }
                                    CollectionCard {
                                        title: "Pilihan Editor Minggu Ini";
                                        subtitle: "Short Drama";
                                        accent: #3C3A1E;
                                        clicked => { root.open-collection(3); }
                                    }
                                    CollectionCard {
                                        title: "Drakor Pilihan Editor";
                                        subtitle: "Drama Series";
                                        accent: #1E3C46;
                                        clicked => { root.open-collection(4); }
                                    }
                                    CollectionCard {
                                        title: "Drakor Paling Ditonton";
                                        subtitle: "Drama Series";
                                        accent: #46283C;
                                        clicked => { root.open-collection(5); }
                                    }
                                    CollectionCard {
                                        title: "Film Pilihan Editor";
                                        subtitle: "Movie";
                                        accent: #2D375A;
                                        clicked => { root.open-collection(6); }
                                    }
                                    CollectionCard {
                                        title: "Film Rating Tertinggi";
                                        subtitle: "Movie";
                                        accent: #2A4E41;
                                        clicked => { root.open-collection(7); }
                                    }
                                }
                            }

                            // Lanjutkan Menonton (riwayat lokal)
                            if (root.history-items.length > 0) : VerticalLayout {
                                spacing: 12px;
                                SectionTitle {
                                    title: "Lanjutkan Menonton";
                                    action_label: "Lihat Riwayat ›";
                                    action_clicked => {
                                        root.active-category = "Riwayat";
                                        root.search-query = "";
                                        search-input.text = "";
                                        root.filter-changed("Riwayat", root.search-query);
                                    }
                                }
                                ScrollView {
                                    height: 188px;
                                    HorizontalLayout {
                                        spacing: 16px;
                                        for h[i] in root.history-items : HistoryCard {
                                            item: h;
                                            cover: root.history-covers[i];
                                            resume-item(id, ep, progress) => { root.history-resume(id, ep, progress); }
                                        }
                                    }
                                }
                            }

                            // Lagi Naik Daun
                            RailSection {
                                title: "Lagi Naik Daun";
                                action_label: "Lihat Semua ›";
                                items: root.trending-rail-items;
                                covers: root.trending-rail-covers;
                                see_all => {
                                    root.active-category = "Short Drama";
                                    root.search-query = "";
                                    search-input.text = "";
                                    root.filter-changed("Short Drama", root.search-query);
                                }
                                item_selected(clicked-item, clicked-cover) => {
                                    root.open-detail(clicked-item.id);
                                }
                                item_toggle_fav(id) => { root.toggle-favorite(id); }
                            }

                            // Video Populer (Top 10)
                            RailSection {
                                title: "Video Populer";
                                action_label: "Lihat Semua ›";
                                items: root.popular-rail-items;
                                covers: root.popular-rail-covers;
                                see_all => {
                                    root.active-category = "Short Drama";
                                    root.search-query = "";
                                    search-input.text = "";
                                    root.filter-changed("Short Drama", root.search-query);
                                }
                                item_selected(clicked-item, clicked-cover) => {
                                    root.open-detail(clicked-item.id);
                                }
                                item_toggle_fav(id) => { root.toggle-favorite(id); }
                            }

                            // Film Populer
                            RailSection {
                                title: "Film Populer";
                                action_label: "Lihat Semua ›";
                                items: root.film-rail-items;
                                covers: root.film-rail-covers;
                                see_all => {
                                    root.active-category = "Movie";
                                    root.search-query = "";
                                    search-input.text = "";
                                    root.filter-changed("Movie", root.search-query);
                                }
                                item_selected(clicked-item, clicked-cover) => {
                                    root.open-detail(clicked-item.id);
                                }
                                item_toggle_fav(id) => { root.toggle-favorite(id); }
                            }

                            // Drakor Populer
                            RailSection {
                                title: "Drakor Populer";
                                action_label: "Lihat Semua ›";
                                items: root.drakor-rail-items;
                                covers: root.drakor-rail-covers;
                                see_all => {
                                    root.active-category = "Drama Series";
                                    root.search-query = "";
                                    search-input.text = "";
                                    root.filter-changed("Drama Series", root.search-query);
                                }
                                item_selected(clicked-item, clicked-cover) => {
                                    root.open-detail(clicked-item.id);
                                }
                                item_toggle_fav(id) => { root.toggle-favorite(id); }
                            }

                            // Drama Terbaru (grid)
                            VerticalLayout {
                                spacing: 12px;
                                SectionTitle {
                                    title: "Drama Terbaru";
                                    action_label: "Lihat Semua ›";
                                    action_clicked => {
                                        root.active-category = "Short Drama";
                                        root.search-query = "";
                                        search-input.text = "";
                                        root.filter-changed("Short Drama", root.search-query);
                                    }
                                }
                                if (root.latest-items.length == 0) : Text {
                                    text: "Memuat drama terbaru…";
                                    color: #6B7280;
                                    font-size: 12px;
                                }
                                MediaGrid {
                                    items: root.latest-items;
                                    covers: root.latest-covers;
                                    item_selected(clicked-item, clicked-cover) => {
                                        root.open-detail(clicked-item.id);
                                    }
                                    item_toggle_fav(id) => { root.toggle-favorite(id); }
                                }
                            }
                        }

                        // ===== DAFTAR (kategori / pencarian) =====
                        if (root.view == "list") : VerticalLayout {
                            spacing: 16px;

                            if (root.items.length == 0) : Rectangle {
                                height: 240px;
                                Text {
                                    text: "Tidak ada judul yang cocok dengan pencarian Anda.";
                                    color: #6B7280;
                                    font-size: 14px;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                            }

                            MediaGrid {
                                items: root.items;
                                covers: root.covers;
                                item_selected(clicked-item, clicked-cover) => {
                                    root.open-detail(clicked-item.id);
                                }
                                item_toggle_fav(id) => { root.toggle-favorite(id); }
                            }
                        }

                        // ===== CHART VIRAL (/trending-viral) =====
                        if (root.view == "viral") : VerticalLayout {
                            spacing: 16px;

                            Text {
                                text: "Chart viral diperbarui 2x seminggu (Senin & Kamis). Judul yang belum tersedia di NextPlay tidak bisa diputar.";
                                color: #6B7280;
                                font-size: 12px;
                                wrap: word-wrap;
                            }

                            if (root.viral-items.length == 0) : Text {
                                text: "Memuat chart…";
                                color: #6B7280;
                                font-size: 12px;
                            }

                            FlexboxLayout {
                                spacing: 16px;
                                for v[i] in root.viral-items : ViralCard {
                                    item: v;
                                    cover: root.viral-covers[i];
                                    open-item(slug, has) => { root.viral-open(slug, has); }
                                }
                            }
                        }

                        // ===== GENRE =====
                        if (root.view == "genre") : VerticalLayout {
                            spacing: 24px;

                            VerticalLayout {
                                spacing: 10px;
                                Text {
                                    text: "Short Drama";
                                    color: #F9FAFB;
                                    font-size: 15px;
                                    font-weight: 700;
                                }
                                FlexboxLayout {
                                    spacing: 8px;
                                    for g in root.genre-drama : Chip {
                                        label: g;
                                        clicked => { root.genre-chip("Short Drama", g); }
                                    }
                                }
                            }

                            VerticalLayout {
                                spacing: 10px;
                                Text {
                                    text: "Drama Series";
                                    color: #F9FAFB;
                                    font-size: 15px;
                                    font-weight: 700;
                                }
                                FlexboxLayout {
                                    spacing: 8px;
                                    for g in root.genre-drakor : Chip {
                                        label: g;
                                        clicked => { root.genre-chip("Drama Series", g); }
                                    }
                                }
                            }

                            VerticalLayout {
                                spacing: 10px;
                                Text {
                                    text: "Movie";
                                    color: #F9FAFB;
                                    font-size: 15px;
                                    font-weight: 700;
                                }
                                FlexboxLayout {
                                    spacing: 8px;
                                    for g in root.genre-film : Chip {
                                        label: g;
                                        clicked => { root.genre-chip("Movie", g); }
                                    }
                                }
                            }
                        }

                        // ===== PROVIDER =====
                        if (root.view == "provider") : VerticalLayout {
                            spacing: 8px;

                            if (root.providers.length == 0) : Text {
                                text: "Memuat provider…";
                                color: #6B7280;
                                font-size: 12px;
                            }

                            for p in root.providers : Rectangle {
                                height: 52px;
                                border-radius: 10px;
                                background: prov-touch.has-hover ? #1E222B : #161920;
                                border-width: 1px;
                                border-color: #1F242D;

                                prov-touch := TouchArea {
                                    mouse-cursor: pointer;
                                    clicked => { root.provider-opened(p.slug); }
                                }

                                HorizontalLayout {
                                    padding-left: 16px;
                                    padding-right: 16px;
                                    spacing: 10px;
                                    Text {
                                        text: p.name;
                                        color: #F9FAFB;
                                        font-size: 13px;
                                        font-weight: 600;
                                        vertical-alignment: center;
                                    }
                                    Rectangle { horizontal-stretch: 1; }
                                    Text {
                                        text: p.count + " judul";
                                        color: #6B7280;
                                        font-size: 12px;
                                        vertical-alignment: center;
                                    }
                                    Text {
                                        text: "›";
                                        color: #9CA3AF;
                                        font-size: 16px;
                                        vertical-alignment: center;
                                    }
                                }
                            }
                        }

                        // ===== RIWAYAT =====
                        if (root.view == "history") : VerticalLayout {
                            spacing: 16px;

                            if (root.history-items.length == 0) : Rectangle {
                                height: 240px;
                                Text {
                                    text: "Belum ada riwayat tontonan. Putar sebuah episode untuk mulai mencatat.";
                                    color: #6B7280;
                                    font-size: 14px;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                            }

                            FlexboxLayout {
                                spacing: 16px;
                                for h[i] in root.history-items : HistoryCard {
                                    item: h;
                                    cover: root.history-covers[i];
                                    resume-item(id, ep, progress) => { root.history-resume(id, ep, progress); }
                                }
                            }

                            if (root.history-items.length > 0) : Rectangle {
                                width: 140px;
                                height: 36px;
                                border-radius: 8px;
                                background: #1F242D;
                                border-width: 1px;
                                border-color: #2C3340;

                                TouchArea {
                                    mouse-cursor: pointer;
                                    clicked => { root.history-cleared(); }
                                }

                                Text {
                                    text: "Hapus Riwayat";
                                    color: #F87171;
                                    font-size: 12px;
                                    font-weight: 600;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                            }
                        }

                        // ===== HALAMAN DETAIL (spec §2–§4) =====
                        if (root.view == "detail") : VerticalLayout {
                            spacing: 20px;

                            if (root.detail-loading) : Rectangle {
                                height: 300px;
                                Text {
                                    text: "Memuat detail…";
                                    color: #9CA3AF;
                                    font-size: 14px;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                            }

                            // ===== DETAIL FILM ala mockup (reference/mockup-film-detail.html) =====
                            // Hero 450px + 3 kartu kaca + rekomendasi 16/10. Semua nilai dari
                            // API live. Pill 4K/HD mockup SENGAJA tidak ada: tidak ada field
                            // kualitas di API dan website pun tidak menampilkannya (spec §2.1).
                            if (!root.detail-loading && root.detail-kind == "film") : VerticalLayout {
                                width: 100%;
                                spacing: 0px;

                                // HERO (min-h 450px): backdrop cover + overlay kiri + overlay bawah.
                                Rectangle {
                                    height: 450px;
                                    background: #0B0D17;
                                    border-radius: 16px;
                                    clip: true;

                                    // Background hero: backdrop film (backdrop_url
                                    // API, /api/media/backdrops/...) bila ada;
                                    // fallback cover seperti sebelumnya bila
                                    // film tidak punya backdrop. Gradien overlay
                                    // di bawah tetap agar judul+tombol terbaca.
                                    if (root.selected-backdrop.width > 0) : Image {
                                        x: 0;
                                        y: 0;
                                        width: 100%;
                                        height: 100%;
                                        source: root.selected-backdrop;
                                        image-fit: ImageFit.cover;
                                    }
                                    if (root.selected-backdrop.width == 0 && root.selected-cover.width > 0) : Image {
                                        x: 0;
                                        y: 0;
                                        width: 100%;
                                        height: 100%;
                                        source: root.selected-cover;
                                        image-fit: ImageFit.cover;
                                        opacity: 0.85;
                                    }
                                    // Overlay kiri (mockup .hero-overlay-left).
                                    Rectangle {
                                        x: 0;
                                        y: 0;
                                        width: 100%;
                                        height: 100%;
                                        background: @linear-gradient(90deg, #0B0D17 0%, #0B0D17F0 38%, #0B0D1773 68%, #0B0D1726 100%);
                                    }
                                    // Overlay bawah (mockup .hero-overlay-bottom).
                                    Rectangle {
                                        x: 0;
                                        y: 0;
                                        width: 100%;
                                        height: 100%;
                                        background: @linear-gradient(0deg, #0B0D17 0%, #0B0D17D9 18%, #0B0D1700 60%);
                                    }

                                    // Isi hero: bar atas + poster/judul/tombol (disembunyikan saat memutar / terkunci).
                                    if (!root.show-player && !root.film-hero-locked) : VerticalLayout {
                                        x: 0;
                                        y: 0;
                                        width: 100%;
                                        height: 100%;

                                        // Bar atas hero: kembali + breadcrumb | search + lonceng + gear.
                                        HorizontalLayout {
                                            padding-left: 32px;
                                            padding-right: 32px;
                                            padding-top: 24px;
                                            spacing: 12px;

                                            HeroCircleButton {
                                                icon: @image-url("assets/icons/arrow-left.svg");
                                                clicked => { root.back-requested(); }
                                            }

                                            HorizontalLayout {
                                                spacing: 8px;
                                                Text {
                                                    text: "Movie";
                                                    color: #9CA3AF;
                                                    font-size: 12px;
                                                    font-weight: 500;
                                                    font-family: "Plus Jakarta Sans";
                                                    vertical-alignment: center;
                                                }
                                                Text {
                                                    text: ">";
                                                    color: #4B5563;
                                                    font-size: 12px;
                                                    vertical-alignment: center;
                                                }
                                                Text {
                                                    text: "Detail";
                                                    color: #E5E7EB;
                                                    font-size: 12px;
                                                    font-weight: 600;
                                                    font-family: "Plus Jakarta Sans";
                                                    vertical-alignment: center;
                                                }
                                            }

                                            Rectangle { horizontal-stretch: 1; }

                                            // Search w-72 rounded-full bg #161929.
                                            Rectangle {
                                                width: 288px;
                                                height: 36px;
                                                border-radius: 18px;
                                                background: #161929CC;
                                                border-width: 1px;
                                                border-color: #FFFFFF1A;

                                                hero-search-focus := TouchArea {
                                                    width: 100%;
                                                    height: 100%;
                                                    mouse-cursor: text;
                                                    clicked => { hero-search-input.focus(); }
                                                }

                                                HorizontalLayout {
                                                    padding-left: 14px;
                                                    padding-right: 14px;
                                                    spacing: 8px;
                                                    VerticalLayout {
                                                        alignment: center;
                                                        Icon {
                                                            source: @image-url("assets/icons/search.svg");
                                                            tint: #9CA3AF;
                                                            width: 14px;
                                                            height: 14px;
                                                        }
                                                    }
                                                    Rectangle {
                                                        horizontal-stretch: 1;
                                                        Text {
                                                            x: 0;
                                                            y: 0;
                                                            width: 100%;
                                                            height: 100%;
                                                            text: "Cari film, drama, atau aktor...";
                                                            color: #6B7280;
                                                            font-size: 12px;
                                                            vertical-alignment: center;
                                                            visible: root.search-query == "";
                                                        }
                                                        hero-search-input := TextInput {
                                                            x: 0;
                                                            y: 0;
                                                            width: 100%;
                                                            height: 100%;
                                                            text: root.search-query;
                                                            color: #F3F4F6;
                                                            font-size: 12px;
                                                            vertical-alignment: center;
                                                            edited => {
                                                                root.search-query = self.text;
                                                                root.filter-changed(root.active-category, root.search-query);
                                                            }
                                                        }
                                                    }
                                                }
                                            }

                                            HeroCircleButton {
                                                icon: @image-url("assets/icons/bell.svg");
                                                clicked => {
                                                    root.show-notifications = !root.show-notifications;
                                                    root.show-settings = false;
                                                }
                                            }
                                            HeroCircleButton {
                                                icon: @image-url("assets/icons/settings.svg");
                                                clicked => {
                                                    root.show-settings = !root.show-settings;
                                                    root.show-notifications = false;
                                                }
                                            }
                                        }

                                        Rectangle { vertical-stretch: 1; }

                                        // Poster 192x288 + judul + rating + sinopsis singkat + tombol.
                                        HorizontalLayout {
                                            padding-left: 32px;
                                            padding-right: 32px;
                                            padding-bottom: 24px;
                                            spacing: 28px;

                                            Rectangle {
                                                width: 192px;
                                                height: 288px;
                                                border-radius: 16px;
                                                background: root.selected-item.accent_color;
                                                border-width: 1px;
                                                border-color: #FFFFFF26;
                                                clip: true;

                                                if (root.selected-cover.width > 0) : Image {
                                                    x: 0;
                                                    y: 0;
                                                    width: 100%;
                                                    height: 100%;
                                                    source: root.selected-cover;
                                                    image-fit: ImageFit.cover;
                                                }
                                                // Gradien bawah poster (judul sudah ada di artwork cover).
                                                Rectangle {
                                                    x: 0;
                                                    y: parent.height - 80px;
                                                    width: 100%;
                                                    height: 80px;
                                                    background: @linear-gradient(0deg, #00000099 0%, transparent 100%);
                                                }
                                            }

                                            VerticalLayout {
                                                horizontal-stretch: 1;
                                                spacing: 12px;
                                                alignment: end;

                                                Text {
                                                    text: root.selected-item.title;
                                                    color: #FFFFFF;
                                                    font-size: 36px;
                                                    font-weight: 800;
                                                    font-family: "Plus Jakarta Sans";
                                                    wrap: word-wrap;
                                                }

                                                // Rating: bintang amber + nilai putih + jumlah abu-abu.
                                                if (root.film-detail.imdb_rating != "" || root.selected-item.rating != "") : HorizontalLayout {
                                                    spacing: 6px;
                                                    VerticalLayout {
                                                        alignment: center;
                                                        horizontal-stretch: 0;
                                                        Icon {
                                                            source: @image-url("assets/icons/star-filled.svg");
                                                            tint: #FBBF24;
                                                            width: 16px;
                                                            height: 16px;
                                                        }
                                                    }
                                                    Text {
                                                        text: root.film-detail.imdb_rating != "" ? root.film-detail.imdb_rating : root.selected-item.rating;
                                                        color: #FFFFFF;
                                                        font-size: 14px;
                                                        font-weight: 700;
                                                        font-family: "Plus Jakarta Sans";
                                                        vertical-alignment: center;
                                                        horizontal-stretch: 0;
                                                    }
                                                    if (root.film-detail.imdb_votes != "") : Text {
                                                        text: "(" + root.film-detail.imdb_votes + ")";
                                                        color: #9CA3AF;
                                                        font-size: 14px;
                                                        font-family: "Plus Jakarta Sans";
                                                        vertical-alignment: center;
                                                        horizontal-stretch: 0;
                                                    }
                                                    // Spacer: menyerap semua ruang sisa agar
                                                    // bintang + nilai + jumlah menempel ke kiri
                                                    // (tanpanya Slint membagi ruang ekstra ke
                                                    // tiap Text karena total stretch = 0).
                                                    Rectangle { horizontal-stretch: 1; }
                                                }

                                                // Sinopsis singkat (mockup max-w-xl; di Slint
                                                // teks membentang selebar ruang lalu wrap —
                                                // tidak ada max-width, jadi tanpa batas 576px).
                                                Text {
                                                    text: root.detail-synopsis-short;
                                                    color: #D1D5DB;
                                                    font-size: 13px;
                                                    font-family: "Plus Jakarta Sans";
                                                    wrap: word-wrap;
                                                }

                                                HorizontalLayout {
                                                    spacing: 12px;

                                                    HeroPillButton {
                                                        primary: true;
                                                        icon: @image-url("assets/icons/play-filled.svg");
                                                        label: root.player-loading ? "Memuat video…" : "Mulai menonton";
                                                        clicked => { root.detail-play(); }
                                                    }

                                                    if (root.film-detail.trailer_id != "") : HeroPillButton {
                                                        icon: @image-url("assets/icons/trailer.svg");
                                                        label: "Trailer";
                                                        clicked => { root.detail-trailer(); }
                                                    }

                                                    HeroPillButton {
                                                        icon: @image-url("assets/icons/heart.svg");
                                                        icon-tint: root.selected-item.is_favorite ? #E11D48 : #D1D5DB;
                                                        active: root.selected-item.is_favorite;
                                                        label: root.selected-item.is_favorite ? "Disimpan" : "Daftar Saya";
                                                        clicked => { root.toggle-favorite(root.selected-item.id); }
                                                    }

                                                    HeroPillButton {
                                                        icon: @image-url("assets/icons/share.svg");
                                                        label: "Bagikan";
                                                        clicked => { root.detail-share(); }
                                                    }

                                                    // Lanjutkan dari posisi tersimpan (bila ada).
                                                    if (root.detail-resume-text != "") : Rectangle {
                                                        height: 40px;
                                                        width: resume-txt.preferred-width + 54px;
                                                        border-radius: 20px;
                                                        background: hero-resume-touch.has-hover ? #15803D : #166534;

                                                        hero-resume-touch := TouchArea {
                                                            mouse-cursor: pointer;
                                                            clicked => { root.detail-resume(); }
                                                        }

                                                        HorizontalLayout {
                                                            spacing: 8px;
                                                            alignment: center;
                                                            VerticalLayout {
                                                                alignment: center;
                                                                Icon {
                                                                    source: @image-url("assets/icons/play-filled.svg");
                                                                    tint: #FFFFFF;
                                                                    width: 16px;
                                                                    height: 16px;
                                                                }
                                                            }
                                                            resume-txt := Text {
                                                                text: root.detail-resume-text;
                                                                color: #FFFFFF;
                                                                font-size: 12px;
                                                                font-weight: 700;
                                                                font-family: "Plus Jakarta Sans";
                                                                vertical-alignment: center;
                                                            }
                                                        }
                                                    }
                                                }

                                                    // Spacer: tombol seukuran konten (mockup),
                                                    // bukan melebar menyerap ruang sisa.
                                                    Rectangle { horizontal-stretch: 1; }
                                            }
                                        }
                                    }

                                    // Player tertanam menggantikan isi hero (tinggi hero dipertahankan 450px).
                                    if (root.show-player) : VerticalLayout {
                                        x: 0;
                                        y: 0;
                                        width: 100%;
                                        height: 100%;

                                        PlayerVideoArea {
                                            vertical-stretch: 1;
                                            frame: root.player-frame;
                                            loading: root.player-loading;
                                            status: root.player-status;
                                            error-text: root.player-error;
                                        }

                                        PlayerBar {
                                            paused: root.player-paused;
                                            progress: root.player-progress;
                                            time-text: root.player-time;
                                            fullscreen: root.player-fullscreen;
                                            has-subtitles: root.player-has-subtitles;
                                            subtitles-on: root.player-subtitles-on;
                                            toggle-pause => { root.player-toggle-pause(); }
                                            seek(value) => { root.player-seek(value); }
                                            seek-by(value) => { root.player-seek-by(value); }
                                            toggle-fullscreen => { root.player-toggle-fullscreen(); }
                                            toggle-subtitles => { root.player-toggle-subtitles(); }
                                        }
                                    }

                                    // Panel gembok: film khusus member (panel yang sama seperti halaman tonton).
                                    if (!root.show-player && root.film-hero-locked) : VerticalLayout {
                                        x: 0;
                                        y: 0;
                                        width: 100%;
                                        height: 100%;
                                        alignment: center;
                                        spacing: 12px;

                                        HorizontalLayout {
                                            alignment: center;
                                            Icon {
                                                source: @image-url("assets/icons/lock.svg");
                                                tint: #F87171;
                                                width: 36px;
                                                height: 36px;
                                            }
                                        }
                                        Text {
                                            text: "Film ini khusus member";
                                            color: #F9FAFB;
                                            font-size: 16px;
                                            font-weight: 700;
                                            font-family: "Plus Jakarta Sans";
                                            horizontal-alignment: center;
                                        }
                                        Text {
                                            text: "Film hanya untuk member. Masuk dengan Google untuk menonton di aplikasi.";
                                            color: #9CA3AF;
                                            font-size: 12px;
                                            font-family: "Plus Jakarta Sans";
                                            horizontal-alignment: center;
                                            wrap: word-wrap;
                                        }
                                        if (root.auth-email == "") : HorizontalLayout {
                                            alignment: center;
                                            Rectangle {
                                                height: 40px;
                                                width: 220px;
                                                border-radius: 10px;
                                                background: lock-login-touch.has-hover ? #F43F5E : #E11D48;

                                                lock-login-touch := TouchArea {
                                                    mouse-cursor: pointer;
                                                    clicked => { root.login-requested(); }
                                                }

                                                Text {
                                                    text: "Masuk untuk menonton";
                                                    color: #FFFFFF;
                                                    font-size: 13px;
                                                    font-weight: 600;
                                                    font-family: "Plus Jakarta Sans";
                                                    horizontal-alignment: center;
                                                    vertical-alignment: center;
                                                }
                                            }
                                        }
                                        HorizontalLayout {
                                            alignment: center;
                                            Rectangle {
                                                height: 40px;
                                                width: 220px;
                                                border-radius: 10px;
                                                background: transparent;
                                                border-width: 1px;
                                                border-color: #2C3340;

                                                lock-browser-touch := TouchArea {
                                                    mouse-cursor: pointer;
                                                    clicked => { root.watch-open-browser(); }
                                                }

                                                Text {
                                                    text: "Buka di Browser";
                                                    color: #F3F4F6;
                                                    font-size: 13px;
                                                    font-weight: 600;
                                                    font-family: "Plus Jakarta Sans";
                                                    horizontal-alignment: center;
                                                    vertical-alignment: center;
                                                }
                                            }
                                        }
                                        HorizontalLayout {
                                            alignment: center;
                                            Rectangle {
                                                height: 32px;
                                                width: 120px;
                                                border-radius: 16px;
                                                background: lock-close-touch.has-hover ? #FFFFFF1A : transparent;

                                                lock-close-touch := TouchArea {
                                                    mouse-cursor: pointer;
                                                    clicked => { root.film-hero-locked = false; }
                                                }

                                                Text {
                                                    text: "Tutup";
                                                    color: #9CA3AF;
                                                    font-size: 12px;
                                                    font-family: "Plus Jakarta Sans";
                                                    horizontal-alignment: center;
                                                    vertical-alignment: center;
                                                }
                                            }
                                        }
                                    }

                                    // Panel lonceng: belum ada notifikasi.
                                    if (root.show-notifications) : Rectangle {
                                        x: parent.width - 312px;
                                        y: 68px;
                                        width: 280px;
                                        height: notif-vl.preferred-height;
                                        border-radius: 12px;
                                        background: #161929;
                                        border-width: 1px;
                                        border-color: #2C3340;

                                        notif-vl := VerticalLayout {
                                            width: 100%;
                                            padding: 16px;
                                            spacing: 8px;
                                            Text {
                                                text: "Notifikasi";
                                                color: #F9FAFB;
                                                font-size: 14px;
                                                font-weight: 700;
                                                font-family: "Plus Jakarta Sans";
                                            }
                                            Text {
                                                text: "Belum ada notifikasi.";
                                                color: #9CA3AF;
                                                font-size: 12px;
                                                font-family: "Plus Jakarta Sans";
                                                wrap: word-wrap;
                                            }
                                        }
                                    }

                                    // Panel gear: hanya preferensi yang sudah ada (autoplay).
                                    if (root.show-settings) : Rectangle {
                                        x: parent.width - 312px;
                                        y: 68px;
                                        width: 280px;
                                        height: settings-vl.preferred-height;
                                        border-radius: 12px;
                                        background: #161929;
                                        border-width: 1px;
                                        border-color: #2C3340;

                                        settings-vl := VerticalLayout {
                                            width: 100%;
                                            padding: 16px;
                                            spacing: 12px;
                                            Text {
                                                text: "Pengaturan";
                                                color: #F9FAFB;
                                                font-size: 14px;
                                                font-weight: 700;
                                                font-family: "Plus Jakarta Sans";
                                            }
                                            HorizontalLayout {
                                                spacing: 10px;
                                                Text {
                                                    text: "Putar otomatis episode berikutnya";
                                                    color: #D1D5DB;
                                                    font-size: 12px;
                                                    font-family: "Plus Jakarta Sans";
                                                    vertical-alignment: center;
                                                    horizontal-stretch: 1;
                                                    wrap: word-wrap;
                                                }
                                                Rectangle {
                                                    width: 44px;
                                                    height: 24px;
                                                    border-radius: 12px;
                                                    background: root.autoplay ? #E11D48 : #2C3340;

                                                    Rectangle {
                                                        x: root.autoplay ? parent.width - 20px : 4px;
                                                        y: 4px;
                                                        width: 16px;
                                                        height: 16px;
                                                        border-radius: 8px;
                                                        background: #FFFFFF;
                                                        animate x { duration: 150ms; }
                                                    }

                                                    settings-autoplay-touch := TouchArea {
                                                        mouse-cursor: pointer;
                                                        clicked => { root.autoplay-toggled(!root.autoplay); }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }

                                // Tiga kartu kaca (mockup): Informasi Film | Sinopsis | Tag & Genre.
                                HorizontalLayout {
                                    spacing: 20px;
                                    padding-top: 16px;

                                    FilmInfoCard {
                                        width: (parent.width - 40px) / 3;
                                        genre: root.film-genre-text;
                                        duration: root.film-detail.duration;
                                        year: root.detail-year;
                                        director: root.film-detail.director;
                                        actors: root.film-detail.actors;
                                    }
                                    FilmSynopsisCard {
                                        width: (parent.width - 40px) / 3;
                                        short-text: root.detail-synopsis-short;
                                        full-text: root.selected-item.synopsis;
                                        expanded: root.synopsis-expanded;
                                        can-expand: root.selected-item.synopsis != root.detail-synopsis-short;
                                        toggle => { root.synopsis-expanded = !root.synopsis-expanded; }
                                    }
                                    FilmTagCard {
                                        width: (parent.width - 40px) / 3;
                                        genres: root.detail-genres;
                                        tags: root.detail-tags;
                                        chip-clicked(value) => { root.genre-chip(root.selected-item.category, value); }
                                    }
                                }

                                // Rekomendasi: RailSection + MediaCard yang sama
                                // dengan beranda / tonton / detail drama-drakor
                                // (poster utuh + badge tipe + hati + judul +
                                // meta/rating), bukan kartu 16/10 terpisah.
                                if (root.related-items.length > 0) : VerticalLayout {
                                    spacing: 0px;
                                    padding-top: 20px;
                                    padding-bottom: 8px;

                                    RailSection {
                                        title: "Rekomendasi untuk Anda";
                                        action_label: "Lihat Semua ›";
                                        items: root.related-items;
                                        covers: root.related-covers;
                                        see_all => { root.film-rec-see-all(); }
                                        item_selected(clicked-item, clicked-cover) => {
                                            root.open-detail(clicked-item.id);
                                        }
                                        item_toggle_fav(id) => { root.toggle-favorite(id); }
                                    }
                                }
                            }
                            if (!root.detail-loading && root.detail-kind != "film") : VerticalLayout {
                                width: 100%;
                                spacing: 20px;

                                // Header: poster + meta + tombol
                                Rectangle {
                                    border-radius: 16px;
                                    background: #161920;
                                    border-width: 1px;
                                    border-color: #2C3340;

                                    VerticalLayout {
                                        padding: 24px;
                                        spacing: 18px;

                                        HorizontalLayout {
                                            spacing: 18px;

                                            Rectangle {
                                                width: 180px;
                                                height: 240px;
                                                border-radius: 10px;
                                                background: root.selected-item.accent_color;
                                                clip: true;

                                                if (root.selected-cover.width > 0) : Image {
                                                    x: 0;
                                                    y: 0;
                                                    width: 100%;
                                                    height: 100%;
                                                    source: root.selected-cover;
                                                    image-fit: ImageFit.cover;
                                                }
                                            }

                                            VerticalLayout {
                                                spacing: 8px;

                                                // Baris meta: kategori + tahun + durasi + maturity + negara
                                                HorizontalLayout {
                                                    spacing: 8px;
                                                    Rectangle {
                                                        height: 22px;
                                                        width: cat-txt.preferred-width + 14px;
                                                        border-radius: 6px;
                                                        background: #E11D48;

                                                        cat-txt := Text {
                                                            text: root.selected-item.category;
                                                            color: #FFFFFF;
                                                            font-size: 10px;
                                                            font-weight: 700;
                                                            horizontal-alignment: center;
                                                            vertical-alignment: center;
                                                        }
                                                    }
                                                    if (root.detail-year != "") : Rectangle {
                                                        height: 22px;
                                                        width: year-txt.preferred-width + 14px;
                                                        border-radius: 6px;
                                                        background: #1F242D;
                                                        border-width: 1px;
                                                        border-color: #2C3340;

                                                        year-txt := Text {
                                                            text: root.detail-year;
                                                            color: #E5E7EB;
                                                            font-size: 10px;
                                                            font-weight: 600;
                                                            horizontal-alignment: center;
                                                            vertical-alignment: center;
                                                        }
                                                    }
                                                    if (root.detail-kind == "film" && root.film-detail.duration != "") : Rectangle {
                                                        height: 22px;
                                                        width: dur-txt.preferred-width + 14px;
                                                        border-radius: 6px;
                                                        background: #1F242D;
                                                        border-width: 1px;
                                                        border-color: #2C3340;

                                                        dur-txt := Text {
                                                            text: root.film-detail.duration;
                                                            color: #E5E7EB;
                                                            font-size: 10px;
                                                            font-weight: 600;
                                                            horizontal-alignment: center;
                                                            vertical-alignment: center;
                                                        }
                                                    }
                                                    if (root.selected-item.maturity != "") : Rectangle {
                                                        height: 22px;
                                                        width: mat-txt.preferred-width + 14px;
                                                        border-radius: 6px;
                                                        background: transparent;
                                                        border-width: 1px;
                                                        border-color: #E11D48;

                                                        mat-txt := Text {
                                                            text: root.selected-item.maturity;
                                                            color: #F87171;
                                                            font-size: 10px;
                                                            font-weight: 700;
                                                            horizontal-alignment: center;
                                                            vertical-alignment: center;
                                                        }
                                                    }
                                                    if (root.detail-country != "") : Rectangle {
                                                        height: 22px;
                                                        width: country-txt.preferred-width + 14px;
                                                        border-radius: 6px;
                                                        background: #1F242D;
                                                        border-width: 1px;
                                                        border-color: #2C3340;

                                                        country-txt := Text {
                                                            text: root.detail-country;
                                                            color: #E5E7EB;
                                                            font-size: 10px;
                                                            font-weight: 600;
                                                            horizontal-alignment: center;
                                                            vertical-alignment: center;
                                                        }
                                                    }
                                                }

                                                Text {
                                                    text: root.selected-item.title;
                                                    color: #F9FAFB;
                                                    font-size: 22px;
                                                    font-weight: 700;
                                                    wrap: word-wrap;
                                                }

                                                // Baris meta kedua: rating + episode + views
                                                HorizontalLayout {
                                                    spacing: 6px;
                                                    if (root.detail-kind == "film" && root.film-detail.imdb_rating != "") : HorizontalLayout {
                                                        spacing: 4px;
                                                        VerticalLayout {
                                                            alignment: center;
                                                            Icon {
                                                                source: @image-url("assets/icons/star.svg");
                                                                tint: #FBBF24;
                                                                width: 12px;
                                                                height: 12px;
                                                            }
                                                        }
                                                        Text {
                                                            text: root.film-detail.imdb_rating + " (" + root.film-detail.imdb_votes + ")";
                                                            color: #FBBF24;
                                                            font-size: 12px;
                                                            font-weight: 600;
                                                            vertical-alignment: center;
                                                        }
                                                    }
                                                    if (root.detail-kind != "film") : Text {
                                                        text: root.selected-item.badge_text + "   •   " + root.detail-available-text;
                                                        color: #9CA3AF;
                                                        font-size: 12px;
                                                        vertical-alignment: center;
                                                    }
                                                    if (root.detail-kind != "film" || root.film-detail.imdb_rating != "") : Text {
                                                        text: "•";
                                                        color: #6B7280;
                                                        font-size: 12px;
                                                        vertical-alignment: center;
                                                    }
                                                    Text {
                                                        text: (root.detail-kind == "film" ? root.film-detail.views_text : root.detail-views-text) + " ditonton";
                                                        color: #9CA3AF;
                                                        font-size: 12px;
                                                        vertical-alignment: center;
                                                    }
                                                    if (root.detail-kind != "film" && root.detail-updated-text != "") : Text {
                                                        text: "•   " + root.detail-updated-text;
                                                        color: #9CA3AF;
                                                        font-size: 12px;
                                                        vertical-alignment: center;
                                                    }
                                                }

                                                // Baris tombol
                                                HorizontalLayout {
                                                    spacing: 10px;

                                                    Rectangle {
                                                        height: 42px;
                                                        width: 190px;
                                                        border-radius: 10px;
                                                        background: root.player-loading ? #3F1D24 : (play-touch.has-hover ? #F43F5E : #E11D48);
                                                        animate background { duration: 150ms; }

                                                        play-touch := TouchArea {
                                                            mouse-cursor: pointer;
                                                            enabled: !root.player-loading;
                                                            clicked => { root.detail-play(); }
                                                        }

                                                        HorizontalLayout {
                                                            spacing: 8px;
                                                            alignment: center;
                                                            // Ikon dibungkus agar sejajar
                                                            // vertikal dengan teks (tanpa
                                                            // ini ikon melayang di atas teks).
                                                            VerticalLayout {
                                                                alignment: center;
                                                                horizontal-stretch: 0;
                                                                Icon {
                                                                    source: @image-url("assets/icons/play.svg");
                                                                    tint: #FFFFFF;
                                                                    width: 14px;
                                                                    height: 14px;
                                                                }
                                                            }
                                                            Text {
                                                                horizontal-stretch: 0;
                                                                text: root.player-loading ? "Memuat video…" : "Mulai menonton";
                                                                color: #FFFFFF;
                                                                font-size: 13px;
                                                                font-weight: 600;
                                                                vertical-alignment: center;
                                                            }
                                                        }
                                                    }

                                                    if (root.detail-kind == "film" && root.film-detail.trailer_id != "") : Rectangle {
                                                        height: 42px;
                                                        width: 130px;
                                                        border-radius: 10px;
                                                        background: trailer-touch.has-hover ? #282E3B : transparent;
                                                        border-width: 1px;
                                                        border-color: #2C3340;

                                                        trailer-touch := TouchArea {
                                                            mouse-cursor: pointer;
                                                            clicked => { root.detail-trailer(); }
                                                        }

                                                        HorizontalLayout {
                                                            spacing: 8px;
                                                            alignment: center;
                                                            // Ikon dibungkus agar sejajar
                                                            // vertikal dengan teks (tanpa
                                                            // ini ikon melayang di atas teks).
                                                            VerticalLayout {
                                                                alignment: center;
                                                                horizontal-stretch: 0;
                                                                Icon {
                                                                    source: @image-url("assets/icons/play.svg");
                                                                    tint: #FFFFFF;
                                                                    width: 14px;
                                                                    height: 14px;
                                                                }
                                                            }
                                                            Text {
                                                                horizontal-stretch: 0;
                                                                text: "Trailer";
                                                                color: #FFFFFF;
                                                                font-size: 13px;
                                                                font-weight: 600;
                                                                vertical-alignment: center;
                                                            }
                                                        }
                                                    }

                                                    Rectangle {
                                                        height: 42px;
                                                        width: 150px;
                                                        border-radius: 10px;
                                                        background: fav-touch.has-hover ? #282E3B : transparent;
                                                        border-width: 1px;
                                                        border-color: #2C3340;

                                                        fav-touch := TouchArea {
                                                            mouse-cursor: pointer;
                                                            clicked => { root.toggle-favorite(root.selected-item.id); }
                                                        }

                                                        HorizontalLayout {
                                                            spacing: 8px;
                                                            alignment: center;
                                                            // Ikon dibungkus agar sejajar
                                                            // vertikal dengan teks (tanpa
                                                            // ini ikon melayang di atas teks).
                                                            VerticalLayout {
                                                                alignment: center;
                                                                horizontal-stretch: 0;
                                                                Icon {
                                                                    source: @image-url("assets/icons/heart.svg");
                                                                    tint: root.selected-item.is_favorite ? #E11D48 : #E5E7EB;
                                                                    width: 14px;
                                                                    height: 14px;
                                                                }
                                                            }
                                                            Text {
                                                                horizontal-stretch: 0;
                                                                text: root.selected-item.is_favorite ? "Disimpan" : "Daftar Saya";
                                                                color: #F3F4F6;
                                                                font-size: 13px;
                                                                font-weight: 600;
                                                                vertical-alignment: center;
                                                            }
                                                        }
                                                    }
                                                }

                                                // Lanjutkan dari posisi tersimpan
                                                if (root.detail-resume-text != "") : Rectangle {
                                                    height: 42px;
                                                    border-radius: 10px;
                                                    background: resume-touch.has-hover ? #15803D : #166534;

                                                    resume-touch := TouchArea {
                                                        mouse-cursor: pointer;
                                                        clicked => { root.detail-resume(); }
                                                    }

                                                    HorizontalLayout {
                                                        spacing: 8px;
                                                        alignment: center;
                                                        VerticalLayout {
                                                            alignment: center;
                                                            horizontal-stretch: 0;
                                                            Icon {
                                                                source: @image-url("assets/icons/play.svg");
                                                                tint: #FFFFFF;
                                                                width: 14px;
                                                                height: 14px;
                                                            }
                                                        }
                                                        Text {
                                                            horizontal-stretch: 0;
                                                            text: root.detail-resume-text;
                                                            color: #FFFFFF;
                                                            font-size: 13px;
                                                            font-weight: 600;
                                                            vertical-alignment: center;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }

                                // Konten + aside
                                HorizontalLayout {
                                    width: 100%;
                                    spacing: 24px;

                                    VerticalLayout {
                                        horizontal-stretch: 1;
                                        min-width: 0px;
                                        spacing: 20px;

                                        // Sinopsis
                                        VerticalLayout {
                                            spacing: 8px;
                                            Text {
                                                text: "Sinopsis";
                                                color: #F9FAFB;
                                                font-size: 16px;
                                                font-weight: 700;
                                            }
                                            Text {
                                                text: root.selected-item.synopsis;
                                                color: #D1D5DB;
                                                font-size: 13px;
                                                wrap: word-wrap;
                                            }
                                        }

                                        // FILM: Info film (11 baris, spec §2.1)
                                        if (root.detail-kind == "film") : VerticalLayout {
                                            spacing: 10px;
                                            Text {
                                                text: "Info film";
                                                color: #F9FAFB;
                                                font-size: 16px;
                                                font-weight: 700;
                                            }
                                            if (root.film-detail.rt_value != "" || root.film-detail.mc_value != "") : HorizontalLayout {
                                                spacing: 8px;
                                                if (root.film-detail.rt_value != "") : Rectangle {
                                                    height: 26px;
                                                    width: rt-txt.preferred-width + 16px;
                                                    border-radius: 6px;
                                                    background: #1F242D;
                                                    border-width: 1px;
                                                    border-color: #2C3340;

                                                    rt-txt := Text {
                                                        text: "Rotten Tomatoes " + root.film-detail.rt_value;
                                                        color: #E5E7EB;
                                                        font-size: 11px;
                                                        font-weight: 600;
                                                        horizontal-alignment: center;
                                                        vertical-alignment: center;
                                                    }
                                                }
                                                if (root.film-detail.mc_value != "") : Rectangle {
                                                    height: 26px;
                                                    width: mc-txt.preferred-width + 16px;
                                                    border-radius: 6px;
                                                    background: #1F242D;
                                                    border-width: 1px;
                                                    border-color: #2C3340;

                                                    mc-txt := Text {
                                                        text: "Metacritic " + root.film-detail.mc_value + "/100";
                                                        color: #E5E7EB;
                                                        font-size: 11px;
                                                        font-weight: 600;
                                                        horizontal-alignment: center;
                                                        vertical-alignment: center;
                                                    }
                                                }
                                            }
                                            if (root.film-detail.director != "") : InfoRow {
                                                label: "Sutradara";
                                                value: root.film-detail.director;
                                            }
                                            if (root.film-detail.actors != "") : InfoRow {
                                                label: "Pemeran";
                                                value: root.film-detail.actors;
                                            }
                                            if (root.film-detail.writer != "") : InfoRow {
                                                label: "Penulis";
                                                value: root.film-detail.writer;
                                            }
                                            if (root.film-detail.duration != "") : InfoRow {
                                                label: "Durasi";
                                                value: root.film-detail.duration;
                                            }
                                            if (root.film-detail.released != "") : InfoRow {
                                                label: "Tanggal rilis";
                                                value: root.film-detail.released;
                                            }
                                            if (root.film-detail.country != "") : InfoRow {
                                                label: "Negara";
                                                value: root.film-detail.country;
                                            }
                                            if (root.film-detail.language != "") : InfoRow {
                                                label: "Bahasa";
                                                value: root.film-detail.language;
                                            }
                                            if (root.film-detail.rated != "") : InfoRow {
                                                label: "Klasifikasi";
                                                value: root.film-detail.rated;
                                            }
                                            if (root.film-detail.awards != "") : InfoRow {
                                                label: "Penghargaan";
                                                value: root.film-detail.awards;
                                            }
                                            if (root.film-detail.boxoffice != "") : InfoRow {
                                                label: "Box office";
                                                value: root.film-detail.boxoffice;
                                            }
                                            if (root.film-detail.production != "") : InfoRow {
                                                label: "Produksi";
                                                value: root.film-detail.production;
                                            }
                                        }

                                        // DRAMA/DRAKOR: Daftar episode (datar, spec §3.2)
                                        if (root.detail-kind != "film") : VerticalLayout {
                                            spacing: 12px;
                                            SectionTitle {
                                                title: "Daftar episode";
                                                action_label: "";
                                            }
                                            if (root.detail-kind == "drakor") : Text {
                                                text: "Episode 1–3 gratis tanpa login; episode 4+ perlu login. Subtitle Bahasa Indonesia belum tersedia untuk judul drakor.";
                                                color: #6B7280;
                                                font-size: 12px;
                                                wrap: word-wrap;
                                            }
                                            if (root.detail-loading) : Text {
                                                text: "Memuat episode…";
                                                color: #6B7280;
                                                font-size: 12px;
                                            }
                                            FlexboxLayout {
                                                spacing: 12px;
                                                for ep in root.detail-episodes : DetailEpisodeCard {
                                                    episode: ep;
                                                    active: ep.number == root.active-episode;
                                                    clicked(n) => { root.detail-episode-selected(n); }
                                                }
                                            }
                                            if (root.detail-episodes.length == 0 && !root.detail-loading) : Text {
                                                text: "Belum ada episode.";
                                                color: #6B7280;
                                                font-size: 12px;
                                            }
                                        }

                                        // Rekomendasi
                                        if (root.related-items.length > 0) : RailSection {
                                            title: "Rekomendasi untuk Anda";
                                            action_label: "";
                                            items: root.related-items;
                                            covers: root.related-covers;
                                            item_selected(clicked-item, clicked-cover) => {
                                                root.open-detail(clicked-item.id);
                                            }
                                            item_toggle_fav(id) => { root.toggle-favorite(id); }
                                        }
                                    }

                                    // Aside Tag & genre (240px di jendela sempit)
                                    VerticalLayout {
                                        width: parent.width < 900px ? 240px : 280px;
                                        spacing: 16px;
                                        Rectangle {
                                            border-radius: 12px;
                                            background: #161920;
                                            border-width: 1px;
                                            border-color: #1F242D;

                                            VerticalLayout {
                                                padding: 16px;
                                                spacing: 10px;
                                                Text {
                                                    text: "Tag & genre";
                                                    color: #F9FAFB;
                                                    font-size: 14px;
                                                    font-weight: 700;
                                                }
                                                FlexboxLayout {
                                                    spacing: 8px;
                                                    for g in root.detail-genres : Chip {
                                                        label: g;
                                                        clicked => { root.genre-chip(root.selected-item.category, g); }
                                                    }
                                                    for t in root.detail-tags : Chip {
                                                        label: t;
                                                        clicked => { root.genre-chip(root.selected-item.category, t); }
                                                    }
                                                }
                                                if (root.detail-genres.length == 0 && root.detail-tags.length == 0) : Text {
                                                    text: "Tidak ada tag.";
                                                    color: #6B7280;
                                                    font-size: 12px;
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                        }

                        // ===== HALAMAN TONTON (spec §5.1–§5.2) — 2 kolom =====
                        if (root.view == "watch") : VerticalLayout {
                            // Lebar penuh viewport: tanpa ini lebar halaman
                            // mengikuti lebar-preferred konten (~1060px)
                            // sehingga di jendela lebar ada ruang mati di
                            // kanan dan di 1024px kolom episode overflow
                            // keluar layar.
                            width: 100%;
                            spacing: 16px;

                            HorizontalLayout {
                                width: 100%;
                                spacing: 20px;

                                // KOLOM KIRI: player + info + navigasi + subtitle.
                                // Fleksibel mengisi sisa lebar (player ikut
                                // membesar + meninggi 16:9); min-width 0 agar
                                // bisa menyusut di jendela sempit.
                                VerticalLayout {
                                    horizontal-stretch: 1;
                                    min-width: 0px;
                                    spacing: 16px;

                                    // Player tertanam
                                    if (root.show-player) : PlayerPanel {
                                        frame: root.player-frame;
                                        loading: root.player-loading;
                                        status: root.player-status;
                                        error_text: root.player-error;
                                        paused: root.player-paused;
                                        progress: root.player-progress;
                                        time_text: root.player-time;
                                        has_subtitles: root.player-has-subtitles;
                                        subtitles_on: root.player-subtitles-on;
                                        title: root.player-title;
                                        toggle_pause => { root.player-toggle-pause(); }
                                        seek(value) => { root.player-seek(value); }
                                        seek-by(value) => { root.player-seek-by(value); }
                                        toggle_fullscreen => { root.player-toggle-fullscreen(); }
                                        toggle_subtitles => { root.player-toggle-subtitles(); }
                                    }

                                    // Panel kunci (episode terkunci — website
                                    // menampilkan panel, bukan langsung redirect).
                                    // Zona video 16:9 (dulu tinggi tetap 464px).
                                    // Ikon + teks + tombol dipusatkan sebagai
                                    // satu blok: tiap elemen berlebar tetap
                                    // dibungkus HorizontalLayout alignment
                                    // center — anak VerticalLayout tanpa
                                    // bungkus itu menempel di tepi kiri.
                                    if (!root.show-player && root.watch-locked) : Rectangle {
                                        height: self.width * 9 / 16;
                                        border-radius: 12px;
                                        background: #161920;
                                        border-width: 1px;
                                        border-color: #2C3340;

                                        VerticalLayout {
                                            alignment: center;
                                            spacing: 12px;
                                            HorizontalLayout {
                                                alignment: center;
                                                Icon {
                                                    source: @image-url("assets/icons/lock.svg");
                                                    tint: #F87171;
                                                    width: 36px;
                                                    height: 36px;
                                                }
                                            }
                                            Text {
                                                text: "Episode " + root.active-episode + " khusus member";
                                                color: #F9FAFB;
                                                font-size: 16px;
                                                font-weight: 700;
                                                horizontal-alignment: center;
                                            }
                                            Text {
                                                text: "Episode 1 sampai 3 gratis. Masuk dengan Google untuk melanjutkan tontonan.";
                                                color: #9CA3AF;
                                                font-size: 12px;
                                                horizontal-alignment: center;
                                                wrap: word-wrap;
                                            }
                                            if (root.auth-email == "") : HorizontalLayout {
                                                alignment: center;
                                                Rectangle {
                                                    height: 40px;
                                                    width: 220px;
                                                    border-radius: 10px;
                                                    background: #E11D48;

                                                    TouchArea {
                                                        mouse-cursor: pointer;
                                                        clicked => { root.login-requested(); }
                                                    }

                                                    Text {
                                                        text: "Masuk untuk menonton";
                                                        color: #FFFFFF;
                                                        font-size: 13px;
                                                        font-weight: 600;
                                                        horizontal-alignment: center;
                                                        vertical-alignment: center;
                                                    }
                                                }
                                            }
                                            HorizontalLayout {
                                                alignment: center;
                                                Rectangle {
                                                    height: 40px;
                                                    width: 220px;
                                                    border-radius: 10px;
                                                    background: transparent;
                                                    border-width: 1px;
                                                    border-color: #2C3340;

                                                    TouchArea {
                                                        mouse-cursor: pointer;
                                                        clicked => { root.watch-open-browser(); }
                                                    }

                                                    Text {
                                                        text: "Buka di Browser";
                                                        color: #F3F4F6;
                                                        font-size: 13px;
                                                        font-weight: 600;
                                                        horizontal-alignment: center;
                                                        vertical-alignment: center;
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    // Placeholder sebelum memutar (zona 16:9).
                                    if (!root.show-player && !root.watch-locked) : Rectangle {
                                        height: self.width * 9 / 16;
                                        border-radius: 12px;
                                        background: #000000;
                                        border-width: 1px;
                                        border-color: #2C3340;
                                        clip: true;

                                        if (root.selected-cover.width > 0) : Image {
                                            x: 0;
                                            y: 0;
                                            width: 100%;
                                            height: 100%;
                                            source: root.selected-cover;
                                            image-fit: ImageFit.cover;
                                            opacity: 0.35;
                                        }

                                        VerticalLayout {
                                            alignment: center;
                                            spacing: 12px;
                                            HorizontalLayout {
                                                alignment: center;
                                                Rectangle {
                                                    width: 72px;
                                                    height: 72px;
                                                    border-radius: 36px;
                                                    background: #E11D48E6;

                                                    Icon {
                                                        source: @image-url("assets/icons/play.svg");
                                                        tint: #FFFFFF;
                                                        width: 26px;
                                                        height: 26px;
                                                        x: 23px;
                                                        y: 23px;
                                                    }
                                                }
                                            }
                                            Text {
                                                text: "Putar Episode " + root.active-episode;
                                                color: #F9FAFB;
                                                font-size: 16px;
                                                font-weight: 700;
                                                horizontal-alignment: center;
                                            }
                                        }

                                        TouchArea {
                                            mouse-cursor: pointer;
                                            clicked => { root.watch-episode-selected(root.active-episode); }
                                        }
                                    }

                                    // Pemberitahuan resume
                                    if (root.watch-resume-text != "") : Rectangle {
                                        border-radius: 10px;
                                        background: #14532D;
                                        border-width: 1px;
                                        border-color: #166534;

                                        HorizontalLayout {
                                            padding: 12px;
                                            spacing: 10px;
                                            Text {
                                                text: root.watch-resume-text;
                                                color: #BBF7D0;
                                                font-size: 12px;
                                                font-weight: 600;
                                                vertical-alignment: center;
                                            }
                                            Rectangle { horizontal-stretch: 1; }
                                            Rectangle {
                                                height: 30px;
                                                width: 130px;
                                                border-radius: 8px;
                                                background: #FFFFFF26;

                                                TouchArea {
                                                    mouse-cursor: pointer;
                                                    clicked => { root.watch-resume-from-start(); }
                                                }

                                                Text {
                                                    text: "Mulai dari awal";
                                                    color: #FFFFFF;
                                                    font-size: 12px;
                                                    font-weight: 600;
                                                    horizontal-alignment: center;
                                                    vertical-alignment: center;
                                                }
                                            }
                                            TouchArea {
                                                width: 24px;
                                                mouse-cursor: pointer;
                                                clicked => { root.watch-resume-dismissed(); }
                                                Icon {
                                                    source: @image-url("assets/icons/x.svg");
                                                    tint: #BBF7D0;
                                                    width: 12px;
                                                    height: 12px;
                                                    x: 6px;
                                                    y: 6px;
                                                }
                                            }
                                        }
                                    }

                                    // Countdown autoplay
                                    if (root.autoplay-countdown > 0) : Rectangle {
                                        border-radius: 10px;
                                        background: #1E222B;
                                        border-width: 1px;
                                        border-color: #2C3340;

                                        HorizontalLayout {
                                            padding: 12px;
                                            spacing: 10px;
                                            Text {
                                                text: "Episode berikutnya (Ep " + root.autoplay-next-episode + ") dalam " + root.autoplay-countdown + " detik";
                                                color: #E5E7EB;
                                                font-size: 12px;
                                                font-weight: 600;
                                                vertical-alignment: center;
                                            }
                                            Rectangle { horizontal-stretch: 1; }
                                            Rectangle {
                                                height: 30px;
                                                width: 120px;
                                                border-radius: 8px;
                                                background: #E11D48;

                                                TouchArea {
                                                    mouse-cursor: pointer;
                                                    clicked => { root.autoplay-now(); }
                                                }

                                                Text {
                                                    text: "Putar sekarang";
                                                    color: #FFFFFF;
                                                    font-size: 12px;
                                                    font-weight: 600;
                                                    horizontal-alignment: center;
                                                    vertical-alignment: center;
                                                }
                                            }
                                            Rectangle {
                                                height: 30px;
                                                width: 70px;
                                                border-radius: 8px;
                                                background: #1F242D;
                                                border-width: 1px;
                                                border-color: #2C3340;

                                                TouchArea {
                                                    mouse-cursor: pointer;
                                                    clicked => { root.autoplay-cancelled(); }
                                                }

                                                Text {
                                                    text: "Batal";
                                                    color: #F3F4F6;
                                                    font-size: 12px;
                                                    font-weight: 600;
                                                    horizontal-alignment: center;
                                                    vertical-alignment: center;
                                                }
                                            }
                                        }
                                    }

                                    // Kartu info episode
                                    Rectangle {
                                        border-radius: 12px;
                                        background: #161920;
                                        border-width: 1px;
                                        border-color: #1F242D;

                                        VerticalLayout {
                                            padding: 20px;
                                            spacing: 10px;
                                            Text {
                                                text: "Episode " + root.active-episode + " • " + root.selected-item.provider;
                                                color: #E11D48;
                                                font-size: 11px;
                                                font-weight: 700;
                                            }
                                            Text {
                                                text: root.watch-episode-title;
                                                color: #F9FAFB;
                                                font-size: 18px;
                                                font-weight: 700;
                                                wrap: word-wrap;
                                            }
                                            FlexboxLayout {
                                                spacing: 8px;
                                                for g in root.detail-genres : Chip {
                                                    label: g;
                                                    clicked => { root.genre-chip(root.selected-item.category, g); }
                                                }
                                                Text {
                                                    text: root.selected-item.badge_text;
                                                    color: #9CA3AF;
                                                    font-size: 12px;
                                                    vertical-alignment: center;
                                                }
                                                if (root.watch-subtitle-text != "") : Text {
                                                    text: "•   Subtitle Indonesia";
                                                    color: #9CA3AF;
                                                    font-size: 12px;
                                                    vertical-alignment: center;
                                                }
                                            }
                                            Text {
                                                text: root.selected-item.synopsis;
                                                color: #D1D5DB;
                                                font-size: 13px;
                                                wrap: word-wrap;
                                            }
                                            Text {
                                                text: "Provider: " + root.selected-item.provider + "  •  " + root.active-episode + " / " + root.selected-item.episodes_count;
                                                color: #6B7280;
                                                font-size: 12px;
                                            }
                                        }
                                    }

                                    // Grid 2: navigasi episode + pilih subtitle
                                    HorizontalLayout {
                                        spacing: 16px;

                                        Rectangle {
                                            horizontal-stretch: 1;
                                            border-radius: 12px;
                                            background: #161920;
                                            border-width: 1px;
                                            border-color: #1F242D;

                                            VerticalLayout {
                                                padding: 16px;
                                                spacing: 12px;
                                                Text {
                                                    text: "Navigasi episode";
                                                    color: #6B7280;
                                                    font-size: 11px;
                                                    font-weight: 700;
                                                }
                                                Text {
                                                    text: "Pindah episode";
                                                    color: #F9FAFB;
                                                    font-size: 15px;
                                                    font-weight: 700;
                                                }
                                                HorizontalLayout {
                                                    spacing: 10px;
                                                    PagerButton {
                                                        label: "‹ Ep " + (root.active-episode - 1);
                                                        enabled: root.active-episode > 1;
                                                        clicked => { root.watch-prev(); }
                                                    }
                                                    PagerButton {
                                                        label: "Ep " + (root.active-episode + 1) + " ›";
                                                        enabled: root.active-episode < root.selected-item.episodes_count;
                                                        clicked => { root.watch-next(); }
                                                    }
                                                }
                                                HorizontalLayout {
                                                    spacing: 10px;
                                                    Text {
                                                        text: "Putar otomatis episode berikutnya";
                                                        color: #D1D5DB;
                                                        font-size: 12px;
                                                        vertical-alignment: center;
                                                    }
                                                    Rectangle { horizontal-stretch: 1; }
                                                    Rectangle {
                                                        width: 44px;
                                                        height: 24px;
                                                        border-radius: 12px;
                                                        background: root.autoplay ? #E11D48 : #2C3340;

                                                        Rectangle {
                                                            x: root.autoplay ? parent.width - 20px : 4px;
                                                            y: 4px;
                                                            width: 16px;
                                                            height: 16px;
                                                            border-radius: 8px;
                                                            background: #FFFFFF;
                                                            animate x { duration: 150ms; }
                                                        }

                                                        TouchArea {
                                                            mouse-cursor: pointer;
                                                            clicked => { root.autoplay-toggled(!root.autoplay); }
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        Rectangle {
                                            // Fleksibel (dulu tetap 360px: ikut
                                            // menyebabkan overflow di 1024px).
                                            horizontal-stretch: 1;
                                            min-width: 0px;
                                            border-radius: 12px;
                                            background: #161920;
                                            border-width: 1px;
                                            border-color: #1F242D;

                                            VerticalLayout {
                                                padding: 16px;
                                                spacing: 10px;
                                                Text {
                                                    text: "Subtitle";
                                                    color: #6B7280;
                                                    font-size: 11px;
                                                    font-weight: 700;
                                                }
                                                Text {
                                                    text: "Pilih subtitle";
                                                    color: #F9FAFB;
                                                    font-size: 15px;
                                                    font-weight: 700;
                                                }
                                                Text {
                                                    text: root.watch-subtitle-text != "" ? root.watch-subtitle-text : "Belum ada subtitle yang bisa dimuat untuk episode ini.";
                                                    color: #9CA3AF;
                                                    font-size: 12px;
                                                    wrap: word-wrap;
                                                }
                                                if (root.watch-subtitle-text != "") : Rectangle {
                                                    height: 34px;
                                                    width: 130px;
                                                    border-radius: 8px;
                                                    background: #1F242D;
                                                    border-width: 1px;
                                                    border-color: #2C3340;

                                                    TouchArea {
                                                        mouse-cursor: pointer;
                                                        clicked => { root.subtitle-load-requested(); }
                                                    }

                                                    Text {
                                                        text: "Muat subtitle";
                                                        color: #F3F4F6;
                                                        font-size: 12px;
                                                        font-weight: 600;
                                                        horizontal-alignment: center;
                                                        vertical-alignment: center;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }

                                // KOLOM KANAN: daftar episode (datar, spec §5.1).
                                // 320px di jendela lebar, 288px di sempit
                                // (dulu 390px tetap: player kecil + ruang mati).
                                VerticalLayout {
                                    width: parent.width < 900px ? 288px : 320px;
                                    spacing: 16px;
                                    Rectangle {
                                        border-radius: 12px;
                                        background: #161920;
                                        border-width: 1px;
                                        border-color: #1F242D;

                                        VerticalLayout {
                                            padding: 16px;
                                            spacing: 12px;
                                            Text {
                                                text: "Episode";
                                                color: #6B7280;
                                                font-size: 11px;
                                                font-weight: 700;
                                                letter-spacing: 1px;
                                            }
                                            if (root.detail-kind == "drakor") : FlexboxLayout {
                                                spacing: 8px;
                                                for ep in root.detail-episodes : EpisodeButton {
                                                    ep: ep.number;
                                                    active-episode: root.active-episode;
                                                    clicked(n) => { root.watch-episode-selected(n); }
                                                }
                                            }
                                            if (root.detail-kind != "drakor") : ScrollView {
                                                // JANGAN beri tinggi tetap di
                                                // sini: ScrollView Slint punya
                                                // vertical-stretch 1 +
                                                // preferred-height 100%, jadi
                                                // tinggi eksplisit hanya jadi
                                                // "preferred" — layout
                                                // meregangkan ScrollView
                                                // mengisi kartu sementara isi
                                                // Flickable-nya tetap
                                                // setinggi nilai eksplisit
                                                // dan menempel di bawah,
                                                // menyisakan ruang kosong
                                                // ~380px di atas Episode 1
                                                // (bug 2026-12-06).
                                                // Tanpa tinggi tetap,
                                                // ScrollView mengisi kartu
                                                // dan daftar mulai tepat di
                                                // bawah header.
                                                VerticalLayout {
                                                    spacing: 6px;
                                                    for ep in root.detail-episodes : EpisodeRow {
                                                        episode: ep;
                                                        active: ep.number == root.active-episode;
                                                        clicked(n) => { root.watch-episode-selected(n); }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            // Rekomendasi (drama, spec §5.1)
                            if (root.detail-kind == "drama" && root.related-items.length > 0) : RailSection {
                                title: "Rekomendasi untuk Anda";
                                action_label: "Lihat semua ›";
                                items: root.related-items;
                                covers: root.related-covers;
                                see_all => {
                                    root.active-category = "Short Drama";
                                    root.search-query = "";
                                    search-input.text = "";
                                    root.filter-changed("Short Drama", root.search-query);
                                }
                                item_selected(clicked-item, clicked-cover) => {
                                    root.open-detail(clicked-item.id);
                                }
                                item_toggle_fav(id) => { root.toggle-favorite(id); }
                            }
                        }
                    }
                }
            }
        }
        // 3. PEMUTAR FULLSCREEN (hanya bila tombol fullscreen diklik).
        // Esc (saat FocusScope mendapat fokus) atau tombol yang sama
        // mengembalikan ke panel tertanam.
        if (root.show-player && root.player-fullscreen) : Rectangle {
            width: 100%;
            height: 100%;
            background: #000000;

            fs-scope := FocusScope {
                width: 100%;
                height: 100%;

                key-pressed(event) => {
                    if (event.text == Key.Escape) {
                        root.player-fullscreen = false;
                        accept
                    } else {
                        reject
                    }
                }

                VerticalLayout {
                    PlayerVideoArea {
                        vertical-stretch: 1;
                        frame: root.player-frame;
                        loading: root.player-loading;
                        status: root.player-status;
                        error-text: root.player-error;
                    }

                    PlayerBar {
                        paused: root.player-paused;
                        progress: root.player-progress;
                        time-text: root.player-time;
                        fullscreen: true;
                        has-subtitles: root.player-has-subtitles;
                        subtitles-on: root.player-subtitles-on;
                        toggle-pause => { root.player-toggle-pause(); }
                        seek(value) => { root.player-seek(value); }
                        seek-by(value) => { root.player-seek-by(value); }
                        toggle-fullscreen => { root.player-toggle-fullscreen(); }
                        toggle-subtitles => { root.player-toggle-subtitles(); }
                    }

                    Rectangle {
                        height: 34px;
                        background: #0F1115;

                        HorizontalLayout {
                            padding-left: 16px;
                            padding-right: 16px;
                            spacing: 8px;
                            Text {
                                text: root.player-title;
                                color: #F9FAFB;
                                font-size: 12px;
                                font-weight: 600;
                                vertical-alignment: center;
                                overflow: elide;
                            }
                            Text {
                                text: root.player-error != "" ? "Gagal memutar" : root.player-status;
                                color: #6B7280;
                                font-size: 11px;
                                vertical-alignment: center;
                            }
                        }
                    }
                }
            }
        }
    
        // Toast kanan-bawah ala mockup: bg #1a1e32, border rose-500/40,
        // tampil ~2,8 detik (durasi diatur Rust via show_toast).
        if (root.toast-text != "") : Rectangle {
            x: root.width - 356px;
            y: root.height - 68px;
            width: 340px;
            height: 44px;
            border-radius: 12px;
            background: #1A1E32;
            border-width: 1px;
            border-color: #F43F5E66;

            HorizontalLayout {
                padding-left: 14px;
                padding-right: 14px;
                spacing: 10px;
                VerticalLayout {
                    alignment: center;
                    Rectangle {
                        width: 8px;
                        height: 8px;
                        border-radius: 4px;
                        background: #F43F5E;
                    }
                }
                Text {
                    text: root.toast-text;
                    color: #FFFFFF;
                    font-size: 12px;
                    font-weight: 500;
                    font-family: "Plus Jakarta Sans";
                    vertical-alignment: center;
                    overflow: elide;
                    horizontal-stretch: 1;
                }
            }
        }
}
}

// ============================================================================
// Lapisan API NextPlay
// ============================================================================

const API_BASE: &str = "https://api.nextplay.my.id";
const SITE_BASE: &str = "https://www.nextplay.my.id";
const KEY_FILENAME: &str = "nextplay-api-key.txt";

/// Palet warna poster flat — dipilih deterministik dari hash judul.
const PALETTE: [(u8, u8, u8); 8] = [
    (74, 42, 82),
    (36, 66, 84),
    (42, 78, 65),
    (88, 44, 48),
    (60, 58, 30),
    (30, 60, 70),
    (70, 40, 60),
    (45, 55, 90),
];

fn accent_for(title: &str) -> Color {
    // FNV-1a hash sederhana, stabil antar proses.
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in title.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let (r, g, b) = PALETTE[(hash % PALETTE.len() as u64) as usize];
    Color::from_rgb_u8(r, g, b)
}

/// Baca portal key — urutan:
///   1. File `nextplay-api-key.txt` di samping executable (override;
///      untuk rotasi key tanpa rebuild).
///   2. Key tertanam di dalam exe (ter-obfuskasi saat build; lihat
///      build.rs). Tanpa file DAN tanpa key tertanam -> None.
/// Nilai key TIDAK PERNAH dicatat/dicetak di mana pun.
fn load_api_key() -> Option<String> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(KEY_FILENAME));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(KEY_FILENAME));
    }
    for path in candidates {
        if let Ok(content) = std::fs::read_to_string(&path) {
            let key = content.lines().next().unwrap_or("").trim().to_string();
            if !key.is_empty() {
                return Some(key);
            }
        }
    }
    if !EMBEDDED_API_KEY_OBF.is_empty() {
        if let Ok(key) = String::from_utf8(deobfuscate_key(EMBEDDED_API_KEY_OBF)) {
            let key = key.trim().to_string();
            if !key.is_empty() {
                return Some(key);
            }
        }
    }
    None
}

/// Satu HTTP client bersama untuk seluruh aplikasi (connection pooling
/// antar thread). Sebelumnya `api_client()` membuat `Client` baru di
/// tiap pemanggilan (~20 titik) sehingga tiap thread = TLS handshake
/// baru. `reqwest::blocking::Client` murah di-clone (Arc di dalamnya)
/// dan clone-nya berbagi connection pool yang sama, jadi semua
/// pemanggil lama tetap menerima `Client` by value tanpa perubahan.
/// Client ini tanpa cookie store / header default selain User-Agent,
/// jadi berbagi antar thread aman. (Client unduhan DLL PR #2 tetap
/// terpisah karena butuh timeout 10 menit, bukan 15 detik.)
static SHARED_CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();

fn api_client() -> reqwest::blocking::Client {
    SHARED_CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(15))
                .user_agent("NextPlay-Desktop/1.0")
                .build()
                .expect("gagal membuat HTTP client")
        })
        .clone()
}

/// Satu halaman daftar dari API. Mengembalikan item mentah (serde_json::Value)
/// beserta total judul (pagination.total) dan total halaman
/// (pagination.total_pages).
fn fetch_list(
    client: &reqwest::blocking::Client,
    key: &str,
    path: &str,
) -> Result<(Vec<Value>, i64, i64), String> {
    let resp = client
        .get(format!("{API_BASE}{path}"))
        .header("X-API-Key", key)
        .send()
        .map_err(|e| format!("jaringan: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("API HTTP {status}"));
    }
    let body: Value = resp.json().map_err(|e| format!("respons tak dikenal: {e}"))?;
    if body.get("success").and_then(|v| v.as_bool()) == Some(false) {
        return Err("API menolak permintaan".to_string());
    }
    let pagination = body.get("pagination");
    let total = pagination
        .and_then(|p| p.get("total"))
        .and_then(|t| t.as_i64())
        .unwrap_or(0);
    let total_pages = pagination
        .and_then(|p| p.get("total_pages"))
        .and_then(|t| t.as_i64())
        .unwrap_or(0);
    Ok((
        body.get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default(),
        total,
        total_pages,
    ))
}

/// Encode sederhana untuk query pencarian (RFC 3986, tanpa crate tambahan).
fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn rating_string(item: &Value) -> String {
    let avg = item.get("rating_average").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if avg > 0.0 {
        return format!("{avg:.1}");
    }
    match item.get("imdb_rating") {
        Some(Value::Number(n)) => return n.to_string(),
        Some(Value::String(s)) if !s.trim().is_empty() => return s.trim().to_string(),
        _ => {}
    }
    "–".to_string()
}

fn item_from_json(v: &Value, favorites: &HashSet<i32>) -> Option<MediaItem> {
    let id = v.get("id")?.as_i64()? as i32;
    let slug = v
        .get("slug")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let title = v
        .get("title")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    if title.is_empty() {
        return None;
    }
    let content_type = v
        .get("content_type")
        .and_then(|s| s.as_str())
        .unwrap_or("short");
    let category = match content_type {
        "drakor" => "Drama Series",
        "film" => "Movie",
        _ => "Short Drama",
    };
    let total_episodes = v
        .get("total_episodes")
        .and_then(|n| n.as_i64())
        .unwrap_or(0) as i32;
    let badge_text = if content_type == "film" {
        "Movie".to_string()
    } else {
        format!("{total_episodes} Eps")
    };
    let synopsis = v
        .get("description")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let cover_url = cover_url_for(v);
    let backdrop_url = backdrop_url_for(v);
    let maturity = v
        .get("maturity_rating")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let provider = v
        .get("provider")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    Some(MediaItem {
        id,
        slug: slug.into(),
        title: title.clone().into(),
        category: category.into(),
        // API tidak menyediakan tahun rilis per item -> kosong; UI tidak
        // menampilkan pemisah menggantung bila tahun kosong.
        year: "".into(),
        rating: rating_string(v).into(),
        badge_text: badge_text.into(),
        synopsis: synopsis.into(),
        accent_color: accent_for(&title),
        is_favorite: favorites.contains(&id),
        cover_url: cover_url.into(),
        backdrop_url: backdrop_url.into(),
        episodes_count: if content_type == "film" && total_episodes == 0 {
            1
        } else {
            total_episodes
        },
        maturity: maturity.into(),
        provider: provider.into(),
    })
}

/// State bersama antara callback UI (main thread) dan thread fetch.
struct AppState {
    api_key: Option<String>,
    /// Sesi login Google (None = belum login). Diisi dari
    /// nextplay-session.json saat startup; diperbarui diam-diam.
    session: Option<auth::Session>,
    /// Semua item yang pernah diambil (untuk filter Favorit + lookup Play).
    all_items: Vec<MediaItem>,
    /// Item yang sedang ditampilkan.
    shown_items: Vec<MediaItem>,
    favorites: HashSet<i32>,
    /// Nomor urut fetch terakhir; hasil lama diabaikan.
    seq: u64,
    /// Halaman yang sedang ditampilkan per kategori (0=drama, 1=drakor, 2=film).
    pages: [u32; 3],
    /// Total judul per kategori (dari pagination.total).
    totals: [i64; 3],
    /// Total halaman per kategori (dari pagination.total_pages).
    total_pages: [i64; 3],
    /// Halaman pencarian terakhir + total hasil + total halaman pencarian.
    search_page: u32,
    search_total: i64,
    search_total_pages: i64,
    /// Kategori + query yang sedang ditampilkan.
    current_category: String,
    current_query: String,
    /// Genre (nilai query API, "" = semua) + sort ("" = standar API) aktif.
    current_genre: String,
    current_sort: String,
    /// Daftar genre per kategori, dari endpoint filter API.
    genre_lists: [Vec<GenreOpt>; 3],
    /// Putar sedang dalam tahap loading (penjaga Putar ganda).
    play_inflight: bool,
    /// Yang sedang diputar (item_id, episode), bila ada.
    playing: Option<(i32, i32)>,
    /// URL cover yang sedang diunduh (agar tidak diunduh dua kali).
    cover_inflight: HashSet<String>,
    /// Cache akses episode: item_id -> (diambil_pada, [EpisodeAccess],
    /// diambil_dengan_bearer). stream None = terkunci / tidak ada.
    /// Berlaku 10 menit (token ~30 menit). Flag bearer penting: entri
    /// tamu TIDAK boleh dipakai untuk episode terkunci bila kini ada
    /// sesi login — status "terkunci"-nya basi (lihat `cache_usable`).
    episode_access: HashMap<i32, (Instant, Vec<EpisodeAccess>, bool)>,
    /// Pemutar video tertanam yang aktif (bila ada).
    player: Option<mpv::Player>,
    /// libmpv yang sudah dimuat (sekali per sesi).
    mpv_api: Option<Arc<mpv::MpvApi>>,
    // === Redesign (paritas layout website) ===
    /// Tampilan aktif ("home" | "list" | "detail" | "watch" | "viral" |
    /// "genre" | "provider" | "history") + tumpukan kembali.
    view: String,
    back_stack: Vec<BackTarget>,
    /// Beranda sudah dimuat sekali (hero + rail) atau belum.
    home_loaded: bool,
    /// Data hero (slide + URL banner/cover untuk diunduh).
    hero_slides: Vec<HeroSlideData>,
    /// Rail beranda (disimpan agar cover bisa diperbarui saat tiba).
    trending_rail: Vec<MediaItem>,
    popular_rail: Vec<MediaItem>,
    film_rail: Vec<MediaItem>,
    drakor_rail: Vec<MediaItem>,
    latest_rail: Vec<MediaItem>,
    related: Vec<MediaItem>,
    /// Chart viral (semua 20 baris).
    viral_items: Vec<ViralItemData>,
    /// Provider (dari /api/providers).
    providers: Vec<ProviderData>,
    /// Provider aktif untuk filter daftar ("" = semua).
    current_provider: String,
    /// Riwayat tontonan lokal (Lanjutkan Menonton + halaman Riwayat).
    history: Vec<HistoryEntry>,
    /// Posisi terakhir yang sudah disimpan ke file riwayat
    /// (item_id, episode, posisi detik) — untuk throttle penulisan.
    history_last_saved: Option<(i32, i32, f64)>,
    /// Putar otomatis episode berikutnya (default aktif, seperti website).
    autoplay: bool,
    /// Countdown autoplay sedang berjalan (penjaga pemicu ganda).
    autoplay_countdown_active: bool,
    /// Countdown dibatalkan pengguna (dicek thread countdown tiap detik).
    autoplay_cancelled: bool,
    /// Episode berikutnya yang ditargetkan countdown autoplay
    /// (item_id, episode) — untuk tombol "Putar sekarang".
    autoplay_next: Option<(i32, i32)>,
    /// Batas usia yang sudah dikonfirmasi sesi ini ("16+", "18+").
    age_confirmed: HashSet<String>,
    /// Putar yang menunggu konfirmasi age-gate
    /// (item_id, episode, posisi awal, mode tonton).
    pending_play: Option<(i32, i32, f64, bool)>,
    /// Subtitle episode yang sedang diputar (URL pertama, bila ada).
    playing_subtitle: Option<String>,
}

/// Tujuan kembali (tumpukan navigasi sederhana).
#[derive(Clone)]
enum BackTarget {
    Home,
    List(String),
    Detail(i32),
}

/// Satu slide hero beserta URL gambar (banner 16:9, fallback cover).
#[derive(Clone)]
struct HeroSlideData {
    slug: String,
    title: String,
    synopsis: String,
    badge: String,
    badge_color: Color,
    episodes_text: String,
    rating: String,
    views_text: String,
    provider: String,
    maturity: String,
    banner_url: String,
}

/// Satu baris chart viral (/api/viral-trending).
#[derive(Clone)]
struct ViralItemData {
    rank: i32,
    title: String,
    provider: String,
    views_text: String,
    episodes: i32,
    has_nextplay: bool,
    slug: String,
    cover_url: String,
}

/// Satu provider (/api/providers).
#[derive(Clone)]
struct ProviderData {
    slug: String,
    name: String,
    count: i64,
}

/// Satu entri riwayat tontonan lokal (disimpan di nextplay-history.json).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct HistoryEntry {
    item_id: i32,
    slug: String,
    title: String,
    category: String,
    episode: i32,
    position: f64,
    duration: f64,
    cover_url: String,
    updated_at: u64,
}

/// Satu opsi genre: label yang tampil di ComboBox + nilai query API.
/// Keduanya bisa berbeda — mis. drama memakai slug Indonesia ("romansa")
/// sementara drakor/film memakai nama Inggris ("Romance").
#[derive(Clone)]
struct GenreOpt {
    display: String,
    value: String,
}

/// Indeks kategori untuk pages/totals (0=Short Drama, 1=Drama Series, 2=Movie).
fn cat_index(category: &str) -> usize {
    match category {
        "Drama Series" => 1,
        "Movie" => 2,
        _ => 0,
    }
}

/// Format angka gaya Indonesia (3122 -> "3.122").
fn id_number(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// Label jumlah di header, mis. "48 dari 3.122 judul".
fn count_label(st: &AppState) -> String {
    let shown = st.shown_items.len() as i64;
    let total = if !st.current_query.is_empty() {
        st.search_total
    } else if st.current_category == "Semua" {
        st.totals.iter().sum()
    } else {
        st.totals[cat_index(&st.current_category)]
    };
    if total > 0 {
        format!("{} dari {} judul", id_number(shown), id_number(total))
    } else if shown > 0 {
        format!("{} judul siap ditonton", id_number(shown))
    } else {
        "Belum ada judul".to_string()
    }
}

/// Halaman yang sedang ditampilkan ("Semua" memakai halaman yang sama
/// untuk ketiga kategori — ketiganya maju bersama).
fn current_page(st: &AppState) -> u32 {
    if !st.current_query.is_empty() {
        st.search_page
    } else if st.current_category == "Semua" {
        st.pages[0]
    } else {
        st.pages[cat_index(&st.current_category)]
    }
}

/// Total halaman daftar yang sedang tampil ("Semua" memakai yang terbesar
/// dari ketiga kategori).
fn total_pages_for(st: &AppState) -> i64 {
    if !st.current_query.is_empty() {
        st.search_total_pages.max(1)
    } else if st.current_category == "Semua" {
        st.total_pages.iter().max().copied().unwrap_or(1).max(1)
    } else {
        st.total_pages[cat_index(&st.current_category)].max(1)
    }
}

/// Label sort ComboBox -> nilai query API ("" = standar bawaan API).
fn sort_value(label: &str) -> &str {
    match label {
        "Terbaru" => "latest",
        "Populer" => "popular",
        "Judul A–Z" => "title",
        "Rating" => "rating",
        _ => "",
    }
}

/// Kapitalisasi huruf pertama (untuk label genre slug Indonesia).
fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Label genre untuk ComboBox sesuai kategori aktif. "Semua" memakai
/// gabungan ketiga daftar (nilai yang tidak ada di suatu kategori
/// menghasilkan 0 judul untuk kategori itu saja).
fn genre_displays(st: &AppState, category: &str) -> Vec<String> {
    let mut opts: Vec<GenreOpt> = if category == "Semua" {
        let mut all: Vec<GenreOpt> = Vec::new();
        for list in &st.genre_lists {
            for opt in list {
                if !all.iter().any(|x| x.value == opt.value) {
                    all.push(opt.clone());
                }
            }
        }
        all.sort_by(|a, b| a.display.to_lowercase().cmp(&b.display.to_lowercase()));
        all
    } else {
        st.genre_lists[cat_index(category)].clone()
    };
    let mut displays = vec!["Semua Genre".to_string()];
    for opt in opts.drain(..) {
        displays.push(opt.display);
    }
    displays
}

/// Nilai query API untuk label genre yang dipilih ("" = semua genre).
fn genre_value(st: &AppState, category: &str, display: &str) -> String {
    if display == "Semua Genre" {
        return String::new();
    }
    let lists: Vec<&Vec<GenreOpt>> = if category == "Semua" {
        st.genre_lists.iter().collect()
    } else {
        vec![&st.genre_lists[cat_index(category)]]
    };
    for list in lists {
        if let Some(opt) = list.iter().find(|o| o.display == display) {
            return opt.value.clone();
        }
    }
    String::new()
}

/// Terapkan daftar label genre ke ComboBox di UI.
fn set_genre_options_ui(ui: &AppWindow, displays: Vec<String>) {
    let model: Vec<SharedString> = displays.iter().map(|s| s.as_str().into()).collect();
    ui.set_genre_options(ModelRc::new(VecModel::from(model)));
}

/// Ambil daftar genre dari ketiga endpoint filter API.
/// - /api/dramas/genres: data = [{slug, name, count}]. Terverifikasi live:
///   param `genre` drama HANYA cocok dengan slug Indonesia huruf kecil
///   ("romansa", "fantasi", ...); nama Inggris ("Romance", "Action", ...)
///   mengembalikan 0 judul, jadi hanya slug huruf kecil yang dipakai.
/// - /api/drakor/filters + /api/films/filters: data.genres = [string].
fn fetch_genre_lists(
    client: &reqwest::blocking::Client,
    key: &str,
) -> Result<[Vec<GenreOpt>; 3], String> {
    let get = |path: &str| -> Result<Value, String> {
        let resp = client
            .get(format!("{API_BASE}{path}"))
            .header("X-API-Key", key)
            .send()
            .map_err(|e| format!("jaringan: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("API HTTP {}", resp.status()));
        }
        resp.json().map_err(|e| format!("respons tak dikenal: {e}"))
    };
    // Short Drama: hanya slug huruf kecil [a-z0-9-].
    let mut dramas: Vec<GenreOpt> = Vec::new();
    if let Some(list) = get("/api/dramas/genres")?.get("data").and_then(|v| v.as_array()) {
        for item in list {
            let slug = item.get("slug").and_then(|s| s.as_str()).unwrap_or("");
            let usable = !slug.is_empty()
                && slug
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if usable {
                let name = item.get("name").and_then(|s| s.as_str()).unwrap_or(slug);
                dramas.push(GenreOpt {
                    display: capitalize_first(name),
                    value: slug.to_string(),
                });
            }
        }
    }
    dramas.sort_by(|a, b| a.display.cmp(&b.display));
    let parse_strings = |body: &Value| -> Vec<GenreOpt> {
        let mut out: Vec<GenreOpt> = Vec::new();
        if let Some(list) = body
            .get("data")
            .and_then(|d| d.get("genres"))
            .and_then(|v| v.as_array())
        {
            for item in list {
                if let Some(s) = item.as_str() {
                    let s = s.trim();
                    if !s.is_empty() && s != "N/A" {
                        out.push(GenreOpt {
                            display: s.to_string(),
                            value: s.to_string(),
                        });
                    }
                }
            }
        }
        out
    };
    let drakor = parse_strings(&get("/api/drakor/filters")?);
    let films = parse_strings(&get("/api/films/filters")?);
    Ok([dramas, drakor, films])
}

/// Muat daftar genre di thread latar saat startup, lalu isi ComboBox.
fn spawn_genre_lists(ui_weak: slint::Weak<AppWindow>, state: Arc<Mutex<AppState>>) {
    let api_key = state.lock().unwrap().api_key.clone();
    std::thread::spawn(move || {
        let lists = (|| {
            let key = api_key.ok_or_else(|| "kunci tidak ditemukan".to_string())?;
            let client = api_client();
            fetch_genre_lists(&client, &key)
        })();
        if let Ok(lists) = lists {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    let mut st = state.lock().unwrap();
                    st.genre_lists = lists;
                    let category = st.current_category.clone();
                    let displays = genre_displays(&st, &category);
                    set_genre_options_ui(&ui, displays);
                    if st.view == "genre" {
                        let drama: Vec<SharedString> = st.genre_lists[0]
                            .iter()
                            .map(|o| SharedString::from(o.display.as_str()))
                            .collect();
                        let drakor: Vec<SharedString> = st.genre_lists[1]
                            .iter()
                            .map(|o| SharedString::from(o.display.as_str()))
                            .collect();
                        let film: Vec<SharedString> = st.genre_lists[2]
                            .iter()
                            .map(|o| SharedString::from(o.display.as_str()))
                            .collect();
                        ui.set_genre_drama(ModelRc::new(VecModel::from(drama)));
                        ui.set_genre_drakor(ModelRc::new(VecModel::from(drakor)));
                        ui.set_genre_film(ModelRc::new(VecModel::from(film)));
                    }
                }
            });
        }
    });
}

// ============================================================================
// Cover asli — unduh + decode di thread pekerja, cache di memori.
// Slint native tidak bisa memuat gambar dari URL http, jadi cover diunduh
// lewat reqwest lalu di-decode dengan crate `image` menjadi Slint Image.
// ============================================================================

/// URL cover lengkap dari item API. `cover_url` sudah berupa URL penuh bila
/// ada; bila tidak, dibentuk dari `cover_local` ("covers/<nama-file>") ke
/// endpoint media API (terverifikasi live: 200 image/jpeg tanpa key).
const COVER_BASE: &str = "https://api.nextplay.my.id/api/media/covers/";

/// URL backdrop 16:9 lengkap dari item API. Respons list/detail film
/// menyertakan `backdrop_url` berupa path relatif
/// "/api/media/backdrops/<nama>.jpg" (terverifikasi live) dan
/// `backdrop_local` ("backdrops/<nama>.jpg"); keduanya bisa kosong/null
/// bila film tidak punya backdrop.
fn backdrop_url_for(v: &Value) -> String {
    if let Some(u) = v.get("backdrop_url").and_then(|s| s.as_str()) {
        if u.starts_with("http://") || u.starts_with("https://") {
            return u.to_string();
        }
        if u.starts_with('/') {
            return format!("https://api.nextplay.my.id{u}");
        }
    }
    if let Some(local) = v.get("backdrop_local").and_then(|s| s.as_str()) {
        if let Some(name) = local.rsplit('/').next() {
            if !name.is_empty() {
                return format!("https://api.nextplay.my.id/api/media/backdrops/{name}");
            }
        }
    }
    String::new()
}

fn cover_url_for(v: &Value) -> String {
    if let Some(u) = v.get("cover_url").and_then(|s| s.as_str()) {
        if !u.is_empty() {
            return u.to_string();
        }
    }
    if let Some(local) = v.get("cover_local").and_then(|s| s.as_str()) {
        if let Some(name) = local.rsplit('/').next() {
            if !name.is_empty() {
                return format!("{COVER_BASE}{name}");
            }
        }
    }
    String::new()
}

/// Unduh + decode cover menjadi piksel RGB mentah (maks 256x512 px agar
/// hemat RAM). Mengembalikan (bytes RGB, lebar, tinggi). Piksel mentah ini
/// aman dikirim antar thread; Slint Image-nya baru dibuat di thread UI.
fn decode_cover_rgb(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Option<(Vec<u8>, u32, u32)> {
    let bytes = client.get(url).send().ok()?.bytes().ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    // Backdrop hero butuh resolusi lebih besar daripada cover kartu.
    let thumb = if url.contains("/backdrops/") {
        img.thumbnail(1280, 720)
    } else {
        img.thumbnail(256, 512)
    };
    let rgb = thumb.to_rgb8();
    let (w, h) = rgb.dimensions();
    Some((rgb.into_raw(), w, h))
}

/// Batas entri cache cover (LRU). Tiap cover ≤256×384×3 ≈ 295 KB
/// (thumbnail), jadi 200 entri ≈ maks ~59 MB — cukup untuk beberapa
/// halaman katalog + rail beranda tanpa tumbuh tanpa batas seperti
/// sebelumnya (HashMap tanpa eviction; menelusuri banyak halaman bisa
/// puluhan MB). Bukan cache disk — itu perbaikan terpisah.
const MAX_COVER_CACHE_ENTRIES: usize = 200;

/// Cache cover dengan batas + eviction LRU (URL -> Slint Image).
/// Hanya disentuh dari thread UI (thread_local; slint::Image tidak
/// bisa dikirim antar thread). `order` menyimpan URL dari yang paling
/// lama dipakai (depan) ke terbaru (belakang); tiap `get`/`insert`
/// memindahkan URL ke belakang.
struct CoverCache {
    map: HashMap<String, slint::Image>,
    order: VecDeque<String>,
    capacity: usize,
}

impl CoverCache {
    fn new(capacity: usize) -> Self {
        CoverCache {
            map: HashMap::new(),
            order: VecDeque::new(),
            capacity,
        }
    }

    /// Ambil cover; bila ada, tandai sebagai baru dipakai.
    fn get(&mut self, url: &str) -> Option<slint::Image> {
        if !self.map.contains_key(url) {
            return None;
        }
        self.touch(url);
        self.map.get(url).cloned()
    }

    fn contains(&self, url: &str) -> bool {
        self.map.contains_key(url)
    }

    /// Simpan cover; bila penuh, evict yang paling lama tidak dipakai.
    /// Insert ulang kunci yang ada hanya memperbarui + menandai baru.
    /// Kapasitas 0 = jangan simpan apa pun.
    fn insert(&mut self, url: String, image: slint::Image) {
        if self.capacity == 0 {
            return;
        }
        if self.map.contains_key(&url) {
            self.map.insert(url.clone(), image);
            self.touch(&url);
            return;
        }
        while self.map.len() >= self.capacity {
            match self.order.pop_front() {
                Some(old) => {
                    self.map.remove(&old);
                }
                None => break,
            }
        }
        self.order.push_back(url.clone());
        self.map.insert(url, image);
    }

    /// Jumlah entri (dipakai tes unit).
    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }

    fn touch(&mut self, url: &str) {
        if let Some(pos) = self.order.iter().position(|u| u == url) {
            let u = self.order.remove(pos).unwrap();
            self.order.push_back(u);
        }
    }
}

impl Default for CoverCache {
    fn default() -> Self {
        CoverCache::new(MAX_COVER_CACHE_ENTRIES)
    }
}

thread_local! {
    static COVER_CACHE: RefCell<CoverCache> = RefCell::new(CoverCache::default());
}

/// Cover untuk daftar item, diambil dari cache (kosong bila belum termuat).
/// Membaca lewat `get` menandai cover sebagai baru dipakai (LRU).
fn covers_for(items: &[MediaItem]) -> Vec<slint::Image> {
    COVER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        items
            .iter()
            .map(|it| cache.get(&it.cover_url.to_string()).unwrap_or_default())
            .collect()
    })
}

/// Samakan model `covers` dengan daftar item (untuk muat awal / ganti kategori).
fn sync_covers(ui: &AppWindow, items: &[MediaItem]) {
    let covers = covers_for(items);
    let model = ui.get_covers();
    if let Some(vm) = model.as_any().downcast_ref::<VecModel<slint::Image>>() {
        vm.set_vec(covers);
        return;
    }
    ui.set_covers(ModelRc::new(VecModel::from(covers)));
}

struct CoverJob {
    item_id: i32,
    url: String,
}

struct CoverQueue {
    jobs: Mutex<VecDeque<CoverJob>>,
    has_job: Condvar,
}

/// Jalankan pekerja unduhan cover (hidup selama aplikasi berjalan).
fn spawn_cover_workers(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    queue: Arc<CoverQueue>,
    workers: usize,
) {
    for _ in 0..workers {
        let ui_weak = ui_weak.clone();
        let state = Arc::clone(&state);
        let queue = Arc::clone(&queue);
        std::thread::spawn(move || {
            let client = api_client();
            loop {
                let job = {
                    let mut guard = queue.jobs.lock().unwrap();
                    while guard.is_empty() {
                        guard = queue.has_job.wait(guard).unwrap();
                    }
                    guard.pop_front().unwrap()
                };
                let decoded = decode_cover_rgb(&client, &job.url);
                let url = job.url.clone();
                let item_id = job.item_id;
                let ui_weak = ui_weak.clone();
                let state = Arc::clone(&state);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        let mut st = state.lock().unwrap();
                        st.cover_inflight.remove(&url);
                        if let Some((rgb, w, h)) = decoded {
                            apply_cover_rgb(&ui, &mut st, item_id, url, rgb, w, h);
                        }
                    }
                });
            }
        });
    }
}

/// Bangun Slint Image dari piksel mentah (HANYA dipanggil dari thread UI),
/// simpan ke cache, lalu perbarui baris cover yang sesuai (posisi scroll
/// tidak berubah). Fallback: samakan ulang seluruh model cover.
fn apply_cover_rgb(
    ui: &AppWindow,
    st: &mut AppState,
    item_id: i32,
    url: String,
    rgb: Vec<u8>,
    w: u32,
    h: u32,
) {
    let buf = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(&rgb, w, h);
    let image = slint::Image::from_rgb8(buf);
    COVER_CACHE.with(|cache| {
        cache.borrow_mut().insert(url.clone(), image.clone());
    });
    if let Some(idx) = st.shown_items.iter().position(|x| x.id == item_id) {
        let model = ui.get_covers();
        if let Some(vm) = model.as_any().downcast_ref::<VecModel<slint::Image>>() {
            vm.set_row_data(idx, image.clone());
        } else {
            sync_covers(ui, &st.shown_items.clone());
        }
    }
    // Item terpilih: cover poster vs backdrop hero dibedakan dari URL.
    if ui.get_selected_item().id == item_id {
        if ui.get_selected_item().backdrop_url.as_str() == url {
            ui.set_selected_backdrop(image.clone());
        } else if ui.get_selected_item().cover_url.as_str() == url {
            ui.set_selected_cover(image.clone());
        }
    }
    // Rail beranda + terkait + terbaru: dicari berdasarkan item_id.
    let update_model = |get: ModelRc<slint::Image>,
                            set: &dyn Fn(ModelRc<slint::Image>),
                            items: &[MediaItem]| {
        if let Some(idx) = items.iter().position(|x| x.id == item_id) {
            if let Some(vm) = get.as_any().downcast_ref::<VecModel<slint::Image>>() {
                vm.set_row_data(idx, image.clone());
            } else {
                set_covers_model(get, set, items);
            }
        }
    };
    update_model(
        ui.get_trending_rail_covers(),
        &|m| ui.set_trending_rail_covers(m),
        &st.trending_rail.clone(),
    );
    update_model(
        ui.get_popular_rail_covers(),
        &|m| ui.set_popular_rail_covers(m),
        &st.popular_rail.clone(),
    );
    update_model(
        ui.get_film_rail_covers(),
        &|m| ui.set_film_rail_covers(m),
        &st.film_rail.clone(),
    );
    update_model(
        ui.get_drakor_rail_covers(),
        &|m| ui.set_drakor_rail_covers(m),
        &st.drakor_rail.clone(),
    );
    update_model(
        ui.get_latest_covers(),
        &|m| ui.set_latest_covers(m),
        &st.latest_rail.clone(),
    );
    update_model(
        ui.get_related_covers(),
        &|m| ui.set_related_covers(m),
        &st.related.clone(),
    );
    // Riwayat: dicari berdasarkan item_id.
    if let Some(idx) = st.history.iter().position(|e| e.item_id == item_id) {
        let model = ui.get_history_covers();
        if let Some(vm) = model.as_any().downcast_ref::<VecModel<slint::Image>>() {
            vm.set_row_data(idx, image.clone());
        }
    }
    // Chart viral: dicari berdasarkan URL cover (item_id tidak ada).
    if let Some(idx) = st
        .viral_items
        .iter()
        .position(|v| v.cover_url == url)
    {
        let model = ui.get_viral_covers();
        if let Some(vm) = model.as_any().downcast_ref::<VecModel<slint::Image>>() {
            vm.set_row_data(idx, image.clone());
        }
    }
}

/// Masukkan cover yang belum dimuat ke antrean (lewati yang sudah ada di
/// cache atau sedang diunduh).
fn enqueue_covers(queue: &Arc<CoverQueue>, st: &mut AppState, items: &[MediaItem]) {
    let mut guard = queue.jobs.lock().unwrap();
    for item in items {
        let url: String = item.cover_url.to_string();
        let cached = COVER_CACHE.with(|c| c.borrow().contains(&url));
        if url.is_empty() || cached || st.cover_inflight.contains(&url) {
            continue;
        }
        st.cover_inflight.insert(url.clone());
        guard.push_back(CoverJob {
            item_id: item.id,
            url,
        });
    }
    queue.has_job.notify_all();
}

fn upsert_all(state: &mut AppState, items: &[MediaItem]) {
    for item in items {
        if let Some(existing) = state.all_items.iter_mut().find(|x| x.id == item.id) {
            *existing = item.clone();
        } else {
            state.all_items.push(item.clone());
        }
    }
}

/// Hasil satu kali pengambilan daftar (untuk Muat lebih maupun muat awal).
struct FetchOutcome {
    items: Vec<MediaItem>,
    /// Total per kategori (0 bila kategori itu tidak diambil).
    totals: [i64; 3],
    /// Total halaman per kategori (dari pagination.total_pages).
    total_pages: [i64; 3],
    search_total: i64,
    search_total_pages: i64,
}

/// Ambil data di thread latar lalu perbarui model lewat event loop Slint.
/// Tidak pernah memblokir UI dan tidak pernah crash saat jaringan gagal.
/// `page` adalah halaman yang diminta (1-based); daftar selalu DIGANTI
/// dengan halaman itu (kontrol Sebelumnya/Berikutnya), bukan ditambah.
/// `genre`/`sort` adalah nilai query API ("" = semua/standar).
fn spawn_fetch(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
    category: String,
    query: String,
    page: u32,
    genre: String,
    sort: String,
    provider: String,
) {
    let seq = {
        let mut st = state.lock().unwrap();
        st.seq += 1;
        // Maksud fetch dicatat di sini (saat spawn): bila pengguna pindah
        // halaman / mengubah pencarian sebelum hasil tiba, apply harus
        // menolak hasil basi ini (penjaga di bawah).
        st.current_category = category.clone();
        st.current_query = query.clone();
        st.seq
    };
    let api_key = state.lock().unwrap().api_key.clone();
    if let Some(ui) = ui_weak.upgrade() {
        ui.set_loading(true);
    }

    std::thread::spawn(move || {
        let result: Result<FetchOutcome, String> = (|| {
            let key = api_key.ok_or_else(|| "kunci tidak ditemukan".to_string())?;
            let client = api_client();
            let favorites = state.lock().unwrap().favorites.clone();
            let mut outcome = FetchOutcome {
                items: Vec::new(),
                totals: [0; 3],
                total_pages: [0; 3],
                search_total: 0,
                search_total_pages: 0,
            };
            let sort_q = if sort.is_empty() {
                String::new()
            } else {
                format!("&sort={sort}")
            };
            let genre_q = if genre.is_empty() {
                String::new()
            } else {
                format!("&genre={}", url_encode(&genre))
            };
            if !query.is_empty() {
                let (raw, total, total_pages) = fetch_list(
                    &client,
                    &key,
                    &format!(
                        "/api/search?q={}&per_page=48&type=all&page={page}",
                        url_encode(&query)
                    ),
                )?;
                outcome.search_total = total;
                outcome.search_total_pages = if total_pages > 0 {
                    total_pages
                } else {
                    (total + 47) / 48
                };
                outcome.items = raw
                    .iter()
                    .filter_map(|v| item_from_json(v, &favorites))
                    .collect();
            } else if category == "Semua" {
                // Halaman yang sama dari ketiganya, masing-masing 16 -> maks ~48.
                for (i, (path, per_page)) in
                    [("/api/dramas", 16), ("/api/drakor", 16), ("/api/films", 16)]
                        .iter()
                        .enumerate()
                {
                    let (raw, total, total_pages) = fetch_list(
                        &client,
                        &key,
                        &format!("{path}?page={page}&per_page={per_page}{sort_q}{genre_q}"),
                    )?;
                    outcome.totals[i] = total;
                    outcome.total_pages[i] = if total_pages > 0 {
                        total_pages
                    } else {
                        (total + *per_page as i64 - 1) / *per_page as i64
                    };
                    outcome.items.extend(
                        raw.iter()
                            .filter_map(|v| item_from_json(v, &favorites)),
                    );
                }
            } else {
                let idx = cat_index(&category);
                let path = match category.as_str() {
                    "Drama Series" => "/api/drakor",
                    "Movie" => "/api/films",
                    _ => "/api/dramas",
                };
                let provider_q = if provider.is_empty() {
                    String::new()
                } else {
                    format!("&provider={}", url_encode(&provider))
                };
                let (raw, total, total_pages) = fetch_list(
                    &client,
                    &key,
                    &format!("{path}?page={page}&per_page=48{sort_q}{genre_q}{provider_q}"),
                )?;
                outcome.totals[idx] = total;
                outcome.total_pages[idx] = if total_pages > 0 {
                    total_pages
                } else {
                    (total + 47) / 48
                };
                outcome.items = raw
                    .iter()
                    .filter_map(|v| item_from_json(v, &favorites))
                    .collect();
            }
            Ok(outcome)
        })();

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut st = state.lock().unwrap();
                if st.seq != seq {
                    return; // hasil kedaluwarsa, sudah ada fetch lebih baru
                }
                if st.current_query != query || st.current_category != category {
                    return; // hasil basi: pengguna sudah pindah halaman /
                    // mengubah pencarian sejak fetch ini dimulai
                }
                match result {
                    Ok(outcome) => {
                        st.current_category = category.clone();
                        st.current_query = query.clone();
                        st.current_genre = genre.clone();
                        st.current_sort = sort.clone();
                        st.current_provider = provider.clone();
                        if !query.is_empty() {
                            st.search_page = page;
                            st.search_total = outcome.search_total;
                            st.search_total_pages = outcome.search_total_pages;
                        } else if category == "Semua" {
                            for i in 0..3 {
                                if outcome.totals[i] > 0 {
                                    st.totals[i] = outcome.totals[i];
                                }
                                if outcome.total_pages[i] > 0 {
                                    st.total_pages[i] = outcome.total_pages[i];
                                }
                                st.pages[i] = page;
                            }
                        } else {
                            let idx = cat_index(&category);
                            if outcome.totals[idx] > 0 {
                                st.totals[idx] = outcome.totals[idx];
                            }
                            if outcome.total_pages[idx] > 0 {
                                st.total_pages[idx] = outcome.total_pages[idx];
                            }
                            st.pages[idx] = page;
                        }
                        upsert_all(&mut st, &outcome.items);
                        st.shown_items = outcome.items;
                        set_model_items(&ui, &st.shown_items);
                        sync_covers(&ui, &st.shown_items);
                        if st.view == "home" || st.view == "list" {
                            ui.set_count_label(count_label(&st).into());
                        }
                        ui.set_current_page(current_page(&st) as i32);
                        ui.set_total_pages(total_pages_for(&st) as i32);
                        ui.set_show_pagination(st.current_category != "Favorit");
                        let shown = st.shown_items.clone();
                        enqueue_covers(&cover_queue, &mut st, &shown);
                        ui.set_status_banner("".into());
                    }
                    Err(err) => {
                        ui.set_status_banner(
                            format!("Gagal memuat katalog: {err} — menampilkan data sebelumnya.")
                                .into(),
                        );
                    }
                }
                ui.set_loading(false);
            }
        });
    });
}

/// Ganti seluruh isi model daftar (untuk muat awal / ganti kategori).
/// Memakai VecModel yang sama agar posisi scroll terjaga.
fn set_model_items(ui: &AppWindow, items: &[MediaItem]) {
    let model = ui.get_items();
    if let Some(vm) = model.as_any().downcast_ref::<VecModel<MediaItem>>() {
        vm.set_vec(items.to_vec());
        return;
    }
    ui.set_items(ModelRc::new(VecModel::from(items.to_vec())));
}

/// Filter lokal untuk kategori Favorit (tanpa jaringan).
fn apply_favorites_filter(ui: &AppWindow, state: &Arc<Mutex<AppState>>, query: &str) {
    let mut st = state.lock().unwrap();
    st.current_category = "Favorit".to_string();
    st.current_query = query.trim().to_string();
    let q = query.trim().to_lowercase();
    let favs: Vec<MediaItem> = st
        .all_items
        .iter()
        .filter(|item| item.is_favorite)
        .filter(|item| q.is_empty() || item.title.to_lowercase().contains(&q))
        .cloned()
        .collect();
    let n = favs.len();
    set_model_items(ui, &favs);
    sync_covers(ui, &favs);
    ui.set_count_label(format!("{} judul favorit", id_number(n as i64)).into());
    ui.set_show_pagination(false);
    ui.set_current_page(1);
    ui.set_total_pages(1);
}

/// URL halaman tonton di website, diverifikasi dari halaman live:
/// - short drama -> /watch/<slug>/<episode>
/// - drakor      -> /drakor/<slug>/<episode>
/// - film        -> /film/<slug>/1 (halaman film memakai pola /film/<slug>/<ep>)
fn watch_url(item: &MediaItem, episode: i32) -> String {
    match item.category.as_str() {
        "Movie" => format!("{SITE_BASE}/film/{}/1", item.slug),
        "Drama Series" => format!("{SITE_BASE}/drakor/{}/{}", item.slug, episode),
        _ => format!("{SITE_BASE}/watch/{}/{}", item.slug, episode),
    }
}

// ============================================================================
// Pemutar video tertanam (libmpv) — Putar di Aplikasi vs Buka di Browser.
// ============================================================================

/// Satu episode beserta status aksesnya (dipakai halaman detail, halaman
/// tonton, dan label tombol Putar).
#[derive(Clone)]
struct EpisodeAccess {
    number: i32,
    title: String,
    locked: bool,
    /// True bila stream hanya teaser tamu film (`is_teaser_preview` API,
    /// manifest HLS dipotong 10 menit). Pengguna login tidak boleh
    /// menerima stream ini — harus stream penuh via Bearer.
    teaser: bool,
    stream: Option<String>,
    subtitles: Vec<String>,
}

/// Ambil daftar episode + stream_url dari API untuk satu item.
/// stream None bila episode terkunci / tidak ada.
/// Daftar akses episode satu judul (episode_number -> stream_url bila
/// terbuka). Selalu kirim X-API-Key (wajib untuk /api/*); bila `bearer`
/// ada, kirim juga Authorization: Bearer — Bearer-lah yang membuka
/// paywall website (episode 4+ dan film) karena `get_optional_user` API
/// mengembalikan klaim pengguna dan `episode_locked`/`film_locked`
/// mengembalikan false untuk pengguna login.
fn fetch_episode_access(
    client: &reqwest::blocking::Client,
    key: &str,
    bearer: Option<&str>,
    item: &MediaItem,
) -> Result<Vec<EpisodeAccess>, String> {
    let path = match item.category.as_str() {
        "Drama Series" => format!("/api/drakor/{}/episodes", item.slug),
        "Movie" => format!("/api/films/{}/episodes", item.slug),
        _ => format!("/api/dramas/{}/episodes", item.slug),
    };
    let mut req = client
        .get(format!("{API_BASE}{path}"))
        .header("X-API-Key", key);
    if let Some(token) = bearer {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let resp = req.send().map_err(|e| format!("jaringan: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("API HTTP {status}"));
    }
    let body: Value = resp.json().map_err(|e| format!("respons tak dikenal: {e}"))?;
    let data = body.get("data").cloned().unwrap_or(Value::Null);
    let episodes: Vec<Value> = if let Some(list) = data.get("episodes").and_then(|v| v.as_array()) {
        list.clone()
    } else if let Some(list) = data.as_array() {
        list.clone()
    } else {
        Vec::new()
    };
    Ok(episodes
        .iter()
        .filter_map(|e| {
            let n = e.get("episode_number")?.as_i64()? as i32;
            let locked = e
                .get("is_locked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let teaser = e
                .get("is_teaser_preview")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let title = e
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let url = if locked {
                None
            } else {
                e.get("stream_url")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            };
            let subtitles = e
                .get("subtitle_urls")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| s.as_str().map(|x| x.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            Some(EpisodeAccess {
                number: n,
                title,
                locked,
                teaser,
                stream: url,
                subtitles,
            })
        })
        .collect())
}

/// Hapus sesi yang sudah tidak bisa di-refresh (token mati/ditolak):
/// file sesi dihapus, cache akses episode dibersihkan (URL stream dari
/// Bearer tidak boleh bertahan), UI diberitahu untuk login lagi.
fn drop_dead_session(
    state: &Arc<Mutex<AppState>>,
    ui_weak: &slint::Weak<AppWindow>,
) {
    auth::delete_session();
    {
        let mut st = state.lock().unwrap();
        st.session = None;
        st.episode_access.clear();
    }
    auth::log_auth_event("sesi login berakhir (refresh gagal) — pengguna harus login lagi");
    let ui_weak = ui_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_auth_email("".into());
            ui.set_status_banner(
                "Sesi login berakhir — silakan login lagi dengan Google.".into(),
            );
        }
    });
}

/// Refresh access token memakai refresh token, apa pun kondisinya.
/// Mengembalikan token baru, atau None bila tidak ada sesi / refresh
/// gagal (sesi dihapus — lihat `drop_dead_session`).
/// Hanya dipanggil dari thread latar — TIDAK PERNAH membuka browser.
fn force_refresh_token(
    state: &Arc<Mutex<AppState>>,
    ui_weak: &slint::Weak<AppWindow>,
) -> Option<String> {
    let sess = state.lock().unwrap().session.clone()?;
    let client = api_client();
    match auth::refresh_session(&client, &sess) {
        Ok(new_sess) => {
            let _ = auth::save_session(&new_sess);
            let mut st = state.lock().unwrap();
            st.session = Some(new_sess.clone());
            Some(new_sess.access_token)
        }
        Err(_) => {
            drop_dead_session(state, ui_weak);
            None
        }
    }
}

/// Pastikan ada access token yang masih berlaku; refresh diam-diam bila
/// kedaluwarsa. Mengembalikan None bila tidak ada sesi, atau bila refresh
/// gagal (sesi dihapus + cache akses episode dibersihkan + UI diberitahu).
/// Hanya dipanggil dari thread latar — TIDAK PERNAH membuka browser.
fn ensure_fresh_token(
    state: &Arc<Mutex<AppState>>,
    ui_weak: &slint::Weak<AppWindow>,
) -> Option<String> {
    let sess = state.lock().unwrap().session.clone()?;
    if !sess.is_expired() {
        return Some(sess.access_token);
    }
    force_refresh_token(state, ui_weak)
}

/// Apakah entri cache akses episode boleh dipakai untuk episode yang
/// diminta. Aturan (akar bug ep 4, 2026-12-06): entri yang diambil
/// sebagai TAMU (tanpa Bearer) tidak boleh dipakai untuk episode yang
/// terkunci bila sekarang ada sesi login — daftar itu dibuat sebelum
/// login / sebelum token di-refresh, jadi status "terkunci"-nya basi.
/// Semua kasus lain (entri Bearer, episode memang terbuka, tanpa sesi)
/// boleh memakai cache segar.
fn cache_usable(
    with_bearer: bool,
    session_present: bool,
    episode_locked: bool,
    episode_teaser: bool,
) -> bool {
    // Teaser film tidak pernah boleh dipakai ulang bila ada sesi login,
    // dari mana pun entri itu berasal: pengguna login berhak atas stream
    // penuh, dan entri teaser berarti akses diambil sebagai tamu (atau
    // Bearer tidak dikenali server saat itu).
    if session_present && episode_teaser {
        return false;
    }
    !(episode_locked && session_present && !with_bearer)
}

/// Apakah episode punya akses PENUH: stream ada, tidak terkunci, dan
/// bukan teaser tamu. Inilah syarat pengguna login boleh memutar.
fn episode_full_access(ep: Option<&EpisodeAccess>) -> bool {
    ep.map(|e| !e.locked && !e.teaser && e.stream.is_some())
        .unwrap_or(false)
}

fn episode_is_teaser(list: &[EpisodeAccess], episode: i32) -> bool {
    list.iter()
        .find(|e| e.number == episode)
        .map(|e| e.teaser)
        .unwrap_or(false)
}

/// Ambil daftar akses episode.
///
/// Bila ada sesi login, Bearer dipakai PERTAMA (refresh dulu bila
/// kedaluwarsa) — bukan tamu dulu. Alasannya bug teaser film
/// 2026-12-11: untuk film, respons tamu berisi stream_url teaser
/// (`is_teaser_preview: true`, `is_locked: false`), jadi jalur lama
/// "tamu dulu, Bearer hanya bila tidak ada stream" tidak pernah
/// mencoba Bearer dan pengguna login memutar teaser 10 menit.
/// Bila Bearer ditolak 401 ATAU server tetap memberi teaser (token
/// tidak dikenali `get_optional_user` sehingga diperlakukan sebagai
/// tamu tanpa 401), paksa refresh sekali lalu ulangi. Film yang
/// setelah itu masih teaser adalah error — jangan diam-diam memutar
/// teaser untuk pengguna login. Tanpa sesi (atau sesi mati saat
/// refresh dan sudah dihapus), ambil daftar tamu apa adanya.
/// Mengembalikan (daftar, diambil_dengan_bearer). Setiap langkah
/// dicatat ke nextplay-login-debug.log (tanpa nilai token).
fn resolve_episode_access(
    state: &Arc<Mutex<AppState>>,
    ui_weak: &slint::Weak<AppWindow>,
    client: &reqwest::blocking::Client,
    key: &str,
    item: &MediaItem,
    episode: i32,
) -> Result<(Vec<EpisodeAccess>, bool), String> {
    if state.lock().unwrap().session.is_some() {
        if let Some(token) = ensure_fresh_token(state, ui_weak) {
            // Satu percobaan Bearer + (bila perlu) refresh paksa + ulangi.
            let mut attempt_token = token;
            for attempt in 0..2 {
                match fetch_episode_access(client, key, Some(&attempt_token), item) {
                    Ok(list) => {
                        let ep = list.iter().find(|e| e.number == episode);
                        if episode_full_access(ep) {
                            auth::log_auth_event(&format!(
                                "akses episode {episode} ({slug}): Bearer membuka akses penuh",
                                slug = item.slug
                            ));
                            return Ok((list, true));
                        }
                        if episode_is_teaser(&list, episode) {
                            if attempt == 0 {
                                auth::log_auth_event(&format!(
                                    "akses episode {episode} ({slug}): Bearer tetap diberi teaser — coba refresh paksa + ulangi sekali",
                                    slug = item.slug
                                ));
                                match force_refresh_token(state, ui_weak) {
                                    Some(t2) => {
                                        attempt_token = t2;
                                        continue;
                                    }
                                    None => {
                                        return Err(
                                            "sesi login berakhir — silakan login lagi dengan Google."
                                                .to_string(),
                                        );
                                    }
                                }
                            }
                            auth::log_auth_event(&format!(
                                "akses episode {episode} ({slug}): Bearer tetap teaser setelah refresh — tolak memutar teaser untuk pengguna login",
                                slug = item.slug
                            ));
                            return Err(
                                "sesi login belum membuka film penuh — coba keluar lalu login lagi."
                                    .to_string(),
                            );
                        }
                        // Terkunci / tanpa stream dan bukan teaser: server
                        // memang menolak akun ini; kembalikan apa adanya
                        // agar panel kunci yang benar yang tampil.
                        auth::log_auth_event(&format!(
                            "akses episode {episode} ({slug}): Bearer tetap terkunci (server menolak Bearer / akun tidak berhak)",
                            slug = item.slug
                        ));
                        return Ok((list, true));
                    }
                    Err(e) if e.contains("401") && attempt == 0 => {
                        auth::log_auth_event(&format!(
                            "akses episode {episode} ({slug}): Bearer ditolak 401 — coba refresh paksa + ulangi sekali",
                            slug = item.slug
                        ));
                        match force_refresh_token(state, ui_weak) {
                            Some(t2) => {
                                attempt_token = t2;
                                continue;
                            }
                            None => return Err(e),
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            unreachable!("loop Bearer selalu return dalam 2 percobaan");
        }
        // ensure_fresh_token None: refresh gagal dan sesi sudah dihapus
        // (drop_dead_session) — pengguna kini tamu, lanjut ke daftar tamu.
        auth::log_auth_event(&format!(
            "akses episode {episode} ({slug}): sesi mati saat refresh — kembalikan daftar tamu",
            slug = item.slug
        ));
    }
    let list = fetch_episode_access(client, key, None, item)?;
    Ok((list, false))
}

/// Ambil (atau pakai cache) akses episode lalu perbarui label tombol Putar
/// di modal detail (Putar di Aplikasi vs Buka di Browser).
fn spawn_episode_access(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    item_id: i32,
    episode: i32,
) {
    {
        let st = state.lock().unwrap();
        if let Some((at, list, with_bearer)) = st.episode_access.get(&item_id) {
            if at.elapsed() < Duration::from_secs(600) {
                let ep = list.iter().find(|e| e.number == episode);
                let locked = ep.map(|e| e.locked).unwrap_or(false);
                let teaser = ep.map(|e| e.teaser).unwrap_or(false);
                // Entri tamu untuk episode terkunci / teaser film tidak
                // boleh dipakai bila kini ada sesi login (status basi) —
                // lanjut ke resolve agar Bearer/refresh dicoba.
                if cache_usable(*with_bearer, st.session.is_some(), locked, teaser) {
                    let can_play = ep.and_then(|e| e.stream.clone()).is_some();
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_selected_can_play_in_app(can_play);
                    }
                    return;
                }
            }
        }
    }
    let api_key = state.lock().unwrap().api_key.clone();
    std::thread::spawn(move || {
        let result: Option<bool> = (|| {
            let key = api_key?;
            let item = state
                .lock()
                .unwrap()
                .all_items
                .iter()
                .find(|x| x.id == item_id)?
                .clone();
            let client = api_client();
            let (list, with_bearer) =
                resolve_episode_access(&state, &ui_weak, &client, &key, &item, episode).ok()?;
            let can_play = list
                .iter()
                .find(|e| e.number == episode)
                .and_then(|e| e.stream.clone())
                .is_some();
            state
                .lock()
                .unwrap()
                .episode_access
                .insert(item_id, (Instant::now(), list, with_bearer));
            Some(can_play)
        })();
        if let Some(can_play) = result {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_selected_can_play_in_app(can_play);
                }
            });
        }
    });
}

/// Buka judul di browser (fallback bila episode terkunci / pemutar gagal).
/// Menampilkan keterangan status di aplikasi.
fn open_in_browser(
    ui_weak: &slint::Weak<AppWindow>,
    state: &Arc<Mutex<AppState>>,
    item_id: i32,
    episode: i32,
    note: &str,
) {
    let item = state
        .lock()
        .unwrap()
        .all_items
        .iter()
        .find(|x| x.id == item_id)
        .cloned();
    if let Some(media) = item {
        let url = watch_url(&media, episode);
        let msg = match webbrowser::open(&url) {
            Ok(()) => note.to_string(),
            Err(e) => format!("Gagal membuka browser: {e}"),
        };
        let ui_weak = ui_weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status_banner(msg.into());
            }
        });
    }
}

/// Tandai Putar selesai dimuat (penjaga Putar ganda dilepas).
fn finish_play(state: &Arc<Mutex<AppState>>) {
    state.lock().unwrap().play_inflight = false;
}

/// Sembunyikan panel pemutar (dipakai bila Putar dialihkan ke browser).
fn hide_player_ui(ui_weak: &slint::Weak<AppWindow>) {
    let ui_weak = ui_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_show_player(false);
            ui.set_player_loading(false);
            ui.set_player_error("".into());
            ui.set_player_status("".into());
            ui.set_player_frame(slint::Image::default());
        }
    });
}

/// Putar dari panel detail: bila API memberi stream URL untuk episode itu,
/// putar tertanam di aplikasi; bila terkunci / gagal, buka di browser.
/// Menampilkan tahap loading ("Mengambil link stream…" lalu "Memuat
/// video…") dan mengabaikan Putar kedua selama loading.
/// Minta putar episode (dari daftar, detail, hero, atau halaman tonton):
/// bila API memberi stream URL untuk episode itu, putar tertanam di
/// aplikasi (dengan posisi awal + subtitle bila ada); bila terkunci /
/// gagal dan `watch_mode` benar, tampilkan panel kunci di halaman tonton;
/// bila bukan mode tonton, buka di browser (perilaku lama).
fn spawn_play(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    item_id: i32,
    episode: i32,
    start_pos: f64,
    watch_mode: bool,
) {
    {
        let mut st = state.lock().unwrap();
        if st.play_inflight {
            return; // Putar ganda saat loading: abaikan.
        }
        st.play_inflight = true;
    }
    let api_key = state.lock().unwrap().api_key.clone();
    // Tahap 1 — tampilkan panel + status (callback ini jalan di UI thread).
    if let Some(ui) = ui_weak.upgrade() {
        let title = {
            let st = state.lock().unwrap();
            match st.all_items.iter().find(|x| x.id == item_id) {
                Some(m) => {
                    if m.episodes_count > 1 {
                        format!("{} — Episode {episode}", m.title)
                    } else {
                        m.title.to_string()
                    }
                }
                None => String::new(),
            }
        };
        ui.set_show_player(true);
        ui.set_player_fullscreen(false);
        ui.set_player_loading(true);
        ui.set_player_error("".into());
        ui.set_player_status("Mengambil link stream…".into());
        ui.set_player_title(title.into());
        ui.set_player_frame(slint::Image::default());
        ui.set_player_time("00:00 / --:--".into());
        ui.set_player_progress(0.0);
        ui.set_player_paused(false);
    }
    std::thread::spawn(move || {
        // Hentikan pemutar lama bila ada (di thread latar agar UI tidak macet).
        let old_player = { state.lock().unwrap().player.take() };
        if let Some(p) = old_player {
            p.stop();
        }
        let outcome: Result<Option<(String, Option<String>)>, String> = (|| {
            let key = api_key.ok_or_else(|| "kunci tidak ditemukan".to_string())?;
            let item = state
                .lock()
                .unwrap()
                .all_items
                .iter()
                .find(|x| x.id == item_id)
                .cloned()
                .ok_or_else(|| "judul tidak ditemukan".to_string())?;
            // Pakai cache akses bila masih segar (<10 menit) DAN boleh
            // dipakai: entri tamu untuk episode terkunci tidak berlaku
            // bila kini ada sesi login (lanjut ke resolve di bawah).
            let cached = {
                let st = state.lock().unwrap();
                st.episode_access.get(&item_id).and_then(|(at, list, with_bearer)| {
                    if at.elapsed() >= Duration::from_secs(600) {
                        return None;
                    }
                    let ep = list.iter().find(|e| e.number == episode)?;
                    if !cache_usable(*with_bearer, st.session.is_some(), ep.locked, ep.teaser) {
                        return None;
                    }
                    Some((ep.stream.clone(), ep.subtitles.first().cloned()))
                })
            };
            if let Some((Some(url), sub)) = cached {
                return Ok(Some((url, sub)));
            }
            let client = api_client();
            let (list, with_bearer) =
                resolve_episode_access(&state, &ui_weak, &client, &key, &item, episode)?;
            let found = list.iter().find(|e| e.number == episode).map(|e| {
                (e.stream.clone(), e.subtitles.first().cloned())
            });
            state
                .lock()
                .unwrap()
                .episode_access
                .insert(item_id, (Instant::now(), list, with_bearer));
            Ok(found.and_then(|(url, sub)| url.map(|u| (u, sub))))
        })();
        match outcome {
            Ok(Some((url, sub))) => {
                start_embedded_player(
                    ui_weak.clone(),
                    Arc::clone(&state),
                    item_id,
                    episode,
                    url,
                    start_pos,
                    sub,
                    watch_mode,
                );
            }
            Ok(None) => {
                finish_play(&state);
                state.lock().unwrap().playing = None;
                hide_player_ui(&ui_weak);
                if watch_mode {
                    // Film detail: panel gembok tampil DI DALAM hero (bukan
                    // browser); halaman tonton: panel kunci seperti biasa.
                    let is_film = state
                        .lock()
                        .unwrap()
                        .all_items
                        .iter()
                        .find(|x| x.id == item_id)
                        .map(|m| m.category == "Movie")
                        .unwrap_or(false);
                    let logged_in = state.lock().unwrap().session.is_some();
                    let banner = if is_film && logged_in {
                        "Film ini belum bisa diputar penuh untuk akun ini — coba keluar lalu login lagi."
                    } else if is_film {
                        "Login dengan Google di sidebar untuk menonton film ini gratis sampai selesai."
                    } else if logged_in {
                        "Episode ini belum bisa diputar untuk akun ini — coba keluar lalu login lagi."
                    } else {
                        "Episode ini terkunci — login dengan Google di sidebar untuk memutar di aplikasi."
                    };
                    let ui_weak2 = ui_weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak2.upgrade() {
                            if is_film {
                                ui.set_film_hero_locked(true);
                            } else {
                                ui.set_watch_locked(true);
                            }
                            ui.set_status_banner(banner.into());
                        }
                    });
                } else {
                    let logged_in = state.lock().unwrap().session.is_some();
                    let note = if logged_in {
                        "Episode ini tetap terkunci untuk akun ini — dibuka di browser."
                    } else {
                        "Episode ini terkunci — login dengan Google di sidebar untuk memutar di aplikasi; dibuka di browser."
                    };
                    open_in_browser(&ui_weak, &state, item_id, episode, note);
                }
            }
            Err(err) => {
                finish_play(&state);
                state.lock().unwrap().playing = None;
                hide_player_ui(&ui_weak);
                if watch_mode {
                    let is_film = state
                        .lock()
                        .unwrap()
                        .all_items
                        .iter()
                        .find(|x| x.id == item_id)
                        .map(|m| m.category == "Movie")
                        .unwrap_or(false);
                    let ui_weak2 = ui_weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak2.upgrade() {
                            if is_film {
                                ui.set_film_hero_locked(true);
                            } else {
                                ui.set_watch_locked(true);
                            }
                            ui.set_status_banner(
                                format!("Gagal memeriksa akses ({err}) — coba lagi atau buka di browser.")
                                    .into(),
                            );
                        }
                    });
                } else {
                    open_in_browser(
                        &ui_weak,
                        &state,
                        item_id,
                        episode,
                        &format!("Gagal memeriksa akses ({err}) — dibuka di browser."),
                    );
                }
            }
        }
    });
}

/// Hasil percobaan unduh DLL libmpv (exe kecil).
enum MpvDownload {
    /// Bukan build exe kecil / konstanta unduhan kosong — tidak dicoba.
    NotApplicable,
    /// DLL kini tersedia di cache (baru diunduh + terverifikasi, atau
    /// sudah ada dari sesi sebelumnya).
    Ready,
    /// Unduhan gagal; String adalah pesan Indonesia untuk ditampilkan.
    Failed(String),
    /// Pengguna menutup pemutar saat mengunduh — pemanggil diam saja.
    Cancelled,
}

/// Coba unduh DLL libmpv untuk exe kecil (tanpa blob tertanam).
/// Menampilkan progres di status pemutar ("Mengunduh pemutar… x%") dan
/// memakai `play_inflight` sebagai pembatalan (tutup panel = batal).
fn try_download_mpv(
    ui_weak: &slint::Weak<AppWindow>,
    state: &Arc<Mutex<AppState>>,
) -> MpvDownload {
    if crate::EMBEDDED_MPV_LEN != 0 {
        return MpvDownload::NotApplicable; // Exe tunggal: DLL tertanam.
    }
    if crate::MPV_DOWNLOAD_FNV == 0
        || crate::MPV_DOWNLOAD_LEN == 0
        || crate::MPV_DOWNLOAD_SHA256.iter().all(|&b| b == 0)
    {
        return MpvDownload::NotApplicable;
    }
    // Sudah ada di cache (mis. sesi sebelumnya sudah mengunduh)?
    if mpv::downloaded_dll_path().is_some() {
        return MpvDownload::Ready;
    }
    // Batal bila pemutar sudah ditutup sebelum unduhan mulai.
    if !state.lock().unwrap().play_inflight {
        return MpvDownload::Cancelled;
    }
    let ui_weak_prog = ui_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui_weak_prog.upgrade() {
            ui.set_player_loading(true);
            ui.set_player_status("Mengunduh pemutar… 0%".into());
        }
    });
    let state_cancel = Arc::clone(state);
    match mpv::download_dll_zst(
        crate::MPV_DOWNLOAD_URLS,
        crate::MPV_DOWNLOAD_FNV,
        &crate::MPV_DOWNLOAD_SHA256,
        crate::MPV_DOWNLOAD_LEN,
        &|downloaded, total| {
            let text = match total {
                Some(t) if t > 0 => {
                    format!("Mengunduh pemutar… {}%", downloaded * 100 / t)
                }
                _ => format!(
                    "Mengunduh pemutar… {:.1} MB",
                    downloaded as f64 / 1_048_576.0
                ),
            };
            let ui_weak2 = ui_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak2.upgrade() {
                    ui.set_player_status(text.into());
                }
            });
        },
        &|| !state_cancel.lock().unwrap().play_inflight,
    ) {
        Ok(_) => MpvDownload::Ready,
        Err(mpv::DownloadError::Cancelled) => MpvDownload::Cancelled,
        Err(mpv::DownloadError::Failed(err)) => MpvDownload::Failed(err),
    }
}

/// Mulai pemutar video tertanam (libmpv render API -> Slint Image).
/// `start_pos` = posisi lanjutkan (detik, 0 = dari awal); `subtitle_url`
/// dimuat bila ada; `watch_mode` menentukan penanganan bila mpv hilang.
fn start_embedded_player(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    item_id: i32,
    episode: i32,
    url: String,
    start_pos: f64,
    subtitle_url: Option<String>,
    watch_mode: bool,
) {
    // Bila pemutar sudah ditutup selama fetch (tombol tutup ditekan),
    // batalkan: jangan mulai mpv.
    if !state.lock().unwrap().play_inflight {
        return;
    }
    // Muat libmpv (sekali per sesi).
    let api = {
        let mut st = state.lock().unwrap();
        match &st.mpv_api {
            Some(api) => Some(Arc::clone(api)),
            None => match mpv::MpvApi::load() {
                Ok(api) => {
                    st.mpv_api = Some(Arc::clone(&api));
                    Some(api)
                }
                Err(_) => None,
            },
        }
    };
    // Bila libmpv tidak ditemukan dan ini build exe kecil (tanpa DLL
    // tertanam): coba unduh DLL sekali saat pertama memutar, lalu coba
    // muat lagi. Unduhan gagal -> lanjut ke penanganan error di bawah
    // (panel / browser) dengan pesan unduhan; dibatalkan (panel ditutup
    // saat mengunduh) -> diam saja.
    let mut download_err: Option<String> = None;
    let api = match api {
        Some(api) => Some(api),
        None => match try_download_mpv(&ui_weak, &state) {
            MpvDownload::Ready => {
                let mut st = state.lock().unwrap();
                match mpv::MpvApi::load() {
                    Ok(api) => {
                        st.mpv_api = Some(Arc::clone(&api));
                        Some(api)
                    }
                    Err(_) => None,
                }
            }
            MpvDownload::Failed(err) => {
                download_err = Some(err);
                None
            }
            MpvDownload::Cancelled => return,
            MpvDownload::NotApplicable => None,
        },
    };
    let api = match api {
        Some(api) => api,
        None => {
            finish_play(&state);
            state.lock().unwrap().playing = None;
            // Pesan error: unduhan gagal -> pesan unduhan + ajakan coba
            // lagi; bila tidak, pesan lama (mpv tidak ditemukan).
            let (err_detail, err_banner, err_browser) = match download_err {
                Some(err) => (
                    format!(
                        "{err} — tekan Putar lagi untuk mencoba mengunduh. Unduhan manual: buka https://dl.nextplay.my.id/libmpv-2.dll.zip di browser, ekstrak, lalu letakkan libmpv-2.dll di folder mpv/ di samping exe dan tekan Putar lagi."
                    ),
                    format!(
                        "{err} — tekan Putar lagi untuk mencoba, atau buka di browser lewat tombol di bawah."
                    ),
                    format!("{err} — dibuka di browser."),
                ),
                None => (
                    "Pemutar video (mpv) tidak ditemukan — DLL tertanam maupun folder mpv/ tidak bisa dimuat."
                        .to_string(),
                    "Pemutar video (mpv) tidak ditemukan — buka di browser lewat tombol di bawah."
                        .to_string(),
                    "Pemutar video (mpv) tidak ditemukan — dibuka di browser.".to_string(),
                ),
            };
            if watch_mode {
                let ui_weak2 = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak2.upgrade() {
                        ui.set_player_loading(false);
                        ui.set_player_error(err_detail.into());
                        ui.set_player_status("Gagal memutar di aplikasi.".into());
                        ui.set_status_banner(err_banner.into());
                    }
                });
            } else {
                open_in_browser(&ui_weak, &state, item_id, episode, &err_browser);
            }
            return;
        }
    };
    let title = {
        let st = state.lock().unwrap();
        match st.all_items.iter().find(|x| x.id == item_id) {
            Some(m) => {
                if m.episodes_count > 1 {
                    format!("{} — Episode {episode}", m.title)
                } else {
                    m.title.to_string()
                }
            }
            None => String::new(),
        }
    };
    // Tahap 2 — mpv mulai memuat stream (panel sudah tampil sejak tahap 1).
    let has_sub = subtitle_url.is_some();
    let _ = slint::invoke_from_event_loop({
        let ui_weak = ui_weak.clone();
        let title = title.clone();
        move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_show_player(true);
                ui.set_player_title(title.into());
                ui.set_player_status("Memuat video…".into());
                ui.set_player_time("00:00 / --:--".into());
                ui.set_player_progress(0.0);
                ui.set_player_paused(false);
                ui.set_player_frame(slint::Image::default());
                ui.set_player_has_subtitles(has_sub);
                ui.set_player_subtitles_on(true);
            }
        }
    });
    // Player::start bisa agak lama (loadfile) — jalankan di thread ini.
    match mpv::Player::start(api, ui_weak.clone(), &url, start_pos, subtitle_url.as_deref()) {
        Ok(player) => {
            let mut st = state.lock().unwrap();
            if !st.play_inflight {
                // Ditutup selama loadfile: langsung hentikan.
                drop(st);
                player.stop();
                return;
            }
            if let Some(old) = st.player.take() {
                old.stop();
            }
            st.player = Some(player);
            st.playing = Some((item_id, episode));
            st.play_inflight = false;
            st.playing_subtitle = subtitle_url.clone();
            if let Some(item) = st.all_items.iter().find(|x| x.id == item_id).cloned() {
                record_history_play(&mut st, &item, episode);
            }
        }
        Err(err) => {
            finish_play(&state);
            state.lock().unwrap().playing = None;
            // Tampilkan error di panel (jangan diam, jangan lempar ke
            // browser diam-diam): pengguna bisa coba lagi atau putar
            // di browser dari panel detail yang tetap terbuka.
            let msg = format!("Gagal memutar di aplikasi: {err}");
            let ui_weak_for_err = ui_weak.clone();
            let msg_for_panel = msg.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak_for_err.upgrade() {
                    ui.set_player_loading(false);
                    ui.set_player_error(msg_for_panel.into());
                    ui.set_player_status("Gagal memutar di aplikasi.".into());
                }
            });
            let ui_weak_for_banner = ui_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak_for_banner.upgrade() {
                    ui.set_status_banner(msg.into());
                }
            });
        }
    }
}
/// Pindah ke halaman tertentu dari daftar aktif (tombol Sebelumnya/Berikutnya).
fn goto_page(
    ui_weak: slint::Weak<AppWindow>,
    state: &Arc<Mutex<AppState>>,
    cover_queue: &Arc<CoverQueue>,
    page: u32,
) {
    let (cat, q, genre, sort, provider) = {
        let st = state.lock().unwrap();
        (
            st.current_category.clone(),
            st.current_query.clone(),
            st.current_genre.clone(),
            st.current_sort.clone(),
            st.current_provider.clone(),
        )
    };
    if cat == "Favorit" {
        return;
    }
    if let Some(ui) = ui_weak.upgrade() {
        spawn_fetch(
            ui.as_weak(),
            Arc::clone(state),
            Arc::clone(cover_queue),
            cat,
            q,
            page,
            genre,
            sort,
            provider,
        );
    }
}

// ============================================================================
// Login Google (SSO loopback + PKCE) — lihat src/auth.rs untuk detail alur.
// Browser sistem dibuka SEKALI saat login pertama; setelah itu sesi
// tersimpan di nextplay-session.json dan diperbarui diam-diam.
// TIDAK PERNAH membuka browser untuk refresh.
// ============================================================================

/// Mulai login Google: buka URL authorize di browser sistem, tunggu
/// redirect berisi code di listener loopback, tukar code menjadi sesi.
/// Dijaga tombol (nonaktif saat auth-loading), jadi klik ganda diabaikan.
fn spawn_login(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
) {
    if let Some(ui) = ui_weak.upgrade() {
        ui.set_auth_loading(true);
        ui.set_auth_error("".into());
        ui.set_status_banner("Membuka browser untuk login Google…".into());
    }
    std::thread::spawn(move || {
        let outcome: Result<auth::Session, String> = (|| {
            let (verifier, challenge) = auth::new_pkce();
            let url = auth::authorize_url(&challenge);
            webbrowser::open(&url)
                .map_err(|e| format!("tidak bisa membuka browser: {e}"))?;
            let code = auth::wait_for_code()?;
            let client = api_client();
            auth::exchange_code(&client, &code, &verifier)
        })();
        match outcome {
            Ok(sess) => {
                let email = sess.email.clone();
                let _ = auth::save_session(&sess);
                {
                    let mut st = state.lock().unwrap();
                    st.session = Some(sess);
                    // Cache akses episode lama (mode tamu) tidak berlaku lagi.
                    st.episode_access.clear();
                }
                let ui_weak_for_detail = ui_weak.clone();
                let state_for_detail = Arc::clone(&state);
                let cover_queue_for_watch = Arc::clone(&cover_queue);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_auth_loading(false);
                        ui.set_auth_error("".into());
                        ui.set_auth_email(email.clone().into());
                        ui.set_status_banner(
                            format!("Login berhasil sebagai {email} — episode 4+ dan film kini bisa diputar di aplikasi.").into(),
                        );
                        // Film yang sedang diputar sebagai teaser tamu
                        // harus langsung diganti stream penuh dari posisi
                        // yang sama — cache akses sudah dibersihkan di
                        // atas, jadi request_play mengambil Bearer.
                        let playing_film = {
                            let st = state_for_detail.lock().unwrap();
                            st.playing.and_then(|(pid, pep)| {
                                let is_film = st
                                    .all_items
                                    .iter()
                                    .find(|x| x.id == pid)
                                    .map(|m| m.category == "Movie")
                                    .unwrap_or(false);
                                if is_film {
                                    let pos = st
                                        .player
                                        .as_ref()
                                        .map(|pl| *pl.position.lock().unwrap())
                                        .unwrap_or(0.0);
                                    Some((pid, pep, pos))
                                } else {
                                    None
                                }
                            })
                        };
                        if let Some((pid, pep, pos)) = playing_film {
                            request_play(
                                &ui_weak_for_detail,
                                &state_for_detail,
                                pid,
                                pep,
                                pos,
                                true,
                            );
                            return;
                        }
                        // Bila halaman tonton sedang terbuka (mis. panel
                        // kunci ep 4), muat ulang halaman itu agar Bearer
                        // baru langsung dipakai — pengguna tidak perlu
                        // keluar-masuk halaman lagi.
                        let on_watch = state_for_detail.lock().unwrap().view == "watch";
                        if on_watch {
                            let item_id = ui.get_selected_item().id;
                            let episode = ui.get_active_episode();
                            spawn_watch(
                                ui_weak_for_detail.clone(),
                                Arc::clone(&state_for_detail),
                                cover_queue_for_watch,
                                item_id,
                                episode,
                                0.0,
                            );
                        } else if ui.get_show_detail() {
                            // Bila panel detail sedang terbuka, perbarui
                            // label tombol Putar (kini bisa di aplikasi).
                            let item_id = ui.get_selected_item().id;
                            let episode = ui.get_active_episode();
                            spawn_episode_access(
                                ui_weak_for_detail,
                                state_for_detail,
                                item_id,
                                episode,
                            );
                        }
                    }
                });
            }
            Err(err) => {
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_auth_loading(false);
                        ui.set_auth_error(format!("Login gagal: {err}").into());
                        ui.set_status_banner(format!("Login gagal: {err}").into());
                    }
                });
            }
        }
    });
}

/// Coba refresh sesi; bila gagal, hapus sesi + beri tahu UI.
/// Mengembalikan true bila sesi baru tersimpan.
fn try_refresh_session(
    state: &Arc<Mutex<AppState>>,
    ui_weak: &slint::Weak<AppWindow>,
    sess: &auth::Session,
) -> bool {
    // Miliki Weak sendiri agar closure invoke_from_event_loop ('static)
    // tidak meminjam referensi parameter.
    let ui_weak = ui_weak.clone();
    let client = api_client();
    match auth::refresh_session(&client, sess) {
        Ok(new_sess) => {
            let email = new_sess.email.clone();
            let _ = auth::save_session(&new_sess);
            state.lock().unwrap().session = Some(new_sess);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_auth_email(email.into());
                }
            });
            true
        }
        Err(_) => {
            auth::delete_session();
            {
                let mut st = state.lock().unwrap();
                st.session = None;
                // URL stream Bearer tidak boleh bertahan setelah sesi mati.
                st.episode_access.clear();
            }
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_auth_email("".into());
                    ui.set_status_banner(
                        "Sesi login berakhir — silakan login lagi dengan Google.".into(),
                    );
                }
            });
            false
        }
    }
}

/// Periksa sesi tersimpan saat startup (thread latar, tanpa browser):
/// - kedaluwarsa -> refresh diam-diam (gagal = hapus sesi + UI logout).
/// - belum kedaluwarsa -> validasi ringan via /user; 401 = coba refresh;
///   gagal jaringan = biarkan sesi apa adanya (toleran offline).
fn spawn_session_check(ui_weak: slint::Weak<AppWindow>, state: Arc<Mutex<AppState>>) {
    std::thread::spawn(move || {
        let sess = match state.lock().unwrap().session.clone() {
            Some(s) => s,
            None => return,
        };
        if sess.is_expired() {
            try_refresh_session(&state, &ui_weak, &sess);
            return;
        }
        let client = api_client();
        match auth::fetch_user_email(&client, &sess.access_token) {
            Ok(email) => {
                if email != sess.email {
                    let mut new_sess = sess.clone();
                    new_sess.email = email.clone();
                    let _ = auth::save_session(&new_sess);
                    state.lock().unwrap().session = Some(new_sess);
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_auth_email(email.into());
                        }
                    });
                }
            }
            Err(e) if e.contains("401") => {
                // Token ditolak (mis. dicabut): coba refresh sekali.
                try_refresh_session(&state, &ui_weak, &sess);
            }
            Err(_) => {
                // Gagal jaringan / GoTrue tidak terjangkau: biarkan sesi
                // apa adanya; refresh akan dicoba saat Putar ditekan.
            }
        }
    });
}

/// Keluar: cabut token di GoTrue (best-effort, thread latar), hapus file
/// sesi, bersihkan cache akses episode (URL Bearer tidak boleh bertahan),
/// kembalikan UI ke keadaan belum login.
fn do_logout(ui_weak: slint::Weak<AppWindow>, state: Arc<Mutex<AppState>>) {
    // Keluar: pemutar yang sedang berjalan juga dihentikan.
    stop_playback(&state, &ui_weak);
    let token = {
        let mut st = state.lock().unwrap();
        st.session.take().map(|s| s.access_token)
    };
    let Some(token) = token else {
        return;
    };
    auth::delete_session();
    state.lock().unwrap().episode_access.clear();
    std::thread::spawn(move || {
        let client = api_client();
        auth::revoke_token(&client, &token);
    });
    if let Some(ui) = ui_weak.upgrade() {
        ui.set_auth_email("".into());
        ui.set_auth_error("".into());
        ui.set_status_banner("Berhasil keluar.".into());
    }
}


// ============================================================================
// Redesign — helper, riwayat lokal, banner hero, navigasi tampilan.
// ============================================================================

/// Format angka views gaya website: 132_000_000 -> "132 jt", 45_000 -> "45 rb".
fn format_views(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{} jt", n / 1_000_000)
    } else if n >= 1_000 {
        format!("{} rb", n / 1_000)
    } else {
        id_number(n)
    }
}

/// Sinopsis singkat ala mockup (maks ~230 karakter, dipotong di batas kata).
fn short_synopsis(s: &str) -> String {
    const LIMIT: usize = 230;
    if s.chars().count() <= LIMIT {
        return s.to_string();
    }
    let mut cut = 0usize;
    for (i, c) in s.char_indices() {
        if i > LIMIT {
            break;
        }
        if c == ' ' {
            cut = i;
        }
    }
    if cut == 0 {
        s.chars().take(LIMIT).collect()
    } else {
        format!("{}…", s[..cut].trim_end())
    }
}

/// Toast kanan-bawah ala mockup (bg #1a1e32, border rose/40), hilang
/// sendiri setelah ~2,8 detik. `toast-seq` mencegah timer toast lama
/// menimpa (menghapus) toast baru.
fn show_toast(ui_weak: &slint::Weak<AppWindow>, msg: &str) {
    static TOAST_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = TOAST_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    if let Some(ui) = ui_weak.upgrade() {
        ui.set_toast_text(msg.into());
        ui.set_toast_seq(seq as i32);
    }
    let weak = ui_weak.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(2800));
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                if ui.get_toast_seq() as u64 == seq {
                    ui.set_toast_text("".into());
                }
            }
        });
    });
}

/// Salin teks ke clipboard sistem (Windows: crate arboard; platform lain
/// tidak tersedia -> false, pemanggil menampilkan toast berisi link).
#[cfg(target_os = "windows")]
fn copy_to_clipboard(text: &str) -> bool {
    arboard::Clipboard::new()
        .and_then(|mut cb| cb.set_text(text.to_string()))
        .is_ok()
}

#[cfg(not(target_os = "windows"))]
fn copy_to_clipboard(_text: &str) -> bool {
    false
}

/// Tahun (pill) seperti website — diturunkan client-side, bukan field API
/// (spec §6.3): judul berakhir "(YYYY)" atau slug berakhir "-YYYY".
fn year_from_title_or_slug(title: &str, slug: &str) -> String {
    let t = title.trim();
    if t.len() >= 6 && t.ends_with(')') {
        let inner = &t[t.len() - 5..t.len() - 1];
        if inner.len() == 4 && inner.bytes().all(|b| b.is_ascii_digit()) {
            return inner.to_string();
        }
    }
    if slug.len() >= 5 {
        let tail = &slug[slug.len() - 5..];
        if tail.starts_with('-') {
            let y = &tail[1..];
            if y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit()) {
                return y.to_string();
            }
        }
    }
    String::new()
}

/// "2026-11-10T03:53:34..." -> "10 Nov 2026" (untuk baris meta detail).
fn format_updated(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
    ];
    let date = iso.split('T').next().unwrap_or("");
    let parts: Vec<&str> = date.split('-').collect();
    if parts.len() != 3 {
        return String::new();
    }
    let (y, m, d) = (parts[0], parts[1], parts[2]);
    let mi: usize = m.parse().unwrap_or(0);
    if !(1..=12).contains(&mi) {
        return String::new();
    }
    let dd: u32 = d.parse().unwrap_or(0);
    if dd == 0 {
        return String::new();
    }
    format!("{dd} {} {y}", MONTHS[mi - 1])
}

/// Negara drakor (pill) diturunkan dari `tags` (spec §6.3).
const KNOWN_COUNTRIES: [&str; 11] = [
    "Korea Selatan",
    "Korea",
    "China",
    "Tiongkok",
    "Jepang",
    "Thailand",
    "Taiwan",
    "Hong Kong",
    "Indonesia",
    "Amerika",
    "Inggris",
];

fn country_from_tags(tags: &[String]) -> String {
    for want in KNOWN_COUNTRIES {
        if tags.iter().any(|t| t == want) {
            return want.to_string();
        }
    }
    String::new()
}

/// Waktu sekarang (detik Unix) untuk stempel riwayat.
fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Path file riwayat: nextplay-history.json di samping executable
/// (fallback: direktori kerja), sama seperti nextplay-session.json.
fn history_path() -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("nextplay-history.json"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("nextplay-history.json"));
    }
    candidates.into_iter().next()
}

fn load_history() -> Vec<HistoryEntry> {
    let Some(path) = history_path() else {
        return Vec::new();
    };
    let Ok(content) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut entries: Vec<HistoryEntry> = serde_json::from_str(&content).unwrap_or_default();
    // Terbaru dulu, maks 50 entri.
    entries.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
    entries.truncate(50);
    entries
}

fn save_history(entries: &[HistoryEntry]) {
    let Some(path) = history_path() else {
        return;
    };
    if let Ok(text) = serde_json::to_string(entries) {
        // Tulis atomik (tmp+rename): bila aplikasi crash tepat saat
        // tulis, file lama tetap utuh, bukan terpotong. `rename`
        // menimpa file lama di Windows maupun Linux.
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// Entri riwayat untuk (item, episode) bila ada.
fn history_entry_for(st: &AppState, item_id: i32, episode: i32) -> Option<HistoryEntry> {
    st.history
        .iter()
        .find(|e| e.item_id == item_id && e.episode == episode)
        .cloned()
}

/// Catat awal pemutaran (posisi 0 bila belum ada; posisi lama dipertahankan
/// bila entri sudah ada — resume memakai posisi itu).
fn record_history_play(st: &mut AppState, item: &MediaItem, episode: i32) {
    if let Some(e) = st
        .history
        .iter_mut()
        .find(|e| e.item_id == item.id && e.episode == episode)
    {
        e.updated_at = now_unix();
        e.title = item.title.to_string();
        e.cover_url = item.cover_url.to_string();
    } else {
        st.history.insert(
            0,
            HistoryEntry {
                item_id: item.id,
                slug: item.slug.to_string(),
                title: item.title.to_string(),
                category: item.category.to_string(),
                episode,
                position: 0.0,
                duration: 0.0,
                cover_url: item.cover_url.to_string(),
                updated_at: now_unix(),
            },
        );
        st.history.truncate(50);
    }
    let entries = st.history.clone();
    save_history(&entries);
}

/// Perbarui posisi tontonan di memori + file (dipanggil berkala oleh
/// thread pengamat; penulisan file di-throttle oleh pemanggil).
fn update_history_position(st: &mut AppState, item_id: i32, episode: i32, pos: f64, dur: f64) {
    if let Some(e) = st
        .history
        .iter_mut()
        .find(|e| e.item_id == item_id && e.episode == episode)
    {
        e.position = pos;
        if dur > 0.0 {
            e.duration = dur;
        }
        e.updated_at = now_unix();
    }
}

/// Bangun model Slint HistoryItem dari entri riwayat (terbaru dulu).
fn history_items_ui(entries: &[HistoryEntry]) -> Vec<HistoryItem> {
    entries
        .iter()
        .map(|e| HistoryItem {
            item_id: e.item_id,
            slug: e.slug.clone().into(),
            title: e.title.clone().into(),
            category: e.category.clone().into(),
            episode: e.episode,
            position_text: mpv::format_time(e.position).into(),
            duration_text: mpv::format_time(e.duration).into(),
            progress: if e.duration > 0.0 {
                (e.position / e.duration).clamp(0.0, 1.0) as f32
            } else {
                0.0
            },
            cover_url: e.cover_url.clone().into(),
        })
        .collect()
}

/// Samakan model history-items/history-covers dengan state.history.
fn refresh_history_ui(ui: &AppWindow, st: &mut AppState, cover_queue: &Arc<CoverQueue>) {
    let items = history_items_ui(&st.history);
    let model = ui.get_history_items();
    if let Some(vm) = model.as_any().downcast_ref::<VecModel<HistoryItem>>() {
        vm.set_vec(items);
    } else {
        ui.set_history_items(ModelRc::new(VecModel::from(items)));
    }
    // Covers dari cache + antrean.
    let urls: Vec<String> = st.history.iter().map(|e| e.cover_url.clone()).collect();
    let covers: Vec<slint::Image> = COVER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        urls.iter()
            .map(|u| cache.get(u).unwrap_or_default())
            .collect()
    });
    let cmodel = ui.get_history_covers();
    if let Some(vm) = cmodel.as_any().downcast_ref::<VecModel<slint::Image>>() {
        vm.set_vec(covers);
    } else {
        ui.set_history_covers(ModelRc::new(VecModel::from(covers)));
    }
    let entries: Vec<(i32, String)> = st
        .history
        .iter()
        .map(|e| (e.item_id, e.cover_url.clone()))
        .collect();
    for (id, url) in entries {
        enqueue_cover_url(cover_queue, st, id, &url);
    }
}

/// Masukkan satu URL cover ke antrean (dipakai item yang tidak berasal
/// dari MediaItem, mis. chart viral dan riwayat).
fn enqueue_cover_url(queue: &Arc<CoverQueue>, st: &mut AppState, item_id: i32, url: &str) {
    if url.is_empty() {
        return;
    }
    let cached = COVER_CACHE.with(|c| c.borrow().contains(url));
    if cached || st.cover_inflight.contains(url) {
        return;
    }
    st.cover_inflight.insert(url.to_string());
    let mut guard = queue.jobs.lock().unwrap();
    guard.push_back(CoverJob {
        item_id,
        url: url.to_string(),
    });
    queue.has_job.notify_all();
}

// ============================================================================
// Banner hero — unduh + decode seperti cover, ukuran lebih besar (1280x720).
// ============================================================================

const BANNER_BASE: &str = "https://api.nextplay.my.id/api/media/banners/";

/// URL banner 16:9 dari item API; fallback ke cover bila banner_local kosong.
fn banner_url_for(v: &Value) -> String {
    if let Some(local) = v.get("banner_local").and_then(|s| s.as_str()) {
        if let Some(name) = local.rsplit('/').next() {
            if !name.is_empty() {
                return format!("{BANNER_BASE}{name}");
            }
        }
    }
    cover_url_for(v)
}

struct BannerJob {
    index: usize,
    url: String,
}

struct BannerQueue {
    jobs: Mutex<VecDeque<BannerJob>>,
    has_job: Condvar,
}

fn spawn_banner_workers(ui_weak: slint::Weak<AppWindow>, queue: Arc<BannerQueue>, workers: usize) {
    for _ in 0..workers {
        let ui_weak = ui_weak.clone();
        let queue = Arc::clone(&queue);
        std::thread::spawn(move || {
            let client = api_client();
            loop {
                let job = {
                    let mut guard = queue.jobs.lock().unwrap();
                    while guard.is_empty() {
                        guard = queue.has_job.wait(guard).unwrap();
                    }
                    guard.pop_front().unwrap()
                };
                let decoded = (|| {
                    let bytes = client.get(&job.url).send().ok()?.bytes().ok()?;
                    let img = image::load_from_memory(&bytes).ok()?;
                    let thumb = img.thumbnail(1280, 720);
                    let rgb = thumb.to_rgb8();
                    let (w, h) = rgb.dimensions();
                    Some((rgb.into_raw(), w, h))
                })();
                let index = job.index;
                let ui_weak = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        if let Some((rgb, w, h)) = decoded {
                            let buf = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(
                                &rgb, w, h,
                            );
                            let image = slint::Image::from_rgb8(buf);
                            let model = ui.get_hero_banners();
                            if let Some(vm) =
                                model.as_any().downcast_ref::<VecModel<slint::Image>>()
                            {
                                if index < vm.row_count() {
                                    vm.set_row_data(index, image);
                                }
                            }
                        }
                    }
                });
            }
        });
    }
}

fn enqueue_banners(queue: &Arc<BannerQueue>, slides: &[HeroSlideData]) {
    let mut guard = queue.jobs.lock().unwrap();
    for (i, s) in slides.iter().enumerate() {
        if !s.banner_url.is_empty() {
            guard.push_back(BannerJob {
                index: i,
                url: s.banner_url.clone(),
            });
        }
    }
    queue.has_job.notify_all();
}

// ============================================================================
// Cover: samakan model + perbarui semua model saat cover tiba.
// ============================================================================

/// Samakan sebuah model covers dengan daftar item (dipakai semua rail).
fn set_covers_model(
    model: ModelRc<slint::Image>,
    setter: impl FnOnce(ModelRc<slint::Image>),
    items: &[MediaItem],
) {
    let covers = covers_for(items);
    if let Some(vm) = model.as_any().downcast_ref::<VecModel<slint::Image>>() {
        vm.set_vec(covers);
    } else {
        setter(ModelRc::new(VecModel::from(covers)));
    }
}

/// Perbarui satu baris cover di sebuah model (bila item ada di daftar itu).

// ============================================================================
// Navigasi tampilan (view) + tumpukan kembali.
// ============================================================================

/// Ganti tampilan (UI + cermin di state) + label jumlah yang sesuai.
fn set_view(ui: &AppWindow, st: &mut AppState, view: &str) {
    st.view = view.to_string();
    ui.set_view(view.into());
    // Navigasi selalu mulai dari atas (seperti website); posisi scroll
    // halaman sebelumnya tidak terbawa.
    ui.invoke_scroll_to_top();
    let label = match view {
        "home" => {
            if st.shown_items.is_empty() {
                "Nonton short drama, drakor & film subtitle Indonesia".to_string()
            } else {
                count_label(st)
            }
        }
        "viral" => {
            let avail = st.viral_items.iter().filter(|v| v.has_nextplay).count();
            format!(
                "{} judul di chart • {} tersedia di NextPlay",
                st.viral_items.len(),
                avail
            )
        }
        "genre" => "Pilih genre untuk menjelajahi katalog".to_string(),
        "provider" => format!("{} provider", st.providers.len()),
        "history" => format!("{} judul dalam riwayat", st.history.len()),
        "detail" | "watch" => String::new(),
        _ => count_label(st),
    };
    ui.set_count_label(label.into());
}

/// Dorong tujuan saat ini ke tumpukan kembali sebelum pindah halaman.
fn push_back_current(ui: &AppWindow, st: &mut AppState) {
    let target = match st.view.as_str() {
        "home" => BackTarget::Home,
        "detail" => {
            let id = ui.get_selected_item().id;
            BackTarget::Detail(id)
        }
        "watch" => {
            let id = ui.get_selected_item().id;
            BackTarget::Detail(id)
        }
        _ => BackTarget::List(st.current_category.clone()),
    };
    // Jangan menumpuk tujuan yang sama dua kali berturut-turut.
    let duplicate = match (&target, st.back_stack.last()) {
        (BackTarget::Home, Some(BackTarget::Home)) => true,
        (BackTarget::List(a), Some(BackTarget::List(b))) => a == b,
        (BackTarget::Detail(a), Some(BackTarget::Detail(b))) => a == b,
        _ => false,
    };
    if !duplicate {
        st.back_stack.push(target);
    }
}


// ============================================================================
// Redesign — pengambilan data halaman (home, viral, provider, detail, tonton).
// ============================================================================

/// GET JSON umum (memakai X-API-Key; menolak success=false).
fn fetch_json(client: &reqwest::blocking::Client, key: &str, path: &str) -> Result<Value, String> {
    let resp = client
        .get(format!("{API_BASE}{path}"))
        .header("X-API-Key", key)
        .send()
        .map_err(|e| format!("jaringan: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("API HTTP {status}"));
    }
    let body: Value = resp.json().map_err(|e| format!("respons tak dikenal: {e}"))?;
    if body.get("success").and_then(|v| v.as_bool()) == Some(false) {
        return Err("API menolak permintaan".to_string());
    }
    Ok(body)
}

/// Detail satu judul (drama/drakor/film) — respons berupa objek langsung
/// (bukan dibungkus "data"; bila dibungkus, dibuka).
fn fetch_detail_json(
    client: &reqwest::blocking::Client,
    key: &str,
    item: &MediaItem,
) -> Result<Value, String> {
    let path = match item.category.as_str() {
        "Drama Series" => format!("/api/drakor/{}", item.slug),
        "Movie" => format!("/api/films/{}", item.slug),
        _ => format!("/api/dramas/{}", item.slug),
    };
    let body = fetch_json(client, key, &path)?;
    if let Some(data) = body.get("data") {
        if data.is_object() {
            return Ok(data.clone());
        }
    }
    Ok(body)
}

/// Satu slide hero dari item API (list/detail) — dilewati bila
/// total_episodes <= 0 (spec §1.2).
fn hero_slide_from_item(v: &Value, badge: &str, color: Color) -> Option<HeroSlideData> {
    let total = v.get("total_episodes").and_then(|n| n.as_i64()).unwrap_or(0);
    if total <= 0 {
        return None;
    }
    let title = v.get("title").and_then(|s| s.as_str()).unwrap_or("");
    if title.is_empty() {
        return None;
    }
    let slug = v
        .get("slug")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let views = v.get("view_count").and_then(|n| n.as_i64()).unwrap_or(0);
    let maturity = v
        .get("maturity_rating")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let provider = v
        .get("provider")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_uppercase();
    Some(HeroSlideData {
        slug,
        title: title.to_string(),
        synopsis: v
            .get("description")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string(),
        badge: badge.to_string(),
        badge_color: color,
        episodes_text: format!("{total} Episode"),
        rating: rating_string(v),
        views_text: format_views(views),
        provider,
        maturity,
        banner_url: banner_url_for(v),
    })
}

/// Hero beranda — fallback otomatis viral -> trending -> populer
/// (keputusan user #3; maks 6 slide, dedup per slug, spec §1.2).
/// Slide hero beranda (maks 6). Data mentah diambil SEKALI oleh
/// pemanggil (`spawn_home`) dan dipakai bersama untuk hero + rail —
/// sebelumnya fungsi ini mengambil ulang /api/viral-trending,
/// /api/trending?limit=30, dan /api/dramas?sort=popular&per_page=30
/// padahal `spawn_home` mengambil ketiganya lagi untuk rail (3 request
/// ganda per buka aplikasi). Bila suatu sumber gagal diambil pemanggil
/// (irisan kosong), langkah itu dilewati seperti sebelumnya.
fn fetch_hero_slides(
    client: &reqwest::blocking::Client,
    key: &str,
    viral_chart: &[ViralItemData],
    trending_raw: &[Value],
    popular_raw: &[Value],
) -> Vec<HeroSlideData> {
    let mut out: Vec<HeroSlideData> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    // 1. Chart viral (judul yang ada di NextPlay; perlu resolve detail
    //    untuk banner_local).
    for v in viral_chart {
        if out.len() >= 6 {
            break;
        }
        if !v.has_nextplay || v.slug.is_empty() || seen.contains(&v.slug) {
            continue;
        }
        if let Ok(d) = fetch_json(client, key, &format!("/api/dramas/{}", v.slug)) {
            let detail = if let Some(data) = d.get("data") {
                data.clone()
            } else {
                d
            };
            if let Some(s) = hero_slide_from_item(
                &detail,
                "Viral",
                Color::from_rgb_u8(0x8B, 0x5C, 0xF6),
            ) {
                seen.insert(v.slug.clone());
                out.push(s);
            }
        }
    }
    // 2. Lagi Naik Daun (item list sudah membawa semua field).
    if out.len() < 6 {
        for v in trending_raw {
            if out.len() >= 6 {
                break;
            }
            let slug = v.get("slug").and_then(|s| s.as_str()).unwrap_or("");
            if slug.is_empty() || seen.contains(slug) {
                continue;
            }
            if let Some(s) = hero_slide_from_item(
                v,
                "Sedang Naik Daun",
                Color::from_rgb_u8(0xF9, 0x73, 0x16),
            ) {
                seen.insert(slug.to_string());
                out.push(s);
            }
        }
    }
    // 3. Paling Populer.
    if out.len() < 6 {
        for v in popular_raw {
            if out.len() >= 6 {
                break;
            }
            let slug = v.get("slug").and_then(|s| s.as_str()).unwrap_or("");
            if slug.is_empty() || seen.contains(slug) {
                continue;
            }
            if let Some(s) = hero_slide_from_item(
                v,
                "Paling Populer",
                Color::from_rgb_u8(0xF4, 0x3F, 0x5E),
            ) {
                seen.insert(slug.to_string());
                out.push(s);
            }
        }
    }
    out
}

/// Chart viral (/api/viral-trending) — 20 baris.
fn fetch_viral_chart(
    client: &reqwest::blocking::Client,
    key: &str,
) -> Result<Vec<ViralItemData>, String> {
    let body = fetch_json(client, key, "/api/viral-trending")?;
    let data = body.get("data").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    Ok(data
        .iter()
        .filter_map(|v| {
            let title_id = v.get("title_id").and_then(|s| s.as_str()).unwrap_or("");
            let title_en = v.get("title_en").and_then(|s| s.as_str()).unwrap_or("");
            let title = if !title_id.is_empty() { title_id } else { title_en };
            if title.is_empty() {
                return None;
            }
            Some(ViralItemData {
                rank: v.get("rank").and_then(|n| n.as_i64()).unwrap_or(0) as i32,
                title: title.to_string(),
                provider: v
                    .get("provider")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
                views_text: v
                    .get("views_text")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
                episodes: v.get("episodes").and_then(|n| n.as_i64()).unwrap_or(0) as i32,
                has_nextplay: v
                    .get("has_nextplay")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false),
                slug: v
                    .get("nextplay_slug")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
                cover_url: cover_url_for(v),
            })
        })
        .collect())
}

/// Daftar provider (/api/providers).
fn fetch_providers(
    client: &reqwest::blocking::Client,
    key: &str,
) -> Result<Vec<ProviderData>, String> {
    let body = fetch_json(client, key, "/api/providers")?;
    let data = body.get("data").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let mut out: Vec<ProviderData> = data
        .iter()
        .filter_map(|v| {
            let name = v.get("name").and_then(|s| s.as_str()).unwrap_or("");
            if name.is_empty() {
                return None;
            }
            Some(ProviderData {
                slug: v.get("slug").and_then(|s| s.as_str()).unwrap_or("").to_string(),
                name: name.to_string(),
                count: v.get("drama_count").and_then(|n| n.as_i64()).unwrap_or(0),
            })
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
    Ok(out)
}

/// Judul terkait: populer di kategori yang sama, tanpa judul ini (maks 6).
fn fetch_related(
    client: &reqwest::blocking::Client,
    key: &str,
    item: &MediaItem,
    favorites: &HashSet<i32>,
) -> Vec<MediaItem> {
    // Film: 12 rekomendasi agar panah geser mockup punya halaman kedua
    // (6 pertama + 6 berikut); drama/drakor tetap 6 (RailSection).
    let (path, limit) = match item.category.as_str() {
        "Drama Series" => ("/api/drakor?sort=popular&per_page=7", 6),
        "Movie" => ("/api/films?sort=popular&per_page=13", 12),
        _ => ("/api/dramas?sort=popular&per_page=7", 6),
    };
    let Ok((raw, _, _)) = fetch_list(client, key, path) else {
        return Vec::new();
    };
    raw.iter()
        .filter_map(|v| item_from_json(v, favorites))
        .filter(|m| m.id != item.id)
        .take(limit)
        .collect()
}

/// Detail film dari omdb_data (spec §2.3). "N/A" / kosong -> "".
fn film_detail_from_json(v: &Value) -> FilmDetail {
    let om = v.get("omdb_data").cloned().unwrap_or(Value::Null);
    let s = |k: &str| -> SharedString {
        let val = om.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        if val.is_empty() || val == "N/A" {
            SharedString::new()
        } else {
            val.into()
        }
    };
    let (mut rt, mut mc) = (String::new(), String::new());
    if let Some(ratings) = om.get("Ratings").and_then(|r| r.as_array()) {
        for r in ratings {
            let src = r.get("Source").and_then(|x| x.as_str()).unwrap_or("");
            let val = r.get("Value").and_then(|x| x.as_str()).unwrap_or("");
            if src == "Rotten Tomatoes" {
                rt = val.to_string();
            } else if src == "Metacritic" {
                mc = val.split('/').next().unwrap_or(val).to_string();
            }
        }
    }
    let views = v.get("view_count").and_then(|x| x.as_i64()).unwrap_or(0);
    FilmDetail {
        year: s("Year"),
        duration: s("Runtime"),
        imdb_rating: s("imdbRating"),
        imdb_votes: s("imdbVotes"),
        views_text: format_views(views).into(),
        director: s("Director"),
        actors: s("Actors"),
        writer: s("Writer"),
        released: s("Released"),
        country: s("Country"),
        language: s("Language"),
        rated: s("Rated"),
        awards: s("Awards"),
        boxoffice: s("BoxOffice"),
        production: s("Production"),
        trailer_id: s("youtube_trailer_id"),
        trailer_url: s("youtube_trailer_url"),
        rt_value: rt.into(),
        mc_value: mc.into(),
    }
}

/// String array dari JSON (tags / genres).
fn string_list(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.as_str().map(|x| x.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// Model Slint EpisodeItem dari daftar akses episode.
fn episode_items_ui(list: &[EpisodeAccess]) -> Vec<EpisodeItem> {
    list.iter()
        .map(|e| EpisodeItem {
            number: e.number,
            title: if e.title.is_empty() {
                format!("Episode {}", e.number).into()
            } else {
                e.title.clone().into()
            },
            locked: e.locked,
            available: e.stream.is_some(),
        })
        .collect()
}


// ============================================================================
// Redesign — pemuatan halaman + navigasi.
// ============================================================================

/// Samakan sebuah model [MediaItem] (dipakai rail + terkait).
fn set_items_model(
    model: ModelRc<MediaItem>,
    setter: impl FnOnce(ModelRc<MediaItem>),
    items: &[MediaItem],
) {
    if let Some(vm) = model.as_any().downcast_ref::<VecModel<MediaItem>>() {
        vm.set_vec(items.to_vec());
    } else {
        setter(ModelRc::new(VecModel::from(items.to_vec())));
    }
}

/// Samakan model chart viral + covers-nya.
fn set_viral_ui(ui: &AppWindow, st: &mut AppState, cover_queue: &Arc<CoverQueue>) {
    let viral_ui: Vec<ViralItem> = st
        .viral_items
        .iter()
        .map(|v| ViralItem {
            rank: v.rank,
            title: v.title.clone().into(),
            provider: v.provider.clone().into(),
            views_text: v.views_text.clone().into(),
            episodes: v.episodes,
            has_nextplay: v.has_nextplay,
            slug: v.slug.clone().into(),
            cover_url: v.cover_url.clone().into(),
        })
        .collect();
    ui.set_viral_items(ModelRc::new(VecModel::from(viral_ui)));
    let covers: Vec<slint::Image> = COVER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        st.viral_items
            .iter()
            .map(|v| cache.get(&v.cover_url).unwrap_or_default())
            .collect()
    });
    ui.set_viral_covers(ModelRc::new(VecModel::from(covers)));
    let urls: Vec<String> = st.viral_items.iter().map(|v| v.cover_url.clone()).collect();
    for url in urls {
        enqueue_cover_url(cover_queue, st, 0, &url);
    }
}

/// Samakan model provider.
fn set_providers_ui(ui: &AppWindow, st: &AppState) {
    let items: Vec<ProviderItem> = st
        .providers
        .iter()
        .map(|p| ProviderItem {
            slug: p.slug.clone().into(),
            name: p.name.clone().into(),
            count: p.count as i32,
        })
        .collect();
    ui.set_providers(ModelRc::new(VecModel::from(items)));
}

/// Muat beranda: grid gabungan (mekanisme daftar) + hero/rail/viral.
/// Dipanggil sekali; kunjungan berikutnya memakai cache (home_loaded).
fn spawn_home(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
    banner_queue: Arc<BannerQueue>,
) {
    {
        let mut st = state.lock().unwrap();
        if let Some(ui) = ui_weak.upgrade() {
            set_view(&ui, &mut st, "home");
        }
    }
    // (a) Grid gabungan "Semua Koleksi" (halaman 1, 16+16+16).
    spawn_fetch(
        ui_weak.clone(),
        Arc::clone(&state),
        Arc::clone(&cover_queue),
        "Semua".into(),
        "".into(),
        1,
        "".into(),
        "".into(),
        "".into(),
    );
    // (b) Hero + rail + chart viral di thread latar.
    let api_key = state.lock().unwrap().api_key.clone();
    let ui_weak2 = ui_weak.clone();
    let state2 = Arc::clone(&state);
    let cover_queue2 = Arc::clone(&cover_queue);
    let banner_queue2 = Arc::clone(&banner_queue);
    std::thread::spawn(move || {
        let Ok(key) = api_key.ok_or_else(|| "kunci tidak ditemukan".to_string()) else {
            return;
        };
        let client = api_client();
        let favorites = state2.lock().unwrap().favorites.clone();
        // Tiap endpoint diambil SEKALI lalu dipakai bersama hero + rail
        // (sebelumnya /api/viral-trending, /api/trending, dan
        // /api/dramas?sort=popular diambil 2× — hemat ~3 request per
        // buka aplikasi). Limit yang lebih besar dipakai karena 12 item
        // pertama dari limit=30 sama dengan 12 item dari limit=12
        // (urutan API deterministik; limit hanya memotong).
        let viral_chart = fetch_viral_chart(&client, &key).unwrap_or_default();
        let trending_raw: Vec<Value> = fetch_list(&client, &key, "/api/trending?limit=30")
            .map(|(raw, _, _)| raw)
            .unwrap_or_default();
        let popular_raw: Vec<Value> =
            fetch_list(&client, &key, "/api/dramas?sort=popular&per_page=30")
                .map(|(raw, _, _)| raw)
                .unwrap_or_default();
        let slides = fetch_hero_slides(&client, &key, &viral_chart, &trending_raw, &popular_raw);
        let to_items = |res: Result<(Vec<Value>, i64, i64), String>| -> Vec<MediaItem> {
            res.map(|(raw, _, _)| {
                raw.iter()
                    .filter_map(|v| item_from_json(v, &favorites))
                    .collect()
            })
            .unwrap_or_default()
        };
        let trending: Vec<MediaItem> = trending_raw
            .iter()
            .take(12)
            .filter_map(|v| item_from_json(v, &favorites))
            .collect();
        let popular: Vec<MediaItem> = popular_raw
            .iter()
            .take(10)
            .filter_map(|v| item_from_json(v, &favorites))
            .collect();
        let films = to_items(fetch_list(
            &client,
            &key,
            "/api/films?sort=popular&per_page=10",
        ));
        let drakor = to_items(fetch_list(
            &client,
            &key,
            "/api/drakor?sort=popular&per_page=10",
        ));
        let latest = to_items(fetch_list(
            &client,
            &key,
            "/api/dramas?sort=latest&per_page=24",
        ));
        let viral = viral_chart;
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak2.upgrade() {
                let mut st = state2.lock().unwrap();
                st.home_loaded = true;
                st.hero_slides = slides.clone();
                st.trending_rail = trending.clone();
                st.popular_rail = popular.clone();
                st.film_rail = films.clone();
                st.drakor_rail = drakor.clone();
                st.latest_rail = latest.clone();
                st.viral_items = viral.clone();
                upsert_all(&mut st, &trending);
                upsert_all(&mut st, &popular);
                upsert_all(&mut st, &films);
                upsert_all(&mut st, &drakor);
                upsert_all(&mut st, &latest);
                // Model hero
                let hero_ui: Vec<HeroSlide> = slides
                    .iter()
                    .map(|s| HeroSlide {
                        slug: s.slug.clone().into(),
                        title: s.title.clone().into(),
                        synopsis: s.synopsis.clone().into(),
                        badge: s.badge.clone().into(),
                        badge_color: s.badge_color,
                        episodes_text: s.episodes_text.clone().into(),
                        rating: s.rating.clone().into(),
                        views_text: s.views_text.clone().into(),
                        provider: s.provider.clone().into(),
                        maturity: s.maturity.clone().into(),
                    })
                    .collect();
                ui.set_hero_slides(ModelRc::new(VecModel::from(hero_ui)));
                ui.set_hero_banners(ModelRc::new(VecModel::from(vec![
                    slint::Image::default();
                    slides.len()
                ])));
                ui.set_hero_index(0);
                enqueue_banners(&banner_queue2, &slides);
                // Model rail
                set_items_model(ui.get_trending_rail_items(), |m| {
                    ui.set_trending_rail_items(m)
                }, &trending);
                set_covers_model(ui.get_trending_rail_covers(), |m| {
                    ui.set_trending_rail_covers(m)
                }, &trending);
                set_items_model(ui.get_popular_rail_items(), |m| {
                    ui.set_popular_rail_items(m)
                }, &popular);
                set_covers_model(ui.get_popular_rail_covers(), |m| {
                    ui.set_popular_rail_covers(m)
                }, &popular);
                set_items_model(ui.get_film_rail_items(), |m| ui.set_film_rail_items(m), &films);
                set_covers_model(ui.get_film_rail_covers(), |m| {
                    ui.set_film_rail_covers(m)
                }, &films);
                set_items_model(ui.get_drakor_rail_items(), |m| {
                    ui.set_drakor_rail_items(m)
                }, &drakor);
                set_covers_model(ui.get_drakor_rail_covers(), |m| {
                    ui.set_drakor_rail_covers(m)
                }, &drakor);
                set_items_model(ui.get_latest_items(), |m| ui.set_latest_items(m), &latest);
                set_covers_model(ui.get_latest_covers(), |m| ui.set_latest_covers(m), &latest);
                // Model viral
                set_viral_ui(&ui, &mut st, &cover_queue2);
                // Enqueue cover semua rail
                for items in [&trending, &popular, &films, &drakor, &latest] {
                    let shown = items.clone();
                    enqueue_covers(&cover_queue2, &mut st, &shown);
                }
                if st.view == "home" {
                    ui.set_count_label(count_label(&st).into());
                }
                refresh_history_ui(&ui, &mut st, &cover_queue2);
            }
        });
    });
}

/// Tampilkan beranda (muat bila belum pernah).
fn show_home(
    ui: &AppWindow,
    state: &Arc<Mutex<AppState>>,
    cover_queue: &Arc<CoverQueue>,
    banner_queue: &Arc<BannerQueue>,
    ui_weak: slint::Weak<AppWindow>,
) {
    let loaded = state.lock().unwrap().home_loaded;
    if loaded {
        // Bila daftar aktif bukan grid gabungan beranda (mis. setelah
        // mengunjungi kategori), muat ulang grid gabungan agar beranda
        // tidak menampilkan daftar kategori terakhir (model `items` dipakai
        // bersama oleh beranda dan halaman daftar).
        let need_refetch = {
            let st = state.lock().unwrap();
            st.current_category != "Semua" || !st.current_query.is_empty()
        };
        if need_refetch {
            let mut st = state.lock().unwrap();
            set_view(ui, &mut st, "home");
            refresh_history_ui(ui, &mut st, cover_queue);
            drop(st);
            spawn_fetch(
                ui_weak,
                Arc::clone(state),
                Arc::clone(cover_queue),
                "Semua".into(),
                "".into(),
                1,
                "".into(),
                "".into(),
                "".into(),
            );
        } else {
            let mut st = state.lock().unwrap();
            set_view(ui, &mut st, "home");
            refresh_history_ui(ui, &mut st, cover_queue);
        }
    } else {
        spawn_home(
            ui_weak,
            Arc::clone(state),
            Arc::clone(cover_queue),
            Arc::clone(banner_queue),
        );
    }
}

/// Tampilkan chart viral (muat bila belum ada).
fn spawn_viral(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
) {
    {
        let mut st = state.lock().unwrap();
        if let Some(ui) = ui_weak.upgrade() {
            set_view(&ui, &mut st, "viral");
            if !st.viral_items.is_empty() {
                set_viral_ui(&ui, &mut st, &cover_queue);
                return;
            }
        }
    }
    let api_key = state.lock().unwrap().api_key.clone();
    std::thread::spawn(move || {
        let Some(key) = api_key else {
            return;
        };
        let client = api_client();
        if let Ok(viral) = fetch_viral_chart(&client, &key) {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    let mut st = state.lock().unwrap();
                    st.viral_items = viral;
                    set_viral_ui(&ui, &mut st, &cover_queue);
                    if st.view == "viral" {
                        set_view(&ui, &mut st, "viral");
                    }
                }
            });
        }
    });
}

/// Tampilkan daftar provider (muat bila belum ada).
fn spawn_providers(ui_weak: slint::Weak<AppWindow>, state: Arc<Mutex<AppState>>) {
    {
        let mut st = state.lock().unwrap();
        if let Some(ui) = ui_weak.upgrade() {
            set_view(&ui, &mut st, "provider");
            if !st.providers.is_empty() {
                set_providers_ui(&ui, &st);
                return;
            }
        }
    }
    let api_key = state.lock().unwrap().api_key.clone();
    std::thread::spawn(move || {
        let Some(key) = api_key else {
            return;
        };
        let client = api_client();
        if let Ok(providers) = fetch_providers(&client, &key) {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    let mut st = state.lock().unwrap();
                    st.providers = providers;
                    set_providers_ui(&ui, &st);
                    if st.view == "provider" {
                        set_view(&ui, &mut st, "provider");
                    }
                }
            });
        }
    });
}

/// Tampilkan halaman genre (data sudah ada dari spawn_genre_lists).
fn show_genre(ui: &AppWindow, state: &Arc<Mutex<AppState>>) {
    let mut st = state.lock().unwrap();
    set_view(ui, &mut st, "genre");
    let drama: Vec<SharedString> = st.genre_lists[0]
        .iter()
        .map(|o| SharedString::from(o.display.as_str()))
        .collect();
    let drakor: Vec<SharedString> = st.genre_lists[1]
        .iter()
        .map(|o| SharedString::from(o.display.as_str()))
        .collect();
    let film: Vec<SharedString> = st.genre_lists[2]
        .iter()
        .map(|o| SharedString::from(o.display.as_str()))
        .collect();
    ui.set_genre_drama(ModelRc::new(VecModel::from(drama)));
    ui.set_genre_drakor(ModelRc::new(VecModel::from(drakor)));
    ui.set_genre_film(ModelRc::new(VecModel::from(film)));
}

/// Tampilkan halaman riwayat (model disegarkan dari state).
fn show_history(ui: &AppWindow, state: &Arc<Mutex<AppState>>, cover_queue: &Arc<CoverQueue>) {
    let mut st = state.lock().unwrap();
    set_view(ui, &mut st, "history");
    refresh_history_ui(ui, &mut st, cover_queue);
}

/// Nilai query genre untuk label tampilan ATAU slug yang diteruskan
/// (chip detail memakai slug; chip halaman genre memakai label).
fn resolve_genre_value(st: &AppState, category: &str, s: &str) -> String {
    let v = genre_value(st, category, s);
    if !v.is_empty() {
        return v;
    }
    let lists: Vec<&Vec<GenreOpt>> = if category == "Semua" {
        st.genre_lists.iter().collect()
    } else {
        vec![&st.genre_lists[cat_index(category)]]
    };
    for list in lists {
        if list.iter().any(|o| o.value == s) {
            return s.to_string();
        }
    }
    String::new()
}

/// Parameter daftar untuk 8 koleksi statis beranda (spec §1.3 #2):
/// (kategori, genre, sort, query).
fn collection_params(index: i32) -> (&'static str, &'static str, &'static str, &'static str) {
    match index {
        0 => ("Short Drama", "", "", "balas dendam"),
        1 => ("Short Drama", "fantasi", "popular", ""),
        2 => ("Short Drama", "romansa", "popular", ""),
        3 => ("Short Drama", "", "popular", ""),
        4 => ("Drama Series", "", "popular", ""),
        5 => ("Drama Series", "", "popular", ""),
        6 => ("Movie", "", "popular", ""),
        7 => ("Movie", "", "rating", ""),
        _ => ("Short Drama", "", "", ""),
    }
}

/// Terapkan parameter daftar (dipakai koleksi + chip genre + provider):
/// ganti kategori, genre, sort, query lalu muat halaman 1.
fn apply_list_params(
    ui: &AppWindow,
    state: &Arc<Mutex<AppState>>,
    cover_queue: &Arc<CoverQueue>,
    ui_weak: slint::Weak<AppWindow>,
    category: &str,
    query: &str,
    genre_value: &str,
    sort_value: &str,
    provider: &str,
) {
    let genre_display = {
        let mut st = state.lock().unwrap();
        st.current_category = category.to_string();
        st.current_query = query.to_string();
        st.current_genre = genre_value.to_string();
        st.current_sort = sort_value.to_string();
        st.current_provider = provider.to_string();
        let gd = if genre_value.is_empty() {
            "Semua Genre".to_string()
        } else {
            st.genre_lists[cat_index(category)]
                .iter()
                .find(|o| o.value == genre_value)
                .map(|o| o.display.clone())
                .unwrap_or_else(|| "Semua Genre".to_string())
        };
        let displays = genre_displays(&st, category);
        set_genre_options_ui(ui, displays);
        gd
    };
    let sort_display = match sort_value {
        "latest" => "Terbaru",
        "popular" => "Populer",
        "title" => "Judul A–Z",
        "rating" => "Rating",
        _ => "Standar",
    };
    ui.set_active_category(category.into());
    ui.set_selected_genre(genre_display.into());
    ui.set_selected_sort(sort_display.into());
    {
        let mut st = state.lock().unwrap();
        set_view(ui, &mut st, "list");
    }
    spawn_fetch(
        ui_weak,
        Arc::clone(state),
        Arc::clone(cover_queue),
        category.to_string(),
        query.to_string(),
        1,
        genre_value.to_string(),
        sort_value.to_string(),
        provider.to_string(),
    );
}

/// Buka halaman detail (dorong halaman saat ini ke tumpukan kembali
/// bila `push`).
fn open_detail(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
    item_id: i32,
    push: bool,
) {
    // Pindah halaman: pemutar lama (tonton/detail film) harus berhenti.
    stop_playback(&state, &ui_weak);
    let item = match state
        .lock()
        .unwrap()
        .all_items
        .iter()
        .find(|x| x.id == item_id)
        .cloned()
    {
        Some(i) => i,
        None => return,
    };
    let Some(ui) = ui_weak.upgrade() else {
        return;
    };
    {
        let mut st = state.lock().unwrap();
        if push {
            push_back_current(&ui, &mut st);
        }
    }
    let cover = COVER_CACHE.with(|c| {
        c.borrow_mut()
            .get(item.cover_url.as_str())
            .unwrap_or_default()
    });
    ui.set_selected_item(item.clone());
    ui.set_selected_cover(cover);
    // Backdrop hero film: dari cache bila sudah pernah diunduh, selain
    // itu antrekan unduhan (hero memakai fallback cover sampai tiba).
    let backdrop = COVER_CACHE.with(|c| {
        c.borrow_mut()
            .get(item.backdrop_url.as_str())
            .unwrap_or_default()
    });
    ui.set_selected_backdrop(backdrop);
    if item.category == "Movie" && !item.backdrop_url.is_empty() {
        let mut st = state.lock().unwrap();
        enqueue_cover_url(&cover_queue, &mut st, item.id, item.backdrop_url.as_str());
    }
    ui.set_active_episode(1);
    ui.set_selected_can_play_in_app(false);
    ui.set_show_player(false);
    ui.set_watch_locked(false);
    ui.set_detail_resume_text("".into());
    ui.set_film_hero_locked(false);
    ui.set_synopsis_expanded(false);
    ui.set_show_notifications(false);
    ui.set_show_settings(false);
    ui.set_toast_text("".into());
    ui.set_detail_loading(true);
    ui.set_detail_episodes(ModelRc::new(VecModel::from(Vec::<EpisodeItem>::new())));
    ui.set_related_items(ModelRc::new(VecModel::from(Vec::<MediaItem>::new())));
    ui.set_related_covers(ModelRc::new(VecModel::from(Vec::<slint::Image>::new())));
    let kind = match item.category.as_str() {
        "Movie" => "film",
        "Drama Series" => "drakor",
        _ => "drama",
    };
    ui.set_detail_kind(kind.into());
    {
        let mut st = state.lock().unwrap();
        set_view(&ui, &mut st, "detail");
    }
    spawn_detail(ui_weak, state, cover_queue, item_id);
}

/// Muat isi halaman detail di latar (detail JSON + episode + terkait).
fn spawn_detail(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
    item_id: i32,
) {
    let api_key = state.lock().unwrap().api_key.clone();
    std::thread::spawn(move || {
        let Some(key) = api_key else {
            return;
        };
        let item = match state
            .lock()
            .unwrap()
            .all_items
            .iter()
            .find(|x| x.id == item_id)
            .cloned()
        {
            Some(i) => i,
            None => return,
        };
        let client = api_client();
        let favorites = state.lock().unwrap().favorites.clone();
        let detail = fetch_detail_json(&client, &key, &item).ok();
        let (list, with_bearer) =
            resolve_episode_access(&state, &ui_weak, &client, &key, &item, 1)
                .unwrap_or_default();
        state
            .lock()
            .unwrap()
            .episode_access
            .insert(item_id, (Instant::now(), list.clone(), with_bearer));
        let related = fetch_related(&client, &key, &item, &favorites);
        // Resume: entri riwayat terbaru untuk judul ini (episode mana pun).
        let resume = {
            let st = state.lock().unwrap();
            st.history.iter().find(|e| e.item_id == item_id).cloned()
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                {
                    let st = state.lock().unwrap();
                    if st.view != "detail" || ui.get_selected_item().id != item_id {
                        return;
                    }
                }
                let mut st = state.lock().unwrap();
                // Segarkan selected-item dari detail JSON (deskripsi lengkap).
                if let Some(d) = &detail {
                    if let Some(mut fresh) = item_from_json(d, &st.favorites) {
                        fresh.is_favorite = item.is_favorite;
                        upsert_all(&mut st, std::slice::from_ref(&fresh));
                        if let Some(shown) =
                            st.shown_items.iter_mut().find(|x| x.id == item_id)
                        {
                            *shown = fresh.clone();
                        }
                        let fresh_backdrop = fresh.backdrop_url.to_string();
                        ui.set_selected_item(fresh);
                        if item.category == "Movie" && !fresh_backdrop.is_empty() {
                            let cached = COVER_CACHE.with(|c| {
                                c.borrow_mut().get(&fresh_backdrop).unwrap_or_default()
                            });
                            if cached.size().width > 0 {
                                ui.set_selected_backdrop(cached);
                            } else {
                                enqueue_cover_url(
                                    &cover_queue,
                                    &mut st,
                                    item_id,
                                    &fresh_backdrop,
                                );
                            }
                        }
                    }
                    let genres = string_list(d, "genres");
                    let tags = string_list(d, "tags");
                    ui.set_detail_genres(ModelRc::new(VecModel::from(
                        genres
                            .iter()
                            .map(|s| SharedString::from(s.as_str()))
                            .collect::<Vec<_>>(),
                    )));
                    ui.set_detail_tags(ModelRc::new(VecModel::from(
                        tags.iter()
                            .map(|s| SharedString::from(s.as_str()))
                            .collect::<Vec<_>>(),
                    )));
                    // Kartu Informasi Film (mockup): genre digabung ", ".
                    ui.set_film_genre_text(genres.join(", ").into());
                    let title = d
                        .get("title")
                        .and_then(|s| s.as_str())
                        .unwrap_or(item.title.as_str())
                        .to_string();
                    let slug = d
                        .get("slug")
                        .and_then(|s| s.as_str())
                        .unwrap_or(item.slug.as_str())
                        .to_string();
                    if item.category == "Short Drama" {
                        ui.set_detail_year("".into());
                    } else {
                        ui.set_detail_year(year_from_title_or_slug(&title, &slug).into());
                    }
                    let views = d.get("view_count").and_then(|n| n.as_i64()).unwrap_or(0);
                    ui.set_detail_views_text(format_views(views).into());
                    let updated = d.get("updated_at").and_then(|s| s.as_str()).unwrap_or("");
                    let upd = format_updated(updated);
                    ui.set_detail_updated_text(
                        if upd.is_empty() {
                            String::new()
                        } else {
                            format!("Diperbarui {upd}")
                        }
                        .into(),
                    );
                    if item.category == "Movie" {
                        ui.set_film_detail(film_detail_from_json(d));
                    } else if item.category == "Drama Series" {
                        ui.set_detail_country(country_from_tags(&tags).into());
                    }
                }
                let available = list.iter().filter(|e| e.stream.is_some() || e.locked).count();
                ui.set_detail_available_text(format!("{available} video siap diputar").into());
                ui.set_detail_episodes(ModelRc::new(VecModel::from(episode_items_ui(&list))));
                if !related.is_empty() {
                    st.related = related.clone();
                    set_items_model(ui.get_related_items(), |m| ui.set_related_items(m), &related);
                    set_covers_model(ui.get_related_covers(), |m| {
                        ui.set_related_covers(m)
                    }, &related);
                    let shown = related.clone();
                    enqueue_covers(&cover_queue, &mut st, &shown);
                }
                if let Some(h) = &resume {
                    if h.position > 10.0 && h.duration > 0.0 && h.position < h.duration - 10.0 {
                        ui.set_detail_resume_text(
                            format!(
                                "Lanjutkan Episode {} dari {}",
                                h.episode,
                                mpv::format_time(h.position)
                            )
                            .into(),
                        );
                        ui.set_detail_resume_episode(h.episode);
                        ui.set_detail_resume_position(h.position as f32);
                    }
                }
                let can_play = list
                    .iter()
                    .find(|e| e.number == 1)
                    .and_then(|e| e.stream.clone())
                    .is_some();
                ui.set_selected_can_play_in_app(can_play);
                // Sinopsis singkat hero (mockup, max-w-xl) dari sinopsis akhir.
                let syn = ui.get_selected_item().synopsis.to_string();
                ui.set_detail_synopsis_short(short_synopsis(&syn).into());
                ui.set_detail_loading(false);
            }
        });
    });
}

/// Buka halaman tonton (drama/drakor) untuk episode tertentu.
fn open_watch(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
    item_id: i32,
    episode: i32,
    start_pos: f64,
) {
    // Pindah halaman tonton: hentikan pemutar lama dulu (spawn_watch /
    // request_play akan memulai yang baru bila episode terbuka).
    stop_playback(&state, &ui_weak);
    let item = match state
        .lock()
        .unwrap()
        .all_items
        .iter()
        .find(|x| x.id == item_id)
        .cloned()
    {
        Some(i) => i,
        None => return,
    };
    let Some(ui) = ui_weak.upgrade() else {
        return;
    };
    // WAJIB: spawn_watch mengabaikan hasil latar bila selected_item
    // bukan judul ini (penjaga di invoke_from_event_loop). Tanpa ini,
    // jalur hero "Tonton Sekarang" / hasil pencarian yang langsung
    // memanggil open_watch akan membeku: daftar episode kosong, info
    // kosong, placeholder "Putar Episode N" tidak pernah memutar
    // (bug ditemukan QA 2026-12-06 — open_detail sudah melakukannya).
    ui.set_selected_item(item.clone());
    ui.set_detail_episodes(ModelRc::new(VecModel::from(Vec::<EpisodeItem>::new())));
    {
        let mut st = state.lock().unwrap();
        push_back_current(&ui, &mut st);
    }
    let kind = match item.category.as_str() {
        "Movie" => "film",
        "Drama Series" => "drakor",
        _ => "drama",
    };
    ui.set_detail_kind(kind.into());
    ui.set_active_episode(episode);
    ui.set_show_player(false);
    ui.set_watch_locked(false);
    ui.set_watch_resume_text("".into());
    ui.set_autoplay_countdown(0);
    {
        let mut st = state.lock().unwrap();
        set_view(&ui, &mut st, "watch");
    }
    spawn_watch(ui_weak, state, cover_queue, item_id, episode, start_pos);
}

/// Muat isi halaman tonton di latar, lalu putar atau tampilkan panel kunci.
fn spawn_watch(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
    item_id: i32,
    episode: i32,
    start_pos: f64,
) {
    let api_key = state.lock().unwrap().api_key.clone();
    std::thread::spawn(move || {
        let Some(key) = api_key else {
            return;
        };
        let item = match state
            .lock()
            .unwrap()
            .all_items
            .iter()
            .find(|x| x.id == item_id)
            .cloned()
        {
            Some(i) => i,
            None => return,
        };
        let client = api_client();
        let favorites = state.lock().unwrap().favorites.clone();
        let detail = fetch_detail_json(&client, &key, &item).ok();
        let (list, with_bearer, resolve_error) =
            match resolve_episode_access(&state, &ui_weak, &client, &key, &item, episode) {
                Ok((list, with_bearer)) => (list, with_bearer, None),
                Err(e) => (Vec::new(), false, Some(e)),
            };
        state
            .lock()
            .unwrap()
            .episode_access
            .insert(item_id, (Instant::now(), list.clone(), with_bearer));
        let ep = list.iter().find(|e| e.number == episode).cloned();
        let mut start = start_pos;
        let mut resume_text = String::new();
        if start <= 0.0 {
            if let Some(h) = history_entry_for(&state.lock().unwrap(), item_id, episode) {
                if h.position > 10.0 && h.duration > 0.0 && h.position < h.duration - 10.0 {
                    start = h.position;
                    resume_text = format!("Dilanjutkan dari {}", mpv::format_time(h.position));
                }
            }
        }
        let related = if item.category == "Short Drama" {
            fetch_related(&client, &key, &item, &favorites)
        } else {
            Vec::new()
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                {
                    let st = state.lock().unwrap();
                    if st.view != "watch"
                        || ui.get_selected_item().id != item_id
                        || ui.get_active_episode() != episode
                    {
                        return;
                    }
                }
                let mut st = state.lock().unwrap();
                if let Some(d) = &detail {
                    let genres = string_list(d, "genres");
                    let tags = string_list(d, "tags");
                    ui.set_detail_genres(ModelRc::new(VecModel::from(
                        genres
                            .iter()
                            .map(|s| SharedString::from(s.as_str()))
                            .collect::<Vec<_>>(),
                    )));
                    ui.set_detail_tags(ModelRc::new(VecModel::from(
                        tags.iter()
                            .map(|s| SharedString::from(s.as_str()))
                            .collect::<Vec<_>>(),
                    )));
                }
                ui.set_detail_episodes(ModelRc::new(VecModel::from(episode_items_ui(&list))));
                let title = ep
                    .as_ref()
                    .map(|e| {
                        if e.title.is_empty() {
                            format!("{} — Episode {}", item.title, episode)
                        } else {
                            e.title.clone()
                        }
                    })
                    .unwrap_or_else(|| format!("{} — Episode {}", item.title, episode));
                ui.set_watch_episode_title(title.into());
                let sub_count: usize = ep.as_ref().map(|e| e.subtitles.len()).unwrap_or(0);
                if sub_count > 0 {
                    ui.set_watch_subtitle_text(
                        format!("{sub_count} file subtitle tersedia (Bahasa Indonesia).").into(),
                    );
                } else {
                    ui.set_watch_subtitle_text("".into());
                }
                if !related.is_empty() {
                    st.related = related.clone();
                    set_items_model(ui.get_related_items(), |m| ui.set_related_items(m), &related);
                    set_covers_model(ui.get_related_covers(), |m| {
                        ui.set_related_covers(m)
                    }, &related);
                    let shown = related.clone();
                    enqueue_covers(&cover_queue, &mut st, &shown);
                }
                ui.set_watch_resume_text(resume_text.into());
                ui.set_autoplay_countdown(0);
                match ep.as_ref().and_then(|e| e.stream.clone()) {
                    Some(_) => {
                        let start = start;
                        drop(st);
                        request_play(&ui_weak, &state, item_id, episode, start, true);
                    }
                    None => {
                        ui.set_show_player(false);
                        if let Some(err) = &resolve_error {
                            // Error akses (mis. sesi login tetap diberi
                            // teaser): tampilkan errornya, bukan panel
                            // kunci "login" untuk pengguna yang sudah login.
                            ui.set_status_banner(
                                format!("Gagal memeriksa akses ({err}) — coba lagi atau buka di browser.")
                                    .into(),
                            );
                        } else {
                            ui.set_watch_locked(true);
                            let logged_in = st.session.is_some();
                            ui.set_status_banner(
                                if item.category == "Movie" && logged_in {
                                    "Film ini belum bisa diputar penuh untuk akun ini — coba keluar lalu login lagi."
                                } else if item.category == "Movie" {
                                    "Login dengan Google di sidebar untuk menonton film ini gratis sampai selesai."
                                } else if logged_in {
                                    "Episode ini belum bisa diputar untuk akun ini — coba keluar lalu login lagi."
                                } else {
                                    "Episode ini terkunci — login dengan Google di sidebar untuk memutar di aplikasi."
                                }
                                .into(),
                            );
                        }
                    }
                }
            }
        });
    });
}

/// Hentikan pemutar yang sedang berjalan (dipakai ganti episode / tutup).
fn stop_current_player(state: &Arc<Mutex<AppState>>) {
    let player = {
        let mut st = state.lock().unwrap();
        st.playing = None;
        st.play_inflight = false;
        st.player.take()
    };
    if let Some(p) = player {
        std::thread::spawn(move || {
            p.stop();
        });
    }
}

/// Hentikan SEMUA pemutaran saat pengguna meninggalkan tampilan tonton /
/// detail (Tugas 3 — video/suara tidak boleh terus berjalan di latar):
/// mpv dihentikan + frame dibersihkan + panel disembunyikan + countdown
/// autoplay dibatalkan. Dipanggil di setiap titik navigasi keluar
/// (Kembali, Beranda, ganti kategori, pencarian, buka judul lain, tutup
/// player, logout). HARUS dipanggil dari UI thread (memperbarui UI
/// langsung); memanggil dua kali berurutan aman (take() kedua = None).
fn stop_playback(state: &Arc<Mutex<AppState>>, ui_weak: &slint::Weak<AppWindow>) {
    stop_current_player(state);
    {
        let mut st = state.lock().unwrap();
        st.playing_subtitle = None;
        st.autoplay_cancelled = true;
        st.autoplay_countdown_active = false;
        st.autoplay_next = None;
        st.pending_play = None;
    }
    if let Some(ui) = ui_weak.upgrade() {
        ui.set_show_player(false);
        ui.set_player_fullscreen(false);
        ui.set_player_loading(false);
        ui.set_player_error("".into());
        ui.set_player_status("".into());
        // Banner status basi (mis. error mpv dari episode sebelumnya)
        // harus ikut hilang saat pindah halaman/episode.
        ui.set_status_banner("".into());
        ui.set_player_frame(slint::Image::default());
        ui.set_player_time("00:00 / --:--".into());
        ui.set_player_progress(0.0);
        ui.set_player_paused(false);
        ui.set_watch_locked(false);
        ui.set_film_hero_locked(false);
        ui.set_autoplay_countdown(0);
    }
}

/// Ganti episode di halaman tonton (cache dulu, bila segar).
fn switch_watch_episode(
    ui_weak: slint::Weak<AppWindow>,
    state: &Arc<Mutex<AppState>>,
    cover_queue: &Arc<CoverQueue>,
    episode: i32,
) {
    let Some(ui) = ui_weak.upgrade() else {
        return;
    };
    let item_id = ui.get_selected_item().id;
    let total = ui.get_selected_item().episodes_count;
    if episode < 1 || episode > total {
        return;
    }
    ui.set_active_episode(episode);
    ui.set_watch_locked(false);
    ui.set_watch_resume_text("".into());
    ui.set_autoplay_countdown(0);
    // Hentikan pemutar lama + bersihkan frame/banner basi (bukan hanya
    // stop_current_player: banner error mpv dari episode sebelumnya
    // akan tetap tampil bila hanya player yang dihentikan).
    stop_playback(state, &ui_weak);
    let cached = {
        let st = state.lock().unwrap();
        st.episode_access.get(&item_id).and_then(|(at, list, with_bearer)| {
            if at.elapsed() >= Duration::from_secs(600) {
                return None;
            }
            // Akar bug ep 4: cache tamu (diambil saat episode 1-3
            // diputar) mengatakan ep 4+ "terkunci" dan ganti episode
            // tidak pernah mencoba Bearer/refresh. Bila ada sesi login
            // dan entri ini tamu, abaikan cache dan ambil ulang lewat
            // spawn_watch (resolve -> refresh bila perlu -> Bearer).
            let ep_cached = list.iter().find(|e| e.number == episode);
            let locked = ep_cached.map(|e| e.locked).unwrap_or(false);
            let teaser = ep_cached.map(|e| e.teaser).unwrap_or(false);
            if !cache_usable(*with_bearer, st.session.is_some(), locked, teaser) {
                return None;
            }
            Some(list.clone())
        })
    };
    if let Some(list) = cached {
        let ep = list.iter().find(|e| e.number == episode).cloned();
        let item_title = ui.get_selected_item().title.to_string();
        let title = ep
            .as_ref()
            .map(|e| {
                if e.title.is_empty() {
                    format!("{item_title} — Episode {episode}")
                } else {
                    e.title.clone()
                }
            })
            .unwrap_or_else(|| format!("{item_title} — Episode {episode}"));
        ui.set_watch_episode_title(title.into());
        let sub_count: usize = ep.as_ref().map(|e| e.subtitles.len()).unwrap_or(0);
        if sub_count > 0 {
            ui.set_watch_subtitle_text(
                format!("{sub_count} file subtitle tersedia (Bahasa Indonesia).").into(),
            );
        } else {
            ui.set_watch_subtitle_text("".into());
        }
        match ep.and_then(|e| e.stream) {
            Some(_) => request_play(&ui_weak, state, item_id, episode, 0.0, true),
            None => {
                ui.set_watch_locked(true);
                ui.set_show_player(false);
            }
        }
    } else {
        spawn_watch(
            ui_weak,
            Arc::clone(state),
            Arc::clone(cover_queue),
            item_id,
            episode,
            0.0,
        );
    }
}

/// Buka judul dari slug (hero / chart viral): cari di cache, bila belum
/// ada ambil detail dari API (drama -> drakor -> film).
fn open_item_by_slug(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
    slug: &str,
    to_watch: bool,
) {
    let found = {
        let st = state.lock().unwrap();
        st.all_items
            .iter()
            .find(|x| x.slug.as_str() == slug)
            .cloned()
    };
    if let Some(item) = found {
        if to_watch {
            open_watch(ui_weak, state, cover_queue, item.id, 1, 0.0);
        } else {
            open_detail(ui_weak, state, cover_queue, item.id, true);
        }
        return;
    }
    let api_key = state.lock().unwrap().api_key.clone();
    let slug = slug.to_string();
    std::thread::spawn(move || {
        let Some(key) = api_key else {
            return;
        };
        let client = api_client();
        let mut found_item: Option<MediaItem> = None;
        for path in ["/api/dramas/", "/api/drakor/", "/api/films/"] {
            if let Ok(body) = fetch_json(&client, &key, &format!("{path}{slug}")) {
                let detail = if let Some(data) = body.get("data") {
                    data.clone()
                } else {
                    body
                };
                let favorites = state.lock().unwrap().favorites.clone();
                if let Some(m) = item_from_json(&detail, &favorites) {
                    found_item = Some(m);
                    break;
                }
            }
        }
        let Some(item) = found_item else {
            let ui_weak2 = ui_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak2.upgrade() {
                    ui.set_status_banner("Judul tidak ditemukan di katalog.".into());
                }
            });
            return;
        };
        let id = item.id;
        {
            let mut st = state.lock().unwrap();
            upsert_all(&mut st, std::slice::from_ref(&item));
        }
        let _ = slint::invoke_from_event_loop(move || {
            if to_watch {
                open_watch(ui_weak.clone(), Arc::clone(&state), Arc::clone(&cover_queue), id, 1, 0.0);
            } else {
                open_detail(ui_weak.clone(), Arc::clone(&state), Arc::clone(&cover_queue), id, true);
            }
        });
    });
}

/// Kembali ke halaman sebelumnya (tumpukan navigasi).
fn go_back(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
    banner_queue: Arc<BannerQueue>,
) {
    stop_playback(&state, &ui_weak);
    let target = { state.lock().unwrap().back_stack.pop() };
    let Some(target) = target else {
        if let Some(ui) = ui_weak.upgrade() {
            show_home(&ui, &state, &cover_queue, &banner_queue, ui_weak.clone());
        }
        return;
    };
    match target {
        BackTarget::Home => {
            if let Some(ui) = ui_weak.upgrade() {
                show_home(&ui, &state, &cover_queue, &banner_queue, ui_weak.clone());
            }
        }
        BackTarget::List(cat) => {
            if let Some(ui) = ui_weak.upgrade() {
                // Kembali ke daftar: JAGA query pencarian yang aktif saat
                // meninggalkan daftar. Dulu query dihapus dan katalog penuh
                // di-fetch ulang, sehingga hasil pencarian hilang (kotak
                // pencarian masih menampilkan query lama sementara grid
                // kembali ke 48 judul katalog). Halaman detail/tonton tidak
                // mengubah current_query, jadi query di sini masih query
                // yang sama dengan saat daftar ditinggalkan; model grid pun
                // masih berisi hasil pencarian itu.
                let (fresh, query) = {
                    let st = state.lock().unwrap();
                    (st.current_category == cat, st.current_query.clone())
                };
                ui.set_active_category(cat.clone().into());
                {
                    let mut st = state.lock().unwrap();
                    st.current_category = cat.clone();
                    set_view(&ui, &mut st, "list");
                }
                if !fresh {
                    spawn_fetch(
                        ui_weak.clone(),
                        Arc::clone(&state),
                        Arc::clone(&cover_queue),
                        cat,
                        query,
                        1,
                        "".into(),
                        "".into(),
                        "".into(),
                    );
                }
            }
        }
        BackTarget::Detail(id) => {
            open_detail(ui_weak, Arc::clone(&state), Arc::clone(&cover_queue), id, false);
        }
    }
}

/// Minta putar: cek age-gate dulu (16+/18+ belum dikonfirmasi sesi ini
/// -> tampilkan panel konfirmasi, simpan permintaan sebagai pending).
fn request_play(
    ui_weak: &slint::Weak<AppWindow>,
    state: &Arc<Mutex<AppState>>,
    item_id: i32,
    episode: i32,
    start_pos: f64,
    watch_mode: bool,
) {
    let (maturity, needs_gate) = {
        let st = state.lock().unwrap();
        let m = st
            .all_items
            .iter()
            .find(|x| x.id == item_id)
            .map(|x| x.maturity.to_string())
            .unwrap_or_default();
        let needs =
            (m.starts_with("16") || m.starts_with("18")) && !st.age_confirmed.contains(&m);
        (m, needs)
    };
    if needs_gate {
        {
            let mut st = state.lock().unwrap();
            st.pending_play = Some((item_id, episode, start_pos, watch_mode));
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_age_gate_required(maturity.into());
        }
        return;
    }
    spawn_play(ui_weak.clone(), Arc::clone(state), item_id, episode, start_pos, watch_mode);
}

/// Muat ulang subtitle episode yang sedang ditonton (tombol "Muat subtitle").
fn refresh_watch_subtitles(ui_weak: slint::Weak<AppWindow>, state: Arc<Mutex<AppState>>) {
    let Some(ui) = ui_weak.upgrade() else {
        return;
    };
    let item_id = ui.get_selected_item().id;
    let episode = ui.get_active_episode();
    state.lock().unwrap().episode_access.remove(&item_id);
    let api_key = state.lock().unwrap().api_key.clone();
    std::thread::spawn(move || {
        let Some(key) = api_key else {
            return;
        };
        let item = match state
            .lock()
            .unwrap()
            .all_items
            .iter()
            .find(|x| x.id == item_id)
            .cloned()
        {
            Some(i) => i,
            None => return,
        };
        let client = api_client();
        if let Ok((list, with_bearer)) =
            resolve_episode_access(&state, &ui_weak, &client, &key, &item, episode)
        {
            let sub_count = list
                .iter()
                .find(|e| e.number == episode)
                .map(|e| e.subtitles.len())
                .unwrap_or(0);
            state
                .lock()
                .unwrap()
                .episode_access
                .insert(item_id, (Instant::now(), list, with_bearer));
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    if sub_count > 0 {
                        ui.set_watch_subtitle_text(
                            format!("{sub_count} file subtitle tersedia (Bahasa Indonesia).")
                                .into(),
                        );
                        ui.set_player_has_subtitles(true);
                    } else {
                        ui.set_watch_subtitle_text("".into());
                        ui.set_player_has_subtitles(false);
                    }
                }
            });
        }
    });
}

/// Thread pengamat: menyimpan posisi tontonan ke riwayat setiap 2 detik
/// + mendeteksi akhir episode untuk autoplay.
fn spawn_history_watcher(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(2));
        let snap = {
            let st = state.lock().unwrap();
            let Some(player) = &st.player else {
                continue;
            };
            let Some((item_id, episode)) = st.playing else {
                continue;
            };
            let pos = *player.position.lock().unwrap();
            let dur = *player.duration.lock().unwrap();
            (item_id, episode, pos, dur)
        };
        let (item_id, episode, pos, dur) = snap;
        if pos > 5.0 {
            let mut st = state.lock().unwrap();
            let should_save = match st.history_last_saved {
                Some((i, e, p)) if i == item_id && e == episode => pos - p >= 5.0,
                _ => true,
            };
            if should_save {
                update_history_position(&mut st, item_id, episode, pos, dur.unwrap_or(0.0));
                st.history_last_saved = Some((item_id, episode, pos));
                let entries = st.history.clone();
                drop(st);
                save_history(&entries);
            }
        }
        if let Some(d) = dur {
            if d > 0.0 && pos >= d - 0.75 {
                let mut st = state.lock().unwrap();
                if st.autoplay && !st.autoplay_countdown_active {
                    st.autoplay_countdown_active = true;
                    st.autoplay_cancelled = false;
                    drop(st);
                    spawn_autoplay_countdown(
                        ui_weak.clone(),
                        Arc::clone(&state),
                        Arc::clone(&cover_queue),
                        item_id,
                        episode,
                    );
                }
            }
        }
    });
}

/// Hitung mundur autoplay 5 detik lalu pindah ke episode berikutnya.
fn spawn_autoplay_countdown(
    ui_weak: slint::Weak<AppWindow>,
    state: Arc<Mutex<AppState>>,
    cover_queue: Arc<CoverQueue>,
    item_id: i32,
    episode: i32,
) {
    std::thread::spawn(move || {
        let next = episode + 1;
        // Film (1 episode) dan episode terakhir serial tidak punya
        // episode berikutnya: selesai begitu saja, TANPA banner
        // "Episode berikutnya terkunci" (bug screenshot 2026-12-11:
        // teaser film berakhir di 10:05 lalu banner itu muncul).
        let has_next = {
            let st = state.lock().unwrap();
            st.all_items
                .iter()
                .find(|x| x.id == item_id)
                .map(|m| m.category != "Movie" && next <= m.episodes_count)
                .unwrap_or(false)
        };
        if !has_next {
            state.lock().unwrap().autoplay_countdown_active = false;
            return;
        }
        // Apakah episode berikutnya bisa diputar (cache dulu, lalu API)?
        // Cache tamu yang mengatakan episode berikutnya terkunci tidak
        // boleh dipakai bila ada sesi login (lihat `cache_usable`) —
        // lanjut ke resolve agar Bearer/refresh dicoba.
        let playable = {
            let st = state.lock().unwrap();
            st.episode_access.get(&item_id).and_then(|(at, list, with_bearer)| {
                if at.elapsed() >= Duration::from_secs(600) {
                    return None;
                }
                let ep = list.iter().find(|e| e.number == next)?;
                if !cache_usable(*with_bearer, st.session.is_some(), ep.locked, ep.teaser) {
                    return None;
                }
                ep.stream.clone().is_some().then_some(true)
            })
        };
        let playable = match playable {
            Some(v) => v,
            None => {
                let (key, item) = {
                    let st = state.lock().unwrap();
                    (
                        st.api_key.clone(),
                        st.all_items.iter().find(|x| x.id == item_id).cloned(),
                    )
                };
                match (key, item) {
                    (Some(key), Some(item)) => {
                        let client = api_client();
                        match resolve_episode_access(&state, &ui_weak, &client, &key, &item, next)
                        {
                            Ok((list, with_bearer)) => {
                                let ok = list
                                    .iter()
                                    .find(|e| e.number == next)
                                    .and_then(|e| e.stream.clone())
                                    .is_some();
                                state
                                    .lock()
                                    .unwrap()
                                    .episode_access
                                    .insert(item_id, (Instant::now(), list, with_bearer));
                                ok
                            }
                            Err(_) => false,
                        }
                    }
                    _ => false,
                }
            }
        };
        if !playable {
            state.lock().unwrap().autoplay_countdown_active = false;
            let logged_in = state.lock().unwrap().session.is_some();
            let ui_weak2 = ui_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak2.upgrade() {
                    ui.set_status_banner(
                        if logged_in {
                            "Episode berikutnya belum bisa diputar untuk akun ini."
                        } else {
                            "Episode berikutnya terkunci — login untuk melanjutkan."
                        }
                        .into(),
                    );
                }
            });
            return;
        }
        {
            let mut st = state.lock().unwrap();
            st.autoplay_next = Some((item_id, next));
        }
        for n in (1..=5).rev() {
            // Batalkan bila pengguna membatalkan, mencari mundur, atau
            // pemutar sudah berganti / ditutup.
            let cancel = {
                let st = state.lock().unwrap();
                let near_end = match &st.player {
                    Some(p) => {
                        let pos = *p.position.lock().unwrap();
                        let dur = *p.duration.lock().unwrap();
                        dur.map(|d| pos >= d - 5.0).unwrap_or(false)
                    }
                    None => false,
                };
                st.autoplay_cancelled
                    || st.playing != Some((item_id, episode))
                    || st.player.is_none()
                    || !near_end
            };
            if cancel {
                state.lock().unwrap().autoplay_countdown_active = false;
                let ui_weak2 = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak2.upgrade() {
                        ui.set_autoplay_countdown(0);
                    }
                });
                return;
            }
            let ui_weak2 = ui_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_weak2.upgrade() {
                    ui.set_autoplay_next_episode(next);
                    ui.set_autoplay_countdown(n);
                }
            });
            std::thread::sleep(Duration::from_secs(1));
        }
        {
            let mut st = state.lock().unwrap();
            st.autoplay_countdown_active = false;
            if st.autoplay_cancelled || st.playing != Some((item_id, episode)) {
                drop(st);
                let ui_weak2 = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak2.upgrade() {
                        ui.set_autoplay_countdown(0);
                    }
                });
                return;
            }
        }
        let ui_weak2 = ui_weak.clone();
        let state2 = Arc::clone(&state);
        let cover_queue2 = Arc::clone(&cover_queue);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak2.upgrade() {
                ui.set_autoplay_countdown(0);
            }
            switch_watch_episode(ui_weak2, &state2, &cover_queue2, next);
        });
    });
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let state = Arc::new(Mutex::new(AppState {
        api_key: load_api_key(),
        session: auth::load_session(),
        all_items: Vec::new(),
        shown_items: Vec::new(),
        favorites: HashSet::new(),
        seq: 0,
        pages: [0; 3],
        totals: [0; 3],
        total_pages: [0; 3],
        search_page: 0,
        search_total: 0,
        search_total_pages: 0,
        current_category: "Semua".to_string(),
        current_query: String::new(),
        current_genre: String::new(),
        current_sort: String::new(),
        genre_lists: [Vec::new(), Vec::new(), Vec::new()],
        play_inflight: false,
        playing: None,
        cover_inflight: HashSet::new(),
        episode_access: HashMap::new(),
        player: None,
        mpv_api: None,
        view: "home".to_string(),
        back_stack: Vec::new(),
        home_loaded: false,
        hero_slides: Vec::new(),
        trending_rail: Vec::new(),
        popular_rail: Vec::new(),
        film_rail: Vec::new(),
        drakor_rail: Vec::new(),
        latest_rail: Vec::new(),
        related: Vec::new(),
        viral_items: Vec::new(),
        providers: Vec::new(),
        current_provider: String::new(),
        history: load_history(),
        history_last_saved: None,
        autoplay: true,
        autoplay_countdown_active: false,
        autoplay_cancelled: false,
        autoplay_next: None,
        age_confirmed: HashSet::new(),
        pending_play: None,
        playing_subtitle: None,
    }));
    // Antrean unduhan cover (4 pekerja latar; hasil di-cache di memori).
    let cover_queue = Arc::new(CoverQueue {
        jobs: Mutex::new(VecDeque::new()),
        has_job: Condvar::new(),
    });
    spawn_cover_workers(ui.as_weak(), Arc::clone(&state), Arc::clone(&cover_queue), 4);

    // Antrean unduhan banner hero (2 pekerja latar).
    let banner_queue = Arc::new(BannerQueue {
        jobs: Mutex::new(VecDeque::new()),
        has_job: Condvar::new(),
    });

    // Opsi genre awal (diisi lengkap oleh spawn_genre_lists di latar).
    ui.set_genre_options(ModelRc::new(VecModel::from(vec![SharedString::from(
        "Semua Genre",
    )])));
    spawn_genre_lists(ui.as_weak(), Arc::clone(&state));

    // Sesi login tersimpan: tampilkan email langsung (optimistis), lalu
    // validasi/refresh diam-diam di latar (tanpa browser).
    if let Some(email) = state
        .lock()
        .unwrap()
        .session
        .as_ref()
        .map(|s| s.email.clone())
    {
        if !email.is_empty() {
            ui.set_auth_email(email.into());
        }
    }
    spawn_session_check(ui.as_weak(), Arc::clone(&state));

    // Callback login / logout (sidebar).
    let ui_login_handle = ui.as_weak();
    let state_for_login = Arc::clone(&state);
    let cover_queue_for_login = Arc::clone(&cover_queue);
    ui.on_login_requested(move || {
        if let Some(ui) = ui_login_handle.upgrade() {
            if ui.get_auth_loading() {
                return; // Login sedang berlangsung.
            }
            spawn_login(
                ui.as_weak(),
                Arc::clone(&state_for_login),
                Arc::clone(&cover_queue_for_login),
            );
        }
    });
    let ui_logout_handle = ui.as_weak();
    let state_for_logout = Arc::clone(&state);
    ui.on_logout_requested(move || {
        if let Some(ui) = ui_logout_handle.upgrade() {
            do_logout(ui.as_weak(), Arc::clone(&state_for_logout));
        }
    });

    if state.lock().unwrap().api_key.is_none() {
        ui.set_status_banner(
            "Masukkan portal key di nextplay-api-key.txt di samping aplikasi.".into(),
        );
    } else {
        ui.set_status_banner("Memuat katalog NextPlay…".into());
    }

    // Callback perubahan kategori atau input pencarian (sidebar + header).
    let ui_filter_handle = ui.as_weak();
    let state_for_filter = Arc::clone(&state);
    let cover_queue_for_filter = Arc::clone(&cover_queue);
    let banner_queue_for_filter = Arc::clone(&banner_queue);
    ui.on_filter_changed(move |category: SharedString, query: SharedString| {
        let Some(ui) = ui_filter_handle.upgrade() else {
            return;
        };
        // Ganti kategori / pencarian / Beranda: tinggalkan tampilan
        // tonton/detail — pemutar harus berhenti (Tugas 3).
        stop_playback(&state_for_filter, &ui_filter_handle);
        let category = category.to_string();
        let query = query.trim().to_string();
        // Pencarian (>= 2 karakter) mengalahkan navigasi kategori.
        if query.chars().count() >= 2 {
            ui.set_active_category("Semua".into());
            {
                let mut st = state_for_filter.lock().unwrap();
                set_view(&ui, &mut st, "list");
            }
            spawn_fetch(
                ui.as_weak(),
                Arc::clone(&state_for_filter),
                Arc::clone(&cover_queue_for_filter),
                "Semua".into(),
                query,
                1,
                "".into(),
                "".into(),
                "".into(),
            );
            return;
        }
        if query.chars().count() == 1 {
            return; // Jangan menembak API untuk 1 karakter.
        }
        match category.as_str() {
            "Beranda" => {
                show_home(
                    &ui,
                    &state_for_filter,
                    &cover_queue_for_filter,
                    &banner_queue_for_filter,
                    ui_filter_handle.clone(),
                );
            }
            "Viral" => {
                spawn_viral(
                    ui_filter_handle.clone(),
                    Arc::clone(&state_for_filter),
                    Arc::clone(&cover_queue_for_filter),
                );
            }
            "Genre" => {
                show_genre(&ui, &state_for_filter);
            }
            "Provider" => {
                spawn_providers(ui_filter_handle.clone(), Arc::clone(&state_for_filter));
            }
            "Riwayat" => {
                show_history(&ui, &state_for_filter, &cover_queue_for_filter);
            }
            "Favorit" => {
                apply_favorites_filter(&ui, &state_for_filter, &query);
            }
            _ => {
                // Kategori daftar: segar bila masih halaman yang sama.
                let fresh = {
                    let st = state_for_filter.lock().unwrap();
                    st.current_category == category
                        && st.current_query.is_empty()
                        && st.view == "list"
                        && st.current_provider.is_empty()
                };
                if fresh {
                    let mut st = state_for_filter.lock().unwrap();
                    set_view(&ui, &mut st, "list");
                    return;
                }
                // Ganti kategori -> genre + provider direset; sort dipertahankan.
                let sort = {
                    let mut st = state_for_filter.lock().unwrap();
                    if st.current_category != category {
                        st.current_genre = String::new();
                        st.current_provider = String::new();
                        let displays = genre_displays(&st, &category);
                        set_genre_options_ui(&ui, displays);
                        ui.set_selected_genre("Semua Genre".into());
                    }
                    st.current_sort.clone()
                };
                apply_list_params(
                    &ui,
                    &state_for_filter,
                    &cover_queue_for_filter,
                    ui_filter_handle.clone(),
                    &category,
                    "",
                    "",
                    &sort,
                    "",
                );
            }
        }
    });

    // Callback halaman Sebelumnya (daftar aktif, halaman - 1).
    let ui_prev_handle = ui.as_weak();
    let state_for_prev = Arc::clone(&state);
    let queue_for_prev = Arc::clone(&cover_queue);
    ui.on_page_prev(move || {
        let page = {
            let st = state_for_prev.lock().unwrap();
            current_page(&st)
        };
        if page > 1 {
            goto_page(
                ui_prev_handle.clone(),
                &state_for_prev,
                &queue_for_prev,
                page - 1,
            );
        }
    });

    // Callback halaman Berikutnya (daftar aktif, halaman + 1).
    let ui_next_handle = ui.as_weak();
    let state_for_next = Arc::clone(&state);
    let queue_for_next = Arc::clone(&cover_queue);
    ui.on_page_next(move || {
        let (page, total) = {
            let st = state_for_next.lock().unwrap();
            (current_page(&st), total_pages_for(&st))
        };
        if (page as i64) < total {
            goto_page(
                ui_next_handle.clone(),
                &state_for_next,
                &queue_for_next,
                page + 1,
            );
        }
    });

    // Callback genre berubah: petakan label -> nilai query, reset ke hal. 1.
    let ui_genre_handle = ui.as_weak();
    let state_for_genre = Arc::clone(&state);
    let queue_for_genre = Arc::clone(&cover_queue);
    ui.on_genre_changed(move |display: SharedString| {
        let display = display.to_string();
        let (cat, q, value, sort, provider) = {
            let mut st = state_for_genre.lock().unwrap();
            let cat = st.current_category.clone();
            let value = genre_value(&st, &cat, &display);
            st.current_genre = value.clone();
            (
                cat,
                st.current_query.clone(),
                value,
                st.current_sort.clone(),
                st.current_provider.clone(),
            )
        };
        if cat == "Favorit" {
            return;
        }
        if let Some(ui) = ui_genre_handle.upgrade() {
            spawn_fetch(
                ui.as_weak(),
                Arc::clone(&state_for_genre),
                Arc::clone(&queue_for_genre),
                cat,
                q,
                1,
                value,
                sort,
                provider,
            );
        }
    });

    // Callback sort berubah: petakan label -> nilai query, reset ke hal. 1.
    let ui_sort_handle = ui.as_weak();
    let state_for_sort = Arc::clone(&state);
    let queue_for_sort = Arc::clone(&cover_queue);
    ui.on_sort_changed(move |display: SharedString| {
        let display = display.to_string();
        let (cat, q, genre, value, provider) = {
            let mut st = state_for_sort.lock().unwrap();
            let value = sort_value(&display).to_string();
            st.current_sort = value.clone();
            (
                st.current_category.clone(),
                st.current_query.clone(),
                st.current_genre.clone(),
                value,
                st.current_provider.clone(),
            )
        };
        if cat == "Favorit" {
            return;
        }
        if let Some(ui) = ui_sort_handle.upgrade() {
            spawn_fetch(
                ui.as_weak(),
                Arc::clone(&state_for_sort),
                Arc::clone(&queue_for_sort),
                cat,
                q,
                1,
                genre,
                value,
                provider,
            );
        }
    });

    // Callback tombol favorit pada setiap kartu (sinkronkan juga
    // selected-item bila judul yang difavoritkan sedang dibuka).
    let ui_fav_handle = ui.as_weak();
    let state_for_fav = Arc::clone(&state);
    ui.on_toggle_favorite(move |id: i32| {
        if let Some(ui) = ui_fav_handle.upgrade() {
            let mut st = state_for_fav.lock().unwrap();
            let now_fav = if st.favorites.contains(&id) {
                st.favorites.remove(&id);
                false
            } else {
                st.favorites.insert(id);
                true
            };
            show_toast(
                &ui_fav_handle,
                if now_fav {
                    "Ditambahkan ke Daftar Saya"
                } else {
                    "Dihapus dari Daftar Saya"
                },
            );
            for item in st.all_items.iter_mut().filter(|x| x.id == id) {
                item.is_favorite = now_fav;
            }
            for item in st.shown_items.iter_mut().filter(|x| x.id == id) {
                item.is_favorite = now_fav;
            }
            if ui.get_selected_item().id == id {
                let mut sel = ui.get_selected_item();
                sel.is_favorite = now_fav;
                ui.set_selected_item(sel);
            }
            if ui.get_active_category() == "Favorit" {
                let q = ui.get_search_query().to_string();
                let ql = q.trim().to_lowercase();
                let favs: Vec<MediaItem> = st
                    .shown_items
                    .iter()
                    .filter(|item| item.is_favorite)
                    .filter(|item| ql.is_empty() || item.title.to_lowercase().contains(&ql))
                    .cloned()
                    .collect();
                st.shown_items = favs.clone();
                set_model_items(&ui, &favs);
                sync_covers(&ui, &favs);
                ui.set_count_label(
                    format!("{} judul favorit", id_number(favs.len() as i64)).into(),
                );
            } else {
                let shown = st.shown_items.clone();
                set_model_items(&ui, &shown);
                sync_covers(&ui, &shown);
            }
        }
    });

    // === Navigasi halaman (redesign) ===

    // Buka halaman detail dari kartu mana pun (grid, rail, terkait, viral).
    let ui_detail_handle = ui.as_weak();
    let state_for_detail = Arc::clone(&state);
    let queue_for_detail = Arc::clone(&cover_queue);
    ui.on_open_detail(move |id: i32| {
        open_detail(
            ui_detail_handle.clone(),
            Arc::clone(&state_for_detail),
            Arc::clone(&queue_for_detail),
            id,
            true,
        );
    });

    // Hero: "Tonton Sekarang" -> halaman tonton ep 1 (bila ada di katalog).
    let ui_hero_play_handle = ui.as_weak();
    let state_for_hero_play = Arc::clone(&state);
    let queue_for_hero_play = Arc::clone(&cover_queue);
    ui.on_hero_play(move |slug: SharedString| {
        open_item_by_slug(
            ui_hero_play_handle.clone(),
            Arc::clone(&state_for_hero_play),
            Arc::clone(&queue_for_hero_play),
            &slug.to_string(),
            true,
        );
    });

    // Hero: "Detail Drama" -> halaman detail.
    let ui_hero_detail_handle = ui.as_weak();
    let state_for_hero_detail = Arc::clone(&state);
    let queue_for_hero_detail = Arc::clone(&cover_queue);
    ui.on_hero_detail(move |slug: SharedString| {
        open_item_by_slug(
            ui_hero_detail_handle.clone(),
            Arc::clone(&state_for_hero_detail),
            Arc::clone(&queue_for_hero_detail),
            &slug.to_string(),
            false,
        );
    });

    // Chart viral: klik judul yang tersedia -> halaman detail.
    let ui_viral_handle = ui.as_weak();
    let state_for_viral = Arc::clone(&state);
    let queue_for_viral = Arc::clone(&cover_queue);
    ui.on_viral_open(move |slug: SharedString, has: bool| {
        if !has {
            return; // Judul belum tersedia di NextPlay.
        }
        open_item_by_slug(
            ui_viral_handle.clone(),
            Arc::clone(&state_for_viral),
            Arc::clone(&queue_for_viral),
            &slug.to_string(),
            false,
        );
    });

    // Koleksi statis beranda (8 kartu) -> daftar dengan parameter koleksi.
    let ui_coll_handle = ui.as_weak();
    let state_for_coll = Arc::clone(&state);
    let queue_for_coll = Arc::clone(&cover_queue);
    ui.on_open_collection(move |index: i32| {
        if let Some(ui) = ui_coll_handle.upgrade() {
            stop_playback(&state_for_coll, &ui_coll_handle);
            let (cat, genre, sort, q) = collection_params(index);
            apply_list_params(
                &ui,
                &state_for_coll,
                &queue_for_coll,
                ui_coll_handle.clone(),
                cat,
                q,
                genre,
                sort,
                "",
            );
        }
    });

    // Provider: buka daftar judul provider itu (kategori ditebak dari slug).
    let ui_prov_handle = ui.as_weak();
    let state_for_prov = Arc::clone(&state);
    let queue_for_prov = Arc::clone(&cover_queue);
    ui.on_provider_opened(move |slug: SharedString| {
        if let Some(ui) = ui_prov_handle.upgrade() {
            stop_playback(&state_for_prov, &ui_prov_handle);
            let slug = slug.to_string();
            let category = match slug.as_str() {
                "nontondrakor" => "Drama Series",
                "telegram" => "Movie",
                _ => "Short Drama",
            };
            apply_list_params(
                &ui,
                &state_for_prov,
                &queue_for_prov,
                ui_prov_handle.clone(),
                category,
                "",
                "",
                "",
                &slug,
            );
        }
    });

    // Chip genre (halaman genre + detail): buka daftar genre itu.
    let ui_chip_handle = ui.as_weak();
    let state_for_chip = Arc::clone(&state);
    let queue_for_chip = Arc::clone(&cover_queue);
    ui.on_genre_chip(move |category: SharedString, value: SharedString| {
        if let Some(ui) = ui_chip_handle.upgrade() {
            stop_playback(&state_for_chip, &ui_chip_handle);
            let category = category.to_string();
            let value = value.to_string();
            let resolved = {
                let st = state_for_chip.lock().unwrap();
                resolve_genre_value(&st, &category, &value)
            };
            apply_list_params(
                &ui,
                &state_for_chip,
                &queue_for_chip,
                ui_chip_handle.clone(),
                &category,
                "",
                &resolved,
                "",
                "",
            );
        }
    });

    // Tombol kembali (header detail/tonton).
    let ui_back_handle = ui.as_weak();
    let state_for_back = Arc::clone(&state);
    let queue_for_back = Arc::clone(&cover_queue);
    let banner_queue_for_back = Arc::clone(&banner_queue);
    ui.on_back_requested(move || {
        go_back(
            ui_back_handle.clone(),
            Arc::clone(&state_for_back),
            Arc::clone(&queue_for_back),
            Arc::clone(&banner_queue_for_back),
        );
    });

    // === Halaman detail ===

    // "Mulai menonton": film -> player tertanam di atas halaman detail;
    // drama/drakor -> halaman tonton ep 1.
    let ui_dplay_handle = ui.as_weak();
    let state_for_dplay = Arc::clone(&state);
    let queue_for_dplay = Arc::clone(&cover_queue);
    ui.on_detail_play(move || {
        if let Some(ui) = ui_dplay_handle.upgrade() {
            let id = ui.get_selected_item().id;
            if ui.get_detail_kind() == "film" {
                // watch_mode=true: film terkunci menampilkan panel gembok
                // di dalam hero (bukan dibuka di browser).
                request_play(&ui_dplay_handle, &state_for_dplay, id, 1, 0.0, true);
            } else {
                open_watch(
                    ui_dplay_handle.clone(),
                    Arc::clone(&state_for_dplay),
                    Arc::clone(&queue_for_dplay),
                    id,
                    1,
                    0.0,
                );
            }
        }
    });

    // Klik episode di halaman detail: film -> putar di tempat;
    // drama/drakor -> halaman tonton episode itu.
    let ui_dep_handle = ui.as_weak();
    let state_for_dep = Arc::clone(&state);
    let queue_for_dep = Arc::clone(&cover_queue);
    ui.on_detail_episode_selected(move |n: i32| {
        if let Some(ui) = ui_dep_handle.upgrade() {
            let id = ui.get_selected_item().id;
            if ui.get_detail_kind() == "film" {
                request_play(&ui_dep_handle, &state_for_dep, id, n, 0.0, false);
            } else {
                open_watch(
                    ui_dep_handle.clone(),
                    Arc::clone(&state_for_dep),
                    Arc::clone(&queue_for_dep),
                    id,
                    n,
                    0.0,
                );
            }
        }
    });

    // Tombol Trailer film -> buka YouTube di browser luar.
    let ui_trailer_handle = ui.as_weak();
    ui.on_detail_trailer(move || {
        if let Some(ui) = ui_trailer_handle.upgrade() {
            let url = ui.get_film_detail().trailer_url.to_string();
            if !url.is_empty() {
                let _ = webbrowser::open(&url);
            }
        }
    });

    // Tombol Bagikan (detail film, mockup) -> salin URL film ke clipboard;
    // bila clipboard tidak tersedia, toast menampilkan link-nya.
    let ui_share_handle = ui.as_weak();
    ui.on_detail_share(move || {
        if let Some(ui) = ui_share_handle.upgrade() {
            let item = ui.get_selected_item();
            let url = watch_url(&item, 1);
            if copy_to_clipboard(&url) {
                show_toast(&ui_share_handle, "Link disalin");
            } else {
                show_toast(&ui_share_handle, &format!("Link film: {url}"));
            }
        }
    });

    // "Lihat Semua" rekomendasi film (mockup) -> daftar semua film.
    let ui_rec_handle = ui.as_weak();
    let state_for_rec = Arc::clone(&state);
    let queue_for_rec = Arc::clone(&cover_queue);
    ui.on_film_rec_see_all(move || {
        if let Some(ui) = ui_rec_handle.upgrade() {
            stop_playback(&state_for_rec, &ui_rec_handle);
            apply_list_params(
                &ui,
                &state_for_rec,
                &queue_for_rec,
                ui_rec_handle.clone(),
                "Movie",
                "",
                "",
                "",
                "",
            );
        }
    });

    // "Lanjutkan Episode X" di halaman detail -> halaman tonton dari posisi.
    let ui_resume_handle = ui.as_weak();
    let state_for_resume = Arc::clone(&state);
    let queue_for_resume = Arc::clone(&cover_queue);
    ui.on_detail_resume(move || {
        if let Some(ui) = ui_resume_handle.upgrade() {
            let id = ui.get_selected_item().id;
            let ep = ui.get_detail_resume_episode();
            let pos = ui.get_detail_resume_position() as f64;
            open_watch(
                ui_resume_handle.clone(),
                Arc::clone(&state_for_resume),
                Arc::clone(&queue_for_resume),
                id,
                ep,
                pos,
            );
        }
    });

    // === Halaman tonton ===

    // Klik episode di daftar kanan (390px) -> ganti episode.
    let ui_wep_handle = ui.as_weak();
    let state_for_wep = Arc::clone(&state);
    let queue_for_wep = Arc::clone(&cover_queue);
    ui.on_watch_episode_selected(move |n: i32| {
        switch_watch_episode(
            ui_wep_handle.clone(),
            &state_for_wep,
            &queue_for_wep,
            n,
        );
    });

    // Episode sebelumnya / berikutnya (kartu navigasi).
    let ui_wprev_handle = ui.as_weak();
    let state_for_wprev = Arc::clone(&state);
    let queue_for_wprev = Arc::clone(&cover_queue);
    ui.on_watch_prev(move || {
        if let Some(ui) = ui_wprev_handle.upgrade() {
            let ep = ui.get_active_episode();
            if ep > 1 {
                switch_watch_episode(
                    ui_wprev_handle.clone(),
                    &state_for_wprev,
                    &queue_for_wprev,
                    ep - 1,
                );
            }
        }
    });
    let ui_wnext_handle = ui.as_weak();
    let state_for_wnext = Arc::clone(&state);
    let queue_for_wnext = Arc::clone(&cover_queue);
    ui.on_watch_next(move || {
        if let Some(ui) = ui_wnext_handle.upgrade() {
            let ep = ui.get_active_episode();
            let total = ui.get_selected_item().episodes_count;
            if ep < total {
                switch_watch_episode(
                    ui_wnext_handle.clone(),
                    &state_for_wnext,
                    &queue_for_wnext,
                    ep + 1,
                );
            }
        }
    });

    // Panel kunci: "Buka di Browser".
    let ui_wb_handle = ui.as_weak();
    let state_for_wb = Arc::clone(&state);
    ui.on_watch_open_browser(move || {
        if let Some(ui) = ui_wb_handle.upgrade() {
            let id = ui.get_selected_item().id;
            let ep = ui.get_active_episode();
            open_in_browser(&ui_wb_handle, &state_for_wb, id, ep, "Dibuka di browser.");
        }
    });

    // Autoplay: saklar di kartu navigasi.
    let ui_at_handle = ui.as_weak();
    let state_for_at = Arc::clone(&state);
    ui.on_autoplay_toggled(move |on: bool| {
        {
            let mut st = state_for_at.lock().unwrap();
            st.autoplay = on;
            if !on {
                st.autoplay_cancelled = true;
            }
        }
        // Sinkronkan properti UI: tanpanya saklar (panel gear + halaman
        // tonton) tidak bergerak secara visual meski state sudah berubah.
        if let Some(ui) = ui_at_handle.upgrade() {
            ui.set_autoplay(on);
        }
        if !on {
            if let Some(ui) = ui_at_handle.upgrade() {
                ui.set_autoplay_countdown(0);
            }
        }
    });

    // Autoplay: "Batal".
    let ui_ac_handle = ui.as_weak();
    let state_for_ac = Arc::clone(&state);
    ui.on_autoplay_cancelled(move || {
        state_for_ac.lock().unwrap().autoplay_cancelled = true;
        if let Some(ui) = ui_ac_handle.upgrade() {
            ui.set_autoplay_countdown(0);
        }
    });

    // Autoplay: "Putar sekarang".
    let ui_an_handle = ui.as_weak();
    let state_for_an = Arc::clone(&state);
    let queue_for_an = Arc::clone(&cover_queue);
    ui.on_autoplay_now(move || {
        let target = {
            let mut st = state_for_an.lock().unwrap();
            st.autoplay_cancelled = true;
            st.autoplay_next.take()
        };
        if let Some(ui) = ui_an_handle.upgrade() {
            ui.set_autoplay_countdown(0);
        }
        if let Some((_id, ep)) = target {
            switch_watch_episode(ui_an_handle.clone(), &state_for_an, &queue_for_an, ep);
        }
    });

    // Kartu subtitle: "Muat subtitle" (muat ulang akses episode).
    let ui_sub_handle = ui.as_weak();
    let state_for_sub = Arc::clone(&state);
    ui.on_subtitle_load_requested(move || {
        refresh_watch_subtitles(ui_sub_handle.clone(), Arc::clone(&state_for_sub));
    });

    // Age-gate: konfirmasi usia -> lanjutkan putar yang tertunda.
    let ui_agc_handle = ui.as_weak();
    let state_for_agc = Arc::clone(&state);
    ui.on_age_gate_confirmed(move || {
        let pending = {
            let mut st = state_for_agc.lock().unwrap();
            let maturity = ui_agc_handle
                .upgrade()
                .map(|ui| ui.get_age_gate_required().to_string())
                .unwrap_or_default();
            if !maturity.is_empty() {
                st.age_confirmed.insert(maturity);
            }
            st.pending_play.take()
        };
        if let Some(ui) = ui_agc_handle.upgrade() {
            ui.set_age_gate_required("".into());
        }
        if let Some((id, ep, pos, wm)) = pending {
            spawn_play(ui_agc_handle.clone(), Arc::clone(&state_for_agc), id, ep, pos, wm);
        }
    });

    // Age-gate: batal -> buang putar yang tertunda.
    let ui_agx_handle = ui.as_weak();
    let state_for_agx = Arc::clone(&state);
    ui.on_age_gate_cancelled(move || {
        state_for_agx.lock().unwrap().pending_play = None;
        if let Some(ui) = ui_agx_handle.upgrade() {
            ui.set_age_gate_required("".into());
        }
    });

    // Lanjutkan Menonton / Riwayat: klik kartu -> halaman tonton episode itu.
    let ui_hr_handle = ui.as_weak();
    let state_for_hr = Arc::clone(&state);
    let queue_for_hr = Arc::clone(&cover_queue);
    ui.on_history_resume(move |id: i32, episode: i32, _progress: f32| {
        let in_catalog = {
            let st = state_for_hr.lock().unwrap();
            st.all_items.iter().any(|x| x.id == id)
        };
        if in_catalog {
            open_watch(
                ui_hr_handle.clone(),
                Arc::clone(&state_for_hr),
                Arc::clone(&queue_for_hr),
                id,
                episode,
                0.0,
            );
            return;
        }
        // Riwayat dari file startup: judul belum ada di katalog -> ambil
        // lewat slug.
        let slug = {
            let st = state_for_hr.lock().unwrap();
            st.history
                .iter()
                .find(|e| e.item_id == id)
                .map(|e| e.slug.clone())
        };
        if let Some(slug) = slug {
            open_item_by_slug(
                ui_hr_handle.clone(),
                Arc::clone(&state_for_hr),
                Arc::clone(&queue_for_hr),
                &slug,
                true,
            );
        }
    });

    // Riwayat: "Hapus Riwayat".
    let ui_hc_handle = ui.as_weak();
    let state_for_hc = Arc::clone(&state);
    ui.on_history_cleared(move || {
        {
            let mut st = state_for_hc.lock().unwrap();
            st.history.clear();
            st.history_last_saved = None;
        }
        save_history(&[]);
        if let Some(ui) = ui_hc_handle.upgrade() {
            ui.set_history_items(ModelRc::new(VecModel::from(Vec::<HistoryItem>::new())));
            ui.set_history_covers(ModelRc::new(VecModel::from(Vec::<slint::Image>::new())));
            let mut st = state_for_hc.lock().unwrap();
            if st.view == "history" {
                set_view(&ui, &mut st, "history");
            }
        }
    });

    // Pemberitahuan lanjutkan: "Mulai dari awal".
    let ui_wr_handle = ui.as_weak();
    let state_for_wr = Arc::clone(&state);
    ui.on_watch_resume_from_start(move || {
        if let Some(ui) = ui_wr_handle.upgrade() {
            let id = ui.get_selected_item().id;
            let ep = ui.get_active_episode();
            ui.set_watch_resume_text("".into());
            stop_current_player(&state_for_wr);
            request_play(&ui_wr_handle, &state_for_wr, id, ep, 0.0, true);
        }
    });

    // Pemberitahuan lanjutkan: tutup (tetap lanjut dari posisi tersimpan).
    let ui_wrd_handle = ui.as_weak();
    ui.on_watch_resume_dismissed(move || {
        if let Some(ui) = ui_wrd_handle.upgrade() {
            ui.set_watch_resume_text("".into());
        }
    });

    // === Kontrol pemutar tertanam ===

    // Jeda / lanjut.
    let ui_pause_handle = ui.as_weak();
    let state_for_pause = Arc::clone(&state);
    ui.on_player_toggle_pause(move || {
        if let Some(ui) = ui_pause_handle.upgrade() {
            let st = state_for_pause.lock().unwrap();
            if let Some(player) = &st.player {
                let now_paused = player.toggle_pause();
                ui.set_player_paused(now_paused);
            }
        }
    });

    // Seek (fraksi 0..1 dari durasi).
    let state_for_seek = Arc::clone(&state);
    ui.on_player_seek(move |fraction: f32| {
        let st = state_for_seek.lock().unwrap();
        if let Some(player) = &st.player {
            let dur = *player.duration.lock().unwrap();
            if let Some(d) = dur {
                if d > 0.0 {
                    player.seek(fraction as f64 * d);
                }
            }
        }
    });

    // Lompat relatif ±detik (tombol mundur/maju 10 detik di PlayerBar).
    let state_for_seek_by = Arc::clone(&state);
    ui.on_player_seek_by(move |delta: f32| {
        let st = state_for_seek_by.lock().unwrap();
        if let Some(player) = &st.player {
            let pos = *player.position.lock().unwrap();
            let dur = *player.duration.lock().unwrap();
            let target = (pos + delta as f64).clamp(0.0, dur.unwrap_or(f64::MAX));
            player.seek(target);
        }
    });

    // Fullscreen masuk / keluar.
    let ui_fs_handle = ui.as_weak();
    ui.on_player_toggle_fullscreen(move || {
        if let Some(ui) = ui_fs_handle.upgrade() {
            let now = !ui.get_player_fullscreen();
            ui.set_player_fullscreen(now);
        }
    });

    // Subtitle: tombol CC di PlayerBar (tampilkan/sembunyikan subtitle).
    let ui_cc_handle = ui.as_weak();
    let state_for_cc = Arc::clone(&state);
    ui.on_player_toggle_subtitles(move || {
        if let Some(ui) = ui_cc_handle.upgrade() {
            let now_on = !ui.get_player_subtitles_on();
            {
                let st = state_for_cc.lock().unwrap();
                if let Some(player) = &st.player {
                    player.set_sub_visibility(now_on);
                }
            }
            ui.set_player_subtitles_on(now_on);
        }
    });

    // Pekerja banner hero (2 pekerja) + pengamat riwayat/autoplay.
    spawn_banner_workers(ui.as_weak(), Arc::clone(&banner_queue), 2);
    spawn_history_watcher(ui.as_weak(), Arc::clone(&state), Arc::clone(&cover_queue));

    // Muat beranda di latar belakang (hero + rail + grid gabungan).
    ui.set_count_label("Memuat katalog…".into());
    if state.lock().unwrap().api_key.is_some() {
        spawn_home(
            ui.as_weak(),
            Arc::clone(&state),
            Arc::clone(&cover_queue),
            Arc::clone(&banner_queue),
        );
    }



    ui.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_key_obfuscation_round_trips_and_test_vector_matches_build_rs() {
        // Round-trip fungsi di main.rs (XOR simetris).
        let sample = b"dummy-key-untuk-uji-123";
        assert_eq!(deobfuscate_key(&obfuscate_key(sample)), sample);
        // Vektor uji dari build.rs: bila algoritma XOR di build.rs dan
        // di main.rs drift, test ini gagal — key tertanam tidak akan
        // terbuka dengan benar saat runtime.
        assert_eq!(
            deobfuscate_key(EMBEDDED_KEY_TEST_VECTOR_OBF),
            EMBEDDED_KEY_TEST_VECTOR_PLAIN
        );
        // Key tertanam hasil build (bila ada) tidak boleh mengandung
        // plaintext pola key saat di-scan sebagai byte.
        if !EMBEDDED_API_KEY_OBF.is_empty() {
            let plain = deobfuscate_key(EMBEDDED_API_KEY_OBF);
            assert!(!plain.is_empty());
            assert_ne!(plain, EMBEDDED_API_KEY_OBF.to_vec());
        }
    }

    #[test]
    fn backdrop_url_resolves_relative_local_and_missing() {
        let rel = serde_json::json!({"backdrop_url": "/api/media/backdrops/x-abc.jpg"});
        assert_eq!(
            backdrop_url_for(&rel),
            "https://api.nextplay.my.id/api/media/backdrops/x-abc.jpg"
        );
        let local = serde_json::json!({"backdrop_local": "backdrops/y-def.jpg"});
        assert_eq!(
            backdrop_url_for(&local),
            "https://api.nextplay.my.id/api/media/backdrops/y-def.jpg"
        );
        let abs = serde_json::json!({"backdrop_url": "https://cdn.example/b.jpg"});
        assert_eq!(backdrop_url_for(&abs), "https://cdn.example/b.jpg");
        let none = serde_json::json!({"backdrop_url": null, "backdrop_local": null});
        assert_eq!(backdrop_url_for(&none), "");
    }

    #[test]
    fn short_synopsis_truncates_at_word_boundary() {
        let short = "Sinopsis pendek.";
        assert_eq!(short_synopsis(short), short);
        let long = "Kata ".repeat(100); // 500 karakter
        let out = short_synopsis(&long);
        assert!(out.chars().count() <= 232);
        assert!(out.ends_with('…'));
        assert!(!out.ends_with(" …"));
        let exact = "x".repeat(230);
        assert_eq!(short_synopsis(&exact), exact);
    }

    #[test]
    fn stale_guest_cache_is_not_usable_for_locked_episode_when_logged_in() {
        // Akar bug ep 4 (2026-12-06): ganti episode di halaman tonton
        // memakai cache tamu dan tidak pernah mencoba Bearer/refresh.
        // (with_bearer, session, locked, teaser) -> boleh pakai cache?
        assert!(!cache_usable(false, true, true, false)); // tamu + login + terkunci -> ambil ulang
        assert!(cache_usable(true, true, true, false)); // Bearer -> pakai cache
        assert!(cache_usable(false, true, false, false)); // episode terbuka -> pakai cache
        assert!(cache_usable(false, false, true, false)); // tanpa sesi -> tidak ada Bearer untuk dicoba
        assert!(cache_usable(true, false, true, false)); // Bearer tanpa sesi (tidak terjadi) -> pakai
    }

    #[test]
    fn teaser_cache_is_never_usable_when_logged_in() {
        // Akar bug teaser film (2026-12-11): respons tamu film berisi
        // stream_url teaser dengan is_locked=false, jadi cache tamu
        // terlihat "terbuka" dan Bearer tidak pernah dicoba.
        assert!(!cache_usable(false, true, false, true)); // tamu + login + teaser -> ambil ulang
        assert!(!cache_usable(true, true, false, true)); // teaser dari Bearer pun ditolak saat login
        assert!(cache_usable(false, false, false, true)); // tamu memang dapat teaser
    }

    #[test]
    fn teaser_is_not_full_access() {
        let teaser = EpisodeAccess {
            number: 1,
            title: "Greenland".into(),
            locked: false,
            teaser: true,
            stream: Some("https://example.invalid/teaser".into()),
            subtitles: Vec::new(),
        };
        assert!(!episode_full_access(Some(&teaser)));
        let full = EpisodeAccess {
            teaser: false,
            ..teaser.clone()
        };
        assert!(episode_full_access(Some(&full)));
        let locked = EpisodeAccess {
            locked: true,
            stream: None,
            ..full.clone()
        };
        assert!(!episode_full_access(Some(&locked)));
        assert!(!episode_full_access(None));
        assert!(episode_is_teaser(std::slice::from_ref(&teaser), 1));
        assert!(!episode_is_teaser(std::slice::from_ref(&full), 1));
    }

    #[test]
    fn expired_session_is_detected_with_margin() {
        let expired = auth::Session {
            access_token: "x".into(),
            refresh_token: "y".into(),
            expires_at: auth::now_unix() + 30, // < margin 60 detik
            email: "a@b.c".into(),
        };
        assert!(expired.is_expired());
        let fresh = auth::Session {
            access_token: "x".into(),
            refresh_token: "y".into(),
            expires_at: auth::now_unix() + 3600,
            email: "a@b.c".into(),
        };
        assert!(!fresh.is_expired());
    }

    #[test]
    fn cover_cache_evicts_least_recently_used() {
        // Batas kecil (3) agar eviction teruji tanpa 200 entri.
        let mut c = CoverCache::new(3);
        let img = slint::Image::default();
        c.insert("a".into(), img.clone());
        c.insert("b".into(), img.clone());
        c.insert("c".into(), img.clone());
        assert_eq!(c.len(), 3);
        // "a" baru dipakai -> "b" menjadi yang paling lama.
        assert!(c.get("a").is_some());
        c.insert("d".into(), img.clone());
        assert_eq!(c.len(), 3);
        assert!(c.get("b").is_none()); // "b" ter-evict
        assert!(c.get("a").is_some());
        assert!(c.get("c").is_some());
        assert!(c.get("d").is_some());
        // Insert ulang kunci yang ada: memperbarui tanpa menambah jumlah.
        c.insert("a".into(), img.clone());
        assert_eq!(c.len(), 3);
        assert!(c.get("a").is_some());
        // contains() tidak mengubah urutan LRU.
        assert!(c.contains("c"));
        c.insert("e".into(), img.clone());
        assert!(c.get("c").is_none()); // "c" ter-evict (lebih lama dari "a"/"d")
        assert!(c.get("e").is_some());
    }

    #[test]
    fn cover_cache_capacity_zero_never_stores() {
        // Kapasitas 0: insert tidak menyimpan apa pun (tidak infinite loop).
        let mut c = CoverCache::new(0);
        c.insert("a".into(), slint::Image::default());
        assert_eq!(c.len(), 0);
        assert!(c.get("a").is_none());
    }
}
