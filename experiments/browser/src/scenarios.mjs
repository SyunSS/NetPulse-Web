import { rm } from 'node:fs/promises';
import path from 'node:path';
import { CdpConnection } from './cdp.mjs';
import {
  createProfileDir,
  launchChrome,
  processesForProfile,
  readSingletonState,
  removeProfileDir,
  signalGroup,
  signalProcess,
  sleep,
  spawnChromeWithoutWait,
  waitForNoProcesses,
} from './chrome.mjs';
import { Harness } from './harness.mjs';

function recorder() {
  const checks = [];
  const details = {};
  return {
    checks,
    details,
    check(name, ok, detail = null) {
      checks.push({ name, ok: Boolean(ok), detail });
      return Boolean(ok);
    },
  };
}

function withTimeout(promise, ms, label) {
  let timer;
  return Promise.race([
    promise.finally(() => clearTimeout(timer)),
    new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(`timeout after ${ms}ms: ${label}`)), ms);
    }),
  ]);
}

async function tryEvaluate(harness, sessionId, expression, timeoutMs = 2000) {
  try {
    const value = await withTimeout(harness.evaluate(sessionId, expression), timeoutMs, 'Runtime.evaluate');
    return { ok: true, value };
  } catch (error) {
    return { ok: false, error: String(error.message ?? error) };
  }
}

async function pollUntil(fn, timeoutMs = 5000, intervalMs = 100) {
  const deadline = Date.now() + timeoutMs;
  let last;
  while (Date.now() < deadline) {
    last = await fn();
    if (last) return last;
    await sleep(intervalMs);
  }
  return last;
}

async function closeTargetAndWait(harness, targetId, from) {
  const startedAt = Date.now();
  const result = await harness.cdp.send('Target.closeTarget', { targetId });
  const destroyed = await harness.waitForEvent(
    (event) => event.method === 'Target.targetDestroyed' && event.params.targetId === targetId,
    { from, timeoutMs: 5000, label: `Target.targetDestroyed ${targetId}` },
  );
  return { result, destroyed, durationMs: Date.now() - startedAt };
}

function processType(row) {
  const tokens = row.args.flatMap((arg) => arg.split(/\s+/));
  return tokens.find((token) => token.startsWith('--type=')) ?? 'browser';
}

function contextList(harness) {
  return harness.cdp.send('Target.getBrowserContexts').then((result) => result.browserContextIds);
}

function targetIdsFrom(harness) {
  return harness.cdp.send('Target.getTargets').then((result) => result.targetInfos.map((info) => info.targetId));
}

