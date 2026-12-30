//! Engine CLI mandiri untuk:
//! 1. Mengunduh audio Suno publik (non-DRM) dari clipboard atau `--url`, ATAU
//! 2. Mode `--watch`: memantau folder Downloads, otomatis mengonversi file audio yang baru
//!    diunduh (mis. dari tombol Download resmi Suno) ke WAV, lalu menyimpannya ke folder project
//!    session (`<out>\Suno Download\`).

use serde_json::json;
use std::collections::HashSet;
use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use ureq::ResponseExt;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

struct Config {
    url: Option<String>,
    out_dir: Option<PathBuf>,
    subfolder: Option<String>,
    format: String,
    quality: String,
    tags: bool,
    tools_dir: Option<PathBuf>,
    json_mode: bool,
    watch: bool,
    watch_dir: Option<PathBuf>,
    once: bool,
}

struct SunoMeta {
    id: String,
    title: String,
    uploader: String,
    duration: Option<f64>,
    media_url: String,
    thumbnail_url: Option<String>,
    src_ext: String,
}

fn bin(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

#[cfg(windows)]
fn prepare_cmd(c: &mut Command) {
    use std::os::windows::process::CommandExt;
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}

#[cfg(not(windows))]
fn prepare_cmd(_c: &mut Command) {}

fn emit_json(val: serde_json::Value) {
    println!("{val}");
    let _ = std::io::stdout().flush();
}

fn emit_status(json_mode: bool, stage: &str, message: &str) {
    if json_mode {
        emit_json(json!({ "event": "status", "stage": stage, "message": message }));
    } else {
        println!("[{stage}] {message}");
    }
}

fn emit_error(json_mode: bool, message: &str) {
    if json_mode {
        emit_json(json!({ "event": "error", "message": message }));
    } else {
        eprintln!("ERROR: {message}");
    }
}

fn print_help() {
    println!(
        "suno-engine — Engine CLI Suno & Auto-Import Audio ke Project Session

PENGGUNAAN:
  suno-engine [OPSI]

OPSI UMUM:
  --out <folder>         Folder tujuan induk (otomatis membuat subfolder 'Suno Download')
  --subfolder <nama>     Ubah nama subfolder (default: 'Suno Download')
  --no-subfolder         Simpan langsung di folder --out tanpa membuat subfolder
  --format <fmt>         Format output: wav | mp3 | flac | m4a | mp4 (default: wav)
  --quality <320|192>    Bitrate khusus untuk mp3 (default: 320)
  --no-tags              Jangan sematkan metadata & sampul lagu
  --tools <folder>       Folder berisi ffmpeg (default: cari 'tools/' di samping exe)
  --json                 Output event dalam format JSON Lines (cocok untuk Evo Studio)
  -h, --help             Tampilkan bantuan ini

MODE 1 — DOWNLOAD DARI LINK/CLIPBOARD (default):
  --url <link>           Link lagu Suno (opsional; default baca otomatis dari clipboard)

MODE 2 — AUTO-IMPORT DARI FOLDER DOWNLOADS:
  --watch                Pantau folder Downloads; konversi file audio baru otomatis ke --out
  --watch-dir <folder>   Ubah folder yang dipantau (default: folder Downloads OS)
  --once                 Pada mode --watch, berhenti otomatis setelah 1 file selesai diimpor"
    );
}

fn parse_args() -> Result<Option<Config>, String> {
    let mut cfg = Config {
        url: None,
        out_dir: None,
        subfolder: Some("Suno Download".into()),
        format: "wav".into(),
        quality: "320".into(),
        tags: true,
        tools_dir: None,
        json_mode: false,
        watch: false,
        watch_dir: None,
        once: false,
    };

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(None);
            }
            "--url" => {
                cfg.url = Some(args.next().ok_or("Argumen --url membutuhkan nilai link.")?);
            }
            "--out" => {
                let v = args.next().ok_or("Argumen --out membutuhkan path folder.")?;
                cfg.out_dir = Some(PathBuf::from(v));
            }
            "--subfolder" => {
                let v = args.next().ok_or("Argumen --subfolder membutuhkan nama folder.")?;
                cfg.subfolder = Some(v);
            }
            "--no-subfolder" => cfg.subfolder = None,
            "--format" => {
                let v = args
                    .next()
                    .ok_or("Argumen --format membutuhkan nilai (wav/mp3/flac/m4a/mp4).")?
                    .to_ascii_lowercase();
                if !matches!(v.as_str(), "wav" | "mp3" | "flac" | "m4a" | "mp4") {
                    return Err(format!("Format tidak didukung: {v}. Gunakan wav, mp3, flac, m4a, atau mp4."));
                }
                cfg.format = v;
            }
            "--quality" => {
                let v = args.next().ok_or("Argumen --quality membutuhkan nilai (320/192).")?;
                cfg.quality = if v == "192" { "192".into() } else { "320".into() };
            }
            "--no-tags" => cfg.tags = false,
            "--tools" => {
                let v = args.next().ok_or("Argumen --tools membutuhkan path folder.")?;
                cfg.tools_dir = Some(PathBuf::from(v));
            }
            "--json" => cfg.json_mode = true,
            "--watch" => cfg.watch = true,
            "--watch-dir" => {
                let v = args.next().ok_or("Argumen --watch-dir membutuhkan path folder.")?;
                cfg.watch_dir = Some(PathBuf::from(v));
            }
            "--once" => cfg.once = true,
            other => {
                if other.starts_with("http://") || other.starts_with("https://") {
                    cfg.url = Some(other.to_string());
                } else {
                    return Err(format!("Argumen tidak dikenal: {other}. Jalankan dengan --help untuk bantuan."));
                }
            }
        }
    }
    Ok(Some(cfg))
}

