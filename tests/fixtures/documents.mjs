const INSTRUMENTATION = `
(function () {
  var fixture = {
    lcpEntries: [],
    layoutShifts: [],
    longTasks: [],
    resources: [],
    errors: [],
    events: [],
    fetches: [],
    videos: [],
    frames: [],
    pageData: {},
    loaded: false
  };
  fixture.timeOrigin = performance.timeOrigin;
  fixture.lcp = function () {
    if (!fixture.lcpEntries.length) return null;
    return fixture.lcpEntries[fixture.lcpEntries.length - 1].startTime;
  };
  fixture.cls = function () {
    var total = 0;
    var session = null;
    for (var index = 0; index < fixture.layoutShifts.length; index += 1) {
      var shift = fixture.layoutShifts[index];
      if (shift.hadRecentInput) continue;
      if (!session || shift.startTime - session.last > 1000 || shift.startTime - session.first > 5000) {
        if (session) total = Math.max(total, session.value);
        session = { value: shift.value, first: shift.startTime, last: shift.startTime };
      } else {
        session.value += shift.value;
        session.last = shift.startTime;
      }
    }
    if (session) total = Math.max(total, session.value);
    return total;
  };
  fixture.snapshot = function () {
    var navigation = performance.getEntriesByType("navigation")[0] || null;
    return {
      page: location.pathname,
      pageKind: document.body ? document.body.getAttribute("data-page") : null,
      title: document.title,
      loaded: fixture.loaded,
      timeOrigin: fixture.timeOrigin,
      now: performance.now(),
      lcp: fixture.lcp(),
      lcpEntries: fixture.lcpEntries.slice(),
      cls: fixture.cls(),
      layoutShifts: fixture.layoutShifts.slice(),
      longTasks: fixture.longTasks.slice(),
      resources: fixture.resources.slice(),
      errors: fixture.errors.slice(),
      events: fixture.events.slice(),
      fetches: fixture.fetches.slice(),
      frames: fixture.frames.slice(),
      pageData: fixture.pageData,
      videos: fixture.videos.map(function (video) {
        var element = document.getElementById(video.id);
        return {
          id: video.id,
          srcHistory: video.srcHistory.slice(),
          events: video.events.slice(),
          samples: video.samples.slice(),
          errors: video.errors.slice(),
          live: element ? {
            currentSrc: element.currentSrc || element.src,
            currentTime: element.currentTime,
            paused: element.paused,
            ended: element.ended,
            readyState: element.readyState,
            networkState: element.networkState,
            duration: Number.isFinite(element.duration) ? element.duration : null,
            bufferedEnd: element.buffered.length ? element.buffered.end(element.buffered.length - 1) : 0
          } : null
        };
      }),
      navigation: navigation ? {
        startTime: navigation.startTime,
        responseStart: navigation.responseStart,
        domContentLoadedEventEnd: navigation.domContentLoadedEventEnd,
        loadEventEnd: navigation.loadEventEnd,
        transferSize: navigation.transferSize,
        duration: navigation.duration
      } : null
    };
  };
  fixture.trackVideo = function (id) {
    var element = document.getElementById(id);
    var record = {
      id: id,
      srcHistory: [element.currentSrc || element.src],
      events: [],
      samples: [],
      errors: []
    };
    fixture.videos.push(record);
    var eventNames = [
      "loadstart", "loadedmetadata", "loadeddata", "canplay", "canplaythrough",
      "play", "playing", "pause", "waiting", "stalled", "seeking", "seeked",
      "ended", "error", "progress", "suspend", "abort", "emptied"
    ];
    eventNames.forEach(function (name) {
      element.addEventListener(name, function () {
        var currentSrc = element.currentSrc || element.src;
        if (record.srcHistory[record.srcHistory.length - 1] !== currentSrc) record.srcHistory.push(currentSrc);
        record.events.push({
          name: name,
          at: Math.round(performance.now()),
          currentTime: Math.round(element.currentTime * 1000) / 1000,
          readyState: element.readyState,
          src: currentSrc
        });
        if (name === "error") {
          record.errors.push({
            at: Math.round(performance.now()),
            code: element.error ? element.error.code : null,
            message: element.error ? element.error.message : null
          });
        }
      });
    });
    setInterval(function () {
      if (element.readyState === 0) return;
      var last = record.samples[record.samples.length - 1];
      var sample = {
        at: Math.round(performance.now()),
        currentTime: Math.round(element.currentTime * 1000) / 1000,
        paused: element.paused,
        readyState: element.readyState,
        bufferedEnd: element.buffered.length ? Math.round(element.buffered.end(element.buffered.length - 1) * 1000) / 1000 : 0
      };
      if (!last || last.currentTime !== sample.currentTime || last.readyState !== sample.readyState || last.paused !== sample.paused) {
        record.samples.push(sample);
      }
    }, 200);
    return record;
  };
  fixture.videoState = function (id) {
    var element = document.getElementById(id);
    if (!element) return null;
    return {
      currentSrc: element.currentSrc || element.src,
      currentTime: element.currentTime,
      paused: element.paused,
      ended: element.ended,
      readyState: element.readyState,
      networkState: element.networkState,
      duration: Number.isFinite(element.duration) ? element.duration : null,
      bufferedEnd: element.buffered.length ? element.buffered.end(element.buffered.length - 1) : 0
    };
  };
  window.__fixture = fixture;
  try {
    new PerformanceObserver(function (list) {
      list.getEntries().forEach(function (entry) {
        var element = entry.element;
        fixture.lcpEntries.push({
          startTime: entry.startTime,
          renderTime: entry.renderTime,
          loadTime: entry.loadTime,
          size: entry.size,
          tag: element ? element.tagName : null,
          id: element && element.id ? element.id : null,
          url: entry.url || (element && element.currentSrc) || null
        });
      });
    }).observe({ type: "largest-contentful-paint", buffered: true });
  } catch (error) {
    fixture.errors.push({ message: String(error), at: performance.now(), source: "lcp-observer" });
  }
  try {
    new PerformanceObserver(function (list) {
      list.getEntries().forEach(function (entry) {
        fixture.layoutShifts.push({
          value: entry.value,
          startTime: entry.startTime,
          hadRecentInput: entry.hadRecentInput
        });
      });
    }).observe({ type: "layout-shift", buffered: true });
  } catch (error) {
    fixture.errors.push({ message: String(error), at: performance.now(), source: "layout-shift-observer" });
  }
  try {
    new PerformanceObserver(function (list) {
      list.getEntries().forEach(function (entry) {
        fixture.longTasks.push({
          name: entry.name,
          startTime: entry.startTime,
          duration: entry.duration
        });
      });
    }).observe({ type: "longtask" });
  } catch (error) {
    fixture.errors.push({ message: String(error), at: performance.now(), source: "longtask-observer" });
  }
  try {
    new PerformanceObserver(function (list) {
      list.getEntries().forEach(function (entry) {
        fixture.resources.push({
          name: entry.name,
          initiatorType: entry.initiatorType,
          startTime: entry.startTime,
          responseEnd: entry.responseEnd,
          transferSize: entry.transferSize,
          encodedBodySize: entry.encodedBodySize
        });
      });
    }).observe({ type: "resource", buffered: true });
  } catch (error) {
    fixture.errors.push({ message: String(error), at: performance.now(), source: "resource-observer" });
  }
  window.addEventListener("error", function (event) {
    var target = event.target;
    fixture.errors.push({
      message: event.message || null,
      at: performance.now(),
      source: target && (target.src || target.href) ? (target.src || target.href) : "window",
      tag: target && target.tagName ? target.tagName : null
    });
  }, true);
  window.addEventListener("unhandledrejection", function (event) {
    fixture.errors.push({ message: String(event.reason), at: performance.now(), source: "unhandledrejection" });
  });
  window.addEventListener("load", function () {
    fixture.loaded = true;
    fixture.events.push({ name: "load", at: Math.round(performance.now()) });
  });
})();
`;