export async function runReuseScenario({ executable, fixture, log }) {
  const { checks, details, check } = recorder();
  const probeTag = `probe-${Date.now()}`;
  const profileDir = await createProfileDir('netpulse-reuse-');
  const chrome = await launchChrome({ profileDir, executable });
  const cdp = await CdpConnection.connect(chrome.wsUrl);
  const harness = new Harness(cdp, { probeTag });
  await harness.init();
  const browserVersion = await cdp.send('Browser.getVersion');
  details.browser = { pid: chrome.pid, product: browserVersion.product, userAgent: browserVersion.userAgent, wsUrl: chrome.wsUrl.replace(/\/devtools\/browser\/.*/, '/devtools/browser/<id>') };
  details.initialProcesses = processesForProfile(profileDir).map((row) => ({ pid: row.pid, ppid: row.ppid, type: processType(row) }));
  check('一个 profile 仅一个主浏览器进程', details.initialProcesses.filter((row) => row.type === 'browser').length === 1, details.initialProcesses);

  const contextA = (await cdp.send('Target.createBrowserContext', { disposeOnDetach: false })).browserContextId;
  const contextB = (await cdp.send('Target.createBrowserContext', { disposeOnDetach: false })).browserContextId;
  details.contexts = { A: contextA, B: contextB };

  const pageA1 = await harness.createPage(contextA);
  const pageA1Info = (await cdp.send('Target.getTargetInfo', { targetId: pageA1.targetId })).targetInfo;
  check('页面 target 绑定到指定 BrowserContext', pageA1Info.browserContextId === contextA, pageA1Info.browserContextId);

  const eventMark = harness.mark();
  await harness.navigateAndWait(pageA1.sessionId, fixture.urlFor('127.0.0.1', '/basic'));
  log('stage: basic nav');
  const injectedValue = await harness.evaluate(pageA1.sessionId, 'document.documentElement.dataset.npProbe');
  check('首导航前注入脚本在页面脚本执行前生效', injectedValue === probeTag, injectedValue);
  const pageTitle = await harness.evaluate(pageA1.sessionId, 'document.title');
  check('页面导航并完成 load', pageTitle === 'basic', pageTitle);

  await harness.waitForEvent(
    (event) => event.method === 'Runtime.consoleAPICalled' && event.params.args?.some((arg) => arg.value === 'np-console'),
    { from: eventMark, timeoutMs: 5000, label: 'Runtime.consoleAPICalled' },
  );
  await harness.waitForEvent(
    (event) => event.method === 'Runtime.exceptionThrown' && event.sessionId === pageA1.sessionId,
    { from: eventMark, timeoutMs: 5000, label: 'Runtime.exceptionThrown' },
  );
  await harness.waitForEvent(
    (event) => event.method === 'Network.requestWillBeSent' && event.params.request?.url?.endsWith('/api/beacon'),
    { from: eventMark, timeoutMs: 5000, label: 'Network.requestWillBeSent /api/beacon' },
  );
  details.pageEvents = harness.methodsForSession(pageA1.sessionId);
  const requiredEvents = [
    'Network.requestWillBeSent',
    'Network.responseReceived',
    'Network.loadingFinished',
    'Runtime.executionContextCreated',
    'Runtime.consoleAPICalled',
    'Runtime.exceptionThrown',
    'Page.frameNavigated',
    'Page.domContentEventFired',
    'Page.loadEventFired',
  ];
  check(
    '主页面收到 Network/Runtime/Page 事件',
    requiredEvents.every((method) => (details.pageEvents[method] ?? 0) > 0),
    requiredEvents.map((method) => [method, details.pageEvents[method] ?? 0]),
  );

  const performanceMark = harness.mark();
  await harness.evaluate(pageA1.sessionId, "console.timeStamp('netpulse-metrics')");
  await sleep(500);
  const performanceEvents = harness.events.slice(performanceMark).filter((event) => event.method === 'Performance.metrics');
  const performanceCommands = await cdp.send('Performance.getMetrics', {}, pageA1.sessionId);
  details.performance = {
    metricsEventCount: performanceEvents.length,
    getMetricsNames: performanceCommands.metrics.map((metric) => metric.name),
    getMetricsSample: Object.fromEntries(performanceCommands.metrics.filter((metric) => ['Timestamp', 'Documents', 'Frames', 'Nodes', 'JSHeapUsedSize'].includes(metric.name)).map((metric) => [metric.name, metric.value])),
  };
  check('Performance.getMetrics 返回指标', performanceCommands.metrics.length > 0, performanceCommands.metrics.length);
  details.performance.metricsEventObserved = performanceEvents.length > 0;
  details.performance.metricsEventNote = performanceEvents.length > 0 ? 'events delivered' : 'Chrome 131 headless did not emit Performance.metrics; Performance.getMetrics returned per-page metrics';

  log('stage: performance');
  await harness.evaluate(pageA1.sessionId, "localStorage.setItem('npScope', 'A'); document.cookie = 'npScope=A; path=/'; 'ok'");
  const pageA2 = await harness.createPage(contextA);
  await harness.navigateAndWait(pageA2.sessionId, fixture.urlFor('127.0.0.1', '/plain'));
  const pageB = await harness.createPage(contextB);
  await harness.navigateAndWait(pageB.sessionId, fixture.urlFor('127.0.0.1', '/plain'));
  const readScope = (sessionId) =>
    harness.evaluate(sessionId, "({ localStorage: localStorage.getItem('npScope'), cookie: document.cookie })");
  const withinContext = await readScope(pageA2.sessionId);
  const crossContext = await readScope(pageB.sessionId);
  check('同一 BrowserContext 的页面共享 localStorage 与 cookie', withinContext.localStorage === 'A' && withinContext.cookie.includes('npScope=A'), withinContext);
  check('不同 BrowserContext 的页面不共享 localStorage 与 cookie', crossContext.localStorage === null && !crossContext.cookie.includes('npScope=A'), crossContext);
  await harness.evaluate(pageB.sessionId, "localStorage.setItem('npScope', 'B'); document.cookie = 'npScope=B; path=/'; 'ok'");
  const afterWrite = { A: await readScope(pageA2.sessionId), B: await readScope(pageB.sessionId) };
  check('隔离上下文写入互不影响', afterWrite.A.localStorage === 'A' && afterWrite.B.localStorage === 'B', afterWrite);
  details.isolation = { withinContext, crossContext, afterWrite };
  log('stage: isolation');

  const oopifPage = await harness.createPage(contextA);
  const oopifMark = harness.mark();
  await harness.navigateAndWait(oopifPage.sessionId, fixture.urlFor('127.0.0.1', '/host'));
  log('stage: host navigated');
  const outerAttach = await harness.waitForEvent(
    (event) =>
      event.method === 'Target.attachedToTarget' &&
      event.sessionId === oopifPage.sessionId &&
      event.params.targetInfo.type === 'iframe',
    { from: oopifMark, timeoutMs: 8000, label: '外层 OOPIF 自动附加' },
  );
  const outerSessionId = outerAttach.params.sessionId;
  log('stage: outer attached');
  await harness.waitForEvent(
    (event) => event.method === 'Network.requestWillBeSent' && event.sessionId === outerSessionId && event.params.request?.url?.endsWith('/oopif-data.json'),
    { from: oopifMark, timeoutMs: 8000, label: '外层 OOPIF 网络事件' },
  );
  const innerAttach = await harness.waitForEvent(
    (event) =>
      event.method === 'Target.attachedToTarget' &&
      event.sessionId === outerSessionId &&
      event.params.targetInfo.type === 'iframe',
    { from: oopifMark, timeoutMs: 8000, label: '内层 OOPIF 自动附加' },
  );
  const innerSessionId = innerAttach.params.sessionId;
  log('stage: inner attached');
  await harness.waitForEvent(
    (event) => event.method === 'Network.requestWillBeSent' && event.sessionId === innerSessionId && event.params.request?.url?.endsWith('/inner-data.json'),
    { from: oopifMark, timeoutMs: 8000, label: '内层 OOPIF 网络事件' },
  );
  const outerProbe = await pollUntil(async () => {
    const result = await tryEvaluate(harness, outerSessionId, 'document.documentElement.dataset.npProbe');
    return result.ok && result.value === probeTag ? result : null;
  });
  const innerProbe = await pollUntil(async () => {
    const result = await tryEvaluate(harness, innerSessionId, 'document.documentElement.dataset.npProbe');
    return result.ok && result.value === probeTag ? result : null;
  });
  const outerSession = harness.sessions.get(outerSessionId);
  const innerSession = harness.sessions.get(innerSessionId);
  details.oopif = {
    outer: { sessionId: outerSessionId, targetId: outerSession?.targetId, parentSessionId: outerSession?.parentSessionId, url: outerSession?.url, browserContextId: outerSession?.browserContextId, probe: outerProbe?.value, methods: harness.methodsForSession(outerSessionId) },
    inner: { sessionId: innerSessionId, targetId: innerSession?.targetId, parentSessionId: innerSession?.parentSessionId, url: innerSession?.url, browserContextId: innerSession?.browserContextId, probe: innerProbe?.value, methods: harness.methodsForSession(innerSessionId) },
  };
  check('跨站 iframe 自动附加且子 session 可独立调用 CDP', Boolean(outerAttach && outerProbe), details.oopif.outer);
  check('OOPIF 子 session 在恢复执行前完成脚本注入', outerProbe?.value === probeTag, outerProbe?.value);
  check('嵌套 OOPIF 递归自动附加', Boolean(innerAttach && innerProbe), details.oopif.inner);
  check('嵌套 OOPIF 父 session 关系正确', outerSession?.parentSessionId === oopifPage.sessionId && innerSession?.parentSessionId === outerSessionId, { outerParent: outerSession?.parentSessionId, innerParent: innerSession?.parentSessionId });
  check(
    'OOPIF 事件按 sessionId 归属且携带 frame 级数据',
    (details.oopif.outer.methods['Network.requestWillBeSent'] ?? 0) > 0 &&
      (details.oopif.outer.methods['Runtime.executionContextCreated'] ?? 0) > 0 &&
      (details.oopif.inner.methods['Network.requestWillBeSent'] ?? 0) > 0,
    { outer: details.oopif.outer.methods, inner: details.oopif.inner.methods },
  );

  const eventTargets = await cdp.send('Target.getTargets');
  details.targetsDuringRun = eventTargets.targetInfos.map((info) => ({ targetId: info.targetId, type: info.type, url: info.url, browserContextId: info.browserContextId }));
  const iframeTargets = eventTargets.targetInfos.filter((info) => info.type === 'iframe');
  check('Chrome 将 OOPIF 列为独立 iframe target', iframeTargets.length >= 2, iframeTargets.length);

  log('stage: oopif complete');
  const slowPage = await harness.createPage(contextA);
  const slowMark = harness.mark();
  const navigation = harness.navigate(slowPage.sessionId, fixture.urlFor('127.0.0.1', '/slow')).catch(()=>null);
  await harness.waitForEvent(
    (event) => event.method === 'Network.requestWillBeSent' && event.sessionId === slowPage.sessionId && event.params.request?.url?.endsWith('/slow'),
    { from: slowMark, timeoutMs: 5000, label: 'slow 请求开始' },
  );
  const inflight = await pollUntil(()=>fixture.requests.some(req => req.url === '/slow' && !req.aborted),2000,10);
  const slowClose = await closeTargetAndWait(harness, slowPage.targetId, slowMark);
  await withTimeout(navigation,2000,'cancel');
  check('慢请求未完成时执行关闭',inflight && fixture.requests.some(req=>req.url==='/slow' && Date.now()-req.at < 4000));
  await sleep(300);
  details.closeMidNavigation = {
    closeResult: slowClose.result,
    destroyedEvent: Boolean(slowClose.destroyed),
    durationMs: slowClose.durationMs,
    slowRequest: fixture.requests.filter((request) => request.url === '/slow').at(-1),
  };
  check('导航进行中 Target.closeTarget 成功', slowClose.result.success === true, slowClose.result);
  check('关闭 target 后收到 Target.targetDestroyed', Boolean(slowClose.destroyed), slowClose.destroyed?.method);
  check('关闭 target 不等待慢响应', slowClose.durationMs < 2000, slowClose.durationMs);
  log('stage: slow closed');
  const targetsAfterClose = (await cdp.send('Target.getTargets')).targetInfos.map((info) => info.targetId);
  check('关闭后 target 不再出现在 Target.getTargets', !targetsAfterClose.includes(slowPage.targetId), targetsAfterClose.includes(slowPage.targetId));

  const contextsBeforeDispose = await contextList(harness);
  check('两个隔离上下文同时存在', contextsBeforeDispose.includes(contextA) && contextsBeforeDispose.includes(contextB), contextsBeforeDispose);
  const disposeBMark = harness.mark();
  await cdp.send('Target.disposeBrowserContext', { browserContextId: contextB });
  await harness.waitForEvent(
    (event) => event.method === 'Target.targetDestroyed' && event.params.targetId === pageB.targetId,
    { from: disposeBMark, timeoutMs: 5000, label: 'contextB 页面销毁' },
  );
  const pageBAfterDispose = await tryEvaluate(harness, pageB.sessionId, '1 + 1');
  const pageAAfterDispose = await tryEvaluate(harness, pageA2.sessionId, 'localStorage.getItem("npScope")');
  const contextsAfterDisposeB = await contextList(harness);
  details.contextDispose = {
    pageBAfterDispose,
    pageAAfterDispose,
    contextsAfterDisposeB,
  };
  check('disposeBrowserContext 销毁该上下文页面', pageBAfterDispose.ok === false, pageBAfterDispose);
  check('disposeBrowserContext 不影响其他上下文', contextsAfterDisposeB.includes(contextA) && !contextsAfterDisposeB.includes(contextB) && pageAAfterDispose.ok && pageAAfterDispose.value === 'A', { contextsAfterDisposeB, pageAAfterDispose });
  const disposeAMark = harness.mark();
  await cdp.send('Target.disposeBrowserContext', { browserContextId: contextA });
  const remainingTargets = await pollUntil(async () => {
    const ids = await targetIdsFrom(harness);
    return ids.length === 0 ? ids : null;
  }, 5000);
  const contextsAfterDisposeA = await contextList(harness);
  details.contextDispose.remainingTargets = remainingTargets;
  details.contextDispose.contextsAfterDisposeA = contextsAfterDisposeA;
  details.contextDispose.destroyEvents = harness.events.slice(disposeAMark).filter((event) => event.method === 'Target.targetDestroyed').map((event) => event.params.targetId);
  check('disposeBrowserContext 回收全部页面与 iframe target', remainingTargets?.length === 0, remainingTargets);
  const versionAfterDispose = await cdp.send('Browser.getVersion');
  check('回收上下文后浏览器进程仍可复用', versionAfterDispose.product === browserVersion.product, versionAfterDispose.product);

  log('stage: context disposed');
  const crashContext = (await cdp.send('Target.createBrowserContext', { disposeOnDetach: false })).browserContextId;
  const crashPage = await harness.createPage(crashContext);
  await harness.navigateAndWait(crashPage.sessionId, fixture.urlFor('127.0.0.1', '/plain'));
  const crashMark = harness.mark();
  const crashCommand = cdp.send('Page.crash', {}, crashPage.sessionId).catch((error) => ({ error: String(error.message) }));
  const crashed = await harness.waitForEvent(
    (event) => event.method === 'Target.targetCrashed' && event.params.targetId === crashPage.targetId,
    { from: crashMark, timeoutMs: 5000, label: 'Target.targetCrashed' },
  );
  const crashResult = await withTimeout(crashCommand, 1500, 'Page.crash response').catch((error) => ({ timeout: String(error.message) }));
  const afterCrash = await tryEvaluate(harness, crashPage.sessionId, '1 + 1', 1500);
  const crashCloseMark = harness.mark();
  const crashCloseResult = await cdp.send('Target.closeTarget', { targetId: crashPage.targetId }).catch((error) => ({ error: String(error.message) }));
  const crashDestroyed = await harness.waitForEvent(
    (event) => event.method === 'Target.targetDestroyed' && event.params.targetId === crashPage.targetId,
    { from: crashCloseMark, timeoutMs: 5000, label: 'crashed target destroy' },
  ).catch((error) => ({ error: String(error.message) }));
  const recoveredPage = await harness.createPage(crashContext);
  await harness.navigateAndWait(recoveredPage.sessionId, fixture.urlFor('127.0.0.1', '/plain'));
  const recoveredTitle = await harness.evaluate(recoveredPage.sessionId, 'document.title');
  log('stage: renderer recovered');
  details.rendererCrash = {
    targetCrashedEvent: Boolean(crashed),
    crashCommandResult: crashResult,
    evaluateAfterCrash: afterCrash,
    closeResult: crashCloseResult,
    destroyedEvent: crashDestroyed?.method ?? crashDestroyed,
    recoveredTitle,
  };
  check('渲染进程崩溃上报 Target.targetCrashed', Boolean(crashed), crashResult);
  check('崩溃 target 可直接关闭并回收', crashCloseResult.success === true && crashDestroyed?.method === 'Target.targetDestroyed', { crashCloseResult, crashDestroyed });
  check('同 BrowserContext 可创建新页面恢复', recoveredTitle === 'plain', recoveredTitle);
  await cdp.send('Target.disposeBrowserContext', { browserContextId: crashContext });
  await pollUntil(async () => ((await targetIdsFrom(harness)).length === 0 ? true : null), 5000);

  details.browserPidAfter = processesForProfile(profileDir).filter((row) => row.pid === chrome.pid).length;
  details.reuse = {
    browserPid: chrome.pid,
    contextsCreated: new Set([...harness.sessions.values()].map(s=>s.browserContextId)).size,
    pagesCreated: harness.sessionsForTargetType('page').length,
    samePidAlive: processesForProfile(profileDir).some((row) => row.pid === chrome.pid),
    finalVersion: (await cdp.send('Browser.getVersion')).product,
  };
  check('全部实验复用同一个浏览器进程', details.reuse.samePidAlive && details.reuse.finalVersion === browserVersion.product, details.reuse);

  log('stage: renderer crash complete');
  log('stage: before browser close');
  const closeMark = harness.mark();
  await cdp.send('Browser.close').catch(() => {});
  const wsClosed = await new Promise((resolve) => {
    if (cdp.closed) return resolve(true);
    const timer = setTimeout(() => resolve(false), 8000);
    cdp.onClose(() => {
      clearTimeout(timer);
      resolve(true);
    });
  });
  const exitResult = await withTimeout(chrome.exit, 8000, 'chrome exit').catch((error) => ({ error: String(error.message) }));
  const singletonAfterGraceful = await readSingletonState(profileDir);
  const processesAfterGraceful = await waitForNoProcesses(profileDir, 5000);
  details.gracefulClose = {
    wsClosed,
    exitResult,
    singleton: singletonAfterGraceful,
    processesRemaining: processesAfterGraceful.map((row) => row.pid),
    stderrTail: chrome.stderr().slice(-1000),
  };
  check('Browser.close 关闭 WebSocket 并退出进程', wsClosed && !exitResult.timedOut && !exitResult.error, exitResult);
  check('优雅关闭后无残留 Chrome 进程', processesAfterGraceful.length === 0, processesAfterGraceful.map((row) => row.pid));
  check('优雅关闭后 profile 锁文件被清除', Object.values(singletonAfterGraceful).every((entry) => !entry.present), singletonAfterGraceful);
  await removeProfileDir(profileDir);
  details.profileRemoved = true;
  details.eventCounts = harness.eventCounts();
  details.automationErrors = harness.automationErrors;

  return { name: 'reuse-isolation-oopif-cleanup', checks, details, events: harness.exportEvents(), probeTag };
}

