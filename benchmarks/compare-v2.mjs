#!/usr/bin/env node
import { createHash, randomBytes } from 'node:crypto';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { chmod, copyFile, mkdir, open, readFile, writeFile } from 'node:fs/promises';
import { execFileSync, spawn } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startFixtureServerProcess, stopFixtureServerProcess } from '../tests/fixtures/fixture-process.mjs';
import { createControlClient } from '../tests/fixtures/fixture-control.mjs';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.dirname(scriptDir);
const env = process.env;
const passwordField = 'password';
const selfcheckOnly = process.argv.includes('--selfcheck');

const toNumber = (value, fallback) => {
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : fallback;
};

const config = {
  suites: (env.COMPARE_SUITES || 'fixture').split(',').map((value) => value.trim()).filter(Boolean),
  phases: (env.COMPARE_PHASES || 'cold,warmup,warm').split(',').map((value) => value.trim()).filter(Boolean),
  newService: {
    name: 'new',
    kind: 'v2',
    baseUrl: (env.COMPARE_NEW_BASE_URL || 'http://127.0.0.1:3000').replace(/\/$/, ''),
    binary: env.COMPARE_NEW_BIN || path.join(repoRoot, 'backend/target/release/netpulse-web'),
    args: (env.COMPARE_NEW_ARGS || '').split(/\s+/).filter(Boolean),
    manage: env.COMPARE_MANAGE_NEW !== '0',
    allowPrivateTargets: false,
    extraEnv: JSON.parse(env.COMPARE_NEW_ENV || '{}'),
  },
  oldService: {
    name: 'old',
    kind: 'old',
    baseUrl: (env.COMPARE_OLD_BASE_URL || 'http://127.0.0.1:3110').replace(/\/$/, ''),
    binary: env.COMPARE_OLD_BIN || path.join(repoRoot, '.tools/baseline/netpulse-web-d0f7686'),
    args: (env.COMPARE_OLD_ARGS || '').split(/\s+/).filter(Boolean),
    manage: env.COMPARE_MANAGE_OLD !== '0',
    extraEnv: JSON.parse(env.COMPARE_OLD_ENV || '{}'),
  },
  fixture: {
    port: toNumber(env.COMPARE_FIXTURE_PORT, 0),
    hostAlias: env.COMPARE_FIXTURE_HOST_ALIAS || null,
    websiteQuick: env.COMPARE_FIXTURE_WEBSITE_QUICK_PATH || '/site/standard.html',
    websiteFull: env.COMPARE_FIXTURE_WEBSITE_FULL_PATH || '/site/metrics.html',
    videoQuick: env.COMPARE_FIXTURE_VIDEO_QUICK_PATH || '/video/landing.html',
    videoFull: env.COMPARE_FIXTURE_VIDEO_FULL_PATH || '/video/landing.html',
  },
  external: {
    website: env.COMPARE_EXTERNAL_WEBSITE_URL || 'https://www.baidu.com/robots.txt',
    video: env.COMPARE_EXTERNAL_VIDEO_URL || 'https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4',
  },
  repeat: {
    websiteFixture: toNumber(env.COMPARE_WEBSITE_REPEAT, 2),
    websiteFull: toNumber(env.COMPARE_WEBSITE_FULL_REPEAT, 1),
    video: toNumber(env.COMPARE_VIDEO_REPEAT, 1),
  },
  maxAttempts: toNumber(env.COMPARE_MAX_ATTEMPTS, 1),
  pollIntervalMs: toNumber(env.COMPARE_POLL_INTERVAL_MS, 500),
  taskTimeoutMs: toNumber(env.COMPARE_TASK_TIMEOUT_MS, 240000),
  warmupAttempts: toNumber(env.COMPARE_WARMUP_ATTEMPTS, 2),
  idleMs: toNumber(env.COMPARE_IDLE_MS, 2000),
  batchSize: toNumber(env.COMPARE_BATCH_SIZE, 4),
  highBatchSize: toNumber(env.COMPARE_HIGH_BATCH_SIZE, 8),
  startupTimeoutMs: toNumber(env.COMPARE_STARTUP_TIMEOUT_MS, 60000),
  strict: env.COMPARE_STRICT === '1',
  localDir: path.join(scriptDir, '.local'),
  resultsRoot: path.join(scriptDir, 'v2-results'),
  v2DbPath: env.COMPARE_V2_DB_PATH || path.join(repoRoot, '.tools/baseline/compare-new.db'),
  v2ExportQuery: env.COMPARE_V2_EXPORT_QUERY || '',
  paths: {
    health: (env.COMPARE_HEALTH_PATHS || '/api/health,/api/v2/health,/health').split(','),
    login: env.COMPARE_AUTH_LOGIN_PATH || '/api/auth/login',
    register: env.COMPARE_AUTH_REGISTER_PATH || '/api/auth/register',
    v2Create: env.COMPARE_V2_CREATE_PATH || '/api/v2/tasks',
    v2List: env.COMPARE_V2_LIST_PATH || '/api/v2/tasks',
    v2Task: env.COMPARE_V2_TASK_PATH || '/api/v2/tasks/{id}',
    v2Results: env.COMPARE_V2_RESULTS_PATH || '/api/v2/tasks/{id}/results',
    v2Export: env.COMPARE_V2_EXPORT_PATH || '/api/v2/tasks/{id}/export',
    v2Metrics: env.COMPARE_V2_METRICS_PATH || '/api/v2/metrics',
    v2Events: env.COMPARE_V2_EVENTS_PATH || '/api/v2/events',
    oldCreate: env.COMPARE_OLD_CREATE_PATH || '/api/task/create',
    oldTask: env.COMPARE_OLD_TASK_PATH || '/api/task/{id}',
    oldWebsiteResult: env.COMPARE_OLD_WEBSITE_RESULT_PATH || '/api/task/{id}/result',
    oldVideoResult: env.COMPARE_OLD_VIDEO_RESULT_PATH || '/api/task/{id}/video-result',
    oldExport: env.COMPARE_OLD_EXPORT_PATH || '/api/task/{id}/export?format=xlsx',
  },
};

const runStartedAt = new Date();
const runId = runStartedAt.toISOString().replace(/[:.]/g, '-');
const runDir = path.join(config.resultsRoot, runId);
const requestLog = [];
const serviceLifecycle = [];
const taskEvidence = [];
const skippedEvidence = [];
const staticChecks = [];

let fixtureCtx = null;
let fixtureManifest = null;
let newService = null;
let oldService = null;
let v2MetricsCatalog = null;
let clkTck = 100;

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const round = (value, digits = 2) => {
  if (value === null || value === undefined || !Number.isFinite(value)) return value ?? null;
  const factor = 10 ** digits;
  return Math.round(value * factor) / factor;
};
const sha256 = (data) => createHash('sha256').update(data).digest('hex');
const mean = (values) => {
  const valid = values.filter((value) => Number.isFinite(value));
  return valid.length ? valid.reduce((sum, value) => sum + value, 0) / valid.length : null;
};
const minMax = (values) => {
  const valid = values.filter((value) => Number.isFinite(value));
  return valid.length ? { min: Math.min(...valid), max: Math.max(...valid) } : null;
};
const p95 = (values) => {
  const valid = values.filter((value) => Number.isFinite(value)).sort((left, right) => left - right);
  if (!valid.length) return null;
  const index = Math.min(valid.length - 1, Math.ceil(valid.length * 0.95) - 1);
  return valid[index];
};

function resolvePath(template, taskId) {
  return template.replaceAll('{id}', encodeURIComponent(taskId));
}

function reportSystemEnv() {
  const raw = readFileSync(path.join(repoRoot, 'config/config.toml'), 'utf8');
  const sections = {};
  let current = null;
  for (const line of raw.split('\n')) {
    const trimmed = line.trim();
    const section = trimmed.match(/^\[([a-zA-Z0-9_.-]+)\]$/);
    if (section) {
      current = section[1];
      sections[current] = sections[current] || {};
      continue;
    }
    if (!current || trimmed.startsWith('#') || trimmed === '') continue;
    const pair = trimmed.match(/^([a-zA-Z0-9_]+)\s*=\s*(.+)$/);
    if (!pair) continue;
    if (pair[1] === 'secret' || pair[1] === 'jwt_secret') continue;
    sections[current][pair[1]] = pair[2].replace(/^"|"$/g, '');
  }
  return {
    browser: sections.browser ?? null,
    video_browser: sections.video_browser ?? null,
    task: sections.task ?? null,
    server: sections.server ?? null,
  };
}

async function fileSha256(filePath) {
  if (!existsSync(filePath)) return null;
  const data = await readFile(filePath);
  return { path: path.relative(repoRoot, filePath), bytes: data.length, sha256: sha256(data) };
}

function serviceEnvOverrides(service) {
  const port = String(new URL(service.baseUrl).port || (service.baseUrl.startsWith('https') ? 443 : 80));
  const prefix = `.tools/baseline/compare-${service.name}`;
  return {
    NETPULSE__SERVER__HOST: '127.0.0.1',
    NETPULSE__SERVER__PORT: port,
    NETPULSE__DATABASE__PATH: `./${prefix}.db`,
    NETPULSE__LOGGING__FILE_DIR: `./${prefix}-logs`,
    NETPULSE__STORAGE__SCREENSHOT_DIR: `./${prefix}-screenshots`,
    NETPULSE__STORAGE__EXCEL_DIR: `./${prefix}-excel`,
    NETPULSE__STORAGE__SECURE_DIR: `./${prefix}-secure`,
    ...(service.allowPrivateTargets ? { NETPULSE__TASK__ALLOW_PRIVATE_TARGETS: 'true' } : {}),
    ...service.extraEnv,
  };
}

function readLogTail(logPath, lines = 8) {
  try {
    const text = readFileSync(logPath, 'utf8');
    return text.trimEnd().split('\n').slice(-lines).join('\n');
  } catch {
    return '';
  }
}

async function checkHealth(service) {
  for (const healthPath of config.paths.health) {
    try {
      const response = await fetch(`${service.baseUrl}${healthPath}`, { signal: AbortSignal.timeout(1500) });
      if (!response.ok) continue;
      let payload = null;
      try {
        payload = JSON.parse(await response.text());
      } catch {
        payload = null;
      }
      return { ok: true, path: healthPath, payload };
    } catch {
      // 继续尝试下一个健康路径
    }
  }
  return { ok: false };
}

async function startService(service) {
  if (!service.manage) throw new Error(`${service.name} 服务未启用托管启动`);
  if (!existsSync(service.binary)) throw new Error(`缺少二进制: ${service.binary}`);
  await stopService(service);
  await sleep(200);
  const preexisting = await checkHealth(service);
  if (preexisting.ok) {
    throw new Error(
      `${service.name} 启动前 ${service.baseUrl} 已被其他服务占用（健康检查 ${preexisting.path} 可访问）；请更换 COMPARE_${service.name.toUpperCase()}_BASE_URL`,
    );
  }
  const logPath = path.join(runDir, 'logs', `${service.name}.log`);
  await mkdir(path.dirname(logPath), { recursive: true });
  const logHandle = await open(logPath, 'a');
  const startedAt = new Date().toISOString();
  const startWall = performance.now();
  const child = spawn(service.binary, service.args, {
    cwd: repoRoot,
    env: { ...process.env, ...serviceEnvOverrides(service) },
    stdio: ['ignore', logHandle.fd, logHandle.fd],
    detached: true,
  });
  await logHandle.close();
  service.child = child;
  service.pid = child.pid;
  let exited = null;
  child.once('exit', (code, signal) => {
    exited = { code, signal };
  });
  const deadline = Date.now() + config.startupTimeoutMs;
  let health = { ok: false };
  while (Date.now() < deadline) {
    health = await checkHealth(service);
    if (health.ok) break;
    if (exited) {
      throw new Error(`${service.name} 服务提前退出 code=${exited.code} signal=${exited.signal}\n${readLogTail(logPath)}`);
    }
    await sleep(200);
  }
  if (!health.ok) {
    throw new Error(`${service.name} 服务健康检查超时 ${service.baseUrl}\n${readLogTail(logPath)}`);
  }
  const startupToHealthMs = round(performance.now() - startWall, 1);
  service.startedAt = startedAt;
  service.healthPath = health.path;
  service.version = health.payload?.data?.version ?? health.payload?.version ?? null;
  service.startupToHealthMs = startupToHealthMs;
  service.logPath = logPath;
  serviceLifecycle.push({
    service: service.name,
    action: 'start',
    at: startedAt,
    pid: service.pid,
    startupToHealthMs,
    healthPath: health.path,
    version: service.version ?? null,
    binary: path.relative(repoRoot, service.binary),
    allowPrivateTargets: Boolean(service.allowPrivateTargets),
  });
  return { startupToHealthMs, healthPath: health.path, startedAt };
}

