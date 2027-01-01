(function () {
  'use strict';

  const NP = (window.NP = window.NP || {});
  const data = NP.data;
  const fmt = data.fmt;
  const STATE_KEY = 'np.overview.state.v1';
  const THEME_KEY = 'np.theme';
  const NAV_KEY = 'np.nav.collapsed';

  function esc(value) {
    return String(value == null ? '' : value)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  const icon = {
    brand:
      '<svg viewBox="0 0 24 24" aria-hidden="true" class="brand-glyph"><rect x="3" y="4.5" width="18" height="3.4" rx="1.7"/><rect x="3" y="10.3" width="12.6" height="3.4" rx="1.7"/><rect x="3" y="16.1" width="15.6" height="3.4" rx="1.7"/></svg>',
    overview:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3 5h14M3 10h9M3 15h11" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>',
    report:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><rect x="2.5" y="4" width="15" height="10" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M7 17h6" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>',
    list:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M7 5h10M7 10h10M7 15h10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="3.6" cy="5" r="1.1" fill="currentColor"/><circle cx="3.6" cy="10" r="1.1" fill="currentColor"/><circle cx="3.6" cy="15" r="1.1" fill="currentColor"/></svg>',
    plus:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M10 4v12M4 10h12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>',
    calendar:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><rect x="3" y="4.5" width="14" height="12" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M3 8h14M7 3v3M13 3v3" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>',
    settings:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="2.6" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M10 2.8v2M10 15.2v2M2.8 10h2M15.2 10h2M4.9 4.9l1.4 1.4M13.7 13.7l1.4 1.4M15.1 4.9l-1.4 1.4M6.3 13.7l-1.4 1.4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>',
    collapse:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M12.5 5l-5 5 5 5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    close:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 5l10 10M15 5L5 15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>',
    menu:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3.5 6h13M3.5 10h13M3.5 14h13" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>',
    arrowLeft:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M12 4.5L6.5 10l5.5 5.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    arrowRight:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M8 4.5L13.5 10 8 15.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    chevron:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 7.5l5 5 5-5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    fullscreen:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3.5 7.5V3.5h4M16.5 7.5V3.5h-4M3.5 12.5v4h4M16.5 12.5v4h-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    print:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 7V3.5h10V7M5 14.5H3.5v-7h13v7H15M5 12.5h10v4H5z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/></svg>',
    sun:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="3.1" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M10 2.6v1.6M10 15.8v1.6M2.6 10h1.6M15.8 10h1.6M4.8 4.8l1.1 1.1M14.1 14.1l1.1 1.1M15.2 4.8l-1.1 1.1M5.9 14.1l-1.1 1.1" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>',
    moon:
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M15.8 12.6A6.8 6.8 0 017.4 4.2a5.8 5.8 0 108.4 8.4z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/></svg>'
  };

  function themeNow() {
    return document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light';
  }

  function applyTheme(theme) {
    const next = theme === 'dark' ? 'dark' : 'light';
    if (next === 'dark') document.documentElement.dataset.theme = 'dark';
    else delete document.documentElement.dataset.theme;
    try {
      localStorage.setItem(THEME_KEY, next);
    } catch (err) {
      /* 本地存储不可用时仍保持本次会话外观 */
    }
    syncTheme();
    document.dispatchEvent(new CustomEvent('np:theme', { detail: next }));
  }

  function syncTheme() {
    const theme = themeNow();
    document.querySelectorAll('[data-set-theme]').forEach((btn) => {
      const pressed = btn.getAttribute('data-set-theme') === theme;
      btn.setAttribute('aria-pressed', pressed ? 'true' : 'false');
    });
    document.querySelectorAll('[data-theme-toggle]').forEach((btn) => {
      btn.setAttribute('aria-label', theme === 'dark' ? '切换为浅色模式' : '切换为深色模式');
      const label = btn.querySelector('[data-theme-label]');
      if (label) label.textContent = theme === 'dark' ? '浅色' : '深色';
    });
  }

  document.addEventListener('click', (event) => {
    const setBtn = event.target.closest('[data-set-theme]');
    if (setBtn) {
      applyTheme(setBtn.getAttribute('data-set-theme'));
      return;
    }
    const toggleBtn = event.target.closest('[data-theme-toggle]');
    if (toggleBtn) {
      applyTheme(themeNow() === 'dark' ? 'light' : 'dark');
    }
  });

  const stateApi = {
    defaults() {
      return {
        scenario: 'incident',
        range: '24h',
        platform: 'all',
        mode: 'all',
        customStart: null,
        customEnd: null,
        scrollY: 0
      };
    },
    load() {
      const base = stateApi.defaults();
      try {
        const raw = sessionStorage.getItem(STATE_KEY);
        if (!raw) return base;
        const parsed = JSON.parse(raw);
        const normalized = data.normalizeState(parsed);
        normalized.scrollY = Number.isFinite(parsed.scrollY) ? parsed.scrollY : 0;
        return Object.assign(base, normalized);
      } catch (err) {
        return base;
      }
    },
    save(state) {
      try {
        sessionStorage.setItem(STATE_KEY, JSON.stringify(state));
      } catch (err) {
        /* 忽略会话存储不可用 */
      }
    },
    reportUrl(state) {
      const p = new URLSearchParams();
      p.set('range', state.range);
      p.set('platform', state.platform);
      p.set('mode', state.mode);
      p.set('scenario', state.scenario);
      if (state.range === 'custom' && state.customStart != null && state.customEnd != null) {
        p.set('start', String(state.customStart));
        p.set('end', String(state.customEnd));
      }
      return 'report.html?' + p.toString();
    },
    fromReportQuery() {
      const sp = new URLSearchParams(location.search);
      const saved = stateApi.load();
      const state = Object.assign({}, saved);
      ['range', 'platform', 'mode', 'scenario'].forEach((key) => {
        if (sp.has(key)) state[key] = sp.get(key);
      });
      if (sp.has('start')) state.customStart = Number(sp.get('start'));
      if (sp.has('end')) state.customEnd = Number(sp.get('end'));
      const normalized = data.normalizeState(state);
      normalized.scrollY = 0;
      return normalized;
    }
  };

  function tag(kind, label, plain) {
    return (
      '<span class="tag tag--' +
      esc(kind) +
      (plain ? ' tag--plain' : '') +
      '"><span class="tag-mark" aria-hidden="true"></span>' +
      esc(label) +
      '</span>'
    );
  }

  function stateKind(state) {
    if (state === 'normal') return 'ok';
    if (state === 'failed') return 'fail';
    if (state === 'blocked') return 'blocked';
    if (state === 'collection_failed') return 'collect';
    if (state === 'inconclusive') return 'warn';
    return 'neutral';
  }

  function causeKind(cause) {
    if (cause === 'failed') return 'fail';
    if (cause === 'blocked') return 'blocked';
    if (cause === 'collection_failed') return 'collect';
    if (cause === 'normal') return 'ok';
    return 'warn';
  }

  function bindGlobalThemeShortcut() {
    document.querySelectorAll('[data-theme-toggle]').forEach((btn) => {
      if (btn.dataset.boundTheme) return;
      btn.dataset.boundTheme = '1';
    });
  }

  const shell = {
    mount(options) {
      const active = options && options.active === 'report' ? 'report' : options && options.active === 'detail' ? 'overview' : 'overview';
      const sidebar = document.getElementById('sidebar');
      const mobilebar = document.getElementById('mobilebar');
      const app = document.getElementById('app');
      if (!sidebar || !app) return;
      const navItem = (href, id, label, iconName, isActive, extra) =>
        '<a class="nav-item' +
        (isActive ? ' is-active' : '') +
        '" href="' +
        href +
        '"' +
        (isActive ? ' aria-current="page"' : '') +
        (id === 'report' ? ' data-report-link' : '') +
        ' title="' +
        esc(label) +
        '"><span class="nav-icon">' +
        icon[iconName] +
        '</span><span class="nav-text">' +
        esc(label) +
        '</span>' +
        (extra || '') +
        '</a>';
      const disabledItem = (label, iconName) =>
        '<span class="nav-item is-muted" aria-disabled="true" title="后续页面，本批样稿未包含"><span class="nav-icon">' +
        icon[iconName] +
        '</span><span class="nav-text">' +
        esc(label) +
        '</span></span>';
      sidebar.innerHTML =
        '<div class="sidebar-head">' +
        '<a class="brand" href="index.html" aria-label="NetPulse 网络质量监测首页">' +
        icon.brand +
        '<span class="brand-text"><span class="brand-name">NetPulse</span><span class="brand-sub">网络质量监测</span></span>' +
        '</a>' +
        '<button class="icon-btn nav-collapse" type="button" data-collapse-nav aria-label="收起导航" aria-expanded="true">' +
        icon.collapse +
        '</button>' +
        '<button class="icon-btn nav-close" type="button" data-close-nav aria-label="关闭导航">' +
        icon.close +
        '</button>' +
        '</div>' +
        '<nav class="nav" aria-label="主要页面">' +
        navItem('index.html', 'overview', '质量概览', 'overview', active === 'overview') +
        navItem('report.html', 'report', '汇报视图', 'report', active === 'report') +
        '<p class="nav-label">后续页面</p>' +
        disabledItem('测试记录', 'list') +
        disabledItem('新建测试', 'plus') +
        disabledItem('定时计划', 'calendar') +
        disabledItem('设置', 'settings') +
        '</nav>' +
        '<div class="rail-ledger" aria-label="阅读口径">' +
        '<p class="rail-ledger-title">阅读口径</p>' +
        '<ul class="rail-ledger-list">' +
        '<li>成功率 = 成功 ÷ 可判定观测</li>' +
        '<li>访问受限、采集失败、未采集、未决单列</li>' +
        '<li>未测试时段留白，不连接补齐</li>' +
        '</ul>' +
        '<p class="rail-ledger-time">示例快照 2026-01-01 14:00</p>' +
        '</div>' +
        '<div class="sidebar-foot">' +
        '<div class="theme-switch" role="group" aria-label="外观">' +
        '<button type="button" data-set-theme="light" aria-pressed="true">' +
        icon.sun +
        '<span>浅色</span></button>' +
        '<button type="button" data-set-theme="dark" aria-pressed="false">' +
        icon.moon +
        '<span>深色</span></button>' +
        '</div>' +
        '<p class="sidebar-note">界面样稿，数字来自示例快照</p>' +
        '</div>';
      if (mobilebar) {
        mobilebar.innerHTML =
          '<button class="icon-btn" type="button" data-nav-open aria-label="打开导航" aria-controls="sidebar" aria-expanded="false">' +
          icon.menu +
          '</button>' +
          '<a class="brand brand--mobile" href="index.html" aria-label="NetPulse 网络质量监测首页">' +
          icon.brand +
          '<span class="brand-name">NetPulse</span></a>' +
          '<button class="icon-btn mobile-theme" type="button" data-theme-toggle aria-label="切换为深色模式"><span data-theme-label>深色</span></button>';
      }

      const scrim = document.getElementById('navScrim');
      const collapseBtn = sidebar.querySelector('[data-collapse-nav]');
      const openBtn = mobilebar ? mobilebar.querySelector('[data-nav-open]') : null;
      const closeBtn = sidebar.querySelector('[data-close-nav]');
      const media = window.matchMedia('(max-width: 1023px)');

      function setCollapsed(collapsed) {
        app.dataset.navCollapsed = collapsed ? 'true' : 'false';
        const label = collapsed ? '展开导航' : '收起导航';
        if (collapseBtn) {
          collapseBtn.setAttribute('aria-label', label);
          collapseBtn.setAttribute('aria-expanded', collapsed ? 'false' : 'true');
          collapseBtn.innerHTML = collapsed ? icon.arrowRight : icon.collapse;
        }
        try {
          localStorage.setItem(NAV_KEY, collapsed ? '1' : '0');
        } catch (err) {
          /* 忽略 */
        }
      }

      function setMobileOpen(open) {
        app.dataset.navOpen = open ? 'true' : 'false';
        if (scrim) scrim.hidden = !open;
        if (openBtn) openBtn.setAttribute('aria-expanded', open ? 'true' : 'false');
        document.body.classList.toggle('nav-open', open);
        if (open) {
          const first = sidebar.querySelector('.nav-item');
          if (first) first.focus();
        } else if (openBtn) {
          openBtn.focus();
        }
      }

      let collapsed = false;
      try {
        collapsed = localStorage.getItem(NAV_KEY) === '1';
      } catch (err) {
        collapsed = false;
      }
      setCollapsed(collapsed);
      if (collapseBtn) {
        collapseBtn.addEventListener('click', () => setCollapsed(app.dataset.navCollapsed !== 'true'));
      }
      if (openBtn) openBtn.addEventListener('click', () => setMobileOpen(app.dataset.navOpen !== 'true'));
      if (closeBtn) closeBtn.addEventListener('click', () => setMobileOpen(false));
      if (scrim) scrim.addEventListener('click', () => setMobileOpen(false));
      document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && app.dataset.navOpen === 'true') setMobileOpen(false);
      });
      const onMedia = () => {
        if (!media.matches && app.dataset.navOpen === 'true') setMobileOpen(false);
      };
      if (media.addEventListener) media.addEventListener('change', onMedia);
      window.addEventListener('resize', () => {
        if (window.innerWidth >= 1024 && app.dataset.navOpen === 'true') setMobileOpen(false);
      });
      syncTheme();
      bindGlobalThemeShortcut();
    }
  };

  function metricSecondaryText(type, sec) {
    if (!sec || !sec.observed) return { value: '未观测', note: '' };
    if (type === 'video') {
      return {
        value: fmt.percent(sec.ratio, 1),
        note: 'n=' + sec.n
      };
    }
    if (type === 'website') return { value: fmt.seconds(sec.p50), note: 'P50，n=' + sec.n };
    if (type === 'ping') return { value: fmt.ms(sec.p50), note: 'P50，n=' + sec.n };
    return { value: fmt.mbps(sec.p50), note: 'P50，n=' + sec.n };
  }

  function renderMetrics(lane, opts) {
    const modeFilter = opts.modeFilter || 'all';
    const modes = modeFilter === 'all' ? ['quick', 'full'] : [modeFilter];
    const secondaryMode = modeFilter === 'quick' ? 'quick' : 'full';
    const primaryLines = modes
      .map((m) => {
        const s = lane.perMode[m];
        if (!s || s.valid === 0 || s.rate == null) {
          return (
            '<div class="tl-metric-line"><span class="tl-mode">' +
            data.MODE_LABEL[m] +
            '</span><span class="tl-no-obs">无可判定观测</span></div>'
          );
        }
        return (
          '<div class="tl-metric-line"><span class="tl-mode">' +
          data.MODE_LABEL[m] +
          '</span><b class="tl-val">' +
          fmt.percent(s.rate) +
          '</b><span class="tl-n">' +
          s.success +
          '/' +
          s.valid +
          '</span></div>'
        );
      })
      .join('');
    const sec = lane.perMode[secondaryMode] ? lane.perMode[secondaryMode].secondary : null;
    const secText = metricSecondaryText(lane.type, sec);
    const showSecMode = modeFilter === 'all';
    const secondaryLines =
      '<div class="tl-metric-line tl-metric-line--secondary">' +
      '<b class="tl-val">' +
      esc(secText.value) +
      '</b>' +
      (secText.note ? '<span class="tl-n">' + esc(secText.note) + '</span>' : '') +
      '</div>';
    const secondaryTitle =
      esc(data.TYPES[lane.type].secondaryLabel) +
      (showSecMode ? ' <span class="tl-metric-mode">' + data.MODE_LABEL[secondaryMode] + '</span>' : '');
    const primary =
      '<div class="tl-metric"><div class="tl-metric-name">' +
      esc(lane.rateLabel) +
      '</div>' +
      primaryLines +
      '</div>';
    const secondary =
      '<div class="tl-metric"><div class="tl-metric-name">' +
      secondaryTitle +
      '</div>' +
      secondaryLines +
      '</div>';
    if (opts.metricMode === 'primary') return primary;
    if (opts.metricMode === 'none') return '';
    return primary + secondary;
  }

  function cellInner(bin) {
    if (bin.state === 'untested') return '';
    let inner = '';
    const marks = [];
    if (bin.valid > 0 && bin.rate != null) {
      inner += '<span class="tl-bar" aria-hidden="true"></span>';
    } else if (bin.marks.blocked || bin.marks.collect || bin.marks.inconclusive) {
      inner += '<span class="tl-pattern" aria-hidden="true"></span>';
    }
    if (bin.marks.blocked) marks.push('<i class="tl-mark tl-mark--blocked" aria-hidden="true"></i>');
    if (bin.marks.collect) marks.push('<i class="tl-mark tl-mark--collect" aria-hidden="true"></i>');
    if (bin.marks.inconclusive) marks.push('<i class="tl-mark tl-mark--inconclusive" aria-hidden="true"></i>');
    if (marks.length) inner += '<span class="tl-marks" aria-hidden="true">' + marks.join('') + '</span>';
    return inner;
  }

  const LEGEND = [
    { kind: 'normal', label: '正常', note: '可判定观测全部成功' },
    { kind: 'failed', label: '失败', note: '有明确失败' },
    { kind: 'inconclusive', label: '未决', note: '需关注，未形成明确失败' },
    { kind: 'blocked', label: '访问受限', note: '单列，不参与成功率' },
    { kind: 'collection_failed', label: '采集失败', note: '单列，不参与成功率' },
    { kind: 'untested', label: '未测试', note: '时段留白' }
  ];

  function renderLegendHtml() {
    return (
      '<ul class="tl-legend" aria-label="图例">' +
      LEGEND.map(
        (item) =>
          '<li class="tl-legend-item" data-kind="' +
          item.kind +
          '"><span class="tl-legend-swatch" aria-hidden="true"></span><span>' +
          esc(item.label) +
          '</span></li>'
      ).join('') +
      '</ul>'
    );
  }

  function timelineHtml(agg, opts) {
    const variant = opts.variant || 'overview';
    const interactive = variant === 'overview' && opts.interactive !== false;
    const metricMode = opts.metricMode || 'both';
    const ticks = data.axisTicks(agg.range)
      .map((tick) => {
        const label = data.axisLabel(tick.ts, agg.range, tick);
        return '<span class="tl-axis-tick">' + esc(label) + '</span>';
      })
      .join('');
    const lanesHtml = data.TYPE_ORDER.map((type) => {
      const lane = agg.lanes[type];
      const cells = lane.bins
        .map((bin, index) => {
          const aria = data.binAriaLabel(bin, lane, agg.range);
          const common =
            'data-state="' +
            bin.state +
            '" data-tone="' +
            (bin.barTone || '') +
            '" data-lane="' +
            type +
            '" data-bin="' +
            index +
            '" aria-label="' +
            esc(aria) +
            '" title="' +
            esc(aria) +
            '" style="--rate:' +
            (bin.rate == null ? 0 : bin.rate) +
            '"';
          if (interactive) {
            return (
              '<button type="button" class="tl-cell" aria-haspopup="dialog"' +
              common +
              (index === 0 ? '' : ' tabindex="-1"') +
              '>' +
              cellInner(bin) +
              '</button>'
            );
          }
          return '<div class="tl-cell" role="img" ' + common + '>' + cellInner(bin) + '</div>';
        })
        .join('');
      return (
        '<div class="tl-label">' +
        '<span class="tl-label-name">' +
        esc(lane.label) +
        '</span>' +
        '<span class="tl-label-sub">' +
        lane.coverage.tested +
        '/' +
        lane.coverage.total +
        ' 时段有测试</span>' +
        '</div>' +
        '<div class="tl-strip" role="group" aria-label="' +
        esc(lane.label) +
        '，按时段结果">' +
        cells +
        '</div>' +
        '<div class="tl-metrics">' +
        renderMetrics(lane, { modeFilter: agg.modeFilter, metricMode }) +
        '</div>'
      );
    }).join('');
    const mobileMetrics = data.TYPE_ORDER.map((type) => {
      const lane = agg.lanes[type];
      return (
        '<div class="tl-mm-row">' +
        '<div class="tl-mm-name">' +
        esc(lane.label) +
        '<span>' +
        lane.coverage.tested +
        '/' +
        lane.coverage.total +
        ' 时段</span></div>' +
        '<div class="tl-mm-metrics">' +
        renderMetrics(lane, { modeFilter: agg.modeFilter, metricMode: 'both' }) +
        '</div>' +
        '</div>'
      );
    }).join('');
    const note =
      variant === 'overview'
        ? '<p class="tl-note">成功率 = 成功 ÷ 可判定观测；访问受限、采集失败、未采集和未决单列，不进入分母；快速与完整模式分开统计。竖条高度表示成功率，右上角标记表示另有访问受限、采集失败或未决。</p>'
        : '';
    return (
      '<div class="timeline" data-variant="' +
      variant +
      '" style="--bins:' +
      agg.range.bins.length +
      '">' +
      '<div class="tl-scroll" tabindex="0" role="region" aria-label="四类测试共用时间轴，可横向滚动">' +
      '<div class="tl-grid">' +
      '<div class="tl-corner" aria-hidden="true">业务质量</div>' +
      '<div class="tl-axis" aria-hidden="true">' +
      ticks +
      '</div>' +
      '<div class="tl-metric-head" aria-hidden="true">指标</div>' +
      lanesHtml +
      '</div></div>' +
      renderLegendHtml() +
      note +
      '<div class="tl-mobile-metrics" aria-label="各业务指标摘要">' +
      mobileMetrics +
      '</div>' +
      '</div>'
    );
  }

  const timeline = {
    render(container, agg, opts) {
      if (!container) return;
      const options = opts || {};
      container.innerHTML = timelineHtml(agg, options);
      if (options.variant === 'report') return;
      const grid = container.querySelector('.tl-grid');
      if (!grid) return;
      const setRoving = (cell) => {
        const type = cell.getAttribute('data-lane');
        container.querySelectorAll('.tl-cell[data-lane="' + type + '"]').forEach((c) => {
          c.setAttribute('tabindex', c === cell ? '0' : '-1');
        });
      };
      const focusCell = (type, index) => {
        const lane = agg.lanes[type];
        if (!lane) return;
        const clamped = Math.max(0, Math.min(lane.bins.length - 1, index));
        const cell = container.querySelector('.tl-cell[data-lane="' + type + '"][data-bin="' + clamped + '"]');
        if (!cell) return;
        setRoving(cell);
        cell.focus();
        if (cell.scrollIntoView) cell.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      };
      grid.addEventListener('click', (event) => {
        const cell = event.target.closest('.tl-cell');
        if (!cell || !cell.getAttribute('aria-haspopup')) return;
        setRoving(cell);
        const type = cell.getAttribute('data-lane');
        const index = Number(cell.getAttribute('data-bin'));
        if (options.onSelect) options.onSelect(type, index, cell);
      });
      grid.addEventListener('keydown', (event) => {
        const cell = event.target.closest('.tl-cell');
        if (!cell) return;
        const type = cell.getAttribute('data-lane');
        const index = Number(cell.getAttribute('data-bin'));
        const laneIndex = data.TYPE_ORDER.indexOf(type);
        let next = null;
        if (event.key === 'ArrowRight') next = { type, index: index + 1 };
        else if (event.key === 'ArrowLeft') next = { type, index: index - 1 };
        else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
          const dir = event.key === 'ArrowDown' ? 1 : -1;
          let li = laneIndex + dir;
          while (li >= 0 && li < data.TYPE_ORDER.length) {
            const t = data.TYPE_ORDER[li];
            const max = agg.lanes[t].bins.length - 1;
            next = { type: t, index: Math.min(index, max) };
            break;
          }
        } else if (event.key === 'Home') next = { type, index: 0 };
        else if (event.key === 'End') next = { type, index: agg.lanes[type].bins.length - 1 };
        if (next) {
          event.preventDefault();
          focusCell(next.type, next.index);
        }
      });
      grid.addEventListener('focusin', (event) => {
        const cell = event.target.closest('.tl-cell');
        if (cell) setRoving(cell);
      });
    }
  };

  function bindReportLinks(state) {
    document.querySelectorAll('a[data-report-link]').forEach((link) => {
      link.setAttribute('href', stateApi.reportUrl(state));
    });
  }

  function primaryRate(lane, modeFilter) {
    const modes = modeFilter === 'all' ? ['quick', 'full'] : [modeFilter];
    for (const m of modes) {
      const s = lane.perMode[m];
      if (s && s.valid > 0 && s.rate != null) return { rate: s.rate, mode: m };
    }
    return null;
  }

  NP.ui = {
    esc,
    icon,
    tag,
    stateKind,
    causeKind,
    themeNow,
    applyTheme,
    syncTheme,
    shell,
    timeline,
    bindReportLinks,
    primaryRate,
    metricSecondaryText
  };
  NP.state = stateApi;
  NP.theme = { apply: applyTheme, sync: syncTheme, now: themeNow };
})();
