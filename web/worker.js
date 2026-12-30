/**
 * Cloudflare Worker untuk menayangkan Evo Download Web App (Static Assets)
 * dan meneruskan `/api/*` ke backend `yt-dlp` + `ffmpeg` (via Cloudflare Tunnel / VPS / Containers)
 * dengan rate-limit per IP dan verifikasi Cloudflare Turnstile opsional.
 */

const RATE_LIMIT_WINDOW_MS = 60_000;
const RATE_LIMIT_MAX_REQUESTS = 15;
const ipHits = new Map();

function checkRateLimit(ip) {
  const now = Date.now();
  const entry = ipHits.get(ip);
  if (!entry || now > entry.resetAt) {
    ipHits.set(ip, { count: 1, resetAt: now + RATE_LIMIT_WINDOW_MS });
    return true;
  }
  if (entry.count >= RATE_LIMIT_MAX_REQUESTS) return false;
  entry.count++;
  return true;
}

async function verifyTurnstile(secret, token, ip) {
  if (!secret) return true;
  if (!token) return false;
  const form = new URLSearchParams({ secret, response: token, remoteip: ip || '' });
  const resp = await fetch('https://challenges.cloudflare.com/turnstile/v0/siteverify', {
    method: 'POST',
    body: form,
  });
  if (!resp.ok) return false;
  const data = await resp.json();
  return Boolean(data.success);
}

function jsonResp(data, status = 200) {
  return new Response(JSON.stringify(data), {
    status,
    headers: {
      'Content-Type': 'application/json; charset=utf-8',
      'Cache-Control': 'no-store',
    },
  });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);

    if (!url.pathname.startsWith('/api/')) {
      return env.ASSETS.fetch(request);
    }

    const backendBase = (env.BACKEND_URL || '').replace(/\/+$/, '');
    if (url.pathname === '/api/health') {
      if (!backendBase) {
        return jsonResp({
          ok: false,
          error: 'BACKEND_URL belum dikonfigurasi di Cloudflare Worker.',
          turnstileSiteKey: env.TURNSTILE_SITE_KEY || '',
        });
      }
      try {
        const resp = await fetch(`${backendBase}/api/health`, {
          headers: env.BACKEND_API_KEY ? { 'X-Api-Key': env.BACKEND_API_KEY } : {},
        });
        const data = await resp.json();
        return jsonResp({ ...data, turnstileSiteKey: env.TURNSTILE_SITE_KEY || '' }, resp.status);
      } catch {
        return jsonResp({
          ok: false,
          error: 'Backend tidak bisa dijangkau.',
          turnstileSiteKey: env.TURNSTILE_SITE_KEY || '',
        }, 502);
      }
    }

    if (!backendBase) {
      return jsonResp({ error: 'BACKEND_URL belum dikonfigurasi di Cloudflare Worker.' }, 503);
    }

    const ip = request.headers.get('CF-Connecting-IP') || 'unknown';
    if (!checkRateLimit(ip)) {
      return jsonResp({ error: 'Terlalu banyak permintaan. Tunggu 1 menit lalu coba lagi.' }, 429);
    }

    const headers = new Headers(request.headers);
    if (env.BACKEND_API_KEY) {
      headers.set('X-Api-Key', env.BACKEND_API_KEY);
    }

    if (url.pathname === '/api/info' && request.method === 'POST') {
      const bodyText = await request.text();
      let payload = {};
      try { payload = JSON.parse(bodyText); } catch {
        return jsonResp({ error: 'JSON tidak valid.' }, 400);
      }
      const ok = await verifyTurnstile(env.TURNSTILE_SECRET_KEY, payload.turnstileToken, ip);
      if (!ok) return jsonResp({ error: 'Verifikasi Turnstile gagal. Muat ulang halaman.' }, 403);

      return fetch(`${backendBase}/api/info`, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          ...(env.BACKEND_API_KEY ? { 'X-Api-Key': env.BACKEND_API_KEY } : {}),
        },
        body: JSON.stringify({ url: payload.url }),
      });
    }

    if (url.pathname === '/api/download' && request.method === 'GET') {
      const token = url.searchParams.get('turnstileToken') || '';
      const ok = await verifyTurnstile(env.TURNSTILE_SECRET_KEY, token, ip);
      if (!ok) return jsonResp({ error: 'Verifikasi Turnstile gagal. Muat ulang halaman.' }, 403);

      const forwardUrl = new URL(`${backendBase}/api/download`);
      for (const [k, v] of url.searchParams.entries()) {
        if (k !== 'turnstileToken') forwardUrl.searchParams.set(k, v);
      }
      return fetch(forwardUrl.toString(), {
        method: 'GET',
        headers: env.BACKEND_API_KEY ? { 'X-Api-Key': env.BACKEND_API_KEY } : {},
      });
    }

    return jsonResp({ error: 'Endpoint tidak ditemukan.' }, 404);
  },
};