async function stopService(service) {
  const child = service.child;
  if (!child) {
    service.pid = null;
    return;
  }
  const exited = new Promise((resolve) => child.once('exit', resolve));
  try {
    process.kill(-child.pid, 'SIGTERM');
  } catch {
    try {
      child.kill('SIGTERM');
    } catch {
      // 进程可能已经退出
    }
  }
  const result = await Promise.race([exited, sleep(5000).then(() => 'timeout')]);
  if (result === 'timeout') {
    try {
      process.kill(-child.pid, 'SIGKILL');
    } catch {
      // 忽略
    }
    await Promise.race([exited, sleep(2000)]);
  }
  serviceLifecycle.push({ service: service.name, action: 'stop', at: new Date().toISOString(), pid: child.pid });
  service.child = null;
  service.pid = null;
}

function listProcEntries() {
  const entries = [];
  let names = [];
  try {
    names = readdirSync('/proc');
  } catch {
    return entries;
  }
  for (const name of names) {
    if (!/^\d+$/.test(name)) continue;
    const pid = Number(name);
    try {
      const statText = readFileSync(`/proc/${pid}/stat`, 'utf8');
      const close = statText.lastIndexOf(')');
      const open = statText.indexOf('(');
      const comm = statText.slice(open + 1, close);
      const rest = statText.slice(close + 2).trim().split(/\s+/);
      let rssBytes = 0;
      try {
        const statusText = readFileSync(`/proc/${pid}/status`, 'utf8');
        const match = statusText.match(/^VmRSS:\s+(\d+)\s+kB$/m);
        rssBytes = match ? Number(match[1]) * 1024 : 0;
      } catch {
        rssBytes = 0;
      }
      entries.push({
        pid,
        ppid: Number(rest[1]),
        comm,
        cpuTicks: Number(rest[11]) + Number(rest[12]),
        rssBytes,
      });
    } catch {
      // 进程已退出
    }
  }
  return entries;
}

function snapshotProcessTree(rootPid) {
  if (!rootPid) return { available: false, reason: '服务 pid 未知' };
  const entries = listProcEntries();
  const byParent = new Map();
  for (const entry of entries) {
    if (!byParent.has(entry.ppid)) byParent.set(entry.ppid, []);
    byParent.get(entry.ppid).push(entry);
  }
  const root = entries.find((entry) => entry.pid === rootPid);
  if (!root) return { available: false, reason: `pid ${rootPid} 不在 /proc` };
  const tree = [];
  const queue = [root];
  while (queue.length) {
    const current = queue.shift();
    tree.push(current);
    for (const child of byParent.get(current.pid) ?? []) queue.push(child);
  }
  return {
    available: true,
    pids: tree.map((entry) => entry.pid),
    rssBytes: tree.reduce((sum, entry) => sum + entry.rssBytes, 0),
    rootRssBytes: root.rssBytes,
    processCount: tree.length,
    chromeCount: tree.filter((entry) => /chrome|chromium/i.test(entry.comm)).length,
    ticks: new Map(tree.map((entry) => [entry.pid, entry.cpuTicks])),
  };
}

class ResourceSampler {
  constructor(rootPid) {
    this.rootPid = rootPid;
    this.intervalMs = 200;
    this.timer = null;
    this.available = Boolean(rootPid);
    this.baseTicks = new Map();
    this.lastTicks = new Map();
    this.firstSeen = new Set();
    this.peakRssBytes = 0;
    this.peakRootRssBytes = 0;
    this.peakProcessCount = 0;
    this.peakChromeCount = 0;
    this.sampleCount = 0;
    this.startWall = 0;
    this.reason = null;
  }

  observe(snapshot) {
    if (!snapshot.available) {
      this.available = false;
      this.reason = snapshot.reason;
      return;
    }
    this.sampleCount += 1;
    this.peakRssBytes = Math.max(this.peakRssBytes, snapshot.rssBytes);
    this.peakRootRssBytes = Math.max(this.peakRootRssBytes, snapshot.rootRssBytes);
    this.peakProcessCount = Math.max(this.peakProcessCount, snapshot.processCount);
    this.peakChromeCount = Math.max(this.peakChromeCount, snapshot.chromeCount);
    for (const [pid, ticks] of snapshot.ticks) {
      if (!this.baseTicks.has(pid)) {
        this.baseTicks.set(pid, this.firstSeen.has(pid) ? ticks : 0);
      }
      this.firstSeen.add(pid);
      this.lastTicks.set(pid, ticks);
    }
  }

  tick() {
    this.observe(snapshotProcessTree(this.rootPid));
  }

  start() {
    const initial = snapshotProcessTree(this.rootPid);
    if (initial.available) {
      for (const [pid, ticks] of initial.ticks) {
        this.baseTicks.set(pid, ticks);
        this.firstSeen.add(pid);
      }
    }
    this.observe(initial);
    this.startWall = performance.now();
    if (this.available) {
      this.timer = setInterval(() => this.tick(), this.intervalMs);
      this.timer.unref?.();
    }
  }

  stop() {
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
    if (this.available) this.tick();
    const wallSeconds = (performance.now() - this.startWall) / 1000;
    let cpuTicks = 0;
    for (const [pid, last] of this.lastTicks) {
      const base = this.baseTicks.get(pid) ?? 0;
      if (last > base) cpuTicks += last - base;
    }
    const cpuSeconds = cpuTicks / clkTck;
    return {
      available: this.available,
      reason: this.reason,
      rootPid: this.rootPid,
      intervalMs: this.intervalMs,
      windowMs: round(wallSeconds * 1000, 1),
      sampleCount: this.sampleCount,
      cpuSeconds: round(cpuSeconds, 3),
      avgCpuPercent: wallSeconds > 0 ? round((cpuSeconds / wallSeconds) * 100, 1) : null,
      peakRssBytes: this.peakRssBytes,
      peakRootRssBytes: this.peakRootRssBytes,
      peakProcessCount: this.peakProcessCount,
      peakChromeProcessCount: this.peakChromeCount,
    };
  }
}

async function request(service, method, pathname, { body, label, parse = 'json', tolerate = false } = {}) {
  const requestStarted = performance.now();
  const headers = {};
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  if (service.token) headers.Authorization = `Bearer ${service.token}`;
  const response = await fetch(`${service.baseUrl}${pathname}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(180000),
  });
  const durationMs = round(performance.now() - requestStarted, 1);
  let payload;
  let bytes;
  if (parse === 'binary') {
    const buffer = Buffer.from(await response.arrayBuffer());
    payload = buffer;
    bytes = buffer.length;
  } else {
    const text = await response.text();
    bytes = Buffer.byteLength(text);
    try {
      payload = JSON.parse(text);
    } catch {
      payload = text;
    }
  }
  let ok;
  if (Buffer.isBuffer(payload) || typeof payload === 'string') {
    ok = response.ok;
  } else {
    ok = response.ok && !payload?.error && (payload?.code === undefined || payload.code === 0);
  }
  const entry = {
    seq: requestLog.length + 1,
    at: new Date().toISOString(),
    service: service.name,
    method,
    path: pathname,
    label: label || '',
    status: response.status,
    durationMs,
    bytes,
    ok,
    requestId: typeof payload === 'object' && !Buffer.isBuffer(payload) ? payload?.request_id ?? null : null,
  };
  requestLog.push(entry);
  if (!ok && !tolerate) {
    let detail;
    if (Buffer.isBuffer(payload)) detail = payload.toString('utf8').slice(0, 300);
    else if (typeof payload === 'string') detail = payload.slice(0, 300);
    else detail = payload?.error?.message || payload?.msg || JSON.stringify(payload)?.slice(0, 300);
    const error = new Error(`${service.name} ${method} ${pathname} 失败: HTTP ${response.status} ${detail}`);
    error.status = response.status;
    error.payload = payload;
    throw error;
  }
  return { ok, status: response.status, payload, headers: response.headers, durationMs, bytes };
}

function extractToken(payload) {
  return payload?.data?.token ?? payload?.data?.data?.token ?? null;
}

async function ensureAuth(service) {
  const label = service.name;
  const file = path.join(config.localDir, `credentials-${label}.json`);
  const envPassword = env[`COMPARE_${passwordField.toUpperCase()}`];
  let credentials;
  let source;
  if (env.COMPARE_USERNAME && envPassword) {
    credentials = { username: env.COMPARE_USERNAME, [passwordField]: envPassword };
    source = 'env';
  } else if (existsSync(file)) {
    credentials = JSON.parse(await readFile(file, 'utf8'));
    source = 'file';
  } else {
    credentials = {
      username: `compare-${label}-${randomBytes(4).toString('hex')}`,
      [passwordField]: randomBytes(18).toString('base64url'),
    };
    source = 'generated';
  }
  let login = await request(service, 'POST', config.paths.login, {
    body: credentials,
    label: `${label}:auth-login`,
    tolerate: true,
  });
  if (!login.ok) {
    let registered = await request(service, 'POST', config.paths.register, {
      body: credentials,
      label: `${label}:auth-register`,
      tolerate: true,
    });
    if (!registered.ok && source !== 'env') {
      const detail = registered.payload?.error?.message || registered.payload?.msg || '';
      if (/已存在|存在|exist|duplicate/i.test(detail)) {
        credentials = {
          username: `compare-${label}-${randomBytes(6).toString('hex')}`,
          [passwordField]: randomBytes(18).toString('base64url'),
        };
        registered = await request(service, 'POST', config.paths.register, {
          body: credentials,
          label: `${label}:auth-register-retry`,
          tolerate: true,
        });
      }
    }
    if (!registered.ok) {
      const detail = registered.payload?.error?.message || registered.payload?.msg || `HTTP ${registered.status}`;
      throw new Error(`${label} 登录与注册均失败: ${detail}`);
    }
    await mkdir(config.localDir, { recursive: true });
    await writeFile(file, JSON.stringify(credentials, null, 2), { mode: 0o600 });
    await chmod(file, 0o600);
    source = 'registered';
    login = await request(service, 'POST', config.paths.login, {
      body: credentials,
      label: `${label}:auth-login`,
      tolerate: true,
    });
  }
  if (!login.ok) {
    const detail = login.payload?.error?.message || login.payload?.msg || `HTTP ${login.status}`;
    throw new Error(`${label} 登录失败: ${detail}`);
  }
  service.token = extractToken(login.payload);
  if (!service.token) throw new Error(`${label} 登录响应缺少 token`);
  return { username: credentials.username, source, loginLatencyMs: login.durationMs };
}

async function ensureServiceRunning(service) {
  if (!service.manage) {
    const health = await checkHealth(service);
    if (!health.ok) {
      throw new Error(
        `${service.name} 服务未运行且未启用托管启动；请启动 ${service.baseUrl} 或设置 COMPARE_${service.name.toUpperCase()}_BIN 与托管变量`,
      );
    }
    service.healthPath = health.path;
    service.version = health.payload?.data?.version ?? health.payload?.version ?? null;
    return { reused: true };
  }
  const started = await startService(service);
  return { reused: false, ...started };
}

async function startFixture() {
  const stateFile = path.join(config.localDir, `fixture-${runId}.json`);
  await mkdir(config.localDir, { recursive: true });
  const handle = await startFixtureServerProcess({ port: config.fixture.port, stateFile });
  const control = createControlClient(handle.url);
  const mediaResponse = await control.control('/__control/media');
  const healthResponse = await control.control('/__control/health');
  let baseUrl = handle.url;
  if (config.fixture.hostAlias) {
    const parsed = new URL(handle.url);
    baseUrl = `${parsed.protocol}//${config.fixture.hostAlias}:${parsed.port}`;
  }
  fixtureCtx = {
    handle,
    baseUrl,
    reachableUrl: handle.url,
    control,
    media: mediaResponse.value,
    health: healthResponse.value,
    stateFile,
  };
  fixtureManifest = {
    baseUrl: handle.url,
    aliasBaseUrl: baseUrl,
    media: mediaResponse.value,
    health: healthResponse.value,
    mediaClips: mediaResponse.value?.clips?.length ?? null,
  };
  return fixtureCtx;
}

