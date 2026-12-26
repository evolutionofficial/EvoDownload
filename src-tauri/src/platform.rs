//! Semua yang berbeda antara Windows dan macOS.
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const NO_WINDOW: u32 = 0x0800_0000;

    /// Jangan munculkan jendela konsol.
    pub fn prepare(c: &mut Command) {
        c.creation_flags(NO_WINDOW);
    }
    pub fn kill_tree(pid: u32) {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    pub fn open_folder(path: &str) -> io::Result<()> {
        Command::new("explorer").arg(path).spawn().map(|_| ())
    }
    pub fn reveal(path: &str) -> io::Result<()> {
        Command::new("explorer").raw_arg(format!("/select,\"{path}\"")).spawn().map(|_| ())
    }
    /// Cari folder `tools` di samping exe, atau di folder induknya (saat dev).
    pub fn tools_dir(_data: &Path) -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        exe.ancestors().skip(1).map(|p| p.join("tools")).find(|p| p.join("yt-dlp.exe").is_file())
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::sync::Mutex;

    /// Grup proses sendiri, supaya yt-dlp dan ffmpeg bisa dihentikan bersama.
    pub fn prepare(c: &mut Command) {
        c.process_group(0);
    }
    pub fn kill_tree(pid: u32) {
        // TERM dulu agar yt-dlp sempat membersihkan file sementaranya.
        let _ = Command::new("/bin/sh")
            .args(["-c", "kill -TERM -- -$0; sleep 0.4; kill -KILL -- -$0"])
            .arg(pid.to_string())
            .stderr(std::process::Stdio::null())
            .status();
    }
    pub fn open_folder(path: &str) -> io::Result<()> {
        Command::new("/usr/bin/open").arg(path).status().map(|_| ())
    }
    pub fn reveal(path: &str) -> io::Result<()> {
        Command::new("/usr/bin/open").arg("-R").arg(path).status().map(|_| ())
    }
    /// Alat dibawa di dalam .app, lalu disalin ke Application Support saat pertama jalan,
    /// supaya yt-dlp bisa memperbarui dirinya tanpa mengubah isi aplikasi.
    pub fn tools_dir(data: &Path) -> Option<PathBuf> {
        static COPY: Mutex<()> = Mutex::new(());
        let _g = COPY.lock().unwrap();
        let dir = data.join("tools");
        let names = ["ffmpeg", "ffprobe", "node", "yt-dlp"];
        if names.iter().all(|n| dir.join(n).is_file()) {
            return Some(dir);
        }
        let exe = std::env::current_exe().ok()?;
        let src = exe.parent()?.parent()?.join("Resources/tools");
        std::fs::create_dir_all(&dir).ok()?;
        for n in names {
            if !dir.join(n).is_file() {
                let part = dir.join(format!("{n}.part"));
                std::fs::copy(src.join(n), &part).ok()?;
                std::fs::rename(&part, dir.join(n)).ok()?;
            }
        }
        Some(dir)
    }
}

pub use imp::*;

/// Nama file program, misalnya `ffmpeg.exe` di Windows dan `ffmpeg` di Mac.
pub fn bin(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}