function page(title, options) {
  return `<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="icon" href="data:,">
<title>${title}</title>
<script>${INSTRUMENTATION}</script>
${options.head ?? ''}
</head>
<body data-page="${options.pageKind}">
${options.body}
</body>
</html>
`;
}

function trackVideos(ids) {
  return `(function () {
  var fixture = window.__fixture;
  ${JSON.stringify(ids)}.forEach(function (id) { fixture.trackVideo(id); });
})();`;
}

const standard = page('NetPulse fixture standard', {
  pageKind: 'standard',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main>
<h1>NetPulse 标准页面</h1>
<img id="logo" src="/assets/logo.png" width="96" height="96" alt="">
<p id="standard-status">standard initial</p>
</main>
<script src="/assets/app.js"></script>`,
});

const slow = page('NetPulse fixture slow', {
  pageKind: 'slow',
  head: '<link rel="stylesheet" href="/assets/slow.css?delay=1200">',
  body: `<main>
<h1>慢资源实例</h1>
<img id="slow-image" src="/assets/slow.png?delay=2400" width="320" height="180" alt="">
<p>slow ready</p>
</main>
<script src="/assets/slow.js?delay=1800"></script>`,
});

const failures = page('NetPulse fixture failures', {
  pageKind: 'failures',
  head: '<link rel="stylesheet" href="/assets/missing.css"><script src="/assets/missing.js"></script>',
  body: `<main>
<h1>失败与截断实例</h1>
<img id="missing-image" src="/assets/missing.png" width="120" height="120" alt="">
<p id="failure-status">failure sample</p>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  var record = function (name, url) {
    return fetch(url, { cache: "no-store" }).then(function (response) {
      return response.text().then(function (text) {
        fixture.fetches.push({ name: name, url: url, status: response.status, ok: response.ok, bytes: text.length });
      });
    }).catch(function (error) {
      fixture.fetches.push({ name: name, url: url, status: 0, ok: false, error: String(error) });
    });
  };
  record("serverError", "/assets/error.js");
  record("truncated", "/assets/truncated.bin?length=8192&send=2048");
})();
</script>`,
});

const redirectFinal = page('NetPulse fixture redirect final', {
  pageKind: 'redirect-final',
  body: `<main>