fn find_tools_dir(explicit: Option<&Path>) -> Result<PathBuf, String> {
    let ffmpeg_name = bin("ffmpeg");
    if let Some(dir) = explicit {
        if dir.join(&ffmpeg_name).is_file() {
            return Ok(dir.to_path_buf());
        }
        return Err(format!("{ffmpeg_name} tidak ditemukan di folder --tools: {}", dir.display()));
    }
    if let Ok(exe) = env::current_exe() {
        for anc in exe.ancestors().skip(1) {
            let candidate = anc.join("tools");
            if candidate.join(&ffmpeg_name).is_file() {
                return Ok(candidate);
            }
            if anc.join(&ffmpeg_name).is_file() {
                return Ok(anc.to_path_buf());
            }
        }
    }
    if let Ok(cwd) = env::current_dir() {
        let candidate = cwd.join("tools");
        if candidate.join(&ffmpeg_name).is_file() {
            return Ok(candidate);
        }
    }
    Err(format!(
        "Folder tools berisi {ffmpeg_name} tidak ditemukan. Letakkan di samping exe atau gunakan --tools <folder>."
    ))
}

fn default_out_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(profile) = env::var("USERPROFILE") {
            return PathBuf::from(profile).join("Music").join("Evo Download");
        }
    }
    if let Ok(home) = env::var("HOME") {
        return PathBuf::from(home).join("Music").join("Evo Download");
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn default_downloads_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(profile) = env::var("USERPROFILE") {
            return PathBuf::from(profile).join("Downloads");
        }
    }
    if let Ok(home) = env::var("HOME") {
        return PathBuf::from(home).join("Downloads");
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(windows)]
fn read_clipboard() -> Result<String, String> {
    let mut cmd = Command::new("powershell");
    prepare_cmd(&mut cmd);
    let output = cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", "Get-Clipboard -Raw"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("Gagal membaca clipboard Windows: {e}"))?;
    if !output.status.success() {
        return Err("Clipboard kosong atau tidak berisi teks.".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(target_os = "macos")]
fn read_clipboard() -> Result<String, String> {
    let output = Command::new("pbpaste")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("Gagal membaca clipboard macOS: {e}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn read_clipboard() -> Result<String, String> {
    Err("Pembacaan clipboard otomatis hanya didukung di Windows/macOS. Gunakan --url <link>.".into())
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.split('@').next_back()?.split(':').next()?;
    Some(host)
}

fn is_suno_url(url: &str) -> bool {
    let Some(h) = host_of(url) else { return false };
    let h = h.to_ascii_lowercase();
    matches!(
        h.as_str(),
        "suno.com" | "www.suno.com" | "suno.ai" | "www.suno.ai" | "app.suno.ai" | "cdn1.suno.ai" | "cdn2.suno.ai"
    ) || h.ends_with(".suno.com")
        || h.ends_with(".suno.ai")
}

fn extract_suno_url_from_text(text: &str) -> Option<String> {
    for token in text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']')) {
        let cleaned = token.trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?'));
        let candidate = if cleaned.starts_with("http://") || cleaned.starts_with("https://") {
            cleaned.to_string()
        } else if cleaned.to_ascii_lowercase().starts_with("suno.com/")
            || cleaned.to_ascii_lowercase().starts_with("www.suno.com/")
            || cleaned.to_ascii_lowercase().starts_with("suno.ai/")
        {
            format!("https://{cleaned}")
        } else {
            continue;
        };
        if is_suno_url(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn media_ext_of(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    if path.ends_with(".m4a") {
        Some("m4a")
    } else if path.ends_with(".mp3") {
        Some("mp3")
    } else if path.ends_with(".wav") {
        Some("wav")
    } else if path.ends_with(".flac") {
        Some("flac")
    } else if path.ends_with(".opus") {
        Some("opus")
    } else if path.ends_with(".ogg") {
        Some("ogg")
    } else if path.ends_with(".mp4") {
        Some("mp4")
    } else {
        None
    }
}

fn is_valid_media_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    !lower.is_empty() && !lower.contains("/api/forbidden") && !lower.contains("sil-100.mp3")
}

/// Cek cepat apakah header file adalah container audio/video yang valid (bukan file DRM terenkripsi).
fn looks_like_media_header(header: &[u8]) -> bool {
    if header.len() < 12 {
        return false;
    }
    // MP3: ID3 tag atau frame sync MPEG
    if &header[0..3] == b"ID3" || (header[0] == 0xFF && (header[1] & 0xE0) == 0xE0) {
        return true;
    }
    // MP4 / M4A: box 'ftyp' di offset 4
    if &header[4..8] == b"ftyp" {
        return true;
    }
    // WAV: RIFF....WAVE
    if &header[0..4] == b"RIFF" && &header[8..12] == b"WAVE" {
        return true;
    }
    // FLAC: fLaC
    if &header[0..4] == b"fLaC" {
        return true;
    }
    // OGG / OPUS: OggS
    if &header[0..4] == b"OggS" {
        return true;
    }
    false
}

fn is_uuid(s: &str) -> bool {
    if s.len() != 36 {
        return false;
    }
    for (i, b) in s.as_bytes().iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if *b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn extract_uuid(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() < 36 {
        return None;
    }
    for i in 0..=(bytes.len() - 36) {
        if let Ok(slice) = std::str::from_utf8(&bytes[i..i + 36]) {
            if is_uuid(slice) {
                return Some(slice.to_ascii_lowercase());
            }
        }
    }
    None
}

fn decode_html(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("\\/", "/")
        .trim()
        .to_string()
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    for quote in ['"', '\''] {
        let needle = format!("{attr}={quote}");
        if let Some(i) = lower.find(&needle) {
            let start = i + needle.len();
            let end = tag[start..].find(quote)? + start;
            return Some(tag[start..end].to_string());
        }
    }
    None
}

fn find_meta(html: &str, key: &str) -> Option<String> {
    let lower_key = key.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(rel_start) = html[pos..].to_ascii_lowercase().find("<meta") {
        let start = pos + rel_start;
        let end = html[start..].find('>')? + start;
        let tag = &html[start..=end];
        pos = end + 1;

        let tag_lower = tag.to_ascii_lowercase();
        let has_key = tag_lower.contains(&format!("property=\"{lower_key}\""))
            || tag_lower.contains(&format!("property='{lower_key}'"))
            || tag_lower.contains(&format!("name=\"{lower_key}\""))
            || tag_lower.contains(&format!("name='{lower_key}'"));
        if !has_key {
            continue;
        }
        if let Some(val) = extract_attr(tag, "content") {
            let decoded = decode_html(&val);
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }
    None
}

fn find_media_in_html(html: &str, uuid: Option<&str>, want_video: bool) -> Option<String> {
    let mut best_fallback: Option<String> = None;
    let mut pos = 0;
    while let Some(rel) = html[pos..].find("https://") {
        let start = pos + rel;
        let rest = &html[start..];
        let end = rest
            .find(|c: char| matches!(c, '"' | '\'' | '<' | '>' | ' ' | '\n' | '\r' | '\\' | ')' | ']'))
            .unwrap_or(rest.len());
        let candidate = decode_html(&rest[..end]);
        pos = start + 8;

        let Some(ext) = media_ext_of(&candidate) else { continue };
        if want_video {
            if ext != "mp4" {
                continue;
            }
        } else if ext == "mp4" {
            continue;
        }
        if !is_valid_media_url(&candidate) {
            continue;
        }

        let host = host_of(&candidate).unwrap_or("").to_ascii_lowercase();
        let is_media_host = host.ends_with(".cloudfront.net")
            || host == "cdn1.suno.ai"
            || host == "cdn2.suno.ai"
            || host.ends_with(".suno.com")
            || host.ends_with(".suno.ai");
        if !is_media_host {
            continue;
        }

        if let Some(id) = uuid {
            if candidate.to_ascii_lowercase().contains(id) {
                return Some(candidate);
            }
        }
        if best_fallback.is_none() {
            best_fallback = Some(candidate);
        }
    }
    best_fallback
}

fn fetch_clip_api(agent: &ureq::Agent, uuid: &str) -> Option<serde_json::Value> {
    let url = format!("https://studio-api.prod.suno.com/api/clip/{uuid}");
    let mut resp = agent
        .get(&url)
        .header("User-Agent", UA)
        .header("Accept", "application/json")
        .call()
        .ok()?;
    let text = resp.body_mut().with_config().limit(2 * 1024 * 1024).read_to_string().ok()?;
    serde_json::from_str::<serde_json::Value>(&text).ok()
}

fn clean_title(raw: &str) -> String {
    let t = raw.trim();
    let t = t.strip_suffix("| Suno").or_else(|| t.strip_suffix("- Suno")).unwrap_or(t).trim();
    if let Some((title, _)) = t.rsplit_once(" by ") {
        let trimmed = title.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if t.is_empty() {
        "Suno Track".into()
    } else {
        t.to_string()
    }
}

fn safe_name(s: &str, fallback: &str, max_len: usize) -> String {
    let n: String = s
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .take(max_len)
        .collect();
    let n = n.trim().trim_end_matches('.').trim().to_string();
    if n.is_empty() { fallback.into() } else { n }
}

fn make_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .max_redirects(5)
        .build()
        .into()
}

fn resolve(url: &str, want_video: bool) -> Result<SunoMeta, String> {
    if let Some(ext) = media_ext_of(url) {
        let id = extract_uuid(url).unwrap_or_else(|| "suno-track".into());
        return Ok(SunoMeta {
            id: id.clone(),
            title: format!("Suno {id}"),
            uploader: "Suno".into(),
            duration: None,
            media_url: url.to_string(),
            thumbnail_url: None,
            src_ext: ext.to_string(),
        });
    }

    let agent = make_agent();
    let mut resp = agent
        .get(url)
        .header("User-Agent", UA)
        .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .call()
        .map_err(|e| format!("Gagal membuka halaman Suno: {e}"))?;

    let final_url = resp.get_uri().to_string();
    let html = resp
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("Gagal membaca halaman Suno: {e}"))?;

    let uuid = extract_uuid(&final_url)
        .or_else(|| extract_uuid(url))
        .or_else(|| find_meta(&html, "og:url").and_then(|u| extract_uuid(&u)));

    let clip = uuid.as_deref().and_then(|id| fetch_clip_api(&agent, id));

    let og_title = find_meta(&html, "og:title").or_else(|| find_meta(&html, "twitter:title"));
    let title = clip
        .as_ref()
        .and_then(|c| c["title"].as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| og_title.map(|t| clean_title(&t)))
        .unwrap_or_else(|| uuid.clone().map(|u| format!("Suno {u}")).unwrap_or_else(|| "Suno Track".into()));

    let uploader = clip
        .as_ref()
        .and_then(|c| c["display_name"].as_str().or_else(|| c["handle"].as_str()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| find_meta(&html, "twitter:creator"))
        .unwrap_or_else(|| "Suno".into());

    let duration = clip.as_ref().and_then(|c| c["metadata"]["duration"].as_f64());

    let thumbnail_url = clip
        .as_ref()
        .and_then(|c| c["image_large_url"].as_str().or_else(|| c["image_url"].as_str()))
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| find_meta(&html, "og:image"))
        .or_else(|| find_meta(&html, "twitter:image"));

    let media_url = if want_video {
        clip.as_ref()
            .and_then(|c| c["video_url"].as_str())
            .filter(|s| is_valid_media_url(s))
            .map(|s| s.to_string())
            .or_else(|| find_meta(&html, "og:video:secure_url").filter(|s| is_valid_media_url(s)))
            .or_else(|| find_meta(&html, "og:video").filter(|s| is_valid_media_url(s)))
            .or_else(|| find_media_in_html(&html, uuid.as_deref(), true))
            .ok_or_else(|| {
                "Link Suno ini tidak menyediakan file video MP4. Gunakan format audio (wav/mp3/flac/m4a).".to_string()
            })?
    } else {
        find_media_in_html(&html, uuid.as_deref(), false)
            .or_else(|| {
                clip.as_ref()
                    .and_then(|c| c["audio_url"].as_str())
                    .filter(|s| is_valid_media_url(s))
                    .map(|s| s.to_string())
            })
            .or_else(|| find_meta(&html, "og:audio:secure_url").filter(|s| is_valid_media_url(s)))
            .or_else(|| find_meta(&html, "og:audio").filter(|s| is_valid_media_url(s)))
            .or_else(|| uuid.as_ref().map(|u| format!("https://cdn1.suno.ai/{u}.mp3")))
            .ok_or_else(|| {
                "Audio Suno tidak ditemukan di halaman ini. Pastikan link mengarah ke lagu publik (suno.com/song/...)."
                    .to_string()
            })?
    };

    let src_ext = media_ext_of(&media_url).unwrap_or(if want_video { "mp4" } else { "mp3" }).to_string();

    Ok(SunoMeta {
        id: uuid.unwrap_or_else(|| "suno-track".into()),
        title,
        uploader,
        duration,
        media_url,
        thumbnail_url,
        src_ext,
    })
}

fn download_file(url: &str, dest: &Path, json_mode: bool) -> Result<(), String> {
    let agent = make_agent();
    let mut resp = agent
        .get(url)
        .header("User-Agent", UA)
        .header("Referer", "https://suno.com/")
        .call()
        .map_err(|e| format!("Gagal mengunduh media Suno: {e}"))?;

    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());

    let mut file = File::create(dest).map_err(|e| format!("Gagal membuat file sementara: {e}"))?;
    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; 32 * 1024];
    let mut downloaded: u64 = 0;
    let started = Instant::now();
    let mut last_emit = Instant::now();
    let mut checked_header = false;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Koneksi terputus saat mengunduh dari Suno: {e}"))?;
        if n == 0 {
            break;
        }
        if !checked_header {
            checked_header = true;
            if !looks_like_media_header(&buf[..n]) {
                return Err(
                    "Audio Suno ini dilindungi enkripsi DRM. Klik tombol Download resmi di akun Suno (atau gunakan mode --watch untuk auto-import ke folder project)."
                        .into(),
                );
            }
        }
        file.write_all(&buf[..n]).map_err(|e| format!("Gagal menulis file: {e}"))?;
        downloaded += n as u64;

        if last_emit.elapsed() >= Duration::from_millis(250) {
            let secs = started.elapsed().as_secs_f64().max(0.001);
            let speed = downloaded as f64 / secs;
            let pct = total.filter(|&t| t > 0).map(|t| (downloaded as f64 / t as f64 * 100.0).min(100.0));
            if json_mode {
                emit_json(json!({
                    "event": "progress",
                    "downloaded": downloaded,
                    "total": total,
                    "percent": pct,
                    "speed": speed
                }));
            } else if let Some(p) = pct {
                print!("\rMengunduh: {p:.0}% ({:.2} MB)...", downloaded as f64 / 1_048_576.0);
                let _ = std::io::stdout().flush();
            }
            last_emit = Instant::now();
        }
    }
    file.flush().map_err(|e| format!("Gagal menyelesaikan file: {e}"))?;
    if downloaded == 0 {
        return Err("File audio Suno yang diterima kosong.".into());
    }
    if json_mode {
        emit_json(json!({
            "event": "progress",
            "downloaded": downloaded,
            "total": total.unwrap_or(downloaded),
            "percent": 100.0,
            "speed": 0.0
        }));
    } else {
        println!("\rMengunduh: 100% ({:.2} MB)   ", downloaded as f64 / 1_048_576.0);
    }
    Ok(())
}

fn fetch_thumbnail(url: &str, dest: &Path) -> bool {
    let agent = make_agent();
    let Ok(mut resp) = agent.get(url).header("User-Agent", UA).call() else {
        return false;
    };
    let Ok(bytes) = resp.body_mut().with_config().limit(5 * 1024 * 1024).read_to_vec() else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    fs::write(dest, bytes).is_ok()
}

fn move_unique(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = src.extension().unwrap_or_default().to_string_lossy().into_owned();
    let mut dest = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while dest.exists() {
        dest = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    fs::rename(src, &dest).map_err(|e| format!("Gagal menyimpan file: {e}"))?;
    Ok(dest)
}

fn resolve_dest_dir(cfg: &Config) -> Result<PathBuf, String> {
    let mut dest_dir = cfg.out_dir.clone().unwrap_or_else(default_out_dir);
    if let Some(sub) = &cfg.subfolder {
        dest_dir.push(safe_name(sub, "Suno Download", 100));
    }
    fs::create_dir_all(&dest_dir).map_err(|e| format!("Gagal membuat folder tujuan: {e}"))?;
    Ok(dest_dir)
}

fn convert_with_ffmpeg(
    tools_dir: &Path,
    src_path: &Path,
    cover_path: Option<&Path>,
    out_path: &Path,
    format: &str,
    quality: &str,
    tags: bool,
    meta_title: Option<&str>,
    meta_artist: Option<&str>,
) -> Result<(), String> {
    let ffmpeg = tools_dir.join(bin("ffmpeg"));
    let mut cmd = Command::new(&ffmpeg);
    prepare_cmd(&mut cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .args(["-y", "-i"])
        .arg(src_path);

    if let Some(cover) = cover_path {
        cmd.arg("-i").arg(cover);
    }

    match format {
        "wav" => {
            cmd.args(["-map", "0:a:0", "-c:a", "pcm_s16le"]);
        }
        "mp3" => {
            let bitrate = if quality == "192" { "192k" } else { "320k" };
            cmd.args(["-map", "0:a:0"]);
            if cover_path.is_some() {
                cmd.args(["-map", "1:0", "-c:v", "mjpeg", "-disposition:v:0", "attached_pic"]);
            }
            cmd.args(["-c:a", "libmp3lame", "-b:a", bitrate, "-id3v2_version", "3"]);
        }
        "flac" => {
            cmd.args(["-map", "0:a:0"]);
            if cover_path.is_some() {
                cmd.args(["-map", "1:0", "-c:v", "mjpeg", "-disposition:v:0", "attached_pic"]);
            }
            cmd.args(["-c:a", "flac"]);
        }
        "m4a" => {
            cmd.args(["-map", "0:a:0"]);
            if cover_path.is_some() {
                cmd.args(["-map", "1:0", "-c:v", "mjpeg", "-disposition:v:0", "attached_pic"]);
            }
            cmd.args(["-c:a", "aac", "-b:a", "256k"]);
        }
        "mp4" => {
            cmd.args(["-c", "copy", "-movflags", "+faststart"]);
        }
        _ => return Err("Format tidak dikenal.".into()),
    }

    if tags {
        if let Some(t) = meta_title {
            cmd.args(["-metadata", &format!("title={t}")]);
        }
        if let Some(a) = meta_artist {
            cmd.args(["-metadata", &format!("artist={a}")]);
        }
    }
    cmd.arg(out_path);

    let output = cmd.output().map_err(|e| format!("ffmpeg tidak bisa dijalankan: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("ffmpeg gagal mengolah file audio.");
        return Err(msg.to_string());
    }
    Ok(())
}

fn is_audio_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else { return false };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "wav" | "m4a" | "flac" | "ogg" | "opus" | "aac"
    )
}

fn wait_until_stable(path: &Path) -> bool {
    let mut prev_size = None;
    for _ in 0..30 {
        let Ok(meta) = fs::metadata(path) else { return false };
        let size = meta.len();
        if size > 0 && prev_size == Some(size) {
            return true;
        }
        prev_size = Some(size);
        thread::sleep(Duration::from_millis(500));
    }
    false
}

fn run_watch(cfg: &Config) -> Result<(), String> {
    let tools_dir = find_tools_dir(cfg.tools_dir.as_deref())?;
    let dest_dir = resolve_dest_dir(cfg)?;
    let watch_dir = cfg.watch_dir.clone().unwrap_or_else(default_downloads_dir);
    if !watch_dir.is_dir() {
        return Err(format!("Folder pantauan tidak ditemukan: {}", watch_dir.display()));
    }

    let started = SystemTime::now();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    if let Ok(entries) = fs::read_dir(&watch_dir) {
        for e in entries.flatten() {
            seen.insert(e.path());
        }
    }

    if cfg.json_mode {
        emit_json(json!({
            "event": "watch_ready",
            "watchDir": watch_dir,
            "destDir": dest_dir,
            "format": cfg.format,
            "once": cfg.once
        }));
    } else {
        println!("Memantau folder: {}", watch_dir.display());
        println!("Folder tujuan  : {}", dest_dir.display());
        println!("Format output  : {}", cfg.format.to_ascii_uppercase());
        println!("Silakan klik Download di akun Suno. Menunggu file audio baru...");
    }

    loop {
        if let Ok(entries) = fs::read_dir(&watch_dir) {
            for e in entries.flatten() {
                let path = e.path();
                if seen.contains(&path) || !path.is_file() || !is_audio_file(&path) {
                    continue;
                }
                let Ok(meta) = fs::metadata(&path) else { continue };
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                if modified < started {
                    seen.insert(path);
                    continue;
                }
                if !wait_until_stable(&path) {
                    continue;
                }
                seen.insert(path.clone());

                let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                if cfg.json_mode {
                    emit_json(json!({ "event": "found", "source": path, "title": stem }));
                } else {
                    println!("File baru ditemukan: {}", path.display());
                }

                let tmp_dir = dest_dir.join(format!(".suno-tmp-{}", std::process::id()));
                let _ = fs::remove_dir_all(&tmp_dir);
                if let Err(err) = fs::create_dir_all(&tmp_dir) {
                    emit_error(cfg.json_mode, &format!("Gagal membuat folder sementara: {err}"));
                    continue;
                }

                let out_tmp = tmp_dir.join(format!("{}.{}", safe_name(&stem, "Suno Track", 140), cfg.format));
                emit_status(cfg.json_mode, "convert", &format!("Mengonversi ke {}...", cfg.format.to_ascii_uppercase()));
                let res = convert_with_ffmpeg(
                    &tools_dir,
                    &path,
                    None,
                    &out_tmp,
                    &cfg.format,
                    &cfg.quality,
                    cfg.tags,
                    Some(&stem),
                    None,
                )
                .and_then(|_| move_unique(&out_tmp, &dest_dir));
                let _ = fs::remove_dir_all(&tmp_dir);

                match res {
                    Ok(final_path) => {
                        let size = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
                        if cfg.json_mode {
                            emit_json(json!({
                                "event": "done",
                                "source": path,
                                "path": final_path,
                                "size": size,
                                "format": cfg.format
                            }));
                        } else {
                            println!("Tersimpan: {} ({:.2} MB)", final_path.display(), size as f64 / 1_048_576.0);
                        }
                        if cfg.once {
                            return Ok(());
                        }
                    }
                    Err(err) => {
                        emit_error(cfg.json_mode, &err);
                        if cfg.once {
                            return Err(err);
                        }
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(750));
    }
}

fn run_download(cfg: &Config) -> Result<PathBuf, String> {
    let url = match &cfg.url {
        Some(u) => {
            if !is_suno_url(u) {
                return Err(format!("Link bukan URL Suno yang didukung: {u}"));
            }
            u.clone()
        }
        None => {
            emit_status(cfg.json_mode, "clipboard", "Membaca link Suno dari clipboard...");
            let text = read_clipboard()?;
            extract_suno_url_from_text(&text)
                .ok_or("Clipboard tidak berisi link Suno (contoh: https://suno.com/song/...).")?
        }
    };

    let tools_dir = find_tools_dir(cfg.tools_dir.as_deref())?;
    let dest_dir = resolve_dest_dir(cfg)?;

    let tmp_dir = dest_dir.join(format!(".suno-tmp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("Gagal membuat folder sementara: {e}"))?;

    let result = (|| -> Result<PathBuf, String> {
        emit_status(cfg.json_mode, "resolve", "Mengambil info lagu dari Suno...");
        let want_video = cfg.format == "mp4";
        let meta = resolve(&url, want_video)?;

        if cfg.json_mode {
            emit_json(json!({
                "event": "meta",
                "id": meta.id,
                "title": meta.title,
                "uploader": meta.uploader,
                "duration": meta.duration,
                "url": url,
                "format": cfg.format,
            }));
        } else {
            println!("Judul  : {}", meta.title);
            println!("Kreator: {}", meta.uploader);
            println!("Format : {}", cfg.format.to_ascii_uppercase());
        }

        let raw_path = tmp_dir.join(format!("suno_raw.{}", meta.src_ext));
        download_file(&meta.media_url, &raw_path, cfg.json_mode)?;

        let cover_path = if cfg.tags && cfg.format != "wav" && !want_video {
            meta.thumbnail_url.as_deref().and_then(|u| {
                let p = tmp_dir.join("cover.img");
                fetch_thumbnail(u, &p).then_some(p)
            })
        } else {
            None
        };

        emit_status(cfg.json_mode, "convert", &format!("Mengonversi ke {}...", cfg.format.to_ascii_uppercase()));
        let out_tmp = tmp_dir.join(format!("{}.{}", safe_name(&meta.title, "Suno Track", 140), cfg.format));
        convert_with_ffmpeg(
            &tools_dir,
            &raw_path,
            cover_path.as_deref(),
            &out_tmp,
            &cfg.format,
            &cfg.quality,
            cfg.tags,
            Some(&meta.title),
            Some(&meta.uploader),
        )?;

        move_unique(&out_tmp, &dest_dir)
    })();

    let _ = fs::remove_dir_all(&tmp_dir);
    result
}

fn main() -> ExitCode {
    let cfg = match parse_args() {
        Ok(Some(c)) => c,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            emit_error(false, &e);
            return ExitCode::FAILURE;
        }
    };

    if cfg.watch {
        return match run_watch(&cfg) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                emit_error(cfg.json_mode, &e);
                ExitCode::FAILURE
            }
        };
    }

    match run_download(&cfg) {
        Ok(path) => {
            let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if cfg.json_mode {
                emit_json(json!({
                    "event": "done",
                    "path": path,
                    "size": size,
                    "format": cfg.format,
                }));
            } else {
                println!("Selesai: {} ({:.2} MB)", path.display(), size as f64 / 1_048_576.0);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            emit_error(cfg.json_mode, &e);
            ExitCode::FAILURE
        }
    }
}
