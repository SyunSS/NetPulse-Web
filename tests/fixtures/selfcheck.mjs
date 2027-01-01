import assert from 'node:assert/strict';
import { existsSync, readFileSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { createControlClient } from './fixture-control.mjs';
import {
  startFixtureServerProcess,
  stopFixtureServerProcess,
} from './fixture-process.mjs';

const FIXTURE_DIR = dirname(fileURLToPath(import.meta.url));
const GENERATED_DIR = join(FIXTURE_DIR, '.generated');
const STATE_FILE = join(GENERATED_DIR, `selfcheck-state-${process.pid}.json`);

const sleep = (milliseconds) => new Promise((resolvePromise) => setTimeout(resolvePromise, milliseconds));

let handle;
let baseUrl;
let manifest;
let checks = 0;
let control;
let reset;
let requestLog;
let waitForRecord;

async function check(name, run) {
  await run();
  checks += 1;
  process.stdout.write(`PASS ${name}\n`);
}

async function readText(path, expectedStatus = 200) {
  const response = await fetch(`${baseUrl}${path}`);
  const text = await response.text();
  assert.equal(response.status, expectedStatus);
  return { response, text };
}

async function readMedia(path, headers = {}) {
  const response = await fetch(`${baseUrl}${path}`, { headers });
  const buffer = Buffer.from(await response.arrayBuffer());
  return { response, buffer };
}

async function main() {
  handle = await startFixtureServerProcess({ stateFile: STATE_FILE });
  baseUrl = handle.url;
  const client = createControlClient(baseUrl);
  control = client.control;
  reset = client.reset;
  requestLog = client.requests;
  waitForRecord = client.waitForRecord;

  await check('启动参数与状态文件', async () => {
    assert.ok(baseUrl.startsWith('http://127.0.0.1:'));
    assert.ok(existsSync(STATE_FILE));
    const state = JSON.parse(readFileSync(STATE_FILE, 'utf8'));
    assert.equal(state.pid, handle.pid);
    assert.equal(`http://127.0.0.1:${state.port}`, baseUrl);
    const health = await control('/__control/health');
    assert.equal(health.status, 200);
    assert.equal(health.value.ok, true);
    assert.equal(health.value.url, baseUrl);
    const media = await control('/__control/media');
    assert.equal(media.status, 200);
    manifest = media.value;
    assert.equal(manifest.clips.length, 4);
    for (const clip of manifest.clips) {
      assert.ok(clip.bytes > 0);
      assert.ok(clip.durationSeconds > 0);
      assert.equal(clip.path, `/media/${clip.file}`);
    }
  });

  await check('页面与静态资源记录实际字节', async () => {
    await reset();
    const page = await readText('/site/standard.html');
    assert.ok(page.text.includes('data-page="standard"'));
    const pageId = page.response.headers.get('x-fixture-request-id');
    assert.match(pageId, /^r-\d{6}$/);
    const css = await readText('/assets/base.css');
    const cssId = css.response.headers.get('x-fixture-request-id');
    const script = await readText('/assets/app.js');
    const scriptId = script.response.headers.get('x-fixture-request-id');
    const logo = await readMedia('/assets/logo.png');
    assert.equal(logo.buffer.subarray(1, 4).toString('ascii'), 'PNG');

    const log = await requestLog();
    assert.equal(log.length, 4);
    assert.equal(new Set(log.map((record) => record.id)).size, 4);
    assert.deepEqual(
      log.map((record) => record.sequence),
      [...log.map((record) => record.sequence)].sort((left, right) => left - right),
    );
    const pageRecord = log.find((record) => record.id === pageId);
    assert.equal(pageRecord.kind, 'document');
    assert.equal(pageRecord.status, 200);
    assert.equal(pageRecord.bytesSent, Buffer.byteLength(page.text));
    assert.equal(pageRecord.contentLength, pageRecord.bytesSent);
    assert.equal(pageRecord.completed, true);
    assert.equal(pageRecord.aborted, false);
    const cssRecord = log.find((record) => record.id === cssId);
    assert.equal(cssRecord.kind, 'style');
    assert.equal(cssRecord.bytesSent, Buffer.byteLength(css.text));
    const scriptRecord = log.find((record) => record.id === scriptId);
    assert.equal(scriptRecord.kind, 'script');
    assert.equal(scriptRecord.bytesSent, Buffer.byteLength(script.text));
    const logoRecord = log.find((record) => record.path === '/assets/logo.png');
    assert.equal(logoRecord.kind, 'image');
    assert.equal(logoRecord.bytesSent, logo.buffer.length);
    assert.equal(logoRecord.contentLength, logo.buffer.length);
  });

  await check('控制请求不进入记录，重置清空记录和配置', async () => {
    await reset();
    const health = await control('/__control/health');
    assert.equal(health.status, 200);
    assert.equal((await requestLog()).length, 0);
    const applied = await control('/__control/config', {
      method: 'POST',
      body: { delayMs: 250, throttleBytesPerSecond: 4096 },
    });
    assert.equal(applied.status, 200);
    assert.equal(applied.value.config.delayMs, 250);
    const startedAt = Date.now();
    const response = await fetch(`${baseUrl}/assets/app.js`);
    await response.text();
    assert.ok(Date.now() - startedAt >= 220);
    const log = await requestLog();
    assert.equal(log.length, 1);
    assert.equal(log[0].delayMs, 250);
    assert.equal(log[0].throttleBytesPerSecond, 4096);
    assert.equal(log[0].completed, true);
    const resetResult = await control('/__control/reset', { method: 'POST', body: {} });
    assert.deepEqual(resetResult.value.config, { delayMs: 0, throttleBytesPerSecond: 0 });
    assert.equal((await requestLog()).length, 0);
  });

  await check('404、500 与重定向链', async () => {
    await reset();
    const missing = await readText('/assets/missing.css', 404);
    assert.equal(missing.response.headers.get('x-fixture-request-id') !== null, true);
    await readText('/assets/error.js', 500);
    const firstHopResponse = await fetch(`${baseUrl}/site/redirect/start`, { redirect: 'manual' });
    assert.equal(firstHopResponse.status, 302);
    assert.equal(firstHopResponse.headers.get('location'), '/site/redirect/step');
    await firstHopResponse.text();
    const secondHopResponse = await fetch(`${baseUrl}/site/redirect/step`, { redirect: 'manual' });
    assert.equal(secondHopResponse.status, 302);
    assert.equal(secondHopResponse.headers.get('location'), '/site/redirect/final.html');
    await secondHopResponse.text();
    const headResponse = await fetch(`${baseUrl}/site/standard.html`, { method: 'HEAD' });
    assert.equal(headResponse.status, 200);
    assert.ok(Number(headResponse.headers.get('content-length')) > 0);
    await headResponse.text();

    const log = await requestLog();
    const missingRecord = log.find((record) => record.path === '/assets/missing.css');
    assert.equal(missingRecord.kind, 'style');
    assert.equal(missingRecord.status, 404);
    const errorRecord = log.find((record) => record.path === '/assets/error.js');
    assert.equal(errorRecord.kind, 'script');
    assert.equal(errorRecord.status, 500);
    const redirects = log.filter((record) => record.path.startsWith('/site/redirect/'));
    assert.deepEqual(redirects.map((record) => record.status), [302, 302]);
    assert.deepEqual(redirects.map((record) => record.redirectTo), [
      '/site/redirect/step',
      '/site/redirect/final.html',
    ]);
    const headRecord = log.find((record) => record.method === 'HEAD');
    assert.equal(headRecord.status, 200);
    assert.equal(headRecord.bytesSent, 0);
    assert.equal(headRecord.completed, true);
    assert.ok(headRecord.contentLength > 0);
  });

  await check('媒体 Range 请求与字节对账', async () => {
    await reset();
    const ad = manifest.clips.find((clip) => clip.id === 'ad');
    const first = await readMedia(ad.path, { range: 'bytes=0-1023' });
    assert.equal(first.response.status, 206);
    assert.equal(first.response.headers.get('content-range'), `bytes 0-1023/${ad.bytes}`);
    assert.equal(first.response.headers.get('accept-ranges'), 'bytes');
    assert.equal(first.buffer.length, 1024);
    const full = await readMedia(ad.path);
    assert.equal(full.response.status, 200);
    assert.equal(full.response.headers.get('content-length'), String(ad.bytes));
    assert.equal(full.buffer.length, ad.bytes);
    const suffix = await readMedia(ad.path, { range: 'bytes=-256' });
    assert.equal(suffix.response.status, 206);
    assert.equal(
      suffix.response.headers.get('content-range'),
      `bytes ${ad.bytes - 256}-${ad.bytes - 1}/${ad.bytes}`,
    );
    assert.equal(suffix.buffer.length, 256);
    const unsatisfiable = await readMedia(ad.path, { range: `bytes=${ad.bytes}-` });
    assert.equal(unsatisfiable.response.status, 416);
    assert.equal(unsatisfiable.response.headers.get('content-range'), `bytes */${ad.bytes}`);

    const completed = await waitForRecord(
      (record) => record.path === ad.path && record.status === 206 && record.bytesSent === 1024,
      'Range 记录完成',
    );
    assert.equal(completed.kind, 'media');
    assert.equal(completed.completed, true);
    assert.equal(completed.aborted, false);
    assert.equal(completed.truncated, false);
    assert.equal(completed.requestedRange, 'bytes=0-1023');
    const fullRecord = await waitForRecord(
      (record) => record.path === ad.path && record.status === 200,
      '完整媒体记录完成',
    );
    assert.equal(fullRecord.bytesSent, ad.bytes);
    assert.equal(fullRecord.contentLength, ad.bytes);
    assert.equal(fullRecord.completed, true);
  });

  await check('带宽节流耗时与服务端记录一致', async () => {
    await reset();
    const ad = manifest.clips.find((clip) => clip.id === 'ad');
    const startedAt = Date.now();
    const throttled = await readMedia(`${ad.path}?rate=32768`, { range: 'bytes=0-32767' });
    const elapsed = Date.now() - startedAt;
    assert.equal(throttled.response.status, 206);
    assert.equal(throttled.buffer.length, 32768);
    assert.ok(elapsed >= 650, `节流读取耗时 ${elapsed}ms 小于 650ms`);
    const record = await waitForRecord(
      (entry) => entry.path === ad.path && entry.throttleBytesPerSecond === 32768,
      '节流记录完成',
    );
    assert.equal(record.bytesSent, 32768);
    assert.equal(record.completed, true);
    assert.ok(record.durationMs >= 650, `记录耗时 ${record.durationMs}ms 小于 650ms`);
  });

  await check('截断响应记录声明长度与实际字节', async () => {
    await reset();
    let fetchFailed = false;
    try {
      const response = await fetch(`${baseUrl}/assets/truncated.bin?length=8192&send=2048`);
      await response.arrayBuffer();
    } catch {
      fetchFailed = true;
    }
    assert.equal(fetchFailed, true);
    const record = await waitForRecord(
      (entry) => entry.path === '/assets/truncated.bin',
      '截断记录完成',
    );
    assert.equal(record.status, 200);
    assert.equal(record.contentLength, 8192);
    assert.equal(record.declaredContentLength, 8192);
    assert.equal(record.bytesSent, 2048);
    assert.equal(record.truncated, true);
    assert.equal(record.completed, false);
    assert.equal(record.aborted, false);
    assert.equal(record.kind, 'other');
  });

  await check('查询参数延迟与非法参数拒绝', async () => {
    await reset();
    const startedAt = Date.now();
    await readText('/assets/app.js?delay=450');
    assert.ok(Date.now() - startedAt >= 400);
    let record = await waitForRecord(
      (entry) => entry.path === '/assets/app.js' && entry.delayMs === 450,
      '延迟记录完成',
    );
    assert.equal(record.completed, true);
    const invalidDelay = await fetch(`${baseUrl}/assets/app.js?delay=abc`);
    assert.equal(invalidDelay.status, 400);
    await invalidDelay.text();
    const invalidRate = await fetch(`${baseUrl}/media/ad.mp4?rate=512`);
    assert.equal(invalidRate.status, 400);
    await invalidRate.text();
    record = await waitForRecord(
      (entry) => entry.path === '/assets/app.js' && entry.status === 400,
      '非法延迟记录完成',
    );
    assert.equal(record.status, 400);
    const badConfig = await control('/__control/config', {
      method: 'POST',
      body: { delayMs: -1 },
    });
    assert.equal(badConfig.status, 400);
    const unknownConfig = await control('/__control/config', {
      method: 'POST',
      body: { unsupported: true },
    });
    assert.equal(unknownConfig.status, 400);
  });

  await check('过滤、统计与请求编号查询', async () => {
    await reset();
    await readText('/site/standard.html');
    await readText('/assets/base.css');
    await readText('/assets/logo.png');
    const log = await requestLog();
    assert.equal(log.length, 3);
    const byKind = await requestLog('&kind=image');
    assert.equal(byKind.length, 1);
    assert.equal(byKind[0].path, '/assets/logo.png');
    const byPrefix = await requestLog('&pathPrefix=/assets/');
    assert.equal(byPrefix.length, 2);
    const byStatus = await requestLog('&status=404');
    assert.equal(byStatus.length, 0);
    const lastSequence = log[log.length - 1].sequence;
    const since = await requestLog(`&since=${lastSequence - 1}`);
    assert.equal(since.length, 1);
    assert.equal(since[0].sequence, lastSequence);
    const single = await control(`/__control/requests/${log[0].id}`);
    assert.equal(single.status, 200);
    assert.equal(single.value.id, log[0].id);
    const missing = await control('/__control/requests/r-999999');
    assert.equal(missing.status, 404);
    const stats = await control('/__control/stats');
    assert.equal(stats.value.recordedRequests, 3);
    assert.equal(stats.value.activeRequests, 0);
    assert.equal(stats.value.byKind.document.count, 1);
    assert.equal(stats.value.byKind.style.count, 1);
    assert.equal(stats.value.byKind.image.count, 1);
    assert.equal(
      stats.value.bytesSentTotal,
      log.reduce((total, record) => total + record.bytesSent, 0),
    );
  });

  await check('停止服务移除状态文件并关闭端口', async () => {
    await stopFixtureServerProcess(handle);
    handle = null;
    assert.equal(existsSync(STATE_FILE), false);
    await assert.rejects(fetch(`${baseUrl}/site/standard.html`));
  });

  process.stdout.write(`selfcheck 完成: ${checks} 项通过\n`);
}

try {
  await main();
} catch (error) {
  process.stderr.write(`FAIL ${error.stack ?? error}\n`);
  process.exitCode = 1;
} finally {
  if (handle) await stopFixtureServerProcess(handle);
  rmSync(STATE_FILE, { force: true });
}
