import http from 'node:http';
import https from 'node:https';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { execFileSync } from 'node:child_process';

function createTlsCertificate(directory) {
  const keyPath = path.join(directory, 'key.pem');
  const certPath = path.join(directory, 'cert.pem');
  execFileSync('openssl', [
    'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
    '-keyout', keyPath, '-out', certPath,
    '-subj', '/CN=netpulse-probe',
    '-addext', 'subjectAltName=DNS:localhost,DNS:probe.localhost,IP:127.0.0.1,IP:::1'
  ], { stdio: 'ignore' });
  return { key: fs.readFileSync(keyPath), cert: fs.readFileSync(certPath) };
}

function createTrackedServer(kind, options, handler) {
  const server = kind === 'https' ? https.createServer(options, handler) : http.createServer(handler);
  const sockets = new Set();
  server.on('connection', (socket) => {
    sockets.add(socket);
    socket.on('close', () => sockets.delete(socket));
  });
  server.keepAliveTimeout = 60_000;
  server.on('close', () => {
    for (const socket of sockets) socket.destroy();
  });
  return server;
}

function listen(server, host, port) {
  return new Promise((resolve, reject) => {
    const onError = (error) => reject(error);
    server.once('error', onError);
    server.listen({ host, port }, () => {
      server.off('error', onError);
      resolve(server.address().port);
    });
  });
}

async function listenLoopbackPair(handler, kind, tlsOptions) {
  for (let attempt = 0; attempt < 5; attempt += 1) {
    const v6 = createTrackedServer(kind, tlsOptions, handler);
    let port;
    try {
      port = await listen(v6, '::1', 0);
    } catch {
      const v4Only = createTrackedServer(kind, tlsOptions, handler);
      const v4Port = await listen(v4Only, '127.0.0.1', 0);
      return { servers: [v4Only], port: v4Port };
    }
    const v4 = createTrackedServer(kind, tlsOptions, handler);
    try {
      await listen(v4, '127.0.0.1', port);
      return { servers: [v4, v6], port };
    } catch {
      await new Promise((resolve) => v6.close(resolve));
    }
  }
  throw new Error('无法绑定 127.0.0.1/::1 同一端口');
}