<h1>重定向终点</h1>
<img id="redirect-image" src="/assets/logo.png?redirect=1" width="96" height="96" alt="">
<p>redirect final</p>
</main>`,
});

const iframes = page('NetPulse fixture iframes', {
  pageKind: 'iframes',
  body: `<main>
<h1>嵌套 iframe</h1>
<iframe id="frame-parent" src="/site/frame-parent.html" width="640" height="360" title="parent"></iframe>
<p id="frame-status">iframe sample</p>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  var parent = document.getElementById("frame-parent");
  var read = function () {
    try {
      var parentDocument = parent.contentDocument;
      var child = parentDocument ? parentDocument.getElementById("frame-child") : null;
      var childDocument = child ? child.contentDocument : null;
      return {
        parentPath: parentDocument && parentDocument.location ? parentDocument.location.pathname : null,
        parentTitle: parentDocument ? parentDocument.title : null,
        childPath: childDocument && childDocument.location ? childDocument.location.pathname : null,
        childTitle: childDocument ? childDocument.title : null
      };
    } catch (error) {
      return { error: String(error) };
    }
  };
  window.addEventListener("load", function () { fixture.pageData.frames = read(); });
  parent.addEventListener("load", function () { fixture.pageData.frames = read(); });
})();
</script>`,
});

const frameParent = page('NetPulse fixture frame parent', {
  pageKind: 'frame-parent',
  body: `<main>
<h1>iframe parent</h1>
<iframe id="frame-child" src="/site/frame-child.html" width="480" height="270" title="child"></iframe>
<img id="frame-parent-image" src="/assets/logo.png?frame=parent" width="96" height="96" alt="">
</main>`,
});

const frameChild = page('NetPulse fixture frame child', {
  pageKind: 'frame-child',
  body: `<main>
