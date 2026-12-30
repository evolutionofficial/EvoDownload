# Evo Download — Web App (Cloudflare + Backend Streaming)

Versi Web App responsif (nyaman di **HP** maupun desktop) untuk menjalankan **Evo Download** dari mana saja tanpa install aplikasi/APK.

File audio/video **tidak disimpan di Cloudflare maupun di server** — backend hanya mengalirkan (*stream*) file langsung ke browser pengguna lalu menghapus file sementaranya.

## Struktur

- `public/` — UI Web App responsif HP (`index.html`, `style.css`, `app.js`)
- `worker.js` — Cloudflare Worker yang menyajikan `public/` dan meneruskan `/api/*` ke backend dengan rate-limit & dukungan Turnstile
- `wrangler.jsonc` — konfigurasi deploy Cloudflare Workers + Static Assets
- `backend/server.mjs` — server HTTP Node.js ringan (tanpa `npm install`!) yang menjalankan `yt-dlp` & `ffmpeg`
- `backend/Dockerfile` — siap dipakai untuk VPS Docker atau Cloudflare Containers

## 1. Jalankan Backend

### Di PC Windows ini (memakai `D:\EvoDownload\tools\` yang sudah ada)
```powershell
node D:\EvoDownload\web\backend\server.mjs
```
Buka `http://localhost:8787` di browser untuk mengetes langsung.

### Di VPS Linux / Docker
```bash
docker build -t evo-download-backend D:\EvoDownload\web\backend
docker run -d -p 8787:8787 -e BACKEND_API_KEY="rahasia-panjang" evo-download-backend
```

## 2. Hubungkan ke Internet dengan Cloudflare

1. **Ekspos backend** lewat **Cloudflare Tunnel (`cloudflared`)**:
   ```powershell
   cloudflared tunnel --url http://localhost:8787
   ```
   *(Atau buat Named Tunnel ke domain sendiri agar URL tidak berubah.)*
2. **Deploy frontend + API proxy ke Cloudflare Workers**:
   ```powershell
   cd D:\EvoDownload\web
   wrangler login
   wrangler secret put BACKEND_URL       # isi URL https dari Cloudflare Tunnel / VPS
   wrangler secret put BACKEND_API_KEY   # opsional, samakan dengan env backend
   wrangler deploy
   ```
3. **Opsional — Cloudflare Turnstile (anti-bot untuk web publik)**:
   - Buat widget Turnstile di dashboard Cloudflare.
   - Set secret/var di Worker:
     ```powershell
     wrangler secret put TURNSTILE_SECRET_KEY
     wrangler secret put TURNSTILE_SITE_KEY
     ```
   Frontend otomatis menampilkan widget Turnstile begitu `TURNSTILE_SITE_KEY` terpasang.
