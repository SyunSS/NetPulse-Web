#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync } from 'node:fs';
import { createServer } from 'node:http';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { dirname, extname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as sleep } from 'node:timers/promises';

const ROOT = dirname(fileURLToPath(import.meta.url));
const CHROME = process.env.CHROME_PATH || '/home/fjgt/.local/bin/google-chrome';
const PROFILES_ROOT = join(ROOT, '.profiles');
const DEFAULT_OUT = join(ROOT, 'results');

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
};

function parseArgs(argv) {
  const args = {
    all: false,
    targets: [],
    url: null,
    label: null,
    platform: null,
    play: false,
    headed: false,
    out: DEFAULT_OUT,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--all') args.all = true;
    else if (arg === '--target') args.targets.push(argv[++i]);
    else if (arg === '--url') args.url = argv[++i];
    else if (arg === '--label') args.label = argv[++i];
    else if (arg === '--platform') args.platform = argv[++i];
    else if (arg === '--play') args.play = true;
    else if (arg === '--headed') args.headed = true;
    else if (arg === '--out') args.out = resolve(argv[++i]);
    else throw new Error(`unknown argument: ${arg}`);
  }
  return args;
}

function sanitizeUrl(value) {
  try {
    const parsed = new URL(value);
    return `${parsed.origin}${parsed.pathname}`;
  } catch {
    return String(value).slice(0, 300);
  }
}

function sanitizeLabel(value) {
  const label = String(value).replace(/[^a-zA-Z0-9._-]/g, '-');
  return label.length > 0 ? label : 'probe';
}

class CdpConnection {
  static async open(url) {
    const socket = new WebSocket(url);
    await new Promise((resolveOpen, rejectOpen) => {
      const timer = setTimeout(() => rejectOpen(new Error('websocket open timeout')), 10000);
      socket.addEventListener('open', () => {
        clearTimeout(timer);
        resolveOpen();
      }, { once: true });
      socket.addEventListener('error', () => {
        clearTimeout(timer);
        rejectOpen(new Error('websocket open failed'));
      }, { once: true });
    });
    return new CdpConnection(socket);
  }

  constructor(socket) {
    this.socket = socket;
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Set();
    this.closed = false;
    socket.addEventListener('message', (event) => {
      const message = JSON.parse(event.data);
      if (message.id) {
        const pending = this.pending.get(message.id);
        if (!pending) return;
        this.pending.delete(message.id);
        clearTimeout(pending.timer);
        if (message.error) pending.reject(new Error(`${message.error.message}`));
        else pending.resolve(message.result);
        return;
      }
      for (const listener of this.listeners) listener(message);
    });
    socket.addEventListener('close', () => {
      this.closed = true;
      for (const pending of this.pending.values()) {
        clearTimeout(pending.timer);
        pending.reject(new Error('CDP connection closed'));
      }
      this.pending.clear();
    });
  }

  on(listener) {
    this.listeners.add(listener);
  }

  send(method, params = {}, sessionId = undefined, timeoutMs = 20000) {
    if (this.closed) return Promise.reject(new Error('CDP connection closed'));
    const id = this.nextId;
    this.nextId += 1;
    const payload = { id, method, params };
    if (sessionId) payload.sessionId = sessionId;
    return new Promise((resolveSend, rejectSend) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        rejectSend(new Error(`CDP timeout: ${method}`));
      }, timeoutMs);
      this.pending.set(id, { resolve: resolveSend, reject: rejectSend, timer });
      this.socket.send(JSON.stringify(payload));
    });
  }

  close() {
    if (!this.closed) this.socket.close();
  }
}

