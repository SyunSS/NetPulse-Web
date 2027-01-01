import http from 'node:http';
import fs from 'node:fs';
import fsp from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
export const mediaDir = path.resolve(here, '..', '.generated');
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function waitForDrainOrClose(res) {
  return new Promise((resolve) => {
    const finish = () => {
      res.removeListener('drain', finish);
      res.removeListener('close', finish);
      resolve();
    };
    res.once('drain', finish);
    res.once('close', finish);
  });
}

const CSS = `
  body { margin: 0; padding: 16px; background: #111; color: #eee; font-family: sans-serif; }
  video { display: block; background: #000; }
  .layout { display: flex; gap: 16px; align-items: flex-start; }
  .side { display: flex; flex-direction: column; gap: 16px; width: 320px; }
  .frames { display: flex; gap: 16px; margin-top: 16px; }
  button { margin-top: 12px; padding: 8px 20px; font-size: 16px; }
  iframe { border: 1px solid #444; }
`;

function withNonce(pathname, nonce) {
  return nonce ? `${pathname}?v=${encodeURIComponent(nonce)}` : pathname;
}

function page(title, body, script = '') {
  return `<!doctype html>
<html lang="zh-CN">
<head><meta charset="utf-8"><title>${title}</title><style>${CSS}</style></head>
<body>
${body}
<script>${script}</script>
</body>
</html>`;
}

function directPage(nonce) {
  return page('direct', `<video id="v" data-label="main" muted playsinline preload="auto" src="${withNonce('/media/main', nonce)}" width="640" height="360"></video>`, `
    window.__fixture = { steps: [] };
    const video = document.getElementById('v');
    video.play().then(() => { window.__fixture.steps.push('play-resolved'); })
      .catch((error) => { window.__fixture.error = { name: error.name, message: error.message }; });
  `);
}

function multiPage(nonce) {
  return page('multi', `
    <div class="layout">
      <div data-label="main"><video id="main" muted playsinline autoplay preload="auto" src="${withNonce('/media/main', nonce)}" width="640" height="360"></video></div>
      <div class="side">
        <div data-ad="true" data-label="ad"><video id="ad" muted playsinline autoplay preload="auto" src="${withNonce('/media/ad', nonce)}" width="320" height="180"></video></div>
        <div data-label="preview"><video id="preview" muted playsinline autoplay loop preload="auto" src="${withNonce('/media/preview', nonce)}" width="160" height="90"></video></div>
        <div data-label="hidden"><video id="hidden" muted preload="none" src="${withNonce('/media/main', nonce)}" width="320" height="180" style="display:none"></video></div>
      </div>
    </div>`, `
    window.__fixture = { steps: [] };
    document.querySelectorAll('video').forEach((video) => {
      if (video.id === 'hidden') return;
      video.play().catch((error) => {
        window.__fixture.steps.push(video.id + ':' + error.name);
      });
    });
  `);
}

function autoplayPage(nonce) {
  return page('autoplay', `
    <video id="v" data-label="main" playsinline preload="auto" src="${withNonce('/media/main', nonce)}" width="640" height="360"></video>
    <button id="go">播放</button>`, `
    window.__fixture = { steps: [] };
    const video = document.getElementById('v');
    video.play().then(() => { window.__fixture.firstPlay = 'resolved'; })
      .catch((error) => {
        window.__fixture.firstPlay = 'rejected';
        window.__fixture.error = { name: error.name, message: error.message };
      });
    document.getElementById('go').addEventListener('click', () => {
      window.__fixture.steps.push('clicked');
      video.play().then(() => { window.__fixture.secondPlay = 'resolved'; })
        .catch((error) => {
          window.__fixture.secondPlay = 'rejected';
          window.__fixture.secondError = { name: error.name, message: error.message };
        });
    });
  `);
}

function stallPage(nonce) {
  return page('stall', `<video id="v" data-label="main" muted playsinline preload="auto" src="${withNonce('/media/stall', nonce)}" width="960" height="540"></video>`, `
    window.__fixture = { steps: [] };
    const video = document.getElementById('v');
    video.play().then(() => { window.__fixture.steps.push('play-resolved'); })
      .catch((error) => { window.__fixture.error = { name: error.name, message: error.message }; });
  `);
}

