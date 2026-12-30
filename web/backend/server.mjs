import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT_DIR = path.resolve(__dirname, '..', '..');
const TOOLS_DIR = process.env.TOOLS_DIR || (fs.existsSync(path.join(ROOT_DIR, 'tools')) ? path.join(ROOT_DIR, 'tools') : '');
const PORT = Number(process.env.PORT || 8787);
const API_KEY = process.env.BACKEND_API_KEY || '';
const ALLOWED_ORIGIN = process.env.ALLOWED_ORIGIN || '*';
const MAX_CONCURRENT = Math.max(1, Number(process.env.MAX_CONCURRENT || 3));

const isWin = process.platform === 'win32';
const bin = (name) => {
  const file = isWin ? `${name}.exe` : name;
  if (TOOLS_DIR && fs.existsSync(path.join(TOOLS_DIR, file))) return path.join(TOOLS_DIR, file);
  return file;
};

const YTDLP = bin('yt-dlp');
const FFMPEG = bin('ffmpeg');
const NODE_BIN = bin('node');

let activeJobs = 0;

function corsHeaders(req) {
  const origin = req.headers.origin || '*';
  const allow = ALLOWED_ORIGIN === '*' ? origin : ALLOWED_ORIGIN;
  return {
    'Access-Control-Allow-Origin': allow,
    'Access-Control-Allow-Methods': 'GET, POST, OPTIONS',
    'Access-Control-Allow-Headers': 'Content-Type, Authorization, X-Api-Key',
    'Vary': 'Origin',
  };
}

function sendJson(req, res, status, data) {
  const body = JSON.stringify(data);
  res.writeHead(status, {
    ...corsHeaders(req),
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
  });
  res.end(body);
}

function checkAuth(req) {
  if (!API_KEY) return true;
  const header = req.headers['x-api-key'] || '';
  const auth = req.headers.authorization || '';
  return header === API_KEY || auth === `Bearer ${API_KEY}`;
}

function checkUrl(raw) {
  try {
    const u = new URL(raw);
    if (u.protocol !== 'http:' && u.protocol !== 'https:') return null;
    // Tolak host lokal/privat dasar untuk mencegah SSRF.
    const h = u.hostname.toLowerCase();
    if (h === 'localhost' || h === '127.0.0.1' || h === '0.0.0.0' || h === '::1' || h.endsWith('.local')) {
      return null;
    }
    return u.toString();
  } catch {
    return null;
  }
}

