import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { CdpClient } from './cdp.mjs';

const PROBE_SOURCE = fs.readFileSync(fileURLToPath(new URL('./probe-injected.js', import.meta.url)), 'utf8');
const PROBE_WORLD = 'netpulse-probe';
const BINDING_NAME = '__netpulseProbeEmit';

function resolveChromePath(explicit) {
  const candidates = [
    explicit,
    process.env.CHROME_PATH,
    '/home/fjgt/.local/bin/google-chrome',
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser'
  ].filter(Boolean);
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) return candidate;
  }
  throw new Error(`未找到 Chrome，尝试路径: ${candidates.join(', ')}`);
}

export async function launchChrome(options = {}) {
  const chromePath = resolveChromePath(options.chromePath);
  const userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'netpulse-probe-profile-'));
  const args = [
    '--headless=new',
    '--no-sandbox',
    '--disable-gpu',
    '--hide-scrollbars',
    '--window-size=1280,900',
    '--force-device-scale-factor=1',
    '--remote-debugging-port=0',
    `--user-data-dir=${userDataDir}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-networking',
    '--disable-component-update',
    '--disable-default-apps',
    '--disable-sync',
    '--metrics-recording-only',
    '--disable-features=Translate,MediaRouter,OptimizationHints,InterestFeedContentSuggestions',
    '--disable-background-timer-throttling',
    '--disable-renderer-backgrounding',
    '--disable-backgrounding-occluded-windows',
    '--ignore-certificate-errors',
    ...(options.extraArgs || []),
    'about:blank'
  ];
  const chrome = spawn(chromePath, args, { stdio: ['ignore', 'ignore', 'pipe'] });
  let stderr = '';
  chrome.stderr.on('data', (data) => {
    stderr = (stderr + data.toString('utf8')).slice(-8192);
  });

  const activePortPath = path.join(userDataDir, 'DevToolsActivePort');
  const deadline = Date.now() + 20_000;
  while (!fs.existsSync(activePortPath)) {
    if (chrome.exitCode !== null) {
      throw new Error(`Chrome 提前退出 code=${chrome.exitCode}\n${stderr}`);
    }
    if (Date.now() > deadline) {
      chrome.kill('SIGKILL');
      throw new Error(`等待 DevToolsActivePort 超时\n${stderr}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  const [portLine, wsPath] = fs.readFileSync(activePortPath, 'utf8').trim().split('\n');
  const client = await new CdpClient(`ws://127.0.0.1:${portLine}${wsPath}`).connect();

  return {
    chromePath,
    userDataDir,
    client,
    stderr: () => stderr,
    async close() {
      try { client.close(); } catch {}
      const exited = new Promise((resolve) => {
        if (chrome.exitCode !== null) resolve();
        else chrome.once('exit', resolve);
      });
      chrome.kill('SIGTERM');
      await Promise.race([exited, new Promise((resolve) => setTimeout(resolve, 2000))]);
      if (chrome.exitCode === null) chrome.kill('SIGKILL');
      await Promise.race([exited, new Promise((resolve) => setTimeout(resolve, 1000))]);
      fs.rmSync(userDataDir, { recursive: true, force: true });
    }
  };
}

export class BrowserHarness {
  constructor(client) {
    this.client = client;
    this.pageSessionId = null;
    this.pageTargetId = null;
    this.sessions = new Map();
    this.contexts = new Map();
    this.collector = null;
    this.errors = [];
    this.pageAttach = null;
    client.onEvent((event) => this.handleEvent(event));
  }

  async openPage() {
    const { targetId } = await this.client.send('Target.createTarget', { url: 'about:blank' });
    this.pageTargetId = targetId;
    const attached = new Promise((resolve) => {
      this.pageAttach = resolve;
    });
    const { sessionId } = await this.client.send('Target.attachToTarget', { targetId, flatten: true });
    this.pageSessionId = sessionId;
    await attached;
    return { targetId, sessionId };
  }

  async setupSession(sessionId) {
    await this.client.send('Page.enable', {}, sessionId);
    await this.client.send('Runtime.enable', {}, sessionId);
    await this.client.send('Network.enable', {}, sessionId);
    await this.client.send('Runtime.addBinding', {
      name: BINDING_NAME,
      executionContextName: PROBE_WORLD
    }, sessionId);
    await this.client.send('Page.addScriptToEvaluateOnNewDocument', {
      source: PROBE_SOURCE,
      worldName: PROBE_WORLD
    }, sessionId);
    await this.client.send('Target.setAutoAttach', {
      autoAttach: true,
      waitForDebuggerOnStart: true,
      flatten: true
    }, sessionId);
  }

  async handleEvent(event) {
    if (event.method === 'Target.attachedToTarget') {
      const { sessionId, targetInfo, waitingForDebugger } = event.params;
      void this.attachChild(sessionId, targetInfo, waitingForDebugger, event.sessionId);
      return;
    }
    if (event.method === 'Runtime.executionContextCreated') {
      const context = event.params.context;
      const info = {
        contextId: context.id,
        sessionId: event.sessionId,
        frameId: context.auxData?.frameId || null,
        type: context.auxData?.type || null,
        isDefault: context.auxData?.isDefault ?? null,
        name: context.name || '',
        origin: context.origin || ''
      };
      this.contexts.set(`${event.sessionId}:${context.id}`, info);
    }
    if (event.method === 'Runtime.executionContextDestroyed') {
      this.contexts.delete(`${event.sessionId}:${event.params.executionContextId}`);
    }
    if (event.method === 'Runtime.executionContextsCleared' || event.method === 'Target.detachedFromTarget') {
      const session = event.params.sessionId ?? event.sessionId;
      for (const [key, ctx] of this.contexts) {
        if (ctx.sessionId === session) this.contexts.delete(key);
      }
      if (event.method === 'Target.detachedFromTarget') this.sessions.delete(session);
    }
    this.collector?.handleEvent(event);
  }

  async attachChild(sessionId, targetInfo, waitingForDebugger, parentSessionId) {
    if (this.sessions.has(sessionId)) return;
    this.sessions.set(sessionId, { sessionId, targetInfo, parentSessionId });
    this.collector?.noteSession(sessionId, targetInfo);
    if (targetInfo.type !== 'page' && targetInfo.type !== 'iframe') {
      if (waitingForDebugger) {
        await this.client.send('Runtime.runIfWaitingForDebugger', {}, sessionId).catch(() => {});
      }
      return;
    }
    try {
      await this.setupSession(sessionId);
    } catch (error) {
      this.errors.push({ stage: 'setup', sessionId, targetInfo, message: String(error) });
    }
    if (waitingForDebugger) {
      await this.client.send('Runtime.runIfWaitingForDebugger', {}, sessionId).catch((error) => {
        this.errors.push({ stage: 'resume', sessionId, message: String(error) });
      });
    }
    if (targetInfo.targetId === this.pageTargetId && this.pageAttach) {
      const resolve = this.pageAttach;
      this.pageAttach = null;
      resolve();
    }
  }

  probeContexts() {
    return [...this.contexts.values()].filter((context) => context.name === PROBE_WORLD);
  }
}