function pauseSeekPage(nonce) {
  return page('pause-seek', `<video id="v" data-label="main" muted playsinline preload="auto" src="${withNonce('/media/seek', nonce)}" width="640" height="360"></video>`, `
    window.__fixture = { steps: [] };
    const video = document.getElementById('v');
    video.play().then(() => { window.__fixture.steps.push('play-resolved'); })
      .catch((error) => { window.__fixture.error = { name: error.name, message: error.message }; });
  `);
}

function msePage(nonce) {
  return page('mse', '<video id="v" data-label="main" muted playsinline width="640" height="360"></video>', `
    window.__fixture = { steps: [] };
    const mediaSuffix = ${JSON.stringify(nonce ? '?v=' + encodeURIComponent(nonce) : '')};
    const fixture = window.__fixture;
    const video = document.getElementById('v');
    const mediaSource = new MediaSource();
    video.src = URL.createObjectURL(mediaSource);
    const appendBuffer = (sourceBuffer, buffer) => new Promise((resolve, reject) => {
      const onEnd = () => { sourceBuffer.removeEventListener('updateend', onEnd); resolve(); };
      sourceBuffer.addEventListener('updateend', onEnd);
      try { sourceBuffer.appendBuffer(buffer); }
      catch (error) { sourceBuffer.removeEventListener('updateend', onEnd); reject(error); }
    });
    mediaSource.addEventListener('sourceopen', async () => {
      try {
        const manifestResponse = await fetch('/mse/index.m3u8' + mediaSuffix);
        const manifest = await manifestResponse.text();
        const initMatch = manifest.match(/EXT-X-MAP:URI="([^"]+)"/);
        const segments = Array.from(manifest.matchAll(/^(seg-[^\\r\\n]+\\.m4s)\\s*$/gm)).map((match) => match[1]);
        const sourceBuffer = mediaSource.addSourceBuffer('video/mp4; codecs="avc1.42E01E, mp4a.40.2"');
        const fetchBuffer = async (url) => (await fetch(url)).arrayBuffer();
        await appendBuffer(sourceBuffer, await fetchBuffer('/mse/' + initMatch[1] + mediaSuffix));
        await appendBuffer(sourceBuffer, await fetchBuffer('/mse/' + segments[0] + mediaSuffix));
        mediaSource.duration = 8;
        fixture.steps.push('play');
        await video.play();
        for (let i = 1; i < segments.length; i += 1) {
          await appendBuffer(sourceBuffer, await fetchBuffer('/mse/' + segments[i] + mediaSuffix));
        }
        fixture.steps.push('all-appended');
      } catch (error) {
        fixture.error = { name: error.name, message: error.message };
        fixture.steps.push('error');
      }
    });
  `);
}

function blobPage(nonce) {
  return page('blob', '<video id="v" data-label="main" muted playsinline width="640" height="360"></video>', `
    window.__fixture = { steps: [] };
    const mediaSuffix = ${JSON.stringify(nonce ? '?v=' + encodeURIComponent(nonce) : '')};
    (async () => {
      try {
        const response = await fetch('/media/main' + mediaSuffix);
        const buffer = await response.arrayBuffer();
        const blob = new Blob([buffer], { type: 'video/mp4' });
        window.__fixture.downloadedBytes = buffer.byteLength;
        window.__fixture.blobSize = blob.size;
        const url = URL.createObjectURL(blob);
        window.__fixture.blobUrl = url;
        const video = document.getElementById('v');
        video.src = url;
        window.__fixture.steps.push('play');
        await video.play();
        window.__fixture.steps.push('playing');
      } catch (error) {
        window.__fixture.error = { name: error.name, message: error.message };
      }
    })();
  `);
}

function cancelPage(nonce) {
  return page('cancel', `<video id="v" data-label="main" muted playsinline preload="auto" src="${withNonce('/media/seek', nonce)}" width="640" height="360"></video>`, `
    window.__fixture = { steps: [] };
    const video = document.getElementById('v');
    video.play().then(() => { window.__fixture.steps.push('play-resolved'); })
      .catch((error) => { window.__fixture.error = { name: error.name, message: error.message }; });
  `);
}