async function stopFixture() {
  if (!fixtureCtx) return;
  await stopFixtureServerProcess(fixtureCtx.handle);
  fixtureCtx = null;
}

async function resetFixture() {
  if (!fixtureCtx) return;
  await fixtureCtx.control.reset();
}

async function collectFixtureEvidence(targetUrl) {
  if (!fixtureCtx) return { available: false, reason: 'fixture 未启动' };
  const records = await fixtureCtx.control.requests();
  const parsed = new URL(targetUrl);
  const targetQuery = parsed.search.replace(/^\?/, '');
  const document = records.filter(
    (record) => record.path === parsed.pathname && (record.query || '') === targetQuery,
  );
  const media = records.filter((record) => record.kind === 'media');
  const countsByKind = {};
  const bytesByKind = {};
  for (const record of records) {
    countsByKind[record.kind] = (countsByKind[record.kind] || 0) + 1;
    bytesByKind[record.kind] = (bytesByKind[record.kind] || 0) + (record.bytesSent || 0);
  }
  return {
    available: true,
    targetPath: parsed.pathname,
    targetQuery,
    totalRequests: records.length,
    countsByKind,
    bytesByKind,
    document: document.map((record) => ({
      id: record.id,
      method: record.method,
      path: record.path,
      query: record.query,
      status: record.status,
      bytesSent: record.bytesSent,
      contentLength: record.contentLength,
      completed: record.completed,
      aborted: record.aborted,
      truncated: record.truncated,
      durationMs: record.durationMs,
    })),
    media: media.map((record) => ({
      id: record.id,
      path: record.path,
      query: record.query,
      status: record.status,
      bytesSent: record.bytesSent,
      contentLength: record.contentLength,
      completed: record.completed,
      aborted: record.aborted,
      truncated: record.truncated,
      durationMs: record.durationMs,
      range: record.range,
      contentRange: record.contentRange,
    })),
  };
}

function makeV2Target(spec) {
  if (spec.suite === 'fixture') {
    return `${fixtureCtx.baseUrl}${spec.targetPath}`;
  }
  return spec.target;
}

async function v2CreateTask(spec, label) {
  const target = makeV2Target(spec);
  const body = {
    task_type: spec.taskType,
    mode: spec.mode,
    targets: [target],
    repeat_count: spec.repeatCount,
    max_attempts: config.maxAttempts,
  };
  const created = await request(newService, 'POST', config.paths.v2Create, {
    body,
    label: `${label}:create`,
  });
  const data = created.payload.data;
  const taskId = data?.task?.task_id ?? data?.task_id;
  if (!taskId) throw new Error(`创建响应缺少 task_id: ${JSON.stringify(data).slice(0, 200)}`);
  return { taskId, target, createLatencyMs: created.durationMs, createData: data };
}

async function v2WaitTerminal(taskId, label) {
  const pollStarted = performance.now();
  let polls = 0;
  let detail = null;
  for (;;) {
    if (performance.now() - pollStarted > config.taskTimeoutMs) {
      throw new Error(`等待 v2 任务终态超时: ${label} ${taskId}`);
    }
    const response = await request(newService, 'GET', resolvePath(config.paths.v2Task, taskId), {
      label: `${label}:poll`,
    });
    detail = response.payload.data;
    polls += 1;
    const status = detail.task?.status;
    if (['completed', 'failed', 'cancelled'].includes(status)) {
      return { detail, polls, waitMs: round(performance.now() - pollStarted, 1) };
    }
    await sleep(config.pollIntervalMs);
  }
}

async function v2FetchResults(taskId, label) {
  const response = await request(newService, 'GET', resolvePath(config.paths.v2Results, taskId), {
    label: `${label}:results`,
  });
  const data = response.payload.data;
  if (data?.task && Array.isArray(data.items)) return { data, durationMs: response.durationMs };
  const candidate = data?.tasks?.find((entry) => entry.task?.task_id === taskId) ?? data?.tasks?.[0];
  if (candidate?.task && Array.isArray(candidate.items)) {
    return { data: candidate, resultSet: data, durationMs: response.durationMs };
  }
  throw new Error(`结果响应结构不符合 TaskResults/ResultSet: ${JSON.stringify(data).slice(0, 300)}`);
}

async function v2DownloadExport(taskId, label) {
  const suffix = config.v2ExportQuery ? `?${config.v2ExportQuery}` : '';
  const exportPath = resolvePath(config.paths.v2Export, taskId) + suffix;
  const response = await request(newService, 'GET', exportPath, {
    label: `${label}:export`,
    parse: 'binary',
    tolerate: true,
  });
  if (!response.ok) {
    let detail = `HTTP ${response.status}`;
    try {
      detail += ` ${response.payload.toString('utf8').slice(0, 200)}`;
    } catch {
      // 忽略
    }
    return { available: false, path: exportPath, status: response.status, error: detail };
  }
  const contentType = response.headers.get('content-type') || '';
  const buffer = response.payload;
  let extension = 'bin';
  let parsed = null;
  if (contentType.includes('ndjson') || contentType.includes('jsonl')) {
    extension = 'ndjson';
    const lines = buffer.toString('utf8').split('\n').filter(Boolean);
    const kinds = {};
    let invalidLines = 0;
    let header = null;
    let includesTask = false;
    let metricTaskMatches = true;
    for (const line of lines) {
      try {
        const value = JSON.parse(line);
        kinds[value.kind] = (kinds[value.kind] || 0) + 1;
        if (value.kind === 'export_header') {
          header = value;
          includesTask = Array.isArray(value.task_ids) ? value.task_ids.includes(taskId) : false;
        }
        if (value.kind === 'metric' && value.context?.task_id !== taskId) metricTaskMatches = false;
      } catch {
        invalidLines += 1;
      }
    }
    parsed = {
      kind: 'ndjson',
      lineCount: lines.length,
      kinds,
      invalidLines,
      includesTask,
      metricTaskMatches,
      header: header ? { export_version: header.export_version, scope: header.scope, task_ids: header.task_ids, counts: header.counts } : null,
    };
  } else if (contentType.includes('json')) {
    extension = 'json';
    try {
      const value = JSON.parse(buffer.toString('utf8'));
      parsed = { kind: 'json', keys: Object.keys(value) };
    } catch {
      parsed = { kind: 'json', parseError: true };
    }
  } else if (contentType.includes('xlsx') || contentType.includes('spreadsheet')) {
    extension = 'xlsx';
    parsed = { kind: 'xlsx' };
  } else if (contentType.includes('csv')) {
    extension = 'csv';
    parsed = { kind: 'csv', lineCount: buffer.toString('utf8').split('\n').filter(Boolean).length };
  }
  const exportFile = path.join(runDir, 'exports', `${label}.${extension}`);
  await mkdir(path.dirname(exportFile), { recursive: true });
  await writeFile(exportFile, buffer);
  return {
    available: true,
    path: exportPath,
    status: response.status,
    contentType,
    bytes: buffer.length,
    sha256: sha256(buffer),
    file: path.relative(repoRoot, exportFile),
    durationMs: response.durationMs,
    parsed,
  };
}

async function v2FetchEvents(taskId, label) {
  let cursor = null;
  const events = [];
  const kinds = {};
  let pages = 0;
  for (;;) {
    const params = new URLSearchParams({ limit: '200', task_id: taskId });
    if (cursor) params.set('after', cursor);
    const response = await request(newService, 'GET', `${config.paths.v2Events}?${params.toString()}`, {
      label: `${label}:events:${pages + 1}`,
      tolerate: true,
    });
    if (!response.ok) {
      return {
        available: false,
        status: response.status,
        error: response.payload?.error?.message || `HTTP ${response.status}`,
      };
    }
    const data = response.payload.data;
    for (const event of data.events || []) {
      events.push(event);
      kinds[event.type] = (kinds[event.type] || 0) + 1;
    }
    pages += 1;
    if (!data.has_more || !data.next_cursor || pages >= 50) break;
    cursor = data.next_cursor;
  }
  return { available: true, pages, eventCount: events.length, kinds, events };
}

async function dbReconcileV2(taskId, results) {
  if (!existsSync(config.v2DbPath)) return { available: false, reason: `数据库不存在: ${config.v2DbPath}` };
  try {
    const { DatabaseSync } = await import('node:sqlite');
    const snapshotDir = path.join(config.localDir, `db-snapshot-${runId}`);
    await mkdir(snapshotDir, { recursive: true });
    const snapshotPath = path.join(snapshotDir, path.basename(config.v2DbPath));
    for (const suffix of ['', '-wal', '-shm']) {
      if (existsSync(config.v2DbPath + suffix)) {
        await copyFile(config.v2DbPath + suffix, snapshotPath + suffix);
      }
    }
    const db = new DatabaseSync(snapshotPath);
    const taskRow = db.prepare('SELECT id, status, created_at, started_at, finished_at, mode, repeat_count FROM v2_task WHERE id = ?').get(taskId);
    const itemCount = db.prepare('SELECT COUNT(*) AS count FROM v2_item WHERE task_id = ?').get(taskId)?.count ?? null;
    const attemptCount =
      db
        .prepare('SELECT COUNT(*) AS count FROM v2_attempt a JOIN v2_item i ON a.item_id = i.id WHERE i.task_id = ?')
        .get(taskId)?.count ?? null;
    const sampleCount =
      db
        .prepare('SELECT COUNT(*) AS count FROM v2_sample s JOIN v2_attempt a ON s.attempt_id = a.id JOIN v2_item i ON a.item_id = i.id WHERE i.task_id = ?')
        .get(taskId)?.count ?? null;
    const artifactCount =
      db
        .prepare('SELECT COUNT(*) AS count FROM v2_artifact ar JOIN v2_attempt a ON ar.attempt_id = a.id JOIN v2_item i ON a.item_id = i.id WHERE i.task_id = ?')
        .get(taskId)?.count ?? null;
    db.close();
    const resultItems = results.items || [];
    const attempts = resultItems.reduce((sum, item) => sum + item.attempts.length, 0);
    const samples = resultItems.reduce((sum, item) => sum + item.attempts.reduce((inner, attempt) => inner + attempt.samples.length, 0), 0);
    const artifacts = resultItems.reduce((sum, item) => sum + item.attempts.reduce((inner, attempt) => inner + attempt.artifacts.length, 0), 0);
    return {
      available: true,
      taskRow,
      counts: { itemCount, attemptCount, sampleCount, artifactCount },
      apiCounts: { itemCount: resultItems.length, attemptCount: attempts, sampleCount: samples, artifactCount: artifacts },
      matches: {
        taskStatus: taskRow?.status === results.task.status,
        itemCount: itemCount === resultItems.length,
        attemptCount: attemptCount === attempts,
        sampleCount: sampleCount === samples,
        artifactCount: artifactCount === artifacts,
      },
    };
  } catch (error) {
    return { available: false, reason: error.message };
  }
}