<h1>iframe child</h1>
<img id="frame-child-image" src="/assets/logo.png?frame=child" width="96" height="96" alt="">
<p>frame child</p>
</main>`,
});

const dynamic = page('NetPulse fixture dynamic', {
  pageKind: 'dynamic',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main id="dynamic-root">
<h1>动态注入实例</h1>
<p id="dynamic-status">dynamic initial</p>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  var params = new URLSearchParams(location.search);
  var rawDelay = params.get("inject");
  var delay = rawDelay === null ? 900 : Number(rawDelay);
  if (!Number.isFinite(delay) || delay < 0) delay = 900;
  setTimeout(function () {
    var root = document.getElementById("dynamic-root");
    var banner = document.createElement("div");
    banner.className = "banner";
    banner.id = "dynamic-banner";
    banner.textContent = "延迟注入横幅";
    root.insertBefore(banner, root.firstChild);
    var image = document.createElement("img");
    image.id = "dynamic-image";
    image.width = 640;
    image.height = 360;
    image.src = "/assets/dynamic.png?delay=150";
    image.alt = "";
    root.appendChild(image);
    var script = document.createElement("script");
    script.src = "/assets/dynamic.js?delay=100";
    document.head.appendChild(script);
    fixture.pageData.injectedAt = performance.now();
    fixture.pageData.injectedDelay = delay;
    fixture.events.push({ name: "inject", at: Math.round(performance.now()), detail: { banner: true, image: true, script: true } });
  }, delay);
})();
</script>`,
});

const lcp = page('NetPulse fixture lcp', {
  pageKind: 'lcp',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main>
<h1>LCP 实例</h1>
<img id="lcp-image" src="/assets/lcp.png?delay=260" width="800" height="450" alt="">
<p>lcp sample</p>
</main>`,
});

const cls = page('NetPulse fixture cls', {
  pageKind: 'cls',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main>
<h1>CLS 实例</h1>
<img id="cls-image" src="/assets/lcp.png" width="800" height="450" alt="">
<p>cls sample</p>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  setTimeout(function () {
    var root = document.querySelector("main");
    var banner = document.createElement("div");
    banner.className = "banner";
    banner.id = "cls-banner";
    banner.textContent = "CLS 横幅";
    root.insertBefore(banner, root.firstChild);
    fixture.pageData.shiftAt = performance.now();
    fixture.events.push({ name: "shift", at: Math.round(performance.now()) });
  }, 600);
})();
</script>`,
});

const longTasks = page('NetPulse fixture long tasks', {
  pageKind: 'long-tasks',
  body: `<main>
<h1>长任务实例</h1>
<p id="long-task-status">long task sample</p>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  var block = function (durationMs) {
    var end = performance.now() + durationMs;
    while (performance.now() < end) {}
  };
  fixture.pageData.longTaskPlan = { durations: [220, 380], startOffsets: [300, 900] };
  setTimeout(function () {
    fixture.pageData.firstTaskStart = performance.now();
    block(220);
    fixture.events.push({ name: "long-task-1", at: Math.round(performance.now()) });
  }, 300);
  setTimeout(function () {
    fixture.pageData.secondTaskStart = performance.now();
    block(380);
    fixture.events.push({ name: "long-task-2", at: Math.round(performance.now()) });
  }, 900);
})();
</script>`,
});