function iframeParentPage(crossOrigin, nonce) {
  return page('iframe', `
    <video id="top" data-label="top-preview" muted playsinline autoplay preload="auto" src="${withNonce('/media/preview', nonce)}" width="320" height="180"></video>
    <div class="frames">
      <iframe id="same" src="/iframe/child?src=main&label=same-main&v=${encodeURIComponent(nonce)}" width="480" height="270"></iframe>
      <iframe id="cross" src="${crossOrigin}/iframe/child?src=main&label=cross-main&v=${encodeURIComponent(nonce)}" width="480" height="270"></iframe>
    </div>`, `
    window.__fixture = { steps: [] };
    document.querySelectorAll('video').forEach((video) => {
      video.play().catch((error) => { window.__fixture.steps.push(video.id + ':' + error.name); });
    });
  `);
}

function iframeChildPage(searchParams) {
  const nonce = searchParams.get('v') || '';
  const requested = searchParams.get('src') === 'preview' ? 'preview' : 'main';
  const rawLabel = searchParams.get('label') || 'child';
  const label = /^[a-z0-9-]+$/i.test(rawLabel) ? rawLabel : 'child';
  const src = withNonce(requested === 'preview' ? '/media/preview' : '/media/main', nonce);
  const width = requested === 'preview' ? 160 : 480;
  const height = requested === 'preview' ? 90 : 270;
  return page('iframe-child', `<video id="v" data-label="${label}" muted playsinline autoplay preload="auto" src="${src}" width="${width}" height="${height}"></video>`, `
    window.__fixture = { label: '${label}', src: '${src}', steps: [] };
    const video = document.getElementById('v');
    video.play().then(() => { window.__fixture.steps.push('play-resolved'); })
      .catch((error) => { window.__fixture.error = { name: error.name, message: error.message }; });
  `);
}

function cachePage() {
  return page('cache', '<video id="a" data-label="round1" muted playsinline preload="auto" src="/media/cached" width="320" height="180"></video>', `
    window.__fixture = { steps: [], rounds: [] };
    const first = document.getElementById('a');
    first.addEventListener('ended', () => {
      window.__fixture.rounds.push('first-ended');
      const second = document.createElement('video');
      second.id = 'b';
      second.setAttribute('data-label', 'round2');
      second.muted = true;
      second.playsInline = true;
      second.preload = 'auto';
      second.src = '/media/cached';
      second.width = 320;
      second.height = 180;
      document.body.appendChild(second);
      window.__fixture.rounds.push('second-created');
      second.play().then(() => { window.__fixture.rounds.push('second-play-resolved'); })
        .catch((error) => { window.__fixture.error = { name: error.name, message: error.message }; });
    }, { once: true });
    first.play().then(() => { window.__fixture.steps.push('first-play-resolved'); })
      .catch((error) => { window.__fixture.error = { name: error.name, message: error.message }; });
  `);
}

function redirectPage(nonce) {
  return page('redirect', `<video id="v" data-label="main" muted playsinline preload="auto" src="${withNonce('/media/redirect', nonce)}" width="640" height="360"></video>`, `
    window.__fixture = { steps: [] };
    const video = document.getElementById('v');
    video.play().then(() => { window.__fixture.steps.push('play-resolved'); })
      .catch((error) => { window.__fixture.error = { name: error.name, message: error.message }; });
  `);
}

function parseRange(header, size) {
  const match = /^bytes=(\d*)-(\d*)$/.exec(header.trim());
  if (!match) return null;
  let start = match[1] === '' ? null : Number(match[1]);
  let end = match[2] === '' ? null : Number(match[2]);
  if (start === null) {
    if (end === null) return null;
    start = Math.max(0, size - end);
    end = size - 1;
  } else if (end === null || end >= size) {
    end = size - 1;
  }
  if (start > end || start >= size) return null;
  return { start, end };
}

function sendHtml(res, log, html, status = 200) {
  const body = Buffer.from(html);
  log.status = status;
  log.contentType = 'text/html; charset=utf-8';
  log.cacheControl = 'no-store';
  log.bodyBytes = body.length;
  res.writeHead(status, {
    'Content-Type': 'text/html; charset=utf-8',
    'Content-Length': String(body.length),
    'Cache-Control': 'no-store',
  });
  res.end(body);
}

