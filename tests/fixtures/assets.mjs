import zlib from 'node:zlib';

const PNG_SIGNATURE = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);

const CRC_TABLE = Array.from({ length: 256 }, (_, index) => {
  let value = index;
  for (let bit = 0; bit < 8; bit += 1) {
    value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
  }
  return value >>> 0;
});

const BASE_CSS = `*{box-sizing:border-box}
html{color-scheme:light}
body{margin:0;background:#f4f6f9;color:#18212b;font-family:system-ui,-apple-system,"Segoe UI",sans-serif;line-height:1.5}
main{width:min(960px,100% - 32px);margin:0 auto;padding:24px 0 48px}
h1{font-size:32px;margin:0 0 16px}
p{margin:0 0 16px}
img{display:block;max-width:100%;height:auto}
video{display:block;max-width:100%;height:auto;background:#000}
button{font:inherit;padding:8px 16px;margin:0 8px 8px 0;border:1px solid #1f6feb;background:#1f6feb;color:#fff;border-radius:4px;cursor:pointer}
a{color:#1f6feb}
.banner{height:160px;display:flex;align-items:center;justify-content:center;background:#f2c94c;color:#18212b;font-size:24px;margin:0 0 16px}
.controls{margin-top:16px}
.row{display:flex;flex-wrap:wrap;gap:16px}
.card{flex:1 1 280px}
`;

const APP_JS = `(function () {
  var fixture = window.__fixture;
  var status = document.getElementById("standard-status");
  if (status) status.textContent = "app ready";
  if (fixture) fixture.events.push({ name: "app-ready", at: Math.round(performance.now()) });
})();
`;

const SLOW_CSS = `body{margin:0;font-family:system-ui,sans-serif;background:#fff8e6}
main{padding:24px}
img{display:block}
`;

const SLOW_JS = `(function () {
  var fixture = window.__fixture;
  if (fixture) fixture.events.push({ name: "slow-script", at: Math.round(performance.now()) });
})();
`;

const DYNAMIC_JS = `(function () {
  var fixture = window.__fixture;
  if (fixture) fixture.events.push({ name: "dynamic-script", at: Math.round(performance.now()) });
  var status = document.getElementById("dynamic-status");
  if (status) status.textContent = "dynamic script loaded";
})();
`;

function crc32(buffer) {
  let value = 0xffffffff;
  for (const byte of buffer) {
    value = CRC_TABLE[(value ^ byte) & 0xff] ^ (value >>> 8);
  }
  return (value ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const payload = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32BE(crc32(payload), 0);
  return Buffer.concat([length, payload, checksum]);
}

export function createPng(width, height, seed) {
  const stride = width * 3 + 1;
  const raw = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y += 1) {
    const row = y * stride;
    raw[row] = 0;
    for (let x = 0; x < width; x += 1) {
      const cell = ((x >> 5) + (y >> 5) + seed) & 1;
      const factor = cell ? 0.6 : 1;
      const red = Math.round(((x * 255) / width + seed * 53) % 256);
      const green = Math.round(((y * 255) / height + seed * 97) % 256);
      const blue = Math.round((((x + y) * 255) / (width + height) + seed * 31) % 256);
      const offset = row + 1 + x * 3;
      raw[offset] = Math.round(red * factor);
      raw[offset + 1] = Math.round(green * factor);
      raw[offset + 2] = Math.round(blue * factor);
    }
  }

  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2;
  header[10] = 0;
  header[11] = 0;
  header[12] = 0;
  return Buffer.concat([
    PNG_SIGNATURE,
    pngChunk('IHDR', header),
    pngChunk('IDAT', zlib.deflateSync(raw, { level: 9 })),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

export function createBytePattern(length) {
  const buffer = Buffer.allocUnsafe(length);
  for (let index = 0; index < length; index += 1) {
    buffer[index] = ((index * 31 + 7) & 0xff) ^ ((index >> 8) & 0xff);
  }
  return buffer;
}

export function createAssets() {
  const assets = new Map();
  const add = (path, kind, contentType, body) => {
    assets.set(path, {
      kind,
      contentType,
      body: Buffer.isBuffer(body) ? body : Buffer.from(body),
    });
  };

  add('/assets/base.css', 'style', 'text/css; charset=utf-8', BASE_CSS);
  add('/assets/app.js', 'script', 'text/javascript; charset=utf-8', APP_JS);
  add('/assets/slow.css', 'style', 'text/css; charset=utf-8', SLOW_CSS);
  add('/assets/slow.js', 'script', 'text/javascript; charset=utf-8', SLOW_JS);
  add('/assets/dynamic.js', 'script', 'text/javascript; charset=utf-8', DYNAMIC_JS);
  add('/assets/logo.png', 'image', 'image/png', createPng(96, 96, 1));
  add('/assets/lcp.png', 'image', 'image/png', createPng(800, 450, 2));
  add('/assets/dynamic.png', 'image', 'image/png', createPng(640, 360, 3));
  add('/assets/slow.png', 'image', 'image/png', createPng(320, 180, 7));
  add('/assets/truncated.bin', 'other', 'application/octet-stream', createBytePattern(8192));
  return assets;
}
