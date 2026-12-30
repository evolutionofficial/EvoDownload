'use strict';
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

const QUALITY = {
  mp3: [['320', '320 kbps'], ['192', '192 kbps']],
  mp4: [['best', 'Tertinggi'], ['1080', '1080p'], ['720', '720p']],
};
const cfg = { folder: '', format: 'mp3', mp3: '320', mp4: 'best', parallel: 3, cookies: '', tags: true, playlist: true, subfolder: true };
const items = new Map(); // id -> item, urut sesuai antrean
let paused = false;
let seq = 0;
const runId = Date.now().toString(36);

/* ---------- Link ---------- */
const findLinks = (text) => {
  // Pisahkan juga link yang menempel tanpa spasi: "https://a...https://b..."
  const spaced = text.replace(/(https?:\/\/)/gi, '\n$1');
  const found = spaced.match(/(?:https?:\/\/|(?:www\.|m\.|music\.)?youtube\.com\/|youtu\.be\/)[^\s<>"'`]+/gi) || [];
  return [...new Set(found.map((u) => u.replace(/[),.;\]]+$/, '')).map((u) => (/^https?:/i.test(u) ? u : 'https://' + u)))];
};

const videoId = (u) => {
  if (/(^|\.)youtu\.be$/.test(u.hostname)) return u.pathname.slice(1).split('/')[0];
  return u.searchParams.get('v') || (u.pathname.match(/^\/(?:shorts|live|embed)\/([\w-]+)/) || [])[1] || '';
};

/** Tentukan apakah link berisi satu video atau daftar. */
function classify(raw) {
  let u;
  try { u = new URL(raw); } catch { return null; }
  const yt = /(^|\.)(youtube\.com|youtu\.be)$/.test(u.hostname);
  if (!yt) return { url: raw, key: raw, many: false };
  const v = videoId(u);
  const list = u.searchParams.get('list');
  // "Mix" (RD...) dibuat YouTube tanpa ujung, jadi ambil videonya saja.
  if (v && (!list || list.startsWith('RD') || !cfg.playlist)) return { url: `https://www.youtube.com/watch?v=${v}`, key: v, vid: v, many: false };
  if (list) return { url: `https://www.youtube.com/playlist?list=${list}`, key: list, many: true };
  return { url: raw, key: raw, many: true };
}