function safeFilename(name, ext) {
  const cleaned = String(name || 'audio')
    .replace(/[<>:"/\\|?*\x00-\x1f]/g, '_')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 120);
  const base = cleaned || 'audio';
  return `${base}.${ext}`;
}

function baseYtdlpArgs() {
  const args = ['--ignore-config', '--encoding', 'utf-8', '--socket-timeout', '20', '--no-playlist'];
  if (TOOLS_DIR && fs.existsSync(path.join(TOOLS_DIR, isWin ? 'ffmpeg.exe' : 'ffmpeg'))) {
    args.push('--ffmpeg-location', TOOLS_DIR);
  }
  if (fs.existsSync(NODE_BIN)) {
    args.push('--js-runtimes', `node:${NODE_BIN}`);
  }
  return args;
}

function readBody(req, limit = 64 * 1024) {
  return new Promise((resolve, reject) => {
    let size = 0;
    const chunks = [];
    req.on('data', (c) => {
      size += c.length;
      if (size > limit) {
        reject(new Error('Body terlalu besar'));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    req.on('error', reject);
  });
}

function lastError(stderr) {
  const lines = String(stderr || '').split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  return [...lines].reverse().find((l) => l.startsWith('ERROR')) || lines.at(-1) || 'Gagal memproses link.';
}

function runProcess(cmd, args, timeoutMs = 60_000) {
  return new Promise((resolve) => {
    const child = spawn(cmd, args, { windowsHide: true });
    let stdout = '';
    let stderr = '';
    const timer = setTimeout(() => {
      try { child.kill('SIGKILL'); } catch {}
    }, timeoutMs);
    child.stdout.on('data', (d) => (stdout += d.toString('utf8')));
    child.stderr.on('data', (d) => (stderr += d.toString('utf8')));
    child.on('error', (err) => {
      clearTimeout(timer);
      resolve({ ok: false, stdout, stderr: err.message });
    });
    child.on('close', (code) => {
      clearTimeout(timer);
      resolve({ ok: code === 0, stdout, stderr });
    });
  });
}

function mimeFor(fmt) {
  switch (fmt) {
    case 'mp3': return 'audio/mpeg';
    case 'wav': return 'audio/wav';
    case 'flac': return 'audio/flac';
    case 'm4a': return 'audio/mp4';
    case 'mp4': return 'video/mp4';
    default: return 'application/octet-stream';
  }
}

async function handleHealth(req, res) {
  const r = await runProcess(YTDLP, ['--version'], 10_000);
  sendJson(req, res, 200, {
    ok: r.ok,
    ytdlp: r.ok ? r.stdout.trim() : null,
    ffmpeg: FFMPEG,
    activeJobs,
    maxConcurrent: MAX_CONCURRENT,
  });
}

async function handleInfo(req, res) {
  if (!checkAuth(req)) return sendJson(req, res, 401, { error: 'Unauthorized' });
  let payload;
  try {
    payload = JSON.parse(await readBody(req));
  } catch {
    return sendJson(req, res, 400, { error: 'JSON tidak valid.' });
  }
  const url = checkUrl(payload?.url || '');
  if (!url) return sendJson(req, res, 400, { error: 'Link tidak valid.' });

  const args = [...baseYtdlpArgs(), '-J', '--no-warnings', '--', url];
  const r = await runProcess(YTDLP, args, 45_000);
  if (!r.ok) {
    return sendJson(req, res, 400, { error: lastError(r.stderr) });
  }
  try {
    const info = JSON.parse(r.stdout);
    sendJson(req, res, 200, {
      id: info.id || '',
      title: info.title || url,
      uploader: info.uploader || info.channel || info.creator || '',
      duration: info.duration || null,
      thumbnail: info.thumbnail || null,
      extractor: info.extractor_key || info.extractor || '',
      webpage_url: info.webpage_url || url,
    });
  } catch {
    sendJson(req, res, 500, { error: 'Gagal membaca info media.' });
  }
}

async function handleDownload(req, res, searchParams) {
  if (!checkAuth(req)) return sendJson(req, res, 401, { error: 'Unauthorized' });
  const url = checkUrl(searchParams.get('url') || '');
  if (!url) return sendJson(req, res, 400, { error: 'Link tidak valid.' });

  const format = (searchParams.get('format') || 'mp3').toLowerCase();
  if (!['mp3', 'wav', 'flac', 'm4a', 'mp4'].includes(format)) {
    return sendJson(req, res, 400, { error: 'Format tidak didukung.' });
  }
  const quality = searchParams.get('quality') || (format === 'mp3' ? '320' : 'best');
  const requestedTitle = searchParams.get('title') || '';

  if (activeJobs >= MAX_CONCURRENT) {
    return sendJson(req, res, 429, { error: 'Server sedang sibuk. Coba beberapa saat lagi.' });
  }

  activeJobs++;
  const tmpDir = path.join(os.tmpdir(), `evo-web-${randomUUID()}`);
  fs.mkdirSync(tmpDir, { recursive: true });
  const cleanup = () => {
    try { fs.rmSync(tmpDir, { recursive: true, force: true }); } catch {}
  };

  try {
    const args = [
      ...baseYtdlpArgs(),
      '--windows-filenames',
      '--no-mtime',
      '--no-warnings',
      '--concurrent-fragments', '4',
      '--print', 'after_move:EVOFILE%(filepath)j',
      '-P', tmpDir,
      '-o', '%(title).120B.%(ext)s',
    ];

    if (format === 'mp4') {
      const sort = quality === '1080'
        ? 'res:1080,vcodec:h264,acodec:aac'
        : quality === '720'
          ? 'res:720,vcodec:h264,acodec:aac'
          : 'res,fps,ext:mp4:m4a';
      args.push('-f', 'bv*+ba/b', '-S', sort, '--merge-output-format', 'mp4', '--remux-video', 'mp4');
    } else {
      args.push('-f', 'ba/b', '-x', '--audio-format', format);
      if (format === 'mp3') {
        args.push('--audio-quality', quality === '192' ? '192K' : '320K');
      }
      if (format !== 'wav') {
        args.push('--embed-metadata');
      }
    }

    args.push('--', url);
    const r = await runProcess(YTDLP, args, 300_000);
    if (!r.ok) {
      cleanup();
      return sendJson(req, res, 400, { error: lastError(r.stderr) });
    }

    const line = r.stdout.split(/\r?\n/).find((l) => l.startsWith('EVOFILE'));
    let filePath = null;
    if (line) {
      try { filePath = JSON.parse(line.slice('EVOFILE'.length)); } catch {}
    }
    if (!filePath || !fs.existsSync(filePath)) {
      const files = fs.readdirSync(tmpDir).map((f) => path.join(tmpDir, f)).filter((f) => fs.statSync(f).isFile());
      filePath = files[0] || null;
    }
    if (!filePath || !fs.existsSync(filePath)) {
      cleanup();
      return sendJson(req, res, 500, { error: 'File hasil unduhan tidak ditemukan.' });
    }

    const stat = fs.statSync(filePath);
    const stem = requestedTitle || path.parse(filePath).name;
    const downloadName = safeFilename(stem, format);
    const asciiFallback = downloadName.replace(/[^\x20-\x7E]/g, '_');

    res.writeHead(200, {
      ...corsHeaders(req),
      'Content-Type': mimeFor(format),
      'Content-Length': stat.size,
      'Content-Disposition': `attachment; filename="${asciiFallback}"; filename*=UTF-8''${encodeURIComponent(downloadName)}`,
      'Cache-Control': 'no-store',
    });

    const stream = fs.createReadStream(filePath);
    stream.on('error', () => {
      cleanup();
      res.destroy();
    });
    res.on('close', cleanup);
    stream.pipe(res);
  } catch (err) {
    cleanup();
    sendJson(req, res, 500, { error: err?.message || 'Terjadi kesalahan server.' });
  } finally {
    activeJobs = Math.max(0, activeJobs - 1);
  }
}

const PUBLIC_DIR = path.resolve(__dirname, '..', 'public');

function serveStatic(req, res, pathname) {
  const rel = pathname === '/' ? 'index.html' : pathname.replace(/^\/+/, '');
  const full = path.resolve(PUBLIC_DIR, rel);
  if (!full.startsWith(PUBLIC_DIR) || !fs.existsSync(full) || !fs.statSync(full).isFile()) {
    return false;
  }
  const ext = path.extname(full).toLowerCase();
  const types = {
    '.html': 'text/html; charset=utf-8',
    '.css': 'text/css; charset=utf-8',
    '.js': 'application/javascript; charset=utf-8',
    '.svg': 'image/svg+xml',
    '.png': 'image/png',
    '.json': 'application/json; charset=utf-8',
  };
  res.writeHead(200, { 'Content-Type': types[ext] || 'application/octet-stream' });
  fs.createReadStream(full).pipe(res);
  return true;
}

const server = http.createServer(async (req, res) => {
  const u = new URL(req.url || '/', `http://${req.headers.host || 'localhost'}`);
  if (req.method === 'OPTIONS') {
    res.writeHead(204, corsHeaders(req));
    return res.end();
  }
  if (u.pathname === '/api/health' && req.method === 'GET') {
    return handleHealth(req, res);
  }
  if (u.pathname === '/api/info' && req.method === 'POST') {
    return handleInfo(req, res);
  }
  if (u.pathname === '/api/download' && req.method === 'GET') {
    return handleDownload(req, res, u.searchParams);
  }
  if (req.method === 'GET' && serveStatic(req, res, u.pathname)) {
    return;
  }
  sendJson(req, res, 404, { error: 'Endpoint tidak ditemukan.' });
});

server.listen(PORT, '0.0.0.0', () => {
  console.log(`Evo Download Web Backend aktif di http://0.0.0.0:${PORT}`);
  console.log(`yt-dlp : ${YTDLP}`);
  console.log(`ffmpeg : ${FFMPEG}`);
});
