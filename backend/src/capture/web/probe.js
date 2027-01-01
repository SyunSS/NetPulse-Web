(function () {
  'use strict';

  var STATE = __STATE_NAME__;
  var BINDING = __BINDING_NAME__;
  var now = performance.now.bind(performance);
  var timeOrigin = performance.timeOrigin;
  var getEntries = performance.getEntriesByType.bind(performance);
  var stringify = JSON.stringify;
  var Observer = PerformanceObserver;
  var raf = typeof window.requestAnimationFrame === 'function' ? window.requestAnimationFrame.bind(window) : null;
  var PromiseCtor = Promise;
  var observers = [];
  var resolvePaint;
  var painted = new PromiseCtor(function (resolve) { resolvePaint = resolve; });
  var binding = typeof globalThis[BINDING] === 'function' ? globalThis[BINDING] : null;
  var state = {
    lcp: [],
    shifts: [],
    longtasks: [],
    resourceEntries: 0,
    observe: {},
    errors: []
  };
  var seen = {
    lcp: Object.create(null),
    shifts: Object.create(null),
    longtasks: Object.create(null)
  };

  function safeString(value) {
    try {
      return stringify(value);
    } catch (error) {
      return null;
    }
  }

  function emit(kind, payload) {
    if (!binding) return;
    var text = safeString({ kind: kind, payload: payload });
    if (text === null) return;
    try {
      binding(text);
    } catch (error) {
      if (state.errors.length < 8) state.errors[state.errors.length] = 'binding: ' + String(error);
    }
  }

  function observe(type, handler) {
    var info = { supported: false, buffered: false, error: null };
    state.observe[type] = info;
    if (typeof Observer !== 'function') {
      info.error = 'PerformanceObserver unavailable';
      return;
    }
    try {
      var buffered = new Observer(function (list) {
        handler(list.getEntries());
      });
      buffered.observe({ type: type, buffered: true });
      observers.push({ observer: buffered, handler: handler });
      info.supported = true;
      info.buffered = true;
      return;
    } catch (error) {
      info.error = String(error);
    }
    try {
      var plain = new Observer(function (list) {
        handler(list.getEntries());
      });
      plain.observe({ type: type });
      observers.push({ observer: plain, handler: handler });
      info.supported = true;
    } catch (error) {
      info.error = String(error);
    }
  }

  function addLcp(entry) {
    var key = entry.startTime + '/' + (entry.size || 0) + '/' + (entry.id || '') + '/' + (entry.url || '');
    if (seen.lcp[key]) return;
    seen.lcp[key] = true;
    state.lcp[state.lcp.length] = {
      startTime: entry.startTime,
      renderTime: entry.renderTime,
      loadTime: entry.loadTime,
      size: entry.size,
      id: entry.id || '',
      url: entry.url || '',
      element: entry.element ? entry.element.tagName : null
    };
  }

  function addShift(entry) {
    var key = entry.startTime + '/' + entry.value;
    if (seen.shifts[key]) return;
    seen.shifts[key] = true;
    state.shifts[state.shifts.length] = {
      startTime: entry.startTime,
      value: entry.value,
      hadRecentInput: entry.hadRecentInput
    };
  }

  function addLongtask(entry) {
    var key = entry.startTime + '/' + entry.duration;
    if (seen.longtasks[key]) return;
    seen.longtasks[key] = true;
    state.longtasks[state.longtasks.length] = {
      startTime: entry.startTime,
      duration: entry.duration
    };
  }

  function computeCls() {
    var shifts = state.shifts;
    var max = 0;
    var current = 0;
    var first = 0;
    var last = 0;
    for (var index = 0; index < shifts.length; index += 1) {
      var shift = shifts[index];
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

  var NAV_KEYS = [
    'startTime', 'duration', 'redirectCount', 'type', 'nextHopProtocol', 'workerStart',
    'redirectStart', 'redirectEnd', 'fetchStart', 'domainLookupStart', 'domainLookupEnd',
    'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart', 'responseStart',
    'responseEnd', 'domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd',
    'domComplete', 'loadEventStart', 'loadEventEnd', 'transferSize', 'encodedBodySize',
    'decodedBodySize', 'responseStatus', 'activationStart'
  ];

  function navigationEntry() {
    var list;
    try {
      list = getEntries('navigation');
    } catch (error) {
      return null;
    }
    if (!list || list.length === 0) return null;
    var source = list[0];
    var output = {};
    for (var index = 0; index < NAV_KEYS.length; index += 1) {
      var key = NAV_KEYS[index];
      var value = source[key];
      output[key] = typeof value === 'number' ? value : null;
    }
    return output;
  }

  function paintEntries() {
    var list;
    try {
      list = getEntries('paint');
    } catch (error) {
      return [];
    }
    var output = [];
    if (!list) return output;
    for (var index = 0; index < list.length; index += 1) {
      output[output.length] = { name: list[index].name, startTime: list[index].startTime };
    }
    return output;
  }

  function snapshot() {
    for (const { observer, handler } of observers) {
      const entries = observer.takeRecords();
      if (entries.length) handler(entries);
    }
    var navigation = navigationEntry();
    var paints = paintEntries();
    var lcpLast = state.lcp.length > 0 ? state.lcp[state.lcp.length - 1] : null;
    var total = 0;
    var max = 0;
    for (var index = 0; index < state.longtasks.length; index += 1) {
      total += state.longtasks[index].duration;
      if (state.longtasks[index].duration > max) max = state.longtasks[index].duration;
    }
    return {
      url: location.href,
      origin: location.origin,
      top: window.top === window,
      visibility: document.visibilityState,
      timeOrigin: timeOrigin,
      now: now(),
      navigation: navigation,
      paints: paints,
      lcp: lcpLast ? { entry: lcpLast, candidateCount: state.lcp.length } : null,
      cls: { value: computeCls(), entryCount: state.shifts.length },
      longtasks: {
        count: state.longtasks.length,
        totalDuration: total,
        maxDuration: max
      },
      resourceEntryCount: state.resourceEntries,
      observe: state.observe,
      errors: state.errors
    };
  }

  async function visibleFrame() {
    do {
      while (document.visibilityState !== 'visible') {
        await new PromiseCtor(resolve => document.addEventListener('visibilitychange', resolve, { once: true }));
      }
      await new PromiseCtor(raf);
    } while (document.visibilityState !== 'visible');
  }

  async function nextFrame(requirePaint) {
    if (!raf) return -1;
    await visibleFrame();
    await visibleFrame();
    if (requirePaint && !paintEntries().some(entry => entry.name === 'first-contentful-paint')) {
      await painted;
      await visibleFrame();
    }
    return now();
  }

  observe('largest-contentful-paint', function (entries) {
    for (var index = 0; index < entries.length; index += 1) addLcp(entries[index]);
    emit('observer', { type: 'largest-contentful-paint', count: entries.length });
  });
  observe('layout-shift', function (entries) {
    for (var index = 0; index < entries.length; index += 1) addShift(entries[index]);
    emit('observer', { type: 'layout-shift', count: entries.length });
  });
  observe('longtask', function (entries) {
    for (var index = 0; index < entries.length; index += 1) addLongtask(entries[index]);
    emit('observer', { type: 'longtask', count: entries.length });
  });
  observe('paint', function (entries) {
    if (entries.some(entry => entry.name === 'first-contentful-paint')) resolvePaint();
    emit('observer', { type: 'paint', count: entries.length });
  });
  observe('navigation', function (entries) {
    emit('observer', { type: 'navigation', count: entries.length });
  });
  observe('resource', function (entries) {
    state.resourceEntries += entries.length;
    emit('observer', { type: 'resource', count: entries.length });
  });

  addEventListener('DOMContentLoaded', function () {
    emit('lifecycle', { name: 'domcontentloaded' });
  }, { once: true });
  addEventListener('load', function () {
    emit('lifecycle', { name: 'load' });
  }, { once: true });

  globalThis[STATE] = {
    snapshot: snapshot,
    nextFrame: nextFrame
  };
  emit('hello', { top: window.top === window });
})();