async function launchChrome(profileDir, headless) {
  const args = [
    '--no-sandbox',
    '--disable-gpu',
    '--disable-dev-shm-usage',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-sync',
    '--disable-background-networking',
    '--disable-component-update',
    '--disable-default-apps',
    '--disable-features=Translate,OptimizationHints,MediaRouter',
    '--mute-audio',
    '--lang=zh-CN',
    '--window-size=1366,900',
    '--remote-debugging-port=0',
    `--user-data-dir=${profileDir}`,
  ];
  if (headless) args.push('--headless=new');
  args.push('about:blank');

  const child = spawn(CHROME, args, { stdio: ['ignore', 'ignore', 'pipe'] });
  let stderr = '';
  child.stderr.on('data', (chunk) => {
    stderr = (stderr + chunk.toString()).slice(-4000);
  });

  const portFile = join(profileDir, 'DevToolsActivePort');
  let activePort = null;
  for (let attempt = 0; attempt < 100; attempt += 1) {
    if (existsSync(portFile)) {
      const lines = (await readFile(portFile, 'utf8')).split('\n');
      if (lines.length >= 2 && lines[0].trim() && lines[1].trim()) {
        activePort = { port: Number(lines[0].trim()), path: lines[1].trim() };
        break;
      }
    }
    if (child.exitCode !== null) break;
    await sleep(200);
  }
  if (!activePort) {
    if (child.exitCode === null) child.kill('SIGKILL');
    throw new Error(`Chrome DevTools port unavailable: ${stderr.slice(-1000)}`);
  }
  const cdp = await CdpConnection.open(`ws://127.0.0.1:${activePort.port}${activePort.path}`);
  return { child, cdp, stderr: () => stderr };
}

async function stopChrome(instance) {
  try {
    await instance.cdp.send('Browser.close', {}, undefined, 3000);
  } catch {}
  instance.cdp.close();
  if (instance.child.exitCode === null) {
    await Promise.race([once(instance.child, 'exit').catch(() => {}), sleep(3000)]);
  }
  if (instance.child.exitCode === null) {
    instance.child.kill('SIGKILL');
    await Promise.race([once(instance.child, 'exit').catch(() => {}), sleep(2000)]);
  }
}

async function removeProfile(profileDir) {
  for (let attempt = 0; attempt < 5; attempt += 1) {
    try {
      await rm(profileDir, { recursive: true, force: true, maxRetries: 2, retryDelay: 200 });
      if (!existsSync(profileDir)) return true;
    } catch {}
    await sleep(300);
  }
  return !existsSync(profileDir);
}

async function evaluate(cdp, sessionId, expression, { awaitPromise = true, contextId = undefined } = {}) {
  const params = {
    expression,
    awaitPromise,
    returnByValue: true,
    userGesture: false,
  };
  if (contextId) params.contextId = contextId;
  const response = await cdp.send('Runtime.evaluate', params, sessionId, 20000);
  if (response.exceptionDetails) {
    const description = response.exceptionDetails.exception
      ? response.exceptionDetails.exception.description
      : response.exceptionDetails.text;
    throw new Error(`page evaluation failed: ${description}`);
  }
  return response.result.value;
}

async function waitForReady(cdp, sessionId, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const state = await evaluate(cdp, sessionId, 'document.readyState', { awaitPromise: false });
      if (state === 'complete') return true;
    } catch {}
    await sleep(400);
  }
  return false;
}