export async function runProfileExclusivityScenario({ executable, log }) {
  const { checks, details, check } = recorder();
  const profileDir = await createProfileDir('netpulse-profile-');
  const first = await launchChrome({ profileDir, executable });
  const firstCdp = await CdpConnection.connect(first.wsUrl);
  const firstVersion = await firstCdp.send('Browser.getVersion');
  details.first = { pid: first.pid, product: firstVersion.product };
  details.singletonWhileRunning = await readSingletonState(profileDir);

  const second = spawnChromeWithoutWait({ profileDir, executable });
  const secondOutcome = await Promise.race([
    second.exit.then((exit) => ({ exited: true, ...exit })),
    sleep(4000).then(() => ({ exited: false, alive: true, pid: second.pid })),
  ]);
  if (!secondOutcome.exited) {
    signalGroup(second.pid, 'SIGKILL');
    await pollUntil(async () => (processesForProfile(profileDir).some((row) => row.pid === second.pid) ? null : true), 3000);
  }
  const secondStderr = second.stderr().slice(-2000);
  details.secondInstance = { outcome: secondOutcome, stderrTail: secondStderr, stdoutTail: second.stdout().slice(-1000) };

  const firstAfterSecond = await withTimeout(firstCdp.send('Browser.getVersion'), 3000, 'first browser still responsive').catch((error) => ({ error: String(error.message) }));
  details.firstAfterSecond = firstAfterSecond;
  check('第二个 Chrome 无法在同一 profile 上启动独立实例', secondOutcome.exited === true, { outcome: secondOutcome, stderr: secondStderr.slice(-400) });
  check('第二实例启动尝试不影响首个浏览器', firstAfterSecond.product === firstVersion.product, firstAfterSecond.product ?? firstAfterSecond.error);

  await firstCdp.send('Browser.close').catch(() => {});
  await withTimeout(first.exit, 8000, 'first chrome exit').catch(() => {});
  const processesAfterFirst = await waitForNoProcesses(profileDir, 5000);
  const singletonAfterFirst = await readSingletonState(profileDir);
  details.afterFirstExit = { processesRemaining: processesAfterFirst.map((row) => row.pid), singleton: singletonAfterFirst };
  check('首个实例退出后无残留进程', processesAfterFirst.length === 0, processesAfterFirst.map((row) => row.pid));

  await rm(path.join(profileDir, 'DevToolsActivePort'), { force: true });
  const third = await launchChrome({ profileDir, executable });
  const thirdCdp = await CdpConnection.connect(third.wsUrl);
  const thirdVersion = await thirdCdp.send('Browser.getVersion');
  details.third = { pid: third.pid, product: thirdVersion.product };
  check('同一 profile 在旧实例退出后可重新启动', thirdVersion.product === firstVersion.product, thirdVersion.product);
  await thirdCdp.send('Browser.close').catch(() => {});
  await withTimeout(third.exit, 8000, 'third chrome exit').catch(() => {});
  const processesAfterThird = await waitForNoProcesses(profileDir, 5000);
  const singletonAfterThird = await readSingletonState(profileDir);
  details.afterThirdExit = { processesRemaining: processesAfterThird.map((row) => row.pid), singleton: singletonAfterThird };
  check('重新启动后仍可完整清理', processesAfterThird.length === 0, processesAfterThird.map((row) => row.pid));
  await removeProfileDir(profileDir);

  return { name: 'profile-exclusivity', checks, details };
}

