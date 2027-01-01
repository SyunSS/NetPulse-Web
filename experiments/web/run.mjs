import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { launchChrome, BrowserHarness } from './browser.mjs';
import { startTestServers } from './server.mjs';
import { collectNavigation, evaluateMainWorld } from './collect.mjs';

const resultsDir = fileURLToPath(new URL('./results/', import.meta.url));
fs.mkdirSync(resultsDir, { recursive: true });

function shortUrl(url) {
  try {
    const parsed = new URL(url);
    return `${parsed.pathname}${parsed.search}`;
  } catch {
    return url;
  }
}

function findRequest(result, predicate) {
  return result.network.requests.find(predicate) || null;
}

function topFrame(result) {
  return result.frames.find((frame) => frame.top) || null;
}

function makeChecks(result) {
  const checks = [];
  const add = (name, passed, detail) => checks.push({ name, passed: Boolean(passed), detail });
  const top = topFrame(result);
  const allTerminal = result.network.requests.every((request) => request.complete || request.failed || request.transportComplete || request.delegated);
  add('settle-not-timeout', !result.settle.timedOut, result.settle.reason);
  add('all-requests-terminal-at-settle', allTerminal, result.network.requests
    .filter((request) => !(request.complete || request.failed || request.transportComplete || request.delegated))
    .map((request) => shortUrl(request.url)));
  add('top-frame-present', Boolean(top), top?.url || null);
  if (top) {
    add('navigation-timing-load', top.navigation?.loadEventEnd > 0, top.navigation?.loadEventEnd);
    add('navigation-timing-dcl', top.navigation?.domContentLoadedEventEnd > 0, top.navigation?.domContentLoadedEventEnd);
    add('navigation-timing-response', top.navigation?.responseStart > 0, top.navigation?.responseStart);
    add('paint-first-paint', top.paints.some((paint) => paint.name === 'first-paint'), top.paints);
    add('paint-fcp', top.paints.some((paint) => paint.name === 'first-contentful-paint'), top.paints);
    add('lcp-candidate', Boolean(top.lcp?.entry), top.lcp?.entry?.startTime ?? null);
    add('passive-snapshot', !top.lcpFinal && top.inputs.length === 0, top.inputs);
    add('cls-value', top.cls.value > 0, top.cls.value);
    add('longtask-observed', top.longtasks.count > 0, top.longtasks.count);
    add('binding-resource-events', (result.probe.bindingTypes['observer:resource'] || 0) > 0, result.probe.bindingTypes['observer:resource'] || 0);
    add('binding-paint-events', (result.probe.bindingTypes['observer:paint'] || 0) > 0, result.probe.bindingTypes['observer:paint'] || 0);
    add('binding-lcp-events', (result.probe.bindingTypes['observer:lcp'] || 0) > 0, result.probe.bindingTypes['observer:lcp'] || 0);
    add('binding-layout-shift-events', (result.probe.bindingTypes['observer:layout-shift'] || 0) > 0, result.probe.bindingTypes['observer:layout-shift'] || 0);
    add('binding-longtask-events', (result.probe.bindingTypes['observer:longtask'] || 0) > 0, result.probe.bindingTypes['observer:longtask'] || 0);
    add('binding-navigation-events', (result.probe.bindingTypes['observer:navigation'] || 0) > 0, result.probe.bindingTypes['observer:navigation'] || 0);
    add('binding-hello', (result.probe.bindingCounts.hello || 0) > 0, result.probe.bindingCounts.hello || 0);
    add('binding-load', (result.probe.bindingCounts.load || 0) > 0, result.probe.bindingCounts.load || 0);
    add('snapshot-no-errors', result.probe.snapshotErrors.length === 0 && !result.harnessErrors.length, result.probe.snapshotErrors);
  }
  return { checks, add };
}

