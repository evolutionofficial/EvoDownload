# Suno Engine

Engine CLI mandiri untuk:
1. **Mode Auto-Import (`--watch`)** — memantau folder `Downloads`, otomatis mengonversi file audio yang baru diunduh (mis. dari tombol **Download resmi di akun Suno**) ke **WAV** via `ffmpeg`, lalu menyimpannya ke folder project session (`<FolderEvoStudio>\Suno Download\`).
2. **Mode Link/Clipboard (default)** — mengunduh audio Suno publik yang tidak terenkripsi langsung dari clipboard atau `--url`.

## Cara Pakai (untuk Evo Studio)

Letakkan `suno-engine.exe` sejajar dengan folder `tools/` (berisi `ffmpeg.exe`), atau arahkan dengan flag `--tools`.

### Mode 1: Auto-Import dari Download Resmi Suno (disarankan)
```powershell
# Pantau folder Downloads, konversi otomatis 1 file audio baru ke WAV di <FolderEvoStudio>\Suno Download\
"D:\EvoDownload\suno-engine.exe" --watch --once --out "<FolderEvoStudio>" --json
```
*(Hapus `--once` jika ingin terus memantau selama sesi Evo Studio berlangsung.)*

### Mode 2: Baca Link dari Clipboard
```powershell
"D:\EvoDownload\suno-engine.exe" --out "<FolderEvoStudio>" --json
```

### Opsi CLI

| Opsi | Default | Keterangan |
|---|---|---|
| `--watch` | *(nonaktif)* | Aktifkan mode auto-import dari folder Downloads |
| `--watch-dir <folder>` | Downloads OS | Folder yang dipantau pada mode `--watch` |
| `--once` | *(nonaktif)* | Pada mode `--watch`, berhenti setelah 1 file diimpor |
| `--url <link>` | *(clipboard)* | Gunakan link tertentu alih-alih membaca clipboard |
| `--out <folder>` | `%USERPROFILE%\Music\Evo Download` | Folder induk dari Evo Studio |
| `--subfolder <nama>` | `Suno Download` | Nama subfolder yang otomatis dibuat di dalam `--out` |
| `--no-subfolder` | *(nonaktif)* | Simpan langsung di folder `--out` tanpa subfolder |
| `--format <fmt>` | `wav` | Format output: `wav`, `mp3`, `flac`, `m4a`, `mp4` |
| `--quality <320\|192>` | `320` | Bitrate khusus untuk `mp3` |
| `--no-tags` | *(nonaktif)* | Matikan embed metadata & sampul lagu |
| `--tools <folder>` | `tools/` di samping exe | Lokasi folder yang berisi `ffmpeg.exe` |
| `--json` | *(nonaktif)* | Output event JSON Lines (NDJSON) per baris di `stdout` |

### Contoh Event JSON Lines (`--watch --json`)

```json
{"event":"watch_ready","watchDir":"C:\\Users\\...\\Downloads","destDir":"D:\\Project\\Suno Download","format":"wav","once":true}
{"event":"found","source":"C:\\Users\\...\\Downloads\\lagu.mp3","title":"lagu"}
{"event":"status","stage":"convert","message":"Mengonversi ke WAV..."}
{"event":"done","source":"C:\\Users\\...\\Downloads\\lagu.mp3","path":"D:\\Project\\Suno Download\\lagu.wav","size":28456700,"format":"wav"}
```

## Build

```powershell
cd D:\EvoDownload\suno-engine
cargo build --release
Copy-Item target\release\suno-engine.exe ..\suno-engine.exe -Force
```