function pickLatestAttempt(item) {
  if (!item.attempts?.length) return null;
  const byId = item.attempts.find((attempt) => attempt.attempt_id === item.latest_attempt_id);
  return byId ?? item.attempts[item.attempts.length - 1];
}

function sampleOf(attempt, metricId) {
  const sample = attempt?.samples?.find((entry) => entry.metric_id === metricId);
  if (!sample) return { status: 'missing', value: null, unit: null, reason: null };
  return {
    status: sample.status,
    value: sample.status === 'observed' ? sample.value : null,
    unit: sample.unit ?? null,
    reason: sample.reason?.code ?? null,
  };
}

function observedValue(attempt, metricId) {
  const sample = sampleOf(attempt, metricId);
  return sample.status === 'observed' ? sample.value : null;
}

function computeContractSummaries(task, items) {
  const execution = { planned: items.length, not_started: 0, running: 0, completed: 0, failed: 0, cancelled: 0 };
  let complete = 0;
  const playbackCounts = { played: 0, failed: 0, blocked: 0, not_started: 0 };
  for (const item of items) {
    const latest = item.attempts?.length ? item.attempts[item.attempts.length - 1] : null;
    if (!latest) {
      execution.not_started += 1;
      continue;
    }
    if (latest.status in execution) execution[latest.status] += 1;
    if (task.task_type === 'video') {
      const state = latest.playback?.state;
      if (state in playbackCounts) playbackCounts[state] += 1;
    }
    const byMetric = new Map((latest.samples || []).map((sample) => [sample.metric_id, sample]));
    const accounted = task.metric_ids.every((metricId) => {
      const sample = byMetric.get(metricId);
      return sample && ['observed', 'nullable', 'unsupported'].includes(sample.status);
    });
    if (latest.status === 'completed' && latest.validity === 'valid' && accounted) complete += 1;
  }
  const completeness = {
    numerator: complete,
    denominator: items.length,
    rate: items.length ? complete / items.length : null,
  };
  const playback = task.task_type === 'video' ? (() => {
    const denominator = playbackCounts.played + playbackCounts.failed;
    return { ...playbackCounts, denominator, rate: denominator ? playbackCounts.played / denominator : null };
  })() : null;
  return { execution, completeness, playback };
}

function summarizeV2Task({ results, mode, taskType, phase, suite, observedMs, resultsDurationMs }) {
  const { task, items } = results;
  const createdMs = Date.parse(task.created_at);
  const startedMs = task.started_at ? Date.parse(task.started_at) : null;
  const finishedMs = task.finished_at ? Date.parse(task.finished_at) : null;
  const computed = computeContractSummaries(task, items);
  const itemSummaries = items.map((item) => {
    const latest = pickLatestAttempt(item);
    const attemptStartMs = latest?.started_at ? Date.parse(latest.started_at) : null;
    const attemptFinishMs = latest?.finished_at ? Date.parse(latest.finished_at) : null;
    const fcp = observedValue(latest, 'website.fcp_ms');
    const lcp = observedValue(latest, 'website.lcp_ms');
    const startup = observedValue(latest, 'video.startup_ms');
    const firstFrameEvent = latest?.events?.find((event) => event.kind === 'first_frame') ?? null;
    return {
      item_id: item.item_id,
      target: item.target,
      repeat_index: item.repeat_index,
      latest_attempt_id: item.latest_attempt_id,
      attempts_count: item.attempts.length,
      latest_attempt: latest
        ? {
            attempt_id: latest.attempt_id,
            sequence: latest.sequence,
            kind: latest.kind,
            status: latest.status,
            validity: latest.validity,
            invalid_reasons: latest.invalid_reasons,
            playback: latest.playback,
            started_at: latest.started_at,
            finished_at: latest.finished_at,
            error: latest.error,
            sample_count: latest.samples.length,
            artifact_count: latest.artifacts.length,
            event_count: latest.events.length,
          }
        : null,
      metrics: {
        'website.fcp_ms': sampleOf(latest, 'website.fcp_ms'),
        'website.lcp_ms': sampleOf(latest, 'website.lcp_ms'),
        'website.dom_content_loaded_ms': sampleOf(latest, 'website.dom_content_loaded_ms'),
        'website.load_ms': sampleOf(latest, 'website.load_ms'),
        'website.response_status': sampleOf(latest, 'website.response_status'),
        'website.transfer_bytes': sampleOf(latest, 'website.transfer_bytes'),
        'video.startup_ms': sampleOf(latest, 'video.startup_ms'),
        'video.http_status': sampleOf(latest, 'video.http_status'),
        'video.media_payload_bytes': sampleOf(latest, 'video.media_payload_bytes'),
      },
      first_screen_ms: fcp,
      first_frame_ms: startup,
      lcp_ms: lcp,
      first_frame_event_ms: firstFrameEvent ? firstFrameEvent.at_ms : null,
      create_to_attempt_start_ms: Number.isFinite(createdMs) && Number.isFinite(attemptStartMs) ? attemptStartMs - createdMs : null,
      attempt_duration_ms:
        Number.isFinite(attemptStartMs) && Number.isFinite(attemptFinishMs) ? attemptFinishMs - attemptStartMs : null,
    };
  });
  const firstScreens = itemSummaries.map((item) => item.first_screen_ms).filter(Number.isFinite);
  const firstFrames = itemSummaries.map((item) => item.first_frame_ms).filter(Number.isFinite);
  const createToScreen = itemSummaries
    .map((item) => (Number.isFinite(item.create_to_attempt_start_ms) && Number.isFinite(item.first_screen_ms)
      ? item.create_to_attempt_start_ms + item.first_screen_ms
      : null))
    .filter(Number.isFinite);
  const createToFrame = itemSummaries
    .map((item) => (Number.isFinite(item.create_to_attempt_start_ms) && Number.isFinite(item.first_frame_ms)
      ? item.create_to_attempt_start_ms + item.first_frame_ms
      : null))
    .filter(Number.isFinite);
  const eventFrame = itemSummaries
    .map((item) => (Number.isFinite(item.create_to_attempt_start_ms) && Number.isFinite(item.first_frame_event_ms)
      ? item.create_to_attempt_start_ms + item.first_frame_event_ms
      : null))
    .filter(Number.isFinite);
  const timing = {
    create_to_terminal_ms: Number.isFinite(createdMs) && Number.isFinite(finishedMs) ? finishedMs - createdMs : null,
    create_to_terminal_observed_ms: round(observedMs, 1),
    queue_ms: Number.isFinite(createdMs) && Number.isFinite(startedMs) ? startedMs - createdMs : null,
    execution_ms: Number.isFinite(startedMs) && Number.isFinite(finishedMs) ? finishedMs - startedMs : null,
    first_screen_ms: { mean: round(mean(firstScreens)), min: round(minMax(firstScreens)?.min), max: round(minMax(firstScreens)?.max), values: firstScreens },
    first_frame_ms: { mean: round(mean(firstFrames)), min: round(minMax(firstFrames)?.min), max: round(minMax(firstFrames)?.max), values: firstFrames },
    create_to_first_screen_ms: {
      mean: round(mean(createToScreen)),
      values: createToScreen,
      definition: 'created_at→attempt.started_at + website.fcp_ms；不含 attempt 内浏览器启动与导航前置时间，为下限估计',
    },
    create_to_first_frame_ms: {
      mean: round(mean(createToFrame)),
      values: createToFrame,
      definition: 'created_at→attempt.started_at + video.startup_ms；不含 attempt 内启动前置时间，为下限估计',
    },
    create_to_first_frame_event_ms: { mean: round(mean(eventFrame)), values: eventFrame },
    results_fetch_ms: resultsDurationMs ?? null,
  };
  return {
    task,
    mode,
    taskType,
    phase,
    suite,
    items: itemSummaries,
    computed,
    completeness: task.completeness,
    execution: task.execution,
    playback: task.playback,
    timing,
    firstScreenValues: firstScreens,
    firstFrameValues: firstFrames,
  };
}

function addCheck(checks, id, condition, details = {}) {
  checks.push({
    id,
    status: condition === null ? 'skip' : condition ? 'pass' : 'fail',
    expected: details.expected ?? null,
    actual: details.actual ?? null,
    note: details.note ?? null,
  });
}