function pageProbe(includeEme) {
  const clean = (value) => String(value || '').replace(/\s+/g, ' ').trim();
  const finite = (value) => (Number.isFinite(value) ? value : null);
  const isVisible = (element) => {
    const rect = element.getBoundingClientRect();
    const style = getComputedStyle(element);
    return rect.width > 0 && rect.height > 0 && style.display !== 'none' && style.visibility !== 'hidden';
  };
  const rectOf = (element) => {
    const rect = element.getBoundingClientRect();
    return {
      x: Math.round(rect.x),
      y: Math.round(rect.y),
      width: Math.round(rect.width),
      height: Math.round(rect.height),
      visible: isVisible(element),
    };
  };
  const text = clean(document.body ? document.body.innerText : '').slice(0, 4000);
  const lowerText = `${text} ${document.title}`.toLowerCase();
  const textHits = (words) => words.filter((word) => lowerText.includes(word.toLowerCase()));

  const videos = Array.from(document.querySelectorAll('video')).map((video) => ({
    src: String(video.currentSrc || video.src || '').slice(0, 300) || null,
    readyState: video.readyState,
    networkState: video.networkState,
    duration: finite(video.duration),
    currentTime: finite(video.currentTime),
    paused: video.paused,
    ended: video.ended,
    muted: video.muted,
    autoplay: video.autoplay,
    controls: video.controls,
    videoWidth: video.videoWidth,
    videoHeight: video.videoHeight,
    error: video.error ? { code: video.error.code, message: video.error.message } : null,
    mediaKeys: Boolean(video.mediaKeys),
    rect: rectOf(video),
  }));

  const iframes = Array.from(document.querySelectorAll('iframe')).map((frame) => {
    let sameOriginAccessible = false;
    try {
      sameOriginAccessible = Boolean(frame.contentDocument || (frame.contentWindow && frame.contentWindow.document));
    } catch {
      sameOriginAccessible = false;
    }
    return {
      src: String(frame.src || '').slice(0, 300) || null,
      id: frame.id || null,
      name: frame.name || null,
      title: frame.title || null,
      sandbox: frame.getAttribute('sandbox'),
      allow: frame.getAttribute('allow'),
      sameOriginAccessible,
      rect: rectOf(frame),
    };
  });

  const regexes = {
    login: /login|signin|sign-in|passport|account/i,
    captcha: /captcha|geetest|turnstile|slider|verify/i,
    ad: /(^|[\s_-])ad([\s_-]|$)|advert|ads|sponsor|guanggao/i,
  };
  const domHints = { login: [], captcha: [], ad: [] };
  for (const element of document.querySelectorAll('body *')) {
    const className = typeof element.className === 'string' ? element.className : '';
    const signature = `${element.id} ${className}`;
    if (!signature.trim()) continue;
    for (const [kind, regex] of Object.entries(regexes)) {
      if (domHints[kind].length >= 8 || !regex.test(signature)) continue;
      domHints[kind].push({
        tag: element.tagName.toLowerCase(),
        id: element.id || null,
        className: className.slice(0, 160) || null,
        text: clean(element.innerText).slice(0, 120),
        visible: isVisible(element),
      });
    }
  }

  const visibleDialogs = Array.from(document.querySelectorAll('[role="dialog"], dialog[open], .modal, [class*="modal" i]'))
    .filter(isVisible)
    .slice(0, 6)
    .map((element) => ({
      tag: element.tagName.toLowerCase(),
      className: typeof element.className === 'string' ? element.className.slice(0, 160) : null,
      text: clean(element.innerText).slice(0, 200),
    }));

  const loginClickable = Array.from(document.querySelectorAll('button, a, [role="button"]'))
    .filter(isVisible)
    .map((element) => clean(element.innerText || element.getAttribute('aria-label') || ''))
    .filter((label) => /^(登录|注册|立即登录|登录\/注册|sign in|log in|login)$/i.test(label))
    .slice(0, 8);

  const result = {
    locationHref: location.href,
    title: document.title,
    documentLang: document.documentElement.lang || null,
    documentVisibilityState: document.visibilityState,
    isChromeErrorPage: location.protocol === 'chrome-error:' || text.includes('ERR_'),
    textLength: clean(document.body ? document.body.innerText : '').length,
    textSample: text,
    videos,
    iframes,
    visibleDialogs,
    loginClickable,
    signals: {
      textHits: {
        login: textHits(['登录', '请先登录', '登录后', '会员登录', '扫码登录', 'sign in', 'log in', 'login', 'subscribe', 'membership']),
        captcha: textHits(['验证码', '人机验证', '安全验证', '滑块验证', '拖动滑块', '滑块', '拼图', 'captcha', 'verify you are human', 'are you a robot', 'robot check']),
        geo: textHits(['地区限制', '区域限制', '版权限制', '该地区', '仅限中国大陆', 'not available in your country', 'not available in your region', 'unavailable in your region', 'geo-restricted', 'this video is not available', '当前地区']),
        drm: textHits(['drm', 'widevine', 'playready', 'fairplay', '受保护', '加密视频', 'encrypted media', 'protected content']),
        ad: textHits(['广告', '跳过广告', '广告剩余', 'advertisement', 'sponsored', '开始播放广告', 'skip ad', 'skip ads']),
        error: textHits(['播放失败', '视频加载失败', '无法播放', '出错了', 'error code', 'try again later', 'something went wrong']),
      },
      domHints,
    },
    capabilities: {
      mediaSource: typeof MediaSource !== 'undefined',
      pageEmePresent: typeof navigator.requestMediaKeySystemAccess === 'function',
      canPlayMp4: document.createElement('video').canPlayType('video/mp4; codecs="avc1.42E01E"'),
      canPlayHlsNative: document.createElement('video').canPlayType('application/vnd.apple.mpegurl'),
      canPlayDashNative: document.createElement('video').canPlayType('application/dash+xml'),
      harness: window.__netpulseHarness || null,
    },
    eme: null,
  };

  if (!includeEme) return result;

  const keySystems = {
    widevine: 'com.widevine.alpha',
    playready: 'com.microsoft.playready',
    fairplay: 'com.apple.fps',
  };
  const mediaConfigs = [{
    initDataTypes: ['cenc'],
    videoCapabilities: [{ contentType: 'video/mp4; codecs="avc1.42E01E"' }],
    audioCapabilities: [{ contentType: 'audio/mp4; codecs="mp4a.40.2"' }],
  }];
  return (async () => {
    const eme = {};
    for (const [name, keySystem] of Object.entries(keySystems)) {
      if (typeof navigator.requestMediaKeySystemAccess !== 'function') {
        eme[name] = false;
        continue;
      }
      try {
        const access = await Promise.race([
          navigator.requestMediaKeySystemAccess(keySystem, mediaConfigs),
          new Promise((_, reject) => setTimeout(() => reject(new Error('timeout')), 1500)),
        ]);
        eme[name] = Boolean(access);
      } catch {
        eme[name] = false;
      }
    }
    result.eme = eme;
    return result;
  })();
}