/* ---------- Tampilan ---------- */
const masks = Array.from({ length: 12 }, (_, k) => {
  let bars = '';
  for (let i = 0; i < 110; i++) {
    const h = 14 + 84 * Math.abs(Math.sin(i * 0.31 + k) * Math.sin(i * 0.083 * (1 + k / 9) + k * 2) * 0.75 + Math.sin(i * 1.7 + k * 3) * 0.25);
    bars += `<rect x="${i * 4}" y="${((100 - h) / 2).toFixed(1)}" width="2.4" height="${h.toFixed(1)}" rx="1.2"/>`;
  }
  return `url("data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 440 100" preserveAspectRatio="none">${bars}</svg>`)}")`;
});
const fmtSize = (b) => (b >= 1e9 ? (b / 1e9).toFixed(2) + ' GB' : (b / 1e6).toFixed(1) + ' MB');
const fmtTime = (s) => {
  s = Math.round(s);
  const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, d = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${d}` : `${m}:${d}`;
};
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
};
let toastTimer;
function toast(text) {
  $('toast').textContent = text;
  $('toast').classList.add('on');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => $('toast').classList.remove('on'), 4200);
}

function explain(e) {
  e = String(e);
  if (/not a bot|HTTP Error 429/i.test(e)) return 'Situs sumber membatasi permintaan sementara. Tunggu beberapa menit atau aktifkan Cookies browser, lalu ulangi.';
  if (/confirm your age|age.restricted|login required|empty media response/i.test(e)) return 'Konten ini membutuhkan login. Pilih "Cookies browser" di panel kiri (mis. Chrome/Edge/Firefox), lalu ulangi.';
  if (/private/i.test(e)) return 'Konten ini privat.';
  if (/members.only|join this channel/i.test(e)) return 'Konten ini khusus member.';
  if (/unavailable|removed|terminated|does not exist/i.test(e)) return 'Konten tidak tersedia atau sudah dihapus.';
  if (/getaddrinfo|resolve|timed out|10060|11001|connection/i.test(e)) return 'Koneksi internet terputus. Ulangi setelah tersambung.';
  if (/No space left|not enough space/i.test(e)) return 'Ruang di drive tujuan habis.';
  if (/HTTP Error 403|signature|nsig|Requested format/i.test(e)) return 'Akses ditolak (403) atau format berubah. Coba aktifkan Cookies browser atau tekan "Perbarui yt-dlp".';
  return e.replace(/^ERROR:\s*/, '').slice(0, 220);
}
const permanent = (e) => /private|unavailable|removed|terminated|does not exist|confirm your age|members.only|not a bot|space|Unsupported URL|Folder/i.test(String(e));

function build(it) {
  const li = el('li', 'item');
  li.style.setProperty('--mask', masks[it.n % masks.length]);
  const img = el('img', 'thumb');
  img.alt = '';
  img.loading = 'lazy';
  img.onerror = () => img.removeAttribute('src');
  const mid = el('div');
  mid.style.minWidth = 0;
  const title = el('div', 'title');
  const info = el('div', 'info');
  const a = el('span'), b = el('span');
  info.append(a, b);
  mid.append(title, el('div', 'wave'), info);
  const act = el('div', 'act');
  li.append(img, mid, act);
  it.ui = { li, img, title, a, b, act };
  $('list').append(li);
  draw(it);
}

const LABEL = { read: 'Membuka daftar video', wait: 'Menunggu', start: 'Menyiapkan', load: 'Mengunduh', convert: 'Mengolah file', done: 'Selesai', error: 'Gagal', stop: 'Dibatalkan' };

function draw(it) {
  const { li, img, title, a, b, act } = it.ui;
  if (li.dataset.s !== it.s) {
    li.dataset.s = it.s;
    act.replaceChildren();
    const add = (label, fn) => { const x = el('button', '', label); x.onclick = fn; act.append(x); };
    if (it.s === 'done') add('Tampilkan', () => invoke('reveal', { path: it.path }).catch(toast));
    else if (it.s === 'error' || it.s === 'stop') { add('Ulangi', () => retry(it)); add('Hapus', () => remove(it)); }
    else add('Batal', () => cancel(it));
  }
  title.textContent = it.title || it.url;
  title.title = it.title || it.url;
  if (it.vid && !img.src) img.src = `https://i.ytimg.com/vi/${encodeURIComponent(it.vid)}/mqdefault.jpg`;
  li.style.setProperty('--p', it.s === 'done' || it.s === 'convert' ? 1 : it.p || 0);
  a.textContent = it.s === 'load' ? `${Math.round((it.p || 0) * 100)}%` : LABEL[it.s];
  a.style.flex = 'none';
  if (it.s === 'error') b.textContent = it.err;
  else if (it.s === 'load') b.textContent = [it.speed && fmtSize(it.speed) + '/dtk', it.eta != null && 'sisa ' + fmtTime(it.eta)].filter(Boolean).join(', ');
  else b.textContent = [it.fmt.toUpperCase(), it.size && fmtSize(it.size), it.dur && fmtTime(it.dur), it.by].filter(Boolean).join('  ·  ');
}

