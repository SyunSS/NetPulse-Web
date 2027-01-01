import { performance } from 'node:perf_hooks';

const BINDING_NAME = '__netpulseProbeEmit';
const RESPONSE_HEADERS_OF_INTEREST = [
  'timing-allow-origin',
  'cache-control',
  'content-encoding',
  'content-length',
  'content-type',
  'etag',
  'last-modified',
  'vary',
  'access-control-allow-origin',
  'server'
];

function now() {
  return performance.now();
}

function pickHeaders(headers) {
  const out = {};
  if (!headers) return out;
  for (const [key, value] of Object.entries(headers)) {
    const lower = key.toLowerCase();
    if (RESPONSE_HEADERS_OF_INTEREST.includes(lower)) out[lower] = value;
  }
  return out;
}

function originOf(url) {
  try {
    return new URL(url).origin;
  } catch {
    return 'null';
  }
}

function allowsTiming(headers, frameOrigin) {
  const raw = headers?.['timing-allow-origin'];
  if (!raw) return false;
  if (raw.trim() === '*') return true;
  return raw.split(',').some((part) => part.trim().toLowerCase() === String(frameOrigin).toLowerCase());
}

class Collector {
  constructor(harness, options = {}) {
    this.harness = harness;
    this.options = options;
    this.startedAt = now();
    this.sessions = new Map();
    this.delegatedFrames = new Map();
    for (const [sessionId, session] of harness.sessions) {
      this.sessions.set(sessionId, session.targetInfo);
    }
    this.requests = new Map();
    this.requestOrder = [];
    this.inflight = new Set();
    this.bindingCounts = Object.create(null);
    this.bindingTypes = Object.create(null);
    this.bindingSamples = [];
    this.exceptions = [];
    this.frameNavigations = [];
    this.mainLoadAt = null;
    this.domContentLoadedAt = null;
    this.settledInfo = null;
    this.settleCheck = null;
    this.contextIds = new Set();
    this.generation = 0;
    this.mainFrameId = null;
    this.timeoutMs = options.timeoutMs ?? 30_000;
    this.timeout = setTimeout(() => this.settle('timeout'), this.timeoutMs);
    this.settlePromise = new Promise((resolve) => {
      this.resolveSettle = resolve;
    });
  }

  noteSession(sessionId, targetInfo) {
    this.sessions.set(sessionId, targetInfo);
    if (targetInfo.type !== 'iframe' || !targetInfo.targetId) return;
    this.delegatedFrames.set(targetInfo.targetId, sessionId);
    for (const record of this.requests.values()) {
      if (record.sessionId === sessionId) continue;
      if (record.type !== 'Document' || record.frameId !== targetInfo.targetId) continue;
      if (record.complete || record.failed || record.transportComplete) continue;
      record.delegated = true;
      record.delegatedTo = sessionId;
      record.delegatedAt = this.elapsed();
      this.inflight.delete(record.key);
    }
    this.checkSettled();
  }

  isTerminal(record) {
    return record.complete || record.failed || record.transportComplete || record.delegated;
  }

  elapsed() {
    return now() - this.startedAt;
  }

  handleEvent(event) {
    const at = this.elapsed();
    switch (event.method) {
      case 'Network.requestWillBeSent':
        this.onRequest(event.params, event.sessionId, at);
        break;
      case 'Network.requestWillBeSentExtraInfo':
        this.onRequestExtra(event.params, event.sessionId);
        break;
      case 'Network.responseReceived':
        this.onResponse(event.params, event.sessionId, at);
        break;
      case 'Network.responseReceivedExtraInfo':
        this.onResponseExtra(event.params, event.sessionId);
        break;
      case 'Network.dataReceived':
        this.onData(event.params, event.sessionId);
        break;
      case 'Network.loadingFinished':
        this.onFinished(event.params, event.sessionId, at);
        break;
      case 'Network.loadingFailed':
        this.onFailed(event.params, event.sessionId, at);
        break;
      case 'Network.requestServedFromCache':
        this.onServedFromCache(event.params, event.sessionId);
        break;
      case 'Runtime.bindingCalled':
        this.onBinding(event.params, event.sessionId, at);
        break;
      case 'Runtime.exceptionThrown':
        this.onException(event.params, event.sessionId, at);
        break;
      case 'Page.frameNavigated':
        if (event.sessionId === this.harness.pageSessionId && !event.params.frame.parentId) {
          this.mainFrameId = event.params.frame.id;
        }
        this.frameNavigations.push({
          at,
          sessionId: event.sessionId,
          frameId: event.params.frame.id,
          parentId: event.params.frame.parentId || null,
          url: event.params.frame.url
        });
        break;
      case 'Page.loadEventFired':
        if (event.sessionId === this.harness.pageSessionId) {
          this.mainLoadAt = at;
          this.checkSettled();
        }
        break;
      case 'Page.domContentEventFired':
        if (event.sessionId === this.harness.pageSessionId) {
          this.domContentLoadedAt = at;
        }
        break;
      default:
        break;
    }
  }