function summarize(result, checks) {
  return {
    url: result.url,
    settle: result.settle,
    counts: result.network.counts,
    checks,
    frameCount: result.frames.length,
    top: (() => {
      const top = topFrame(result);
      if (!top) return null;
      return {
        url: top.url,
        navigation: top.navigation ? {
          responseStart: top.navigation.responseStart,
          domContentLoadedEventEnd: top.navigation.domContentLoadedEventEnd,
          loadEventEnd: top.navigation.loadEventEnd,
          transferSize: top.navigation.transferSize,
          encodedBodySize: top.navigation.encodedBodySize,
          decodedBodySize: top.navigation.decodedBodySize,
          nextHopProtocol: top.navigation.nextHopProtocol
        } : null,
        paints: top.paints,
        lcp: top.lcp,
        lcpFinal: top.lcpFinal,
        cls: { value: top.cls.value, entryCount: top.cls.entryCount },
        longtasks: { count: top.longtasks.count, totalDuration: top.longtasks.totalDuration, maxDuration: top.longtasks.maxDuration },
        inputs: top.inputs,
        resourceCount: top.resources.length
      };
    })(),
    probe: {
      bindingCounts: result.probe.bindingCounts,
      bindingTypes: result.probe.bindingTypes,
      exceptions: result.probe.exceptions.map((exception) => exception.text || exception.exception)
    }
  };
}

const summary = { generatedAt: new Date().toISOString(), scenarios: {}, checks: [] };
const servers = await startTestServers();
summary.origins = servers.origins;
const chrome = await launchChrome({});
const harness = new BrowserHarness(chrome.client);
await harness.openPage();
const localHosts = new Set(['127.0.0.1', 'localhost', 'probe.localhost']);

function recordGlobalLocalOnly(name, result) {
  const foreign = result.network.requests
    .map((request) => {
      try { return new URL(request.url).hostname; } catch { return 'invalid'; }
    })
    .filter((hostname) => !localHosts.has(hostname));
  summary.checks.push({
    scenario: name,
    name: 'requests-only-local-origins',
    passed: foreign.length === 0,
    detail: [...new Set(foreign)]
  });
}

async function runScenario(name, url, options = {}) {
  const result = await collectNavigation(harness, url, { timeoutMs: 15_000, ...options });
  const { checks } = makeChecks(result);
  const baseChecks = ['settle-not-timeout', 'all-requests-terminal-at-settle', 'top-frame-present'];
  const selectedChecks = options.fullChecks ? checks : checks.filter((check) => baseChecks.includes(check.name));
  for (const check of selectedChecks) summary.checks.push({ scenario: name, ...check });
  fs.writeFileSync(path.join(resultsDir, `${name}.json`), JSON.stringify(result, null, 2));
  summary.scenarios[name] = summarize(result, selectedChecks);
  recordGlobalLocalOnly(name, result);
  return result;
}

const basic = await runScenario('basic', `${servers.origins.httpMain}/page/basic`, { fullChecks: true });
{
  const top = topFrame(basic);
  const child = basic.frames.find((frame) => !frame.top) || null;
  summary.checks.push({ scenario: 'basic', name: 'iframe-frame-present', passed: Boolean(child), detail: child?.url });
  summary.checks.push({ scenario: 'basic', name: 'iframe-resources-captured', passed: (child?.resources.length || 0) >= 2, detail: child?.resources.map((resource) => resource.name) });
  const fetch = findRequest(basic, (request) => request.url.includes('/api/data'));
  summary.checks.push({
    scenario: 'basic',
    name: 'unconsumed-fetch-transport-complete',
    passed: fetch?.transportComplete === true && fetch?.complete === false && fetch?.bytes.transfer.status === 'transport-complete',
    detail: fetch ? { transportComplete: fetch.transportComplete, complete: fetch.complete, transfer: fetch.bytes.transfer, decoded: fetch.bytes.decoded, resourceTiming: fetch.resourceTiming } : null
  });
}