function playProbe() {
  const video = document.querySelector('video');
  if (!video) return { found: false };
  const before = {
    currentTime: video.currentTime,
    paused: video.paused,
    readyState: video.readyState,
    networkState: video.networkState,
    ended: video.ended,
    error: video.error ? { code: video.error.code, message: video.error.message } : null,
  };
  video.muted = true;
  let callResult = 'not-called';
  window.__netpulseProbePlay = null;
  try {
    const promise = video.play();
    callResult = promise && typeof promise.then === 'function' ? 'promise' : 'returned';
    if (promise && typeof promise.then === 'function') {
      promise.then(() => {
        window.__netpulseProbePlay = 'resolved';
      }).catch((error) => {
        window.__netpulseProbePlay = `${error.name}: ${error.message}`;
      });
    }
  } catch (error) {
    window.__netpulseProbePlay = `${error.name}: ${error.message}`;
    callResult = 'threw';
  }
  return { found: true, callResult, before };
}

function playbackStateProbe() {
  const video = document.querySelector('video');
  if (!video) return { found: false, playOutcome: window.__netpulseProbePlay || null };
  return {
    found: true,
    playOutcome: window.__netpulseProbePlay || null,
    currentTime: video.currentTime,
    paused: video.paused,
    readyState: video.readyState,
    networkState: video.networkState,
    ended: video.ended,
    buffered: video.buffered && video.buffered.length > 0
      ? { start: video.buffered.start(0), end: video.buffered.end(video.buffered.length - 1) }
      : null,
    error: video.error ? { code: video.error.code, message: video.error.message } : null,
  };
}

