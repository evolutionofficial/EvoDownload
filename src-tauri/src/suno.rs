//! Custom extractor untuk Suno (`suno.com`, `suno.ai`, `cdn*.suno.ai`, dan `*.cloudfront.net`).
//! Mengambil metadata dari halaman + API clip publik Suno, mengunduh stream audio asli via HTTP (`ureq`),
//! lalu mengonversi dan menyematkan tag menggunakan `ffmpeg` dari folder `tools`.

use crate::platform::{self, bin};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ureq::ResponseExt;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub struct SunoMeta {
    pub id: String,
    pub title: String,
    pub uploader: String,
    pub duration: Option<f64>,
    pub media_url: String,
    pub thumbnail_url: Option<String>,
    pub src_ext: String,
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.split('@').next_back()?.split(':').next()?;
    Some(host)
}

pub fn is_suno_url(url: &str) -> bool {
    let Some(h) = host_of(url) else { return false };
    let h = h.to_ascii_lowercase();
    matches!(
        h.as_str(),
        "suno.com" | "www.suno.com" | "suno.ai" | "www.suno.ai" | "app.suno.ai" | "cdn1.suno.ai" | "cdn2.suno.ai"
    ) || h.ends_with(".suno.com")
        || h.ends_with(".suno.ai")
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
    if &header[0..3] == b"ID3" || (header[0] == 0xFF && (header[1] & 0xE0) == 0xE0) {
        return true;
    }
    if &header[4..8] == b"ftyp" {
        return true;
    }
    if &header[0..4] == b"RIFF" && &header[8..12] == b"WAVE" {
        return true;
    }
    if &header[0..4] == b"fLaC" || &header[0..4] == b"OggS" {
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

/// Cari semua URL media audio/video yang mengarah ke host CloudFront atau CDN Suno di dalam HTML.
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

fn fetch_clip_api(agent: &ureq::Agent, uuid: &str) -> Option<Value> {
    let url = format!("https://studio-api.prod.suno.com/api/clip/{uuid}");
    let mut resp = agent
        .get(&url)
        .header("User-Agent", UA)
        .header("Accept", "application/json")
        .call()
        .ok()?;
    let text = resp.body_mut().with_config().limit(2 * 1024 * 1024).read_to_string().ok()?;
    serde_json::from_str::<Value>(&text).ok()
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

fn make_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .max_redirects(5)
        .build()
        .into()
}

pub fn resolve(url: &str, want_video: bool) -> Result<SunoMeta, String> {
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
                "Link Suno ini tidak menyediakan file video MP4. Pilih format audio (WAV/MP3/FLAC/M4A).".to_string()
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

fn safe_file_stem(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .take(140)
        .collect();
    let n = n.trim().trim_end_matches('.').trim().to_string();
    if n.is_empty() { "Suno Track".into() } else { n }
}

fn download_file(
    url: &str,
    dest: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64, Option<u64>, f64, Option<u64>),
) -> Result<bool, String> {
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
        if cancel.load(Ordering::SeqCst) {
            return Ok(true);
        }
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
                    "Audio Suno ini dilindungi enkripsi DRM. Unduh file resminya dari akun Suno (lalu konversi ke WAV dengan suno-engine --watch)."
                        .into(),
                );
            }
        }
        file.write_all(&buf[..n]).map_err(|e| format!("Gagal menulis file: {e}"))?;
        downloaded += n as u64;

        if last_emit.elapsed() >= Duration::from_millis(250) {
            let secs = started.elapsed().as_secs_f64().max(0.001);
            let speed = downloaded as f64 / secs;
            let eta = total
                .filter(|&t| t > downloaded && speed > 1.0)
                .map(|t| ((t - downloaded) as f64 / speed).round() as u64);
            on_progress(downloaded, total, speed, eta);
            last_emit = Instant::now();
        }
    }
    file.flush().map_err(|e| format!("Gagal menyelesaikan file: {e}"))?;
    if downloaded == 0 {
        return Err("File audio Suno yang diterima kosong.".into());
    }
    on_progress(downloaded, Some(total.unwrap_or(downloaded)), 0.0, Some(0));
    Ok(false)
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

pub fn run_download(
    tools_dir: &Path,
    tmp_dir: &Path,
    url: &str,
    format: &str,
    quality: &str,
    tags: bool,
    cancel: Arc<AtomicBool>,
    mut on_event: impl FnMut(&'static str, Value),
    mut on_pid: impl FnMut(Option<u32>),
) -> Result<Option<PathBuf>, String> {
    let want_video = format == "mp4";
    let meta = resolve(url, want_video)?;
    if cancel.load(Ordering::SeqCst) {
        return Ok(None);
    }

    on_event(
        "meta",
        json!({
            "id": meta.id,
            "title": meta.title,
            "uploader": meta.uploader,
            "duration": meta.duration,
        }),
    );

    let raw_path = tmp_dir.join(format!("suno_raw.{}", meta.src_ext));
    let cancelled = download_file(&meta.media_url, &raw_path, &cancel, |dl, total, speed, eta| {
        on_event(
            "progress",
            json!({
                "downloaded_bytes": dl,
                "total_bytes": total,
                "total_bytes_estimate": total,
                "speed": speed,
                "eta": eta,
            }),
        );
    })?;
    if cancelled {
        return Ok(None);
    }

    let cover_path = if tags && format != "wav" && !want_video {
        meta.thumbnail_url.as_deref().and_then(|u| {
            let p = tmp_dir.join("cover.img");
            fetch_thumbnail(u, &p).then_some(p)
        })
    } else {
        None
    };

    let out_path = tmp_dir.join(format!("{}.{}", safe_file_stem(&meta.title), format));
    let ffmpeg = tools_dir.join(bin("ffmpeg"));
    let mut cmd = Command::new(&ffmpeg);
    platform::prepare(&mut cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .args(["-y", "-i"])
        .arg(&raw_path);

    if let Some(cover) = &cover_path {
        cmd.arg("-i").arg(cover);
    }

    match format {
        "mp3" => {
            let bitrate = if quality == "192" { "192k" } else { "320k" };
            cmd.args(["-map", "0:a:0"]);
            if cover_path.is_some() {
                cmd.args(["-map", "1:0", "-c:v", "mjpeg", "-disposition:v:0", "attached_pic"]);
            }
            cmd.args(["-c:a", "libmp3lame", "-b:a", bitrate, "-id3v2_version", "3"]);
        }
        "wav" => {
            cmd.args(["-map", "0:a:0", "-c:a", "pcm_s16le"]);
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
        cmd.args(["-metadata", &format!("title={}", meta.title)])
            .args(["-metadata", &format!("artist={}", meta.uploader)]);
    }
    cmd.arg(&out_path);

    let child = cmd.spawn().map_err(|e| format!("ffmpeg tidak bisa dijalankan: {e}"))?;
    on_pid(Some(child.id()));
    let output = child.wait_with_output().map_err(|e| format!("ffmpeg gagal: {e}"))?;
    on_pid(None);

    if cancel.load(Ordering::SeqCst) {
        return Ok(None);
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("ffmpeg gagal mengolah file Suno.");
        return Err(msg.to_string());
    }

    Ok(Some(out_path))
}