function reconcileV2Task({ summary, task, detail, results, fixtureEvidence, eventsEvidence, dbEvidence, exportEvidence, metricDefinitions, scenario, coldInfo }) {
  const checks = [];
  const items = results.items;
  const targetTask = results.task;
  const modePolicy = v2MetricsCatalog?.modes?.find((policy) => policy.mode === `${task.task_type}.${task.mode}`);
  addCheck(checks, 'item_count_matches_targets', items.length === task.target_count * task.repeat_count, {
    expected: task.target_count * task.repeat_count,
    actual: items.length,
  });
  const latestConsistent = items.every((item) => {
    if (!item.attempts.length) return item.latest_attempt_id === null;
    return item.latest_attempt_id === item.attempts[item.attempts.length - 1].attempt_id;
  });
  addCheck(checks, 'latest_attempt_id_is_last_attempt', latestConsistent, {
    expected: 'latest_attempt_id 等于 attempts 最后一项',
    actual: items.map((item) => ({ item_id: item.item_id, latest: item.latest_attempt_id, last: item.attempts.at(-1)?.attempt_id ?? null })),
  });
  const executionMatch = JSON.stringify(summary.computed.execution) === JSON.stringify(task.execution);
  addCheck(checks, 'execution_summary_matches_items', executionMatch, {
    expected: task.execution,
    actual: summary.computed.execution,
  });
  const completenessMatch =
    summary.computed.completeness.numerator === task.completeness.numerator &&
    summary.computed.completeness.denominator === task.completeness.denominator &&
    (summary.computed.completeness.rate === task.completeness.rate ||
      Math.abs((summary.computed.completeness.rate ?? 0) - (task.completeness.rate ?? 0)) < 1e-9);
  addCheck(checks, 'completeness_matches_items', completenessMatch, {
    expected: task.completeness,
    actual: summary.computed.completeness,
  });
  if (task.task_type === 'video') {
    const playbackMatch = JSON.stringify(summary.computed.playback) === JSON.stringify(task.playback);
    addCheck(checks, 'playback_summary_matches_items', playbackMatch, {
      expected: task.playback,
      actual: summary.computed.playback,
    });
  }
  const metricIdsKnown = Array.isArray(metricDefinitions)
    ? task.metric_ids.every((id) => metricDefinitions.some((definition) => definition.metric_id === id))
    : null;
  addCheck(checks, 'metric_definitions_cover_task_metrics', metricIdsKnown, {
    expected: task.metric_ids,
    actual: metricDefinitions ? metricDefinitions.map((definition) => definition.metric_id) : null,
    note: metricIdsKnown === null ? '详情响应缺少 metric_definitions' : null,
  });
  if (modePolicy) {
    const withinPolicy = task.metric_ids.every((id) => modePolicy.metric_ids.includes(id));
    addCheck(checks, 'metric_ids_within_mode_policy', withinPolicy, {
      expected: modePolicy.metric_ids,
      actual: task.metric_ids,
    });
  } else {
    addCheck(checks, 'metric_ids_within_mode_policy', null, {
      note: '指标目录不可用，跳过模式策略检查',
    });
  }
  const expectedDocuments = fixtureEvidence?.available ? fixtureEvidence.document : null;
  if (fixtureEvidence?.available) {
    addCheck(checks, 'fixture_target_document_served', Boolean(expectedDocuments?.some((record) => record.status === 200)), {
      expected: 'fixture 记录中存在 200 的目标文档请求',
      actual: expectedDocuments,
    });
  }
  if (task.task_type === 'website') {
    const statusValues = items.map((item) => {
      const latest = pickLatestAttempt(item);
      return observedValue(latest, 'website.response_status');
    });
    addCheck(
      checks,
      'website_response_status_observed_200',
      statusValues.length > 0 && statusValues.every((value) => value === 200),
      { expected: 200, actual: statusValues },
    );
    const fixtureStatus = expectedDocuments?.map((record) => record.status) ?? null;
    if (fixtureStatus) {
      addCheck(
        checks,
        'website_status_matches_fixture',
        statusValues.every((value) => fixtureStatus.includes(value)),
        { expected: fixtureStatus, actual: statusValues, note: '比较 API 状态码与 fixture 记录状态码' },
      );
    }
    if (fixtureEvidence?.available) {
      const documentBytes = fixtureEvidence.document.reduce((sum, record) => sum + (record.bytesSent || 0), 0);
      const transferValues = items
        .map((item) => observedValue(pickLatestAttempt(item), 'website.transfer_bytes'))
        .filter(Number.isFinite);
      if (documentBytes > 0 && transferValues.length > 0) {
        const transferSum = transferValues.reduce((sum, value) => sum + value, 0);
        const ratio = transferSum / documentBytes;
        addCheck(checks, 'website_transfer_bytes_match_fixture', ratio >= 0.95 && ratio <= 1.25, {
          expected: documentBytes,
          actual: transferSum,
          ratio: round(ratio, 3),
          note: 'transfer_bytes 为主文档传输字节，包含响应头；fixture bytesSent 只含正文',
        });
      }
    }
  }
  if (task.task_type === 'video') {
    const statuses = items.map((item) => observedValue(pickLatestAttempt(item), 'video.http_status'));
    addCheck(
      checks,
      'video_http_status_observed_2xx',
      statuses.length > 0 && statuses.every((value) => Number.isFinite(value) && value >= 200 && value < 400),
      { expected: '2xx/3xx', actual: statuses },
    );
    const played = items.filter((item) => pickLatestAttempt(item)?.playback?.state === 'played');
    const startups = played.map((item) => observedValue(pickLatestAttempt(item), 'video.startup_ms'));
    addCheck(
      checks,
      'video_played_has_startup_metric',
      played.length === 0 || (startups.length === played.length && startups.every(Number.isFinite)),
      { expected: '每次 played 尝试都观测到 video.startup_ms', actual: { played: played.length, startups } },
    );
    if (fixtureEvidence?.available) {
      const mediaBytes = fixtureEvidence.media.reduce((sum, record) => sum + (record.bytesSent || 0), 0);
      const metricBytes = items
        .map((item) => observedValue(pickLatestAttempt(item), 'video.media_payload_bytes'))
        .filter(Number.isFinite);
      addCheck(
        checks,
        'video_media_request_matches_fixture',
        fixtureEvidence.media.length > 0 && mediaBytes > 0 && metricBytes.length > 0 && metricBytes.every((value) => value > 0),
        {
          expected: 'fixture 媒体请求 bytesSent>0 且 video.media_payload_bytes>0',
          actual: { fixtureMediaRequests: fixtureEvidence.media.length, fixtureMediaBytes: mediaBytes, metricBytes },
        },
      );
      if (mediaBytes > 0 && metricBytes.length > 0) {
        const metricSum = metricBytes.reduce((sum, value) => sum + value, 0);
        const ratio = metricSum / mediaBytes;
        addCheck(checks, 'video_media_bytes_match_fixture', ratio >= 0.9 && ratio <= 1.1, {
          expected: mediaBytes,
          actual: metricSum,
          ratio: round(ratio, 3),
          note: 'video.media_payload_bytes 按浏览器 Network.dataReceived dataLength 累加；fixture bytesSent 为服务端实际发送的正文，单次 Range 请求返回 206；两者比值超过 ±10% 记为不一致',
        });
      }
    }
    const frameRows = items.map((item) => {
      const latest = pickLatestAttempt(item);
      const firstFrameEvent = latest?.events?.find((event) => event.kind === 'first_frame') ?? null;
      return {
        item_id: item.item_id,
        playback_state: latest?.playback?.state ?? null,
        startup_ms: observedValue(latest, 'video.startup_ms'),
        first_frame_event_ms: firstFrameEvent ? firstFrameEvent.at_ms : null,
      };
    });
    const suspiciousZeroStartup = frameRows.filter(
      (row) => row.playback_state === 'played' && row.startup_ms === 0 && Number.isFinite(row.first_frame_event_ms) && row.first_frame_event_ms > 50,
    );
    addCheck(checks, 'video_startup_consistent_with_first_frame_event', suspiciousZeroStartup.length === 0, {
      expected: 'played 且 first_frame 事件存在（>50ms）时 video.startup_ms 不应为 0',
      actual: frameRows,
      note: 'startup_ms 定义为 first_frame_after_play - play_request；自动播放页面的 play_request 晚于首帧时可能被截为 0',
    });
  }
  if (eventsEvidence) {
    if (eventsEvidence.available) {
      const attempts = items.reduce((sum, item) => sum + item.attempts.length, 0);
      const samples = items.reduce((sum, item) => sum + item.attempts.reduce((inner, attempt) => inner + attempt.samples.length, 0), 0);
      const kinds = eventsEvidence.kinds;
      addCheck(checks, 'events_match_result_counts', kinds['task.created'] === 1 && kinds['task.finished'] === 1 && kinds['attempt.finished'] === attempts && kinds['sample.recorded'] === samples, {
        expected: { 'task.created': 1, 'task.finished': 1, 'attempt.finished': attempts, 'sample.recorded': samples },
        actual: kinds,
      });
    } else {
      addCheck(checks, 'events_match_result_counts', null, { note: `事件接口不可用: ${eventsEvidence.status ?? ''} ${eventsEvidence.error ?? ''}` });
    }
  }
  if (dbEvidence) {
    if (dbEvidence.available) {
      addCheck(
        checks,
        'sqlite_matches_results',
        dbEvidence.matches.taskStatus &&
          dbEvidence.matches.itemCount &&
          dbEvidence.matches.attemptCount &&
          dbEvidence.matches.sampleCount &&
          dbEvidence.matches.artifactCount,
        {
          expected: dbEvidence.apiCounts,
          actual: { ...dbEvidence.counts, taskStatus: dbEvidence.taskRow?.status ?? null },
        },
      );
    } else {
      addCheck(checks, 'sqlite_matches_results', null, { note: `SQLite 不可用: ${dbEvidence.reason}` });
    }
  }
  if (exportEvidence) {
    let exported;
    if (!exportEvidence.available) exported = false;
    else if (exportEvidence.parsed?.kind === 'ndjson') {
      exported = exportEvidence.parsed.invalidLines === 0 && exportEvidence.parsed.includesTask && exportEvidence.parsed.metricTaskMatches;
    } else {
      exported = exportEvidence.bytes > 0;
    }
    addCheck(checks, 'export_downloaded', exported, {
      expected: '导出响应成功且包含任务数据',
      actual: exportEvidence.available
        ? { contentType: exportEvidence.contentType, bytes: exportEvidence.bytes, parsed: exportEvidence.parsed }
        : { status: exportEvidence.status, error: exportEvidence.error },
    });
  }
  if (scenario.phase === 'cold' && coldInfo) {
    addCheck(
      checks,
      'cold_task_is_first_after_process_start',
      coldInfo.available && coldInfo.isFirstAfterStart,
      { expected: '服务新进程启动后的首个任务', actual: coldInfo },
      );
  }
  return checks;
}

function oldSummarize({ task, rows, taskType, suite, phase, observedMs }) {
  const createdMs = Date.parse(task.created_at);
  const startedMs = task.started_at ? Date.parse(task.started_at) : null;
  const finishedMs = task.finished_at ? Date.parse(task.finished_at) : null;
  const itemRows = rows.map((row) => {
    const firstScreen = taskType === 'website' ? row.fcp_ms ?? null : null;
    const firstFrame = taskType === 'video' ? row.first_play_time_ms ?? null : null;
    return {
      url: row.url,
      error_msg: row.error_msg ?? null,
      test_count: row.test_count ?? null,
      first_screen_ms: firstScreen,
      first_frame_ms: firstFrame,
      metrics: taskType === 'website'
        ? {
            'website.fcp_ms': row.fcp_ms ?? null,
            'website.lcp_ms': row.lcp_ms ?? null,
            'website.dom_content_loaded_ms': row.dom_content_loaded_ms ?? null,
            'website.load_ms': row.load_event_ms ?? null,
            'website.response_status': row.http_status ?? null,
            'website.resource_total_size': row.resource_total_size ?? null,
          }
        : {
            'video.startup_ms': row.first_play_time_ms ?? null,
            'video.http_response_ms': row.http_response_ms ?? null,
            'video.media_payload_bytes': row.video_size ?? null,
            'video.play_success': row.play_success ?? null,
          },
    };
  });
  const starts = itemRows.map((item) => (Number.isFinite(startedMs) && item.first_screen_ms !== null ? startedMs - createdMs + item.first_screen_ms : null)).filter(Number.isFinite);
  const frames = itemRows.map((item) => (Number.isFinite(startedMs) && item.first_frame_ms !== null ? startedMs - createdMs + item.first_frame_ms : null)).filter(Number.isFinite);
  return {
    task,
    mode: 'legacy',
    taskType,
    phase,
    suite,
    items: itemRows,
    completeness: null,
    completenessReason: 'legacy_no_item_attempt',
    timing: {
      create_to_terminal_ms: Number.isFinite(createdMs) && Number.isFinite(finishedMs) ? finishedMs - createdMs : null,
      create_to_terminal_observed_ms: round(observedMs, 1),
      queue_ms: Number.isFinite(createdMs) && Number.isFinite(startedMs) ? startedMs - createdMs : null,
      execution_ms: Number.isFinite(startedMs) && Number.isFinite(finishedMs) ? finishedMs - startedMs : null,
      create_to_first_screen_ms: {
        mean: round(mean(starts)),
        values: starts,
        definition: 'created_at→task.started_at + 旧版 fcp_ms；不含浏览器启动前置时间，为下限估计',
      },
      create_to_first_frame_ms: {
        mean: round(mean(frames)),
        values: frames,
        definition: 'created_at→task.started_at + 旧版 first_play_time_ms；不含启动前置时间，为下限估计',
      },
    },
  };
}

