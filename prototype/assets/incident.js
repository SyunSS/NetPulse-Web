(function () {
  'use strict';
  const NP = window.NP;
  if (!NP || !NP.ui || !NP.videoCases) return;
  const data = NP.data;
  const ui = NP.ui;
  const $ = (id) => document.getElementById(id);
  const params = new URLSearchParams(location.search);
  let current = NP.videoCases.find((item) => item.id === params.get('target')) || NP.videoCases[0];
  let activeEvent = null;
  const eventStates = {
    wait: ['neutral', '等待'],
    play: ['ok', '有效播放'],
    stall: ['warn', '再缓冲'],
    blocked: ['blocked', '访问受限'],
    missing: ['collect', '未取得'],
    fail: ['fail', '播放失败']
  };

  ui.shell.mount({ active: 'detail' });

  function tag(cause, label) {
    return ui.tag(ui.causeKind(cause), label);
  }

  function renderTabs() {
    $('targetTabs').innerHTML = NP.videoCases.map((item) => {
      const selected = item.id === current.id;
      return '<a class="target-tab' + (selected ? ' is-active' : '') + '" href="?target=' + encodeURIComponent(item.id) +
        '"' + (selected ? ' aria-current="true"' : '') + '>' + ui.esc(item.platform) +
        tag(item.cause, item.causeLabel) + '</a>';
    }).join('');
  }

  function renderHead() {
    const panel = $('incidentPanel');
    panel.dataset.cause = current.cause;
    $('incidentTitle').textContent = current.title;
    $('incidentMeta').innerHTML =
      '<span>' + ui.esc(current.platform) + '</span><span>' + ui.esc(current.modeLabel) + '</span><span>' +
      ui.esc(current.startedAt) + '</span>';
    $('incidentStatus').innerHTML = tag(current.cause, current.causeLabel);
    $('incidentVerdict').textContent = current.verdict;
    $('keyFigures').innerHTML = current.keyFigures.map((item) =>
      '<div class="key-figure"><span class="key-name">' + ui.esc(item.label) + '</span><strong class="key-value' +
      (item.value && String(item.value).length > 5 ? ' is-text' : '') + '">' + ui.esc(item.value) +
      (item.unit ? '<span class="key-unit">' + ui.esc(item.unit) + '</span>' : '') +
      '</strong><span class="key-note">' + ui.esc(item.note) + '</span></div>'
    ).join('');
    $('retests').innerHTML = current.retests.map((item) =>
      '<span class="retest-item"><span class="retest-time">' + ui.esc(item.time) + '</span>' +
      ui.esc(item.text) + tag(item.outcome === '正常' ? 'normal' : current.cause, item.outcome) + '</span>'
    ).join('');
    $('observations').innerHTML = current.observations.map((item) =>
      '<span class="obs-item"><span>' + ui.esc(item.label) + '</span><strong>' + ui.esc(item.value) + '</strong></span>'
    ).join('');
  }

  function renderTimeline() {
    const markers = current.events.map((event) => {
      const percent = Math.max(0, Math.min(100, event.at / current.totalMs * 100));
      const edge = percent < 6 ? ' start' : percent > 94 ? ' end' : '';
      return '<button class="vt-marker" type="button" style="left:' + percent + '%" data-event="' + ui.esc(event.id) +
        '" data-state="' + ui.esc(event.state) + '" data-edge="' + edge.trim() + '" aria-label="' +
        ui.esc(data.fmt.ms(event.at) + '，' + event.label) + '"><span class="vt-marker-label">' +
        ui.esc(event.label) + '</span><span class="vt-marker-dot"></span></button>';
    }).join('');
    const segments = current.phases.map((phase) => {
      const width = (phase.end - phase.start) / current.totalMs * 100;
      return '<span class="vt-seg vt-seg--' + ui.esc(phase.kind) + '" style="width:' + width + '%" title="' +
        ui.esc(phase.label) + '">' + ui.esc(phase.label) + '</span>';
    }).join('');
    $('videoTimeline').innerHTML =
      '<div class="vt-scroll"><div class="vt-canvas">' +
      '<div class="vt-markers">' + markers + '</div>' +
      '<div class="vt-track" role="img" aria-label="播放阶段时间线">' + segments + '</div>' +
      '<div class="vt-scale"><span>0 秒</span><span>' + (current.totalMs / 1000).toFixed(2) + ' 秒</span></div>' +
      '</div></div><div class="vt-legend">' + current.legend.map((kind) =>
        '<span class="vt-legend-item" data-kind="' + kind + '"><span class="vt-legend-swatch"></span>' +
        ui.esc(({ wait: '等待', play: '有效播放', stall: '再缓冲', blocked: '访问受限', missing: '未取得', fail: '播放失败' })[kind]) +
        '</span>').join('') + '</div>';
    $('videoTimeline').querySelectorAll('[data-event]').forEach((button) => {
      button.addEventListener('click', () => openEvent(button.dataset.event, true));
    });
  }

  function renderEvents() {
    $('eventList').innerHTML = current.events.map((event) => {
      const selected = event.id === activeEvent;
      return '<div class="event-item"><button class="event-head" type="button" aria-expanded="' + selected +
        '" data-toggle-event="' + ui.esc(event.id) + '"><span class="event-time">' +
        (event.at / 1000).toFixed(2) + ' 秒</span><span class="event-name">' + ui.esc(event.label) +
        '</span>' + ui.tag(eventStates[event.state][0], eventStates[event.state][1]) + '<span class="event-chevron">' + ui.icon.chevron + '</span></button>' +
        '<div class="event-body" ' + (selected ? '' : 'hidden') + '>' + evidenceHtml(event) + '</div></div>';
    }).join('');
    $('eventList').querySelectorAll('[data-toggle-event]').forEach((button) => {
      button.addEventListener('click', () => openEvent(button.dataset.toggleEvent, !button.getAttribute('aria-expanded').includes('true')));
    });
  }

  function evidenceHtml(event) {
    const samples = event.samples.map((item) =>
      '<tr><td>' + ui.esc(item.name) + '</td><td class="num">' + ui.esc(item.value) + ' ' + ui.esc(item.unit) +
      '</td><td>' + ui.esc(item.source) + '</td><td>' + ui.esc(item.precision) + '</td><td>' + ui.esc(item.version) + '</td></tr>'
    ).join('');
    const requests = event.requests.map((item) =>
      '<tr><td>' + ui.esc(item.id) + '</td><td>' + ui.esc(item.name) + '</td><td class="num">' + ui.esc(item.status) +
      '</td><td class="num">' + ui.esc(item.size) + '</td><td class="num">' + ui.esc(item.time) + '</td><td>' +
      ui.esc(item.type) + '</td></tr>'
    ).join('');
    const logs = event.logs.map((item) =>
      '<div class="log-line"><span class="mono">' + ui.esc(item.t) + '</span> ' + ui.esc(item.text) + '</div>'
    ).join('');
    return '<p class="event-note">' + ui.esc(event.note) + '</p>' +
      '<div class="evidence-grid"><div class="evidence-main">' +
      '<section class="evidence-block"><h4>指标与来源</h4><div class="table-scroll"><table class="dt"><thead><tr><th>指标</th><th>值</th><th>来源</th><th>精度</th><th>定义版本</th></tr></thead><tbody>' + samples + '</tbody></table></div></section>' +
      '<section class="evidence-block"><h4>相关请求</h4><div class="table-scroll"><table class="dt"><thead><tr><th>编号</th><th>请求</th><th>状态</th><th>大小</th><th>耗时</th><th>类型</th></tr></thead><tbody>' + requests + '</tbody></table></div></section>' +
      '</div><aside class="evidence-side"><section class="evidence-block"><h4>现场画面</h4><figure class="evidence-shot" data-kind="' + ui.esc(event.screenshot.kind) + '"><figcaption>' + ui.esc(event.screenshot.caption) + '</figcaption></figure></section>' +
      '<section class="evidence-block"><h4>执行日志</h4><div class="log-lines">' + logs + '</div></section></aside></div>';
  }

  function openEvent(id, expanded) {
    activeEvent = expanded ? id : null;
    renderEvents();
    $('videoTimeline').querySelectorAll('[data-event]').forEach((button) => {
      button.setAttribute('aria-current', button.dataset.event === activeEvent ? 'true' : 'false');
    });
    if (activeEvent) {
      const target = $('eventList').querySelector('[data-toggle-event="' + CSS.escape(activeEvent) + '"]');
      if (target) target.scrollIntoView({ block: 'nearest' });
    }
  }

  function render() {
    renderTabs();
    renderHead();
    renderTimeline();
    activeEvent = current.defaultEventId || (current.events[0] && current.events[0].id);
    renderEvents();
    $('videoTimeline').querySelectorAll('[data-event]').forEach((button) => {
      button.setAttribute('aria-current', button.dataset.event === activeEvent ? 'true' : 'false');
    });
  }

  render();
})();