export async function runCrashScenario({ executable, fixture, log }) {
  const { checks, details, check } = recorder();
  const profileDir = await createProfileDir('netpulse-crash-');
  const chrome = await launchChrome({ profileDir, executable });
  const cdp = await CdpConnection.connect(chrome.wsUrl);
  const harness = new Harness(cdp, { probeTag: 'crash-probe' });
  await harness.init();
  const context = (await cdp.send('Target.createBrowserContext', { disposeOnDetach: false })).browserContextId;
  const page = await harness.createPage(context);
  await harness.navigateAndWait(page.sessionId, fixture.urlFor('127.0.0.1', '/plain'));
  details.processesBefore = processesForProfile(profileDir).map((row) => ({ pid: row.pid, ppid: row.ppid, type: processType(row) }));

  let wsCloseDetail = null;
  const closePromise = new Promise((resolve) => {
    if (cdp.closed) return resolve(cdp.closeDetail);
    cdp.onClose(resolve);
  });
  signalProcess(chrome.pid, 'SIGKILL');
  const mainExit = await withTimeout(chrome.exit, 5000, 'main exit after SIGKILL').catch((error) => ({ error: String(error.message) }));
  wsCloseDetail = await Promise.race([closePromise, sleep(5000).then(() => null)]);
  let sendError = null;
  try {
    await withTimeout(cdp.send('Browser.getVersion'), 1500, 'send after crash');
  } catch (error) {
    sendError = String(error.message);
  }
  await sleep(2000);
  const orphans = processesForProfile(profileDir);
  let cleanup = { groupKillNeeded: false };
  if (orphans.length > 0) {
    signalGroup(chrome.pid, 'SIGKILL');
    const remaining = await waitForNoProcesses(profileDir, 5000);
    cleanup = { groupKillNeeded: true, remaining: remaining.map((row) => row.pid) };
  }
  const singletonAfterCrash = await readSingletonState(profileDir);
  details.crash = {
    mainExit,
    wsClose: wsCloseDetail,
    sendError,
    orphans: orphans.map((row) => ({ pid: row.pid, ppid: row.ppid, type: processType(row) })),
    cleanup,
    singleton: singletonAfterCrash,
  };
  check('主进程崩溃后 WebSocket 通知关闭', wsCloseDetail !== null, wsCloseDetail);
  check('连接关闭后命令立即失败', sendError !== null, sendError);
  check('主进程崩溃后的子进程处理明确', cleanup.groupKillNeeded ? cleanup.remaining.length === 0 : orphans.length === 0, details.crash.orphans);

  await rm(path.join(profileDir, 'DevToolsActivePort'), { force: true });
  const relaunched = await launchChrome({ profileDir, executable });
  const relaunchCdp = await CdpConnection.connect(relaunched.wsUrl);
  const relaunchVersion = await relaunchCdp.send('Browser.getVersion');
  details.relaunch = { pid: relaunched.pid, product: relaunchVersion.product, singleton: await readSingletonState(profileDir) };
  check('崩溃后同一 profile 可重新启动', Boolean(relaunchVersion.product), relaunchVersion.product);
  await relaunchCdp.send('Browser.close').catch(() => {});
  await withTimeout(relaunched.exit, 8000, 'relaunched exit').catch(() => {});
  const processesAfterRelaunch = await waitForNoProcesses(profileDir, 5000);
  const singletonAfterRelaunch = await readSingletonState(profileDir);
  details.relaunchCleanup = { processesRemaining: processesAfterRelaunch.map((row) => row.pid), singleton: singletonAfterRelaunch };
  check('崩溃恢复后关闭可完整回收', processesAfterRelaunch.length === 0, processesAfterRelaunch.map((row) => row.pid));
  await removeProfileDir(profileDir);

  return { name: 'browser-crash-recovery', checks, details };
}
