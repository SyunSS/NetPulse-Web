import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function openWebSocket(url) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    ws.addEventListener('open', () => resolve(ws), { once: true });
    ws.addEventListener('error', () => reject(new Error('CDP WebSocket 连接失败')), { once: true });
  });
}

class NetworkRecorder {
  constructor() {
    this.requests = new Map();
  }

  reset() {
    this.requests = new Map();
  }

  ensure(sessionId, requestId, targetId) {
    const key = `${sessionId}|${requestId}`;
    let rec = this.requests.get(key);
    if (!rec) {
      rec = {
        key,
        sessionId,
        targetId: targetId || null,
        requestId,
        initialUrl: null,
        url: null,
        method: null,
        type: null,
        range: null,
        initiatorType: null,
        initiatorStack: [],
        redirects: [],
        response: null,
        status: null,
        mimeType: null,
        responseUrl: null,
        fromDiskCache: false,
        fromServiceWorker: false,
        fromPrefetchCache: false,
        servedFromCache: false,
        protocol: null,
        remoteIPAddress: null,
        dataBytes: 0,
        encodedDataBytes: 0,
        finalEncodedDataLength: null,
        failed: false,
        canceled: false,
        errorText: null,
        blockedReason: null,
        startedAt: null,
        firstByteAt: null,
        responseAt: null,
        finishedAt: null,
        failedAt: null,
        timing: null,
      };
      this.requests.set(key, rec);
    }
    if (targetId && !rec.targetId) rec.targetId = targetId;
    return rec;
  }

  handle(sessionId, method, params, targetId) {
    if (!sessionId || !params) return;
    if (method === 'Network.requestWillBeSent') {
      const rec = this.ensure(sessionId, params.requestId, targetId);
      if (params.redirectResponse) {
        rec.redirects.push({
          url: params.redirectResponse.url || rec.url,
          status: params.redirectResponse.status,
          encodedDataLength: params.redirectResponse.encodedDataLength,
          at: Date.now(),
        });
        rec.dataBytes = 0;
        rec.encodedDataBytes = 0;
        rec.firstByteAt = null;
        rec.response = null;
        rec.status = null;
        rec.mimeType = null;
        rec.responseUrl = null;
        rec.finalEncodedDataLength = null;
        rec.finishedAt = null;
      }
      if (!rec.initialUrl) rec.initialUrl = params.request.url;
      rec.url = params.request.url;
      rec.method = params.request.method;
      rec.type = params.type || rec.type;
      const headers = params.request.headers || {};
      rec.range = headers.Range || headers.range || null;
      rec.initiatorType = params.initiator ? params.initiator.type : null;
      rec.initiatorStack = params.initiator && params.initiator.stack && params.initiator.stack.callFrames
        ? params.initiator.stack.callFrames.slice(0, 4).map((frame) => ({ url: frame.url, functionName: frame.functionName }))
        : [];
      if (!rec.startedAt) rec.startedAt = Date.now();
      return;
    }
    if (method === 'Network.responseReceived') {
      const rec = this.ensure(sessionId, params.requestId, targetId);
      const response = params.response || {};
      rec.response = {
        url: response.url,
        status: response.status,
        statusText: response.statusText,
        mimeType: response.mimeType,
        headers: response.headers,
        encodedDataLength: response.encodedDataLength,
        fromDiskCache: response.fromDiskCache,
        fromServiceWorker: response.fromServiceWorker,
        fromPrefetchCache: response.fromPrefetchCache,
        protocol: response.protocol,
        remoteIPAddress: response.remoteIPAddress,
        timing: response.timing || null,
      };
      rec.status = response.status;
      rec.mimeType = response.mimeType;
      rec.responseUrl = response.url || rec.url;
      rec.fromDiskCache = Boolean(response.fromDiskCache);
      rec.fromServiceWorker = Boolean(response.fromServiceWorker);
      rec.fromPrefetchCache = Boolean(response.fromPrefetchCache);
      rec.protocol = response.protocol || null;
      rec.remoteIPAddress = response.remoteIPAddress || null;
      rec.timing = response.timing || null;
      rec.responseAt = Date.now();
      return;
    }
    if (method === 'Network.dataReceived') {
      const rec = this.requests.get(`${sessionId}|${params.requestId}`);
      if (!rec) return;
      rec.dataBytes += params.dataLength || 0;
      rec.encodedDataBytes += params.encodedDataLength || 0;
      if (rec.firstByteAt === null) rec.firstByteAt = Date.now();
      return;
    }
    if (method === 'Network.loadingFinished') {
      const rec = this.ensure(sessionId, params.requestId, targetId);
      rec.finalEncodedDataLength = params.encodedDataLength;
      rec.finishedAt = Date.now();
      return;
    }
    if (method === 'Network.loadingFailed') {
      const rec = this.ensure(sessionId, params.requestId, targetId);
      rec.failed = true;
      rec.canceled = Boolean(params.canceled);
      rec.errorText = params.errorText || null;
      rec.blockedReason = params.blockedReason || null;
      rec.failedAt = Date.now();
      return;
    }
    if (method === 'Network.requestServedFromCache') {
      const rec = this.ensure(sessionId, params.requestId, targetId);
      rec.servedFromCache = true;
    }
  }

