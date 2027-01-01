import http from 'node:http';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { createAssets, createBytePattern } from './assets.mjs';
import { REDIRECTS, createPages } from './documents.mjs';
import { ensureMedia } from './media.mjs';

const FIXTURE_DIR = dirname(fileURLToPath(import.meta.url));
const DEFAULT_HOST = '127.0.0.1';
const DEFAULT_PORT = 4310;
const DEFAULT_MEDIA_DIR = join(FIXTURE_DIR, '.generated', 'media');
const MAX_BODY_BYTES = 1_048_576;
const MAX_DELAY_MS = 60_000;
const MAX_THROTTLE_BYTES_PER_SECOND = 10_000_000;
const MIN_THROTTLE_BYTES_PER_SECOND = 1024;
const CONTROL_CORS_HEADERS = {
  'access-control-allow-origin': '*',
  'access-control-allow-headers': 'content-type',
  'access-control-allow-methods': 'GET,POST,OPTIONS',
};

const HELP = `用法: node tests/fixtures/server.mjs [选项]

选项:
  --port <端口>          监听端口，0 表示由系统分配，默认 4310，环境变量 FIXTURE_PORT
  --host <地址>          监听地址，默认 127.0.0.1，环境变量 FIXTURE_HOST
  --media-dir <目录>     生成的媒体目录，默认 tests/fixtures/.generated/media
  --state-file <文件>    监听成功后写入 pid、端口和 URL，退出时删除
  --help                 显示帮助
`;

const EXTENSION_KINDS = new Map([
  ['.html', 'document'],
  ['.htm', 'document'],
  ['.css', 'style'],
  ['.js', 'script'],
  ['.json', 'data'],
  ['.png', 'image'],
  ['.svg', 'image'],
  ['.ico', 'image'],
  ['.mp4', 'media'],
  ['.bin', 'other'],
  ['.txt', 'text'],
]);

function classify(pathname) {
  const dot = pathname.lastIndexOf('.');
  if (dot >= 0) {
    const kind = EXTENSION_KINDS.get(pathname.slice(dot).toLowerCase());
    if (kind) return kind;
  }
  if (pathname === '/' || pathname.startsWith('/site/') || pathname.startsWith('/video/')) {
    return 'document';
  }
  return 'other';
}

function httpError(status, message) {
  const error = new Error(message);
  error.status = status;
  return error;
}

function readIntegerParam(params, name, minimum, maximum) {
  if (!params.has(name)) return { present: false, value: null, valid: true };
  const raw = params.get(name);
  const value = Number(raw);
  const valid =
    /^\d+$/.test(raw) && Number.isSafeInteger(value) && value >= minimum && value <= maximum;
  return { present: true, value: valid ? value : null, valid };
}

function parseConfig(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw httpError(400, 'config 必须是 JSON 对象');
  }
  const update = {};
  for (const key of Object.keys(value)) {
    if (key !== 'delayMs' && key !== 'throttleBytesPerSecond') {
      throw httpError(400, `未知配置项: ${key}`);
    }
  }
  if (Object.hasOwn(value, 'delayMs')) {
    if (!Number.isInteger(value.delayMs) || value.delayMs < 0 || value.delayMs > MAX_DELAY_MS) {
      throw httpError(400, 'delayMs 必须是 0 到 60000 的整数');
    }
    update.delayMs = value.delayMs;
  }
  if (Object.hasOwn(value, 'throttleBytesPerSecond')) {
    const rate = value.throttleBytesPerSecond;
    const valid = Number.isInteger(rate) && rate >= 0 && rate <= MAX_THROTTLE_BYTES_PER_SECOND;
    if (!valid || (rate > 0 && rate < MIN_THROTTLE_BYTES_PER_SECOND)) {
      throw httpError(400, 'throttleBytesPerSecond 必须为 0 或不小于 1024 的整数');
    }
    update.throttleBytesPerSecond = rate;
  }
  return update;
}

async function readJsonBody(request) {
  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > MAX_BODY_BYTES) throw httpError(413, '请求体过大');
    chunks.push(chunk);
  }
  if (size === 0) return {};
  try {
    return JSON.parse(Buffer.concat(chunks).toString('utf8'));
  } catch {
    throw httpError(400, '无效 JSON');
  }
}

