import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
} from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { createControlClient } from './fixture-control.mjs';
import {
  startFixtureServerProcess,
  stopFixtureServerProcess,
} from './fixture-process.mjs';

const FIXTURE_DIR = dirname(fileURLToPath(import.meta.url));
const GENERATED_DIR = join(FIXTURE_DIR, '.generated');
const STATE_FILE = join(GENERATED_DIR, `browser-check-state-${process.pid}.json`);
const CHROME_PATH = process.env.CHROME_PATH || '/home/fjgt/.local/bin/google-chrome';
const SNAPSHOT_EXPRESSION = 'window.__fixture ? window.__fixture.snapshot() : null';

const sleep = (milliseconds) => new Promise((resolvePromise) => setTimeout(resolvePromise, milliseconds));

class CdpSession {
  constructor(socket) {
    this.socket = socket;
    this.nextId = 1;
    this.pending = new Map();
    this.closed = false;
    socket.addEventListener('message', (event) => {
      let message;
      try {
        message = JSON.parse(event.data);
      } catch {
        return;
      }
      if (!message.id) return;
      const entry = this.pending.get(message.id);
      if (!entry) return;
      this.pending.delete(message.id);
      if (message.error) {
        entry.reject(new Error(`${message.error.message} (${message.error.code})`));
      } else {
        entry.resolve(message.result);
      }
    });
    socket.addEventListener('close', () => {
      this.closed = true;
      for (const entry of this.pending.values()) entry.reject(new Error('CDP 连接已关闭'));
      this.pending.clear();
    });
  }

  send(method, params = {}) {
    if (this.closed) return Promise.reject(new Error('CDP 连接已关闭'));
    const id = this.nextId;
    this.nextId += 1;
    return new Promise((resolvePromise, rejectPromise) => {
      this.pending.set(id, { resolve: resolvePromise, reject: rejectPromise });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }

  close() {
    this.socket.close();
  }
}

async function connectWebSocket(url) {
  const socket = new WebSocket(url);
  await new Promise((resolvePromise, rejectPromise) => {
    const timer = setTimeout(() => rejectPromise(new Error(`WebSocket 连接超时: ${url}`)), 10000);
    socket.addEventListener(
      'open',
      () => {
        clearTimeout(timer);
        resolvePromise();
      },
      { once: true },
    );
    socket.addEventListener(
      'error',
      () => {
        clearTimeout(timer);
        rejectPromise(new Error(`WebSocket 连接失败: ${url}`));
      },
      { once: true },
    );
  });
  return new CdpSession(socket);
}

async function launchChrome(userDataDir) {
  const args = [
    '--headless=new',
    '--no-sandbox',
    '--disable-gpu',
    '--disable-dev-shm-usage',
    '--remote-debugging-port=0',
    `--user-data-dir=${userDataDir}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-networking',
    '--disable-component-update',
    '--disable-sync',
    '--disable-default-apps',
    '--disable-domain-reliability',
    '--disable-features=Translate,MediaRouter,OptimizationHints',
    '--autoplay-policy=no-user-gesture-required',
    '--mute-audio',
    '--window-size=1280,900',
    'about:blank',
  ];
  const child = spawn(CHROME_PATH, args, { stdio: ['ignore', 'ignore', 'pipe'] });
  let stderr = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', (chunk) => {
    stderr = `${stderr}${chunk}`.slice(-12000);
  });
  try {
    const activePortFile = join(userDataDir, 'DevToolsActivePort');
    const portDeadline = Date.now() + 30000;
    let port = null;
    while (Date.now() < portDeadline) {
      if (existsSync(activePortFile)) {
        const [firstLine] = readFileSync(activePortFile, 'utf8').split('\n');
        const parsed = Number(firstLine);
        if (Number.isInteger(parsed) && parsed > 0) {
          port = parsed;
          break;
        }
      }
      if (child.exitCode !== null) {
        throw new Error(`Chrome 提前退出 code=${child.exitCode}\n${stderr}`);
      }
      await sleep(50);
    }
    if (port === null) throw new Error(`Chrome DevTools 端口不可用\n${stderr}`);

    const targetDeadline = Date.now() + 10000;
    let target = null;
    while (Date.now() < targetDeadline) {
      try {
        const response = await fetch(`http://127.0.0.1:${port}/json/list`);
        const targets = await response.json();
        target = targets.find((entry) => entry.type === 'page' && entry.webSocketDebuggerUrl);
        if (target) break;
      } catch {
        target = null;
      }
      await sleep(100);
    }
    if (!target) throw new Error(`Chrome 页面目标不可用\n${stderr}`);
    const cdp = await connectWebSocket(target.webSocketDebuggerUrl);
    return { child, cdp };
  } catch (error) {
    if (child.exitCode === null) child.kill('SIGKILL');
    throw error;
  }
}