let sumQueued = false;
function summary() {
  if (sumQueued) return;
  sumQueued = true;
  requestAnimationFrame(() => {
    sumQueued = false;
    const n = { done: 0, error: 0, stop: 0, wait: 0, active: 0 };
    for (const it of items.values()) n[it.s in n ? it.s : 'active']++;
    const all = items.size;
    $('empty').hidden = all > 0;
    $('list').hidden = $('total').hidden = $('head').hidden = all === 0;
    $('badge').hidden = !(n.wait || n.active);
    $('badge').textContent = n.wait + n.active;
    $('count').textContent = `${n.done} dari ${all} selesai`;
    $('detail').textContent = [
      n.active && `${n.active} berjalan`, n.wait && `${n.wait} menunggu${paused ? ' (dijeda)' : ''}`,
      n.error && `${n.error} gagal`, n.stop && `${n.stop} dibatalkan`,
    ].filter(Boolean).join(', ') || 'Semua file ada di folder simpanmu';
    $('total').firstElementChild.style.transform = `scaleX(${all ? n.done / all : 0})`;
    $('pause').hidden = !(n.wait || n.active);
    $('pause').textContent = paused ? 'Lanjutkan' : 'Jeda';
    $('stopAll').hidden = !(n.wait || n.active);
    $('retryAll').hidden = !n.error;
    $('clear').hidden = !n.done;
  });
}
function set(it, patch) { Object.assign(it, patch); if (items.has(it.id)) draw(it); summary(); }

/* ---------- Antrean ---------- */
function enqueue(src, opt) {
  const key = `${src.key}|${opt.fmt}|${opt.quality}`;
  for (const o of items.values()) if (o.key === key && o.s !== 'error' && o.s !== 'stop') return false;
  const n = seq++;
  const it = { id: `${runId}x${n}`, n, ...src, ...opt, key, s: src.many ? 'read' : 'wait', tries: 0 };
  items.set(it.id, it);
  build(it);
  return it;
}

async function openList(it) {
  try {
    const r = await invoke('expand', { id: it.id, url: it.url });
    if (!items.has(it.id) || it.s === 'stop') return;
    if (!r.items.length) return set(it, { s: 'error', err: 'Tidak ada video di link ini.' });
    const opt = { fmt: it.fmt, quality: it.quality, folder: it.folder, tags: it.tags, sub: it.useSub && r.title ? r.title : null };
    let same = 0;
    for (const v of r.items) {
      const vid = /^[\w-]{11}$/.test(v.id || '') ? v.id : '';
      if (!enqueue({ url: v.url, key: vid || v.url, vid, title: v.title, dur: v.duration, by: v.uploader, many: false }, opt)) same++;
    }
    remove(it);
    toast(`${r.items.length - same} video dari "${r.title || 'daftar'}" masuk antrean${same ? `, ${same} sudah ada` : ''}.`);
  } catch (e) {
    if (it.s !== 'stop') set(it, { s: 'error', err: explain(e) });
  }
  pump();
}

function pump() {
  summary();
  if (paused) return;
  let free = cfg.parallel;
  for (const it of items.values()) if (it.busy) free--;
  for (const it of items.values()) {
    if (free <= 0) return;
    if (it.s !== 'wait' || it.busy) continue;
    free--;
    it.busy = true;
    set(it, { s: 'start', p: 0, parts: 0 });
    invoke('start_job', { job: { id: it.id, url: it.url, folder: it.folder, subfolder: it.sub || null, format: it.fmt, quality: it.quality, tags: it.tags, cookies: cfg.cookies || null } })
      .catch((e) => { it.busy = false; set(it, { s: 'error', err: explain(e) }); pump(); });
  }
}

