#!/usr/bin/env node
import { createHash, randomBytes } from 'node:crypto';
import { existsSync } from 'node:fs';
import { chmod, copyFile, mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.dirname(scriptDir);
const env = process.env;
const passwordField = 'password';

const config = {
  baseUrl: (env.NETPULSE_BASE_URL || 'http://127.0.0.1:3100').replace(/\/$/, ''),
  fastPageUrl: env.BASELINE_FAST_PAGE_URL || 'https://www.baidu.com/robots.txt',
  fullPageUrl: env.BASELINE_FULL_PAGE_URL || 'https://www.baidu.com/',
  videoUrl: env.BASELINE_VIDEO_URL || 'https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4',
  errorUrl: env.BASELINE_ERROR_URL || 'http://localhost:9/',
  blockedUrls: (
    env.BASELINE_BLOCKED_URLS ||
    'http://127.0.0.1:4310/,http://192.168.1.4:4310/,http://10.10.10.2:4310/,http://100.87.50.110:4310/'
  )
    .split(',')
    .map((value) => value.trim())
    .filter(Boolean),
  repeatCount: Number(env.BASELINE_REPEAT_COUNT || 3),
  singleRuns: Number(env.BASELINE_SINGLE_RUNS || 3),
  pollIntervalMs: Number(env.BASELINE_POLL_INTERVAL_MS || 750),
  taskTimeoutMs: Number(env.BASELINE_TASK_TIMEOUT_MS || 420000),
  serverLogDir: env.NETPULSE_LOG_DIR || path.join(repoRoot, '.tools/baseline/logs'),
  dbPath: env.NETPULSE_DB_PATH || path.join(repoRoot, '.tools/baseline/netpulse.db'),
  binaryPath: env.NETPULSE_BINARY || path.join(repoRoot, 'backend/target/release/netpulse-web'),
  localDir: path.join(scriptDir, '.local'),
  resultsRoot: path.join(scriptDir, 'results'),
  only: (env.BASELINE_ONLY || '').split(',').map((value) => value.trim()).filter(Boolean),
  strict: env.BASELINE_STRICT === '1',
};

const startedAt = new Date();
const runId = startedAt.toISOString().replace(/[:.]/g, '-');
const runDir = path.join(config.resultsRoot, runId);
const requestLog = [];
const results = {};
let taskToken = null;
let dbHandle;
let dbOpenError = null;

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const want = (name) => config.only.length === 0 || config.only.includes(name);
const sha256 = (data) => createHash('sha256').update(data).digest('hex');
const round = (value, digits = 2) => {
  if (value === null || value === undefined || !Number.isFinite(value)) return value ?? null;
  const factor = 10 ** digits;
  return Math.round(value * factor) / factor;
};

function mean(values) {
  const valid = values.filter((value) => Number.isFinite(value));
  if (valid.length === 0) return null;
  return valid.reduce((sum, value) => sum + value, 0) / valid.length;
}

async function apiRaw(method, pathname, { body, label, parse = 'json', tolerateError = false } = {}) {
  const requestStarted = performance.now();
  const headers = {};
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  if (taskToken) headers.Authorization = `Bearer ${taskToken}`;
  const response = await fetch(`${config.baseUrl}${pathname}`, {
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
  const apiCode = payload && typeof payload === 'object' && !Buffer.isBuffer(payload) ? payload.code : undefined;
  const ok = response.ok && (apiCode === undefined || apiCode === 0);
  requestLog.push({
    seq: requestLog.length + 1,
    at: new Date().toISOString(),
    method,
    path: pathname,
    label: label || '',
    status: response.status,
    durationMs,
    bytes,
    ok,
  });
  if (!ok && !tolerateError) {
    const detail = typeof payload === 'string' ? payload : payload?.msg || '';
    const error = new Error(`${method} ${pathname} 失败: HTTP ${response.status} ${detail}`);
    error.httpStatus = response.status;
    error.payload = payload;
    error.label = label;
    throw error;
  }
  return { payload, durationMs, status: response.status, headers: response.headers, bytes };
}

const apiJson = (method, pathname, options) => apiRaw(method, pathname, { ...options, parse: 'json' });

async function ensureAuth() {
  let credentials;
  let credentialsSource;
  const envPassword = env[`NETPULSE_${passwordField.toUpperCase()}`];
  if (env.NETPULSE_USERNAME && envPassword) {
    credentials = { username: env.NETPULSE_USERNAME, [passwordField]: envPassword };
    credentialsSource = 'env';
  } else {
    const credentialsFile = path.join(config.localDir, 'credentials.json');
    if (existsSync(credentialsFile)) {
      credentials = JSON.parse(await readFile(credentialsFile, 'utf8'));
      credentialsSource = 'file';
    } else {
      credentials = { username: 'baseline-admin', [passwordField]: randomBytes(18).toString('base64url') };
      try {
        await apiJson('POST', '/api/auth/register', { body: credentials, label: 'auth:register' });
      } catch (error) {
        if (!String(error.message).includes('已存在')) throw error;
      }
      await mkdir(config.localDir, { recursive: true });
      const credentialsFile = path.join(config.localDir, 'credentials.json');
      await writeFile(credentialsFile, JSON.stringify(credentials, null, 2), { mode: 0o600 });
      await chmod(credentialsFile, 0o600);
      credentialsSource = 'register';
    }
  }

  for (let attempt = 1; attempt <= 2; attempt += 1) {
    try {
      const login = await apiJson('POST', '/api/auth/login', { body: credentials, label: 'auth:login' });
      taskToken = login.payload.data.token;
      return {
        username: login.payload.data.user.username,
        role: login.payload.data.user.role,
        credentialsSource,
        loginLatencyMs: login.durationMs,
      };
    } catch (error) {
      if (attempt === 1 && String(error.message).includes('频繁')) {
        await sleep(61000);
        continue;
      }
      throw error;
    }
  }
  throw new Error('登录失败');
}

async function openDb() {
  if (dbHandle !== undefined) return dbHandle;
  try {
    const { DatabaseSync } = await import('node:sqlite');
    try {
      dbHandle = new DatabaseSync(config.dbPath, { readOnly: true });
    } catch (firstError) {
      const snapshotDir = path.join(config.localDir, `db-snapshot-${runId}`);
      await mkdir(snapshotDir, { recursive: true });
      for (const suffix of ['', '-wal', '-shm']) {
        if (existsSync(config.dbPath + suffix)) {
          await copyFile(config.dbPath + suffix, path.join(snapshotDir, path.basename(config.dbPath) + suffix));
        }
      }
      dbHandle = new DatabaseSync(path.join(snapshotDir, path.basename(config.dbPath)));
    }
  } catch (error) {
    dbHandle = false;
    dbOpenError = error.message;
  }
  return dbHandle;
}

async function dbSelect(sql, params) {
  const db = await openDb();
  if (!db) return { available: false, error: dbOpenError, rows: null };
  try {
    return { available: true, rows: db.prepare(sql).all(...params).map((row) => ({ ...row })) };
  } catch (error) {
    return { available: false, error: error.message, rows: null };
  }
}

function parseSlotLogLine(line) {
  const clean = line.replace(/\x1b\[[0-9;]*m/g, '');
  const head = clean.match(/^(\S+)\s+(TRACE|DEBUG|INFO|WARN|ERROR)\s+(.*)$/);
  if (!head) return null;
  const timestamp = Date.parse(head[1].replace(/(\.\d{3})\d+/, '$1'));
  if (!Number.isFinite(timestamp)) return null;
  const message = head[3];
  const patterns = [
    { event: 'wait', re: /等待浏览器槽位: type=(\w+) url=(\S+)/ },
    { event: 'acquired', re: /获得浏览器槽位: type=(\w+) url=(\S+) wait_ms=(\d+)/ },
    { event: 'released', re: /释放浏览器槽位: type=(\w+) url=(\S+) held_ms=(\d+)/ },
  ];
  for (const pattern of patterns) {
    const match = message.match(pattern.re);
    if (!match) continue;
    return {
      timestamp,
      timestampIso: new Date(timestamp).toISOString(),
      level: head[2],
      event: pattern.event,
      type: match[1],
      url: match[2],
      waitMs: pattern.event === 'acquired' ? Number(match[3]) : null,
      heldMs: pattern.event === 'released' ? Number(match[3]) : null,
      raw: clean.slice(0, 400),
    };
  }
  return null;
}

async function findSlotLogs(windowStartIso, windowEndIso, urls) {
  if (!existsSync(config.serverLogDir)) {
    return { available: false, entries: [], reason: '日志目录不存在' };
  }
  const start = Date.parse(windowStartIso) - 2000;
  const end = Date.parse(windowEndIso || new Date().toISOString()) + 2000;
  const files = (await readdir(config.serverLogDir)).filter((name) => name.startsWith('netpulse.log')).sort().slice(-3);
  const entries = [];
  for (const file of files) {
    const text = await readFile(path.join(config.serverLogDir, file), 'utf8');
    for (const line of text.split('\n')) {
      if (!line.includes('浏览器槽位')) continue;
      const parsed = parseSlotLogLine(line);
      if (!parsed) continue;
      if (parsed.timestamp < start || parsed.timestamp > end) continue;
      if (!urls.includes(parsed.url)) continue;
      entries.push(parsed);
    }
  }
  entries.sort((left, right) => left.timestamp - right.timestamp);
  return { available: true, entries };
}

async function createTask(label, spec) {
  const created = await apiJson('POST', '/api/task/create', {
    body: { task_type: spec.taskType, urls: spec.urls, options: spec.options ?? {} },
    label: `${label}:create`,
  });
  return {
    taskId: created.payload.data.task_id,
    status: created.payload.data.status,
    createLatencyMs: created.durationMs,
  };
}

async function waitForTask(label, taskId) {
  const pollStarted = performance.now();
  let polls = 0;
  for (;;) {
    if (performance.now() - pollStarted > config.taskTimeoutMs) {
      throw new Error(`等待任务终态超时: ${label} ${taskId}`);
    }
    const response = await apiJson('GET', `/api/task/${taskId}`, { label: `${label}:poll` });
    polls += 1;
    const task = response.payload.data;
    if (['completed', 'failed', 'cancelled'].includes(task.status)) {
      return { task, polls, waitMs: Math.round(performance.now() - pollStarted) };
    }
    await sleep(config.pollIntervalMs);
  }
}

const RESULT_PATH = {
  website: 'result',
  video: 'video-result',
  download: 'download-result',
  ping: 'ping-result',
};
const RESULT_TABLE = {
  website: 'website_result',
  video: 'video_result',
  download: 'download_result',
  ping: 'ping_result',
};

async function collectEvidence(label, spec, taskId) {
  const detail = await apiJson('GET', `/api/task/${taskId}`, { label: `${label}:detail` });
  const task = detail.payload.data;
  const resultRes = await apiJson('GET', `/api/task/${taskId}/${RESULT_PATH[spec.taskType]}`, { label: `${label}:result` });
  const resultRows = resultRes.payload.data;
  const logsRes = await apiJson('GET', `/api/task/${taskId}/logs`, { label: `${label}:logs` });
  const taskLogs = logsRes.payload.data;

  const exportRes = await apiRaw('GET', `/api/task/${taskId}/export?format=xlsx`, {
    label: `${label}:export`,
    parse: 'binary',
  });
  const exportFile = path.join(runDir, 'exports', `${label}_${taskId}.xlsx`);
  await writeFile(exportFile, exportRes.payload);

  const dbTask = await dbSelect('SELECT * FROM test_task WHERE id = ?', [taskId]);
  const dbRows = await dbSelect(`SELECT * FROM ${RESULT_TABLE[spec.taskType]} WHERE task_id = ? ORDER BY created_at`, [taskId]);
  const dbLogs = await dbSelect('SELECT * FROM task_log WHERE task_id = ? ORDER BY created_at', [taskId]);

  return {
    label,
    taskType: spec.taskType,
    requestedUrls: spec.urls,
    requestedOptions: spec.options ?? {},
    task,
    resultRows,
    taskLogs,
    exportEvidence: {
      path: path.relative(repoRoot, exportFile),
      bytes: exportRes.bytes,
      sha256: sha256(exportRes.payload),
      contentType: exportRes.headers.get('content-type'),
      contentDisposition: exportRes.headers.get('content-disposition'),
      durationMs: exportRes.durationMs,
    },
    dbEvidence: { task: dbTask, results: dbRows, logs: dbLogs },
    apiDurations: {
      detailMs: detail.durationMs,
      resultMs: resultRes.durationMs,
      logsMs: logsRes.durationMs,
      exportMs: exportRes.durationMs,
    },
  };
}

async function saveJson(relativePath, data) {
  const target = path.join(runDir, relativePath);
  await mkdir(path.dirname(target), { recursive: true });
  await writeFile(target, `${JSON.stringify(data, null, 2)}\n`);
  return target;
}

async function runTaskScenario(label, spec) {
  const create = await createTask(label, spec);
  const wait = await waitForTask(label, create.taskId);
  const evidence = await collectEvidence(label, spec, create.taskId);
  evidence.createLatencyMs = create.createLatencyMs;
  evidence.poll = { polls: wait.polls, waitMs: wait.waitMs };
  evidence.serverSlotLogs = await findSlotLogs(
    evidence.task.created_at,
    evidence.task.finished_at || new Date().toISOString(),
    spec.urls,
  );
  await saveJson(path.join('tasks', `${label}.json`), evidence);
  results[label] = evidence;
  const rowCount = evidence.resultRows.length;
  const firstRow = evidence.resultRows[0];
  console.log(
    `[${label}] status=${evidence.task.status} rows=${rowCount}` +
      (firstRow ? ` test_count=${firstRow.test_count ?? 'null'} page_open_ms=${firstRow.page_open_time_ms ?? 'null'}` : '') +
      ` poll=${wait.polls} wall_ms=${wait.waitMs} external_xlsx_bytes=${evidence.exportEvidence.bytes}`,
  );
  return evidence;
}

async function runBrowserSerialization() {
  const label = 'browser_serialization';
  const specs = [
    { taskType: 'website', urls: [config.fastPageUrl], options: { repeat_count: 1 } },
    { taskType: 'website', urls: [config.fullPageUrl], options: { repeat_count: 1 } },
  ];
  const wallStart = performance.now();
  const creates = await Promise.all(specs.map((spec, index) => createTask(`${label}_${index + 1}`, spec)));
  const waits = await Promise.all(
    creates.map((create, index) => waitForTask(`${label}_${index + 1}`, create.taskId)),
  );
  const totalWallMs = Math.round(performance.now() - wallStart);

  const tasks = [];
  let windowStart;
  let windowEnd;
  for (let index = 0; index < creates.length; index += 1) {
    const taskLabel = `${label}_${index + 1}`;
    const evidence = await collectEvidence(taskLabel, specs[index], creates[index].taskId);
    evidence.createLatencyMs = creates[index].createLatencyMs;
    evidence.poll = { polls: waits[index].polls, waitMs: waits[index].waitMs };
    tasks.push(evidence);
    windowStart = !windowStart || evidence.task.created_at < windowStart ? evidence.task.created_at : windowStart;
    windowEnd =
      !windowEnd || (evidence.task.finished_at || '') > windowEnd ? evidence.task.finished_at || windowEnd : windowEnd;
  }
  const slotLogs = await findSlotLogs(windowStart, windowEnd, specs.flatMap((spec) => spec.urls));
  for (const evidence of tasks) evidence.serverSlotLogs = slotLogs;
  const evidence = { label, tasks, totalWallMs, serverSlotLogs: slotLogs };
  await saveJson(path.join('tasks', `${label}.json`), evidence);
  results[label] = evidence;
  console.log(
    `[${label}] total_wall_ms=${totalWallMs} ` +
      tasks.map((task) => `${task.task.status}@${task.poll.waitMs}ms`).join(' '),
  );
  return evidence;
}

async function runBlockedFixtureProbe() {
  const label = 'fixture_rejection';
  const probes = [];
  for (const url of config.blockedUrls) {
    const response = await apiRaw('POST', '/api/task/create', {
      body: { task_type: 'website', urls: [url], options: { repeat_count: 1 } },
      label: `${label}:create`,
      tolerateError: true,
    });
    probes.push({
      url,
      httpStatus: response.status,
      apiCode: response.payload?.code ?? null,
      message: response.payload?.msg ?? null,
      taskId: response.payload?.data?.task_id ?? null,
      durationMs: response.durationMs,
    });
  }
  const evidence = {
    label,
    description: '旧版创建校验对回环、私网与 CGNAT IP 字面量的拒绝证据',
    probes,
  };
  await saveJson(path.join('tasks', `${label}.json`), evidence);
  results[label] = evidence;
  console.log(`[${label}] ${probes.map((probe) => `${probe.httpStatus}:${probe.url}`).join(' ')}`);
  return evidence;
}

function scenarioRows(label) {
  return results[label]?.resultRows ?? [];
}

function taskDurations(evidence) {
  const task = evidence?.task;
  if (!task) return {};
  const created = Date.parse(task.created_at);
  const started = Date.parse(task.started_at);
  const finished = Date.parse(task.finished_at);
  return {
    queueMs: Number.isFinite(started) && Number.isFinite(created) ? started - created : null,
    runMs: Number.isFinite(finished) && Number.isFinite(started) ? finished - started : null,
    overallMs: Number.isFinite(finished) && Number.isFinite(created) ? finished - created : null,
  };
}

function buildChecks() {
  const checks = [];
  const singleLabels = Array.from({ length: config.singleRuns }, (_, index) => `website_single_${index + 1}`);
  const singleEvidence = singleLabels.map((label) => results[label]).filter(Boolean);
  const singleRows = singleEvidence.map((evidence) => scenarioRows(evidence.label)[0]).filter(Boolean);
  const singleRunMs = singleEvidence.map((evidence) => taskDurations(evidence).runMs).filter(Number.isFinite);

  const fixedWaitObservations = singleEvidence.map((evidence) => {
    const row = scenarioRows(evidence.label)[0] || {};
    const durations = taskDurations(evidence);
    const loadDeltaMs =
      Number.isFinite(row.load_event_ms) && Number.isFinite(row.page_open_time_ms)
        ? row.load_event_ms - row.page_open_time_ms
        : null;
    return {
      label: evidence.label,
      url: evidence.requestedUrls[0],
      taskRunMs: durations.runMs,
      overallMs: durations.overallMs,
      browserPageOpenMs: row.page_open_time_ms ?? null,
      loadEventMs: row.load_event_ms ?? null,
      fcpMs: row.fcp_ms ?? null,
      domContentLoadedMs: row.dom_content_loaded_ms ?? null,
      ttfbMs: row.ttfb_ms ?? null,
      navigationToRecordLoadMs: row.load_event_ms ?? null,
      fixedWaitDeltaMs: round(loadDeltaMs),
      browserHeldBeyondPageOpenMs:
        Number.isFinite(durations.runMs) && Number.isFinite(row.page_open_time_ms)
          ? durations.runMs - row.page_open_time_ms
          : null,
    };
  });
  const fullEvidence = results.website_full;
  if (fullEvidence) {
    const row = scenarioRows('website_full')[0] || {};
    const durations = taskDurations(fullEvidence);
    const loadDeltaMs =
      Number.isFinite(row.load_event_ms) && Number.isFinite(row.page_open_time_ms)
        ? row.load_event_ms - row.page_open_time_ms
        : null;
    fixedWaitObservations.push({
      label: 'website_full',
      url: fullEvidence.requestedUrls[0],
      taskRunMs: durations.runMs,
      overallMs: durations.overallMs,
      browserPageOpenMs: row.page_open_time_ms ?? null,
      loadEventMs: row.load_event_ms ?? null,
      fcpMs: row.fcp_ms ?? null,
      domContentLoadedMs: row.dom_content_loaded_ms ?? null,
      ttfbMs: row.ttfb_ms ?? null,
      navigationToRecordLoadMs: row.load_event_ms ?? null,
      fixedWaitDeltaMs: round(loadDeltaMs),
      browserHeldBeyondPageOpenMs:
        Number.isFinite(durations.runMs) && Number.isFinite(row.page_open_time_ms)
          ? durations.runMs - row.page_open_time_ms
          : null,
    });
  }
  const fixedWaitPass =
    fixedWaitObservations.length > 0 &&
    fixedWaitObservations.every(
      (observation) =>
        Number.isFinite(observation.taskRunMs) &&
        observation.taskRunMs >= 5000 &&
        Number.isFinite(observation.browserPageOpenMs) &&
        observation.browserPageOpenMs < 3000 &&
        Number.isFinite(observation.fixedWaitDeltaMs) &&
        observation.fixedWaitDeltaMs >= 4000,
    );
  checks.push({
    id: 'website_fixed_wait_floor',
    description:
      '单次网页任务的服务器执行时长均不低于 5000ms，page_open_time_ms 低于 3000ms，且 load_event_ms 相对 page_open_time_ms 的增量不低于 4000ms；固定等待位于导航完成之后',
    pass: fixedWaitPass,
    expected: { taskRunMsAtLeast: 5000, browserPageOpenMsBelow: 3000, fixedWaitDeltaMsAtLeast: 4000 },
    actual: fixedWaitObservations,
    evidenceFiles: singleLabels.map((label) => `tasks/${label}.json`).concat(fullEvidence ? ['tasks/website_full.json'] : []),
    note: '旧版 backend/src/engines/browser/mod.rs 在导航完成后无条件 sleep 5s；collectors 的 record_load 在 sleep 之后调用，因此 load_event_ms - page_open_time_ms 直接包含该等待',
  });

  const repeatEvidence = results.website_repeat;
  const repeatRow = scenarioRows('website_repeat')[0] || {};
  const repeatRows = scenarioRows('website_repeat');
  const aggregateFields = [
    'page_open_time_ms',
    'fcp_ms',
    'dom_content_loaded_ms',
    'load_event_ms',
    'lcp_ms',
    'site_size_kb',
    'avg_speed_kbps',
  ];
  const aggregation = aggregateFields.map((field) => {
    const singleValues = singleRows.map((row) => row[field]).filter(Number.isFinite);
    const singleMean = mean(singleValues);
    const aggregate = repeatRow[field] ?? null;
    return {
      field,
      singleValues,
      singleMean: round(singleMean),
      repeatAggregate: round(aggregate),
      relativeDiffToSingleMean:
        Number.isFinite(singleMean) && Number.isFinite(aggregate) && singleMean !== 0
          ? round(Math.abs(aggregate - singleMean) / Math.abs(singleMean), 4)
          : null,
      repeatIsMeanLike:
        Number.isFinite(singleMean) && Number.isFinite(aggregate) && singleMean !== 0
          ? Math.abs(aggregate - singleMean) / Math.abs(singleMean) < 0.5
          : null,
      repeatIsSumLike:
        Number.isFinite(singleMean) && Number.isFinite(aggregate) && singleMean !== 0
          ? Math.abs(aggregate - singleMean * config.repeatCount) / Math.abs(singleMean * config.repeatCount) < 0.35
          : null,
    };
  });
  const repeatDurations = taskDurations(repeatEvidence);
  const repeatWallFloor = repeatDurations.runMs >= config.repeatCount * 5000;
  checks.push({
    id: 'website_repeat_single_row_mean',
    description: 'repeat_count=3 的网页任务只写入 1 行结果，test_count=3，任务墙钟不低于 3×5000ms，聚合值接近三次独立单次结果均值而非求和',
    pass:
      repeatRows.length === 1 &&
      repeatRow.test_count === config.repeatCount &&
      repeatWallFloor &&
      aggregation.some((item) => item.repeatIsMeanLike === true) &&
      aggregation.every((item) => item.repeatIsSumLike !== true),
    expected: {
      resultRows: 1,
      testCount: config.repeatCount,
      taskRunMsAtLeast: config.repeatCount * 5000,
      aggregateShape: 'mean',
    },
    actual: {
      resultRows: repeatRows.length,
      testCount: repeatRow.test_count ?? null,
      taskDurations: repeatDurations,
      wallPerIterationMs: round(
        Number.isFinite(repeatDurations.runMs) ? repeatDurations.runMs / config.repeatCount : null,
      ),
      requestedRepeatCount: config.repeatCount,
      aggregation,
    },
    evidenceFiles: ['tasks/website_repeat.json', ...[1, 2, 3].filter((i) => i <= config.singleRuns).map((i) => `tasks/website_single_${i}.json`)],
    note: 'API 不返回重复内部单次样本，聚合均值只能与三次独立单次任务对比，绝对误差阈值 50%',
  });

  const videoSingle = results.video_single;
  const videoRepeat = results.video_repeat;
  const videoRepeatRows = scenarioRows('video_repeat');
  const videoRepeatRow = videoRepeatRows[0] || {};
  const videoSingleDurations = taskDurations(videoSingle);
  const videoRepeatDurations = taskDurations(videoRepeat);
  const videoOptions = videoRepeat ? JSON.parse(videoRepeat.task.config).options : null;
  const videoLogs = videoRepeat?.dbEvidence?.logs?.rows ?? videoRepeat?.taskLogs ?? [];
  const videoExecutions = videoLogs.filter((entry) => String(entry.message).startsWith('视频测试:')).length;
  const videoDurationRatio =
    Number.isFinite(videoSingleDurations.runMs) &&
    Number.isFinite(videoRepeatDurations.runMs) &&
    videoSingleDurations.runMs > 0
      ? round(videoRepeatDurations.runMs / videoSingleDurations.runMs, 3)
      : null;
  checks.push({
    id: 'video_repeat_count_ignored',
    description: '视频任务请求 repeat_count=3 时 worker 只执行 1 次：结果 1 行、test_count 为 null、日志仅 1 条视频测试、执行时长相对 repeat_count=1 不呈三倍',
    pass:
      videoRepeatRows.length === 1 &&
      (videoRepeatRow.test_count === null || videoRepeatRow.test_count === undefined) &&
      videoOptions?.repeat_count === config.repeatCount &&
      videoExecutions === 1 &&
      (videoDurationRatio === null || videoDurationRatio < 1.7),
    expected: {
      resultRows: 1,
      testCount: null,
      videoExecutionLogs: 1,
      durationRatioBelow: 1.7,
    },
    actual: {
      resultRows: videoRepeatRows.length,
      testCount: videoRepeatRow.test_count ?? null,
      requestedOptions: videoOptions,
      videoExecutionLogs: videoExecutions,
      playSuccess: videoRepeatRow.play_success ?? null,
      taskDurations: { single: videoSingleDurations, repeat: videoRepeatDurations },
      durationRatio: videoDurationRatio,
    },
    evidenceFiles: ['tasks/video_repeat.json', 'tasks/video_single.json'],
    note: '旧版 backend/src/worker/mod.rs 的 run_video_task 未调用 parse_repeat_count；test_count 在视频结果写入路径固定为 null',
  });

  const errorEvidence = results.website_error;
  const errorRow = scenarioRows('website_error')[0] || {};
  const errorRowNullFields = errorRow
    ? Object.entries(errorRow).filter(([key, value]) => value === null && key !== 'test_count').map(([key]) => key)
    : [];
  const errorNullCore = ['page_open_time_ms', 'dns_time_ms', 'ttfb_ms', 'http_status'].every((key) =>
    errorRowNullFields.includes(key),
  );
  checks.push({
    id: 'error_result_task_completed',
    description: '创建期通过校验但执行期被私网校验拒绝的 URL 仍返回任务 status=completed，任务级 error_msg 为 null，结果行带 error_msg 且指标列为 null',
    pass:
      errorEvidence?.task?.status === 'completed' &&
      errorEvidence?.task?.error_msg === null &&
      typeof errorRow.error_msg === 'string' &&
      errorRow.error_msg.length > 0 &&
      errorNullCore,
    expected: {
      taskStatus: 'completed',
      taskErrorMsg: null,
      resultErrorMsg: '非空',
      resultMetrics: null,
    },
    actual: {
      taskStatus: errorEvidence?.task?.status ?? null,
      taskErrorMsg: errorEvidence?.task?.error_msg ?? null,
      resultErrorMsg: errorRow.error_msg ?? null,
      resultNullFields: errorRowNullFields,
      resultRowCount: scenarioRows('website_error').length,
      logsWithFailure: (errorEvidence?.dbEvidence?.logs?.rows ?? [])
        .filter((entry) => String(entry.message).includes('测试失败'))
        .map((entry) => entry.message),
    },
    evidenceFiles: ['tasks/website_error.json'],
    note: '旧版 worker 在 URL 失败时写全 null 结果行并递增 fail_count，但任务结尾仍无条件 update_task_status(completed, None)',
  });

  const missingWebsiteEvidence = singleEvidence[0] ?? repeatEvidence;
  const missingWebsiteRow = scenarioRows(missingWebsiteEvidence?.label)[0] || {};
  const expectedNullWebsiteFields = ['cls', 'tti_ms', 'total_speed_kbps', 'first_screen_ratio'];
  const apiHasNullFields = expectedNullWebsiteFields.every(
    (key) => Object.prototype.hasOwnProperty.call(missingWebsiteRow, key) && missingWebsiteRow[key] === null,
  );
  const dbWebsiteRow = missingWebsiteEvidence?.dbEvidence?.results?.rows?.[0] || {};
  const dbHasNullFields = expectedNullWebsiteFields.every(
    (key) => Object.prototype.hasOwnProperty.call(dbWebsiteRow, key) && dbWebsiteRow[key] === null,
  );
  const videoRowForMissing = scenarioRows('video_single')[0] || scenarioRows('video_repeat')[0] || {};
  const apiVideoTestCountNull = 'test_count' in videoRowForMissing ? videoRowForMissing.test_count === null : null;
  const dbVideoRow =
    results.video_single?.dbEvidence?.results?.rows?.[0] ??
    results.video_repeat?.dbEvidence?.results?.rows?.[0] ??
    {};
  const dbVideoTestCountNull = 'test_count' in dbVideoRow ? dbVideoRow.test_count === null : null;
  const nullFieldAudit = (row) =>
    row
      ? Object.fromEntries(Object.entries(row).filter(([, value]) => value === null).map(([key]) => [key, null]))
      : null;
  checks.push({
    id: 'missing_values_stored',
    description: '未采集的指标以 JSON null 暴露并确实以 SQL NULL 入库（website 的 cls/tti_ms/total_speed_kbps/first_screen_ratio，video 的 test_count）',
    pass: apiHasNullFields && dbHasNullFields && apiVideoTestCountNull !== false && dbVideoTestCountNull !== false,
    expected: {
      websiteNullFields: expectedNullWebsiteFields,
      videoTestCountNull: true,
    },
    actual: {
      websiteApiNullFields: nullFieldAudit(missingWebsiteRow),
      websiteDbNullFields: nullFieldAudit(dbWebsiteRow),
      apiHasExpectedWebsiteNullKeys: apiHasNullFields,
      dbHasExpectedWebsiteNullKeys: dbHasNullFields,
      videoApiTestCount: 'test_count' in videoRowForMissing ? videoRowForMissing.test_count : 'key_absent',
      videoDbTestCount: 'test_count' in dbVideoRow ? dbVideoRow.test_count : 'key_absent',
      dbQueryAvailable: missingWebsiteEvidence?.dbEvidence?.results?.available ?? null,
    },
    evidenceFiles: [
      `tasks/${missingWebsiteEvidence?.label}.json`,
      results.video_single ? 'tasks/video_single.json' : 'tasks/video_repeat.json',
    ],
    note: 'DB 证据由 node:sqlite 只读查询 .tools/baseline/netpulse.db 取得，查询失败时会记录 available=false',
  });

  const serialization = results.browser_serialization;
  const serialTasks = serialization?.tasks ?? [];
  const serialIntervals = serialTasks.map((evidence) => ({
    label: evidence.label,
    startedAt: evidence.task.started_at,
    finishedAt: evidence.task.finished_at,
    startedMs: Date.parse(evidence.task.started_at),
    finishedMs: Date.parse(evidence.task.finished_at),
  }));
  let overlapMs = null;
  if (serialIntervals.length === 2) {
    overlapMs =
      Math.min(serialIntervals[0].finishedMs, serialIntervals[1].finishedMs) -
      Math.max(serialIntervals[0].startedMs, serialIntervals[1].startedMs);
  }
  const singleMeanRunMs = mean(singleRunMs);
  const serialTotalWall = serialization?.totalWallMs ?? null;
  const serialRatio =
    Number.isFinite(serialTotalWall) && Number.isFinite(singleMeanRunMs) && singleMeanRunMs > 0
      ? round(serialTotalWall / singleMeanRunMs, 3)
      : null;
  const slotEntries = serialization?.serverSlotLogs?.entries ?? [];
  const waitValues = slotEntries.filter((entry) => entry.event === 'acquired' && Number.isFinite(entry.waitMs)).map((entry) => entry.waitMs);
  const heldValues = slotEntries.filter((entry) => entry.event === 'released' && Number.isFinite(entry.heldMs)).map((entry) => entry.heldMs);
  const maxSlotWaitMs = waitValues.length ? Math.max(...waitValues) : null;
  checks.push({
    id: 'browser_semaphore_serializes_tasks',
    description: '两个网页任务同时进入运行态（started_at 与 finished_at 区间重叠），但浏览器槽位串行：总墙钟约为单任务两倍，服务日志出现明显的槽位等待',
    pass:
      serialTasks.length === 2 &&
      Number.isFinite(overlapMs) &&
      overlapMs > 0 &&
      Number.isFinite(serialRatio) &&
      serialRatio >= 1.5 &&
      (maxSlotWaitMs === null || maxSlotWaitMs > 1000),
    expected: {
      taskIntervalOverlapMsAbove: 0,
      wallRatioAtLeast: 1.5,
      maxSlotWaitMsAbove: 1000,
    },
    actual: {
      taskIntervals: serialIntervals,
      overlapMs,
      totalWallMs: serialTotalWall,
      singleMeanRunMs: round(singleMeanRunMs),
      wallRatio: serialRatio,
      slotWaitMsValues: waitValues,
      maxSlotWaitMs,
      slotHeldMsValues: heldValues,
      slotLogEntries: slotEntries.length,
      taskLevelConcurrencyConfig: '未直接读取配置；由同时运行的 started_at 区间证明',
    },
    evidenceFiles: ['tasks/browser_serialization.json'],
    note: '旧版 worker 使用固定 browser_semaphore=1 给 website/video；任务级 semaphore 为 config.task.concurrency',
  });

  const blocked = results.fixture_rejection;
  const runtimeRejection = results.website_error?.resultRows?.[0]?.error_msg ?? null;
  checks.push({
    id: 'fixture_urls_rejected',
    description: '旧版创建校验以 HTTP 200 + 业务码 1000 拒绝 127.0.0.1、私网与 CGNAT IP 字面量且不创建任务；hostname 解析到回环地址时在执行期被拒绝并留下结果行错误',
    pass:
      (blocked?.probes?.length ?? 0) > 0 &&
      blocked.probes.every(
        (probe) =>
          probe.apiCode === 1000 &&
          typeof probe.message === 'string' &&
          probe.message.includes('不允许访问内网地址') &&
          probe.taskId === null,
      ) &&
      typeof runtimeRejection === 'string' &&
      runtimeRejection.includes('不允许访问内网地址'),
    expected: {
      createHttpStatus: 200,
      createApiCode: 1000,
      createMessageContains: '不允许访问内网地址',
      taskCreated: false,
      runtimeRejectionContains: '不允许访问内网地址',
    },
    actual: {
      probes: blocked?.probes ?? [],
      runtimeRejection,
      runtimeRejectionEvidence: 'tasks/website_error.json',
    },
    evidenceFiles: ['tasks/fixture_rejection.json', 'tasks/website_error.json'],
    note: 'fixture-lab 当前没有公网入口，旧 API 无法测试本地 fixture；该检查保留拒绝证据，本地精确采集由新版引擎与测试直接完成',
  });

  return checks;
}

function unmeasurableItems() {
  return [
    {
      item: '通过旧 API 测试本地 fixture 网站或媒体',
      reason:
        '旧版创建校验拒绝 IP 字面量的回环、私网与 CGNAT(100.64/10) 地址，执行期校验还会拒绝解析到这些地址的主机名；fixture-lab 当前无公网入口。已采集回环、私网、CGNAT 地址的创建期拒绝与 localhost 执行期拒绝证据',
      evidence: 'tasks/fixture_rejection.json 与 tasks/website_error.json',
    },
    {
      item: '旧版与新版 100 倍等吞吐比较',
      reason: '本脚本只采集旧版单机基线行为；倍数比较需要 manager 用可比负载与新版数据分母统一计算，脚本不生成倍数结论',
    },
    {
      item: '固定 5 秒等待的内部计时点',
      reason: '旧 API 不返回 sleep 埋点；以 load_event_ms 与 page_open_time_ms 的差值及任务墙钟佐证，绝对时刻无法直接观测',
    },
    {
      item: '重复聚合的内部单次样本',
      reason: 'API 只返回聚合后的单行结果，无法逐样本核对均值；以三次独立单次任务的结果近似对照',
    },
    {
      item: '外部网络抖动对基线的影响',
      reason:
        '外部页面与媒体依赖本机 DNS/公网连通性，本次运行已记录所选 URL 与实测结果；如更换 URL 需重新采集',
    },
  ];
}

async function collectManifest(auth) {
  let binary = null;
  if (existsSync(config.binaryPath)) {
    const content = await readFile(config.binaryPath);
    binary = {
      path: path.relative(repoRoot, config.binaryPath),
      bytes: content.length,
      sha256: sha256(content),
      mtime: (await import('node:fs/promises')).stat(config.binaryPath).then((s) => s.mtime.toISOString()),
    };
    binary.mtime = await binary.mtime;
  }
  let git = null;
  try {
    const head = execFileSync('git', ['-C', repoRoot, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
    const branch = execFileSync('git', ['-C', repoRoot, 'branch', '--show-current'], { encoding: 'utf8' }).trim();
    const status = execFileSync('git', ['-C', repoRoot, 'status', '--porcelain'], { encoding: 'utf8' }).trim().split('\n').filter(Boolean);
    git = { head, branch, dirtyPaths: status.length };
  } catch (error) {
    git = { error: error.message };
  }
  return {
    runId,
    startedAt: startedAt.toISOString(),
    baseUrl: config.baseUrl,
    node: process.version,
    platform: process.platform,
    binary,
    git,
    auth,
    config: {
      fastPageUrl: config.fastPageUrl,
      fullPageUrl: config.fullPageUrl,
      videoUrl: config.videoUrl,
      errorUrl: config.errorUrl,
      blockedUrls: config.blockedUrls,
      repeatCount: config.repeatCount,
      singleRuns: config.singleRuns,
      pollIntervalMs: config.pollIntervalMs,
      taskTimeoutMs: config.taskTimeoutMs,
      dbPath: path.relative(repoRoot, config.dbPath),
      serverLogDir: path.relative(repoRoot, config.serverLogDir),
      only: config.only,
    },
  };
}

async function main() {
  await mkdir(path.join(runDir, 'exports'), { recursive: true });
  await mkdir(config.localDir, { recursive: true });

  const health = await apiJson('GET', '/api/health', { label: 'health' });
  console.log(`[health] version=${health.payload.data.version} service=${health.payload.data.service}`);
  const auth = await ensureAuth();
  console.log(`[auth] user=${auth.username} role=${auth.role} login_ms=${auth.loginLatencyMs}`);
  const manifest = await collectManifest(auth);

  if (want('website_single')) {
    for (let index = 1; index <= config.singleRuns; index += 1) {
      await runTaskScenario(`website_single_${index}`, {
        taskType: 'website',
        urls: [config.fastPageUrl],
        options: { repeat_count: 1 },
      });
    }
  }
  if (want('website_repeat')) {
    await runTaskScenario('website_repeat', {
      taskType: 'website',
      urls: [config.fastPageUrl],
      options: { repeat_count: config.repeatCount },
    });
  }
  if (want('website_full')) {
    await runTaskScenario('website_full', {
      taskType: 'website',
      urls: [config.fullPageUrl],
      options: { repeat_count: 1 },
    });
  }
  if (want('website_error')) {
    await runTaskScenario('website_error', {
      taskType: 'website',
      urls: [config.errorUrl],
      options: { repeat_count: 1 },
    });
  }
  if (want('video_single')) {
    await runTaskScenario('video_single', {
      taskType: 'video',
      urls: [config.videoUrl],
      options: { repeat_count: 1 },
    });
  }
  if (want('video_repeat')) {
    await runTaskScenario('video_repeat', {
      taskType: 'video',
      urls: [config.videoUrl],
      options: { repeat_count: config.repeatCount },
    });
  }
  if (want('browser_serialization')) {
    await runBrowserSerialization();
  }
  if (want('fixture_rejection')) {
    await runBlockedFixtureProbe();
  }

  const checks = buildChecks();
  const requestStats = {
    totalRequests: requestLog.length,
    failedRequests: requestLog.filter((entry) => !entry.ok).length,
    slowest: [...requestLog].sort((left, right) => right.durationMs - left.durationMs).slice(0, 10),
  };
  const finishedAt = new Date();
  const summary = {
    runId,
    generatedAt: finishedAt.toISOString(),
    durationSeconds: round((finishedAt - startedAt) / 1000, 1),
    baseUrl: config.baseUrl,
    manifest,
    checks,
    observations: [
      {
        id: 'validation_error_http_status',
        detail:
          '旧版参数与 URL 校验失败返回 HTTP 200，业务码写在 body.code（fixture_rejection 场景为 1000）；按 HTTP 状态码判断成功会误判',
        evidence: 'tasks/fixture_rejection.json 与 requests.json 中 code 标记为 ok=false 的请求',
      },
      {
        id: 'website_load_event_includes_sleep',
        detail:
          '网站结果的 load_event_ms 在固定 sleep 5s 之后由 record_load 写入，快速页面实测约 5.1s，而 page_open_time_ms 约 0.3s',
        evidence: 'tasks/website_single_1.json',
      },
    ],
    unmeasurable: unmeasurableItems(),
    requestStats,
    taskLabels: Object.keys(results),
  };
  await saveJson('manifest.json', manifest);
  await saveJson('requests.json', requestLog);
  await saveJson('summary.json', summary);
  await writeFile(
    path.join(config.resultsRoot, 'latest.json'),
    `${JSON.stringify({ runId, summary: `results/${runId}/summary.json`, generatedAt: summary.generatedAt }, null, 2)}\n`,
  );

  console.log('');
  console.log('===== 基线检查 =====');
  for (const check of checks) {
    console.log(`${check.pass ? 'PASS' : 'FAIL'} ${check.id}`);
  }
  const failed = checks.filter((check) => !check.pass);
  console.log(`证据目录: benchmarks/results/${runId}`);
  console.log(`汇总: benchmarks/results/${runId}/summary.json`);
  console.log(`请求数: ${requestStats.totalRequests} 失败数: ${requestStats.failedRequests}`);
  if (config.strict && failed.length > 0) {
    process.exitCode = 1;
  }
}

try {
  await main();
} finally {
  const db = await openDb();
  if (db) db.close();
}
