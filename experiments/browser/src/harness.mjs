export class Harness {
  constructor(connection, { probeTag }) {
    this.cdp = connection;
    this.probeTag = probeTag;
    this.probeSource = `globalThis.__npProbe = { tag: ${JSON.stringify(probeTag)} };`;
    this.sessions = new Map();
    this.targets = new Map();
    this.events = [];
    this.waiters = new Set();
    this.automationErrors = [];
    this.scriptIds = new Map();
    this.autoAttachDepth = 0;
    connection.onEvent((message) => this.onEvent(message));
  }

  async init() {
    await this.cdp.send('Target.setDiscoverTargets', { discover: true });
  }

  mark() {
    return this.events.length;
  }

  onEvent(message) {
    const { method, params = {}, sessionId } = message;
    const parentSession = sessionId ? this.sessions.get(sessionId) : null;
    if (method === 'Target.targetCreated' || method === 'Target.targetInfoChanged') {
      this.targets.set(params.targetInfo.targetId, params.targetInfo);
    }
    if (method === 'Target.targetDestroyed') {
      this.targets.delete(params.targetId);
      for (const [id, info] of this.sessions) {
        if (info.targetId === params.targetId) info.destroyedAt = Date.now();
      }
    }
    if (method === 'Target.detachedFromTarget') {
      const info = this.sessions.get(params.sessionId);
      if (info) info.detachedAt = Date.now();
    }
    if (method === 'Target.attachedToTarget') {
      this.registerSession(params.sessionId, params.targetInfo, {
        parentSessionId: sessionId ?? null,
        waitingForDebugger: params.waitingForDebugger,
      });
    }
    const entry = {
      at: Date.now(),
      method,
      sessionId: sessionId ?? null,
      targetId: parentSession?.targetId ?? params.targetId ?? params.targetInfo?.targetId ?? null,
      targetType: parentSession?.type ?? params.targetInfo?.type ?? null,
      params,
    };
    this.events.push(entry);
    for (const waiter of [...this.waiters]) {
      if (waiter.from <= this.events.length - 1 && waiter.predicate(entry)) {
        this.waiters.delete(waiter);
        clearTimeout(waiter.timer);
        waiter.resolve(entry);
      }
    }
    if (method === 'Target.attachedToTarget' && sessionId) {
      void this.configureAttached(params);
    }
  }

  registerSession(sessionId, targetInfo, extra = {}) {
    this.sessions.set(sessionId, {
      sessionId,
      targetId: targetInfo.targetId,
      type: targetInfo.type,
      url: targetInfo.url,
      title: targetInfo.title,
      browserContextId: targetInfo.browserContextId ?? null,
      parentSessionId: extra.parentSessionId ?? null,
      waitingForDebugger: extra.waitingForDebugger ?? false,
      openedAt: Date.now(),
      ...extra,
    });
  }

  async configureAttached(params) {
    const info = this.sessions.get(params.sessionId);
    if (!info) return;
    const pageLike = info.type === 'iframe' || info.type === 'page';
    try {
      if (pageLike) {
        await this.configurePageLike(params.sessionId);
      } else {
        await this.cdp.send('Runtime.enable', {}, params.sessionId).catch(() => {});
      }
    } catch (error) {
      this.automationErrors.push({ sessionId: params.sessionId, targetType: info.type, error: String(error) });
    } finally {
      if (params.waitingForDebugger) {
        await this.cdp
          .send('Runtime.runIfWaitingForDebugger', {}, params.sessionId)
          .catch((error) => this.automationErrors.push({ sessionId: params.sessionId, error: String(error) }));
      }
    }
  }

  async configurePageLike(sessionId) {
    await this.cdp.send('Page.enable', {}, sessionId);
    await this.cdp.send('Runtime.enable', {}, sessionId);
    await this.cdp.send('Network.enable', {}, sessionId);
    await this.cdp.send('Performance.enable', {}, sessionId);
    const script = await this.cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: this.probeSource }, sessionId);
    this.scriptIds.set(sessionId, script.identifier);
    await this.cdp.send(
      'Target.setAutoAttach',
      { autoAttach: true, waitForDebuggerOnStart: true, flatten: true },
      sessionId,
    );
  }

  async createPage(browserContextId, { url = 'about:blank' } = {}) {
    const created = await this.cdp.send('Target.createTarget', { url, browserContextId });
    const targetId = created.targetId;
    const attached = await this.cdp.send('Target.attachToTarget', { targetId, flatten: true });
    const sessionId = attached.sessionId;
    const info = (await this.cdp.send('Target.getTargetInfo', { targetId })).targetInfo;
    this.targets.set(targetId, info);
    this.registerSession(sessionId, info, { parentSessionId: null, explicit: true });
    await this.configurePageLike(sessionId);
    return { targetId, sessionId };
  }

  async navigate(sessionId, url) {
    const result = await this.cdp.send('Page.navigate', { url }, sessionId);
    if (result.errorText) throw new Error(`Navigation to ${url} failed: ${result.errorText}`);
    return result.frameId;
  }

  async navigateAndWait(sessionId, url, timeoutMs = 10000) {
    const from = this.mark();
    const frameId = await this.navigate(sessionId, url);
    await this.waitForEvent(
      (event) => event.method === 'Page.loadEventFired' && event.sessionId === sessionId,
      { from, timeoutMs, label: `Page.loadEventFired for ${url}` },
    );
    return frameId;
  }

  async evaluate(sessionId, expression) {
    const response = await this.cdp.send(
      'Runtime.evaluate',
      { expression, returnByValue: true, awaitPromise: true },
      sessionId,
    );
    if (response.exceptionDetails) {
      const description = response.exceptionDetails.exception?.description ?? response.exceptionDetails.text;
      throw new Error(`Evaluation failed: ${description}`);
    }
    return response.result?.value;
  }

  waitForEvent(predicate, { from = 0, timeoutMs = 5000, label = 'event' } = {}) {
    for (let index = from; index < this.events.length; index += 1) {
      if (predicate(this.events[index])) return Promise.resolve(this.events[index]);
    }
    return new Promise((resolve, reject) => {
      const waiter = { predicate, from, resolve };
      waiter.timer = setTimeout(() => {
        this.waiters.delete(waiter);
        reject(new Error(`Timed out waiting for ${label}`));
      }, timeoutMs);
      this.waiters.add(waiter);
    });
  }

  eventsForSession(sessionId) {
    return this.events.filter((event) => event.sessionId === sessionId);
  }

  methodsForSession(sessionId) {
    const counts = {};
    for (const event of this.eventsForSession(sessionId)) counts[event.method] = (counts[event.method] ?? 0) + 1;
    return counts;
  }

  sessionsForTargetType(type) {
    return [...this.sessions.values()].filter((session) => session.type === type);
  }

  eventCounts() {
    const counts = {};
    for (const event of this.events) counts[event.method] = (counts[event.method] ?? 0) + 1;
    return counts;
  }

  exportEvents() {
    return this.events.map((event) => {
      const params = event.params;
      const compact = {
        at: event.at,
        method: event.method,
        sessionId: event.sessionId,
        targetId: event.targetId,
        targetType: event.targetType,
      };
      if (params.request?.url) compact.url = params.request.url;
      if (params.response?.url) compact.url = params.response.url;
      if (params.documentURL) compact.url = params.documentURL;
      if (params.frame?.url) compact.url = params.frame.url;
      if (params.requestId) compact.requestId = params.requestId;
      if (params.type) compact.resourceType = params.type;
      if (params.targetInfo) compact.targetInfo = {
        targetId: params.targetInfo.targetId,
        type: params.targetInfo.type,
        url: params.targetInfo.url,
        browserContextId: params.targetInfo.browserContextId,
      };
      if (params.sessionId) compact.childSessionId = params.sessionId;
      if (params.targetId) compact.targetId = params.targetId;
      if (params.args) compact.args = params.args.map((arg) => arg.value ?? arg.description).slice(0, 5);
      if (params.exceptionDetails) compact.exceptionText = params.exceptionDetails.exception?.description;
      if (params.frameId) compact.frameId = params.frameId;
      if (params.name) compact.name = params.name;
      if (params.context?.name) compact.contextName = params.context.name;
      if (params.context?.auxData) compact.contextAuxData = params.context.auxData;
      if (params.metrics) compact.metrics = params.metrics.slice(0, 6);
      if (params.contextId) compact.contextId = params.contextId;
      if (params.entry) compact.entry = { name: params.entry.name, entryType: params.entry.entryType, duration: params.entry.duration };
      compact.paramsPresent = Object.keys(params).slice(0, 20);
      return compact;
    });
  }
}