async function createCollector(cdp, sessionId, mainFrameId) {
  const requests = new Map();
  const allRequests = [];
  const documents = [];
  const failures = [];
  const dialogs = [];
  let responseCount = 0;

  cdp.on((message) => {
    if (message.sessionId !== sessionId) return;
    const params = message.params || {};
    if (message.method === 'Network.requestWillBeSent') {
      const request = params.request || {};
      const entry = {
        requestId: params.requestId,
        url: sanitizeUrl(request.url || ''),
        type: params.type || 'Other',
      };
      requests.set(params.requestId, entry);
      if (allRequests.length < 6000) allRequests.push(entry);
      return;
    }
    if (message.method === 'Network.responseReceived') {
      responseCount += 1;
      const response = params.response || {};
      if (params.type === 'Document' && params.frameId === mainFrameId) {
        documents.push({
          url: sanitizeUrl(response.url || ''),
          status: response.status,
          mimeType: response.mimeType || null,
        });
      }
      return;
    }
    if (message.method === 'Network.loadingFailed') {
      const entry = requests.get(params.requestId);
      if (!entry) return;
      if (params.canceled) return;
      failures.push({
        url: entry.url,
        type: entry.type,
        errorText: params.errorText || null,
        blockedReason: params.blockedReason || null,
      });
      return;
    }
    if (message.method === 'Page.javascriptDialogOpening') {
      dialogs.push({ type: params.type, message: params.message, url: sanitizeUrl(params.url || '') });
      cdp.send('Page.handleJavaScriptDialog', { accept: false }, sessionId).catch(() => {});
    }
  });

  return {
    documents,
    failures,
    dialogs,
    snapshot() {
      const mediaPattern = /\.(m3u8|mpd|mp4|m4s|ts|webm|m4a|aac|mp3)$/i;
      const licensePattern = /license|widevine|playready|fairplay/i;
      const adHostPattern = /(^|\.)((doubleclick|googlesyndication|googleadservices|adservice|adsystem|admaster|imasdk|scorecardresearch)\.)/i;
      const uniqueMedia = [];
      const uniqueLicenses = [];
      const hosts = new Map();
      for (const request of allRequests) {
        let host = null;
        try {
          host = new URL(request.url).hostname;
        } catch {}
        if (host) hosts.set(host, (hosts.get(host) || 0) + 1);
        if (licensePattern.test(request.url) && uniqueLicenses.length < 20) uniqueLicenses.push(request.url);
        if ((request.type === 'Media' || mediaPattern.test(request.url)) && uniqueMedia.length < 40) uniqueMedia.push(request.url);
      }
      const adLikeHosts = Array.from(hosts.keys()).filter((host) => adHostPattern.test(host)).slice(0, 20);
      return {
        requestCount: allRequests.length,
        responseCount,
        documents,
        failures: failures.slice(0, 20),
        failureCount: failures.length,
        uniqueness: {
          requestCountNote: 'request records are capped at 6000 per page',
        },
        mediaRequests: Array.from(new Set(uniqueMedia)),
        drmLicenseRequestCandidates: Array.from(new Set(uniqueLicenses)),
        adLikeHosts,
        topHosts: Array.from(hosts.entries())
          .sort((a, b) => b[1] - a[1])
          .slice(0, 25)
          .map(([host, count]) => ({ host, count })),
        dialogs,
      };
    },
  };
}

function frameTreeChildren(tree) {
  const frames = [];
  const walk = (node, isRoot) => {
    if (!node) return;
    if (!isRoot) frames.push(node.frame);
    for (const child of node.childFrames || []) walk(child, false);
  };
  walk(tree, true);
  return frames;
}

async function probeFrames(cdp, sessionId, mainFrameId, mainProbe) {
  const probes = [{ role: 'main', frameId: mainFrameId, ...mainProbe }];
  let tree = null;
  try {
    tree = await cdp.send('Page.getFrameTree', {}, sessionId);
  } catch {}
  const localChildren = tree ? frameTreeChildren(tree.frameTree).filter((frame) => frame.id !== mainFrameId) : [];
  for (const frame of localChildren.slice(0, 12)) {
    try {
      const world = await cdp.send('Page.createIsolatedWorld', {
        frameId: frame.id,
        worldName: 'netpulse-platform-probe',
      }, sessionId);
      const probe = await evaluate(cdp, sessionId, `(${pageProbe.toString()})(false)`, { contextId: world.executionContextId });
      probes.push({ role: 'child-frame', frameId: frame.id, url: frame.url || null, ...probe });
    } catch (error) {
      probes.push({ role: 'child-frame', frameId: frame.id, url: frame.url || null, error: String(error.message || error) });
    }
  }

  let targetInfos = [];
  try {
    const targets = await cdp.send('Target.getTargets');
    targetInfos = targets.targetInfos || [];
  } catch {}
  const iframeTargets = targetInfos.filter((target) => target.type === 'iframe');
  for (const target of iframeTargets.slice(0, 12)) {
    let attached = null;
    try {
      const attachedResult = await cdp.send('Target.attachToTarget', { targetId: target.targetId, flatten: true });
      attached = attachedResult.sessionId;
      await cdp.send('Runtime.enable', {}, attached);
      const probe = await evaluate(cdp, attached, `(${pageProbe.toString()})(false)`);
      probes.push({ role: 'oopif', targetId: target.targetId, url: target.url || null, ...probe });
    } catch (error) {
      probes.push({ role: 'oopif', targetId: target.targetId, url: target.url || null, error: String(error.message || error) });
    } finally {
      if (attached) {
        try {
          await cdp.send('Target.detachFromTarget', { sessionId: attached });
        } catch {}
      }
    }
  }

  return {
    probes,
    frameTree: tree ? { mainFrameUrl: tree.frameTree.frame.url || null, childFrameCount: localChildren.length } : null,
    oopifTargets: iframeTargets.map((target) => ({
      targetId: target.targetId,
      type: target.type,
      url: target.url ? sanitizeUrl(target.url) : null,
      title: target.title || null,
      attached: target.attached,
    })),
    oopifTargetCount: iframeTargets.length,
  };
}