function sendJson(response, status, value) {
  const body = Buffer.from(`${JSON.stringify(value)}\n`);
  response.writeHead(status, {
    'content-type': 'application/json; charset=utf-8',
    'content-length': String(body.length),
    'cache-control': 'no-store',
    ...CONTROL_CORS_HEADERS,
  });
  response.end(body);
}

function sendEmpty(response, status) {
  response.writeHead(status, { 'content-length': '0', ...CONTROL_CORS_HEADERS });
  response.end();
}

function textPlan(status, text, headers = {}, extra = {}) {
  const body = Buffer.from(text);
  return {
    status,
    contentType: 'text/plain; charset=utf-8',
    body,
    contentLength: body.length,
    headers,
    ...extra,
  };
}

function assetPlan(asset) {
  return {
    status: 200,
    contentType: asset.contentType,
    body: asset.body,
    contentLength: asset.body.length,
    headers: {},
  };
}

function parseRangeHeader(header, size) {
  const match = /^bytes=(\d*)-(\d*)$/.exec(header.trim());
  if (!match) return null;
  const [, rawStart, rawEnd] = match;
  if (rawStart === '' && rawEnd === '') return null;
  if (rawStart === '') {
    const suffix = Number(rawEnd);
    if (!Number.isSafeInteger(suffix) || suffix <= 0) return null;
    return { start: Math.max(0, size - suffix), end: size - 1 };
  }
  const start = Number(rawStart);
  if (!Number.isSafeInteger(start) || start >= size) return null;
  const parsedEnd = rawEnd === '' ? size - 1 : Number(rawEnd);
  if (!Number.isSafeInteger(parsedEnd) || parsedEnd < start) return null;
  return { start, end: Math.min(parsedEnd, size - 1) };
}

function mediaPlan(clip, rangeHeader) {
  const size = clip.buffer.length;
  const baseHeaders = { 'accept-ranges': 'bytes' };
  if (!rangeHeader) {
    return {
      status: 200,
      contentType: 'video/mp4',
      body: clip.buffer,
      contentLength: size,
      headers: baseHeaders,
    };
  }
  const range = parseRangeHeader(rangeHeader, size);
  if (!range) {
    const body = Buffer.from('range not satisfiable\n');
    return {
      status: 416,
      contentType: 'text/plain; charset=utf-8',
      body,
      contentLength: body.length,
      headers: { ...baseHeaders, 'content-range': `bytes */${size}` },
    };
  }
  const body = clip.buffer.subarray(range.start, range.end + 1);
  const contentRange = `bytes ${range.start}-${range.end}/${size}`;
  return {
    status: 206,
    contentType: 'video/mp4',
    body,
    contentLength: body.length,
    headers: { ...baseHeaders, 'content-range': contentRange },
    contentRange,
    range: `bytes=${range.start}-${range.end}`,
  };
}

function truncatedPlan(params) {
  const lengthParam = readIntegerParam(params, 'length', 1, MAX_BODY_BYTES);
  const sendParam = readIntegerParam(params, 'send', 0, MAX_BODY_BYTES);
  if (!lengthParam.valid || !sendParam.valid) {
    throw httpError(400, 'invalid length or send');
  }
  const declaredLength = lengthParam.present ? lengthParam.value : 8192;
  const sendBytes = sendParam.present ? sendParam.value : 2048;
  if (sendBytes >= declaredLength) {
    throw httpError(400, 'send must be smaller than length');
  }
  return {
    status: 200,
    contentType: 'application/octet-stream',
    body: createBytePattern(declaredLength),
    contentLength: declaredLength,
    headers: { connection: 'close' },
    truncate: { sendBytes },
  };
}

function resolvePlan(state, request, url) {
  const pathname = url.pathname;
  if (request.method !== 'GET' && request.method !== 'HEAD') {
    return textPlan(405, 'method not allowed\n', { allow: 'GET, HEAD' });
  }
  if (REDIRECTS.has(pathname)) {
    const target = REDIRECTS.get(pathname);
    return textPlan(302, `redirect ${target}\n`, { location: target }, { redirectTo: target });
  }
  if (pathname === '/') {
    return assetPlan(state.pages.get('/index.html'));
  }
  const page = state.pages.get(pathname);
  if (page) return assetPlan(page);
  if (pathname === '/assets/error.js') {
    return textPlan(500, 'fixture server error\n');
  }
  if (pathname.startsWith('/assets/missing.')) {
    return textPlan(404, `fixture missing resource ${pathname}\n`);
  }
  if (pathname === '/assets/truncated.bin') {
    return truncatedPlan(url.searchParams);
  }
  const asset = state.assets.get(pathname);
  if (asset) return assetPlan(asset);
  const clip = state.mediaByPath.get(pathname);
  if (clip) return mediaPlan(clip, request.headers.range);
  return textPlan(404, `fixture route not found ${pathname}\n`);
}

