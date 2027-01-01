(function () {
  'use strict';

  const NP = (window.NP = window.NP || {});

  function sample(name, value, unit, source, precision, version) {
    return { name, value, unit, source, precision, version: version || '2026.01' };
  }

  function request(id, name, status, size, time, type) {
    return { id, name, status, size, time, type };
  }

  function log(t, text) {
    return { t, text };
  }

  NP.videoCases = [
    {
      id: 'bilibili',
      platform: '哔哩哔哩',
      title: '示例番剧 第 3 集（4K）',
      cause: 'failed',
      causeLabel: '播放失败',
      modeLabel: '完整模式，提前结束',
      windowLabel: '计划观测 60 秒，12.32 秒时失败中止',
      startedAt: '2026-01-01 10:12:36',
      totalMs: 12320,
      verdict:
        '播放器完成加载后，12.32 秒时仍未取得正片首帧，随后媒体错误中止。本次判定为播放失败，起播未完成。',
      keyFigures: [
        { label: '首帧耗时', value: '未取得', unit: '', note: '播放失败' },
        { label: '等待首帧', value: '10.90', unit: '秒', note: '播放器就绪后' },
        { label: '观测时长', value: '12.32', unit: '秒', note: '提前结束' },
        { label: '媒体请求', value: '18', unit: '个', note: '按请求编号去重' }
      ],
      retests: [
        { time: '10:12', text: '本次测试', outcome: '播放失败' },
        { time: '13:52', text: '最近复测', outcome: '仍失败' }
      ],
      observations: [
        { label: '清单声明码率', value: '8.0 Mbps' },
        { label: '实测流量', value: '6.4 MB' },
        { label: '分片重试', value: '2 次' },
        { label: '解析首帧', value: '未取得' }
      ],
      phases: [
        { kind: 'wait', label: '页面与播放器准备', start: 0, end: 1420 },
        { kind: 'wait', label: '等待首帧', start: 1420, end: 12320 }
      ],
      legend: ['wait', 'play', 'stall', 'blocked', 'missing', 'fail'],
      defaultEventId: 'fail',
      events: [
        {
          id: 'nav',
          at: 0,
          label: '导航开始',
          state: 'wait',
          note: '页面导航开始，后续请求与播放器事件都归入本次尝试。',
          samples: [sample('导航开始', '0.00', '秒', '任务执行记录', '1 毫秒')],
          requests: [request('req-01', 'page.html（已脱敏）', 200, '38 KB', '186 ms', '文档')],
          screenshot: { kind: 'none', caption: '导航阶段不保存画面。' },
          logs: [
            log('10:12:36.000', '开始导航，目标：示例番剧 第 3 集'),
            log('10:12:36.186', '文档响应完成，状态 200')
          ]
        },
        {
          id: 'player',
          at: 1420,
          label: '播放器就绪',
          state: 'wait',
          note: '页面适配器识别到正片播放器并确认状态，之后开始等待首帧。',
          samples: [
            sample('播放器就绪', '1.42', '秒', '播放器状态（页面适配器）', '10 毫秒'),
            sample('目标播放器', '1', '个', '播放器匹配结果', '计数')
          ],
          requests: [
            request('req-04', 'player.js（已脱敏）', 200, '212 KB', '96 ms', '脚本'),
            request('req-05', 'manifest.m3u8（已脱敏）', 200, '3 KB', '184 ms', '清单')
          ],
          screenshot: { kind: 'frame', caption: '播放器加载完成时的画面（示例截图）。' },
          logs: [
            log('10:12:37.420', '播放器实例已识别，正片来源与广告、预览分离'),
            log('10:12:37.428', '开始监听 requestVideoFrameCallback 与 error 事件')
          ]
        },
        {
          id: 'retry',
          at: 7760,
          label: '分片请求重试',
          state: 'wait',
          note: '媒体分片请求超时后触发重试；首帧尚未呈现，媒体时间为 0。',
          samples: [
            sample('分片请求重试', '7.76', '秒', 'CDP Network.loadingFailed', '10 毫秒'),
            sample('首帧仍未呈现', '是', '', 'requestVideoFrameCallback 未回调', '状态')
          ],
          requests: [
            request('req-11', 'segment-004.ts（已脱敏）', 504, '0 B', '3000 ms', '媒体分片'),
            request('req-13', 'segment-004.ts 重试（已脱敏）', 206, '1.24 MB', '412 ms', '媒体分片')
          ],
          screenshot: { kind: 'frame', caption: '等待首帧时的播放器画面（示例截图）。' },
          logs: [
            log('10:12:43.760', 'segment-004.ts 请求超时，进入第 1 次重试'),
            log('10:12:43.772', '首帧仍未呈现，媒体时间 0.000 秒')
          ]
        },
        {
          id: 'fail',
          at: 12320,
          label: '播放失败',
          state: 'fail',
          note: '首帧未出现且播放器报告媒体错误。失败由播放器 error 事件与首帧证据缺失共同确认。',
          samples: [
            sample('首帧耗时', '未取得', '', 'requestVideoFrameCallback 未回调', '10 毫秒'),
            sample('媒体错误', '12.32', '秒', 'HTMLMediaElement error', '10 毫秒'),
            sample('起播结果', '失败', '', '播放器状态', '状态')
          ],
          requests: [
            request('req-16', 'segment-005.ts（已脱敏）', 206, '1.18 MB', '468 ms', '媒体分片'),
            request('req-18', 'segment-006.ts（已脱敏）', 502, '0 B', '512 ms', '媒体分片')
          ],
          screenshot: { kind: 'error', caption: '失败时的播放器画面，显示播放错误（示例截图）。' },
          logs: [
            log('10:12:48.312', 'segment-006.ts 返回 502，媒体错误计数增加'),
            log('10:12:48.320', 'error 事件，code=3；首帧仍为 0，判定播放失败')
          ]
        }
      ]
    },
    {
      id: 'tencent',
      platform: '腾讯视频',
      title: '示例纪录片 第 2 集（1080P）',
      cause: 'blocked',
      causeLabel: '访问受限',
      modeLabel: '完整模式，未进入播放',
      windowLabel: '观测窗口 15 秒，结束时仍无播放条件',
      startedAt: '2026-01-01 13:55:04',
      totalMs: 15000,
      verdict:
        '播放器完成加载，2.36 秒时页面提示该内容在当前地区不可用；15.00 秒观测窗口结束时未进入播放。本次记录为访问受限，未计入起播失败。',
      keyFigures: [
        { label: '首帧耗时', value: '未取得', unit: '', note: '访问受限' },
        { label: '有效播放', value: '未开始', unit: '', note: '未进入播放阶段' },
        { label: '观测时长', value: '15.00', unit: '秒', note: '窗口结束' },
        { label: '访问受限', value: '1', unit: '次', note: '单列' }
      ],
      retests: [
        { time: '13:55', text: '本次测试', outcome: '访问受限' },
        { time: '13:55', text: '最近复测', outcome: '仍受限' }
      ],
      observations: [
        { label: '媒体分片', value: '0 个' },
        { label: '页面资源', value: '12 个' },
        { label: '受限提示', value: '地区限制' },
        { label: '播放状态', value: '未开始' }
      ],
      phases: [
        { kind: 'wait', label: '页面与播放器准备', start: 0, end: 2360 },
        { kind: 'blocked', label: '访问受限，未进入播放', start: 2360, end: 15000 }
      ],
      legend: ['wait', 'play', 'stall', 'blocked', 'missing', 'fail'],
      defaultEventId: 'blocked',
      events: [
        {
          id: 'nav',
          at: 0,
          label: '导航开始',
          state: 'wait',
          note: '页面导航开始。',
          samples: [sample('导航开始', '0.00', '秒', '任务执行记录', '1 毫秒')],
          requests: [request('req-01', 'page.html（已脱敏）', 200, '42 KB', '204 ms', '文档')],
          screenshot: { kind: 'none', caption: '导航阶段不保存画面。' },
          logs: [
            log('13:55:04.000', '开始导航，目标：示例纪录片 第 2 集'),
            log('13:55:04.204', '文档响应完成，状态 200')
          ]
        },
        {
          id: 'player',
          at: 1320,
          label: '播放器就绪',
          state: 'wait',
          note: '播放器容器已加载，等待页面返回可播放信息。',
          samples: [
            sample('播放器就绪', '1.32', '秒', '播放器状态（页面适配器）', '10 毫秒')
          ],
          requests: [request('req-06', 'play-info（已脱敏）', 403, '0.4 KB', '148 ms', '接口')],
          screenshot: { kind: 'frame', caption: '播放器加载完成时的画面（示例截图）。' },
          logs: [
            log('13:55:05.320', '播放器实例已识别'),
            log('13:55:05.468', 'play-info 返回 403，页面出现地区限制提示')
          ]
        },
        {
          id: 'blocked',
          at: 2360,
          label: '检测到访问限制',
          state: 'blocked',
          note: '页面出现地区限制提示，媒体分片请求为 0。受限由页面提示与未取得可播放媒体共同确认，本次不推断为网络故障。',
          samples: [
            sample('访问受限检测', '2.36', '秒', '播放器提示文本与状态（页面适配器）', '10 毫秒'),
            sample('受限原因', '地区限制', '', '页面提示文本', '分类')
          ],
          requests: [
            request('req-06', 'play-info（已脱敏）', 403, '0.4 KB', '148 ms', '接口'),
            request('req-07', 'poster.jpg（已脱敏）', 200, '86 KB', '72 ms', '图片')
          ],
          screenshot: { kind: 'block', caption: '页面显示“该内容在当前地区不可用”（示例截图）。' },
          logs: [
            log('13:55:06.360', 'DOM 检测到提示文本：该内容在当前地区不可用'),
            log('13:55:06.364', '未发现可播放媒体；记录访问受限，不进入起播判定')
          ]
        },
        {
          id: 'window',
          at: 15000,
          label: '观测窗口结束',
          state: 'wait',
          note: '观测窗口结束时仍无播放条件。本次记录保持访问受限，不进入起播成功率分母。',
          samples: [
            sample('观测时长', '15.00', '秒', '任务执行记录', '1 毫秒'),
            sample('播放状态', '未开始', '', '播放器状态', '状态')
          ],
          requests: [],
          screenshot: { kind: 'block', caption: '窗口结束时的页面提示（示例截图）。' },
          logs: [log('13:55:19.000', '采集窗口结束，保持访问受限记录')]
        }
      ]
    },
    {
      id: 'youku',
      platform: '优酷',
      title: '示例综艺 第 8 期（1080P）',
      cause: 'collection_failed',
      causeLabel: '采集失败',
      modeLabel: '快速模式，首帧确认后返回',
      windowLabel: '观测窗口 15 秒，首帧数据未取得',
      startedAt: '2026-01-01 09:00:42',
      totalMs: 15000,
      verdict:
        '播放器已就绪，采集在 15.00 秒内未取得首帧呈现证据（求值连续超时）。本次记录为采集失败，未参与起播成功率计算。',
      keyFigures: [
        { label: '首帧耗时', value: '未采集', unit: '', note: '采集失败' },
        { label: '等待首帧', value: '12.80', unit: '秒', note: '采集窗口内' },
        { label: '观测时长', value: '15.00', unit: '秒', note: '采集超时' },
        { label: '采集失败', value: '1', unit: '次', note: '单列' }
      ],
      retests: [
        { time: '09:00', text: '本次测试', outcome: '采集失败' },
        { time: '09:58', text: '最近复测', outcome: '已恢复（首帧 2.10 秒）' }
      ],
      observations: [
        { label: '首帧证据', value: '未取得' },
        { label: '媒体分片', value: '4 个' },
        { label: '求值重试', value: '3 次' },
        { label: '播放器状态', value: '已就绪' }
      ],
      phases: [
        { kind: 'wait', label: '页面与播放器准备', start: 0, end: 2200 },
        { kind: 'missing', label: '等待首帧，采集超时', start: 2200, end: 15000 }
      ],
      legend: ['wait', 'play', 'stall', 'blocked', 'missing', 'fail'],
      defaultEventId: 'timeout',
      events: [
        {
          id: 'nav',
          at: 0,
          label: '导航开始',
          state: 'wait',
          note: '页面导航开始。',
          samples: [sample('导航开始', '0.00', '秒', '任务执行记录', '1 毫秒')],
          requests: [request('req-01', 'page.html（已脱敏）', 200, '51 KB', '220 ms', '文档')],
          screenshot: { kind: 'none', caption: '导航阶段不保存画面。' },
          logs: [
            log('09:00:42.000', '开始导航，目标：示例综艺 第 8 期'),
            log('09:00:42.220', '文档响应完成，状态 200')
          ]
        },
        {
          id: 'player',
          at: 2200,
          label: '播放器就绪',
          state: 'wait',
          note: '播放器实例已识别，开始等待首帧回调。',
          samples: [
            sample('播放器就绪', '2.20', '秒', '播放器状态（页面适配器）', '10 毫秒')
          ],
          requests: [
            request('req-05', 'player.js（已脱敏）', 200, '198 KB', '102 ms', '脚本'),
            request('req-06', 'manifest.m3u8（已脱敏）', 200, '2 KB', '160 ms', '清单')
          ],
          screenshot: { kind: 'frame', caption: '播放器就绪时的画面（示例截图）。' },
          logs: [
            log('09:00:44.200', '播放器实例已识别，开始轮询首帧状态'),
            log('09:00:44.205', '注册 requestVideoFrameCallback')
          ]
        },
        {
          id: 'timeout',
          at: 15000,
          label: '采集超时',
          state: 'missing',
          note: '首帧数据未取得，求值连续超时。本次记录为采集失败，不判定为播放失败，也不进入起播成功率分母。',
          samples: [
            sample('首帧耗时', '未采集', '', '首帧状态求值', '—'),
            sample('采集超时', '15.00', '秒', '任务执行记录', '1 毫秒'),
            sample('采集状态', '采集失败', '', '任务执行状态', '状态')
          ],
          requests: [
            request('req-12', 'segment-003.ts（已脱敏）', 206, '1.06 MB', '388 ms', '媒体分片'),
            request('req-16', 'segment-004.ts（已脱敏）', 206, '1.12 MB', '452 ms', '媒体分片')
          ],
          screenshot: { kind: 'timeout', caption: '未取得截图：首帧数据采集失败。' },
          logs: [
            log('09:00:53.000', '首帧状态求值超时，第 2 次重试'),
            log('09:00:57.000', '首帧状态求值超时，第 3 次重试'),
            log('09:00:57.000', '采集窗口结束，记录采集失败')
          ]
        }
      ]
    },
    {
      id: 'mango',
      platform: '芒果TV',
      title: '示例纪录片 第 5 集（1080P）',
      cause: 'normal',
      causeLabel: '正常',
      modeLabel: '完整模式，正常倍速',
      windowLabel: '观测窗口 60 秒，有效播放 60.00 秒',
      startedAt: '2026-01-01 12:10:18',
      totalMs: 62180,
      verdict:
        '正片首帧 2.18 秒呈现，60.00 秒有效播放内累计缓冲 0.28 秒，未发现播放失败。',
      keyFigures: [
        { label: '首帧耗时', value: '2.18', unit: '秒', note: '实际呈现帧' },
        { label: '累计缓冲', value: '0.28', unit: '秒', note: '1 次' },
        { label: '有效播放', value: '60.00', unit: '秒', note: '正常倍速' },
        { label: '卡顿占比', value: '0.5', unit: '%', note: '缓冲 ÷ 有效播放' }
      ],
      retests: [{ time: '12:10', text: '本次测试', outcome: '正常' }],
      observations: [
        { label: '媒体请求', value: '36 个' },
        { label: '清单声明码率', value: '6.0 Mbps' },
        { label: '实测平均码率', value: '5.7 Mbps' },
        { label: '丢帧', value: '2 / 1800' }
      ],
      phases: [
        { kind: 'wait', label: '页面与播放器准备', start: 0, end: 1260 },
        { kind: 'wait', label: '等待首帧', start: 1260, end: 2180 },
        { kind: 'play', label: '有效播放', start: 2180, end: 46840 },
        { kind: 'stall', label: '缓冲', start: 46840, end: 47120 },
        { kind: 'play', label: '有效播放', start: 47120, end: 62180 }
      ],
      legend: ['wait', 'play', 'stall', 'blocked', 'missing', 'fail'],
      defaultEventId: 'frame',
      events: [
        {
          id: 'nav',
          at: 0,
          label: '导航开始',
          state: 'wait',
          note: '页面导航开始。',
          samples: [sample('导航开始', '0.00', '秒', '任务执行记录', '1 毫秒')],
          requests: [request('req-01', 'page.html（已脱敏）', 200, '34 KB', '142 ms', '文档')],
          screenshot: { kind: 'none', caption: '导航阶段不保存画面。' },
          logs: [
            log('12:10:18.000', '开始导航，目标：示例纪录片 第 5 集'),
            log('12:10:18.142', '文档响应完成，状态 200')
          ]
        },
        {
          id: 'player',
          at: 1260,
          label: '播放器就绪',
          state: 'wait',
          note: '播放器实例已识别。',
          samples: [sample('播放器就绪', '1.26', '秒', '播放器状态（页面适配器）', '10 毫秒')],
          requests: [request('req-03', 'player.js（已脱敏）', 200, '186 KB', '88 ms', '脚本')],
          screenshot: { kind: 'frame', caption: '播放器就绪时的画面（示例截图）。' },
          logs: [log('12:10:19.260', '播放器实例已识别，正片与广告分离')]
        },
        {
          id: 'frame',
          at: 2180,
          label: '首帧呈现',
          state: 'play',
          note: '首帧以实际呈现帧回调与媒体时间推进确认，不使用 play() 调用时间。',
          samples: [
            sample('首帧耗时', '2.18', '秒', 'requestVideoFrameCallback', '10 毫秒'),
            sample('媒体时间', '0.042', '秒', 'HTTP Live Streaming 媒体进度', '10 毫秒')
          ],
          requests: [
            request('req-08', 'segment-001.ts（已脱敏）', 206, '1.02 MB', '286 ms', '媒体分片'),
            request('req-09', 'segment-002.ts（已脱敏）', 206, '1.08 MB', '268 ms', '媒体分片')
          ],
          screenshot: { kind: 'frame', caption: '首帧呈现时的播放器画面（示例截图）。' },
          logs: [
            log('12:10:20.180', 'requestVideoFrameCallback 回调，媒体时间 0.042 秒'),
            log('12:10:20.184', 'presentedFrames=1，记录首帧耗时 2.18 秒')
          ]
        },
        {
          id: 'buffer_start',
          at: 46840,
          label: '缓冲开始',
          state: 'stall',
          note: '播放中发生 1 次缓冲，媒体时间停止推进。',
          samples: [
            sample('首次缓冲开始', '46.84', '秒', 'HTMLMediaElement waiting', '10 毫秒'),
            sample('媒体时间', '44.66', '秒', '媒体进度', '10 毫秒')
          ],
          requests: [
            request('req-27', 'segment-031.ts（已脱敏）', 206, '1.16 MB', '615 ms', '媒体分片')
          ],
          screenshot: { kind: 'frame', caption: '缓冲开始时的播放器画面（示例截图）。' },
          logs: [
            log('12:11:04.840', 'waiting 事件；媒体时间停在 44.660 秒'),
            log('12:11:04.840', 'readyState=2，缓冲 0.0 秒')
          ]
        },
        {
          id: 'buffer_end',
          at: 47120,
          label: '缓冲结束',
          state: 'play',
          note: '缓冲恢复，0.28 秒后继续播放。',
          samples: [
            sample('缓冲结束', '47.12', '秒', 'HTMLMediaElement playing', '10 毫秒'),
            sample('本次缓冲', '0.28', '秒', 'waiting 至 playing', '10 毫秒')
          ],
          requests: [
            request('req-28', 'segment-032.ts（已脱敏）', 206, '1.04 MB', '132 ms', '媒体分片')
          ],
          screenshot: { kind: 'frame', caption: '恢复播放时的播放器画面（示例截图）。' },
          logs: [log('12:11:05.120', 'playing 事件；媒体时间继续推进')]
        },
        {
          id: 'end',
          at: 62180,
          label: '观测结束',
          state: 'play',
          note: '完成 60.00 秒有效播放。',
          samples: [
            sample('有效播放', '60.00', '秒', '媒体时间推进累计', '10 毫秒'),
            sample('卡顿占比', '0.47', '%', '缓冲 ÷ 有效播放', '0.1 个百分点')
          ],
          requests: [],
          screenshot: { kind: 'frame', caption: '观测结束时的播放器画面（示例截图）。' },
          logs: [log('12:11:20.180', '完成 60.00 秒有效播放，正常结束')]
        }
      ]
    }
  ];
})();
