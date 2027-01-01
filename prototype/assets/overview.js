(function () {
  'use strict';

  const NP = window.NP;
  if (!NP || !NP.data || !NP.ui) return;
  const data = NP.data;
  const ui = NP.ui;
  const fmt = data.fmt;

  const $ = (id) => document.getElementById(id);
  const els = {
    range: $('rangeSelect'),
    platform: $('platformSelect'),
    mode: $('modeSelect'),
    scenario: $('scenarioSelect'),
    customRange: $('customRange'),
    customStart: $('customStart'),
    customEnd: $('customEnd'),
    applyCustom: $('applyCustom'),
    cancelCustom: $('cancelCustom'),
    customError: $('customError'),
    filterMeta: $('filterMeta'),
    verdict: $('verdict'),
    verdictLead: $('verdictLead'),
    verdictCompare: $('verdictCompare'),
    verdictSeparate: $('verdictSeparate'),
    quality: $('qualitySection'),
    timelineMount: $('timelineMount'),
    attention: $('attentionSection'),
    attentionSub: $('attentionSub'),
    attentionMount: $('attentionMount'),
    emptyState: $('emptyState'),
    emptyMessage: $('emptyMessage'),
    emptyReset: $('emptyReset'),
    emptyExample: $('emptyExample'),
    drawer: $('drawer'),
    drawerScrim: $('drawerScrim'),
    drawerTitle: $('drawerTitle'),
    drawerBody: $('drawerBody'),
    drawerClose: $('drawerClose')
  };

  ui.shell.mount({ active: 'overview' });
  if (els.drawerClose) els.drawerClose.innerHTML = ui.icon.close;

  const initialScroll = Number.isFinite(NP.state.load().scrollY) ? NP.state.load().scrollY : 0;
  let state = NP.state.load();
  let agg = null;
  let customOpen = state.range === 'custom';
  let customDraft = {
    start: state.customStart,
    end: state.customEnd
  };
  if (!Number.isFinite(customDraft.start) || !Number.isFinite(customDraft.end)) {
    customDraft.end = data.SNAPSHOT_END;
    customDraft.start = data.SNAPSHOT_END - 24 * 3600 * 1000;
  }
  let drawerTrigger = null;
  let drawerSelectedCell = null;
  let drawerKeyHandler = null;

  const RANGE_OPTIONS = [
    { id: '24h', label: '过去 24 小时' },
    { id: '7d', label: '近 7 天' },
    { id: 'custom', label: '自定义时段' }
  ];

  function optionHtml(list) {
    return list.map((item) => '<option value="' + ui.esc(item.id) + '">' + ui.esc(item.label) + '</option>').join('');
  }

  function fillSelect(select, list) {
    if (!select) return;
    select.innerHTML = optionHtml(list);
  }

  fillSelect(els.range, RANGE_OPTIONS);
  fillSelect(els.platform, data.PLATFORMS);
  fillSelect(els.mode, data.MODES);
  fillSelect(els.scenario, data.SCENARIOS);

  function filtersActive() {
    return state.range !== '24h' || state.platform !== 'all' || state.mode !== 'all';
  }

  function saveCurrent() {
    state.scrollY = window.scrollY;
    NP.state.save(state);
  }

  function resetFilters() {
    state.range = '24h';
    state.platform = 'all';
    state.mode = 'all';
    state.customStart = null;
    state.customEnd = null;
    state.scenario = state.scenario === 'empty' ? 'incident' : state.scenario;
    customOpen = false;
    saveCurrent();
    render();
  }

  function validateCustom() {
    const start = fmt.fromInputValue(els.customStart.value);
    const end = fmt.fromInputValue(els.customEnd.value);
    if (start == null || end == null) return { error: '请选择开始和结束时间。', start, end };
    if (end <= start) return { error: '结束时间需晚于开始时间。', start, end };
    if (end - start < 3600 * 1000) return { error: '时段至少需要 1 小时。', start, end };
    if (end > data.SNAPSHOT_END) {
      return { error: '结束时间不能晚于示例快照时间 ' + fmt.dateTime(data.SNAPSHOT_END) + '。', start, end };
    }
    if (start < data.SNAPSHOT_END - 7 * 24 * 3600 * 1000) {
      return { error: '开始时间不能早于 ' + fmt.dateTime(data.SNAPSHOT_END - 7 * 24 * 3600 * 1000) + '。', start, end };
    }
    return { error: null, start, end };
  }

  function showCustomPanel(open) {
    if (!els.customRange) return;
    els.customRange.hidden = !open;
    if (open) {
      els.customStart.value = fmt.inputValue(customDraft.start);
      els.customEnd.value = fmt.inputValue(customDraft.end);
      const min = fmt.inputValue(data.SNAPSHOT_END - 7 * 24 * 3600 * 1000);
      const max = fmt.inputValue(data.SNAPSHOT_END);
      els.customStart.min = min;
      els.customStart.max = max;
      els.customEnd.min = min;
      els.customEnd.max = max;
    }
  }

  function syncControls() {
    if (els.range) els.range.value = customOpen ? 'custom' : state.range;
    if (els.platform) els.platform.value = state.platform;
    if (els.mode) els.mode.value = state.mode;
    if (els.scenario) els.scenario.value = state.scenario;
    showCustomPanel(customOpen);
  }

  function filterMetaHtml(range) {
    const bits = [];
    bits.push('<span>显示：' + ui.esc(range.label) + '（' + ui.esc(range.short) + '）</span>');
    bits.push('<span>对比：前一个等长时段</span>');
    if (state.platform !== 'all') {
      bits.push('<span>视频平台：' + ui.esc(data.targetLabel('video', state.platform)) + '（仅影响视频播放）</span>');
    }
    if (state.mode !== 'all') {
      bits.push('<span>测试模式：' + ui.esc(nameOfMode(state.mode)) + '</span>');
    }
    if (filtersActive()) {
      bits.push('<button class="btn btn--quiet btn--sm" type="button" data-reset-filters>清除筛选</button>');
    }
    return bits.join('');
  }

  function nameOfMode(mode) {
    const item = data.MODES.find((m) => m.id === mode);
    return item ? item.label : mode;
  }

  function nameOfScenario(scenario) {
    const item = data.SCENARIOS.find((s) => s.id === scenario);
    return item ? item.label : scenario;
  }

  function nameOfPlatform(platform) {
    const item = data.PLATFORMS.find((p) => p.id === platform);
    return item ? item.label : platform;
  }

  function retestClass(retest) {
    if (!retest) return '';
    if (retest.outcome === 'success') return 'retest-ok';
    if (retest.outcome === 'blocked') return 'retest-warn';
    return 'retest-bad';
  }

  function renderAttention() {
    const incidents = agg.incidents;
    if (!incidents.length) {
      let html = '<p class="attention-empty">本时段未记录失败、访问受限或采集失败。</p>';
      if (filtersActive()) {
        html =
          '<p class="attention-empty">当前筛选下没有可关注的记录。<button class="btn btn--quiet btn--sm" type="button" data-reset-filters>清除筛选</button></p>';
      }
      els.attentionMount.innerHTML = html;
      if (els.attentionSub) els.attentionSub.textContent = '本时段没有需要关注的失败记录。';
      return;
    }
    if (els.attentionSub) {
      els.attentionSub.textContent = incidents.length + ' 项，按当前时段、视频平台和测试模式生成。';
    }
    const rows = incidents
      .map((i) => {
        const kind = ui.causeKind(i.cause);
        const targetCell =
          '<td data-label="需要关注"><div class="cell-target"><strong>' +
          ui.esc(i.targetName) +
          '</strong><small>' +
          ui.esc(data.TYPES[i.type].label) +
          '，' +
          ui.esc(i.modeLabel) +
          '</small>' +
          ui.tag(kind, i.causeLabel) +
          '</div></td>';
        let retestHtml = '<span class="retest-text">窗口内无复测</span>';
        if (i.retest) {
          if (i.retest.inWindow) {
            retestHtml =
              '<span class="retest-text ' +
              retestClass(i.retest) +
              '">' +
              ui.esc(i.retest.time) +
              ' ' +
              ui.esc(i.retest.phrase) +
              '<small>最近一次复测</small></span>';
          } else {
            retestHtml = '<span class="retest-text">窗口内无复测</span>';
          }
        }
        const action =
          i.type === 'video'
            ? '<button class="btn btn--secondary btn--sm" type="button" data-open-incident="' +
              ui.esc(i.detail || i.target) +
              '">查看详情</button>'
            : '<button class="btn btn--secondary btn--sm" type="button" data-open-bin="' +
              ui.esc(i.type + ':' + i.firstBinIndex) +
              '">查看时段</button>';
        const actionLabel = '';
        return (
          '<tr>' +
          targetCell +
          '<td data-label="影响目标">' +
          ui.esc(i.impact) +
          '</td>' +
          '<td data-label="发生时段">' +
          ui.esc(i.periodText) +
          '</td>' +
          '<td data-label="次数/测试"><span class="num">' +
          i.causeCount +
          ' / ' +
          i.tests +
          '</span><br><small style="color:var(--np-ink-3)">可判定 ' +
          i.valid +
          '</small></td>' +
          '<td data-label="最近复测">' +
          retestHtml +
          '</td>' +
          '<td data-label="' +
          actionLabel +
          '">' +
          action +
          '</td>' +
          '</tr>'
        );
      })
      .join('');
    els.attentionMount.innerHTML =
      '<div class="attention-table-wrap"><table class="attention-table">' +
      '<caption class="sr-only">需要关注的异常</caption>' +
      '<thead><tr><th scope="col">需要关注</th><th scope="col">影响目标</th><th scope="col">发生时段</th><th scope="col">次数/测试</th><th scope="col">最近复测</th><th scope="col"><span class="sr-only">操作</span></th></tr></thead>' +
      '<tbody>' +
      rows +
      '</tbody></table></div>';
  }

  function render() {
    closeDrawer(true);
    state = Object.assign({ scrollY: state.scrollY || 0 }, data.normalizeState(state));
    agg = data.aggregate(state);
    syncControls();
    if (els.filterMeta) els.filterMeta.innerHTML = filterMetaHtml(agg.range);
    ui.bindReportLinks(state);

    const noData = agg.summary.noData;
    els.emptyState.hidden = !noData;
    els.verdict.hidden = noData;
    els.quality.hidden = noData;
    els.attention.hidden = noData;
    if (noData) {
      let message =
        '当前筛选：' +
        agg.range.label +
        '，' +
        nameOfMode(state.mode) +
        '，' +
        nameOfPlatform(state.platform) +
        '。';
      if (state.scenario === 'empty') {
        message += '示例场景设置为“无数据”。调整筛选条件，或查看示例异常场景。';
      } else {
        message += '该时段没有匹配的测试记录。调整时段、视频平台或测试模式后再查看。';
      }
      if (els.emptyMessage) els.emptyMessage.textContent = message;
      if (els.emptyReset) els.emptyReset.hidden = !filtersActive();
      return;
    }

    els.verdictLead.textContent = agg.summary.headline;
    if (els.verdictCompare) {
      els.verdictCompare.textContent = agg.summary.comparison;
      els.verdictCompare.hidden = !agg.summary.comparison;
    }
    if (els.verdictSeparate) {
      els.verdictSeparate.textContent = agg.summary.separate.join(' ');
    }

    ui.timeline.render(els.timelineMount, agg, {
      variant: 'overview',
      interactive: true,
      metricMode: 'both',
      onSelect: (type, index, cell) => openDrawer(type, index, cell)
    });
    renderAttention();
  }

  function binSecondaryLine(type, s, modeLabel) {
    const sec = s.secondary;
    const label = data.TYPES[type].secondaryLabel;
    if (!sec || !sec.observed) {
      if (type === 'video') {
        return (
          '<p><span class="tl-mode">' +
          ui.esc(modeLabel) +
          '</span> 首帧耗时：未观测；卡顿占比：未观测</p>'
        );
      }
      return '<p><span class="tl-mode">' + ui.esc(modeLabel) + '</span> ' + ui.esc(label) + '：未观测</p>';
    }
    if (type === 'video') {
      const first =
        sec.firstFrameN > 0
          ? '首帧耗时 P50 <b>' +
            fmt.seconds(sec.firstFrameP50) +
            '</b>，P95 <b>' +
            fmt.seconds(sec.firstFrameP95) +
            '</b>（n=' +
            sec.firstFrameN +
            '）'
          : '首帧耗时：未观测';
      const stall = sec.observed
        ? '卡顿占比 <b>' +
          fmt.percent(sec.ratio) +
          '</b>（缓冲 ' +
          fmt.seconds(sec.numerator, 0) +
          ' ÷ 有效播放 ' +
          fmt.seconds(sec.denominator, 0) +
          '，n=' +
          sec.n +
          '）'
        : '卡顿占比：未观测';
      return (
        '<p><span class="tl-mode">' +
        ui.esc(modeLabel) +
        '</span> ' +
        first +
        '；' +
        stall +
        '</p>'
      );
    }
    let valueText;
    if (type === 'website') valueText = 'P50 <b>' + fmt.seconds(sec.p50) + '</b>，P95 <b>' + fmt.seconds(sec.p95) + '</b>';
    else if (type === 'ping') valueText = 'P50 <b>' + fmt.ms(sec.p50) + '</b>，P95 <b>' + fmt.ms(sec.p95) + '</b>';
    else valueText = 'P50 <b>' + fmt.mbps(sec.p50) + '</b>，P95 <b>' + fmt.mbps(sec.p95) + '</b>';
    return (
      '<p><span class="tl-mode">' +
      ui.esc(modeLabel) +
      '</span> ' +
      ui.esc(label) +
      ' ' +
      valueText +
      '（n=' +
      sec.n +
      '）</p>'
    );
  }

  function drawerFacts(counts) {
    const items = [
      ['测试次数', counts.tests],
      ['成功', counts.success],
      ['失败', counts.failed],
      ['访问受限', counts.blocked],
      ['采集失败', counts.collectionFailed],
      ['未决', counts.inconclusive]
    ];
    if (counts.cancelled > 0) items.push(['已取消', counts.cancelled]);
    return items
      .map(
        (pair) =>
          '<div class="kv"><span class="kv-name">' +
          pair[0] +
          '</span><span class="kv-value">' +
          pair[1] +
          '<small>次</small></span></div>'
      )
      .join('');
  }

  function drawerModeRows(bin) {
    const rows = bin.byMode
      .map((m) => {
        const rate = m.rate == null ? '—' : fmt.percent(m.rate);
        const other = '访问受限 ' + m.blocked + '，采集失败 ' + m.collectionFailed;
        return (
          '<tr><th scope="row">' +
          data.MODE_LABEL[m.mode] +
          '模式</th><td class="num">' +
          m.success +
          '/' +
          m.valid +
          '</td><td class="num">' +
          rate +
          '</td><td>' +
          other +
          '</td></tr>'
        );
      })
      .join('');
    return (
      '<table class="drawer-table"><caption class="sr-only">按测试模式拆分</caption>' +
      '<thead><tr><th scope="col">模式</th><th scope="col">成功/可判定</th><th scope="col">成功率</th><th scope="col">其他结果</th></tr></thead><tbody>' +
      rows +
      '</tbody></table>'
    );
  }

  function drawerIssueHtml(issue) {
    const timeText =
      issue.times
        .slice(0, 2)
        .map((ts) => fmt.time(ts))
        .join('、') + (issue.count > 2 ? ' 等 ' + issue.count + ' 次' : '');
    const modes = issue.modes.map((m) => data.MODE_LABEL[m] + '模式').join('、');
    const detail =
      issue.type === 'video'
        ? '<a class="btn btn--secondary btn--xs" href="video-incident.html?target=' +
          ui.esc(issue.target) +
          '" data-open-incident="' +
          ui.esc(issue.target) +
          '">查看视频详情</a>'
        : '';
    return (
      '<div class="drawer-issue"><span class="issue-time">' +
      ui.esc(timeText) +
      '</span>' +
      ui.tag(ui.causeKind(issue.outcome), issue.causeLabel) +
      '<strong>' +
      ui.esc(issue.targetLabel) +
      '</strong><span>' +
      ui.esc(modes) +
      '</span><p>原因：' +
      ui.esc(issue.reasonLabel) +
      '，出现 ' +
      issue.count +
      ' 次。</p>' +
      detail +
      '</div>'
    );
  }

  function drawerContent(type, bin) {
    const lane = agg.lanes[type];
    const rangeText = data.binRangeLabel(bin, agg.range);
    const title = lane.label + '，' + rangeText;
    let body = '';
    if (bin.state === 'untested') {
      let text = '该业务在这个时段没有安排测试。时间轴在该位置留白，不连接相邻时段。';
      let action = '';
      if (filtersActive() || state.scenario === 'empty') {
        text =
          '当前筛选下没有' +
          lane.label +
          '记录。' +
          (state.scenario === 'empty' ? '示例场景为无数据。' : '调整筛选后再查看。');
        action =
          '<button class="btn btn--secondary btn--sm" type="button" data-reset-filters>清除筛选</button>';
      }
      body =
        '<div class="drawer-empty"><h3>未测试</h3><p>' +
        ui.esc(text) +
        '</p>' +
        action +
        '</div>';
    } else {
      const c = bin.counts;
      const statusText =
        bin.rate == null
          ? '本时段无可判定观测'
          : '成功率 ' + fmt.percent(bin.rate) + '（成功 ' + c.success + ' / 可判定 ' + bin.valid + '）';
      body +=
        '<div class="drawer-status">' +
        ui.tag(ui.stateKind(bin.state), data.stateLabel(bin.state)) +
        '<p>' +
        ui.esc(statusText) +
        '</p></div>' +
        '<dl class="drawer-facts">' +
        drawerFacts(c) +
        '</dl>' +
        '<section class="drawer-section"><h3>按模式</h3>' +
        drawerModeRows(bin) +
        '</section>' +
        '<section class="drawer-section"><h3>指标与样本</h3><div class="drawer-metric-lines">' +
        bin.byMode
          .map((m) => binSecondaryLine(type, m, data.MODE_LABEL[m.mode] + '模式'))
          .join('') +
        '</div></section>' +
        '<section class="drawer-section"><h3>未成功记录</h3>' +
        (bin.issues.length
          ? '<div class="drawer-issue-list">' + bin.issues.map(drawerIssueHtml).join('') + '</div>'
          : '<p class="drawer-metric-lines">本时段未记录失败、访问受限或采集失败。</p>') +
        '</section>' +
        '<p class="drawer-foot-note">成功率 = 成功 ÷ 可判定观测（成功 + 明确失败）；访问受限、采集失败、未采集和未决不参与分母。页面中的数字来自示例快照。</p>';
    }
    return { title, body };
  }

  function closeDrawer(silent) {
    if (!els.drawer || els.drawer.hidden) return;
    els.drawer.hidden = true;
    els.drawerScrim.hidden = true;
    document.body.style.overflow = '';
    if (drawerSelectedCell) drawerSelectedCell.classList.remove('is-selected');
    drawerSelectedCell = null;
    if (drawerKeyHandler) {
      document.removeEventListener('keydown', drawerKeyHandler, true);
      drawerKeyHandler = null;
    }
    const trigger = drawerTrigger;
    drawerTrigger = null;
    if (!silent && trigger && trigger.isConnected && typeof trigger.focus === 'function') trigger.focus();
  }

  function openDrawer(type, index, trigger) {
    if (!agg) return;
    const lane = agg.lanes[type];
    const bin = lane && lane.bins[index];
    if (!bin) return;
    closeDrawer(true);
    const content = drawerContent(type, bin);
    els.drawerTitle.textContent = content.title;
    els.drawerBody.innerHTML = content.body;
    els.drawerScrim.hidden = false;
    els.drawer.hidden = false;
    document.body.style.overflow = 'hidden';
    drawerTrigger = trigger || null;
    drawerSelectedCell = els.timelineMount.querySelector(
      '.tl-cell[data-lane="' + type + '"][data-bin="' + index + '"]'
    );
    if (drawerSelectedCell) drawerSelectedCell.classList.add('is-selected');
    drawerKeyHandler = (event) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        closeDrawer(false);
        return;
      }
      if (event.key !== 'Tab') return;
      const focusables = els.drawer.querySelectorAll(
        'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])'
      );
      if (!focusables.length) return;
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener('keydown', drawerKeyHandler, true);
    requestAnimationFrame(() => {
      if (els.drawerClose) els.drawerClose.focus();
    });
  }

  function openIncident(target) {
    saveCurrent();
    window.location.href = 'video-incident.html?target=' + encodeURIComponent(target);
  }

  function onRangeChange() {
    const value = els.range.value;
    if (value === 'custom') {
      customOpen = true;
      if (!Number.isFinite(customDraft.start) || !Number.isFinite(customDraft.end)) {
        customDraft.end = data.SNAPSHOT_END;
        customDraft.start = data.SNAPSHOT_END - 24 * 3600 * 1000;
      }
      showCustomPanel(true);
      if (els.customError) els.customError.textContent = '';
      els.range.value = 'custom';
      return;
    }
    customOpen = false;
    state.range = value;
    state.customStart = null;
    state.customEnd = null;
    saveCurrent();
    render();
  }

  function applyCustom() {
    const check = validateCustom();
    if (check.error) {
      els.customError.textContent = check.error;
      return;
    }
    els.customError.textContent = '';
    state.range = 'custom';
    state.customStart = check.start;
    state.customEnd = check.end;
    customDraft.start = check.start;
    customDraft.end = check.end;
    customOpen = true;
    saveCurrent();
    render();
  }

  function cancelCustom() {
    if (state.range === 'custom') {
      customDraft.start = state.customStart;
      customDraft.end = state.customEnd;
      showCustomPanel(true);
      els.customError.textContent = '';
      return;
    }
    customOpen = false;
    showCustomPanel(false);
    els.range.value = state.range;
    els.customError.textContent = '';
  }

  els.range.addEventListener('change', onRangeChange);
  els.platform.addEventListener('change', () => {
    if (customOpen && state.range !== 'custom') {
      customOpen = false;
      showCustomPanel(false);
    }
    state.platform = els.platform.value;
    saveCurrent();
    render();
  });
  els.mode.addEventListener('change', () => {
    if (customOpen && state.range !== 'custom') {
      customOpen = false;
      showCustomPanel(false);
    }
    state.mode = els.mode.value;
    saveCurrent();
    render();
  });
  els.scenario.addEventListener('change', () => {
    if (customOpen && state.range !== 'custom') {
      customOpen = false;
      showCustomPanel(false);
    }
    state.scenario = els.scenario.value;
    saveCurrent();
    render();
  });
  els.applyCustom.addEventListener('click', applyCustom);
  els.cancelCustom.addEventListener('click', cancelCustom);
  els.customStart.addEventListener('input', () => {
    els.customError.textContent = '';
  });
  els.customEnd.addEventListener('input', () => {
    els.customError.textContent = '';
  });
  els.emptyReset.addEventListener('click', resetFilters);
  els.emptyExample.addEventListener('click', () => {
    state.scenario = 'incident';
    state.range = '24h';
    state.platform = 'all';
    state.mode = 'all';
    state.customStart = null;
    state.customEnd = null;
    customOpen = false;
    saveCurrent();
    render();
  });
  els.drawerScrim.addEventListener('click', () => closeDrawer(false));
  els.drawerClose.addEventListener('click', () => closeDrawer(false));

  document.addEventListener('click', (event) => {
    const reset = event.target.closest('[data-reset-filters]');
    if (reset) {
      event.preventDefault();
      if (!els.drawer.hidden) closeDrawer(true);
      resetFilters();
      return;
    }
    const incidentLink = event.target.closest('[data-open-incident]');
    if (incidentLink) {
      if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      if (incidentLink.tagName === 'A') {
        saveCurrent();
        return;
      }
      event.preventDefault();
      const target = incidentLink.getAttribute('data-open-incident');
      closeDrawer(true);
      openIncident(target);
      return;
    }
    const binTrigger = event.target.closest('[data-open-bin]');
    if (binTrigger) {
      event.preventDefault();
      const parts = binTrigger.getAttribute('data-open-bin').split(':');
      closeDrawer(true);
      openDrawer(parts[0], Number(parts[1]), binTrigger);
      return;
    }
    const report = event.target.closest('a[data-report-link]');
    if (report) {
      saveCurrent();
    }
  });

  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && !els.drawer.hidden) closeDrawer(false);
  });

  render();
  if (initialScroll > 0) {
    requestAnimationFrame(() => window.scrollTo(0, initialScroll));
  }
})();