function beginRecord(state, request, url) {
  state.sequence += 1;
  const id = `r-${String(state.sequence).padStart(6, '0')}`;
  const record = {
    id,
    sequence: state.sequence,
    method: request.method ?? 'GET',
    url: `${url.pathname}${url.search}`,
    path: url.pathname,
    query: url.search.startsWith('?') ? url.search.slice(1) : '',
    kind: classify(url.pathname),
    status: null,
    headersSent: false,
    requestedRange: request.headers.range ?? null,
    range: null,
    contentRange: null,
    redirectTo: null,
    contentLength: null,
    declaredContentLength: null,
    bytesSent: 0,
    delayMs: 0,
    throttleBytesPerSecond: 0,
    startedAt: Date.now(),
    finishedAt: null,
    durationMs: null,
    completed: false,
    aborted: false,
    truncated: false,
    request: {
      destination: request.headers['sec-fetch-dest'] ?? null,
      referer: request.headers.referer ?? null,
      userAgent: request.headers['user-agent'] ?? null,
    },
  };
  state.records.push(record);
  return record;
}

function markFinished(record, completed) {
  if (record.finishedAt !== null) return;
  record.finishedAt = Date.now();
  record.durationMs = record.finishedAt - record.startedAt;
  record.completed = completed;
  if (!completed && !record.truncated) record.aborted = true;
}

function waitForDelay(milliseconds, response) {
  if (milliseconds <= 0 || response.destroyed) return Promise.resolve();
  return new Promise((resolvePromise) => {
    const onClose = () => {
      clearTimeout(timer);
      resolvePromise();
    };
    const timer = setTimeout(() => {
      response.off('close', onClose);
      resolvePromise();
    }, milliseconds);
    response.once('close', onClose);
  });
}

function waitUntilDrained(response) {
  return new Promise((resolvePromise) => {
    if (response.destroyed) {
      resolvePromise(false);
      return;
    }
    const cleanup = () => {
      response.off('drain', onDrain);
      response.off('close', onClose);
    };
    const onDrain = () => {
      cleanup();
      resolvePromise(true);
    };
    const onClose = () => {
      cleanup();
      resolvePromise(false);
    };
    response.once('drain', onDrain);
    response.once('close', onClose);
  });
}

function waitUntilDue(response, milliseconds) {
  return new Promise((resolvePromise) => {
    const onClose = () => {
      clearTimeout(timer);
      resolvePromise();
    };
    const timer = setTimeout(() => {
      response.off('close', onClose);
      resolvePromise();
    }, milliseconds);
    response.once('close', onClose);
  });
}

async function streamBody(response, record, body, rate) {
  const chunkSize =
    rate > 0 ? Math.max(1024, Math.min(16384, Math.floor(rate / 4))) : 65536;
  const startedAt = Date.now();
  let offset = 0;
  while (offset < body.length) {
    if (response.destroyed || response.writableEnded) return;
    if (rate > 0) {
      const due = startedAt + Math.floor((offset * 1000) / rate);
      const wait = due - Date.now();
      if (wait > 0) {
        await waitUntilDue(response, wait);
        if (response.destroyed || response.writableEnded) return;
      }
    }
    const end = Math.min(offset + chunkSize, body.length);
    const chunk = body.subarray(offset, end);
    let writable;
    try {
      writable = response.write(chunk);
    } catch {
      return;
    }
    record.bytesSent += chunk.length;
    offset = end;
    if (!writable) {
      const stillOpen = await waitUntilDrained(response);
      if (!stillOpen) return;
    }
  }
  try {
    response.end();
  } catch {
    return;
  }
}