const cross = await runScenario('cross-origin', `${servers.origins.httpMain}/page/cross-origin`);
{
  const top = topFrame(cross);
  const child = cross.frames.find((frame) => !frame.top) || null;
  summary.checks.push({
    scenario: 'cross-origin',
    name: 'oopif-child-session',
    passed: Boolean(child && top && child.sessionId !== top.sessionId),
    detail: { topSession: top?.sessionId, childSession: child?.sessionId, childUrl: child?.url }
  });
  summary.checks.push({
    scenario: 'cross-origin',
    name: 'oopif-resources-captured',
    passed: (child?.resources.length || 0) >= 2,
    detail: child?.resources.map((resource) => resource.name)
  });
  const crossImage = findRequest(cross, (request) => request.url.includes('/asset/cross.svg'));
  const taoImage = findRequest(cross, (request) => request.url.includes('/asset/cross-tao.svg'));
  const noCors = findRequest(cross, (request) => request.url.includes('/api/no-cors'));
  const corsFetch = findRequest(cross, (request) => request.url.endsWith('/api/cors?case=cross-fetch'));
  summary.checks.push({
    scenario: 'cross-origin',
    name: 'cross-origin-rt-restricted-without-tao',
    passed: crossImage?.resourceTiming?.detailAllowed === false,
    detail: crossImage?.resourceTiming
  });
  summary.checks.push({
    scenario: 'cross-origin',
    name: 'cross-origin-rt-allowed-with-tao',
    passed: taoImage?.resourceTiming?.detailAllowed === true,
    detail: taoImage?.resourceTiming
  });
  summary.checks.push({
    scenario: 'cross-origin',
    name: 'cors-failure-reported',
    passed: noCors?.failed === true,
    detail: noCors ? { failed: noCors.failed, errorText: noCors.errorText, blockedReason: noCors.blockedReason, status: noCors.status } : null
  });
  summary.checks.push({
    scenario: 'cross-origin',
    name: 'cors-success-reported',
    passed: corsFetch?.complete === true && corsFetch?.status === 200,
    detail: corsFetch ? { status: corsFetch.status, complete: corsFetch.complete } : null
  });
}

const fail = await runScenario('fail', `${servers.origins.httpMain}/page/fail`);
{
  const missing = findRequest(fail, (request) => request.url.includes('/asset/missing.js'));
  const reset = findRequest(fail, (request) => request.url.includes('/asset/reset.js'));
  const syntax = findRequest(fail, (request) => request.url.includes('/asset/syntax-error.js'));
  const naive = await evaluateMainWorld(harness,
    "JSON.stringify({probe: typeof globalThis.__netpulseProbe, binding: typeof globalThis.__netpulseProbeEmit, nav: performance.getEntriesByType('navigation').length, marker: 'main-world'})");
  const mainWorldTypes = await evaluateMainWorld(harness,
    "'probe=' + typeof globalThis.__netpulseProbe + ',binding=' + typeof globalThis.__netpulseProbeEmit + ',nav=' + performance.getEntriesByType('navigation').length + ',res=' + performance.getEntriesByType('resource').length");
  summary.scenarios.fail.mainWorldProbe = { jsonStringifyResult: naive, primitiveResult: mainWorldTypes };
  summary.checks.push({
    scenario: 'fail',
    name: 'http-404-script-loading-failed',
    passed: missing?.status === 404 && missing?.failed === true && missing?.canceled === true && missing?.errorText === 'net::ERR_ABORTED',
    detail: missing ? { status: missing.status, complete: missing.complete, failed: missing.failed, canceled: missing.canceled, errorText: missing.errorText, transfer: missing.bytes.transfer, decoded: missing.bytes.decoded } : null
  });
  summary.checks.push({
    scenario: 'fail',
    name: 'http-404-body-not-reportable',
    passed: missing?.bytes.transfer.status === 'unavailable' && missing?.bytes.decoded.status === 'unavailable',
    detail: missing?.checks ? { headersBytes: missing.checks.responseEncodedDataLength, dataEvents: missing.checks.dataEvents } : null
  });
  summary.checks.push({
    scenario: 'fail',
    name: 'connection-reset-resource-failed',
    passed: reset?.failed === true,
    detail: reset ? { errorText: reset.errorText, transfer: reset.bytes.transfer, decoded: reset.bytes.decoded } : null
  });
  summary.checks.push({
    scenario: 'fail',
    name: 'syntax-error-resource-transport-ok',
    passed: syntax?.complete === true && syntax?.status === 200,
    detail: syntax ? { status: syntax.status, complete: syntax.complete } : null
  });
  summary.checks.push({
    scenario: 'fail',
    name: 'page-js-exceptions-observed',
    passed: fail.probe.exceptions.some((entry) => (entry.exception || entry.text || '').includes('SyntaxError'))
      && fail.probe.exceptions.some((entry) => (entry.exception || entry.text || '').includes('inline boom')),
    detail: fail.probe.exceptions.map((entry) => entry.exception || entry.text)
  });
  summary.checks.push({
    scenario: 'fail',
    name: 'main-world-json-stringify-hijacked',
    passed: naive.value === '{"tampered":true}',
    detail: naive
  });
  summary.checks.push({
    scenario: 'fail',
    name: 'probe-isolation-from-main-world',
    passed: (() => {
      const probe = fail.probe;
      return (probe.bindingCounts.observer || 0) > 0
        && (topFrame(fail)?.resources.length || 0) > 0
        && (topFrame(fail)?.navigation?.loadEventEnd || 0) > 0;
    })(),
    detail: { bindings: fail.probe.bindingCounts, topResources: topFrame(fail)?.resources.length, topLoad: topFrame(fail)?.navigation?.loadEventEnd }
  });
  summary.checks.push({
    scenario: 'fail',
    name: 'main-world-cannot-see-probe',
    passed: mainWorldTypes.value === 'probe=undefined,binding=undefined,nav=0,res=0',
    detail: mainWorldTypes
  });
}