async function serveMedia(req, res, log, media) {
  const filePath = path.join(mediaDir, media.file);
  const stat = await fsp.stat(filePath);
  let start = 0;
  let end = stat.size - 1;
  let status = 200;
  if (req.headers.range) {
    const parsed = parseRange(req.headers.range, stat.size);
    if (!parsed) {
      log.status = 416;
      res.writeHead(416, { 'Content-Range': `bytes */${stat.size}` });
      res.end();
      return;
    }
    start = parsed.start;
    end = parsed.end;
    status = 206;
  }
  log.status = status;
  log.file = media.file;
  log.mode = media.mode;
  log.contentType = media.type;
  log.cacheControl = media.cache;
  const headers = {
    'Content-Type': media.type,
    'Content-Length': String(end - start + 1),
    'Accept-Ranges': 'bytes',
    'Cache-Control': media.cache,
    'Connection': 'close',
  };
  if (status === 206) headers['Content-Range'] = `bytes ${start}-${end}/${stat.size}`;
  res.writeHead(status, headers);
  if (req.method === 'HEAD') {
    res.end();
    return;
  }
  if (media.mode === 'stall') return streamStall(filePath, start, end, res, log);
  if (media.mode === 'throttle') return streamThrottle(filePath, start, end, res, log);
  return streamNormal(filePath, start, end, res, log);
}

function streamNormal(filePath, start, end, res, log) {
  const stream = fs.createReadStream(filePath, { start, end });
  stream.on('data', (chunk) => { log.bodyBytes += chunk.length; });
  stream.on('error', () => { if (!res.destroyed) res.destroy(); });
  stream.pipe(res);
}

async function streamStall(filePath, start, end, res, log) {
  const handle = await fsp.open(filePath, 'r');
  let closed = false;
  res.on('close', () => { closed = true; });
  const chunkSize = 64 * 1024;
  const holdAfter = 600 * 1024;
  let sent = 0;
  let held = false;
  try {
    let offset = start;
    while (offset <= end && !closed) {
      const length = Math.min(chunkSize, end - offset + 1);
      const buffer = Buffer.allocUnsafe(length);
      const { bytesRead } = await handle.read(buffer, 0, length, offset);
      if (bytesRead <= 0) break;
      if (!res.write(buffer.subarray(0, bytesRead))) {
        await waitForDrainOrClose(res);
      }
      log.bodyBytes += bytesRead;
      offset += bytesRead;
      sent += bytesRead;
      if (!held && sent >= holdAfter) {
        held = true;
        await sleep(4500);
      }
    }
    if (!closed) res.end();
  } finally {
    await handle.close();
  }
}

async function streamThrottle(filePath, start, end, res, log) {
  const handle = await fsp.open(filePath, 'r');
  let closed = false;
  res.on('close', () => { closed = true; });
  const chunkSize = 16 * 1024;
  const rate = 220 * 1024;
  try {
    let offset = start;
    while (offset <= end && !closed) {
      const length = Math.min(chunkSize, end - offset + 1);
      const buffer = Buffer.allocUnsafe(length);
      const { bytesRead } = await handle.read(buffer, 0, length, offset);
      if (bytesRead <= 0) break;
      if (!res.write(buffer.subarray(0, bytesRead))) {
        await waitForDrainOrClose(res);
      }
      log.bodyBytes += bytesRead;
      offset += bytesRead;
      if (closed) break;
      await sleep((bytesRead / rate) * 1000);
    }
    if (!closed) res.end();
  } finally {
    await handle.close();
  }
}