function sendTruncated(response, record, body, sendBytes) {
  const chunk = body.subarray(0, sendBytes);
  try {
    response.write(chunk, () => {
      if (response.socket && !response.socket.destroyed) response.socket.end();
    });
    record.bytesSent = chunk.length;
  } catch {
    return;
  }
}

async function sendPlan(request, response, record, plan) {
  record.status = plan.status;
  record.contentLength = plan.contentLength;
  record.declaredContentLength = plan.contentLength;
  record.contentRange = plan.contentRange ?? null;
  record.range = plan.range ?? null;
  record.redirectTo = plan.redirectTo ?? null;
  record.truncated = Boolean(plan.truncate);
  const headers = {
    'content-type': plan.contentType,
    'content-length': String(plan.contentLength),
    'cache-control': 'no-store',
    'x-fixture-request-id': record.id,
    ...plan.headers,
  };
  if (response.destroyed || response.writableEnded) return;
  try {
    response.writeHead(plan.status, headers);
  } catch {
    return;
  }
  record.headersSent = true;
  if (request.method === 'HEAD') {
    response.end();
    return;
  }
  if (plan.truncate) {
    sendTruncated(response, record, plan.body, plan.truncate.sendBytes);
    return;
  }
  await streamBody(response, record, plan.body, record.throttleBytesPerSecond);
}

async function handleFixtureRequest(state, request, response, url) {
  const record = beginRecord(state, request, url);
  response.setHeader('x-fixture-request-id', record.id);
  response.on('finish', () => markFinished(record, true));
  response.on('close', () => {
    if (record.finishedAt === null) markFinished(record, false);
  });
  response.on('error', () => {});

  const params = url.searchParams;
  const delayParam = readIntegerParam(params, 'delay', 0, MAX_DELAY_MS);
  const rateParam = readIntegerParam(params, 'rate', 0, MAX_THROTTLE_BYTES_PER_SECOND);
  const rateValid =
    rateParam.valid &&
    (rateParam.value === null ||
      rateParam.value === 0 ||
      rateParam.value >= MIN_THROTTLE_BYTES_PER_SECOND);

  let plan;
  if (!delayParam.valid || !rateValid) {
    const invalidName = !delayParam.valid ? 'delay' : 'rate';
    plan = textPlan(400, `invalid query parameter: ${invalidName}\n`);
  } else {
    record.delayMs = delayParam.present ? delayParam.value : state.config.delayMs;
    record.throttleBytesPerSecond = rateParam.present
      ? rateParam.value
      : state.config.throttleBytesPerSecond;
    try {
      plan = resolvePlan(state, request, url);
    } catch (error) {
      plan = textPlan(error.status ?? 500, `${error.message}\n`);
    }
  }

  await waitForDelay(record.delayMs, response);
  if (response.destroyed || response.writableEnded) return;
  await sendPlan(request, response, record, plan);
}

function listRequests(state, url) {
  const params = url.searchParams;
  const sinceParam = readIntegerParam(params, 'since', 0, Number.MAX_SAFE_INTEGER);
  const limitParam = readIntegerParam(params, 'limit', 1, 10000);
  const statusParam = readIntegerParam(params, 'status', 0, 999);
  if (!sinceParam.valid || !limitParam.valid || !statusParam.valid) {
    throw httpError(400, 'invalid filter');
  }
  const kind = params.get('kind');
  const pathPrefix = params.get('pathPrefix');
  const path = params.get('path');
  const active = params.get('active');
  let list = state.records.filter(
    (record) => !sinceParam.present || record.sequence > sinceParam.value,
  );
  if (kind) list = list.filter((record) => record.kind === kind);
  if (path) list = list.filter((record) => record.path === path);
  if (pathPrefix) list = list.filter((record) => record.path.startsWith(pathPrefix));
  if (statusParam.present) list = list.filter((record) => record.status === statusParam.value);
  if (active === '1') list = list.filter((record) => record.finishedAt === null);
  if (active === '0') list = list.filter((record) => record.finishedAt !== null);
  const limit = limitParam.present ? limitParam.value : 1000;
  const selected = list.slice(0, limit);
  return {
    requests: selected,
    count: selected.length,
    total: state.records.length,
  };
}

