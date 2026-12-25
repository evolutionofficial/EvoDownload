#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;

const NO_WINDOW: u32 = 0x0800_0000;

struct Proc {
    pid: u32,
    tmp: Option<PathBuf>,
    cancelled: bool,
}

#[derive(Default)]
struct Jobs(Mutex<HashMap<String, Proc>>);

/// Menjaga dua lagu berjudul sama tidak saling menimpa saat dipindah bersamaan.
static MOVE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    id: String,
    url: String,
    folder: String,
    subfolder: Option<String>,
    format: String,
    quality: String,
    tags: bool,
}

#[derive(Serialize, Clone)]
struct JobEvent {
    id: String,
    kind: &'static str,
    data: Value,
}

/// Cari folder `tools` di samping exe, atau di folder induknya (saat dev).
fn tools_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    exe.ancestors()
        .skip(1)
        .map(|p| p.join("tools"))
        .find(|p| p.join("yt-dlp.exe").is_file())
        .ok_or_else(|| "Folder tools berisi yt-dlp.exe tidak ditemukan di samping aplikasi.".into())
}

fn ytdlp() -> Result<Command, String> {
    let dir = tools_dir()?;
    let mut c = Command::new(dir.join("yt-dlp.exe"));
    c.creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(["--ignore-config", "--encoding", "utf-8", "--socket-timeout", "20"])
        .arg("--ffmpeg-location")
        .arg(&dir);
    let node = dir.join("node.exe");
    c.arg("--js-runtimes");
    c.arg(if node.is_file() { format!("node:{}", node.display()) } else { "node".into() });
    Ok(c)
}

fn check_url(url: &str) -> Result<(), String> {
    if url.starts_with("https://") || url.starts_with("http://") {
        Ok(())
    } else {
        Err("Link tidak valid.".into())
    }
}

fn kill_tree(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Jalankan proses, kirim tiap baris stdout ke `on_line`. Hasil: (sukses, dibatalkan, stderr).
fn run(
    app: &AppHandle,
    id: &str,
    mut cmd: Command,
    tmp: Option<PathBuf>,
    mut on_line: impl FnMut(&str),
) -> Result<(bool, bool, String), String> {
    let jobs = app.state::<Jobs>();
    let mut child = {
        let mut map = jobs.0.lock().unwrap();
        let child = cmd.spawn().map_err(|e| format!("yt-dlp tidak bisa dijalankan: {e}"))?;
        map.insert(id.into(), Proc { pid: child.id(), tmp, cancelled: false });
        child
    };
    let mut err = child.stderr.take().unwrap();
    let err_thread = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        String::from_utf8_lossy(&b).into_owned()
    });
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut buf = Vec::new();
    while matches!(out.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
        on_line(String::from_utf8_lossy(&buf).trim());
        buf.clear();
    }
    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
    let cancelled = jobs.0.lock().unwrap().remove(id).is_some_and(|p| p.cancelled);
    Ok((ok, cancelled, err_thread.join().unwrap_or_default()))
}

fn last_error(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .find(|l| l.starts_with("ERROR"))
        .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("yt-dlp berhenti tanpa pesan.")
        .to_string()
}

fn safe_name(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .take(100)
        .collect();
    let n = n.trim().trim_end_matches('.').trim().to_string();
    if n.is_empty() { "Playlist".into() } else { n }
}

