(function () {
  'use strict';

  var BINDING = '__netpulseProbeEmit';
  var WORLD = 'netpulse-probe';
  var state = {
    version: 1,
    startedAt: performance.now(),
    timeOrigin: performance.timeOrigin,
    url: location.href,
    origin: location.origin,
    top: window.top === window,
    navigation: null,
    navigationSource: null,
    paints: [],
    lcp: [],
    cls: [],
    longtasks: [],
    resources: [],
    inputs: [],
    observe: {},
    bindingErrors: []
  };
  var observers = [];
  var handlers = {};
  var seen = {
    paint: Object.create(null),
    lcp: Object.create(null),
    cls: Object.create(null),
    longtask: Object.create(null),
    resource: Object.create(null)
  };

  function emit(kind, payload) {
    try {
      var binding = globalThis[BINDING];
      if (typeof binding === 'function') {
        binding(JSON.stringify({ kind: kind, payload: payload }));
      }
    } catch (error) {
      if (state.bindingErrors.length < 8) {
        state.bindingErrors.push(String(error));
      }
    }
  }

  function safeEntries(type) {
    try {
      return performance.getEntriesByType(type);
    } catch (error) {
      return [];
    }
  }

  function numberOrNull(value) {
    return typeof value === 'number' && isFinite(value) ? value : null;
  }

  var NAV_KEYS = [
    'startTime', 'duration', 'redirectCount', 'type', 'nextHopProtocol', 'workerStart',
    'redirectStart', 'redirectEnd', 'fetchStart', 'domainLookupStart', 'domainLookupEnd',
    'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart', 'responseStart',
    'responseEnd', 'domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd',
    'domComplete', 'loadEventStart', 'loadEventEnd', 'transferSize', 'encodedBodySize',
    'decodedBodySize', 'responseStatus', 'activationStart'
  ];

  function cloneNavigation(entry) {
    var out = {};
    for (var i = 0; i < NAV_KEYS.length; i++) {
      var key = NAV_KEYS[i];
      var value = entry[key];
      out[key] = typeof value === 'number' ? numberOrNull(value) : (value === undefined ? null : value);
    }
    return out;
  }

  var RESOURCE_KEYS = [
    'name', 'entryType', 'startTime', 'duration', 'initiatorType', 'nextHopProtocol',
    'workerStart', 'redirectStart', 'redirectEnd', 'fetchStart', 'domainLookupStart',
    'domainLookupEnd', 'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart',
    'responseStart', 'responseEnd', 'transferSize', 'encodedBodySize', 'decodedBodySize',
    'responseStatus', 'deliveryType', 'renderBlockingStatus'
  ];

  function cloneResource(entry) {
    var out = {};
    for (var i = 0; i < RESOURCE_KEYS.length; i++) {
      var key = RESOURCE_KEYS[i];
      var value = entry[key];
      out[key] = typeof value === 'number' ? numberOrNull(value) : (value === undefined ? null : value);
    }
    return out;
  }

  function cloneLcp(entry) {
    return {
      entryType: entry.entryType,
      startTime: entry.startTime,
      renderTime: numberOrNull(entry.renderTime),
      loadTime: numberOrNull(entry.loadTime),
      size: numberOrNull(entry.size),
      id: entry.id || '',
      url: entry.url || '',
      element: entry.element ? entry.element.tagName : null
    };
  }

  function addResource(entry, source) {
    var key = entry.name + '@' + entry.startTime + '/' + entry.initiatorType;
    if (seen.resource[key]) return;
    seen.resource[key] = true;
    var clone = cloneResource(entry);
    clone.source = source;
    state.resources.push(clone);
    emit('observer', { type: 'resource', index: state.resources.length, entry: clone });
  }

  function addPaint(entry) {
    var key = entry.name + '@' + entry.startTime;
    if (seen.paint[key]) return;
    seen.paint[key] = true;
    var clone = { name: entry.name, startTime: entry.startTime };
    state.paints.push(clone);
    emit('observer', { type: 'paint', entry: clone });
  }

  function addLcp(entry) {
    var key = entry.startTime + '/' + (entry.size || 0) + '/' + (entry.id || '') + '/' + (entry.url || '');
    if (seen.lcp[key]) return;
    seen.lcp[key] = true;
    var clone = cloneLcp(entry);
    state.lcp.push(clone);
    emit('observer', { type: 'lcp', entry: clone });
  }

  function addCls(entry) {
    var sources = [];
    if (entry.sources) {
      for (var i = 0; i < entry.sources.length; i++) {
        var source = entry.sources[i];
        sources.push({
          node: source.node ? source.node.tagName : null,
          previousRect: source.previousRect || null,
          currentRect: source.currentRect || null
        });
      }
    }
    var key = entry.startTime + '/' + entry.value;
    if (seen.cls[key]) return;
    seen.cls[key] = true;
    var clone = {
      startTime: entry.startTime,
      value: entry.value,
      hadRecentInput: entry.hadRecentInput,
      lastInputTime: numberOrNull(entry.lastInputTime),
      sources: sources
    };
    state.cls.push(clone);
    emit('observer', { type: 'layout-shift', entry: clone });
  }

  function addLongtask(entry) {
    var attribution = [];
    if (entry.attribution) {
      for (var i = 0; i < entry.attribution.length; i++) {
        var source = entry.attribution[i];
        attribution.push({
          name: source.name || '',
          entryType: source.entryType || '',
          containerType: source.containerType || '',
          containerId: source.containerId || '',
          containerName: source.containerName || '',
          containerSrc: source.containerSrc || ''
        });
      }
    }
    var clone = {
      startTime: entry.startTime,
      duration: entry.duration,
      name: entry.name || 'self',
      attribution: attribution
    };
    var key = clone.startTime + '/' + clone.duration;
    if (seen.longtask[key]) return;
    seen.longtask[key] = true;
    state.longtasks.push(clone);
    emit('observer', { type: 'longtask', entry: clone });
  }

  function observe(type, handler) {
    handlers[type] = handler;
    var info = { supported: false, buffered: false, error: null };
    state.observe[type] = info;
    if (typeof PerformanceObserver !== 'function') {
      info.error = 'PerformanceObserver unavailable';
      return;
    }
    try {
      var bufferedObserver = new PerformanceObserver(function (list) {
        handler(list.getEntries());
      });
      bufferedObserver.observe({ type: type, buffered: true });
      observers.push({ type: type, observer: bufferedObserver });
      info.supported = true;
      info.buffered = true;
      return;
    } catch (error) {
      info.error = String(error);
    }
    try {
      var plainObserver = new PerformanceObserver(function (list) {
        handler(list.getEntries());
      });
      plainObserver.observe({ type: type });
      observers.push({ type: type, observer: plainObserver });
      info.supported = true;
      info.buffered = false;
    } catch (error) {
      info.error = String(error);
    }
  }

  function readNavigation(source) {
    var entries = safeEntries('navigation');
    if (entries.length > 0) {
      state.navigation = cloneNavigation(entries[0]);
      state.navigationSource = source;
    }
  }

  function readPaints(source) {
    var entries = safeEntries('paint');
    for (var i = 0; i < entries.length; i++) {
      addPaint(entries[i]);
    }
  }

  function readResources(source) {
    var entries = safeEntries('resource');
    for (var i = 0; i < entries.length; i++) {
      addResource(entries[i], source);
    }
  }

  function flush() {
    for (var i = 0; i < observers.length; i++) {
      var entry = observers[i];
      try {
        var records = entry.observer.takeRecords();
        if (records.length > 0 && handlers[entry.type]) {
          handlers[entry.type](records);
        }
      } catch (error) {
        if (state.bindingErrors.length < 8) {
          state.bindingErrors.push('flush ' + entry.type + ': ' + String(error));
        }
      }
    }
  }

  function computeCls() {
    var shifts = state.cls.slice().sort(function (a, b) {
      return a.startTime - b.startTime;
    });
    var max = 0;
    var current = 0;
    var first = 0;
    var last = 0;
    for (var i = 0; i < shifts.length; i++) {
      var shift = shifts[i];
      if (shift.hadRecentInput) continue;
      if (current === 0) {
        current = shift.value;
        first = shift.startTime;
        last = shift.startTime;
      } else if (shift.startTime - last < 1000 && shift.startTime - first < 5000) {
        current += shift.value;
        last = shift.startTime;
      } else {
        current = shift.value;
        first = shift.startTime;
        last = shift.startTime;
      }
      if (current > max) max = current;
    }
    return max;
  }

  function snapshot() {
    flush();
    readNavigation('settle');
    readPaints('settle');
    readResources('settle');
    var lcpSorted = state.lcp.slice().sort(function (a, b) {
      return a.startTime - b.startTime;
    });
    var lcp = lcpSorted.length > 0 ? lcpSorted[lcpSorted.length - 1] : null;
    var totalLongtask = 0;
    var maxLongtask = 0;
    for (var i = 0; i < state.longtasks.length; i++) {
      totalLongtask += state.longtasks[i].duration;
      if (state.longtasks[i].duration > maxLongtask) maxLongtask = state.longtasks[i].duration;
    }
    return {
      version: state.version,
      startedAt: state.startedAt,
      now: performance.now(),
      timeOrigin: state.timeOrigin,
      url: location.href,
      origin: location.origin,
      top: window.top === window,
      visibility: document.visibilityState,
      hasFocus: typeof document.hasFocus === 'function' ? document.hasFocus() : null,
      navigation: state.navigation,
      navigationSource: state.navigationSource,
      paints: state.paints.slice(),
      lcp: lcp ? { entry: lcp, candidateCount: lcpSorted.length } : null,
      cls: { value: computeCls(), entryCount: state.cls.length, entries: state.cls.slice() },
      longtasks: {
        count: state.longtasks.length,
        totalDuration: totalLongtask,
        maxDuration: maxLongtask,
        entries: state.longtasks.slice()
      },
      resources: state.resources.slice(),
      inputs: state.inputs.slice(),
      observe: state.observe,
      bindingErrors: state.bindingErrors.slice()
    };
  }

  function nextFrame() {
    if (document.visibilityState === 'hidden') {
      return Promise.resolve(-1);
    }
    return new Promise(function (resolve) {
      requestAnimationFrame(function () {
        requestAnimationFrame(function () {
          resolve(performance.now());
        });
      });
    });
  }

  observe('navigation', function (entries) {
    for (var i = 0; i < entries.length; i++) {
      state.navigation = cloneNavigation(entries[i]);
      state.navigationSource = 'observer';
      emit('observer', { type: 'navigation', entry: state.navigation });
    }
  });
  observe('paint', function (entries) {
    for (var i = 0; i < entries.length; i++) addPaint(entries[i]);
  });
  observe('largest-contentful-paint', function (entries) {
    for (var i = 0; i < entries.length; i++) addLcp(entries[i]);
  });
  observe('layout-shift', function (entries) {
    for (var i = 0; i < entries.length; i++) addCls(entries[i]);
  });
  observe('longtask', function (entries) {
    for (var i = 0; i < entries.length; i++) addLongtask(entries[i]);
  });
  observe('resource', function (entries) {
    for (var i = 0; i < entries.length; i++) addResource(entries[i], 'observer');
  });

  readNavigation('document-start');
  ['keydown', 'pointerdown', 'mousedown', 'touchstart', 'click'].forEach(function (type) {
    addEventListener(type, function (event) {
      state.inputs.push({ type: type, startTime: performance.now(), trusted: event.isTrusted });
      emit('input', { type: type, startTime: performance.now(), trusted: event.isTrusted });
    }, true);
  });
  emit('hello', {
    url: location.href,
    top: window.top === window,
    timeOrigin: performance.timeOrigin,
    startedAt: state.startedAt,
    navigation: state.navigation
  });

  addEventListener('DOMContentLoaded', function () {
    readNavigation('domcontentloaded');
    readPaints('domcontentloaded');
    readResources('domcontentloaded');
    emit('domcontentloaded', {
      url: location.href,
      top: window.top === window,
      navigation: state.navigation,
      paints: state.paints.length,
      resources: state.resources.length
    });
  }, { once: true });

  addEventListener('load', function () {
    readNavigation('load');
    readPaints('load');
    readResources('load');
    emit('load', {
      url: location.href,
      top: window.top === window,
      navigation: state.navigation,
      paints: state.paints.length,
      resources: state.resources.length
    });
  }, { once: true });

  globalThis.__netpulseProbe = {
    world: WORLD,
    snapshot: snapshot,
    flush: flush,
    nextFrame: nextFrame,
    state: state
  };
})();