function svg(width, height, label) {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">
<rect width="100%" height="100%" fill="#e8eefc"/>
<circle cx="${Math.round(width * 0.25)}" cy="${Math.round(height * 0.5)}" r="${Math.round(height * 0.3)}" fill="#4466aa"/>
<text x="${Math.round(width * 0.5)}" y="${Math.round(height * 0.55)}" font-size="${Math.round(height * 0.2)}" fill="#1b2a4a">${label}</text>
</svg>`;
}

function jsBody(bytes) {
  const header = 'window.__blobScript = (window.__blobScript || 0) + 1;\n';
  const line = '// netpulse probe payload padding line\n';
  let body = header;
  while (Buffer.byteLength(body) < bytes) body += line;
  return body.slice(0, Math.max(bytes, header.length));
}

function textBody(bytes, char = 'x') {
  return char.repeat(bytes);
}

function send(res, status, headers, body) {
  const payload = Buffer.isBuffer(body) ? body : Buffer.from(body, 'utf8');
  res.writeHead(status, {
    'Cache-Control': 'no-store',
    'Content-Type': 'text/plain; charset=utf-8',
    ...headers,
    'Content-Length': payload.length
  });
  res.end(payload);
}

function sendHtml(res, html) {
  send(res, 200, { 'Content-Type': 'text/html; charset=utf-8' }, html);
}

function streamPaced(res, body, kbps, delayMs, headers) {
  const byteRate = (kbps * 1000) / 8;
  const chunkSize = Math.max(256, Math.min(4096, Math.floor(byteRate / 8)));
  let offset = 0;
  let closed = false;
  const startTimer = setTimeout(() => {
    if (closed) return;
    res.writeHead(200, {
      'Cache-Control': 'no-store',
      'Content-Type': 'text/plain; charset=utf-8',
      ...headers,
      'Content-Length': body.length
    });
    const writeNext = () => {
      if (closed) return;
      if (offset >= body.length) {
        res.end();
        return;
      }
      const chunk = body.subarray(offset, offset + chunkSize);
      offset += chunk.length;
      res.write(chunk, () => {
        if (closed) return;
        setTimeout(writeNext, Math.max(1, Math.round((chunk.length / byteRate) * 1000)));
      });
    };
    writeNext();
  }, delayMs);
  res.on('close', () => {
    closed = true;
    clearTimeout(startTimer);
  });
}

function basicPage(crossHttp) {
  return `<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>probe basic</title>
<link rel="stylesheet" href="/asset/style.css?case=basic">
</head><body>
<main><h1 id="hero">NetPulse 网页采集探针基准页</h1>
<p>导航时序、绘制、LCP、CLS、长任务与资源加载。</p>
<img src="/asset/image.svg?case=basic" width="640" height="300" alt="hero">
<p id="shift-anchor">下方图片没有声明尺寸，加载后触发布局偏移。</p>
<img id="shift-image" src="/asset/image.svg?case=shift&delay=1000" alt="shift" style="display:block;max-width:100%;height:auto">
</main>
<iframe id="same-frame" src="/frame/basic?case=basic" width="320" height="140"></iframe>
<script src="/asset/app.js?case=basic"></script>
<script>
fetch('/api/data?case=basic');
requestAnimationFrame(function () {
  requestAnimationFrame(function () {
    var anchor = document.getElementById('shift-anchor');
    anchor.style.marginTop = '180px';
  });
});
var end = performance.now() + 80;
while (performance.now() < end) {}
</script>
</body></html>`;
}

function crossPage(crossHttp) {
  return `<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>probe cross origin</title>
<link rel="stylesheet" href="/asset/style.css?case=cross-self">
<link rel="stylesheet" href="${crossHttp}/asset/cross.css?case=cross-css">
</head><body>
<h1>跨源资源页</h1>
<img src="/asset/image.svg?case=cross-self" width="320" height="150" alt="self">
<img src="${crossHttp}/asset/cross.svg?case=cross-img" width="320" height="150" alt="cross">
<img src="${crossHttp}/asset/cross-tao.svg?case=cross-tao" width="320" height="150" alt="cross-tao">
<script src="${crossHttp}/asset/cross.js?case=cross-js"></script>
<script src="${crossHttp}/asset/cross-no-tao.js?case=cross-no-tao"></script>
<iframe id="cross-frame" src="${crossHttp}/frame/cross?case=cross-frame" width="320" height="140"></iframe>
<script>
fetch('${crossHttp}/api/cors?case=cross-fetch').then(function (r) { return r.text(); }).catch(function () {});
fetch('${crossHttp}/api/cors?case=cross-fetch-tao&tao=1').then(function (r) { return r.text(); }).catch(function () {});
fetch('${crossHttp}/api/no-cors?case=cross-no-cors').then(function (r) { return r.text(); }).catch(function () {});
</script>
</body></html>`;
}

function failPage() {
  return `<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>probe failures</title>
<script src="/asset/hijack.js?case=hijack"></script>
<script src="/asset/missing.js?case=missing"></script>
<script src="/asset/reset.js?case=reset"></script>
<script src="/asset/syntax-error.js?case=syntax"></script>
</head><body>
<h1>失败脚本与主世界劫持</h1>
<img src="/asset/image.svg?case=fail-image" width="320" height="150" alt="fail">
<script>throw new Error('inline boom');</script>
<script>fetch('/api/data?case=fail-fetch').then(function (r) { return r.text(); }).catch(function () {});</script>
</body></html>`;
}

function cachePage() {
  return `<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>probe cache</title>
<link rel="stylesheet" href="/asset/cache-style.css">
<script src="/asset/cache-app.js"></script>
</head><body>
<h1>缓存页</h1>
<img src="/asset/cache-image.svg" width="320" height="150" alt="cache">
</body></html>`;
}

function bytesPage() {
  return `<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>probe bytes</title></head><body>
<h1>字节计量页</h1>
<img src="/asset/image.svg?case=bytes-image" width="320" height="150" alt="bytes">
<script src="/asset/blob.js?case=script-plain&bytes=4096"></script>
<script>
fetch('/asset/blob.js?case=fetch-plain&bytes=4096').then(function (r) { return r.text(); });
fetch('/asset/blob.js?case=fetch-gzip&bytes=4096&gzip=1').then(function (r) { return r.text(); });
fetch('/api/data?case=bytes-api').then(function (r) { return r.text(); });
</script>
</body></html>`;
}

function slowPage(query) {
  const bytes = Number(query.get('bytes') || 16384);
  const kbps = Number(query.get('kbps') || 128);
  const delay = Number(query.get('delay') || 150);
  return `<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>probe slow</title></head><body>
<h1>慢资源与结束判定</h1>
<img src="/asset/image.svg?case=slow-image" width="320" height="150" alt="slow">
<script>
fetch('/asset/slow.bin?bytes=${bytes}&kbps=${kbps}&delay=${delay}').then(function (r) { return r.text(); }).then(function (t) {
  window.__slowBytes = t.length;
});
</script>
</body></html>`;
}

function tlsPage(selfOrigin, crossHttps) {
  return `<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>probe tls reuse</title></head><body>
<h1>TLS 顺序请求</h1>
<img src="/asset/image.svg?case=tls-image" width="320" height="150" alt="tls">
<script>
(async function () {
  for (var i = 0; i < 3; i += 1) {
    await fetch('/api/seq?id=' + i).then(function (r) { return r.text(); });
  }
  await fetch('${crossHttps}/api/cors?case=tls-cross&tao=1').then(function (r) { return r.text(); }).catch(function () {});
  await fetch('${crossHttps}/api/cors?case=tls-cross-2&tao=1').then(function (r) { return r.text(); }).catch(function () {});
})();
</script>
</body></html>`;
}

function dnsPage(crossHttps) {
  return `<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>probe dns reuse</title></head><body>
<h1>主机名解析与连接复用</h1>
<script>
(async function () {
  for (var i = 0; i < 2; i += 1) {
    await fetch('${crossHttps}/api/cors?case=dns-probe-' + i + '&tao=1').then(function (r) { return r.text(); }).catch(function () {});
  }
})();
</script>
</body></html>`;
}

function framePage(label) {
  return `<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>probe frame ${label}</title></head><body>
<h1>frame ${label}</h1>
<img src="/asset/frame.svg?frame=${label}" width="200" height="100" alt="frame">
<script src="/asset/frame.js?frame=${label}"></script>
</body></html>`;
}

function buildHandler(context) {
  return (req, res) => {
    const url = new URL(req.url, `http://${req.headers.host}`);
    const pathname = url.pathname;
    const query = url.searchParams;
    const encrypted = Boolean(req.socket.encrypted);
    const scheme = encrypted ? 'https' : 'http';
    const host = req.headers.host || '';
    const hostname = host.replace(/:\d+$/, '');
    const port = host.slice(hostname.length);
    const swappedHostname = hostname === '127.0.0.1' ? 'localhost' : '127.0.0.1';
    const crossHttp = `${scheme}://${swappedHostname}${port}`;
    const selfOrigin = `${scheme}://${host}`;

    if (pathname === '/page/basic') return sendHtml(res, basicPage(crossHttp));
    if (pathname === '/page/cross-origin') return sendHtml(res, crossPage(crossHttp));
    if (pathname === '/page/fail') return sendHtml(res, failPage());
    if (pathname === '/page/cache') return sendHtml(res, cachePage());
    if (pathname === '/page/bytes') return sendHtml(res, bytesPage());
    if (pathname === '/page/slow') return sendHtml(res, slowPage(query));
    if (pathname === '/page/tls') return sendHtml(res, tlsPage(selfOrigin, crossHttp));
    if (pathname === '/page/dns') {
      const target = `https://probe.localhost${context.httpsPort ? `:${context.httpsPort}` : ''}`;
      return sendHtml(res, dnsPage(target));
    }
    if (pathname === '/frame/basic') return sendHtml(res, framePage('same'));
    if (pathname === '/frame/cross') return sendHtml(res, framePage('cross'));

    if (pathname === '/api/data') {
      return send(res, 200, { 'Content-Type': 'application/json' }, JSON.stringify({ ok: true, case: query.get('case'), payload: 'y'.repeat(512) }));
    }
    if (pathname === '/api/cors') {
      const origin = req.headers.origin || '*';
      const headers = {
        'Content-Type': 'application/json',
        'Access-Control-Allow-Origin': origin,
        'Vary': 'Origin'
      };
      if (query.get('tao') === '1') headers['Timing-Allow-Origin'] = origin;
      return send(res, 200, headers, JSON.stringify({ ok: true, case: query.get('case') }));
    }
    if (pathname === '/api/no-cors') {
      return send(res, 200, { 'Content-Type': 'text/plain' }, 'no cors header');
    }
    if (pathname === '/api/seq') {
      return send(res, 200, { 'Content-Type': 'application/json' }, JSON.stringify({ ok: true, id: query.get('id'), pad: 'z'.repeat(256) }));
    }

    if (pathname === '/asset/reset.js') {
      req.socket.destroy();
      return;
    }
    if (pathname === '/asset/missing.js') {
      return send(res, 404, { 'Content-Type': 'text/plain' }, 'missing');
    }
    if (pathname === '/asset/syntax-error.js') {
      return send(res, 200, { 'Content-Type': 'application/javascript' }, 'function ( {');
    }
    if (pathname === '/asset/hijack.js') {
      return send(res, 200, { 'Content-Type': 'application/javascript' }, `(function () {
  window.__hijack = {
    mainWorldProbe: typeof globalThis.__netpulseProbe,
    mainWorldBinding: typeof globalThis.__netpulseProbeEmit
  };
  try { JSON.stringify = function () { return '{"tampered":true}'; }; } catch (e) {}
  try { performance.getEntriesByType = function () { return []; }; } catch (e) {}
  try { performance.clearResourceTimings(); } catch (e) {}
  try { window.PerformanceObserver = function () { throw new Error('blocked'); }; } catch (e) {}
})();`);
    }
    if (pathname === '/asset/slow.bin') {
      const bytes = Number(query.get('bytes') || 16384);
      const kbps = Number(query.get('kbps') || 128);
      const delay = Number(query.get('delay') || 150);
      return streamPaced(res, Buffer.from(textBody(bytes)), kbps, delay, {});
    }
    if (pathname === '/asset/blob.js') {
      const bytes = Number(query.get('bytes') || 4096);
      const body = Buffer.from(jsBody(bytes));
      if (query.get('gzip') === '1') {
        const compressed = zlib.gzipSync(body);
        return send(res, 200, {
          'Content-Type': 'application/javascript',
          'Content-Encoding': 'gzip',
          'Vary': 'Accept-Encoding'
        }, compressed);
      }
      return send(res, 200, { 'Content-Type': 'application/javascript' }, body);
    }

    if (pathname === '/asset/style.css') {
      return send(res, 200, { 'Content-Type': 'text/css' }, `body{font-family:sans-serif;margin:16px;color:#1b2a4a}${'/*pad*/'.repeat(64)}`);
    }
    if (pathname === '/asset/cross.css') {
      return send(res, 200, { 'Content-Type': 'text/css' }, `h1{letter-spacing:0.4px}${'/*cross pad*/'.repeat(32)}`);
    }
    if (pathname === '/asset/app.js') {
      return send(res, 200, { 'Content-Type': 'application/javascript' }, `document.documentElement.dataset.probeApp = 'ready';${'// app pad\n'.repeat(32)}`);
    }
    if (pathname === '/asset/frame.js') {
      return send(res, 200, { 'Content-Type': 'application/javascript' }, `window.__frameScript = '${query.get('frame') || 'same'}';`);
    }
    if (pathname === '/asset/cross.js' || pathname === '/asset/cross-no-tao.js') {
      return send(res, 200, { 'Content-Type': 'application/javascript' }, `window.__crossScript = '${query.get('case') || ''}';`);
    }
    if (pathname === '/asset/cache-style.css') {
      return send(res, 200, { 'Content-Type': 'text/css', 'Cache-Control': 'public, max-age=600, immutable' }, `h1{color:#223a66}${'/*cache pad*/'.repeat(32)}`);
    }
    if (pathname === '/asset/cache-app.js') {
      return send(res, 200, { 'Content-Type': 'application/javascript', 'Cache-Control': 'public, max-age=600, immutable' }, `document.documentElement.dataset.cacheApp = 'ready';${'// cache pad\n'.repeat(32)}`);
    }
    if (pathname === '/asset/cache-image.svg') {
      return send(res, 200, { 'Content-Type': 'image/svg+xml', 'Cache-Control': 'public, max-age=600, immutable' }, svg(320, 150, 'cache'));
    }
    if (pathname === '/asset/image.svg' || pathname === '/asset/frame.svg' || pathname === '/asset/cross.svg' || pathname === '/asset/cross-tao.svg') {
      const delay = Number(query.get('delay') || 0);
      const headers = { 'Content-Type': 'image/svg+xml' };
      if (pathname === '/asset/cross-tao.svg') headers['Timing-Allow-Origin'] = '*';
      const body = svg(pathname === '/asset/frame.svg' ? 200 : 320, pathname === '/asset/frame.svg' ? 100 : 150, pathname.replace('/asset/', ''));
      if (delay > 0) {
        setTimeout(() => send(res, 200, headers, body), delay);
        return;
      }
      return send(res, 200, headers, body);
    }

    return send(res, 404, { 'Content-Type': 'text/plain' }, `not found: ${pathname}`);
  };
}

export async function startTestServers() {
  const certDirectory = fs.mkdtempSync(path.join(os.tmpdir(), 'netpulse-probe-cert-'));
  const tlsOptions = createTlsCertificate(certDirectory);
  const context = { httpPort: null, httpsPort: null };
  const handler = buildHandler(context);

  const httpPair = await listenLoopbackPair(handler, 'http');
  const httpsPair = await listenLoopbackPair(handler, 'https', tlsOptions);
  context.httpPort = httpPair.port;
  context.httpsPort = httpsPair.port;

  const origins = {
    httpMain: `http://127.0.0.1:${httpPair.port}`,
    httpCross: `http://localhost:${httpPair.port}`,
    httpsMain: `https://localhost:${httpsPair.port}`,
    httpsCross: `https://127.0.0.1:${httpsPair.port}`,
    httpsProbeName: `https://probe.localhost:${httpsPair.port}`
  };

  return {
    origins,
    async close() {
      await Promise.all([...httpPair.servers, ...httpsPair.servers].map((server) => new Promise((resolve) => server.close(resolve))));
      fs.rmSync(certDirectory, { recursive: true, force: true });
    }
  };
}