function summarizeRequests(state) {
  const byKind = {};
  const byStatus = {};
  let bytesSentTotal = 0;
  for (const record of state.records) {
    bytesSentTotal += record.bytesSent;
    const kindBucket = (byKind[record.kind] ??= { count: 0, bytesSent: 0 });
    kindBucket.count += 1;
    kindBucket.bytesSent += record.bytesSent;
    const statusKey = record.status === null ? 'pending' : String(record.status);
    const statusBucket = (byStatus[statusKey] ??= { count: 0, bytesSent: 0 });
    statusBucket.count += 1;
    statusBucket.bytesSent += record.bytesSent;
  }
  return {
    recordedRequests: state.records.length,
    activeRequests: state.records.filter((record) => record.finishedAt === null).length,
    bytesSentTotal,
    byKind,
    byStatus,
  };
}

async function handleControl(state, request, response, url) {
  if (request.method === 'OPTIONS') {
    sendEmpty(response, 204);
    return;
  }
  const path = url.pathname;
  try {
    if (path === '/__control/health' && request.method === 'GET') {
      const summary = summarizeRequests(state);
      sendJson(response, 200, {
        ok: true,
        pid: state.pid,
        host: state.host,
        port: state.port,
        url: state.url,
        startedAt: state.startedAt,
        now: Date.now(),
        config: { ...state.config },
        recordedRequests: summary.recordedRequests,
        activeRequests: summary.activeRequests,
        mediaClips: state.media.manifest.clips.length,
      });
      return;
    }
    if (path === '/__control/media' && request.method === 'GET') {
      sendJson(response, 200, state.media.manifest);
      return;
    }
    if (path === '/__control/requests' && request.method === 'GET') {
      sendJson(response, 200, listRequests(state, url));
      return;
    }
    if (path === '/__control/stats' && request.method === 'GET') {
      sendJson(response, 200, summarizeRequests(state));
      return;
    }
    if (path === '/__control/config' && request.method === 'POST') {
      const update = parseConfig(await readJsonBody(request));
      Object.assign(state.config, update);
      sendJson(response, 200, { ok: true, config: { ...state.config } });
      return;
    }
    if (path === '/__control/reset' && request.method === 'POST') {
      await readJsonBody(request);
      const cleared = state.records.length;
      state.records.length = 0;
      state.config.delayMs = 0;
      state.config.throttleBytesPerSecond = 0;
      sendJson(response, 200, {
        ok: true,
        cleared,
        config: { ...state.config },
      });
      return;
    }
    if (path.startsWith('/__control/requests/') && request.method === 'GET') {
      const id = decodeURIComponent(path.slice('/__control/requests/'.length));
      const record = state.records.find((entry) => entry.id === id);
      if (!record) {
        sendJson(response, 404, { error: 'not_found' });
        return;
      }
      sendJson(response, 200, record);
      return;
    }
    sendJson(response, 404, { error: 'unknown_control_route' });
  } catch (error) {
    sendJson(response, error.status ?? 500, { error: error.message });
  }
}

async function handleRequest(state, request, response) {
  let url;
  try {
    url = new URL(request.url ?? '/', 'http://fixture.local');
  } catch {
    response.writeHead(400, { 'content-type': 'text/plain; charset=utf-8' });
    response.end('invalid request url\n');
    return;
  }
  if (url.pathname.startsWith('/__control/')) {
    await handleControl(state, request, response, url);
    return;
  }
  await handleFixtureRequest(state, request, response, url);
}

function createState(media) {
  const assets = createAssets();
  const mediaByPath = new Map();
  for (const clip of media.manifest.clips) {
    mediaByPath.set(clip.path, { ...clip, buffer: media.buffers.get(clip.path) });
  }
  return {
    config: { delayMs: 0, throttleBytesPerSecond: 0 },
    records: [],
    sequence: 0,
    pages: createPages(),
    assets,
    media,
    mediaByPath,
    startedAt: Date.now(),
    pid: process.pid,
    host: DEFAULT_HOST,
    port: DEFAULT_PORT,
    url: null,
  };
}