const bytes = await runScenario('bytes', `${servers.origins.httpMain}/page/bytes`);
{
  const plain = findRequest(bytes, (request) => request.url.includes('case=fetch-plain'));
  const gzip = findRequest(bytes, (request) => request.url.includes('case=fetch-gzip'));
  summary.checks.push({
    scenario: 'bytes',
    name: 'decoded-bytes-4096',
    passed: plain?.bytes.decoded.value === 4096 && gzip?.bytes.decoded.value === 4096,
    detail: { plain: plain?.bytes.decoded, gzip: gzip?.bytes.decoded }
  });
  summary.checks.push({
    scenario: 'bytes',
    name: 'gzip-transfer-smaller-than-decoded',
    passed: gzip?.bytes.transfer.value < gzip?.bytes.decoded.value && plain?.bytes.transfer.value >= plain?.bytes.decoded.value,
    detail: { plain: plain?.bytes.transfer, gzip: gzip?.bytes.transfer, header: gzip?.responseHeaders['content-encoding'] }
  });
  summary.checks.push({
    scenario: 'bytes',
    name: 'gzip-resource-timing-encoded-vs-decoded',
    passed: gzip?.resourceTiming
      && gzip.resourceTiming.encodedBodySize < gzip.resourceTiming.decodedBodySize
      && gzip.resourceTiming.encodedBodySize > 0,
    detail: gzip?.resourceTiming ? {
      detailAllowed: gzip.resourceTiming.detailAllowed,
      transferSize: gzip.resourceTiming.transferSize,
      encodedBodySize: gzip.resourceTiming.encodedBodySize,
      decodedBodySize: gzip.resourceTiming.decodedBodySize
    } : null
  });
}

const slowLong = await runScenario('slowLong', `${servers.origins.httpMain}/page/slow?bytes=24576&kbps=96&delay=200`);
const slowShort = await runScenario('slowShort', `${servers.origins.httpMain}/page/slow?bytes=8192&kbps=512&delay=100`);
{
  for (const [name, result] of [['slowLong', slowLong], ['slowShort', slowShort]]) {
    const request = findRequest(result, (item) => item.url.includes('/asset/slow.bin'));
    const top = topFrame(result);
    summary.checks.push({
      scenario: name,
      name: 'settle-waits-for-resource-end',
      passed: Boolean(request && top
        && result.settle.loadAtMs < request.finishedAtMs
        && result.settle.settledAtMs >= request.finishedAtMs
        && result.settle.settledAtMs - request.finishedAtMs < 100),
      detail: {
        loadEventEnd: top?.navigation.loadEventEnd,
        loadFiredMs: result.settle.loadAtMs,
        requestStartMs: request?.startedAtMs,
        requestFinishMs: request?.finishedAtMs,
        settleMs: result.settle.settledAtMs,
        settleMinusFinishMs: request ? Math.round((result.settle.settledAtMs - request.finishedAtMs) * 100) / 100 : null
      }
    });
    summary.checks.push({
      scenario: name,
      name: 'fetch-resource-terminal',
      passed: request?.complete === true,
      detail: { complete: request?.complete, transfer: request?.bytes.transfer, decoded: request?.bytes.decoded }
    });
  }
  summary.checks.push({
    scenario: 'slow',
    name: 'settle-tracks-real-resource-duration',
    passed: slowLong.settle.settledAtMs > slowShort.settle.settledAtMs,
    detail: { slowLong: slowLong.settle.settledAtMs, slowShort: slowShort.settle.settledAtMs }
  });
}