async function closeChrome(session) {
  if (!session) return;
  try {
    session.cdp.close();
  } catch {
    session.cdp = null;
  }
  if (session.child.exitCode !== null) return;
  const exited = once(session.child, 'exit');
  session.child.kill('SIGTERM');
  const result = await Promise.race([
    exited.then(() => 'exited'),
    sleep(3000).then(() => 'timeout'),
  ]);
  if (result === 'timeout') {
    session.child.kill('SIGKILL');
    await once(session.child, 'exit');
  }
}

async function evaluate(cdp, expression) {
  const response = await cdp.send('Runtime.evaluate', {
    expression,
    awaitPromise: true,
    returnByValue: true,
  });
  if (response.exceptionDetails) {
    const description =
      response.exceptionDetails.exception?.description ?? response.exceptionDetails.text;
    throw new Error(`页面脚本异常: ${description}`);
  }
  return response.result?.value;
}

async function waitForValue(cdp, expression, predicate, options = {}) {
  const timeoutMs = options.timeoutMs ?? 15000;
  const deadline = Date.now() + timeoutMs;
  let lastValue;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      const value = await evaluate(cdp, expression);
      lastValue = value;
      if (predicate(value)) return value;
    } catch (error) {
      lastError = error;
    }
    await sleep(50);
  }
  const detail = lastError
    ? lastError.message
    : `最后值=${JSON.stringify(lastValue)?.slice(0, 800)}`;
  throw new Error(`等待超时: ${options.label ?? expression} (${detail})`);
}