  recordFor(sessionId, requestId) {
    const key = `${sessionId}:${requestId}`;
    let record = this.requests.get(key);
    if (!record) {
      record = {
        key,
        sessionId,
        requestId,
        url: '',
        method: '',
        type: null,
        frameId: null,
        loaderId: null,
        redirects: [],
        startedAt: this.elapsed(),
        wallTimeMs: null,
        startedOrder: this.requestOrder.length,
        dataEvents: 0,
        decodedBytes: 0,
        encodedChunkBytes: 0,
        complete: false,
        transportComplete: false,
        failed: false,
        servedFromCache: false,
        fromDiskCache: false,
        fromPrefetchCache: false,
        fromServiceWorker: false
      };
      this.requests.set(key, record);
      this.requestOrder.push(key);
    }
    return record;
  }

  onRequest(params, sessionId, at) {
    this.generation++;
    const existed = this.requests.has(`${sessionId}:${params.requestId}`);
    const record = this.recordFor(sessionId, params.requestId);
    if (!existed) {
      record.url = params.request.url;
      record.method = params.request.method;
      record.type = params.type || null;
      record.frameId = params.frameId || null;
      record.loaderId = params.loaderId || null;
      record.startedAt = at;
      record.wallTimeMs = typeof params.wallTime === 'number' ? params.wallTime * 1000 : null;
      record.requestTimestamp = params.timestamp ?? null;
      record.initiator = params.initiator?.type || null;
      if (!params.request.url.startsWith('data:')) {
        this.inflight.add(record.key);
      }
      const delegatedChild = this.delegatedFrames.get(record.frameId);
      if (record.type === 'Document' && delegatedChild && delegatedChild !== sessionId) {
        record.delegated = true;
        record.delegatedTo = delegatedChild;
        record.delegatedAt = this.elapsed();
        this.inflight.delete(record.key);
      }
    }
    if (params.redirectResponse) {
      record.redirects.push({
        url: params.redirectResponse.url,
        status: params.redirectResponse.status
      });
      record.url = params.request.url;
      record.wallTimeMs = typeof params.wallTime === 'number' ? params.wallTime * 1000 : record.wallTimeMs;
      record.type = params.type || record.type;
      record.frameId = params.frameId || record.frameId;
      record.redirectAt = at;
    }
  }

  onRequestExtra(params, sessionId) {
    const record = this.requests.get(`${sessionId}:${params.requestId}`);
    if (!record) return;
    record.connectTiming = params.connectTiming || null;
    record.requestExtraHeaders = pickHeaders(params.headers);
    record.associatedCookies = params.associatedCookies?.length ?? 0;
  }

  onResponse(params, sessionId, at) {
    const record = this.recordFor(sessionId, params.requestId);
    const response = params.response;
    record.url = record.url || response.url;
    record.status = response.status;
    record.statusText = response.statusText;
    record.mimeType = response.mimeType;
    record.protocol = response.protocol || null;
    record.connectionId = response.connectionId;
    record.connectionReused = response.connectionReused;
    record.remoteIPAddress = response.remoteIPAddress || null;
    record.remotePort = response.remotePort || null;
    record.fromDiskCache = Boolean(response.fromDiskCache);
    record.fromPrefetchCache = Boolean(response.fromPrefetchCache);
    record.fromServiceWorker = Boolean(response.fromServiceWorker);
    record.responseHeaders = pickHeaders(response.headers);
    record.responseUrl = response.url;
    record.responseTiming = response.timing || null;
    record.responseEncodedDataLength = response.encodedDataLength ?? null;
    record.securityState = response.securityState || null;
    record.responseAt = at;
    record.type = params.type || record.type;
    record.frameId = record.frameId || params.frameId || null;
    this.checkTransportComplete(record);
  }

