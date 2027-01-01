const findTopReport = (reports) => {
  const item = reports.find((entry) => entry.report.doc.isTop);
  return item ? item.report : null;
};

const findElement = (reports, label) => {
  for (const item of reports) {
    const element = item.report.elements.find((candidate) => candidate.label === label);
    if (element) return element;
  }
  return null;
};

const hasPlayback = (element) => {
  if (!element) return false;
  const playing = element.events.some((event) => event.type === 'playing');
  return playing && (element.rvfc.count > 0 || element.currentTime > 0.05);
};

const waitingAfterPlaying = (element) => {
  if (!element) return false;
  const firstPlaying = element.events.find((event) => event.type === 'playing');
  if (!firstPlaying) return false;
  return element.events.some((event) => event.type === 'waiting' && event.atMs > firstPlaying.atMs);
};

const resumedAfterWaiting = (element) => {
  if (!element) return false;
  const firstPlaying = element.events.find((event) => event.type === 'playing');
  if (!firstPlaying) return false;
  const lastWaiting = [...element.events].reverse().find((event) => event.type === 'waiting' && event.atMs > firstPlaying.atMs);
  if (!lastWaiting) return false;
  return element.events.some((event) => event.type === 'playing' && event.atMs > lastWaiting.atMs);
};

const waitForPlayback = (ctx, label, description) => ctx.waitFor(({ reports }) => hasPlayback(findElement(reports, label)), {
  timeoutMs: 10000,
  description,
});