async function handleRequest(req, res, ctx) {
  const url = new URL(req.url, 'http://fixture.local');
  const pathname = decodeURIComponent(url.pathname);
  const log = {
    id: ctx.nextId(),
    method: req.method,
    host: req.headers.host || null,
    path: pathname,
    query: url.search,
    range: req.headers.range || null,
    status: null,
    bodyBytes: 0,
    startedAt: Date.now(),
    endedAt: null,
    completed: false,
    aborted: false,
    file: null,
    mode: null,
    contentType: null,
    cacheControl: null,
  };
  ctx.logs.push(log);
  res.on('finish', () => { log.completed = true; });
  res.on('close', () => {
    if (log.endedAt === null) log.endedAt = Date.now();
    if (!log.completed) log.aborted = true;
  });

  const nonce = url.searchParams.get('v') || '';
  if (pathname === '/page/direct') return sendHtml(res, log, directPage(nonce));
  if (pathname === '/page/multi') return sendHtml(res, log, multiPage(nonce));
  if (pathname === '/page/autoplay') return sendHtml(res, log, autoplayPage(nonce));
  if (pathname === '/page/stall') return sendHtml(res, log, stallPage(nonce));
  if (pathname === '/page/pause-seek') return sendHtml(res, log, pauseSeekPage(nonce));
  if (pathname === '/page/mse') return sendHtml(res, log, msePage(nonce));
  if (pathname === '/page/blob') return sendHtml(res, log, blobPage(nonce));
  if (pathname === '/page/cancel') return sendHtml(res, log, cancelPage(nonce));
  if (pathname === '/page/cache') return sendHtml(res, log, cachePage());
  if (pathname === '/page/redirect') return sendHtml(res, log, redirectPage(nonce));
  if (pathname === '/page/iframe') return sendHtml(res, log, iframeParentPage(`http://localhost:${ctx.port}`, nonce));
  if (pathname === '/iframe/child') return sendHtml(res, log, iframeChildPage(url.searchParams));

  if (pathname === '/media/redirect') {
    log.status = 302;
    log.contentType = 'text/plain';
    const location = `/media/main?via=redirect${nonce ? `&v=${encodeURIComponent(nonce)}` : ''}`;
    res.writeHead(302, { Location: location, 'Cache-Control': 'no-store', 'Content-Length': '0' });
    res.end();
    return;
  }

  const mediaMap = {
    '/media/main': { file: 'main.mp4', type: 'video/mp4', mode: 'normal', cache: 'no-store' },
    '/media/preview': { file: 'preview.webm', type: 'video/webm', mode: 'normal', cache: 'no-store' },
    '/media/ad': { file: 'ad.webm', type: 'video/webm', mode: 'normal', cache: 'no-store' },
    '/media/stall': { file: 'stall.mp4', type: 'video/mp4', mode: 'stall', cache: 'no-store' },
    '/media/seek': { file: 'seek.mp4', type: 'video/mp4', mode: 'throttle', cache: 'no-store' },
    '/media/cached': { file: 'preview.webm', type: 'video/webm', mode: 'normal', cache: 'public, max-age=3600' },
    '/mse/index.m3u8': { file: 'mse/index.m3u8', type: 'application/vnd.apple.mpegurl', mode: 'normal', cache: 'no-store' },
    '/mse/init.mp4': { file: 'mse/init.mp4', type: 'video/mp4', mode: 'normal', cache: 'no-store' },
  };
  let media = mediaMap[pathname];
  if (!media && pathname.startsWith('/mse/seg-') && pathname.endsWith('.m4s')) {
    media = { file: pathname.slice(1), type: 'application/octet-stream', mode: 'normal', cache: 'no-store' };
  }
  if (media) return serveMedia(req, res, log, media);

  log.status = 404;
  log.contentType = 'text/plain; charset=utf-8';
  res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8', 'Content-Length': '9' });
  res.end('not found');
}

export async function startFixtureServer() {
  const logs = [];
  let seq = 0;
  const server = http.createServer((req, res) => {
    handleRequest(req, res, { logs, nextId: () => ++seq, port: server.address().port }).catch((error) => {
      if (!res.headersSent) res.writeHead(500, { 'Content-Type': 'text/plain; charset=utf-8' });
      res.end(`fixture error: ${error.message}`);
    });
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const port = server.address().port;
  return {
    server,
    port,
    origin: `http://127.0.0.1:${port}`,
    logs,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  startFixtureServer().then((fixture) => {
    console.log(`fixture server: ${fixture.origin}`);
    console.log('pages: /page/direct /page/multi /page/autoplay /page/pause-seek /page/mse /page/blob /page/cancel /page/cache /page/redirect /page/iframe');
  }).catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
