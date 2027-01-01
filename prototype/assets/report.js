(function () {
  'use strict';
  const NP = window.NP;
  if (!NP || !NP.data || !NP.ui) return;
  const data = NP.data;
  const ui = NP.ui;
  const state = NP.state.fromReportQuery();
  const agg = data.aggregate(state);
  const $ = (id) => document.getElementById(id);

  if (agg.summary.noData) {
    $('reportSlide').innerHTML =
      '<div class="slide-empty"><p class="slide-brand">NetPulse 网络质量监测</p>' +
      '<h2>所选时段没有测试记录</h2>' +
      '<p>没有测试的时段不能判为质量正常。请返回质量概览，扩大时段或清除筛选后重新生成汇报。</p>' +
      '<a class="btn btn--primary" href="index.html">返回质量概览调整时段</a></div>';
    $('fullscreenBtn').disabled = true;
    $('printBtn').disabled = true;
    ui.syncTheme();
    return;
  }

  function tagClass(outcome) {
    return { failed: 'fail', blocked: 'blocked', collection_failed: 'collect', success: 'ok' }[outcome] || 'neutral';
  }

  function renderIncidents() {
    if (!agg.incidents.length) {
      $('reportIncidents').innerHTML = '<p class="rep-empty">所选时段未记录播放失败、访问受限或采集失败。</p>';
      return;
    }
    $('reportIncidents').innerHTML = agg.incidents.map((item) => {
      const retest = item.retest
        ? '<p class="rep-incident-retest">最近复测：' + ui.esc(item.retest.time || '') + '，' + ui.esc(item.retest.phrase || '') + '</p>'
        : '';
      return (
        '<article class="rep-incident">' +
        '<div class="rep-incident-top"><strong>' + ui.esc(item.targetName) + '</strong>' +
        ui.tag(item.cause === 'failed' ? 'fail' : item.cause, item.causeLabel) +
        '<span class="rep-type">' + ui.esc(item.impact) + '</span></div>' +
        '<p class="rep-incident-meta">' + ui.esc(item.periodText) + '；' + ui.esc(item.causeLabel) + ' ' +
        item.causeCount + ' 次，测试 ' + item.tests + ' 次，可判定 ' + item.valid + ' 次。</p>' +
        retest +
        '</article>'
      );
    }).join('');
  }

  $('slideWindow').textContent = agg.range.label + '，' + agg.range.short;
  const platform = data.PLATFORMS.find((item) => item.id === state.platform);
  $('slideFilters').textContent =
    (agg.modeFilter === 'all' ? '快速与完整模式分列' : (agg.modeFilter === 'quick' ? '快速模式' : '完整模式')) +
    '，' + (platform ? platform.label : '全部视频平台');
  $('slideSnapshot').textContent = '示例快照：2026-01-01 14:00（北京时间）';
  $('reportHeadline').textContent = agg.summary.headline;
  $('reportSub').innerHTML = '<p>' + ui.esc(agg.summary.comparison) + '</p><p>' + ui.esc(agg.summary.separate) + '</p>';
  $('slideCoverage').textContent = '本时段记录 ' + agg.totals.attempts + ' 次，含复测 ' + agg.totals.retests + ' 次';

  ui.timeline.render($('reportTimeline'), agg, {
    variant: 'report',
    interactive: false,
    metricMode: 'primary'
  });
  renderIncidents();

  $('fullscreenBtn').addEventListener('click', async function () {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await $('reportSlide').requestFullscreen();
    } catch (_) {
      document.body.classList.toggle('is-fullscreen');
      $('fullscreenBtn').textContent = document.body.classList.contains('is-fullscreen') ? '退出全屏' : '全屏查看';
    }
  });
  document.addEventListener('fullscreenchange', function () {
    document.body.classList.toggle('is-fullscreen', Boolean(document.fullscreenElement));
    $('fullscreenBtn').textContent = document.fullscreenElement ? '退出全屏' : '全屏查看';
  });
  $('printBtn').addEventListener('click', () => window.print());
  ui.syncTheme();
})();