export const scenarios = [
  {
    id: 'direct',
    title: '直接播放：首帧、起播、结束与字节核对',
    run: async (ctx) => {
      await ctx.open('/page/direct');
      await waitForPlayback(ctx, 'main', '直接播放起播');
      const playing = await ctx.snapshot('playing');
      await ctx.waitFor(({ reports }) => {
        const element = findElement(reports, 'main');
        return element && element.ended;
      }, { timeoutMs: 12000, description: '直接播放结束' });
      const ended = await ctx.snapshot('ended');
      return { snapshots: [playing, ended], actions: ['navigate /page/direct', 'wait playing + rvfc', 'wait ended'] };
    },
  },
  {
    id: 'multi',
    title: '主内容、广告、预览与隐藏元素并存',
    run: async (ctx) => {
      await ctx.open('/page/multi');
      await waitForPlayback(ctx, 'main', '主内容起播');
      await ctx.sleep(3500);
      const snapshot = await ctx.snapshot('playing');
      return { snapshots: [snapshot], actions: ['navigate /page/multi', 'wait main playing', 'observe 3.5s'] };
    },
  },
  {
    id: 'stall',
    title: '慢速响应与再缓冲',
    run: async (ctx) => {
      await ctx.open('/page/stall');
      await waitForPlayback(ctx, 'main', '慢速视频起播');
      const started = await ctx.snapshot('started');
      await ctx.waitFor(({ reports }) => waitingAfterPlaying(findElement(reports, 'main')), {
        timeoutMs: 12000,
        description: '播放后出现 waiting',
      });
      const waiting = await ctx.snapshot('waiting');
      await ctx.waitFor(({ reports }) => resumedAfterWaiting(findElement(reports, 'main')), {
        timeoutMs: 12000,
        description: 'waiting 后恢复 playing',
      });
      await ctx.sleep(400);
      const resumed = await ctx.snapshot('resumed');
      return { snapshots: [started, waiting, resumed], actions: ['navigate /page/stall', 'wait playing', 'wait waiting', 'wait resume'] };
    },
  },
  {
    id: 'autoplay',
    title: '自动播放限制与用户手势',
    run: async (ctx) => {
      await ctx.open('/page/autoplay');
      await ctx.waitFor(async () => {
        const fixture = await ctx.browser.evaluate('window.__fixture || null');
        return fixture && fixture.firstPlay;
      }, { timeoutMs: 6000, description: '首次播放尝试结果' });
      await ctx.sleep(500);
      const blocked = await ctx.snapshot('blocked');
      const rect = await ctx.clickSelector('#go');
      await waitForPlayback(ctx, 'main', '手势后起播');
      await ctx.sleep(800);
      const playing = await ctx.snapshot('gesture-playing');
      return {
        snapshots: [blocked, playing],
        actions: ['navigate /page/autoplay', 'unmuted play() without gesture', 'CDP click #go', 'observe playback'],
        gesture: { type: 'click', selector: '#go', rect },
      };
    },
  },
  {
    id: 'pause-seek',
    title: '暂停、恢复与跳转',
    run: async (ctx) => {
      await ctx.open('/page/pause-seek');
      await waitForPlayback(ctx, 'main', '跳转场景起播');
      await ctx.sleep(600);
      const playing = await ctx.snapshot('playing');
      await ctx.evaluate('(() => { const video = document.querySelector("video"); video.pause(); })()');
      await ctx.sleep(800);
      const paused = await ctx.snapshot('paused');
      await ctx.evaluate('(() => { const video = document.querySelector("video"); video.play().catch(() => {}); })()');
      await ctx.sleep(300);
      await ctx.evaluate('(() => { const video = document.querySelector("video"); video.currentTime = 15; })()');
      await ctx.waitFor(({ reports }) => {
        const element = findElement(reports, 'main');
        return element && element.seeks.length > 0 && element.currentTime >= 14 && element.events.some((event) => event.type === 'seeked');
      }, { timeoutMs: 6000, description: 'seeked' });
      await ctx.sleep(1000);
      const afterSeek = await ctx.snapshot('after-seek');
      return { snapshots: [playing, paused, afterSeek], actions: ['navigate /page/pause-seek', 'pause', 'wait 800ms', 'play', 'seek to 15s', 'wait 1s'] };
    },
  },
  {
    id: 'mse',
    title: 'MSE 分片播放与字节归属',
    run: async (ctx) => {
      await ctx.open('/page/mse');
      await waitForPlayback(ctx, 'main', 'MSE 起播');
      await ctx.waitFor(({ reports }) => {
        const top = findTopReport(reports);
        return top && top.fixture && top.fixture.steps.includes('all-appended');
      }, { timeoutMs: 10000, description: 'MSE 分片追加完成' });
      await ctx.sleep(1200);
      const snapshot = await ctx.snapshot('playing');
      return { snapshots: [snapshot], actions: ['navigate /page/mse', 'fetch manifest/init/segments', 'appendBuffer', 'play'] };
    },
  },
  {
    id: 'blob',
    title: 'Blob 播放与网络归因',
    run: async (ctx) => {
      await ctx.open('/page/blob');
      await waitForPlayback(ctx, 'main', 'Blob 起播');
      await ctx.sleep(1500);
      const playing = await ctx.snapshot('playing');
      await ctx.sleep(1000);
      const later = await ctx.snapshot('later');
      return { snapshots: [playing, later], actions: ['navigate /page/blob', 'fetch whole file', 'createObjectURL(blob)', 'play'] };
    },
  },
  {
    id: 'iframe',
    title: '同源与跨源 iframe 的目标级采集',
    run: async (ctx) => {
      await ctx.open('/page/iframe');
      await ctx.waitFor(({ reports }) => {
        const playing = reports.filter((item) => item.report.elements.some((element) => hasPlayback(element)));
        const origins = new Set(playing.map((item) => item.report.doc.origin));
        return playing.length >= 3 && origins.size >= 2;
      }, { timeoutMs: 12000, description: '顶层与两个 iframe 起播' });
      await ctx.sleep(1000);
      const snapshot = await ctx.snapshot('playing');
      return { snapshots: [snapshot], actions: ['navigate /page/iframe', 'wait top + same-origin iframe + cross-origin iframe playing'] };
    },
  },
  {
    id: 'redirect',
    title: '重定向与 requestId 复用',
    run: async (ctx) => {
      await ctx.open('/page/redirect');
      await waitForPlayback(ctx, 'main', '重定向后起播');
      await ctx.waitFor(({ network }) => network.some((request) => request.responseUrl && request.responseUrl.includes('/media/main') && request.finishedAt), {
        timeoutMs: 8000,
        description: '重定向后的媒体请求完成',
      });
      await ctx.sleep(300);
      const snapshot = await ctx.snapshot('playing');
      return { snapshots: [snapshot], actions: ['navigate /page/redirect', '302 redirect to /media/main', 'wait finished'] };
    },
  },
  {
    id: 'cancel',
    title: '播放中取消',
    run: async (ctx) => {
      await ctx.open('/page/cancel');
      await waitForPlayback(ctx, 'main', '取消前起播');
      await ctx.sleep(700);
      const before = await ctx.snapshot('before-cancel');
      await ctx.evaluate('(() => { const video = document.querySelector("video"); video.pause(); video.removeAttribute("src"); video.load(); window.__fixture.steps.push("aborted"); })()');
      await ctx.sleep(1200);
      const after = await ctx.snapshot('after-cancel');
      return { snapshots: [before, after], actions: ['navigate /page/cancel', 'play', 'pause + remove src + load', 'wait 1.2s'] };
    },
  },
  {
    id: 'cache',
    title: '同一 URL 第二次播放的缓存复用',
    run: async (ctx) => {
      await ctx.open('/page/cache', { cache: true });
      await ctx.waitFor(({ reports }) => {
        const top = findTopReport(reports);
        return top && top.fixture && top.fixture.rounds.includes('second-play-resolved');
      }, { timeoutMs: 12000, description: '第二轮起播' });
      await ctx.waitFor(({ reports }) => {
        const element = findElement(reports, 'round2');
        return element && element.ended;
      }, { timeoutMs: 12000, description: '第二轮结束' });
      const snapshot = await ctx.snapshot('second-ended');
      return { snapshots: [snapshot], actions: ['navigate /page/cache', 'play preview (4s)', 'on ended create second video same URL', 'play to ended'] };
    },
  },
];

export { findElement, findTopReport, hasPlayback };