async function probeTarget(target, args) {
  const label = sanitizeLabel(target.id || target.label || args.label || 'probe');
  await mkdir(args.out, { recursive: true });
  await mkdir(PROFILES_ROOT, { recursive: true });
  const profileDir = await mkdtemp(join(PROFILES_ROOT, 'profile-'));
  const result = {
    label,
    platform: target.platform || args.platform || null,
    kind: target.kind || 'ad-hoc',
    testUrl: target.url,
    description: target.description || null,
    detectOnlyConfigured: Boolean(target.detectOnly),
    probePlay: Boolean(target.play || args.play),
    startedAt: new Date().toISOString(),
    chromePath: CHROME,
    headless: !args.headed,
    access: {
      freshProfile: true,
      profileLocation: 'experiments/platforms/.profiles',
      profileDeleted: false,
      realUserCookiesUsed: false,
      cookiesExported: false,
      proxyUsed: false,
      verificationBypass: false,
    },
    screenshot: null,
  };

  let chrome = null;
  let collector = null;
  let sessionId = null;
  let mainFrameId = null;
  let framesResult = null;
  let initialProbe = null;

  try {
    chrome = await launchChrome(profileDir, !args.headed);
    const version = await chrome.cdp.send('Browser.getVersion');
    result.chromeVersion = version.product;
    result.userAgent = version.userAgent;

    const created = await chrome.cdp.send('Target.createTarget', { url: 'about:blank' });
    const attached = await chrome.cdp.send('Target.attachToTarget', { targetId: created.targetId, flatten: true });
    sessionId = attached.sessionId;
    await chrome.cdp.send('Page.enable', {}, sessionId);
    await chrome.cdp.send('Runtime.enable', {}, sessionId);
    await chrome.cdp.send('Network.enable', {}, sessionId);
    await chrome.cdp.send('Emulation.setDeviceMetricsOverride', {
      width: 1366,
      height: 900,
      deviceScaleFactor: 1,
      mobile: false,
    }, sessionId);

    const frameTree = await chrome.cdp.send('Page.getFrameTree', {}, sessionId);
    mainFrameId = frameTree.frameTree.frame.id;
    collector = await createCollector(chrome.cdp, sessionId, mainFrameId);

    let navigation = null;
    try {
      navigation = await chrome.cdp.send('Page.navigate', { url: target.url }, sessionId, target.loadTimeoutMs || 30000);
    } catch (error) {
      navigation = { errorText: String(error.message || error) };
    }
    result.navigation = {
      errorText: navigation.errorText || null,
      frameId: navigation.frameId || null,
      loaderId: navigation.loaderId || null,
    };

    const ready = await waitForReady(chrome.cdp, sessionId, target.loadTimeoutMs || 30000);
    result.navigation.readyStateComplete = ready;
    await sleep(target.settleMs ?? 6000);

    initialProbe = await evaluate(chrome.cdp, sessionId, `(${pageProbe.toString()})(true)`, { awaitPromise: true });
    framesResult = await probeFrames(chrome.cdp, sessionId, mainFrameId, initialProbe);

    result.page = {
      finalUrl: sanitizeUrl(initialProbe.locationHref),
      title: initialProbe.title,
      documentLang: initialProbe.documentLang,
      documentVisibilityState: initialProbe.documentVisibilityState,
      isChromeErrorPage: initialProbe.isChromeErrorPage,
      textLength: initialProbe.textLength,
      textSample: initialProbe.textSample,
      videoCountMainFrame: initialProbe.videos.length,
      iframeCountMainFrame: initialProbe.iframes.length,
      iframes: initialProbe.iframes,
      visibleDialogs: initialProbe.visibleDialogs,
      loginClickable: initialProbe.loginClickable,
      signals: initialProbe.signals,
      capabilities: initialProbe.capabilities,
      eme: initialProbe.eme,
    };
    result.frames = framesResult.probes.map((probe) => ({
      role: probe.role,
      frameId: probe.frameId || null,
      targetId: probe.targetId || null,
      url: probe.url ? sanitizeUrl(probe.url) : (probe.locationHref ? sanitizeUrl(probe.locationHref) : null),
      locationHref: probe.locationHref ? sanitizeUrl(probe.locationHref) : null,
      title: probe.title || null,
      videoCount: Array.isArray(probe.videos) ? probe.videos.length : 0,
      videos: probe.videos || [],
      iframeCount: Array.isArray(probe.iframes) ? probe.iframes.length : 0,
      iframes: probe.iframes || [],
      signals: probe.signals || null,
      capabilities: probe.capabilities || null,
      error: probe.error || null,
    }));
    result.iframeAnalysis = {
      frameTree: framesResult.frameTree,
      oopifTargetCount: framesResult.oopifTargetCount,
      oopifTargets: framesResult.oopifTargets,
    };
    result.videoCounts = {
      mainFrame: initialProbe.videos.length,
      childFrames: framesResult.probes.filter((probe) => probe.role === 'child-frame').reduce((sum, probe) => sum + (probe.videos ? probe.videos.length : 0), 0),
      oopif: framesResult.probes.filter((probe) => probe.role === 'oopif').reduce((sum, probe) => sum + (probe.videos ? probe.videos.length : 0), 0),
    };
    result.videoCounts.total = result.videoCounts.mainFrame + result.videoCounts.childFrames + result.videoCounts.oopif;

    if (target.play || args.play) {
      const playStart = await evaluate(chrome.cdp, sessionId, `(${playProbe.toString()})()`, { awaitPromise: false });
      await sleep(target.playMs ?? 10000);
      const afterState = await evaluate(chrome.cdp, sessionId, `(${playbackStateProbe.toString()})()`, { awaitPromise: false });
      let afterProbe = null;
      try {
        afterProbe = await evaluate(chrome.cdp, sessionId, `(${pageProbe.toString()})(false)`, { awaitPromise: false });
      } catch {}
      result.playback = {
        before: playStart,
        after: afterState,
        afterPage: afterProbe ? {
          signals: afterProbe.signals,
          videos: afterProbe.videos,
          visibleDialogs: afterProbe.visibleDialogs,
          harness: afterProbe.capabilities ? afterProbe.capabilities.harness : null,
        } : null,
        progressed: Boolean(
          playStart.found
          && afterState.found
          && afterState.currentTime > playStart.before.currentTime + 0.2,
        ),
      };
    }

    try {
      const screenshot = await chrome.cdp.send('Page.captureScreenshot', { format: 'png' }, sessionId, 20000);
      const screenshotFile = `${label}.png`;
      await writeFile(join(args.out, screenshotFile), Buffer.from(screenshot.data, 'base64'));
      result.screenshot = screenshotFile;
    } catch (error) {
      result.screenshotError = String(error.message || error);
    }

    result.network = collector.snapshot();
    result.finishedAt = new Date().toISOString();
  } catch (error) {
    result.error = {
      message: String(error.message || error),
      stack: String(error.stack || '').slice(0, 2000),
    };
    result.finishedAt = new Date().toISOString();
    if (collector) {
      try {
        result.network = collector.snapshot();
      } catch {}
    }
    if (chrome && chrome.stderr()) result.chromeStderrTail = chrome.stderr().slice(-1500);
  } finally {
    if (chrome) {
      try {
        await stopChrome(chrome);
      } catch {}
    }
    result.access.profileDeleted = await removeProfile(profileDir);
    try {
      const { readdir } = await import('node:fs/promises');
      const remaining = await readdir(PROFILES_ROOT);
      if (remaining.length === 0) await rm(PROFILES_ROOT, { recursive: true, force: true });
    } catch {}
  }

  const outputFile = join(args.out, `${label}.json`);
  await writeFile(outputFile, `${JSON.stringify(result, null, 2)}\n`);
  return { result, outputFile };
}