  onResponseExtra(params, sessionId) {
    const record = this.requests.get(`${sessionId}:${params.requestId}`);
    if (!record) return;
    record.extraStatusCode = params.statusCode;
    record.extraHeaders = pickHeaders(params.headers);
    record.resourceIPAddressSpace = params.resourceIPAddressSpace || null;
  }

  findEventRecord(sessionId, id) {
    return this.requests.get(`${sessionId}:${id}`) ?? [...this.requests.values()].find(
      r => r.delegatedTo === sessionId && r.requestId === id && r.type === 'Document');
  }

  onData(params, sessionId) {
    const record = this.findEventRecord(sessionId, params.requestId);
    if (!record) return;
    record.dataEvents += 1;
    record.decodedBytes += params.dataLength || 0;
    record.encodedChunkBytes += params.encodedDataLength || 0;
    this.checkTransportComplete(record);
  }

  checkTransportComplete(record) {
    if (record.complete || record.failed || record.transportComplete) return;
    if (record.type !== 'Fetch' || record.protocol !== 'http/1.1' || record.responseHeaders?.['content-encoding']) return;
    const contentLength = Number(record.responseHeaders?.['content-length']);
    if (!Number.isFinite(contentLength) || contentLength <= 0) return;
    if (record.dataEvents === 0 || record.encodedChunkBytes !== contentLength) return;
    record.transportComplete = true;
    record.transportCompleteAt = this.elapsed();
    this.inflight.delete(record.key);
    this.checkSettled();
  }

  onFinished(params, sessionId, at) {
    const record = this.findEventRecord(sessionId, params.requestId);
    if (!record) return;
    record.terminalSession = sessionId;
    record.complete = true;
    record.transferBytes = params.encodedDataLength;
    record.finishedAt = at;
    record.finishedTimestamp = params.timestamp ?? null;
    this.inflight.delete(record.key);
    this.checkSettled();
  }

  onFailed(params, sessionId, at) {
    const record = this.findEventRecord(sessionId, params.requestId);
    if (!record) return;
    record.failed = true;
    record.errorText = params.errorText;
    record.canceled = Boolean(params.canceled);
    record.blockedReason = params.blockedReason || null;
    record.finishedAt = at;
    this.inflight.delete(record.key);
    this.checkSettled();
  }

  onServedFromCache(params, sessionId) {
    const record = this.requests.get(`${sessionId}:${params.requestId}`);
    if (record) record.servedFromCache = true;
  }

  onBinding(params, sessionId, at) {
    if (params.name !== BINDING_NAME) return;
    let message;
    try {
      message = JSON.parse(params.payload);
    } catch {
      return;
    }
    const context = this.harness.contexts.get(`${sessionId}:${params.executionContextId}`);
    if (message.kind === 'hello' && context && context.name === 'netpulse-probe') {
      this.contextIds.add(`${sessionId}:${context.contextId}`);
    }
    this.bindingCounts[message.kind] = (this.bindingCounts[message.kind] || 0) + 1;
    const type = message.payload?.type;
    if (type) {
      const bucket = `${message.kind}:${type}`;
      this.bindingTypes[bucket] = (this.bindingTypes[bucket] || 0) + 1;
    }
    if (this.bindingSamples.length < 16) {
      this.bindingSamples.push({
        atMs: Math.round(at * 100) / 100,
        kind: message.kind,
        type: type || null,
        sessionId,
        frameId: context?.frameId || null,
        contextId: params.executionContextId
      });
    }
  }

  onException(params, sessionId, at) {
    const details = params.exceptionDetails || {};
    this.exceptions.push({
      atMs: Math.round(at * 100) / 100,
      sessionId,
      text: details.text,
      exception: details.exception?.description || null,
      url: details.url || null,
      lineNumber: details.lineNumber ?? null
    });
  }

