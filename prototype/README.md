# NetPulse 界面样稿（第一批）

本目录包含 NetPulse 重构的第一批可交互界面样稿：质量概览、16:9 汇报视图、视频异常详情。页面为纯静态 HTML、CSS 和 JavaScript，无构建步骤、无第三方依赖，可直接用 Chrome 打开。

## 打开方式

直接打开 [index.html](index.html)，或从仓库根目录启动静态服务后访问：

```bash
python3 -m http.server 8080
# http://localhost:8080/prototype/index.html
```

三个入口：

| 文件 | 页面 |
|---|---|
| [index.html](index.html) | 质量概览 |
| [report.html](report.html) | 16:9 汇报视图 |
| [video-incident.html](video-incident.html) | 视频异常详情 |

主题偏好保存在 `localStorage` 的 `np.theme`，默认浅色；质量概览的筛选与滚动位置保存在 `sessionStorage`，从概览进入详情或汇报页后返回时恢复。

## 页面功能

### 质量概览

- 时段：过去 24 小时、近 7 天、自定义时段。自定义时段使用北京时间，范围为最近 7 天，至少 1 小时，输入错误在控件下方提示。
- 视频平台筛选只影响视频播放，网页、连通和下载保持全部目标；测试模式分为全部、快速、完整。
- 示例场景切换：异常与未测试、全部正常、无数据。
- 四类测试共用时间轴：每一列对应同一时段，竖条高度表示成功率；未测试时段留白。访问受限、采集失败、未决使用独立的形状标记。点击单元格打开时段样本抽屉；键盘方向键可以移动单元格焦点。
- 摘要包含影响目标、发生时段、样本数、前一个等长时段的对比和单列计数。
- 需要关注表列出失败、访问受限和采集失败；视频记录可进入视频异常详情，网页记录可打开对应时段抽屉。
- 响应式：1024 像素以下为抽屉导航；760 像素以下为移动端布局，指标摘要移到时间轴下方，表格按行展开。

### 16:9 汇报视图

- 桌面端按 16:9 画布排版，在 1440×900 视口下整页位于首屏内；窄屏改为纵向阅读版式。
- 提供全屏查看、打印或另存为 PDF、浅色与深色切换、返回质量概览。
- 与质量概览共用同一份示例状态和快照。幻灯片内不显示完整网址、账号信息和原始日志，也不放操作按钮。
- 打印样式为一页 16:9 尺寸，页面由浏览器打印对话框另存为 PDF 或打印。

### 视频异常详情

- 四个示例目标标签：哔哩哔哩播放失败、腾讯视频访问受限、优酷采集失败、芒果TV正常。
- 顶部显示结论、原因标签、关键数值、复测记录与观测项。
- 播放时间线展示页面准备、等待首帧、有效播放、缓冲、访问受限或未取得等阶段，并标出事件位置。
- 事件列表默认展开一个事件；点击时间线标记或事件标题可展开对应事件。展开后显示指标来源、精度、定义版本、相关请求、现场画面占位和执行日志。
- 访问受限与采集失败单独记录，不进入起播成功率分母，也不作为播放失败。
- 返回质量概览时保留概览筛选与滚动位置。

## 示例数据声明

- 页面中的数字、时间、请求、日志、播放器画面和异常记录来自界面评审用的示例快照，由 [assets/data.js](assets/data.js) 与 [assets/video-cases.js](assets/video-cases.js) 在浏览器本地生成或定义。固定示例快照时间为 2026-01-01 14:00（北京时间）。
- 页面没有连接真实采集程序，没有调用后端接口，也没有访问外部网络；示例场景“无数据”用于检查空状态。
- 口径：成功率 = 成功 ÷ 可判定观测（成功 + 明确失败）。访问受限、采集失败、未采集、未决和未测试单独列出；未测试时段留白；快速与完整模式分开统计；视频卡顿占比只来自完整模式的播放观测。
- 四个视频目标中，播放失败、访问受限、采集失败和正常分别使用不同标签形状与文案，避免把受限或采集问题计为播放失败。
- 接入真实数据时，样稿中展示的指标、状态、计数与证据字段需要按 `contracts/` 下的最终契约映射；当前页面不包含该映射实现。

## 文件结构

| 文件 | 内容 |
|---|---|
| [assets/tokens.css](assets/tokens.css) | 颜色、字体、圆角、阴影、间距与深色主题 tokens |
| [assets/components.css](assets/components.css) | 应用外壳、导航、按钮、标签、共用时间轴、抽屉、表格等共享样式 |
| [assets/pages.css](assets/pages.css) | 质量概览、汇报视图、视频详情的页面样式与响应式规则 |
| [assets/data.js](assets/data.js) | 示例快照、时段聚合、状态、异常记录和摘要生成 |
| [assets/ui.js](assets/ui.js) | 外壳、主题、导航、会话状态、时间轴渲染、标签等共享组件 |
| [assets/overview.js](assets/overview.js) | 质量概览的筛选、抽屉、异常表和返回恢复 |
| [assets/report.js](assets/report.js) | 汇报视图渲染、全屏与打印 |
| [assets/incident.js](assets/incident.js) | 视频详情的标签切换、时间线和事件证据 |
| [assets/video-cases.js](assets/video-cases.js) | 四个示例目标的阶段、事件、请求与日志 |
| [screenshots/](screenshots/) | 1440×900 与 390×844 的最终截图 |