async function runV2Scenario({ suite, key, phase, taskType, mode, targetPath, target, repeatCount, service, coldInfo, warmupIteration, phaseContext }) {
  const label = `${suite}-${key}-${phase}${warmupIteration ? `-${warmupIteration}` : ''}`;
  if (suite === 'fixture') await resetFixture();
  const sampler = new ResourceSampler(service.pid);
  sampler.start();
  const createWallStart = performance.now();
  const create = await v2CreateTask({ suite, key, taskType, mode, targetPath, target, repeatCount }, label);
  const wait = await v2WaitTerminal(create.taskId, label);
  const observedMs = performance.now() - createWallStart;
  const resource = sampler.stop();
  const resultsResponse = await v2FetchResults(create.taskId, label);
  const exportEvidence = await v2DownloadExport(create.taskId, label);
  const eventsEvidence = await v2FetchEvents(create.taskId, label);
  const dbEvidence = await dbReconcileV2(create.taskId, resultsResponse.data);
  const fixtureEvidence = suite === 'fixture' ? await collectFixtureEvidence(create.target) : null;
  const detailTask = wait.detail.task;
  const summary = summarizeV2Task({
    results: resultsResponse.data,
    mode,
    taskType,
    phase,
    suite,
    observedMs,
    resultsDurationMs: resultsResponse.durationMs,
  });
  const coldCheck = coldInfo
    ? {
        ...coldInfo,
        isFirstAfterStart: coldInfo.available
          ? Date.parse(wait.detail.task.created_at) >= Date.parse(coldInfo.serviceStartedAt)
          : false,
      }
    : null;
  const checks = reconcileV2Task({
    summary,
    task: wait.detail.task,
    detail: wait.detail,
    results: resultsResponse.data,
    fixtureEvidence,
    eventsEvidence,
    dbEvidence,
    exportEvidence,
    metricDefinitions: wait.detail.metric_definitions,
    scenario: { phase },
    coldInfo: coldCheck,
  });
  const idleGapMs = phaseContext?.warmupFinishedAt && summary.task.created_at
    ? Date.parse(summary.task.created_at) - Date.parse(phaseContext.warmupFinishedAt)
    : null;
  if (phase === 'warm' && phaseContext?.warmupFinishedAt) {
    addCheck(checks, 'warm_task_after_warmup_and_idle', Number.isFinite(idleGapMs) && idleGapMs >= config.idleMs * 0.8, {
      expected: `warmup 成功结束后空闲 >= ${config.idleMs}ms 再创建 warm 任务`,
      actual: { idleGapMs },
    });
  }
  const evidence = {
    label,
    service: 'netpulse-v2',
    suite,
    scenario: { key, taskType, mode, phase, warmupIteration: warmupIteration || null },
    phaseContext: { coldInfo, warmupFinishedAt: phaseContext?.warmupFinishedAt ?? null, idleGapMs },
    target: create.target,
    repeatCount,
    createLatencyMs: create.createLatencyMs,
    poll: { polls: wait.polls, waitMs: wait.waitMs },
    timing: summary.timing,
    task: summary.task,
    items: summary.items,
    completeness: summary.completeness,
    computed: summary.computed,
    execution: summary.execution,
    playback: summary.playback,
    resource,
    fixtureEvidence,
    exportEvidence,
    eventsEvidence: {
      available: eventsEvidence.available,
      pages: eventsEvidence.pages,
      eventCount: eventsEvidence.eventCount,
      kinds: eventsEvidence.kinds,
      status: eventsEvidence.status,
      error: eventsEvidence.error,
    },
    dbEvidence,
    checks,
    results: resultsResponse.data,
  };
  await writeJson(path.join('tasks', `${label}.json`), evidence);
  taskEvidence.push(evidence);
  console.log(
    `[v2 ${label}] status=${summary.task.status} items=${summary.items.length} completeness=${summary.completeness.numerator}/${summary.completeness.denominator} ` +
      `create_to_terminal_ms=${summary.timing.create_to_terminal_ms} first_screen_ms=${summary.timing.first_screen_ms.mean} first_frame_ms=${summary.timing.first_frame_ms.mean} ` +
      `checks=${checks.filter((check) => check.status === 'pass').length}/${checks.filter((check) => check.status !== 'skip').length}`,
  );
  return evidence;
}

async function runOldScenario({ suite, key, phase, taskType, target, repeatCount, service, coldInfo, warmupIteration, phaseContext }) {
  const label = `${suite}-old-${key}-${phase}${warmupIteration ? `-${warmupIteration}` : ''}`;
  const sampler = new ResourceSampler(service.pid);
  sampler.start();
  const createWallStart = performance.now();
  const created = await request(service, 'POST', config.paths.oldCreate, {
    body: { task_type: taskType, urls: [target], options: { repeat_count: repeatCount } },
    label: `${label}:create`,
  });
  const taskId = created.payload.data?.task_id;
  if (!taskId) throw new Error('旧版创建响应缺少 task_id');
  let task = null;
  let polls = 0;
  const pollStarted = performance.now();
  for (;;) {
    if (performance.now() - pollStarted > config.taskTimeoutMs) throw new Error(`等待旧版任务终态超时: ${label}`);
    const response = await request(service, 'GET', resolvePath(config.paths.oldTask, taskId), {
      label: `${label}:poll`,
    });
    task = response.payload.data;
    polls += 1;
    if (['completed', 'failed', 'cancelled'].includes(task.status)) break;
    await sleep(config.pollIntervalMs);
  }
  const observedMs = performance.now() - createWallStart;
  const resource = sampler.stop();
  const resultPath = taskType === 'website' ? config.paths.oldWebsiteResult : config.paths.oldVideoResult;
  const results = await request(service, 'GET', resolvePath(resultPath, taskId), { label: `${label}:results` });
  const exportRes = await request(service, 'GET', resolvePath(config.paths.oldExport, taskId), {
    label: `${label}:export`,
    parse: 'binary',
    tolerate: true,
  });
  let exportEvidence;
  if (exportRes.ok) {
    const exportFile = path.join(runDir, 'exports', `${label}.xlsx`);
    await mkdir(path.dirname(exportFile), { recursive: true });
    await writeFile(exportFile, exportRes.payload);
    exportEvidence = {
      available: true,
      status: exportRes.status,
      bytes: exportRes.bytes,
      sha256: sha256(exportRes.payload),
      file: path.relative(repoRoot, exportFile),
    };
  } else {
    exportEvidence = { available: false, status: exportRes.status, error: `HTTP ${exportRes.status}` };
  }
  const summary = oldSummarize({ task, rows: results.payload.data, taskType, suite, phase, observedMs });
  const checks = [];
  addCheck(checks, 'old_result_row_count_matches_targets', results.payload.data.length === 1, {
    expected: 1,
    actual: results.payload.data.length,
  });
  addCheck(checks, 'old_export_downloaded', exportEvidence.available, {
    expected: 'xlsx 导出成功',
    actual: exportEvidence,
  });
  addCheck(checks, 'old_item_attempt_semantics', null, {
    note: '旧版没有 item/attempt/validity，完整率与 latest attempt 语义不适用；旧分母不参与对比',
  });
  if (phase === 'cold' && coldInfo) {
    addCheck(checks, 'cold_task_is_first_after_process_start', coldInfo.available && dateParse(coldInfo.serviceStartedAt) <= dateParse(task.created_at), {
      expected: '收到新进程首个任务',
      actual: coldInfo,
    });
  }
  const idleGapMs = phaseContext?.warmupFinishedAt && task.created_at
    ? Date.parse(task.created_at) - Date.parse(phaseContext.warmupFinishedAt)
    : null;
  if (phase === 'warm' && phaseContext?.warmupFinishedAt) {
    addCheck(checks, 'warm_task_after_warmup_and_idle', Number.isFinite(idleGapMs) && idleGapMs >= config.idleMs * 0.8, {
      expected: `warmup 成功结束后空闲 >= ${config.idleMs}ms 再创建 warm 任务`,
      actual: { idleGapMs },
    });
  }
  const evidence = {
    label,
    service: 'netpulse-legacy',
    suite,
    scenario: { key, taskType, mode: 'legacy', phase, warmupIteration: warmupIteration || null },
    phaseContext: { coldInfo, warmupFinishedAt: phaseContext?.warmupFinishedAt ?? null, idleGapMs },
    target,
    repeatCount,
    createLatencyMs: created.durationMs,
    poll: { polls, waitMs: round(performance.now() - pollStarted, 1) },
    timing: summary.timing,
    task,
    items: summary.items,
    completeness: null,
    completenessReason: summary.completenessReason,
    resource,
    exportEvidence,
    checks,
    results: results.payload.data,
  };
  await writeJson(path.join('tasks', `${label}.json`), evidence);
  taskEvidence.push(evidence);
  console.log(`[old ${label}] status=${task.status} rows=${results.payload.data.length} create_to_terminal_ms=${summary.timing.create_to_terminal_ms}`);
  return evidence;
}

function dateParse(value) {
  return value ? Date.parse(value) : NaN;
}

async function runScenarioPhases({ service, suite, scenario, runTask }) {
  const evidences = [];
  const phases = config.phases;
  if (phases.includes('cold')) {
    if (service.manage) {
      const started = await startService(service);
      const evidence = await runTask('cold', { available: true, serviceStartedAt: service.startedAt, startupToHealthMs: started.startupToHealthMs });
      evidences.push(evidence);
    } else {
      skippedEvidence.push({
        suite,
        scenario: scenario.key,
        phase: 'cold',
        service: service.name,
        reason: '服务由外部启动，无法保证新进程首个任务',
      });
    }
  }
  let warmupFinishedAt = null;
  if (phases.includes('warmup')) {
    let success = false;
    for (let attempt = 1; attempt <= config.warmupAttempts && !success; attempt += 1) {
      const evidence = await runTask('warmup', null, attempt);
      evidences.push(evidence);
      success = evidence.task.status === 'completed';
      if (success) warmupFinishedAt = evidence.task.finished_at;
    }
    if (success) await sleep(config.idleMs);
  }
  if (phases.includes('warm')) {
    const evidence = await runTask('warm', null, undefined, { warmupFinishedAt });
    evidences.push(evidence);
  }
  return evidences;
}

async function runV2Batch({ suite, label, batchSize, extension = false }) {
  if (!fixtureCtx) return null;
  await resetFixture();
  const target = `${fixtureCtx.baseUrl}${config.fixture.websiteQuick}`;
  const sampler = new ResourceSampler(newService.pid);
  sampler.start();
  const wallStart = performance.now();
  const creates = await Promise.all(
    Array.from({ length: batchSize }, (_, index) =>
      request(newService, 'POST', config.paths.v2Create, {
        body: {
          task_type: 'website',
          mode: 'quick',
          targets: [target],
          repeat_count: 1,
          max_attempts: config.maxAttempts,
        },
        label: `${label}:create-${index + 1}`,
      }).then((response) => {
        const data = response.payload.data;
        return { taskId: data?.task?.task_id ?? data?.task_id, createLatencyMs: response.durationMs };
      }),
    ),
  );
  if (creates.some((entry) => !entry.taskId)) throw new Error('批量创建响应缺少 task_id');
  const terminals = await Promise.all(creates.map((entry, index) => v2WaitTerminal(entry.taskId, `${label}-${index + 1}`)));
  const batchWallMs = performance.now() - wallStart;
  const resource = sampler.stop();
  const taskSummaries = [];
  const allChecks = [];
  for (let index = 0; index < creates.length; index += 1) {
    const results = await v2FetchResults(creates[index].taskId, `${label}-${index + 1}`);
    const summary = summarizeV2Task({
      results: results.data,
      mode: 'quick',
      taskType: 'website',
      phase: 'batch',
      suite,
      observedMs: terminals[index].waitMs,
      resultsDurationMs: results.durationMs,
    });
    const checks = [];
    addCheck(checks, 'batch_item_count', results.data.items.length === 1, { expected: 1, actual: results.data.items.length });
    addCheck(checks, 'batch_task_completed_with_valid_input', terminals[index].detail.task.status === 'completed', {
      expected: 'completed',
      actual: terminals[index].detail.task.status,
    });
    allChecks.push(...checks.map((check) => ({ ...check, taskIndex: index + 1 })));
    taskSummaries.push({
      taskId: creates[index].taskId,
      status: terminals[index].detail.task.status,
      createLatencyMs: creates[index].createLatencyMs,
      create_to_terminal_ms: summary.timing.create_to_terminal_ms,
      create_to_terminal_observed_ms: summary.timing.create_to_terminal_observed_ms,
      completeness: results.data.task.completeness,
      first_screen_ms: summary.timing.first_screen_ms,
      first_frame_ms: summary.timing.first_frame_ms,
      items: results.data.items.length,
      checks,
    });
  }
  const totalItems = taskSummaries.reduce((sum, task) => sum + task.items, 0);
  const wallSeconds = batchWallMs / 1000;
  const evidence = {
    label,
    service: 'netpulse-v2',
    suite,
    scenario: { key: extension ? 'batch.website.quick.high' : 'batch.website.quick', taskType: 'website', mode: 'quick', phase: 'batch' },
    taskClass: extension ? 'throughput-extension' : 'default-batch',
    defaultQualityMode: !extension,
    note: extension
      ? '高并发 quick 批量仅用于吞吐扩展观测，不是默认质量模式，不替代 quick/full 的完整率与延迟口径'
      : '默认 4 并发 quick 批量',
    target,
    batchSize,
    wallMs: round(batchWallMs, 1),
    throughput: {
      tasksPerMinute: round((taskSummaries.length / wallSeconds) * 60, 2),
      itemsPerMinute: round((totalItems / wallSeconds) * 60, 2),
      tasksPerSecond: round(taskSummaries.length / wallSeconds, 3),
      itemsPerSecond: round(totalItems / wallSeconds, 3),
    },
    taskCreateToTerminalMs: {
      values: taskSummaries.map((task) => task.create_to_terminal_ms),
      p95: p95(taskSummaries.map((task) => task.create_to_terminal_ms)),
      mean: round(mean(taskSummaries.map((task) => task.create_to_terminal_ms))),
    },
    resource,
    tasks: taskSummaries,
    checks: allChecks,
  };
  await writeJson(path.join('tasks', `${label}.json`), evidence);
  taskEvidence.push(evidence);
  console.log(
    `[v2 ${label}] class=${evidence.taskClass} tasks=${taskSummaries.length} wall_ms=${round(batchWallMs, 1)} tasks_per_min=${evidence.throughput.tasksPerMinute} items_per_min=${evidence.throughput.itemsPerMinute}`,
  );
  return evidence;
}