fn move_unique(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    let _g = MOVE_LOCK.lock().unwrap();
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

fn download(app: &AppHandle, job: &Job) -> Result<Option<PathBuf>, String> {
    check_url(&job.url)?;
    if job.id.is_empty() || !job.id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("ID antrean tidak valid.".into());
    }
    let mut dir = PathBuf::from(&job.folder);
    if !dir.is_absolute() {
        return Err("Folder simpan tidak valid.".into());
    }
    if let Some(s) = &job.subfolder {
        dir.push(safe_name(s));
    }
    // Kerja di folder sementara, supaya batal/gagal tidak meninggalkan file setengah jadi.
    let tmp = dir.join(format!(".evo-{}", job.id));
    fs::create_dir_all(&tmp).map_err(|e| format!("Folder simpan tidak bisa dipakai: {e}"))?;

    let mut c = ytdlp()?;
    c.args(["--no-playlist", "--windows-filenames", "--no-mtime", "--newline", "--progress"])
        .args(["--progress-delta", "0.3", "--concurrent-fragments", "4"])
        .args(["--progress-template", "download:EVOPROG%(progress.{downloaded_bytes,total_bytes,total_bytes_estimate,speed,eta})j"])
        .args(["--print", "before_dl:EVOMETA%(.{id,title,uploader,duration})j"])
        .args(["--print", "after_move:EVOFILE%(filepath)j"])
        .arg("-P")
        .arg(&tmp)
        .args(["-o", "%(title).140B.%(ext)s"]);
    match job.format.as_str() {
        "mp4" => {
            let sort = match job.quality.as_str() {
                "1080" => "res:1080,vcodec:h264,acodec:aac",
                "720" => "res:720,vcodec:h264,acodec:aac",
                _ => "res,fps,ext:mp4:m4a",
            };
            c.args(["-f", "bv*+ba/b", "-S", sort, "--merge-output-format", "mp4", "--remux-video", "mp4"]);
        }
        f @ ("mp3" | "wav" | "flac" | "m4a") => {
            c.args(["-f", "ba/b", "-x", "--audio-format", f]);
            if f == "mp3" {
                c.args(["--audio-quality", if job.quality == "192" { "192K" } else { "320K" }]);
            }
        }
        _ => return Err("Format tidak dikenal.".into()),
    }
    if job.tags && job.format != "wav" {
        c.args(["--embed-metadata", "--embed-thumbnail", "--convert-thumbnails", "jpg"]);
    }
    c.arg("--").arg(&job.url);

    let mut file: Option<PathBuf> = None;
    let send = |kind, data| {
        let _ = app.emit("job", JobEvent { id: job.id.clone(), kind, data });
    };
    let res = run(app, &job.id, c, Some(tmp.clone()), |line| {
        let parse = |s: &str| serde_json::from_str::<Value>(s).unwrap_or(Value::Null);
        if let Some(s) = line.strip_prefix("EVOPROG") {
            send("progress", parse(s));
        } else if let Some(s) = line.strip_prefix("EVOMETA") {
            send("meta", parse(s));
        } else if let Some(s) = line.strip_prefix("EVOFILE") {
            file = parse(s).as_str().map(PathBuf::from);
        }
    });
    let out = match res {
        Ok((_, true, _)) => Ok(None),
        Ok((true, _, err)) => match &file {
            Some(f) => move_unique(f, &dir).map(Some),
            None => Err(last_error(&err)),
        },
        Ok((false, _, err)) => Err(last_error(&err)),
        Err(e) => Err(e),
    };
    let _ = fs::remove_dir_all(&tmp);
    out
}

#[tauri::command]
fn start_job(app: AppHandle, job: Job) {
    std::thread::spawn(move || {
        let (kind, data) = match download(&app, &job) {
            Ok(Some(p)) => {
                let size = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                ("done", json!({ "path": p, "size": size }))
            }
            Ok(None) => ("cancelled", Value::Null),
            Err(e) => ("error", json!(e)),
        };
        let _ = app.emit("job", JobEvent { id: job.id, kind, data });
    });
}

#[tauri::command(async)]
fn cancel_job(jobs: State<Jobs>, id: String) {
    let mut map = jobs.0.lock().unwrap();
    if let Some(p) = map.get_mut(&id) {
        p.cancelled = true;
        kill_tree(p.pid);
    }
}

fn collect(v: &Value, out: &mut Vec<Value>) {
    for e in v["entries"].as_array().into_iter().flatten() {
        if e["entries"].is_array() {
            collect(e, out);
        } else if let Some(url) = e["url"].as_str().or(e["webpage_url"].as_str()) {
            out.push(json!({
                "url": url, "id": e["id"], "title": e["title"], "duration": e["duration"],
                "views": e["view_count"],
                "uploader": e["uploader"].as_str().or(e["channel"].as_str()),
            }));
        }
    }
}

/// Buka satu link playlist/channel menjadi daftar video.
#[tauri::command(async)]
fn expand(app: AppHandle, id: String, url: String) -> Result<Value, String> {
    check_url(&url)?;
    list_videos(&app, &id, &url)
}

#[tauri::command(async)]
fn search(app: AppHandle, id: String, query: String, count: u32) -> Result<Value, String> {
    list_videos(&app, &id, &format!("ytsearch{}:{query}", count.clamp(1, 200)))
}