listen('job', ({ payload: { id, kind, data } }) => {
  const it = items.get(id);
  if (!it) return;
  if (kind === 'done' || kind === 'error' || kind === 'cancelled') it.busy = false;
  if (kind === 'done') set(it, { s: 'done', path: data.path, size: data.size });
  else if (kind === 'cancelled') { if (it.s !== 'wait') set(it, { s: 'stop' }); }
  else if (it.s === 'stop') { /* sudah dibatalkan, abaikan sisa laporan */ }
  else if (kind === 'meta') set(it, { title: data.title || it.title, dur: data.duration || it.dur, by: data.uploader || it.by });
  else if (kind === 'progress') {
    const total = data.total_bytes || data.total_bytes_estimate;
    // MP4 mengunduh gambar lalu suara: batang tidak boleh mundur di bagian kedua.
    const p = total ? Math.min(1, data.downloaded_bytes / total) : 0;
    set(it, { s: p >= 1 ? 'convert' : 'load', p: it.fmt === 'mp4' ? Math.max(it.p || 0, p) : p, speed: data.speed, eta: data.eta });
  } else if (kind === 'error') {
    if (++it.tries < 2 && !permanent(data)) set(it, { s: 'wait' });
    else set(it, { s: 'error', err: explain(data) });
  }
  if (!it.busy) pump();
});

function cancel(it) {
  const live = it.busy || it.s === 'read';
  set(it, { s: 'stop' });
  if (live) invoke('cancel_job', { id: it.id });
}
function retry(it) {
  if (it.busy) return toast('Masih menghentikan unduhan sebelumnya, coba sebentar lagi.');
  it.tries = 0;
  if (it.many) { set(it, { s: 'read' }); openList(it); } else { set(it, { s: 'wait', p: 0 }); pump(); }
}
function remove(it) { it.ui.li.remove(); items.delete(it.id); summary(); }

/* ---------- Form ---------- */
let links = [];
const keyOf = (raw) => (classify(raw) || { key: raw }).key;
const inputs = () => [...$('rows').querySelectorAll('input')];

function addRow(value = '') {
  const row = el('div', 'link');
  const input = el('input');
  input.value = value;
  input.placeholder = 'Tempel link (YouTube, TikTok, IG, X, dll.)';
  input.spellcheck = false;
  input.setAttribute('aria-label', 'Link video atau audio');
  input.oninput = readLinks;
  input.onkeydown = (e) => {
    if (e.key !== 'Enter') return;
    if (e.ctrlKey || e.metaKey) return $('go').click();
    (inputs().find((i) => !i.value.trim()) || addRow()).focus();
  };
  const x = el('button', '', '✕');
  x.title = 'Hapus link ini';
  x.setAttribute('aria-label', 'Hapus link ini');
  x.onclick = () => { row.remove(); if (!inputs().length) addRow(); readLinks(); };
  row.append(input, x);
  $('rows').append(row);
  row.scrollIntoView({ block: 'nearest' });
  return input;
}
function readLinks() {
  const seen = new Map();
  for (const i of inputs()) {
    const found = findLinks(i.value);
    i.parentElement.classList.toggle('bad', !!i.value.trim() && !found.length);
    i.title = i.value;
    for (const u of found) if (!seen.has(keyOf(u))) seen.set(keyOf(u), u);
  }
  links = [...seen.values()];
  $('found').textContent = links.length ? `${links.length} link siap` : 'Belum ada link';
  $('wipe').hidden = !inputs().some((i) => i.value);
  $('go').disabled = !links.length;
  $('go').textContent = links.length > 1 ? `Download ${links.length} link` : 'Download';
  markAdded();
}
/** Isi kolom kosong lebih dulu, lalu buat kolom baru: satu link satu kolom. */
function insertLinks(text, first) {
  const found = findLinks(text);
  if (!found.length) return false;
  const have = new Set(links.map(keyOf));
  for (const u of found) {
    if (have.has(keyOf(u))) continue;
    have.add(keyOf(u));
    const slot = first && !first.value.trim() ? first : inputs().find((i) => !i.value.trim());
    if (slot) slot.value = u; else addRow(u);
  }
  readLinks();
  return true;
}
function clearRows() { $('rows').replaceChildren(); addRow(); readLinks(); }