async function startHarnessServer(names) {
  const allowed = new Set(names);
  const server = createServer(async (request, response) => {
    try {
      const url = new URL(request.url, 'http://127.0.0.1');
      const name = decodeURIComponent(url.pathname.replace(/^\//, ''));
      if (!allowed.has(name)) {
        response.writeHead(404, { 'content-type': 'text/plain; charset=utf-8' });
        response.end('not found');
        return;
      }
      const body = await readFile(join(ROOT, 'harness', name));
      response.writeHead(200, { 'content-type': MIME[extname(name)] || 'application/octet-stream' });
      response.end(body);
    } catch {
      response.writeHead(404, { 'content-type': 'text/plain; charset=utf-8' });
      response.end('not found');
    }
  });
  await new Promise((resolveListen) => server.listen(0, '127.0.0.1', resolveListen));
  const { port } = server.address();
  return { server, baseUrl: `http://127.0.0.1:${port}/` };
}

function summarize(result) {
  const page = result.page || {};
  return {
    label: result.label,
    platform: result.platform,
    requested: result.testUrl,
    finalUrl: page.finalUrl || null,
    navigationError: result.navigation ? result.navigation.errorText : null,
    documents: result.network ? result.network.documents : [],
    isChromeErrorPage: page.isChromeErrorPage ?? null,
    textLength: page.textLength ?? null,
    videoCounts: result.videoCounts || null,
    iframeCount: page.iframeCountMainFrame ?? null,
    oopifCount: result.iframeAnalysis ? result.iframeAnalysis.oopifTargetCount : null,
    loginTextHits: page.signals ? page.signals.textHits.login : null,
    captchaTextHits: page.signals ? page.signals.textHits.captcha : null,
    geoTextHits: page.signals ? page.signals.textHits.geo : null,
    adTextHits: page.signals ? page.signals.textHits.ad : null,
    drmTextHits: page.signals ? page.signals.textHits.drm : null,
    eme: page.eme || null,
    playback: result.playback ? {
      before: result.playback.before.before || null,
      after: result.playback.after || null,
      progressed: result.playback.progressed,
    } : null,
    error: result.error ? result.error.message : null,
    screenshot: result.screenshot || null,
  };
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  let selected;
  if (args.url) {
    selected = [{
      id: args.label || 'ad-hoc',
      platform: args.platform,
      kind: 'ad-hoc',
      url: args.url,
      play: args.play,
      settleMs: 6000,
    }];
  } else {
    const config = JSON.parse(await readFile(join(ROOT, 'targets.json'), 'utf8'));
    selected = config.targets;
    if (args.targets.length > 0) {
      selected = selected.filter((target) => args.targets.includes(target.id));
      const missing = args.targets.filter((id) => !selected.some((target) => target.id === id));
      if (missing.length > 0) throw new Error(`unknown target: ${missing.join(', ')}`);
    } else if (!args.all) {
      throw new Error('use --all, --target <id>, or --url <url>');
    }
  }

  const harnessNames = selected
    .filter((target) => String(target.url).startsWith('harness:'))
    .map((target) => String(target.url).slice('harness:'.length));
  let harness = null;
  if (harnessNames.length > 0) {
    harness = await startHarnessServer([...harnessNames, 'vendor/hls.min.js', 'vendor/dash.all.min.js']);
  }

  const results = [];
  try {
    for (const target of selected) {
      const resolved = { ...target };
      if (String(target.url).startsWith('harness:')) {
        resolved.url = `${harness.baseUrl}${String(target.url).slice('harness:'.length)}`;
      }
      process.stdout.write(`probe ${resolved.id} ${resolved.url}\n`);
      const { result, outputFile } = await probeTarget(resolved, args);
      results.push(result);
      process.stdout.write(`${JSON.stringify(summarize(result))}\n`);
      process.stdout.write(`written ${outputFile}\n`);
    }
  } finally {
    if (harness) harness.server.close();
  }
}

main().catch((error) => {
  process.stderr.write(`${error.stack || error}\n`);
  process.exitCode = 1;
});