/// Jendela YouTube asli, untuk video yang pemiliknya melarang pemutaran di luar YouTube.
#[tauri::command(async)]
fn open_youtube(app: AppHandle, video: String) -> Result<(), String> {
    if video.is_empty() || !video.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("Video tidak valid.".into());
    }
    let url: tauri::Url = format!("https://www.youtube.com/watch?v={video}").parse().unwrap();
    if let Some(w) = app.get_webview_window("youtube") {
        w.navigate(url).map_err(|e| e.to_string())?;
        return w.set_focus().map_err(|e| e.to_string());
    }
    WebviewWindowBuilder::new(&app, "youtube", WebviewUrl::External(url))
        .title("YouTube")
        .inner_size(1100.0, 720.0)
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn list_videos(app: &AppHandle, id: &str, target: &str) -> Result<Value, String> {
    let mut c = ytdlp()?;
    c.args(["--flat-playlist", "--yes-playlist", "-J", "--"]).arg(target);
    let mut text = String::new();
    let (ok, cancelled, err) = run(app, id, c, None, |l| {
        if l.starts_with('{') {
            text = l.into();
        }
    })?;
    if cancelled {
        return Err("Dibatalkan".into());
    }
    if !ok && text.is_empty() {
        return Err(last_error(&err));
    }
    let v: Value = serde_json::from_str(&text).map_err(|_| last_error(&err))?;
    let mut items = Vec::new();
    collect(&v, &mut items);
    Ok(json!({ "title": v["title"], "items": items }))
}

fn config_file(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_config_dir().map_err(|e| e.to_string())?.join("config.json"))
}

#[tauri::command]
fn load_config(app: AppHandle) -> Value {
    let mut v = config_file(&app)
        .ok()
        .and_then(|f| fs::read_to_string(f).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if v["folder"].as_str().unwrap_or("").is_empty() {
        let base = app.path().audio_dir().or_else(|_| app.path().home_dir()).unwrap_or_default();
        v["folder"] = json!(base.join("Evo Download"));
    }
    v
}

#[tauri::command]
fn save_config(app: AppHandle, config: Value) -> Result<(), String> {
    let f = config_file(&app)?;
    fs::create_dir_all(f.parent().unwrap()).map_err(|e| e.to_string())?;
    fs::write(f, config.to_string()).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn pick_folder(app: AppHandle, window: tauri::WebviewWindow, current: String) -> Option<PathBuf> {
    let mut d = app.dialog().file().set_parent(&window).set_title("Pilih folder simpan");
    if Path::new(&current).is_dir() {
        d = d.set_directory(current);
    }
    d.blocking_pick_folder()?.into_path().ok()
}

#[tauri::command]
fn open_folder(path: String) -> Result<(), String> {
    fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    Command::new("explorer").arg(path).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
fn reveal(path: String) -> Result<(), String> {
    if !Path::new(&path).is_file() {
        return Err("File sudah dipindah atau dihapus.".into());
    }
    Command::new("explorer")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn engine(update: bool) -> Result<String, String> {
    let dir = tools_dir()?;
    for t in ["ffmpeg.exe", "ffprobe.exe"] {
        if !dir.join(t).is_file() {
            return Err(format!("{t} tidak ada di folder tools."));
        }
    }
    if update {
        let o = ytdlp()?.arg("-U").output().map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(last_error(&String::from_utf8_lossy(&o.stderr)));
        }
    }
    let o = ytdlp()?.arg("--version").output().map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&o.stdout).trim().into())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Jobs::default())
        .invoke_handler(tauri::generate_handler![
            start_job, cancel_job, expand, search, open_youtube, load_config, save_config, pick_folder, open_folder, reveal, engine
        ])
        .on_window_event(|w, e| {
            if w.label() == "main" && matches!(e, tauri::WindowEvent::Destroyed) {
                w.app_handle().exit(0);
            }
        })
        .build(tauri::generate_context!())
        .expect("Evo Download gagal dibuka")
        .run(|app, e| {
            if let tauri::RunEvent::Exit = e {
                let mut map = app.state::<Jobs>().0.lock().unwrap().drain().collect::<Vec<_>>();
                for (_, p) in &map {
                    kill_tree(p.pid);
                }
                std::thread::sleep(std::time::Duration::from_millis(if map.is_empty() { 0 } else { 300 }));
                for (_, p) in map.drain(..) {
                    if let Some(t) = p.tmp {
                        let _ = fs::remove_dir_all(t);
                    }
                }
            }
        });
}