document.addEventListener('paste', (e) => {
  const t = e.target, inRow = t.closest?.('.link');
  if (t.matches?.('input') && !inRow) return; // kotak pencarian menempel seperti biasa
  if (inRow && t.value && t.selectionStart === 0 && t.selectionEnd === t.value.length) { t.value = ''; readLinks(); }
  if (insertLinks(e.clipboardData.getData('text'), inRow && t)) e.preventDefault();
  else if (!inRow) toast('Tidak ada link di clipboard.');
});
$('more').onclick = () => addRow().focus();
$('wipe').onclick = () => { clearRows(); inputs()[0].focus(); };

/* ---------- Cari & putar YouTube ---------- */
let playerOrigin = '';
let hits = [], playing = null, find = { q: '', count: 0, id: '' }, findSeq = 0;
const linkOf = (vid) => `https://www.youtube.com/watch?v=${vid}`;
const fmtViews = (n) => new Intl.NumberFormat('id', { notation: 'compact' }).format(n) + ' x ditonton';

function showTab(name) {
  for (const [tab, view] of [['tabQueue', 'queue'], ['tabSearch', 'search']]) {
    $(tab).setAttribute('aria-selected', view === name);
    $(view).hidden = view !== name;
  }
  if (name === 'search') $('q').focus();
}
$('tabQueue').onclick = () => showTab('queue');
$('tabSearch').onclick = () => showTab('search');

function markAdded() {
  const have = new Set(links.map(keyOf));
  const mark = (btn, vid) => { const on = have.has(vid); btn.disabled = on; btn.textContent = on ? 'Sudah di daftar' : 'Tambah ke daftar'; };
  for (const h of hits) mark(h.add, h.vid);
  if (playing) mark($('nowAdd'), playing.vid);
}
async function copy(vid) {
  const text = linkOf(vid);
  try { await navigator.clipboard.writeText(text); } catch {
    // WebView di Mac tidak selalu membuka API clipboard.
    const t = el('textarea');
    t.value = text;
    document.body.append(t);
    t.select();
    const ok = document.execCommand('copy');
    t.remove();
    if (!ok) return toast('Link tidak bisa disalin.');
  }
  toast('Link disalin.');
}

function play(v) {
  playing = v;
  $('player').hidden = false;
  $('nowTitle').textContent = v.title || 'Video dari link';
  $('nowBy').textContent = [v.uploader, v.duration && fmtTime(v.duration)].filter(Boolean).join('  ·  ');
  $('nowLink').value = linkOf(v.vid);
  const f = el('iframe');
  f.allow = 'autoplay; encrypted-media; fullscreen; picture-in-picture';
  f.allowFullscreen = true;
  f.title = 'Pemutar YouTube';
  f.src = `${playerOrigin}/player?v=${v.vid}`;
  $('screen').replaceChildren(f);
  for (const h of hits) h.li.classList.toggle('on', h.vid === v.vid);
  markAdded();
}
function stopPlayer() {
  playing = null;
  $('screen').replaceChildren();
  $('player').hidden = true;
  for (const h of hits) h.li.classList.remove('on');
}
addEventListener('message', (e) => {
  if (e.origin !== playerOrigin || e.source !== $('screen').querySelector('iframe')?.contentWindow) return;
  let m;
  try { m = JSON.parse(e.data); } catch { return; }
  if (m.event === 'onError') {
    $('screen').replaceChildren(el('p', '', 'Video ini tidak bisa diputar di sini. Buka di jendela YouTube untuk mendengarkannya. Download tetap bisa dicoba.'));
  }
});
$('nowAdd').onclick = () => insertLinks(linkOf(playing.vid));
$('nowCopy').onclick = () => copy(playing.vid);
$('nowOpen').onclick = () => {
  const { vid } = playing;
  $('screen').replaceChildren(el('p', '', 'Diputar di jendela YouTube.'));
  invoke('open_youtube', { video: vid }).catch(toast);
};
$('nowClose').onclick = stopPlayer;
$('nowLink').onfocus = (e) => e.target.select();