async function main() {
  mkdirSync(GENERATED_DIR, { recursive: true });
  let handle = null;
  let client = null;
  let baseUrl = null;
  let chrome = null;
  let chromeDir = null;
  let manifest = null;
  let mediaBytes = null;
  let checks = 0;
  let cdp = null;

  const finished = (record) => record.finishedAt !== null;

  async function check(name, run) {
    await run();
    checks += 1;
    process.stdout.write(`PASS ${name}\n`);
  }

  async function waitForRequests(predicate, label, timeoutMs = 8000) {
    const deadline = Date.now() + timeoutMs;
    let last = [];
    while (Date.now() < deadline) {
      last = await client.requests();
      if (predicate(last)) return last;
      await sleep(50);
    }
    const summary = last.map((record) => ({
      path: record.path,
      status: record.status,
      bytesSent: record.bytesSent,
      finished: finished(record),
    }));
    throw new Error(`等待请求超时: ${label} 当前=${JSON.stringify(summary)}`);
  }

  async function resetAndNavigate(path) {
    await cdp.send('Page.navigate', { url: 'about:blank' });
    await waitForValue(cdp, 'document.readyState', (value) => value === 'complete', {
      label: 'about:blank',
      timeoutMs: 5000,
    });
    await sleep(80);
    await client.reset();
    await cdp.send('Page.navigate', { url: `${baseUrl}${path}` });
  }

  async function openScenario(path, predicate = () => true, label = path) {
    await resetAndNavigate(path);
    return waitForValue(
      cdp,
      SNAPSHOT_EXPRESSION,
      (value) => Boolean(value) && value.loaded && predicate(value),
      { label, timeoutMs: 20000 },
    );
  }

  try {
    handle = await startFixtureServerProcess({ stateFile: STATE_FILE });
    baseUrl = handle.url;
    client = createControlClient(baseUrl);

    await check('媒体清单', async () => {
      const response = await client.control('/__control/media');
      assert.equal(response.status, 200);
      manifest = response.value;
      assert.equal(manifest.clips.length, 4);
      mediaBytes = new Map(manifest.clips.map((clip) => [clip.path, clip.bytes]));
      for (const clip of manifest.clips) {
        assert.ok(clip.bytes > 0);
        assert.ok(clip.durationSeconds > 0);
        assert.equal(clip.videoCodec, 'h264');
        assert.equal(clip.audioCodec, 'aac');
      }
    });

    chromeDir = mkdtempSync(join(GENERATED_DIR, 'chrome-'));
    chrome = await launchChrome(chromeDir);
    cdp = chrome.cdp;
    await cdp.send('Page.enable');
    await cdp.send('Runtime.enable');
    const userAgent = await evaluate(cdp, 'navigator.userAgent');
    assert.match(userAgent, /Chrome\/\d+/);
    process.stdout.write(`  浏览器 ${userAgent}\n`);

    await check('标准页面', async () => {
      const snapshot = await openScenario('/site/standard.html');
      const records = await waitForRequests(
        (entries) => entries.length === 4 && entries.every(finished),
        '标准页面四个请求',
      );
      assert.deepEqual(
        records.map((record) => record.path).sort(),
        ['/assets/app.js', '/assets/base.css', '/assets/logo.png', '/site/standard.html'],
      );
      assert.ok(records.every((record) => record.status === 200));
      assert.deepEqual(
        snapshot.resources.map((resource) => new URL(resource.name).pathname).sort(),
        ['/assets/app.js', '/assets/base.css', '/assets/logo.png'],
      );
      assert.equal(snapshot.pageKind, 'standard');
      assert.ok(snapshot.navigation.loadEventEnd > 0);
      process.stdout.write(
        `  loadEventEnd=${Math.round(snapshot.navigation.loadEventEnd)}ms records=${records.length}\n`,
      );
    });

    await check('慢资源页面', async () => {
      const snapshot = await openScenario('/site/slow.html');
      const records = await waitForRequests(
        (entries) =>
          ['/assets/slow.css', '/assets/slow.js', '/assets/slow.png'].every((path) =>
            entries.some((record) => record.path === path && finished(record)),
          ),
        '慢资源三个请求',
      );
      for (const [path, delayMs] of [
        ['/assets/slow.css', 1200],
        ['/assets/slow.js', 1800],
        ['/assets/slow.png', 2400],
      ]) {
        const record = records.find((entry) => entry.path === path);
        assert.equal(record.status, 200);
        assert.equal(record.delayMs, delayMs);
        assert.equal(record.completed, true);
      }
      assert.ok(
        snapshot.navigation.loadEventEnd >= 2000,
        `loadEventEnd=${snapshot.navigation.loadEventEnd}`,
      );
      process.stdout.write(
        `  loadEventEnd=${Math.round(snapshot.navigation.loadEventEnd)}ms\n`,
      );
    });

    await check('失败与截断请求', async () => {
      const snapshot = await openScenario(
        '/site/failures.html',
        (value) => value.fetches.length === 2,
        '失败页面 fetch 完成',
      );
      const serverError = snapshot.fetches.find((entry) => entry.name === 'serverError');
      const truncated = snapshot.fetches.find((entry) => entry.name === 'truncated');
      assert.equal(serverError.status, 500);
      assert.equal(serverError.ok, false);
      assert.equal(truncated.status, 0);
      assert.equal(truncated.ok, false);
      assert.ok(typeof truncated.error === 'string' && truncated.error.length > 0);
      assert.ok(snapshot.errors.filter((entry) => entry.tag).length >= 3);
      const records = await waitForRequests(
        (entries) =>
          entries.filter((record) => record.status === 404).length === 3 &&
          entries.some((record) => record.status === 500 && finished(record)) &&
          entries.some((record) => record.path === '/assets/truncated.bin' && finished(record)),
        '失败请求记录',
      );
      const truncatedRecord = records.find(
        (record) => record.path === '/assets/truncated.bin',
      );
      assert.equal(truncatedRecord.status, 200);
      assert.equal(truncatedRecord.contentLength, 8192);
      assert.equal(truncatedRecord.bytesSent, 2048);
      assert.equal(truncatedRecord.truncated, true);
      assert.equal(truncatedRecord.completed, false);
      assert.equal(truncatedRecord.aborted, false);
      process.stdout.write(
        `  fetchError=${truncated.error} truncatedBytes=${truncatedRecord.bytesSent}/${truncatedRecord.contentLength}\n`,
      );
    });

    await check('重定向链', async () => {
      const snapshot = await openScenario('/site/redirect/start');
      assert.equal(snapshot.page, '/site/redirect/final.html');
      const location = await evaluate(
        cdp,
        '({ pathname: location.pathname, search: location.search })',
      );
      assert.equal(location.pathname, '/site/redirect/final.html');
      const records = await waitForRequests(
        (entries) =>
          entries.filter((record) => record.path.startsWith('/site/redirect/')).length === 3 &&
          entries
            .filter((record) => record.path.startsWith('/site/redirect/'))
            .every(finished) &&
          entries.some((record) => record.path === '/assets/logo.png' && finished(record)),
        '重定向请求记录',
      );
      const hops = records
        .filter((record) => record.path.startsWith('/site/redirect/'))
        .sort((left, right) => left.sequence - right.sequence);
      assert.deepEqual(
        hops.map((record) => record.status),
        [302, 302, 200],
      );
      assert.deepEqual(
        hops.map((record) => record.redirectTo),
        ['/site/redirect/step', '/site/redirect/final.html', null],
      );
      process.stdout.write(`  hops=${hops.map((record) => record.status).join('->')}\n`);
    });

    await check('嵌套 iframe', async () => {
      const snapshot = await openScenario(
        '/site/iframes.html',
        (value) => value.pageData.frames && value.pageData.frames.childPath,
        'iframe 文档可读',
      );
      assert.equal(snapshot.pageData.frames.parentPath, '/site/frame-parent.html');
      assert.equal(snapshot.pageData.frames.childPath, '/site/frame-child.html');
      const records = await waitForRequests(
        (entries) =>
          entries.filter((record) => record.path.startsWith('/site/frame-')).length === 2 &&
          entries
            .filter((record) => record.path.startsWith('/site/frame-'))
            .every(finished) &&
          entries.filter(
            (record) => record.path === '/assets/logo.png' && finished(record),
          ).length === 2,
        'iframe 请求记录',
      );
      const childDocument = records.find(
        (record) => record.path === '/site/frame-child.html',
      );
      assert.ok(childDocument.request.referer.endsWith('/site/frame-parent.html'));
      assert.ok(
        records.some(
          (record) => record.path === '/assets/logo.png' && record.query.includes('frame=child'),
        ),
      );
      process.stdout.write(
        `  frames=${snapshot.pageData.frames.parentPath}->${snapshot.pageData.frames.childPath}\n`,
      );
    });

    await check('动态延迟注入', async () => {
      const snapshot = await openScenario(
        '/site/dynamic.html?inject=900',
        (value) =>
          value.pageData.injectedAt !== undefined &&
          value.resources.some((resource) =>
            resource.name.includes('/assets/dynamic.png'),
          ) &&
          value.lcpEntries.some((entry) => entry.id === 'dynamic-image'),
        '动态注入与 LCP',
      );
      assert.equal(snapshot.pageData.injectedDelay, 900);
      assert.ok(snapshot.pageData.injectedAt >= 880);
      assert.ok(snapshot.lcpEntries.some((entry) => entry.id === 'dynamic-image'));
      const imageResource = snapshot.resources.find((resource) =>
        resource.name.includes('/assets/dynamic.png'),
      );
      assert.ok(imageResource.startTime >= 350);
      if (!(snapshot.cls > 0.02)) {
        process.stderr.write(
          `动态页 CLS 诊断 errors=${JSON.stringify(snapshot.errors)} layoutShifts=${JSON.stringify(snapshot.layoutShifts)} events=${JSON.stringify(snapshot.events)}\n`,
        );
      }
      assert.ok(snapshot.cls > 0.02, `cls=${snapshot.cls}`);
      const records = await waitForRequests(
        (entries) =>
          entries.some((record) => record.path === '/assets/dynamic.png' && finished(record)) &&
          entries.some((record) => record.path === '/assets/dynamic.js' && finished(record)),
        '动态资源记录',
      );
      const documentRecord = records.find((record) => record.path === '/site/dynamic.html');
      const imageRecord = records.find((record) => record.path === '/assets/dynamic.png');
      assert.ok(imageRecord.startedAt - documentRecord.startedAt >= 300);
      process.stdout.write(
        `  injectedAt=${Math.round(snapshot.pageData.injectedAt)}ms imageStart=${Math.round(imageResource.startTime)}ms cls=${snapshot.cls.toFixed(4)}\n`,
      );
    });

    await check('LCP 样本', async () => {
      const snapshot = await openScenario(
        '/site/lcp.html',
        (value) => value.lcpEntries.some((entry) => entry.id === 'lcp-image'),
        'LCP 图像条目',
      );
      const finalEntry = snapshot.lcpEntries[snapshot.lcpEntries.length - 1];
      assert.equal(finalEntry.id, 'lcp-image');
      assert.equal(finalEntry.tag, 'IMG');
      assert.ok(finalEntry.url.includes('/assets/lcp.png'));
      assert.ok(snapshot.lcp >= 250, `lcp=${snapshot.lcp}`);
      assert.ok(snapshot.cls < 0.01, `cls=${snapshot.cls}`);
      process.stdout.write(
        `  lcp=${snapshot.lcp.toFixed(1)}ms size=${finalEntry.size} cls=${snapshot.cls}\n`,
      );
    });

    await check('CLS 样本', async () => {
      await resetAndNavigate('/site/cls.html');
      const snapshot = await waitForValue(
        cdp,
        SNAPSHOT_EXPRESSION,
        (value) =>
          Boolean(value) &&
          value.loaded &&
          value.pageData.shiftAt !== undefined &&
          value.cls > 0.02,
        { label: 'CLS 布局偏移', timeoutMs: 5000 },
      );
      assert.ok(snapshot.pageData.shiftAt >= 550);
      assert.ok(snapshot.layoutShifts.some((entry) => !entry.hadRecentInput && entry.value > 0));
      process.stdout.write(`  cls=${snapshot.cls.toFixed(4)} shifts=${snapshot.layoutShifts.length}\n`);
    });

    await check('长任务样本', async () => {
      await resetAndNavigate('/site/long-tasks.html');
      const snapshot = await waitForValue(
        cdp,
        SNAPSHOT_EXPRESSION,
        (value) => Boolean(value) && value.loaded && value.longTasks.length >= 2,
        { label: '两个长任务', timeoutMs: 5000 },
      );
      const durations = snapshot.longTasks.map((entry) => entry.duration);
      assert.ok(durations.some((duration) => duration >= 180));
      assert.ok(durations.some((duration) => duration >= 300));
      assert.ok(snapshot.pageData.secondTaskStart > snapshot.pageData.firstTaskStart);
      process.stdout.write(
        `  longTasks=${durations.map((duration) => Math.round(duration)).join(',')}ms\n`,
      );
    });

    await check('综合指标样本', async () => {
      await resetAndNavigate('/site/metrics.html');
      const snapshot = await waitForValue(
        cdp,
        SNAPSHOT_EXPRESSION,
        (value) =>
          Boolean(value) &&
          value.loaded &&
          value.pageData.secondTaskStart !== undefined &&
          value.longTasks.length >= 2 &&
          value.cls > 0.02 &&
          value.lcp !== null,
        { label: '综合指标', timeoutMs: 6000 },
      );
      const finalEntry = snapshot.lcpEntries[snapshot.lcpEntries.length - 1];
      assert.equal(finalEntry.id, 'lcp-image');
      assert.ok(snapshot.cls > 0.02);
      assert.ok(snapshot.longTasks.length >= 2);
      process.stdout.write(
        `  lcp=${snapshot.lcp.toFixed(1)}ms cls=${snapshot.cls.toFixed(4)} longTasks=${snapshot.longTasks.length}\n`,
      );
    });

    await check('多视频聚合页', async () => {
      await resetAndNavigate('/video/feed.html');
      let snapshot = await waitForValue(
        cdp,
        SNAPSHOT_EXPRESSION,
        (value) => Boolean(value) && value.loaded && value.videos.length === 3,
        { label: '视频聚合页初始状态', timeoutMs: 10000 },
      );
      assert.deepEqual(
        snapshot.videos.map((video) => video.id),
        ['ad', 'feature', 'lazy'],
      );
      let records = await waitForRequests(
        (entries) =>
          entries.some((record) => record.path === '/media/ad.mp4' && record.bytesSent > 0),
        '广告媒体请求',
      );
      assert.equal(
        records.some((record) => record.path === '/media/feature-b.mp4'),
        false,
        'preload=none 视频在播放前不应产生请求',
      );
      await evaluate(
        cdp,
        'document.getElementById("play-feature").click(); document.getElementById("play-lazy").click(); true',
      );
      snapshot = await waitForValue(
        cdp,
        SNAPSHOT_EXPRESSION,
        (value) => {
          if (!value) return false;
          const feature = value.videos.find((video) => video.id === 'feature');
          const lazy = value.videos.find((video) => video.id === 'lazy');
          return (
            feature &&
            lazy &&
            feature.live.currentTime > 0.4 &&
            lazy.live.currentTime > 0.4 &&
            !feature.live.paused &&
            !lazy.live.paused
          );
        },
        { label: '正片与备用视频播放', timeoutMs: 20000 },
      );
      const feature = snapshot.videos.find((video) => video.id === 'feature');
      const lazy = snapshot.videos.find((video) => video.id === 'lazy');
      assert.ok(feature.events.some((event) => event.name === 'playing'));
      assert.ok(lazy.events.some((event) => event.name === 'playing'));
      assert.ok(
        feature.srcHistory[feature.srcHistory.length - 1].endsWith(
          '/media/feature.mp4?page=feed',
        ),
      );
      assert.ok(
        lazy.srcHistory[lazy.srcHistory.length - 1].endsWith(
          '/media/feature-b.mp4?page=feed',
        ),
      );
      records = await waitForRequests(
        (entries) =>
          entries.some(
            (record) => record.path === '/media/feature.mp4' && record.bytesSent > 0,
          ) &&
          entries.some(
            (record) => record.path === '/media/feature-b.mp4' && record.bytesSent > 0,
          ),
        '正片与备用视频请求',
      );
      for (const record of records.filter((entry) => entry.kind === 'media')) {
        const limit = mediaBytes.get(record.path);
        assert.ok(limit !== undefined);
        assert.ok(record.bytesSent <= limit);
      }
      process.stdout.write(
        `  currentTime feature=${feature.live.currentTime.toFixed(2)}s lazy=${lazy.live.currentTime.toFixed(2)}s mediaRequests=${records.filter((record) => record.kind === 'media').length}\n`,
      );
    });

    await check('广告替换', async () => {
      await resetAndNavigate('/video/replace.html?at=700');
      const snapshot = await waitForValue(
        cdp,
        SNAPSHOT_EXPRESSION,
        (value) =>
          Boolean(value) &&
          value.loaded &&
          value.pageData.replacedAt !== undefined &&
          value.videos[0] &&
          value.videos[0].srcHistory.some((source) =>
            source.endsWith('/media/feature.mp4?page=replace'),
          ) &&
          !value.videos[0].live.paused &&
          value.videos[0].live.currentTime > 0.3,
        { label: '广告替换为正片', timeoutMs: 20000 },
      );
      const video = snapshot.videos[0];
      assert.equal(video.id, 'player');
      assert.equal(snapshot.pageData.replacedBy, 'timer');
      assert.ok(video.srcHistory[0].includes('/media/ad.mp4'));
      assert.ok(
        video.srcHistory[video.srcHistory.length - 1].endsWith(
          '/media/feature.mp4?page=replace',
        ),
      );
      assert.equal(snapshot.page, '/video/replace.html');
      const records = await waitForRequests(
        (entries) =>
          entries.some((record) => record.path === '/media/ad.mp4' && record.bytesSent > 0) &&
          entries.some(
            (record) => record.path === '/media/feature.mp4' && record.bytesSent > 0,
          ),
        '替换前后媒体请求',
      );
      assert.equal(records.some((record) => record.path === '/video/landing.html'), false);
      process.stdout.write(
        `  replacedAt=${Math.round(snapshot.pageData.replacedAt)}ms srcHistory=${video.srcHistory.length}\n`,
      );
    });

    await check('页面跳转', async () => {
      await resetAndNavigate('/video/jump.html?auto=700');
      const location = await waitForValue(
        cdp,
        '({ pathname: location.pathname, search: location.search })',
        (value) => Boolean(value) && value.pathname === '/video/landing.html',
        { label: '跳转到落地页', timeoutMs: 15000 },
      );
      assert.equal(location.search, '?from=jump&why=timer');
      const snapshot = await waitForValue(
        cdp,
        SNAPSHOT_EXPRESSION,
        (value) => Boolean(value) && value.loaded && value.pageKind === 'video-landing',
        { label: '落地页加载', timeoutMs: 10000 },
      );
      assert.equal(snapshot.pageData.marker, 'video-landing');
      assert.equal(snapshot.pageData.from, 'jump');
      assert.equal(snapshot.pageData.why, 'timer');
      const records = await waitForRequests(
        (entries) =>
          entries.some((record) => record.path === '/video/jump.html') &&
          entries.some((record) => record.path === '/video/landing.html') &&
          entries.some(
            (record) => record.path === '/media/landing.mp4' && record.bytesSent > 0,
          ),
        '跳转请求记录',
      );
      const jumpDocument = records.find((record) => record.path === '/video/jump.html');
      const landingDocument = records.find((record) => record.path === '/video/landing.html');
      assert.equal(landingDocument.query, 'from=jump&why=timer');
      assert.ok(landingDocument.startedAt >= jumpDocument.startedAt);
      assert.ok(
        (landingDocument.request.referer ?? '').endsWith('/video/jump.html?auto=700'),
      );
      process.stdout.write(
        `  landing=${location.pathname}${location.search} referer=${landingDocument.request.referer}\n`,
      );
    });

    await check('带宽节流视频', async () => {
      await resetAndNavigate('/video/throttled.html');
      const snapshot = await waitForValue(
        cdp,
        SNAPSHOT_EXPRESSION,
        (value) =>
          Boolean(value) &&
          value.loaded &&
          value.pageData.throttleBytesPerSecond === 32768,
        { label: '节流页面', timeoutMs: 10000 },
      );
      assert.equal(snapshot.pageData.throttleBytesPerSecond, 32768);
      const record = await client.waitForRecord(
        (entry) => entry.path === '/media/ad.mp4' && entry.query.includes('rate=32768'),
        '节流媒体请求完成',
        15000,
      );
      const adBytes = mediaBytes.get('/media/ad.mp4');
      assert.equal(record.throttleBytesPerSecond, 32768);
      assert.ok(record.bytesSent > 0);
      assert.ok(record.bytesSent <= adBytes);
      const floor =
        (Math.max(0, record.bytesSent - 8192) / 32768) * 1000 * 0.6 - 100;
      assert.ok(
        record.durationMs >= floor,
        `durationMs=${record.durationMs} floor=${floor.toFixed(1)} bytesSent=${record.bytesSent}`,
      );
      const latest = await evaluate(cdp, SNAPSHOT_EXPRESSION);
      const eventNames = [...new Set(latest.videos[0].events.map((event) => event.name))];
      process.stdout.write(
        `  bytesSent=${record.bytesSent}/${adBytes} durationMs=${record.durationMs} completed=${record.completed} aborted=${record.aborted} events=${eventNames.join(',')}\n`,
      );
    });

    process.stdout.write(`browser-check 完成: ${checks} 项通过\n`);
  } finally {
    if (chrome) await closeChrome(chrome);
    if (handle) await stopFixtureServerProcess(handle);
    rmSync(STATE_FILE, { force: true });
    if (chromeDir) rmSync(chromeDir, { recursive: true, force: true });
  }
}

try {
  await main();
} catch (error) {
  process.stderr.write(`FAIL ${error.stack ?? error}\n`);
  process.exitCode = 1;
}