  async renderBarrier() {
    const contexts = [...this.harness.contexts.values()]
      .filter((context) => context.name === 'netpulse-probe'
        && this.contextIds.has(`${context.sessionId}:${context.contextId}`)
        && context.frameId === this.mainFrameId
        && context.sessionId === this.harness.pageSessionId)
      .reverse();
    for (const context of contexts) {
      try {
        const evaluation = await this.harness.client.send('Runtime.evaluate', {
          contextId: context.contextId,
          expression: 'globalThis.__netpulseProbe && typeof globalThis.__netpulseProbe.nextFrame === "function" ? globalThis.__netpulseProbe.nextFrame() : Promise.resolve(-1)',
          awaitPromise: true,
          returnByValue: true
        }, context.sessionId);
        if (evaluation.result?.value >= 0) return;
      } catch (error) {
        if (!String(error).includes('Cannot find context')) return;
      }
    }
    try {
      await this.harness.client.send('Runtime.evaluate', {
        expression: '0',
        returnByValue: true
      }, this.harness.pageSessionId);
    } catch {
      // 页面已销毁时由超时保护收尾
    }
  }

  checkSettled() {
    if (this.settledInfo) return;
    if (this.mainLoadAt === null) return;
    if (this.inflight.size > 0) return;
    if (this.settleCheck) return;
    const generation = this.generation;
    this.settleCheck = this.renderBarrier().then(() => {
      this.settleCheck = null;
      if (this.settledInfo) return;
      if (this.mainLoadAt === null) return;
      if (this.inflight.size > 0) return;
      if (generation !== this.generation) return this.checkSettled();
      this.settle('load-and-inflight-zero');
    });
  }

  settle(reason) {
    if (this.settledInfo) return;
    this.settledInfo = {
      reason,
      timedOut: reason === 'timeout',
      settledAtMs: Math.round(this.elapsed() * 100) / 100,
      loadAtMs: this.mainLoadAt === null ? null : Math.round(this.mainLoadAt * 100) / 100,
      domContentLoadedAtMs: this.domContentLoadedAt === null ? null : Math.round(this.domContentLoadedAt * 100) / 100,
      inflightAtSettle: this.inflight.size,
      pendingUrls: [...this.inflight].map((key) => this.requests.get(key)?.url || key)
    };
    clearTimeout(this.timeout);
    this.resolveSettle(this.settledInfo);
  }
}

async function stopLcpObservation(harness) {
  try {
    await harness.client.send('Input.dispatchKeyEvent', {
      type: 'keyDown',
      key: 'Escape',
      code: 'Escape',
      windowsVirtualKeyCode: 27,
      nativeVirtualKeyCode: 27
    }, harness.pageSessionId);
    await harness.client.send('Input.dispatchKeyEvent', {
      type: 'keyUp',
      key: 'Escape',
      code: 'Escape',
      windowsVirtualKeyCode: 27,
      nativeVirtualKeyCode: 27
    }, harness.pageSessionId);
    return { dispatched: true, error: null };
  } catch (error) {
    return { dispatched: false, error: String(error) };
  }
}

async function snapshotProbeContexts(harness) {
  const byFrame = new Map();
  const errors = [];
  for (const context of harness.probeContexts()) {
    if (!harness.collector.contextIds.has(`${context.sessionId}:${context.contextId}`)) continue;
    try {
      const response = await harness.client.send('Runtime.evaluate', {
        contextId: context.contextId,
        expression: 'globalThis.__netpulseProbe && typeof globalThis.__netpulseProbe.snapshot === "function" ? globalThis.__netpulseProbe.snapshot() : null',
        returnByValue: true
      }, context.sessionId);
      if (response.exceptionDetails) {
        errors.push({ contextId: context.contextId, frameId: context.frameId, error: response.exceptionDetails.text });
        continue;
      }
      const snapshot = response.result?.value;
      if (!snapshot || typeof snapshot.timeOrigin !== 'number') continue;
      const existing = byFrame.get(context.frameId);
      if (!existing || snapshot.timeOrigin > existing.snapshot.timeOrigin) {
        byFrame.set(context.frameId, { context, snapshot });
      }
    } catch (error) {
      const message = String(error);
      if (!message.includes('Cannot find context')) {
        errors.push({ contextId: context.contextId, frameId: context.frameId, error: message });
      }
    }
  }
  return { frames: [...byFrame.values()], errors };
}