const metrics = page('NetPulse fixture metrics', {
  pageKind: 'metrics',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main id="metrics-root">
<h1>综合实例</h1>
<img id="lcp-image" src="/assets/lcp.png?delay=200" width="800" height="450" alt="">
<p>metrics sample</p>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  var block = function (durationMs) {
    var end = performance.now() + durationMs;
    while (performance.now() < end) {}
  };
  fixture.pageData.longTaskPlan = { durations: [200, 300], startOffsets: [1100, 1700] };
  setTimeout(function () {
    var root = document.getElementById("metrics-root");
    var banner = document.createElement("div");
    banner.className = "banner";
    banner.id = "metrics-banner";
    banner.textContent = "CLS 横幅";
    root.insertBefore(banner, root.firstChild);
    fixture.pageData.shiftAt = performance.now();
    fixture.events.push({ name: "shift", at: Math.round(performance.now()) });
  }, 700);
  setTimeout(function () {
    fixture.pageData.firstTaskStart = performance.now();
    block(200);
    fixture.events.push({ name: "long-task-1", at: Math.round(performance.now()) });
  }, 1100);
  setTimeout(function () {
    fixture.pageData.secondTaskStart = performance.now();
    block(300);
    fixture.events.push({ name: "long-task-2", at: Math.round(performance.now()) });
  }, 1700);
})();
</script>`,
});

const videoFeed = page('NetPulse fixture video feed', {
  pageKind: 'video-feed',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main>
<h1>视频聚合页</h1>
<div class="row">
<div class="card">
<video id="ad" src="/media/ad.mp4?page=feed" muted autoplay playsinline preload="auto" width="320" height="180" controls></video>
<p>广告样式短视频</p>
</div>
<div class="card">
<video id="feature" src="/media/feature.mp4?page=feed" muted playsinline preload="metadata" width="640" height="360" controls></video>
<p>正片</p>
</div>
<div class="card">
<video id="lazy" src="/media/feature-b.mp4?page=feed" muted playsinline preload="none" width="320" height="180" controls></video>
<p>延迟加载备用视频</p>
</div>
</div>
<div class="controls">
<button id="play-feature" type="button">播放正片</button>
<button id="play-lazy" type="button">播放备用视频</button>
<a id="next-link" href="/video/landing.html?from=feed">跳转到落地页</a>
</div>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  var play = function (id) {
    var element = document.getElementById(id);
    element.muted = true;
    var promise = element.play();
    if (promise && promise.catch) {
      promise.catch(function (error) {
        fixture.errors.push({ message: String(error), at: performance.now(), source: "play:" + id });
      });
    }
    fixture.events.push({ name: "play-requested", at: Math.round(performance.now()), detail: id });
  };
  ${trackVideos(['ad', 'feature', 'lazy'])}
  document.getElementById("play-feature").addEventListener("click", function () { play("feature"); });
  document.getElementById("play-lazy").addEventListener("click", function () { play("lazy"); });
  var params = new URLSearchParams(location.search);
  if (params.get("autoplay") === "1") {
    setTimeout(function () { play("feature"); play("lazy"); }, 300);
  }
})();
</script>`,
});

const videoReplace = page('NetPulse fixture video replace', {
  pageKind: 'video-replace',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main>
<h1>广告替换</h1>
<video id="player" src="/media/ad.mp4?page=replace" muted autoplay playsinline preload="auto" width="640" height="360" controls></video>
<div class="controls">
<button id="skip" type="button">跳过广告</button>
<span id="replace-status">ad</span>
</div>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  var player = document.getElementById("player");
  ${trackVideos(['player'])}
  var replaced = false;
  var replace = function (reason) {
    if (replaced) return;
    replaced = true;
    fixture.pageData.replacedAt = performance.now();
    fixture.pageData.replacedBy = reason;
    fixture.events.push({
      name: "replace",
      at: Math.round(performance.now()),
      detail: { from: player.currentSrc || player.src, to: "/media/feature.mp4?page=replace", reason: reason }
    });
    player.src = "/media/feature.mp4?page=replace";
    player.load();
    player.muted = true;
    var promise = player.play();
    if (promise && promise.catch) {
      promise.catch(function (error) {
        fixture.errors.push({ message: String(error), at: performance.now(), source: "replace-play" });
      });
    }
    document.getElementById("replace-status").textContent = "feature";
  };
  document.getElementById("skip").addEventListener("click", function () { replace("button"); });
  player.addEventListener("ended", function () { replace("ended"); });
  var rawAt = new URLSearchParams(location.search).get("at");
  var at = rawAt === null ? 0 : Number(rawAt);
  if (Number.isFinite(at) && at > 0) setTimeout(function () { replace("timer"); }, at);
})();
</script>`,
});

const videoJump = page('NetPulse fixture video jump', {
  pageKind: 'video-jump',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main>
<h1>跳转实例</h1>
<video id="player" src="/media/ad.mp4?page=jump" muted autoplay playsinline preload="auto" width="640" height="360" controls></video>
<div class="controls">
<button id="jump" type="button">立即跳转</button>
<a id="jump-link" href="/video/landing.html?from=jump-link">链接跳转</a>
</div>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  ${trackVideos(['player'])}
  var go = function (reason) {
    fixture.events.push({ name: "navigate", at: Math.round(performance.now()), detail: { reason: reason, to: "/video/landing.html" } });
    location.assign("/video/landing.html?from=jump&why=" + encodeURIComponent(reason));
  };
  document.getElementById("jump").addEventListener("click", function () { go("button"); });
  document.getElementById("player").addEventListener("ended", function () { go("ended"); });
  var rawAuto = new URLSearchParams(location.search).get("auto");
  var auto = rawAuto === null ? 0 : Number(rawAuto);
  if (Number.isFinite(auto) && auto > 0) setTimeout(function () { go("timer"); }, auto);
})();
</script>`,
});