  snapshot() {
    return Array.from(this.requests.values()).map((rec) => ({
      key: rec.key,
      sessionId: rec.sessionId,
      targetId: rec.targetId,
      requestId: rec.requestId,
      initialUrl: rec.initialUrl,
      url: rec.url,
      responseUrl: rec.responseUrl,
      method: rec.method,
      type: rec.type,
      range: rec.range,
      initiatorType: rec.initiatorType,
      initiatorStack: rec.initiatorStack,
      redirects: rec.redirects,
      status: rec.status,
      mimeType: rec.mimeType,
      fromDiskCache: rec.fromDiskCache,
      fromServiceWorker: rec.fromServiceWorker,
      fromPrefetchCache: rec.fromPrefetchCache,
      servedFromCache: rec.servedFromCache,
      protocol: rec.protocol,
      remoteIPAddress: rec.remoteIPAddress,
      dataBytes: rec.dataBytes,
      encodedDataBytes: rec.encodedDataBytes,
      finalEncodedDataLength: rec.finalEncodedDataLength,
      failed: rec.failed,
      canceled: rec.canceled,
      errorText: rec.errorText,
      blockedReason: rec.blockedReason,
      startedAt: rec.startedAt,
      firstByteAt: rec.firstByteAt,
      responseAt: rec.responseAt,
      finishedAt: rec.finishedAt,
      failedAt: rec.failedAt,
      timing: rec.timing,
    }));
  }
}

export class ChromeBrowser {
  constructor({ proc, userDataDir, port, wsUrl, getStderr }) {
    this.proc = proc;
    this.userDataDir = userDataDir;
    this.port = port;
    this.wsUrl = wsUrl;
    this.getStderr = getStderr;
    this.nextId = 0;
    this.pending = new Map();
    this.listeners = new Set();
    this.sessions = new Map();
    this.sessionTargets = new Map();
    this.contexts = new Map();
    this.network = new NetworkRecorder();
    this.cacheDisabled = true;
    this.probeSource = null;
    this.top = null;
    this.errors = [];
    this.version = null;
  }

