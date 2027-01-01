(() => {
  'use strict';
  if (window.__videoProbe) return;

  const version = 1;
  const now = () => performance.now();
  const state = {
    instance: Math.random().toString(36).slice(2, 12),
    startAt: now(),
    elements: new Map(),
    elementSeq: 0,
    mediaSources: new Map(),
    mediaSourceSeq: 0,
    sourceBuffers: new Map(),
    sourceBufferSeq: 0,
    blobs: [],
    createdUrls: new Map(),
    revokedUrls: [],
    fetches: [],
    xhrs: [],
    errors: [],
    rateChanges: [],
    rvfcSupported: typeof HTMLVideoElement !== 'undefined' && typeof HTMLVideoElement.prototype.requestVideoFrameCallback === 'function',
  };

  const EVENT_TYPES = [
    'loadstart', 'loadedmetadata', 'loadeddata', 'canplay', 'canplaythrough',
    'playing', 'waiting', 'stalled', 'seeking', 'seeked', 'play', 'pause',
    'ended', 'error', 'abort', 'emptied', 'durationchange', 'suspend', 'ratechange',
  ];

  let intersectionObserver = null;
  if (typeof IntersectionObserver === 'function') {
    intersectionObserver = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        const rec = state.elements.get(entry.target);
        if (!rec) continue;
        rec.intersectionRatio = entry.intersectionRatio;
        rec.isIntersecting = entry.isIntersecting;
        rec.maxIntersectionRatio = Math.max(rec.maxIntersectionRatio, entry.intersectionRatio);
      }
    }, { threshold: [0, 0.01, 0.25, 0.5, 0.75, 1] });
  }

  function bufferedRanges(element) {
    const ranges = [];
    try {
      for (let i = 0; i < element.buffered.length && i < 6; i += 1) {
        ranges.push([element.buffered.start(i), element.buffered.end(i)]);
      }
    } catch (error) {
      return ranges;
    }
    return ranges;
  }

  function recordEvent(rec, event) {
    if (rec.events.length >= 400) return;
    rec.events.push({
      type: event.type,
      atMs: now(),
      currentTime: rec.el.currentTime,
      readyState: rec.el.readyState,
      paused: rec.el.paused,
      seeking: rec.el.seeking,
      networkState: rec.el.networkState,
      rate: rec.el.playbackRate,
      errorCode: rec.el.error ? rec.el.error.code : null,
      buffered: bufferedRanges(rec.el),
    });
  }

  function attachRvfc(rec) {
    if (!state.rvfcSupported || rec.rvfcAttached) return;
    rec.rvfcAttached = true;
    const el = rec.el;
    const onFrame = (timestamp, metadata) => {
      const rvfc = rec.rvfc;
      const at = now();
      if (rvfc.count === 0) {
        rvfc.firstAtMs = at;
        rvfc.firstTimestamp = timestamp;
        rvfc.firstMediaTime = metadata.mediaTime;
        rvfc.firstPresentedFrames = metadata.presentedFrames;
        rvfc.firstWidth = metadata.width;
        rvfc.firstHeight = metadata.height;
        rvfc.expectedDisplayTime = metadata.expectedDisplayTime;
      } else {
        const gap = at - rvfc.lastAtMs;
        if (gap > rvfc.maxGapMs) rvfc.maxGapMs = gap;
      }
      rvfc.count += 1;
      rvfc.lastAtMs = at;
      if (rvfc.times.length < 4000) rvfc.times.push(at);
      rvfc.lastTimestamp = timestamp;
      rvfc.lastMediaTime = metadata.mediaTime;
      rvfc.lastPresentedFrames = metadata.presentedFrames;
      rvfc.lastWidth = metadata.width;
      rvfc.lastHeight = metadata.height;
      try {
        el.requestVideoFrameCallback(onFrame);
      } catch (error) {
        rec.rvfcAttached = false;
      }
    };
    try {
      el.requestVideoFrameCallback(onFrame);
    } catch (error) {
      rec.rvfcAttached = false;
    }
  }

  function register(el) {
    if (!(el instanceof HTMLVideoElement)) return null;
    let rec = state.elements.get(el);
    if (rec) return rec;
    rec = {
      id: `el${++state.elementSeq}`,
      el,
      registeredAt: now(),
      events: [],
      playCalls: [],
      pauseCalls: [],
      seeks: [],
      rateChanges: [],
      intersectionRatio: 0,
      maxIntersectionRatio: 0,
      isIntersecting: false,
      rvfc: {
        count: 0,
        firstAtMs: null,
        lastAtMs: null,
        times: [],
        maxGapMs: 0,
        firstMediaTime: null,
        lastMediaTime: null,
        firstPresentedFrames: null,
        lastPresentedFrames: null,
        firstWidth: null,
        firstHeight: null,
        lastWidth: null,
        lastHeight: null,
        expectedDisplayTime: null,
      },
    };
    state.elements.set(el, rec);
    for (const type of EVENT_TYPES) {
      el.addEventListener(type, (event) => recordEvent(rec, event), true);
    }
    attachRvfc(rec);
    if (intersectionObserver) {
      try {
        intersectionObserver.observe(el);
      } catch (error) {
        // 元素尚未进入文档时观察会失败，后续 mutation 会再次注册
      }
    }
    return rec;
  }

  const originalPlay = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function play() {
    const rec = register(this);
    const call = { atMs: now(), resolved: false, rejectedName: null };
    if (rec) rec.playCalls.push(call);
    let promise;
    try {
      promise = originalPlay.apply(this, arguments);
    } catch (error) {
      call.rejectedName = error && error.name;
      throw error;
    }
    if (promise && typeof promise.then === 'function') {
      promise.then(() => {
        call.resolved = true;
        call.resolvedAtMs = now();
      }, (error) => {
        call.rejectedName = error && error.name;
        call.rejectedAtMs = now();
      });
    }
    return promise;
  };

  const originalPause = HTMLMediaElement.prototype.pause;
  HTMLMediaElement.prototype.pause = function pause() {
    const rec = register(this);
    if (rec) rec.pauseCalls.push({ atMs: now() });
    return originalPause.apply(this, arguments);
  };

  const currentTimeDescriptor = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'currentTime');
  if (currentTimeDescriptor && currentTimeDescriptor.set) {
    Object.defineProperty(HTMLMediaElement.prototype, 'currentTime', {
      configurable: true,
      enumerable: currentTimeDescriptor.enumerable,
      get: currentTimeDescriptor.get,
      set(value) {
        const rec = register(this);
        if (rec) rec.seeks.push({ atMs: now(), from: this.currentTime, to: value });
        return currentTimeDescriptor.set.call(this, value);
      },
    });
  }

  const playbackRateDescriptor = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'playbackRate');
  if (playbackRateDescriptor && playbackRateDescriptor.set) {
    Object.defineProperty(HTMLMediaElement.prototype, 'playbackRate', {
      configurable: true,
      enumerable: playbackRateDescriptor.enumerable,
      get: playbackRateDescriptor.get,
      set(value) {
        const rec = register(this);
        if (rec) rec.rateChanges.push({ atMs: now(), value });
        state.rateChanges.push({ atMs: now(), value, elementId: rec ? rec.id : null });
        return playbackRateDescriptor.set.call(this, value);
      },
    });
  }

  function ensureMediaSource(mediaSource) {
    let rec = state.mediaSources.get(mediaSource);
    if (!rec) {
      rec = {
        id: `ms${++state.mediaSourceSeq}`,
        mediaSource,
        blobUrl: null,
        sourceBuffers: [],
        createdAt: now(),
      };
      state.mediaSources.set(mediaSource, rec);
    }
    return rec;
  }

  const originalCreateObjectURL = URL.createObjectURL;
  URL.createObjectURL = function createObjectURL(object) {
    const url = originalCreateObjectURL.apply(this, arguments);
    try {
      if (typeof MediaSource !== 'undefined' && object instanceof MediaSource) {
        const rec = ensureMediaSource(object);
        rec.blobUrl = url;
        state.createdUrls.set(url, { kind: 'mediasource', mediaSourceId: rec.id, atMs: now() });
      } else if (typeof Blob !== 'undefined' && object instanceof Blob) {
        const entry = { url, size: object.size, type: object.type, atMs: now() };
        state.blobs.push(entry);
        state.createdUrls.set(url, { kind: 'blob', size: object.size, type: object.type, atMs: now() });
      }
    } catch (error) {
      // 记录失败不影响页面行为
    }
    return url;
  };

  const originalRevokeObjectURL = URL.revokeObjectURL;
  URL.revokeObjectURL = function revokeObjectURL(url) {
    state.revokedUrls.push({ url, atMs: now() });
    return originalRevokeObjectURL.apply(this, arguments);
  };

  if (typeof MediaSource !== 'undefined' && MediaSource.prototype.addSourceBuffer) {
    const originalAddSourceBuffer = MediaSource.prototype.addSourceBuffer;
    MediaSource.prototype.addSourceBuffer = function addSourceBuffer(mime) {
      const sourceBuffer = originalAddSourceBuffer.apply(this, arguments);
      try {
        const msRec = ensureMediaSource(this);
        const sbRec = {
          id: `sb${++state.sourceBufferSeq}`,
          mime,
          appendCount: 0,
          appendedBytes: 0,
          appends: [],
          createdAt: now(),
        };
        msRec.sourceBuffers.push(sbRec);
        state.sourceBuffers.set(sourceBuffer, sbRec);
      } catch (error) {
        // 忽略探针侧记录失败
      }
      return sourceBuffer;
    };
  }

  if (typeof SourceBuffer !== 'undefined' && SourceBuffer.prototype.appendBuffer) {
    const originalAppendBuffer = SourceBuffer.prototype.appendBuffer;
    SourceBuffer.prototype.appendBuffer = function appendBuffer(data) {
      try {
        const rec = state.sourceBuffers.get(this);
        let bytes = 0;
        if (data instanceof ArrayBuffer) bytes = data.byteLength;
        else if (ArrayBuffer.isView(data)) bytes = data.byteLength;
        else if (data && typeof data.byteLength === 'number') bytes = data.byteLength;
        if (rec) {
          rec.appendCount += 1;
          rec.appendedBytes += bytes;
          if (rec.appends.length < 400) rec.appends.push({ atMs: now(), bytes });
        }
      } catch (error) {
        // 忽略探针侧记录失败
      }
      return originalAppendBuffer.apply(this, arguments);
    };
  }

  const originalFetch = window.fetch;
  if (typeof originalFetch === 'function') {
    window.fetch = function fetch(input, init) {
      let url = '';
      try {
        url = typeof input === 'string' ? input : (input && input.url) || String(input);
        url = new URL(url, location.href).href;
      } catch (error) {
        url = String(input);
      }
      const entry = {
        url,
        method: (init && init.method) || (input && input.method) || 'GET',
        atMs: now(),
        status: null,
        contentLength: null,
        responseUrl: null,
        error: null,
      };
      state.fetches.push(entry);
      const promise = originalFetch.apply(this, arguments);
      promise.then((response) => {
        entry.status = response.status;
        entry.responseUrl = response.url || null;
        const contentLength = response.headers.get('content-length');
        if (contentLength !== null) entry.contentLength = Number(contentLength);
      }, (error) => {
        entry.error = error && (error.name || String(error));
      });
      return promise;
    };
  }

  if (typeof XMLHttpRequest !== 'undefined') {
    const originalOpen = XMLHttpRequest.prototype.open;
    XMLHttpRequest.prototype.open = function open(method, url) {
      this.__videoProbeUrl = url;
      this.__videoProbeMethod = method;
      return originalOpen.apply(this, arguments);
    };
    const originalSend = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.send = function send() {
      const entry = {
        url: String(this.__videoProbeUrl || ''),
        method: this.__videoProbeMethod || 'GET',
        atMs: now(),
        status: null,
        responseBytes: null,
        error: null,
      };
      state.xhrs.push(entry);
      this.addEventListener('loadend', () => {
        entry.status = this.status;
        try {
          if (this.responseType === 'arraybuffer' && this.response) entry.responseBytes = this.response.byteLength;
          else if (typeof this.response === 'string') entry.responseBytes = this.response.length;
          else if (typeof Blob !== 'undefined' && this.response instanceof Blob) entry.responseBytes = this.response.size;
        } catch (error) {
          // 忽略
        }
      });
      return originalSend.apply(this, arguments);
    };
  }

  window.addEventListener('error', (event) => {
    state.errors.push({ type: 'error', atMs: now(), message: String(event.message), source: event.filename || null });
  });
  window.addEventListener('unhandledrejection', (event) => {
    const reason = event.reason;
    state.errors.push({
      type: 'unhandledrejection',
      atMs: now(),
      message: reason && reason.name ? `${reason.name}: ${reason.message}` : String(reason),
    });
  });

  function scan() {
    for (const video of document.querySelectorAll('video')) register(video);
  }

  const mutationObserver = new MutationObserver(() => scan());
  try {
    mutationObserver.observe(document, { subtree: true, childList: true });
  } catch (error) {
    // 文档尚未就绪
  }
  document.addEventListener('DOMContentLoaded', scan, { once: true });
  scan();

  function ancestorInfo(el) {
    const result = [];
    let node = el;
    for (let i = 0; node && i < 5; i += 1) {
      if (node.getAttribute) {
        const attrs = {};
        for (const name of ['id', 'class', 'data-ad', 'data-label', 'role', 'aria-label']) {
          const value = node.getAttribute(name);
          if (value) attrs[name] = value;
        }
        if (Object.keys(attrs).length > 0) result.push({ tag: node.tagName, attrs });
      }
      node = node.parentElement;
    }
    return result;
  }

  function elementLabel(el) {
    try {
      const holder = el.closest('[data-label]');
      if (holder) return holder.getAttribute('data-label');
    } catch (error) {
      // 忽略
    }
    return el.id || null;
  }

  function summarizeElement(rec) {
    const el = rec.el;
    let quality = null;
    try {
      if (typeof el.getVideoPlaybackQuality === 'function') {
        const q = el.getVideoPlaybackQuality();
        quality = {
          creationTime: q.creationTime,
          totalVideoFrames: q.totalVideoFrames,
          droppedVideoFrames: q.droppedVideoFrames,
          corruptedVideoFrames: q.corruptedVideoFrames,
        };
      }
    } catch (error) {
      quality = null;
    }
    const rect = el.getBoundingClientRect();
    return {
      id: rec.id,
      label: elementLabel(el),
      currentSrc: el.currentSrc,
      srcAttr: el.getAttribute('src'),
      rect: { x: rect.x, y: rect.y, width: rect.width, height: rect.height },
      intersectionRatio: rec.intersectionRatio,
      maxIntersectionRatio: rec.maxIntersectionRatio,
      isIntersecting: rec.isIntersecting,
      muted: el.muted,
      defaultMuted: el.defaultMuted,
      autoplay: el.autoplay,
      loop: el.loop,
      paused: el.paused,
      ended: el.ended,
      readyState: el.readyState,
      networkState: el.networkState,
      duration: Number.isFinite(el.duration) ? el.duration : null,
      currentTime: el.currentTime,
      playbackRate: el.playbackRate,
      videoWidth: el.videoWidth,
      videoHeight: el.videoHeight,
      hasMediaKeys: Boolean(el.mediaKeys),
      error: el.error ? { code: el.error.code, message: el.error.message } : null,
      buffered: bufferedRanges(el),
      playCalls: rec.playCalls,
      pauseCalls: rec.pauseCalls,
      seeks: rec.seeks,
      rateChanges: rec.rateChanges,
      rvfc: rec.rvfc,
      quality,
      events: rec.events,
      ancestors: ancestorInfo(el),
    };
  }

  function report() {
    const elements = Array.from(state.elements.values()).map(summarizeElement);
    const mediaSources = Array.from(state.mediaSources.values()).map((rec) => ({
      id: rec.id,
      blobUrl: rec.blobUrl,
      createdAt: rec.createdAt,
      duration: Number.isFinite(rec.mediaSource.duration) ? rec.mediaSource.duration : null,
      readyState: rec.mediaSource.readyState,
      elementIds: elements.filter((element) => element.currentSrc && rec.blobUrl && element.currentSrc === rec.blobUrl).map((element) => element.id),
      sourceBuffers: rec.sourceBuffers.map((sb) => ({
        id: sb.id,
        mime: sb.mime,
        appendCount: sb.appendCount,
        appendedBytes: sb.appendedBytes,
        appends: sb.appends,
      })),
    }));
    let resources = [];
    try {
      resources = performance.getEntriesByType('resource').map((entry) => ({
        name: entry.name,
        initiatorType: entry.initiatorType,
        startTime: entry.startTime,
        duration: entry.duration,
        transferSize: entry.transferSize,
        encodedBodySize: entry.encodedBodySize,
        decodedBodySize: entry.decodedBodySize,
        responseStatus: typeof entry.responseStatus === 'number' ? entry.responseStatus : null,
        domainLookupStart: entry.domainLookupStart,
        domainLookupEnd: entry.domainLookupEnd,
        connectStart: entry.connectStart,
        connectEnd: entry.connectEnd,
      }));
    } catch (error) {
      resources = [];
    }
    let fixture = null;
    try {
      if (window.__fixture) fixture = JSON.parse(JSON.stringify(window.__fixture));
    } catch (error) {
      fixture = null;
    }
    return {
      probeVersion: version,
      instance: state.instance,
      doc: {
        url: location.href,
        origin: location.origin,
        title: document.title,
        visibilityState: document.visibilityState,
        hasFocus: document.hasFocus(),
        isTop: window.top === window,
        readyState: document.readyState,
        timeOrigin: performance.timeOrigin,
      },
      rvfcSupported: state.rvfcSupported,
      elements,
      mediaSources,
      blobs: state.blobs,
      createdUrls: Array.from(state.createdUrls.entries()).map(([url, value]) => ({ url, ...value })),
      revokedUrls: state.revokedUrls,
      fetches: state.fetches,
      xhrs: state.xhrs,
      resources,
      rateChanges: state.rateChanges,
      errors: state.errors,
      eme: {
        apiPresent: typeof navigator.requestMediaKeySystemAccess === 'function',
        mediaKeysPresent: typeof window.MediaKeys === 'function',
      },
      fixture,
    };
  }

  window.__videoProbe = { version, report };
})();