const videoLanding = page('NetPulse fixture video landing', {
  pageKind: 'video-landing',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main>
<h1>落地页</h1>
<video id="landing" src="/media/landing.mp4?page=landing" muted autoplay playsinline preload="metadata" width="640" height="360" controls></video>
<p id="landing-status">landing</p>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  ${trackVideos(['landing'])}
  var params = new URLSearchParams(location.search);
  fixture.pageData.marker = "video-landing";
  fixture.pageData.from = params.get("from");
  fixture.pageData.why = params.get("why");
  document.getElementById("landing-status").textContent = "marker=video-landing;from=" + (params.get("from") || "");
})();
</script>`,
});

const videoThrottled = page('NetPulse fixture video throttled', {
  pageKind: 'video-throttled',
  head: '<link rel="stylesheet" href="/assets/base.css">',
  body: `<main>
<h1>带宽节流</h1>
<video id="player" src="/media/ad.mp4?page=throttle&rate=32768" muted autoplay playsinline preload="auto" width="320" height="180" controls></video>
<p id="throttle-status">throttle 32768</p>
</main>
<script>
(function () {
  var fixture = window.__fixture;
  ${trackVideos(['player'])}
  fixture.pageData.throttleBytesPerSecond = 32768;
})();
</script>`,
});

const index = page('NetPulse fixture index', {
  pageKind: 'index',
  body: `<main>
<h1>NetPulse 测试样本</h1>
<ul>
<li><a href="/site/standard.html">标准页面</a></li>
<li><a href="/site/slow.html">慢资源</a></li>
<li><a href="/site/failures.html">失败与截断</a></li>
<li><a href="/site/redirect/start">重定向链</a></li>
<li><a href="/site/iframes.html">嵌套 iframe</a></li>
<li><a href="/site/dynamic.html">动态延迟注入</a></li>
<li><a href="/site/lcp.html">LCP</a></li>
<li><a href="/site/cls.html">CLS</a></li>
<li><a href="/site/long-tasks.html">长任务</a></li>
<li><a href="/site/metrics.html">综合指标</a></li>
<li><a href="/video/feed.html">多视频聚合</a></li>
<li><a href="/video/replace.html?at=1200">广告替换</a></li>
<li><a href="/video/jump.html?auto=1200">跳转</a></li>
<li><a href="/video/landing.html">落地页</a></li>
<li><a href="/video/throttled.html">带宽节流视频</a></li>
</ul>
</main>`,
});

export const REDIRECTS = new Map([
  ['/site/redirect/start', '/site/redirect/step'],
  ['/site/redirect/step', '/site/redirect/final.html'],
]);

export function createPages() {
  const entries = [
    ['/index.html', index],
    ['/site/standard.html', standard],
    ['/site/slow.html', slow],
    ['/site/failures.html', failures],
    ['/site/redirect/final.html', redirectFinal],
    ['/site/iframes.html', iframes],
    ['/site/frame-parent.html', frameParent],
    ['/site/frame-child.html', frameChild],
    ['/site/dynamic.html', dynamic],
    ['/site/lcp.html', lcp],
    ['/site/cls.html', cls],
    ['/site/long-tasks.html', longTasks],
    ['/site/metrics.html', metrics],
    ['/video/feed.html', videoFeed],
    ['/video/replace.html', videoReplace],
    ['/video/jump.html', videoJump],
    ['/video/landing.html', videoLanding],
    ['/video/throttled.html', videoThrottled],
  ];
  return new Map(
    entries.map(([path, body]) => [
      path,
      { kind: 'document', contentType: 'text/html; charset=utf-8', body: Buffer.from(body) },
    ]),
  );
}