const cacheUrl = `${servers.origins.httpMain}/page/cache`;
const cacheFirst = await runScenario('cacheFirst', cacheUrl);
const cacheSecond = await runScenario('cacheSecond', cacheUrl);
{
  const assets = ['/asset/cache-style.css', '/asset/cache-app.js', '/asset/cache-image.svg'];
  const first = assets.map((asset) => findRequest(cacheFirst, (request) => request.url.includes(asset)));
  const second = assets.map((asset) => findRequest(cacheSecond, (request) => request.url.includes(asset)));
  summary.checks.push({
    scenario: 'cache',
    name: 'first-navigation-not-cached',
    passed: first.every((request) => request && request.cache.hit === false && request.bytes.transfer.value > 0),
    detail: first.map((request) => request ? { url: shortUrl(request.url), cache: request.cache, transfer: request.bytes.transfer } : null)
  });
  summary.checks.push({
    scenario: 'cache',
    name: 'second-navigation-cache-hit',
    passed: second.every((request) => request && request.cache.hit === true && request.bytes.transfer.value === 0),
    detail: second.map((request) => request ? {
      url: shortUrl(request.url),
      cache: request.cache,
      transfer: request.bytes.transfer,
      decoded: request.bytes.decoded,
      rt: request.resourceTiming ? { detailAllowed: request.resourceTiming.detailAllowed, transferSize: request.resourceTiming.transferSize, decodedBodySize: request.resourceTiming.decodedBodySize, deliveryType: request.resourceTiming.deliveryType } : null
    } : null)
  });
  summary.checks.push({
    scenario: 'cache',
    name: 'cache-decoded-bytes-reportable',
    passed: second.every((request) => request?.bytes.decoded.value > 0),
    detail: second.map((request) => request?.bytes.decoded)
  });
}

const tls = await runScenario('tls', `${servers.origins.httpsMain}/page/tls`);
{
  const document = findRequest(tls, (request) => request.type === 'Document');
  const seq = tls.network.requests.filter((request) => request.url.includes('/api/seq'));
  summary.checks.push({
    scenario: 'tls',
    name: 'new-connection-does-tls',
    passed: document?.connection?.tlsHandshakePerformed === true && document?.protocol === 'http/1.1',
    detail: document ? { connection: document.connection, timing: document.networkTiming } : null
  });
  summary.checks.push({
    scenario: 'tls',
    name: 'sequential-requests-reuse-connection',
    passed: seq.filter((request) => request.connection?.reused === true).length >= 2,
    detail: seq.map((request) => ({
      url: shortUrl(request.url),
      connection: request.connection,
      timing: request.networkTiming,
      rt: request.resourceTiming ? {
        connectStart: request.resourceTiming.connectStart,
        connectEnd: request.resourceTiming.connectEnd,
        secureConnectionStart: request.resourceTiming.secureConnectionStart,
        nextHopProtocol: request.resourceTiming.nextHopProtocol,
        detailAllowed: request.resourceTiming.detailAllowed
      } : null
    }))
  });
}

const dns = await runScenario('dns', `${servers.origins.httpsMain}/page/dns`);
{
  const probes = dns.network.requests.filter((request) => /case=dns-probe-\d/.test(request.url));
  summary.checks.push({
    scenario: 'dns',
    name: 'hostname-fetch-succeeds',
    passed: probes.length >= 2 && probes.every((request) => request.complete === true && request.status === 200),
    detail: probes.map((request) => ({ url: request.url, status: request.status, complete: request.complete, failed: request.failed, errorText: request.errorText }))
  });
  summary.checks.push({
    scenario: 'dns',
    name: 'dns-lookup-then-reuse',
    passed: probes.length >= 2 && probes[0].connection?.dnsLookupPerformed === true
      && probes[1].connection?.dnsLookupPerformed === false
      && probes[1].connection?.reused === true,
    detail: probes.map((request) => ({
      url: request.url,
      connection: request.connection,
      timing: request.networkTiming,
      rt: request.resourceTiming ? {
        domainLookupStart: request.resourceTiming.domainLookupStart,
        domainLookupEnd: request.resourceTiming.domainLookupEnd,
        connectStart: request.resourceTiming.connectStart,
        secureConnectionStart: request.resourceTiming.secureConnectionStart
      } : null
    }))
  });
}

const failedChecks = summary.checks.filter((check) => !check.passed);
console.log(`checks total=${summary.checks.length} failed=${failedChecks.length}`);
for (const check of failedChecks) console.log('FAILED', check.scenario, check.name, JSON.stringify(check.detail));
fs.writeFileSync(path.join(resultsDir, 'summary.json'), JSON.stringify(summary, null, 2));

await chrome.close();
await servers.close();
process.exitCode = failedChecks.length > 0 ? 1 : 0;