export async function startFixtureServer(options = {}) {
  const host = options.host ?? DEFAULT_HOST;
  const port = options.port ?? DEFAULT_PORT;
  const mediaDir = resolve(options.mediaDir ?? DEFAULT_MEDIA_DIR);
  const media = await ensureMedia(mediaDir);
  const state = createState(media);
  state.host = host;
  const sockets = new Set();
  const server = http.createServer((request, response) => {
    handleRequest(state, request, response).catch((error) => {
      process.stderr.write(`fixture request failed: ${error?.stack ?? error}\n`);
      if (!response.headersSent) {
        try {
          response.writeHead(500, { 'content-type': 'text/plain; charset=utf-8' });
        } catch {
          return;
        }
      }
      try {
        response.end('fixture internal error\n');
      } catch {
        return;
      }
    });
  });
  server.on('connection', (socket) => {
    sockets.add(socket);
    socket.on('close', () => sockets.delete(socket));
  });

  await new Promise((resolvePromise, rejectPromise) => {
    const onError = (error) => {
      server.off('listening', onListening);
      rejectPromise(error);
    };
    const onListening = () => {
      server.off('error', onError);
      resolvePromise();
    };
    server.once('error', onError);
    server.once('listening', onListening);
    server.listen(port, host);
  });

  const address = server.address();
  const actualPort = typeof address === 'object' && address ? address.port : port;
  const urlHost = host.includes(':') ? `[${host}]` : host;
  state.port = actualPort;
  state.url = `http://${urlHost}:${actualPort}`;

  return {
    server,
    state,
    media,
    mediaDir,
    host,
    port: actualPort,
    url: state.url,
    async stop() {
      for (const socket of sockets) socket.destroy();
      await new Promise((resolvePromise) => server.close(resolvePromise));
    },
  };
}

function parseCliOptions(argv) {
  const options = {
    host: process.env.FIXTURE_HOST || DEFAULT_HOST,
    port:
      process.env.FIXTURE_PORT !== undefined ? Number(process.env.FIXTURE_PORT) : DEFAULT_PORT,
    mediaDir: process.env.FIXTURE_MEDIA_DIR || DEFAULT_MEDIA_DIR,
    stateFile: null,
    help: false,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === '--help' || argument === '-h') {
      options.help = true;
      continue;
    }
    if (!argument.startsWith('--')) throw new Error(`未知参数: ${argument}`);
    const equals = argument.indexOf('=');
    const name = equals === -1 ? argument.slice(2) : argument.slice(2, equals);
    let value = equals === -1 ? argv[index + 1] : argument.slice(equals + 1);
    if (equals === -1) {
      index += 1;
      if (value === undefined || value.startsWith('--')) throw new Error(`缺少参数值: --${name}`);
    }
    switch (name) {
      case 'port':
        options.port = Number(value);
        break;
      case 'host':
        options.host = value;
        break;
      case 'media-dir':
        options.mediaDir = value;
        break;
      case 'state-file':
        options.stateFile = value;
        break;
      default:
        throw new Error(`未知参数: --${name}`);
    }
  }
  if (!Number.isInteger(options.port) || options.port < 0 || options.port > 65535) {
    throw new Error('--port 必须是 0 到 65535 的整数');
  }
  if (!options.host) throw new Error('--host 不能为空');
  return options;
}

async function main() {
  const options = parseCliOptions(process.argv.slice(2));
  if (options.help) {
    process.stdout.write(HELP);
    return;
  }
  const stateFile = options.stateFile ? resolve(options.stateFile) : null;
  const instance = await startFixtureServer({
    host: options.host,
    port: options.port,
    mediaDir: resolve(options.mediaDir),
  });
  if (stateFile) {
    mkdirSync(dirname(stateFile), { recursive: true });
    writeFileSync(
      stateFile,
      `${JSON.stringify(
        {
          pid: process.pid,
          host: options.host,
          port: instance.port,
          url: instance.url,
          startedAt: new Date().toISOString(),
        },
        null,
        2,
      )}\n`,
    );
  }
  process.stdout.write(`fixture server listening url=${instance.url} pid=${process.pid}\n`);

  let stopping = false;
  const shutdown = async () => {
    if (stopping) return;
    stopping = true;
    try {
      await instance.stop();
    } finally {
      if (stateFile) rmSync(stateFile, { force: true });
      process.exit(0);
    }
  };
  process.once('SIGINT', () => {
    void shutdown();
  });
  process.once('SIGTERM', () => {
    void shutdown();
  });
}

const entryPoint = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : null;
if (entryPoint !== null && import.meta.url === entryPoint) {
  main().catch((error) => {
    process.stderr.write(`fixture server failed: ${error?.message ?? error}\n`);
    process.exitCode = 1;
  });
}
