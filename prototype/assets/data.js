(function () {
  'use strict';

  const NP = (window.NP = window.NP || {});
  const MIN = 60000;
  const HOUR = 60 * MIN;
  const DAY = 24 * HOUR;
  const TZ = 8 * HOUR;
  const SNAPSHOT_END = Date.UTC(2026, 0, 1, 6, 0, 0);
  const HISTORY_START = SNAPSHOT_END - 14 * DAY;

  const TYPE_ORDER = ['website', 'video', 'ping', 'download'];
  const TYPES = {
    website: {
      label: '网页打开',
      rateLabel: '打开成功率',
      rateSubject: '网页打开成功率',
      failureLabel: '打开失败',
      rateMetricId: 'website.response_status',
      secondaryLabel: '首屏耗时',
      secondaryMetricId: 'web.fcp_ms',
      targets: [
        { id: 'official', label: '官网首页' },
        { id: 'mall', label: '商城首页' },
        { id: 'admin', label: '办公后台' }
      ]
    },
    video: {
      label: '视频播放',
      rateLabel: '起播成功率',
      rateSubject: '视频起播成功率',
      failureLabel: '播放失败',
      rateMetricId: 'playback.rate',
      secondaryLabel: '卡顿占比',
      secondaryMetricId: 'video.stall_ratio',
      targets: [
        { id: 'bilibili', label: '哔哩哔哩' },
        { id: 'tencent', label: '腾讯视频' },
        { id: 'youku', label: '优酷' },
        { id: 'mango', label: '芒果TV' }
      ]
    },
    ping: {
      label: '网络连通',
      rateLabel: '连通率',
      rateSubject: '网络连通率',
      failureLabel: '连通失败',
      rateMetricId: 'net.connect.success_ratio',
      secondaryLabel: '连接耗时',
      secondaryMetricId: 'net.rtt_ms',
      targets: [
        { id: 'gateway', label: '办公网关' },
        { id: 'dns', label: '公共域名解析' },
        { id: 'uplink', label: '出口线路' }
      ]
    },
    download: {
      label: '文件下载',
      rateLabel: '完成率',
      rateSubject: '文件下载完成率',
      failureLabel: '下载失败',
      rateMetricId: 'download.complete.success_ratio',
      secondaryLabel: '下载速度',
      secondaryMetricId: 'download.speed_bps',
      targets: [
        { id: 'update', label: '更新源' },
        { id: 'mirror', label: '镜像站' }
      ]
    }
  };

  const MODE_LABEL = { quick: '快速', full: '完整' };
  const MODES = [
    { id: 'all', label: '全部模式' },
    { id: 'quick', label: '快速模式' },
    { id: 'full', label: '完整模式' }
  ];
  const SCENARIOS = [
    { id: 'incident', label: '异常与未测试' },
    { id: 'calm', label: '全部正常' },
    { id: 'empty', label: '无数据' }
  ];
  const PLATFORMS = [{ id: 'all', label: '全部视频平台' }].concat(
    TYPES.video.targets.map((t) => ({ id: t.id, label: t.label }))
  );

  const REASON_LABELS = {
    media_error: '媒体错误中止',
    player_error: '播放器错误',
    first_frame_missing: '首帧未出现',
    navigation_timeout: '导航超时',
    http_error: '响应错误',
    region_restricted: '地区限制',
    login_required: '需要登录',
    captcha_required: '验证码拦截',
    collect_timeout: '采集超时',
    evaluate_error: '求值失败',
    selector_missing: '播放器元素缺失'
  };

  const OUTCOME_LABELS = {
    blocked: '访问受限',
    collection_failed: '采集失败',
    inconclusive: '未决',
    cancelled: '已取消'
  };

  function pad2(n) {
    return String(n).padStart(2, '0');
  }

  function parts(ts) {
    const d = new Date(ts + TZ);
    return {
      y: d.getUTCFullYear(),
      m: d.getUTCMonth() + 1,
      d: d.getUTCDate(),
      hh: d.getUTCHours(),
      mm: d.getUTCMinutes(),
      ss: d.getUTCSeconds()
    };
  }

  function dateKey(ts) {
    const p = parts(ts);
    return p.y + '-' + pad2(p.m) + '-' + pad2(p.d);
  }

  const fmt = {
    date: (ts) => dateKey(ts),
    time: (ts) => {
      const p = parts(ts);
      return pad2(p.hh) + ':' + pad2(p.mm);
    },
    dateTime: (ts) => {
      const p = parts(ts);
      return dateKey(ts) + ' ' + pad2(p.hh) + ':' + pad2(p.mm);
    },
    shortDate: (ts) => {
      const p = parts(ts);
      return p.m + '月' + p.d + '日';
    },
    shortDateTime: (ts) => {
      const p = parts(ts);
      return p.m + '月' + p.d + '日 ' + pad2(p.hh) + ':' + pad2(p.mm);
    },
    inputValue: (ts) => {
      const p = parts(ts);
      return dateKey(ts) + 'T' + pad2(p.hh) + ':' + pad2(p.mm);
    },
    fromInputValue: (value) => {
      if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(value || '')) return null;
      const ms = Date.parse(value + ':00+08:00');
      return Number.isFinite(ms) ? ms : null;
    },
    percent: (ratio, digits) => {
      if (ratio == null || !Number.isFinite(ratio)) return '—';
      return (ratio * 100).toFixed(digits == null ? 1 : digits) + '%';
    },
    seconds: (ms, digits) => {
      if (ms == null || !Number.isFinite(ms)) return '—';
      return (ms / 1000).toFixed(digits == null ? 2 : digits) + ' 秒';
    },
    ms: (ms) => {
      if (ms == null || !Number.isFinite(ms)) return '—';
      return Math.round(ms) + ' 毫秒';
    },
    mbps: (bps, digits) => {
      if (bps == null || !Number.isFinite(bps)) return '—';
      return (bps / 1e6).toFixed(digits == null ? 1 : digits) + ' MB/s';
    }
  };

  function targetLabel(type, targetId) {
    const target = TYPES[type].targets.find((t) => t.id === targetId);
    return target ? target.label : targetId;
  }

  function outcomeLabel(type, outcome) {
    if (outcome === 'failed') return TYPES[type].failureLabel;
    if (outcome === 'success') return '成功';
    return OUTCOME_LABELS[outcome] || outcome;
  }

  function stateLabel(state) {
    if (state === 'normal') return '正常';
    if (state === 'failed') return '失败';
    if (state === 'blocked') return '访问受限';
    if (state === 'collection_failed') return '采集失败';
    if (state === 'inconclusive') return '未决';
    if (state === 'untested') return '未测试';
    return state;
  }

  function seedString(text) {
    let h = 2166136261;
    for (let i = 0; i < text.length; i += 1) {
      h ^= text.charCodeAt(i);
      h = Math.imul(h, 16777619);
    }
    return h >>> 0;
  }

  function rngFor(text) {
    let state = seedString(text);
    return function next() {
      state += 0x6D2B79F5;
      let t = state;
      t = Math.imul(t ^ (t >>> 15), t | 1);
      t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  const GAPS = {
    website: [2, 3, 4],
    video: [1, 2, 3, 4, 5],
    ping: [3, 4],
    download: [1]
  };

  const SPECIAL = {
    'incident|video|bilibili|full|2026-01-01 10:00': {
      outcome: 'failed',
      reason: 'first_frame_missing',
      values: {}
    },
    'incident|video|youku|quick|2026-01-01 09:00': {
      outcome: 'collection_failed',
      reason: 'collect_timeout',
      values: {}
    },
    'incident|website|mall|full|2026-01-01 12:00': {
      outcome: 'failed',
      reason: 'navigation_timeout',
      values: {}
    }
  };

  const RETESTS = [
    {
      type: 'video',
      target: 'bilibili',
      mode: 'full',
      ts: SNAPSHOT_END - 8 * MIN,
      outcome: 'failed',
      reason: 'first_frame_missing',
      values: {}
    },
    {
      type: 'video',
      target: 'tencent',
      mode: 'full',
      ts: SNAPSHOT_END - 5 * MIN,
      outcome: 'blocked',
      reason: 'region_restricted',
      values: {}
    },
    {
      type: 'website',
      target: 'mall',
      mode: 'full',
      ts: Date.UTC(2026, 0, 1, 5, 10, 0),
      outcome: 'success',
      reason: null,
      values: null,
      generate: true
    },
    {
      type: 'video',
      target: 'youku',
      mode: 'quick',
      ts: Date.UTC(2026, 0, 1, 1, 58, 0),
      outcome: 'success',
      reason: null,
      values: null,
      generate: true
    }
  ];

  function generateValues(type, targetId, mode, rng) {
    if (type === 'website') {
      const base = { official: 760, mall: 980, admin: 1120 }[targetId] || 900;
      return { fcp_ms: Math.round(base + (rng() - 0.5) * 360 + (mode === 'full' ? 30 : 0)) };
    }
    if (type === 'video') {
      const base = { bilibili: 2350, tencent: 2050, youku: 3050, mango: 1900 }[targetId] || 2200;
      const values = { first_frame_ms: Math.round(base + (rng() - 0.5) * 760) };
      if (mode === 'full') {
        const rate = { bilibili: 0.013, tencent: 0.009, youku: 0.021, mango: 0.005 }[targetId] || 0.01;
        const play = 60000;
        values.play_ms = play;
        values.stall_ms = Math.max(0, Math.round(play * rate * (0.25 + rng() * 1.75)));
      }
      return values;
    }
    if (type === 'ping') {
      const base = { gateway: 9, dns: 27, uplink: 41 }[targetId] || 22;
      return { rtt_ms: Math.round(base + (rng() - 0.5) * 10 + (mode === 'full' ? 1 : 0)) };
    }
    const base = { update: 1.12e7, mirror: 1.68e7 }[targetId] || 1.3e7;
    return { speed_bps: Math.round(base + (rng() - 0.5) * 5.2e6) };
  }

  const dataCache = {};

  function localHourOf(ts) {
    return parts(ts).hh;
  }

  function buildAttempts(scenario) {
    if (dataCache[scenario]) return dataCache[scenario];
    if (scenario === 'empty') {
      dataCache[scenario] = [];
      return [];
    }
    const attempts = [];
    const hours = Math.round((SNAPSHOT_END - HISTORY_START) / HOUR);
    for (let i = hours; i >= 1; i -= 1) {
      const hourStart = SNAPSHOT_END - i * HOUR;
      const localHour = localHourOf(hourStart);
      for (const type of TYPE_ORDER) {
        if (GAPS[type].includes(localHour)) continue;
        for (const target of TYPES[type].targets) {
          for (const mode of ['quick', 'full']) {
            const key = fmt.dateTime(hourStart);
            const special = scenario === 'incident'
              ? SPECIAL[scenario + '|' + type + '|' + target.id + '|' + mode + '|' + key]
              : null;
            const rng = rngFor(scenario + '|' + type + '|' + target.id + '|' + mode + '|' + key);
            const minute = 5 + Math.floor(rng() * 48);
            const ts = hourStart + minute * MIN + Math.floor(rng() * 60000);
            const outcome = special ? special.outcome : 'success';
            const reason = special ? special.reason : null;
            const values = special
              ? JSON.parse(JSON.stringify(special.values || {}))
              : generateValues(type, target.id, mode, rng);
            attempts.push({
              type,
              target: target.id,
              mode,
              ts,
              outcome,
              reason,
              values,
              retest: false
            });
          }
        }
      }
    }
    if (scenario === 'incident') {
      for (const retest of RETESTS) {
        const rng = rngFor('retest|' + retest.type + '|' + retest.target + '|' + retest.mode + '|' + retest.ts);
        const values = retest.generate
          ? generateValues(retest.type, retest.target, retest.mode, rng)
          : JSON.parse(JSON.stringify(retest.values || {}));
        attempts.push({
          type: retest.type,
          target: retest.target,
          mode: retest.mode,
          ts: retest.ts,
          outcome: retest.outcome,
          reason: retest.reason,
          values,
          retest: true
        });
      }
    }
    attempts.sort((a, b) => a.ts - b.ts);
    dataCache[scenario] = attempts;
    return attempts;
  }

  function validCustom(start, end) {
    return (
      Number.isFinite(start) &&
      Number.isFinite(end) &&
      start < end &&
      end <= SNAPSHOT_END &&
      start >= SNAPSHOT_END - 7 * DAY &&
      end - start >= HOUR
    );
  }

  function makeRange(input) {
    const key = input.range === '7d' || input.range === 'custom' ? input.range : '24h';
    let start;
    let end = SNAPSHOT_END;
    let actualKey = key;
    if (key === '7d') {
      start = end - 7 * DAY;
    } else if (key === 'custom' && validCustom(input.customStart, input.customEnd)) {
      start = input.customStart;
      end = input.customEnd;
    } else {
      actualKey = '24h';
      start = end - DAY;
    }
    const span = end - start;
    const binMs = span <= 30 * HOUR ? HOUR : 6 * HOUR;
    const count = Math.max(1, Math.ceil(span / binMs));
    const bins = [];
    for (let i = 0; i < count; i += 1) {
      const s = start + i * binMs;
      bins.push({ index: i, start: s, end: Math.min(end, s + binMs) });
    }
    const label = actualKey === '24h' ? '过去 24 小时' : actualKey === '7d' ? '近 7 天' : '所选时段';
    return {
      key: actualKey,
      requestedKey: key,
      label,
      start,
      end,
      span,
      prevStart: start - span,
      prevEnd: start,
      binMs,
      bins,
      isNow: end === SNAPSHOT_END,
      short: fmt.shortDateTime(start) + ' 至 ' + fmt.shortDateTime(end)
    };
  }

  function normalizeState(input) {
    const state = input && typeof input === 'object' ? input : {};
    const scenario = SCENARIOS.some((s) => s.id === state.scenario) ? state.scenario : 'incident';
    const mode = MODES.some((m) => m.id === state.mode) ? state.mode : 'all';
    const platform = PLATFORMS.some((p) => p.id === state.platform) ? state.platform : 'all';
    let range = ['24h', '7d', 'custom'].includes(state.range) ? state.range : '24h';
    const customStart = Number.isFinite(state.customStart) ? state.customStart : null;
    const customEnd = Number.isFinite(state.customEnd) ? state.customEnd : null;
    if (range === 'custom' && !validCustom(customStart, customEnd)) range = '24h';
    return {
      scenario,
      range,
      platform,
      mode,
      customStart,
      customEnd
    };
  }

  function countsOf(attempts) {
    const c = {
      tests: 0,
      success: 0,
      failed: 0,
      blocked: 0,
      collectionFailed: 0,
      inconclusive: 0,
      cancelled: 0
    };
    for (const a of attempts) {
      c.tests += 1;
      if (a.outcome === 'success') c.success += 1;
      else if (a.outcome === 'failed') c.failed += 1;
      else if (a.outcome === 'blocked') c.blocked += 1;
      else if (a.outcome === 'collection_failed') c.collectionFailed += 1;
      else if (a.outcome === 'inconclusive') c.inconclusive += 1;
      else if (a.outcome === 'cancelled') c.cancelled += 1;
    }
    return c;
  }

  function percentile(values, p) {
    if (!values.length) return null;
    const sorted = values.slice().sort((a, b) => a - b);
    const idx = (sorted.length - 1) * p;
    const lo = Math.floor(idx);
    const hi = Math.ceil(idx);
    if (lo === hi) return sorted[lo];
    return sorted[lo] + (sorted[hi] - sorted[lo]) * (idx - lo);
  }

  function secondaryOf(type, attempts) {
    if (type === 'video') {
      let stall = 0;
      let play = 0;
      let n = 0;
      let firstN = 0;
      const first = [];
      for (const a of attempts) {
        if (a.values.first_frame_ms != null) {
          first.push(a.values.first_frame_ms);
          firstN += 1;
        }
        if (a.values.play_ms != null && a.values.stall_ms != null) {
          play += a.values.play_ms;
          stall += a.values.stall_ms;
          n += 1;
        }
      }
      return {
        kind: 'ratio',
        n,
        numerator: stall,
        denominator: play,
        ratio: play > 0 ? stall / play : null,
        firstFrameN: firstN,
        firstFrameP50: percentile(first, 0.5),
        firstFrameP95: percentile(first, 0.95),
        observed: n > 0
      };
    }
    let key = 'fcp_ms';
    if (type === 'ping') key = 'rtt_ms';
    if (type === 'download') key = 'speed_bps';
    const values = attempts.map((a) => a.values[key]).filter((v) => v != null);
    return {
      kind: type === 'download' ? 'speed' : 'duration',
      n: values.length,
      p50: percentile(values, 0.5),
      p95: percentile(values, 0.95),
      observed: values.length > 0
    };
  }

  function statsOf(type, attempts) {
    const c = countsOf(attempts);
    const valid = c.success + c.failed;
    return Object.assign({}, c, {
      valid,
      rate: valid > 0 ? c.success / valid : null,
      secondary: secondaryOf(type, attempts)
    });
  }

  function groupIssues(attempts) {
    const map = new Map();
    for (const a of attempts) {
      if (a.outcome === 'success') continue;
      const key = a.target + '|' + a.outcome + '|' + (a.reason || '');
      let g = map.get(key);
      if (!g) {
        g = {
          type: a.type,
          target: a.target,
          targetLabel: targetLabel(a.type, a.target),
          outcome: a.outcome,
          causeLabel: outcomeLabel(a.type, a.outcome),
          reason: a.reason,
          reasonLabel: REASON_LABELS[a.reason] || '未分类原因',
          count: 0,
          modes: [],
          times: []
        };
        map.set(key, g);
      }
      g.count += 1;
      if (!g.modes.includes(a.mode)) g.modes.push(a.mode);
      g.times.push(a.ts);
    }
    return Array.from(map.values())
      .map((g) => Object.assign({}, g, { times: g.times.sort((x, y) => x - y) }))
      .sort((a, b) => b.count - a.count);
  }

  function binState(counts) {
    if (counts.tests === 0) return 'untested';
    if (counts.failed > 0) return 'failed';
    if (counts.blocked > 0) return 'blocked';
    if (counts.collectionFailed > 0) return 'collection_failed';
    if (counts.inconclusive > 0) return 'inconclusive';
    return 'normal';
  }

  function buildBin(type, attempts, bin, modes) {
    const c = countsOf(attempts);
    const valid = c.success + c.failed;
    return {
      index: bin.index,
      start: bin.start,
      end: bin.end,
      counts: c,
      valid,
      rate: valid > 0 ? c.success / valid : null,
      state: binState(c),
      barTone: c.failed > 0 ? 'fail' : c.inconclusive > 0 ? 'warn' : valid > 0 ? 'ok' : null,
      marks: {
        blocked: c.blocked > 0,
        collect: c.collectionFailed > 0,
        inconclusive: c.inconclusive > 0
      },
      issues: groupIssues(attempts),
      byMode: modes.map((m) => {
        const s = statsOf(type, attempts.filter((a) => a.mode === m));
        return Object.assign({ mode: m }, s);
      })
    };
  }

  function buildLane(type, attempts, prevAttempts, range, modes) {
    const perMode = {};
    const prevPerMode = {};
    for (const m of modes) {
      perMode[m] = statsOf(type, attempts.filter((a) => a.mode === m));
      prevPerMode[m] = statsOf(type, prevAttempts.filter((a) => a.mode === m));
    }
    const bins = range.bins.map((bin) =>
      buildBin(type, attempts.filter((a) => a.ts >= bin.start && a.ts < bin.end), bin, modes)
    );
    return {
      type,
      label: TYPES[type].label,
      rateLabel: TYPES[type].rateLabel,
      rateSubject: TYPES[type].rateSubject,
      overall: statsOf(type, attempts),
      perMode,
      prevPerMode,
      bins,
      coverage: {
        tested: bins.filter((b) => b.counts.tests > 0).length,
        total: bins.length
      }
    };
  }

  function binRangeLabel(bin, range) {
    const start = bin.start;
    const end = bin.end;
    const endDate = parts(Math.max(start, end - 1));
    const startDate = parts(start);
    const crosses = dateKey(start) !== dateKey(endDate);
    const withDate = range.key !== '24h' || dateKey(start) !== dateKey(range.end - 1);
    const endTime = fmt.time(end);
    let text = fmt.time(start) + '–' + endTime;
    if (withDate) {
      text = fmt.shortDate(start) + ' ' + text;
      if (crosses) text = fmt.shortDate(start) + ' ' + fmt.time(start) + '–' + fmt.shortDate(end) + ' ' + endTime;
    }
    return text;
  }

  function binAriaLabel(bin, lane, range) {
    const rangeText = binRangeLabel(bin, range);
    const label = TYPES[lane.type].label;
    if (bin.state === 'untested') return rangeText + ' ' + label + '：未测试';
    const rate = bin.rate == null ? '无有效观测' : fmt.percent(bin.rate);
    const bits = [];
    bits.push(rangeText + ' ' + label + '：' + stateLabel(bin.state));
    bits.push('成功率 ' + rate + '（成功 ' + bin.counts.success + ' / 可判定 ' + bin.valid + '）');
    if (bin.counts.blocked > 0) bits.push('访问受限 ' + bin.counts.blocked + ' 次');
    if (bin.counts.collectionFailed > 0) bits.push('采集失败 ' + bin.counts.collectionFailed + ' 次');
    if (bin.counts.inconclusive > 0) bits.push('未决 ' + bin.counts.inconclusive + ' 次');
    return bits.join('，');
  }

  const INCIDENT_DEFS = [
    {
      id: 'bilibili',
      type: 'video',
      target: 'bilibili',
      targetName: '哔哩哔哩',
      cause: 'failed',
      causeLabel: '播放失败',
      mode: 'full',
      impact: '2 个播放目标',
      detail: 'bilibili',
      retest: {
        ts: SNAPSHOT_END - 8 * MIN,
        outcome: 'failed',
        phrase: '仍失败'
      }
    },
    {
      id: 'tencent',
      type: 'video',
      target: 'tencent',
      targetName: '腾讯视频',
      cause: 'blocked',
      causeLabel: '访问受限',
      mode: 'full',
      impact: '2 个播放目标',
      detail: 'tencent',
      retest: {
        ts: SNAPSHOT_END - 5 * MIN,
        outcome: 'blocked',
        phrase: '仍受限'
      }
    },
    {
      id: 'youku',
      type: 'video',
      target: 'youku',
      targetName: '优酷',
      cause: 'collection_failed',
      causeLabel: '采集失败',
      mode: 'quick',
      impact: '1 个播放目标',
      detail: 'youku',
      retest: {
        ts: Date.UTC(2026, 0, 1, 1, 58, 0),
        outcome: 'success',
        phrase: '已恢复'
      }
    },
    {
      id: 'mall',
      type: 'website',
      target: 'mall',
      targetName: '商城首页',
      cause: 'failed',
      causeLabel: '打开失败',
      mode: 'full',
      impact: '1 个网页目标',
      detail: null,
      retest: {
        ts: Date.UTC(2026, 0, 1, 5, 10, 0),
        outcome: 'success',
        phrase: '已恢复'
      }
    }
  ];

  function buildIncidents(state, filteredWindow, range, modes) {
    if (state.scenario !== 'incident') return [];
    const out = [];
    for (const def of INCIDENT_DEFS) {
      if (!modes.includes(def.mode)) continue;
      if (state.platform !== 'all' && def.type === 'video' && def.target !== state.platform) continue;
      const targetAttempts = filteredWindow.filter(
        (a) => a.type === def.type && a.target === def.target && a.mode === def.mode
      );
      const causeAttempts = targetAttempts.filter((a) => a.outcome === def.cause);
      if (!causeAttempts.length) continue;
      const binsSeen = [];
      for (const a of causeAttempts) {
        const bin = range.bins.find((b) => a.ts >= b.start && a.ts < b.end);
        if (bin && !binsSeen.some((x) => x.index === bin.index)) binsSeen.push(bin);
      }
      binsSeen.sort((a, b) => a.start - b.start);
      const periods = binsSeen.slice(0, 2).map((bin) => binRangeLabel(bin, range));
      const more = binsSeen.length > 2 ? ' 等 ' + binsSeen.length + ' 个时段' : '';
      const retest = def.retest
        ? Object.assign({}, def.retest, {
            inWindow: def.retest.ts >= range.start && def.retest.ts < range.end,
            time: fmt.time(def.retest.ts)
          })
        : null;
      out.push({
        id: def.id,
        type: def.type,
        target: def.target,
        targetName: def.targetName,
        cause: def.cause,
        causeLabel: def.causeLabel,
        mode: def.mode,
        modeLabel: MODE_LABEL[def.mode] + '模式',
        impact: def.impact,
        detail: def.detail,
        causeCount: causeAttempts.length,
        firstBinIndex: binsSeen.length ? binsSeen[0].index : null,
        tests: targetAttempts.length,
        valid: targetAttempts.filter((a) => a.outcome === 'success' || a.outcome === 'failed').length,
        periodText: periods.join('、') + more,
        retest
      });
    }
    return out;
  }

  function groupOutcomeTargets(attempts, outcome) {
    const map = new Map();
    for (const a of attempts) {
      if (a.outcome !== outcome) continue;
      const key = a.type + '|' + a.target;
      const g = map.get(key) || {
        type: a.type,
        target: a.target,
        targetLabel: targetLabel(a.type, a.target),
        count: 0
      };
      g.count += 1;
      map.set(key, g);
    }
    return Array.from(map.values());
  }

  function comparePhrase(current, previous) {
    if (!previous || previous.valid === 0 || previous.rate == null) return '前一时段无可比样本';
    const delta = Math.round((current - previous.rate) * 1000) / 10;
    if (delta === 0) return '与前一时段持平';
    const word = delta > 0 ? '上升' : '下降';
    return '较前一时段' + word + ' ' + Math.abs(delta).toFixed(1) + ' 个百分点（前值 ' + fmt.percent(previous.rate) + '）';
  }

  function buildSummary(range, lanes, incidents, filteredWindow, modes, state) {
    if (filteredWindow.length === 0) return { noData: true };
    const prefix =
      range.key === 'custom' ? '所选时段（' + range.short + '）' : range.label;
    const failedIncidents = incidents
      .filter((i) => i.cause === 'failed')
      .sort((a, b) => b.causeCount - a.causeCount);
    const pieces = failedIncidents.map((i) => {
      let text =
        TYPES[i.type].label +
        '出现 ' +
        i.causeCount +
        ' 次' +
        i.causeLabel +
        '，涉及' +
        i.targetName +
        '（' +
        i.impact +
        '）';
      if (i.retest && i.retest.inWindow) {
        text += '，' + i.retest.time + ' 复测' + i.retest.phrase;
      }
      return text;
    });
    const headline =
      prefix + '，' + (pieces.length ? pieces.join('；') + '。' : '已执行的测试未出现明确失败。');

    let primary = failedIncidents.length ? failedIncidents[0].type : null;
    if (!primary) {
      primary = TYPE_ORDER.find((t) => lanes[t].overall.valid > 0) || null;
    }
    let comparison = '';
    if (primary) {
      const lane = lanes[primary];
      let subject = lane.rateSubject;
      if (primary === 'video' && state.platform !== 'all') {
        subject = targetLabel('video', state.platform) + '起播成功率';
      }
      const parts = [];
      for (const m of modes) {
        const cur = lane.perMode[m];
        if (!cur || cur.valid === 0 || cur.rate == null) continue;
        parts.push(
          MODE_LABEL[m] +
            '模式 ' +
            fmt.percent(cur.rate) +
            '（' +
            cur.success +
            '/' +
            cur.valid +
            '），' +
            comparePhrase(cur.rate, lane.prevPerMode[m])
        );
      }
      if (parts.length) comparison = subject + '：' + parts.join('；') + '。';
    }

    const separate = [];
    const separateBits = [];
    for (const outcome of ['blocked', 'collection_failed', 'inconclusive', 'cancelled']) {
      const groups = groupOutcomeTargets(filteredWindow, outcome);
      if (!groups.length) continue;
      const total = groups.reduce((sum, g) => sum + g.count, 0);
      const detail = groups.map((g) => g.targetLabel + ' ' + g.count).join('、');
      separateBits.push(OUTCOME_LABELS[outcome] + ' ' + total + ' 次（' + detail + '）');
    }
    if (separateBits.length) {
      separate.push(separateBits.join('、') + '；单列，不参与成功率计算。');
    } else {
      separate.push('无访问受限、采集失败和未决记录。');
    }
    const untested = TYPE_ORDER.map((t) => ({ t, n: lanes[t].coverage.total - lanes[t].coverage.tested })).filter(
      (x) => x.n > 0
    );
    if (untested.length) {
      separate.push(
        '未测试时段：' + untested.map((x) => TYPES[x.t].label + ' ' + x.n).join('、') + '。'
      );
    } else {
      separate.push('所有时段均有测试记录。');
    }

    return {
      noData: false,
      headline,
      comparison,
      separate
    };
  }

  function aggregate(inputState) {
    const state = normalizeState(inputState);
    const scenario = state.scenario;
    const range = makeRange(state);
    const modeFilter = state.mode;
    const modes = modeFilter === 'all' ? ['quick', 'full'] : [modeFilter];
    const all = buildAttempts(scenario);
    const matches = (a) =>
      modes.includes(a.mode) && (a.type !== 'video' || state.platform === 'all' || a.target === state.platform);
    const windowAttempts = all.filter((a) => a.ts >= range.start && a.ts < range.end && matches(a));
    const prevAttempts = all.filter((a) => a.ts >= range.prevStart && a.ts < range.prevEnd && matches(a));
    const lanes = {};
    for (const type of TYPE_ORDER) {
      lanes[type] = buildLane(
        type,
        windowAttempts.filter((a) => a.type === type),
        prevAttempts.filter((a) => a.type === type),
        range,
        modes
      );
    }
    const incidents = buildIncidents(state, windowAttempts, range, modes);
    const summary = buildSummary(range, lanes, incidents, windowAttempts, modes, state);
    return {
      state,
      scenario,
      range,
      modes,
      modeFilter,
      lanes,
      incidents,
      summary,
      totals: {
        attempts: windowAttempts.length,
        retests: windowAttempts.filter((a) => a.retest).length
      },
      snapshotEnd: SNAPSHOT_END
    };
  }

  function axisTicks(range) {
    const span = range.span;
    const count = span <= 30 * HOUR ? 6 : 7;
    const ticks = [];
    for (let i = 0; i <= count; i += 1) {
      const ts = range.start + (span * i) / count;
      ticks.push({ p: i / count, ts, edge: i === 0 ? 'start' : i === count ? 'end' : null });
    }
    return ticks;
  }

  function axisLabel(ts, range, tick) {
    if (tick.edge === 'end' && range.isNow) return '现在';
    const p = parts(ts);
    if (range.span > 30 * HOUR) {
      const interval = range.span / 7;
      if (interval >= 23 * HOUR) return p.m + '月' + p.d + '日';
      return p.m + '月' + p.d + '日 ' + pad2(p.hh) + ':00';
    }
    return pad2(p.hh) + ':' + pad2(p.mm);
  }

  NP.data = {
    SNAPSHOT_END,
    HISTORY_START,
    TYPE_ORDER,
    TYPES,
    MODES,
    MODE_LABEL,
    SCENARIOS,
    PLATFORMS,
    REASON_LABELS,
    fmt,
    targetLabel,
    outcomeLabel,
    stateLabel,
    makeRange,
    normalizeState,
    aggregate,
    axisTicks,
    axisLabel,
    binRangeLabel,
    binAriaLabel,
    validCustom
  };
})();
