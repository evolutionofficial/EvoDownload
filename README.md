# Evo Download

Aplikasi Windows (Tauri) untuk mengunduh audio dan video YouTube dengan yt-dlp. Tempel banyak link sekaligus, termasuk playlist dan channel.

## Struktur

- `ui/`: tampilan dan logika antrean (HTML/CSS/JS tanpa build)
- `src-tauri/src/main.rs`: menjalankan yt-dlp, progres, batal, dan penyimpanan file
- `tools/`: `yt-dlp.exe`, `ffmpeg.exe`, `ffprobe.exe` (beserta DLL-nya), `node.exe`. Tidak ikut git.

`ffprobe.exe` wajib ada untuk ekstraksi audio, dan yt-dlp memerlukan Node 22+ untuk membaca YouTube.

## Build

```powershell
cd src-tauri
cargo build --release
```

Salin `target/release/evo-download.exe` menjadi `Evo Download.exe` di folder utama, sejajar dengan `tools/`.