function hitRow(v) {
  const li = el('li', 'item hit');
  const pic = el('button', 'play');
  pic.setAttribute('aria-label', 'Putar ' + v.title);
  const img = el('img', 'thumb');
  img.alt = '';
  img.src = `https://i.ytimg.com/vi/${v.vid}/mqdefault.jpg`;
  pic.append(img);
  if (v.duration) pic.append(el('span', '', fmtTime(v.duration)));
  const mid = el('div');
  const info = el('div', 'info');
  info.append(el('span', '', [v.uploader, v.views && fmtViews(v.views)].filter(Boolean).join('  ·  ')));
  mid.append(el('div', 'title', v.title), info);
  const act = el('div', 'act');
  const c = el('button', '', 'Salin link');
  v.add = el('button', '', 'Tambah ke daftar');
  act.append(c, v.add);
  pic.onclick = () => play(v);
  c.onclick = () => copy(v.vid);
  v.add.onclick = () => insertLinks(linkOf(v.vid));
  li.append(pic, mid, act);
  li.classList.toggle('on', playing?.vid === v.vid);
  v.li = li;
  return li;
}
function hint(text) { $('hint').textContent = text; $('hint').hidden = !text; }

async function runSearch(q, count) {
  if (find.id) invoke('cancel_job', { id: find.id });
  const id = `${runId}s${findSeq++}`;
  const more = q === find.q && count > find.count;
  find = { q, count, id };
  if (!more) { hits = []; $('results').replaceChildren(); hint('Mencari di YouTube…'); }
  const btn = $('results').querySelector('.moreHits');
  if (btn) { btn.disabled = true; btn.textContent = 'Memuat…'; }
  try {
    const r = await invoke('search', { id, query: q, count });
    if (find.id !== id) return;
    const have = new Set(hits.map((h) => h.vid));
    const fresh = r.items.filter((v) => /^[\w-]{11}$/.test(v.id || '') && !have.has(v.id)).map((v) => ({ ...v, vid: v.id }));
    btn?.parentElement.remove();
    hits.push(...fresh);
    $('results').append(...fresh.map(hitRow));
    hint(hits.length ? '' : 'Tidak ada hasil. Coba kata kunci lain.');
    if (fresh.length && count < 200) {
      const li = el('li'), b = el('button', 'moreHits', 'Muat lebih banyak');
      b.onclick = () => runSearch(q, count + 20);
      li.append(b);
      $('results').append(li);
    }
    markAdded();
  } catch (e) {
    if (find.id !== id) return;
    if (btn) { btn.disabled = false; btn.textContent = 'Muat lebih banyak'; find.count = count - 20; toast(explain(e)); } else hint(explain(e));
  }
  if (find.id === id) find.id = '';
}
$('find').onsubmit = (e) => {
  e.preventDefault();
  const q = $('q').value.trim();
  if (!q) return;
  const src = findLinks(q)[0] && classify(findLinks(q)[0]);
  if (!src) return runSearch(q, 20);
  const vid = src.vid || (() => { try { return videoId(new URL(findLinks(q)[0])); } catch { return ''; } })();
  if (/^[\w-]{11}$/.test(vid)) play({ vid });
  else toast('Link ini bukan satu video. Tempel di daftar link untuk mengunduhnya.');
};

$('go').onclick = () => {
  const opt = { fmt: cfg.format, quality: cfg[cfg.format] || 'best', folder: cfg.folder, tags: cfg.tags, useSub: cfg.subfolder };
  let same = 0, bad = 0;
  const lists = [];
  for (const raw of links) {
    const src = classify(raw);
    if (!src) { bad++; continue; }
    const it = enqueue(src, opt);
    if (!it) same++;
    else if (it.many) lists.push(it);
  }
  if (same || bad) toast([same && `${same} link sudah ada di antrean.`, bad && `${bad} link tidak valid.`].filter(Boolean).join(' '));
  else if ($('queue').hidden) toast(`${links.length} link masuk antrean.`);
  clearRows();
  pump();
  (async () => { for (const it of lists) if (it.s === 'read') await openList(it); })();
};