export async function collectNavigation(harness, url, options = {}) {
  const collector = new Collector(harness, options);
  harness.collector = collector;
  try {
    const frameTree = await harness.client.send('Page.getFrameTree', {}, harness.pageSessionId);
    collector.mainFrameId = frameTree.frameTree?.frame?.id || null;
  } catch {
    // 主帧标识缺失时退化为默认上下文屏障
  }
  let navigation = null;
  try {
    await harness.client.send('Page.bringToFront', {}, harness.pageSessionId).catch(() => {});
    navigation = await harness.client.send('Page.navigate', { url }, harness.pageSessionId);
  } catch (error) {
    collector.settle('navigate-error');
    harness.collector = null;
    throw error;
  }
  const settle = await collector.settlePromise;
  const lcpStop = { dispatched: false, error: null };
  const snapshots = await snapshotProbeContexts(harness);
  harness.collector = null;
  return buildResult({ harness, collector, settle, snapshots, lcpStop, url, options, navigation });
}

function buildResult({ harness, collector, settle, snapshots, lcpStop, url, options, navigation }) {
  const frames = snapshots.frames.map(({ context, snapshot }) => ({
    frameId: context.frameId,
    sessionId: context.sessionId,
    top: Boolean(snapshot.top),
    url: snapshot.url,
    origin: snapshot.origin,
    timeOrigin: snapshot.timeOrigin,
    snapshot
  }));
  const topFrame = frames.find((frame) => frame.top) || frames[0] || null;
  const correlationToleranceMs = options.correlationToleranceMs ?? 250;

  const rtEntries = [];
  for (const frame of frames) {
    const nav = frame.snapshot.navigation;
    if (nav) {
      rtEntries.push({
        rtKind: 'navigation',
        frameId: frame.frameId,
        frameOrigin: frame.origin,
        timeOrigin: frame.timeOrigin,
        entryType: 'navigation',
        name: frame.url,
        initiatorType: 'navigation',
        startTime: nav.startTime,
        duration: nav.duration,
        nextHopProtocol: nav.nextHopProtocol,
        domainLookupStart: nav.domainLookupStart,
        domainLookupEnd: nav.domainLookupEnd,
        connectStart: nav.connectStart,
        connectEnd: nav.connectEnd,
        secureConnectionStart: nav.secureConnectionStart,
        requestStart: nav.requestStart,
        responseStart: nav.responseStart,
        responseEnd: nav.responseEnd,
        transferSize: nav.transferSize,
        encodedBodySize: nav.encodedBodySize,
        decodedBodySize: nav.decodedBodySize,
        responseStatus: nav.responseStatus,
        deliveryType: null,
        renderBlockingStatus: null
      });
    }
    for (const resource of frame.snapshot.resources) {
      rtEntries.push({
        ...resource,
        rtKind: 'resource',
        frameId: frame.frameId,
        frameOrigin: frame.origin,
        timeOrigin: frame.timeOrigin
      });
    }
  }

  const requests = collector.requestOrder.map((key) => {
    const record = collector.requests.get(key);
    const cacheFlags = {
      servedFromCache: record.servedFromCache,
      fromDiskCache: record.fromDiskCache,
      fromPrefetchCache: record.fromPrefetchCache,
      fromServiceWorker: record.fromServiceWorker
    };
    const cacheEvidence = Object.entries(cacheFlags).filter(([, value]) => value).map(([name]) => name);
    const cacheHit = cacheEvidence.length > 0;
    let transfer;
    if (record.complete) {
      transfer = {
        value: record.transferBytes ?? null,
        status: 'complete',
        source: 'cdp.Network.loadingFinished.encodedDataLength'
      };
    } else if (record.transportComplete) {
      transfer = {
        value: (record.responseEncodedDataLength || 0) + record.encodedChunkBytes,
        status: 'transport-complete',
        source: 'cdp.Network.dataReceived.encodedDataLength+responseReceived.encodedDataLength'
      };
    } else if (record.failed && record.dataEvents > 0) {
      transfer = {
        value: record.encodedChunkBytes,
        status: 'partial',
        source: 'cdp.Network.dataReceived.encodedDataLength'
      };
    } else {
      transfer = { value: null, status: 'unavailable', source: null };
    }
    let decoded;
    if (record.dataEvents > 0) {
      const status = record.complete
        ? 'complete'
        : record.transportComplete
          ? 'transport-complete'
          : 'partial';
      decoded = {
        value: record.decodedBytes,
        status,
        source: 'cdp.Network.dataReceived.dataLength'
      };
    } else {
      decoded = { value: null, status: 'unavailable', source: null };
    }
    const timing = record.responseTiming;
    let connection = null;
    if (timing) {
      const reused = cacheHit ? null : record.connectionReused ?? null;
      connection = {
        used: cacheHit ? false : true,
        connectionId: record.connectionId,
        reused,
        dnsLookupPerformed: timing.dnsStart >= 0 || timing.dnsEnd >= 0,
        connectPerformed: timing.connectStart >= 0 || timing.connectEnd >= 0,
        tlsHandshakePerformed: timing.sslStart >= 0 || timing.sslEnd >= 0,
        protocol: record.protocol || null,
        evidence: 'cdp.Network.responseReceived.response.timing'
      };
    }
    return {
      key: record.key,
      sessionId: record.sessionId,
      requestId: record.requestId,
      url: record.url,
      method: record.method,
      type: record.type,
      frameId: record.frameId,
      initiator: record.initiator || null,
      redirects: record.redirects,
      status: record.status ?? null,
      mimeType: record.mimeType || null,
      protocol: record.protocol || null,
      remoteIPAddress: record.remoteIPAddress || null,
      remotePort: record.remotePort ?? null,
      responseHeaders: record.responseHeaders || {},
      cache: { hit: cacheHit, flags: cacheFlags, evidence: cacheEvidence },
      failed: record.failed,
      complete: record.complete,
      transportComplete: Boolean(record.transportComplete),
      delegated: Boolean(record.delegated),
      terminalSession: record.terminalSession,
      delegatedTo: record.delegatedTo || null,
      errorText: record.errorText || null,
      canceled: record.canceled ?? null,
      blockedReason: record.blockedReason || null,
      startedAtMs: Math.round(record.startedAt * 100) / 100,
      finishedAtMs: record.finishedAt === undefined ? null : Math.round(record.finishedAt * 100) / 100,
      wallTimeMs: record.wallTimeMs,
      bytes: { transfer, decoded },
      checks: {
        chunkEncodedBytes: record.dataEvents > 0 ? record.encodedChunkBytes : null,
        dataEvents: record.dataEvents,
        responseEncodedDataLength: record.responseEncodedDataLength ?? null
      },
      networkTiming: timing,
      connection,
      resourceTiming: null,
      resourceTimingCorrelation: null,
      reportability: {}
    };
  });

  const requestByKey = new Map(requests.map((request) => [request.key, request]));

  for (const rt of rtEntries) {
    const candidates = requests.filter((request) => {
      if (request.resourceTiming) return false;
      if (request.url !== rt.name) return false;
      if (rt.frameId && request.frameId && rt.frameId !== request.frameId) return false;
      if (request.wallTimeMs === null) return false;
      return Math.abs(rt.timeOrigin + rt.startTime - request.wallTimeMs) <= correlationToleranceMs;
    });
    if (candidates.length === 0) {
      rt.correlation = null;
      rt.detailAllowed = rt.frameOrigin && originOf(rt.name) === rt.frameOrigin ? true : null;
      continue;
    }
    candidates.sort((a, b) => {
      const deltaA = Math.abs(rt.timeOrigin + rt.startTime - a.wallTimeMs);
      const deltaB = Math.abs(rt.timeOrigin + rt.startTime - b.wallTimeMs);
      return deltaA - deltaB;
    });
    const best = candidates[0];
    const bestDelta = Math.abs(rt.timeOrigin + rt.startTime - best.wallTimeMs);
    const secondDelta = candidates[1] ? Math.abs(rt.timeOrigin + rt.startTime - candidates[1].wallTimeMs) : Infinity;
    if (secondDelta - bestDelta < 2) {
      rt.correlation = { ambiguous: true, candidateKeys: candidates.map((candidate) => candidate.key) };
      rt.detailAllowed = rt.frameOrigin && originOf(rt.name) === rt.frameOrigin ? true : null;
      continue;
    }
    const sameOrigin = originOf(rt.name) === rt.frameOrigin;
    const detailAllowed = sameOrigin
      || allowsTiming(best.responseHeaders, rt.frameOrigin)
      || allowsTiming(best.extraHeaders, rt.frameOrigin);
    rt.correlation = {
      requestKey: best.key,
      deltaMs: Math.round(bestDelta * 100) / 100,
      method: 'url+frameId+startTime'
    };
    rt.detailAllowed = detailAllowed;
    best.resourceTiming = {
      rtKind: rt.rtKind,
      frameId: rt.frameId,
      name: rt.name,
      entryType: rt.entryType,
      initiatorType: rt.initiatorType,
      startTime: rt.startTime,
      duration: rt.duration,
      fetchStart: rt.fetchStart ?? null,
      nextHopProtocol: rt.nextHopProtocol,
      domainLookupStart: rt.domainLookupStart,
      domainLookupEnd: rt.domainLookupEnd,
      connectStart: rt.connectStart,
      connectEnd: rt.connectEnd,
      secureConnectionStart: rt.secureConnectionStart,
      requestStart: rt.requestStart,
      responseStart: rt.responseStart,
      responseEnd: rt.responseEnd,
      transferSize: rt.transferSize,
      encodedBodySize: rt.encodedBodySize,
      decodedBodySize: rt.decodedBodySize,
      responseStatus: rt.responseStatus,
      deliveryType: rt.deliveryType,
      renderBlockingStatus: rt.renderBlockingStatus,
      detailAllowed
    };
    best.resourceTimingCorrelation = rt.correlation;
  }

  for (const rt of rtEntries) {
    if (rt.rtKind !== 'resource' || rt.initiatorType !== 'iframe') continue;
    const child = frames.find((frame) => !frame.top && frame.url === rt.name && frame.frameId !== rt.frameId);
    if (!child) continue;
    const navigationRequest = requests.find((request) => request.frameId === child.frameId
      && request.type === 'Document'
      && request.resourceTiming?.rtKind === 'navigation');
    rt.iframeDocumentView = true;
    rt.duplicateOfFrameId = child.frameId;
    rt.duplicateOfRequestKey = navigationRequest?.key || null;
    const sameOrigin = originOf(rt.name) === rt.frameOrigin;
    rt.detailAllowed = sameOrigin || Boolean(navigationRequest
      && (allowsTiming(navigationRequest.responseHeaders, rt.frameOrigin)
        || allowsTiming(navigationRequest.extraHeaders, rt.frameOrigin)));
  }

  for (const request of requests) {
    const rt = request.resourceTiming;
    if (request.complete && !request.failed && request.bytes.decoded.status === 'unavailable'
      && rt && rt.detailAllowed && typeof rt.decodedBodySize === 'number') {
      request.bytes.decoded = {
        value: rt.decodedBodySize,
        status: 'complete',
        source: 'resource-timing.decodedBodySize'
      };
    }
    if (request.delegated && !request.failed && rt && rt.rtKind === 'navigation' && rt.detailAllowed) {
      if (request.bytes.transfer.status === 'unavailable' && typeof rt.transferSize === 'number') {
        request.bytes.transfer = {
          value: rt.transferSize,
          status: 'navigation-timing',
          source: 'resource-timing.navigation.transferSize'
        };
      }
      if (request.bytes.decoded.status === 'unavailable' && typeof rt.decodedBodySize === 'number') {
        request.bytes.decoded = {
          value: rt.decodedBodySize,
          status: 'navigation-timing',
          source: 'resource-timing.navigation.decodedBodySize'
        };
      }
    }
    request.reportability = {
      status: request.status !== null,
      transferBytes: request.bytes.transfer.status,
      decodedBytes: request.bytes.decoded.status,
      networkTiming: request.networkTiming ? 'cdp' : 'unavailable',
      resourceTimingDetails: request.resourceTiming
        ? (request.resourceTiming.detailAllowed ? 'allowed' : 'restricted-no-tao')
        : 'unmatched'
    };
  }

  const rtByFrame = new Map();
  for (const rt of rtEntries) {
    if (rt.rtKind !== 'resource') continue;
    if (!rtByFrame.has(rt.frameId)) rtByFrame.set(rt.frameId, new Map());
    rtByFrame.get(rt.frameId).set(`${rt.name}@${rt.startTime}/${rt.initiatorType}`, rt);
  }

  const outputFrames = frames.map((frame) => {
    const frameResourceMap = rtByFrame.get(frame.frameId) || new Map();
    const resources = frame.snapshot.resources.map((resource) => {
      const rt = frameResourceMap.get(`${resource.name}@${resource.startTime}/${resource.initiatorType}`);
      return {
        ...resource,
        detailAllowed: rt?.detailAllowed ?? null,
        correlation: rt?.correlation ?? null,
        iframeDocumentView: Boolean(rt?.iframeDocumentView),
        duplicateOfFrameId: rt?.duplicateOfFrameId || null,
        duplicateOfRequestKey: rt?.duplicateOfRequestKey || null
      };
    });
    const navigationRt = rtEntries.find((rt) => rt.rtKind === 'navigation' && rt.frameId === frame.frameId);
    return {
      frameId: frame.frameId,
      sessionId: frame.sessionId,
      top: frame.top,
      url: frame.url,
      origin: frame.origin,
      timeOrigin: frame.timeOrigin,
      visibility: frame.snapshot.visibility || null,
      hasFocus: frame.snapshot.hasFocus ?? null,
      navigation: frame.snapshot.navigation,
      navigationDetail: navigationRt
        ? {
            detailAllowed: navigationRt.detailAllowed,
            correlation: navigationRt.correlation
          }
        : null,
      paints: frame.snapshot.paints,
      lcp: frame.snapshot.lcp,
      lcpFinal: frame.top ? lcpStop.dispatched : false,
      cls: frame.snapshot.cls,
      longtasks: frame.snapshot.longtasks,
      inputs: frame.snapshot.inputs || [],
      resources,
      observe: frame.snapshot.observe,
      bindingErrors: frame.snapshot.bindingErrors
    };
  });

  const iframeDocumentViews = rtEntries.filter((rt) => rt.iframeDocumentView).length;
  const rtWithoutMatch = rtEntries.filter((rt) => !rt.correlation && !rt.iframeDocumentView).length;
  const requestsWithRt = requests.filter((request) => request.resourceTiming).length;

  return {
    url,
    navigation: navigation || null,
    settle: {
      ...settle,
      lcpFinalizedByInput: lcpStop.dispatched,
      lcpStopError: lcpStop.error
    },
    frames: outputFrames,
    network: {
      requests,
      counts: {
        observed: requests.length,
        complete: requests.filter((request) => request.complete).length,
        failed: requests.filter((request) => request.failed).length,
        cached: requests.filter((request) => request.cache.hit).length,
        pendingAtSettle: settle.inflightAtSettle,
        withResourceTiming: requestsWithRt,
        resourceTimingWithoutMatch: rtWithoutMatch,
        resourceTimingEntries: rtEntries.length,
        iframeDocumentViews
      }
    },
    probe: {
      bindingCounts: collector.bindingCounts,
      bindingTypes: collector.bindingTypes,
      bindingSamples: collector.bindingSamples,
      contextsEvaluated: snapshots.frames.length,
      snapshotErrors: snapshots.errors,
      frameNavigations: collector.frameNavigations,
      exceptions: collector.exceptions
    },
    harnessErrors: harness.errors
  };
}

export async function evaluateMainWorld(harness, expression, options = {}) {
  const result = await harness.client.send('Runtime.evaluate', {
    expression,
    returnByValue: true,
    awaitPromise: options.awaitPromise ?? false
  }, harness.pageSessionId);
  return {
    value: result.result?.value ?? null,
    exceptionText: result.exceptionDetails?.text || null
  };
}

export function findRequest(result, predicate) {
  return result.network.requests.find(predicate) || null;
}

export function topFrameOf(result) {
  return result.frames.find((frame) => frame.top) || null;
}