  static async launch({ executablePath = '/home/fjgt/.local/bin/google-chrome', extraArgs = [] } = {}) {
    const userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'video-probe-'));
    const args = [
      '--headless=new',
      '--no-sandbox',
      '--disable-gpu',
      '--disable-dev-shm-usage',
      '--remote-debugging-port=0',
      `--user-data-dir=${userDataDir}`,
      '--remote-allow-origins=*',
      '--no-first-run',
      '--no-default-browser-check',
      '--mute-audio',
      '--hide-scrollbars',
      '--window-size=1280,720',
      '--autoplay-policy=document-user-activation-required',
      '--disable-background-networking',
      '--disable-component-update',
      '--disable-sync',
      ...extraArgs,
      'about:blank',
    ];
    const proc = spawn(executablePath, args, { stdio: ['ignore', 'ignore', 'pipe'] });
    let stderr = '';
    proc.stderr.on('data', (chunk) => { stderr = (stderr + chunk).slice(-12000); });
    const portFile = path.join(userDataDir, 'DevToolsActivePort');
    const deadline = Date.now() + 20000;
    let port = null;
    let browserPath = null;
    while (Date.now() < deadline) {
      if (fs.existsSync(portFile)) {
        const lines = fs.readFileSync(portFile, 'utf8').trim().split('\n');
        if (lines.length >= 2 && lines[0]) {
          port = Number(lines[0]);
          browserPath = lines[1].trim();
          break;
        }
      }
      if (proc.exitCode !== null) throw new Error(`Chrome 提前退出: ${stderr}`);
      await sleep(100);
    }
    if (!port) {
      proc.kill('SIGKILL');
      throw new Error(`DevToolsActivePort 超时: ${stderr}`);
    }
    const browser = new ChromeBrowser({
      proc,
      userDataDir,
      port,
      wsUrl: `ws://127.0.0.1:${port}${browserPath}`,
      getStderr: () => stderr,
    });
    await browser.connect();
    return browser;
  }

  async connect() {
    this.ws = await openWebSocket(this.wsUrl);
    this.ws.addEventListener('message', (event) => {
      const raw = typeof event.data === 'string' ? event.data : Buffer.from(event.data).toString('utf8');
      let message;
      try { message = JSON.parse(raw); } catch (error) { return; }
      if (message.id) {
        const pending = this.pending.get(message.id);
        if (!pending) return;
        this.pending.delete(message.id);
        clearTimeout(pending.timer);
        if (message.error) pending.reject(new Error(`${pending.method}: ${message.error.message} (${message.error.code})`));
        else pending.resolve(message.result || {});
        return;
      }
      this.handleEvent(message.method, message.params || {}, message.sessionId || null);
    });
    this.ws.addEventListener('close', () => {
      for (const pending of this.pending.values()) {
        clearTimeout(pending.timer);
        pending.reject(new Error('CDP 连接已关闭'));
      }
      this.pending.clear();
    });
    const version = await this.send('Browser.getVersion');
    this.version = version;
  }

  send(method, params = {}, sessionId) {
    return new Promise((resolve, reject) => {
      const id = ++this.nextId;
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`CDP 命令超时: ${method}`));
      }, 30000);
      this.pending.set(id, { resolve, reject, method, timer });
      const message = { id, method, params };
      if (sessionId) message.sessionId = sessionId;
      try {
        this.ws.send(JSON.stringify(message));
      } catch (error) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(error);
      }
    });
  }

  handleEvent(method, params, sessionId) {
    if (method === 'Target.attachedToTarget') {
      this.onAttached(params).catch((error) => this.errors.push(String(error)));
      return;
    }
    if (method === 'Target.detachedFromTarget') {
      if (params.sessionId) {
        this.sessions.delete(params.sessionId);
        this.sessionTargets.delete(params.sessionId);
        this.contexts.delete(params.sessionId);
      }
      return;
    }
    if (sessionId && method === 'Runtime.executionContextCreated') {
      const store = this.contexts.get(sessionId);
      if (store) store.set(params.context.id, params.context);
      return;
    }
    if (sessionId && method === 'Runtime.executionContextDestroyed') {
      const store = this.contexts.get(sessionId);
      if (store) store.delete(params.executionContextId);
      return;
    }
    if (sessionId && method === 'Runtime.executionContextsCleared') {
      const store = this.contexts.get(sessionId);
      if (store) store.clear();
      return;
    }
    if (method.startsWith('Network.')) {
      this.network.handle(sessionId, method, params, this.sessionTargets.get(sessionId));
      return;
    }
    for (const listener of this.listeners) {
      try { listener(method, params, sessionId); } catch (error) { /* 监听器错误不影响采集 */ }
    }
  }

  async onAttached(params) {
    const { sessionId, targetInfo, waitingForDebugger } = params;
    if (!sessionId || !targetInfo) return;
    if (targetInfo.type !== 'iframe' && targetInfo.type !== 'page') return;
    if (this.sessions.has(sessionId)) return;
    await this.enableSession(sessionId, targetInfo);
    if (waitingForDebugger) {
      await this.send('Runtime.runIfWaitingForDebugger', {}, sessionId).catch((error) => {
        this.errors.push(`runIfWaitingForDebugger: ${error.message}`);
      });
    }
  }

  async enableSession(sessionId, targetInfo) {
    this.sessions.set(sessionId, {
      targetId: targetInfo.targetId,
      type: targetInfo.type,
      url: targetInfo.url || null,
    });
    this.sessionTargets.set(sessionId, targetInfo.targetId);
    this.contexts.set(sessionId, new Map());
    await this.send('Page.enable', {}, sessionId).catch(() => {});
    await this.send('Runtime.enable', {}, sessionId).catch(() => {});
    await this.send('Network.enable', {
      maxTotalBufferSize: 100 * 1024 * 1024,
      maxResourceBufferSize: 16 * 1024 * 1024,
      maxPostDataSize: 1024 * 1024,
    }, sessionId).catch(() => {});
    await this.send('Network.setCacheDisabled', { cacheDisabled: this.cacheDisabled }, sessionId).catch(() => {});
    if (this.probeSource) {
      await this.send('Page.addScriptToEvaluateOnNewDocument', { source: this.probeSource }, sessionId).catch((error) => {
        this.errors.push(`addScript(${targetInfo.type}): ${error.message}`);
      });
    }
    await this.send('Target.setAutoAttach', {
      autoAttach: true,
      waitForDebuggerOnStart: true,
      flatten: true,
    }, sessionId).catch(() => {});
  }

  setProbeSource(source) {
    this.probeSource = source;
  }

  async createPage() {
    const { targetId } = await this.send('Target.createTarget', { url: 'about:blank' });
    const { sessionId } = await this.send('Target.attachToTarget', { targetId, flatten: true });
    await this.enableSession(sessionId, { targetId, type: 'page', url: 'about:blank' });
    this.top = { targetId, sessionId };
    return this.top;
  }

  async setCacheEnabled(enabled) {
    this.cacheDisabled = !enabled;
    for (const sessionId of this.sessions.keys()) {
      await this.send('Network.setCacheDisabled', { cacheDisabled: this.cacheDisabled }, sessionId).catch(() => {});
    }
  }

  resetNetwork() {
    this.network.reset();
  }

  networkSnapshot() {
    return this.network.snapshot();
  }

  async evaluate(expression, { sessionId = this.top.sessionId, awaitPromise = true } = {}) {
    const result = await this.send('Runtime.evaluate', {
      expression,
      returnByValue: true,
      awaitPromise,
    }, sessionId);
    if (result.exceptionDetails) {
      const detail = result.exceptionDetails.exception && result.exceptionDetails.exception.description
        ? result.exceptionDetails.exception.description
        : result.exceptionDetails.text;
      throw new Error(`页面脚本异常: ${detail}`);
    }
    return result.result ? result.result.value : undefined;
  }

  async navigate(url, { sessionId = this.top.sessionId } = {}) {
    const result = await this.send('Page.navigate', { url }, sessionId);
    if (result.errorText) throw new Error(`导航失败: ${result.errorText}`);
    return result.frameId;
  }

  async waitForDocument(fragment, { sessionId = this.top.sessionId, timeoutMs = 15000 } = {}) {
    const start = Date.now();
    let last = null;
    while (Date.now() - start < timeoutMs) {
      try {
        last = await this.evaluate('({ href: location.href, readyState: document.readyState, hasProbe: Boolean(window.__videoProbe) })', { sessionId });
        if (last.href.includes(fragment) && last.readyState !== 'loading' && last.hasProbe) return last;
      } catch (error) {
        last = { error: error.message };
      }
      await sleep(50);
    }
    throw new Error(`文档加载超时: ${fragment} ${JSON.stringify(last)}`);
  }

  async clickAt(x, y, { sessionId = this.top.sessionId } = {}) {
    await this.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y }, sessionId);
    await this.send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1 }, sessionId);
    await this.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', buttons: 0, clickCount: 1 }, sessionId);
  }

  async collectProbeReports() {
    const output = [];
    for (const [sessionId, meta] of this.sessions) {
      const store = this.contexts.get(sessionId);
      if (!store) continue;
      for (const context of store.values()) {
        if (!context.auxData || !context.auxData.isDefault || context.auxData.type !== 'default') continue;
        try {
          const result = await this.send('Runtime.evaluate', {
            expression: 'window.__videoProbe && window.__videoProbe.report ? window.__videoProbe.report() : null',
            contextId: context.id,
            returnByValue: true,
            awaitPromise: false,
          }, sessionId);
          const report = result.result ? result.result.value : null;
          if (report) {
            output.push({
              sessionId,
              targetId: meta.targetId,
              frameId: context.auxData.frameId || null,
              report,
            });
          }
        } catch (error) {
          // 上下文销毁或导航中，跳过
        }
      }
    }
    return output;
  }

  async close() {
    try { await this.send('Browser.close'); } catch (error) { /* 忽略 */ }
    try { this.ws.close(); } catch (error) { /* 忽略 */ }
    const proc = this.proc;
    if (proc.exitCode === null) {
      proc.kill('SIGTERM');
      const deadline = Date.now() + 3000;
      while (proc.exitCode === null && Date.now() < deadline) await sleep(50);
      if (proc.exitCode === null) proc.kill('SIGKILL');
    }
    try { fs.rmSync(this.userDataDir, { recursive: true, force: true }); } catch (error) { /* 忽略 */ }
  }
}

export { sleep };