const save = () => invoke('save_config', { config: cfg }).catch((e) => toast('Pengaturan tidak tersimpan: ' + e));
function showForm() {
  for (const b of $('formats').children) {
    b.setAttribute('aria-checked', b.dataset.f === cfg.format);
    b.tabIndex = b.dataset.f === cfg.format ? 0 : -1;
  }
  const q = QUALITY[cfg.format];
  $('quality').replaceChildren(...(q || [['best', 'Tanpa kompresi tambahan']]).map(([v, t]) => new Option(t, v)));
  if (cfg.format === 'm4a') $('quality').options[0].text = 'Tertinggi';
  $('quality').disabled = !q;
  $('quality').value = cfg[cfg.format] || 'best';
  $('parallel').value = cfg.parallel;
  $('cookies').value = cfg.cookies || '';
  for (const k of ['tags', 'playlist', 'subfolder']) $(k).checked = cfg[k];
  $('folderName').textContent = cfg.folder.split(/[\\/]/).filter(Boolean).pop() || cfg.folder;
  $('folderPath').textContent = cfg.folder;
  $('folder').title = cfg.folder;
}
$('formats').onclick = (e) => { const f = e.target.dataset.f; if (f) { cfg.format = f; showForm(); save(); } };
$('formats').onkeydown = (e) => {
  const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
  if (!d) return;
  const all = [...$('formats').children];
  const next = all[(all.indexOf(e.target) + d + all.length) % all.length];
  next.click(); next.focus();
};
$('quality').onchange = (e) => { cfg[cfg.format] = e.target.value; save(); };
$('parallel').onchange = (e) => { cfg.parallel = +e.target.value; save(); pump(); };
$('cookies').onchange = (e) => { cfg.cookies = e.target.value; save(); };
for (const k of ['tags', 'playlist', 'subfolder']) $(k).onchange = (e) => { cfg[k] = e.target.checked; save(); };
$('folder').onclick = async () => {
  const p = await invoke('pick_folder', { current: cfg.folder });
  if (p) { cfg.folder = p; showForm(); save(); }
};
$('openFolder').onclick = () => invoke('open_folder', { path: cfg.folder }).catch(toast);
$('pause').onclick = () => { paused = !paused; pump(); };
$('stopAll').onclick = () => { for (const it of items.values()) if (it.busy || it.s === 'wait' || it.s === 'read') cancel(it); };
$('retryAll').onclick = () => { for (const it of [...items.values()]) if (it.s === 'error') retry(it); };
$('clear').onclick = () => { for (const it of [...items.values()]) if (it.s === 'done') remove(it); };

async function engine(update) {
  $('update').disabled = true;
  $('version').textContent = update ? 'Memperbarui yt-dlp…' : 'Memeriksa yt-dlp…';
  try {
    $('version').textContent = `yt-dlp ${await invoke('engine', { update })}`;
    $('engine').classList.remove('bad');
    if (update) toast('yt-dlp sudah versi terbaru.');
  } catch (e) {
    $('version').textContent = String(e);
    $('engine').classList.add('bad');
  }
  $('update').disabled = false;
}
$('update').onclick = () => {
  if ([...items.values()].some((i) => i.busy)) return toast('Tunggu unduhan selesai dulu, lalu perbarui.');
  engine(true);
};

document.querySelector('#empty .wave').style.setProperty('--mask', masks[4]);
invoke('load_config').then((c) => { Object.assign(cfg, c); showForm(); });
if (/Mac/.test(navigator.platform)) $('pasteKey').textContent = 'Cmd+V';
invoke('player_port').then((p) => { playerOrigin = `http://localhost:${p}`; });
clearRows();
showTab('queue');
summary();
engine(false);
inputs()[0].focus();
