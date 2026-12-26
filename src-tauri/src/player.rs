//! Halaman pemutar di http://localhost. YouTube menolak diputar dari alamat
//! khusus aplikasi (tauri://) di macOS, jadi pemutarnya dibungkus halaman ini.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

const PAGE: &str = include_str!("player.html");

pub fn serve() -> std::io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let mut req = Vec::new();
                let mut buf = [0; 2048];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") && req.len() < 32_768 {
                    match s.read(&mut buf) {
                        Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                        _ => return,
                    }
                }
                let (status, body) = if req.starts_with(b"GET /player?") { ("200 OK", PAGE) } else { ("404 Not Found", "") };
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nReferrer-Policy: strict-origin-when-cross-origin\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    Ok(port)
}