const fixtureScenarios = () => [
  {
    key: 'website.quick',
    taskType: 'website',
    mode: 'quick',
    targetPath: config.fixture.websiteQuick,
    repeatCount: config.repeat.websiteFixture,
  },
  {
    key: 'website.full',
    taskType: 'website',
    mode: 'full',
    targetPath: config.fixture.websiteFull,
    repeatCount: config.repeat.websiteFull,
  },
  {
    key: 'video.quick',
    taskType: 'video',
    mode: 'quick',
    targetPath: config.fixture.videoQuick,
    repeatCount: config.repeat.video,
  },
  {
    key: 'video.full',
    taskType: 'video',
    mode: 'full',
    targetPath: config.fixture.videoFull,
    repeatCount: config.repeat.video,
  },
];

const externalNewScenarios = () => [
  {
    key: 'website.quick',
    taskType: 'website',
    mode: 'quick',
    target: config.external.website,
    repeatCount: 1,
  },
  {
    key: 'website.full',
    taskType: 'website',
    mode: 'full',
    target: config.external.website,
    repeatCount: 1,
  },
  {
    key: 'video.quick',
    taskType: 'video',
    mode: 'quick',
    target: config.external.video,
    repeatCount: 1,
  },
  {
    key: 'video.full',
    taskType: 'video',
    mode: 'full',
    target: config.external.video,
    repeatCount: 1,
  },
];

const externalOldScenarios = () => [
  { key: 'website.legacy', taskType: 'website', mode: 'legacy', target: config.external.website, repeatCount: 1 },
  { key: 'video.legacy', taskType: 'video', mode: 'legacy', target: config.external.video, repeatCount: 1 },
];

function validateContractSamples() {
  const file = path.join(repoRoot, 'contracts/samples/tasks.json');
  const entries = JSON.parse(readFileSync(file, 'utf8')).tasks;
  const checks = [];
  for (const entry of entries) {
    const task = entry.task;
    const items = entry.items;
    const computed = computeContractSummaries(task, items);
    const latestConsistent = items.every((item) => {
      if (!item.attempts.length) return item.latest_attempt_id === null;
      return item.latest_attempt_id === item.attempts[item.attempts.length - 1].attempt_id;
    });
    const itemCountMatches = items.length === task.target_count * task.repeat_count;
    checks.push({
      file: path.relative(repoRoot, file),
      taskId: task.task_id,
      latestConsistent,
      itemCountMatches,
      executionMatches: JSON.stringify(computed.execution) === JSON.stringify(task.execution),
      completenessMatches: JSON.stringify(computed.completeness) === JSON.stringify(task.completeness),
      playbackMatches: JSON.stringify(computed.playback) === JSON.stringify(task.playback),
    });
  }
  const pass = checks.every(
    (check) =>
      check.latestConsistent &&
      check.itemCountMatches &&
      check.executionMatches &&
      check.completenessMatches &&
      check.playbackMatches,
  );
  return { pass, checks };
}

async function selfcheck() {
  clkTck = (() => {
    try {
      return Number(execFileSync('getconf', ['CLK_TCK'], { encoding: 'utf8' }).trim()) || 100;
    } catch {
      return 100;
    }
  })();
  await mkdir(path.join(config.localDir), { recursive: true });
  const contract = validateContractSamples();
  console.log(`contract samples: ${contract.pass ? 'PASS' : 'FAIL'} (${contract.checks.length} tasks)`);
  if (!contract.pass) {
    for (const check of contract.checks) {
      if (!(check.latestConsistent && check.itemCountMatches && check.executionMatches && check.completenessMatches && check.playbackMatches)) {
        console.log(JSON.stringify(check));
      }
    }
    process.exitCode = 1;
  }
  const handle = await startFixtureServerProcess({
    port: 0,
    stateFile: path.join(config.localDir, 'selfcheck-fixture.json'),
  });
  try {
    const control = createControlClient(handle.url);
    const media = await control.control('/__control/media');
    await control.reset();
    const page = await fetch(`${handle.url}/site/standard.html`);
    const pageText = await page.text();
    const records = await control.requests();
    const documentRecord = records.find((record) => record.path === '/site/standard.html');
    const mediaCount = media.value?.clips?.length ?? null;
    console.log(
      `fixture: url=${handle.url} media_clips=${mediaCount} page_status=${page.status} page_bytes=${Buffer.byteLength(pageText)} records=${records.length} document_record=${documentRecord ? 'present' : 'missing'}`,
    );
    const sample = new ResourceSampler(handle.child?.pid ?? handle.pid);
    sample.start();
    await fetch(`${handle.url}/assets/logo.png`);
    await sleep(300);
    const resource = sample.stop();
    console.log(`sampler: available=${resource.available} samples=${resource.sampleCount} peak_rss=${resource.peakRssBytes} cpu%_avg=${resource.avgCpuPercent}`);
    const ok = contract.pass && page.status === 200 && Boolean(documentRecord) && resource.available && resource.sampleCount > 0;
    console.log(`selfcheck: ${ok ? 'PASS' : 'FAIL'}`);
    if (!ok) process.exitCode = 1;
  } finally {
    await stopFixtureServerProcess(handle);
  }
}

async function writeJson(relativePath, data) {
  const target = path.join(runDir, relativePath);
  await mkdir(path.dirname(target), { recursive: true });
  await writeFile(target, `${JSON.stringify(data, null, 2)}\n`);
  return target;
}

async function fetchV2Metrics() {
  try {
    const response = await request(newService, 'GET', config.paths.v2Metrics, { label: 'v2:metrics', tolerate: true });
    if (!response.ok) return { available: false, status: response.status };
    v2MetricsCatalog = response.payload.data;
    await writeJson('metrics-catalog.json', v2MetricsCatalog);
    return { available: true };
  } catch (error) {
    return { available: false, error: error.message };
  }
}

async function runComparisonSuite(suite) {
  const newScenarios = suite === 'fixture' ? fixtureScenarios() : externalNewScenarios();
  for (const scenario of newScenarios) {
    const base = suite === 'fixture' ? scenario : { ...scenario, targetPath: null };
    await runScenarioPhases({
      service: newService,
      suite,
      scenario: base,
      runTask: (phase, coldInfo, warmupIteration, phaseContext) =>
        runV2Scenario({
          suite,
          key: scenario.key,
          phase,
          taskType: scenario.taskType,
          mode: scenario.mode,
          targetPath: scenario.targetPath,
          target: scenario.target,
          repeatCount: scenario.repeatCount,
          service: newService,
          coldInfo,
          warmupIteration,
          phaseContext,
        }),
    });
  }
  if (suite === 'fixture') {
    await runV2Batch({ suite, label: `${suite}-batch-website-quick`, batchSize: config.batchSize });
    if (config.highBatchSize > 0) {
      await runV2Batch({
        suite,
        label: `${suite}-batch-website-quick-high`,
        batchSize: config.highBatchSize,
        extension: true,
      });
    }
  }
}

async function runOldExternalSuite() {
  await ensureServiceRunning(oldService);
  await ensureAuth(oldService);
  for (const scenario of externalOldScenarios()) {
    await runScenarioPhases({
      service: oldService,
      suite: 'external',
      scenario,
      runTask: (phase, coldInfo, warmupIteration, phaseContext) =>
        runOldScenario({
          suite: 'external',
          key: scenario.key,
          phase,
          taskType: scenario.taskType,
          target: scenario.target,
          repeatCount: scenario.repeatCount,
          service: oldService,
          coldInfo,
          warmupIteration,
          phaseContext,
        }),
    });
  }
}

function collectTaskChecks() {
  const checks = [];
  for (const evidence of taskEvidence) {
    if (evidence.checks) {
      for (const check of evidence.checks) {
        checks.push({
          service: evidence.service,
          suite: evidence.suite,
          label: evidence.label,
          scenario: evidence.scenario ?? null,
          ...check,
        });
      }
    }
  }
  return checks;
}