视觉方向为“清晰的网络观测台账”：浅灰蓝底色、深墨蓝正文、靛蓝操作色、青绿、琥珀和朱红区分状态；四类测试共用时间轴是页面的主要视觉元素。界面不使用装饰性英文、全大写标签或编号仪表盘，浅色为主并保留深色主题。中文字体优先使用本机 `Noto Sans CJK SC`，缺失时依次回退到 `Noto Sans SC`、思源黑体、PingFang SC、Microsoft YaHei。

## Chrome 截图命令

最终截图由本机 Chrome for Testing 131（`/home/fjgt/.local/bin/google-chrome`）生成。视口尺寸通过 CDP 的 `Emulation.setDeviceMetricsOverride` 设置，1440×900 和 390×844 均为 CSS 像素；390 宽度不使用 `--window-size=390`。

先在终端启动 Chrome：

```bash
/home/fjgt/.local/bin/google-chrome \
  --headless=new --no-sandbox --disable-gpu --hide-scrollbars \
  --remote-debugging-port=9333 \
  --user-data-dir="$(mktemp -d)" about:blank
```

在仓库根目录另开终端，执行以下 Node 24 脚本（使用内置 WebSocket）：

```bash
node --input-type=module <<'NODE'
import fs from 'node:fs';
const targets = await (await fetch('http://127.0.0.1:9333/json/list')).json();
const page = targets.find((target) => target.type === 'page');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });

let nextId = 0;
const pending = new Map();
const loadWaiters = [];
ws.onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    pending.get(message.id)(message.result);
    pending.delete(message.id);
  }
  if (message.method === 'Page.loadEventFired') loadWaiters.splice(0).forEach((resolve) => resolve());
};
const send = (method, params = {}) => new Promise((resolve) => {
  const id = ++nextId;
  pending.set(id, resolve);
  ws.send(JSON.stringify({ id, method, params }));
});

await send('Page.enable');
await send('Runtime.enable');
const root = 'file:///home/fjgt/NetPulse-Web/prototype/';
const shots = [
  ['index.html', 1440, 900, 'index.png'],
  ['report.html', 1440, 900, 'report.png'],
  ['video-incident.html', 1440, 900, 'incident.png'],
  ['index.html', 390, 844, 'index-390.png'],
  ['report.html', 390, 844, 'report-390.png'],
  ['video-incident.html', 390, 844, 'incident-390.png']
];
for (const [file, width, height, output] of shots) {
  await send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
  const loaded = new Promise((resolve) => loadWaiters.push(resolve));
  await send('Page.navigate', { url: root + file });
  await loaded;
  await new Promise((resolve) => setTimeout(resolve, 350));
  await send('Runtime.evaluate', { expression: 'document.fonts.ready', awaitPromise: true });
  const result = await send('Page.captureScreenshot', { format: 'png', fromSurface: true });
  fs.writeFileSync('prototype/screenshots/' + output, Buffer.from(result.data, 'base64'));
}
process.exit(0);
NODE
```

当前截图文件：

| 视口 | 质量概览 | 汇报视图 | 视频异常详情 |
|---|---|---|---|
| 1440×900 | `screenshots/index.png` | `screenshots/report.png` | `screenshots/incident.png` |
| 390×844 | `screenshots/index-390.png` | `screenshots/report-390.png` | `screenshots/incident-390.png` |

`screenshots/index-1440.png`、`screenshots/report-1440.png`、`screenshots/video-incident-1440.png` 和 `screenshots/index-mobile.png` 是同一轮截图的别名副本。

## 已知未接后端

- 三个页面均在前端使用示例数据；没有 API 请求、WebSocket、登录认证、任务执行、定时计划、导出或数据库。
- “测试记录”“新建测试”“定时计划”“设置”在导航中标记为后续页面，当前不可点击。
- 视频详情中的请求、日志与现场画面为脱敏示例；现场画面使用 CSS 占位图，不含真实截图文件。
- 汇报视图的打印尺寸设置为 16:9 纸张；实际打印机的纸张支持取决于驱动，另存为 PDF 可保持版式。
- [video-incident.html](video-incident.html) 末尾仍保留一个未使用的 `assets/video-case-renderer.js` 引用，该文件不存在，浏览器控制台会出现 404；页面功能不受影响。
- 这是一个静态样稿目录，没有提交到 git，也没有改动 `frontend/`、`backend/`。
