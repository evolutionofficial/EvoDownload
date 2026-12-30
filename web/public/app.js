'use strict';

const $ = (id) => document.getElementById(id);

const QUALITY = {
  mp3: [['320', '320 kbps'], ['192', '192 kbps']],
  mp4: [['best', 'Tertinggi'], ['1080', '1080p'], ['720', '720p']],
};

let currentFormat = 'mp3';
let lastInfo = null;
let turnstileToken = '';
let turnstileWidgetId = null;

function setStatus(msg, kind = '') {
  const el = $('status');
  el.textContent = msg;
  el.className = `status ${kind}`.trim();
  el.hidden = !msg;
}

function fmtTime(sec) {
  if (!sec || !Number.isFinite(sec)) return '';
  sec = Math.round(sec);
  const h = Math.floor(sec / 3600);
  const m = Math.floor(sec / 60) % 60;
  const s = String(sec % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${s}` : `${m}:${s}`;
}

function renderQuality() {
  const opts = QUALITY[currentFormat];
  const sel = $('quality');
  if (opts) {
    sel.disabled = false;
    sel.replaceChildren(...opts.map(([v, t]) => new Option(t, v)));
  } else {
    sel.disabled = true;
    sel.replaceChildren(new Option(currentFormat === 'm4a' ? 'Tertinggi' : 'Lossless', 'best'));
  }
}

$('formats').addEventListener('click', (e) => {
  const btn = e.target.closest('button[data-f]');
  if (!btn) return;
  currentFormat = btn.dataset.f;
  for (const b of $('formats').querySelectorAll('button')) {
    b.setAttribute('aria-checked', String(b === btn));
  }
  renderQuality();
});

$('pasteBtn').addEventListener('click', async () => {
  try {
    const text = (await navigator.clipboard.readText()).trim();
    if (text) {
      $('url').value = text;
      setStatus('Link ditempel dari clipboard.');
    } else {
      setStatus('Clipboard kosong.', 'bad');
    }
  } catch {
    setStatus('Izin clipboard ditolak browser. Tempel manual di kolom link.', 'bad');
    $('url').focus();
  }
});

function showPreview(info) {
  lastInfo = info;
  $('title').textContent = info.title || info.webpage_url;
  $('sub').textContent = [info.extractor, info.uploader, fmtTime(info.duration)].filter(Boolean).join(' · ');
  if (info.thumbnail) {
    $('thumb').src = info.thumbnail;
    $('thumb').hidden = false;
  } else {
    $('thumb').removeAttribute('src');
    $('thumb').hidden = true;
  }
  $('preview').hidden = false;
}

function setBusy(busy) {
  $('previewBtn').disabled = busy;
  $('downloadBtn').disabled = busy;
}

function loadTurnstile(siteKey) {
  if (!siteKey) return;
  $('turnstileBox').hidden = false;
  const s = document.createElement('script');
  s.src = 'https://challenges.cloudflare.com/turnstile/v0/api.js?onload=__evoTurnstileReady';
  s.async = true;
  s.defer = true;
  window.__evoTurnstileReady = () => {
    turnstileWidgetId = window.turnstile.render('#turnstileBox', {
      sitekey: siteKey,
      theme: 'dark',
      callback: (token) => { turnstileToken = token; },
      'expired-callback': () => { turnstileToken = ''; },
    });
  };
  document.head.append(s);
}

function resetTurnstile() {
  if (window.turnstile && turnstileWidgetId !== null) {
    turnstileToken = '';
    window.turnstile.reset(turnstileWidgetId);
  }
}

async function checkHealth() {
  const pill = $('engineStatus');
  try {
    const r = await fetch('/api/health');
    const data = await r.json();
    if (data.turnstileSiteKey) loadTurnstile(data.turnstileSiteKey);
    if (data.ok) {
      pill.textContent = `Siap · yt-dlp ${data.ytdlp || ''}`.trim();
      pill.className = 'pill ok';
    } else {
      pill.textContent = 'Backend belum terhubung';
      pill.className = 'pill bad';
    }
  } catch {
    pill.textContent = 'Server offline';
    pill.className = 'pill bad';
  }
}

async function fetchInfo(url) {
  const r = await fetch('/api/info', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ url, turnstileToken }),
  });
  const data = await r.json().catch(() => ({}));
  resetTurnstile();
  if (!r.ok) throw new Error(data.error || `Gagal mengambil info (HTTP ${r.status}).`);
  return data;
}

$('form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const url = $('url').value.trim();
  if (!url) return;
  const action = e.submitter?.dataset?.action === 'download' ? 'download' : 'info';

  setBusy(true);
  try {
    if (action === 'info') {
      setStatus('Mengambil info media…');
      const info = await fetchInfo(url);
      showPreview(info);
      setStatus('Info ditemukan. Klik Download untuk menyimpan ke perangkatmu.', 'ok');
      return;
    }

    setStatus(`Menyiapkan file ${currentFormat.toUpperCase()}… (bisa butuh beberapa detik)`);
    const q = new URLSearchParams({
      url,
      format: currentFormat,
      quality: $('quality').value || 'best',
      title: lastInfo?.title || '',
    });
    if (turnstileToken) q.set('turnstileToken', turnstileToken);

    const dlUrl = `/api/download?${q.toString()}`;
    // Coba fetch sebagai cek error terlebih dulu hanya jika diperlukan, atau langsung trigger download.
    const a = document.createElement('a');
    a.href = dlUrl;
    a.download = '';
    a.rel = 'noopener';
    document.body.append(a);
    a.click();
    a.remove();
    resetTurnstile();
    setStatus('Permintaan download dikirim. Periksa daftar unduhan di browser/HP kamu.', 'ok');
  } catch (err) {
    setStatus(err.message || 'Terjadi kesalahan.', 'bad');
  } finally {
    setBusy(false);
  }
});

renderQuality();
checkHealth();
