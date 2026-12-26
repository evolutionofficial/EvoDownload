# Evo Download

Aplikasi Windows dan macOS (Tauri) untuk mengunduh audio dan video YouTube dengan yt-dlp. Tempel banyak link sekaligus, termasuk playlist dan channel.

## Struktur

- `ui/`: tampilan dan logika antrean (HTML/CSS/JS tanpa build)
- `src-tauri/src/main.rs`: menjalankan yt-dlp, progres, batal, dan penyimpanan file
- `src-tauri/src/platform.rs`: perbedaan Windows dan macOS
- `src-tauri/src/player.rs`: halaman lokal untuk pemutar YouTube
- `tools/`: `yt-dlp.exe`, `ffmpeg.exe`, `ffprobe.exe` (beserta DLL-nya), `node.exe`. Tidak ikut git.

`ffprobe.exe` wajib ada untuk ekstraksi audio, dan yt-dlp memerlukan Node 22+ untuk membaca YouTube.

## Build Windows

```powershell
cd src-tauri
cargo build --release
```

Salin `target/release/evo-download.exe` menjadi `Evo Download.exe` di folder utama, sejajar dengan `tools/`.

## Build Mac

Butuh macOS 13.5 atau lebih baru dan internet. Di Terminal, dari folder ini:

```bash
bash build-mac.command
```

Skrip memasang Rust bila belum ada, mengunduh yt-dlp, ffmpeg, dan Node versi Mac (checksum diperiksa), lalu membuat `dist-mac/Evo Download.app` untuk chip Mac tersebut. Seret aplikasinya ke Applications.

Saat pertama jalan, alatnya disalin ke `~/Library/Application Support/id.evolutionstudio.evodownload/tools`.