function buildComparison() {
  const v2Tasks = taskEvidence.filter((item) => item.service === 'netpulse-v2' && item.task);
  const oldTasks = taskEvidence.filter((item) => item.service === 'netpulse-legacy' && item.task);
  const measuredV2 = v2Tasks.filter((item) => item.scenario?.phase !== 'warmup');
  const v2Completeness = measuredV2.reduce(
    (acc, item) => {
      acc.numerator += item.completeness?.numerator ?? 0;
      acc.denominator += item.completeness?.denominator ?? 0;
      return acc;
    },
    { numerator: 0, denominator: 0 },
  );
  v2Completeness.rate = v2Completeness.denominator ? v2Completeness.numerator / v2Completeness.denominator : null;
  const sharedMetricIds = {
    website: [
      'website.fcp_ms',
      'website.lcp_ms',
      'website.dom_content_loaded_ms',
      'website.load_ms',
      'website.response_status',
    ],
    video: ['video.startup_ms', 'video.media_payload_bytes'],
  };
  const shared = [];
  for (const oldTask of oldTasks) {
    const type = oldTask.scenario.taskType;
    const oldRows = oldTask.items;
    const newTasks = v2Tasks.filter(
      (item) => item.suite === 'external' && item.scenario.taskType === type && item.scenario.phase === oldTask.scenario.phase,
    );
    for (const metricId of sharedMetricIds[type] ?? []) {
      shared.push({
        taskType: type,
        phase: oldTask.scenario.phase,
        metricId,
        oldValues: oldRows.map((row) => row.metrics[metricId] ?? null),
        newValuesByMode: newTasks.map((item) => ({
          mode: item.scenario.mode,
          values: item.items.map((entry) => entry.metrics[metricId]?.value ?? null),
        })),
        note: '仅并列展示同机、同浏览器、同 URL 下的观测值；两者指标定义与观察窗口不同，不计算倍数',
      });
    }
  }
  const sharedTiming = ['cold', 'warmup', 'warm'].flatMap((phase) => {
    const oldPhase = oldTasks.filter((item) => item.scenario.phase === phase);
    const newPhase = v2Tasks.filter((item) => item.suite === 'external' && item.scenario.phase === phase);
    if (!oldPhase.length && !newPhase.length) return [];
    return [
      {
        phase,
        create_to_terminal_ms: {
          old: oldPhase.map((item) => ({
            taskType: item.scenario.taskType,
            value: item.timing.create_to_terminal_ms,
          })),
          new: newPhase.map((item) => ({
            taskType: item.scenario.taskType,
            mode: item.scenario.mode,
            value: item.timing.create_to_terminal_ms,
          })),
        },
        first_screen_ms: {
          old: oldPhase
            .filter((item) => item.scenario.taskType === 'website')
            .map((item) => item.timing.create_to_first_screen_ms?.mean ?? null),
          new: newPhase
            .filter((item) => item.scenario.taskType === 'website')
            .map((item) => ({ mode: item.scenario.mode, value: item.timing.first_screen_ms.mean })),
        },
        first_frame_ms: {
          old: oldPhase
            .filter((item) => item.scenario.taskType === 'video')
            .map((item) => item.timing.create_to_first_frame_ms?.mean ?? null),
          new: newPhase
            .filter((item) => item.scenario.taskType === 'video')
            .map((item) => ({ mode: item.scenario.mode, value: item.timing.first_frame_ms.mean })),
        },
        note: '旧版首屏/首帧来自 fcp_ms/first_play_time_ms，新版来自 website.fcp_ms/video.startup_ms；任务时长定义也不同，仅并列',
      },
    ];
  });
  return {
    coreLatency: {
      scope: 'fixture',
      includedSuites: ['fixture'],
      excludedSuites: config.suites.filter((suite) => suite !== 'fixture'),
      note: '核心延迟对比只使用 fixture 任务（新版 quick/full）；外部 URL 结果独立记录，不混入核心延迟对比',
    },
    fixture: {
      old: {
        comparable: false,
        reason: '旧版 validate_url_safety 拒绝回环、私网与 CGNAT 地址，fixture 服务没有公网入口，无法通过旧 API 创建 fixture 任务',
        evidence: 'benchmarks/results/2027-01-01T07-13-57-030Z/tasks/fixture_rejection.json',
      },
      new: measuredV2
        .filter((item) => item.suite === 'fixture')
        .map((item) => ({
          scenario: item.scenario,
          timing: item.timing,
          completeness: item.completeness,
          task: { task_id: item.task.task_id, status: item.task.status },
          resource: item.resource,
        })),
    },
    external: {
      includedInLatencyComparison: false,
      conditions: {
        machine: '同机（本机）',
        browser: reportSystemEnv().browser,
        videoBrowser: reportSystemEnv().video_browser,
        websiteUrl: config.external.website,
        videoUrl: config.external.video,
        observationWindows: '新版按 quick/full 模式策略；旧版无模式，沿用自身固定观察窗口；仅并列展示，不计算跨窗口倍数',
      },
      new: newScenariosForReport(),
      old: oldTasks.map((item) => ({
        scenario: item.scenario,
        timing: item.timing,
        task: { task_id: item.task.id ?? item.task.task_id, status: item.task.status },
        resource: item.resource,
      })),
      shared,
      sharedTiming,
    },
    validCompleteness: {
      definition: '聚合 non-warmup v2 任务：latest attempt 状态 completed、validity=valid 且全部 task.metric_ids 为 observed/nullable/unsupported 的 item 数 / item 总数',
      bySuite: Object.fromEntries(
        config.suites.filter((suite) => suite === 'fixture' || suite === 'external').map((suite) => {
          const entries = measuredV2.filter((item) => item.suite === suite);
          const totals = entries.reduce(
            (acc, item) => {
              acc.numerator += item.completeness?.numerator ?? 0;
              acc.denominator += item.completeness?.denominator ?? 0;
              return acc;
            },
            { numerator: 0, denominator: 0 },
          );
          totals.rate = totals.denominator ? totals.numerator / totals.denominator : null;
          totals.tasks = entries.length;
          return [suite, totals];
        }),
      ),
      overall: v2Completeness,
    },
    oldCompleteness: {
      comparable: false,
      reason: '旧版只有 website_result/video_result 聚合行与 test_count，没有 item/attempt/validity，无法计算同一口径的完整率；旧分母不参与对比',
    },
  };
}

function newScenariosForReport() {
  return taskEvidence
    .filter((item) => item.service === 'netpulse-v2' && item.suite === 'external')
    .map((item) => ({
      scenario: item.scenario,
      timing: item.timing,
      completeness: item.completeness,
      task: { task_id: item.task.task_id, status: item.task.status },
      resource: item.resource,
    }));
}

function summarizeResource(evidence) {
  return {
    label: evidence.label,
    service: evidence.service,
    suite: evidence.suite,
    scenario: evidence.scenario,
    taskClass: evidence.taskClass ?? null,
    defaultQualityMode: evidence.defaultQualityMode ?? null,
    batchSize: evidence.batchSize ?? null,
    throughput: evidence.throughput ?? null,
    note: evidence.note ?? null,
    resource: evidence.resource ?? null,
    timing: evidence.timing ?? null,
    completeness: evidence.completeness ?? null,
  };
}

async function main() {
  clkTck = (() => {
    try {
      return Number(execFileSync('getconf', ['CLK_TCK'], { encoding: 'utf8' }).trim()) || 100;
    } catch {
      return 100;
    }
  })();
  await mkdir(path.join(runDir, 'logs'), { recursive: true });
  await mkdir(path.join(runDir, 'tasks'), { recursive: true });
  await mkdir(path.join(runDir, 'exports'), { recursive: true });
  await mkdir(config.localDir, { recursive: true });

  staticChecks.push({ id: 'contract_samples', ...validateContractSamples() });

  newService = { ...config.newService, token: null, child: null, pid: null };
  oldService = { ...config.oldService, token: null, child: null, pid: null };
  try {
    if (config.suites.includes('fixture')) {
      newService.allowPrivateTargets = true;
      await startFixture();
      await ensureServiceRunning(newService);
      await ensureAuth(newService);
      await fetchV2Metrics();
      await runComparisonSuite('fixture');
    }
    if (config.suites.includes('external')) {
      newService.allowPrivateTargets = false;
      await ensureServiceRunning(newService);
      await ensureAuth(newService);
      if (!v2MetricsCatalog) await fetchV2Metrics();
      await runComparisonSuite('external');
    }
    if (config.suites.includes('external') || config.suites.includes('old-external')) {
      await runOldExternalSuite();
    }
  } finally {
    await stopFixture();
    if (newService) await stopService(newService);
    if (oldService) await stopService(oldService);
  }

  const checks = collectTaskChecks();
  const manifest = {
    runId,
    startedAt: runStartedAt.toISOString(),
    finishedAt: new Date().toISOString(),
    node: process.version,
    platform: process.platform,
    repo: {
      head: (() => {
        try {
          return execFileSync('git', ['-C', repoRoot, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
        } catch {
          return null;
        }
      })(),
      branch: (() => {
        try {
          return execFileSync('git', ['-C', repoRoot, 'branch', '--show-current'], { encoding: 'utf8' }).trim();
        } catch {
          return null;
        }
      })(),
    },
    system: reportSystemEnv(),
    suites: config.suites,
    phases: config.phases,
    idleMs: config.idleMs,
    batchSize: config.batchSize,
    highBatchSize: config.highBatchSize,
    paths: config.paths,
    services: {
      new: {
        baseUrl: config.newService.baseUrl,
        binary: await fileSha256(config.newService.binary),
        version: newService?.version ?? null,
        manage: config.newService.manage,
        envKeys: Object.keys(serviceEnvOverrides(config.newService)),
        fixtureEnvKeys: Object.keys(serviceEnvOverrides({ ...config.newService, allowPrivateTargets: true })),
        allowPrivateTargetsScope: '仅 fixture 套件托管启动的新版进程设置 NETPULSE__TASK__ALLOW_PRIVATE_TARGETS=true；external 与旧版进程不设置',
      },
      old: {
        baseUrl: config.oldService.baseUrl,
        binary: await fileSha256(config.oldService.binary),
        version: oldService?.version ?? null,
        manage: config.oldService.manage,
        envKeys: Object.keys(serviceEnvOverrides(config.oldService)),
      },
    },
    fixture: fixtureManifest,
    serviceLifecycle,
    staticChecks,
  };
  const summary = {
    runId,
    generatedAt: new Date().toISOString(),
    durationSeconds: round((Date.now() - runStartedAt.getTime()) / 1000, 1),
    manifest,
    tasks: taskEvidence.map(summarizeResource),
    checks,
    skipped: skippedEvidence,
    throughput: {
      defaultQualityMode: 'quick/full 质量口径与完整率不受批量场景影响',
      batches: taskEvidence
        .filter((evidence) => evidence.batchSize)
        .map((evidence) => ({
          label: evidence.label,
          suite: evidence.suite,
          taskClass: evidence.taskClass ?? null,
          defaultQualityMode: evidence.defaultQualityMode ?? null,
          batchSize: evidence.batchSize,
          wallMs: evidence.wallMs,
          throughput: evidence.throughput,
          resource: evidence.resource,
          note: evidence.note ?? null,
        })),
    },
    comparison: buildComparison(),
    requestStats: {
      total: requestLog.length,
      failed: requestLog.filter((entry) => !entry.ok).length,
      slowest: [...requestLog].sort((left, right) => right.durationMs - left.durationMs).slice(0, 15),
    },
    unmeasurable: [
      {
        item: '旧版 fixture 对比',
        reason: '旧版 API 拒绝回环/私网/CGNAT 地址；旧版不能创建本地 fixture 任务，旧分母不参与任何对比',
      },
      {
        item: '旧版 quick/full 与 item/attempt 完整率',
        reason: '旧版 API 没有 mode、item、attempt、validity 概念；仅标注 legacy，quick/full 只在新版内部分层',
      },
      {
        item: '跨观察窗口倍率',
        reason: 'quick/full 的观察窗口与停止条件不同，新旧指标定义也不同；本脚本只并列展示原始值与时间戳，不计算倍率',
      },
      {
        item: '首屏/首帧“创建到可用”精确值',
        reason: '以 created_at→attempt.started_at 加指标值拼装，未包含 attempt 内浏览器启动与导航前置时间，报告为下限估计；首屏/首帧原始指标单独列出',
      },
      {
        item: '资源 CPU 与 RSS 口径',
        reason: '按 200ms 采样 /proc 进程树累加 utime/stime；首次采样前已退出进程的 CPU 与未采样区间的峰值可能被低估；峰值 RSS 是对服务及子孙进程 VmRSS 求和，Chrome 多进程共享页会重复计入，不能视为物理内存占用',
      },
      {
        item: '外部站点条件',
        reason: '外部 URL 依赖本机 DNS/公网连通性；运行时间、URL 与阶段记录在 manifest 与任务证据中；外部结果不参与核心延迟对比',
      },
    ],
  };
  await writeJson('manifest.json', manifest);
  await writeJson('requests.json', requestLog);
  await writeJson('summary.json', summary);
  await writeFile(
    path.join(config.resultsRoot, 'latest.json'),
    `${JSON.stringify({ runId, summary: `${runId}/summary.json`, generatedAt: summary.generatedAt }, null, 2)}\n`,
  );
  const failed = checks.filter((check) => check.status === 'fail');
  const skipped = checks.filter((check) => check.status === 'skip').length;
  console.log('');
  console.log('===== 对账检查 =====');
  console.log(`pass=${checks.length - failed.length - skipped} fail=${failed.length} skip=${skipped}`);
  for (const check of failed) console.log(`FAIL ${check.service} ${check.label} ${check.id}`);
  console.log(`证据目录: benchmarks/v2-results/${runId}`);
  console.log(`汇总: benchmarks/v2-results/${runId}/summary.json`);
  if (config.strict && failed.length > 0) process.exitCode = 1;
}

try {
  if (selfcheckOnly) {
    await selfcheck();
  } else {
    await main();
  }
} catch (error) {
  console.error(`失败: ${error.message}`);
  try {
    await mkdir(runDir, { recursive: true });
    await writeFile(
      path.join(runDir, 'error.json'),
      `${JSON.stringify(
        {
          runId,
          at: new Date().toISOString(),
          message: error.message,
          stack: error.stack,
          completedTasks: taskEvidence.map((evidence) => evidence.label),
          skipped: skippedEvidence,
          requestLogTail: requestLog.slice(-30),
        },
        null,
        2,
      )}\n`,
    );
  } catch {
    // 保留错误摘要时不再抛出新的异常
  }
  process.exitCode = 1;
} finally {
  await stopFixture();
  if (newService) await stopService(newService);
  if (oldService) await stopService(oldService);
}
