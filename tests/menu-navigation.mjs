import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, realpath, rm, symlink } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { launchChrome } from '../experiments/web/browser.mjs';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const dist = await realpath(resolve(root, 'frontend/dist'));
const binary = await realpath(join(root, 'backend/target/release/netpulse-web'));
const portCheck = createServer().listen(0, '127.0.0.1');
await once(portCheck, 'listening');
const { port } = portCheck.address();
await new Promise(resolve => portCheck.close(resolve));
const origin = `http://127.0.0.1:${port}`;
const temp = await realpath(tmpdir());
const work = await mkdtemp(join(temp, 'np-menu-'));
let app, browser;

async function waitFor(check, label) {
  const deadline = Date.now() + 5000;
  do {
    if (await check()) return;
    await delay(50);
  } while (Date.now() < deadline);
  throw new Error(`等待超时：${label}`);
}

async function checkNavigation(client) {
  const { targetId } = await client.send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await client.send('Target.attachToTarget', { targetId, flatten: true });
  const send = (method, params) => client.send(method, params, sessionId);
  const evaluate = async expression => {
    const { result, exceptionDetails } = await send('Runtime.evaluate', { expression, returnByValue: true });
    assert.ok(!exceptionDetails, exceptionDetails?.exception?.description);
    return result.value;
  };
  await send('Page.navigate', { url: `${origin}/` });
  await waitFor(() => evaluate('!!document.querySelector(".login-switch")'), '登录表单');
  await evaluate(`document.querySelector('.login-switch').click()`);
  await evaluate(`(() => {
    const pass = 'Test9' + crypto.randomUUID();
    window.submitTestAccount = () => {
      for (const [id, value] of [['login-username','menutest'], ['login-credential',pass]]) {
        const input = document.getElementById(id);
        input.value = value;
        input.dispatchEvent(new Event('input', {bubbles:true}));
      }
      document.querySelector('.login-submit').click();
    };
    window.submitTestAccount();
  })()`);
  await waitFor(() => evaluate(`!!document.querySelector('.login-message[data-tone="ok"]')`), '注册完成');
  await evaluate('window.submitTestAccount(); delete window.submitTestAccount');
  await waitFor(() => evaluate(`document.querySelector('.main-inner h1')?.innerText === '质量概览'`), '质量概览');
  const timeOrigin = await evaluate('performance.timeOrigin');
  const initialHistoryLength = await evaluate('history.length');
  const initialNavigation = await send('Page.getNavigationHistory');
  const visit = async (path, title, action = `document.querySelector('.nav-item[href="${path}"]').click()`) => {
    await evaluate(action);
    const snapshot = `(() => {
      const heading = document.querySelector('main h1');
      return { url: location.href, title: document.title, heading: heading?.innerText || '',
        path: document.querySelector('.topbar-title')?.pathname ?? (document.querySelector('.report-shell') ? '/report' : null),
        visible: heading?.checkVisibility({opacityProperty:true, visibilityProperty:true}),
        children: document.querySelector('.main-inner')?.childElementCount, timeOrigin: performance.timeOrigin };
    })()`;
    let state;
    try {
      await waitFor(async () => {
        state = await evaluate(snapshot);
        return state.path === path && state.heading === title && state.visible;
      }, title);
    } catch (error) {
      console.error(state);
      throw error;
    }
    assert.equal(state.timeOrigin, timeOrigin, '菜单切换触发了整页刷新');
    assert.equal(state.url, `${origin}/`, '站内导航改写了浏览器地址');
    assert.ok(state.title.endsWith(' · NetPulse'), '页面标题未更新');
    assert.equal(await evaluate('history.length'), initialHistoryLength, '站内切换增加了浏览器历史记录');
    assert.equal(
      (await send('Page.getNavigationHistory')).entries.length,
      initialNavigation.entries.length,
      '导航历史条目数量发生变化',
    );
    console.log(path, state.heading);
  };
  await visit('/tasks/new', '新建任务');
  await waitFor(() => evaluate(`!!document.querySelector('form[aria-label="新建测试任务"]')`), '新建表单');
  await visit('/tasks', '测试任务');
  await visit('/tasks/new', '新建任务', `document.querySelector('.page-head a[href="/tasks/new"]').click()`);
  await visit('/plans', '测试计划');
  await waitFor(() => evaluate(`!!document.querySelector('a[href="/plans/new"]')`), '新建计划链接');
  await visit('/plans/new', '新建计划', `document.querySelector('a[href="/plans/new"]').click()`);
  assert.equal(await evaluate(`document.querySelectorAll('a[href="/legacy"]').length`), 0);
  await visit('/settings', '设置');
  await waitFor(() => evaluate(`!!document.querySelector('.admin-table tbody tr')`), '管理员用户列表');
  assert.equal(await evaluate(`document.body.innerText.includes('平台授权状态')`), false);
  await visit('/', '质量概览');
  await visit('/report', '网络质量汇报');
  await visit('/', '质量概览', `document.querySelector('.report-toolbar a').click()`);
  assert.match(await evaluate(`document.querySelector('.topbar-title').search`), /range=/);
  await visit('/tasks/new', '新建任务');
  const directLink = await evaluate(`document.querySelector('.topbar-title').href`);
  assert.equal(directLink, `${origin}/tasks/new`);
  await send('Page.reload');
  await waitFor(() => evaluate(`performance.timeOrigin !== ${timeOrigin} && document.querySelector('.main-inner h1')?.innerText === '新建任务'`), '刷新页面');
  assert.equal(await evaluate('location.pathname'), '/');
  assert.equal(await evaluate('history.length'), initialHistoryLength, '刷新改变了浏览器历史记录');
  await evaluate(`document.querySelector('.sidebar-account .btn').click()`);
  await waitFor(() => evaluate(`!!document.querySelector('.login-switch')`), '退出登录');
  assert.equal(await evaluate('history.length'), initialHistoryLength, '退出登录增加了浏览器历史记录');
  assert.equal(
    (await send('Page.getNavigationHistory')).entries.length,
    initialNavigation.entries.length,
    '退出登录改变了导航历史条目数量',
  );
  assert.equal(await evaluate('location.href'), `${origin}/`);
}

try {
  await symlink(dist, join(work, 'frontend-dist'), 'dir');
  app = spawn(binary, [], { cwd: work, env: {
    PATH: process.env.PATH, NETPULSE__SERVER__HOST: '127.0.0.1', NETPULSE__SERVER__PORT: String(port),
  }, stdio: 'ignore' });
  await waitFor(async () => {
    assert.equal(app.exitCode, null, '隔离服务启动失败');
    return fetch(`${origin}/api/health`).then(r => r.ok, () => false);
  }, '隔离服务');
  const db = new DatabaseSync(join(work, 'data', 'netpulse.db'), { readOnly: true });
  try {
    const tables = new Set(db.prepare("SELECT name FROM sqlite_schema WHERE type='table'").all().map(row => row.name));
    assert.ok(tables.has('v2_task') && tables.has('v2_plan'));
    for (const name of ['test_task', 'video_cookie_store', 'v2_legacy_task_snapshot', 'v2_legacy_import']) {
      assert.equal(tables.has(name), false, name);
    }
  } finally {
    db.close();
  }
  for (const path of ['/api/task/list', '/api/v2/legacy/tasks/example', '/api/admin/video-cookies']) {
    assert.equal((await fetch(origin + path)).status, 404, path);
  }
  browser = await launchChrome();
  await checkNavigation(browser.client);
  const disconnected = once(browser.client.ws, 'close');
  await browser.client.send('Browser.close');
  await disconnected;
  const historyDb = new DatabaseSync(join(browser.userDataDir, 'Default', 'History'), { readOnly: true });
  try {
    const visits = historyDb.prepare(`
      SELECT url, title, visit_count, (SELECT count(*) FROM visits WHERE visits.url=urls.id) AS visits
      FROM urls WHERE url LIKE ? ORDER BY last_visit_time
    `).all(`${origin}/%`);
    console.table(visits);
    assert.equal(visits.length, 1, 'Chrome 最近访问中出现了多个站内地址');
    assert.equal(visits[0].url, `${origin}/`);
    assert.ok(visits[0].visits <= 2, '除首次进入和主动刷新外出现了额外访问');
  } finally {
    historyDb.close();
  }
} finally {
  if (app && app.exitCode === null && !app.signalCode) {
    const exited = once(app, 'exit');
    app.kill();
    await exited;
  }
  await browser?.close();
  assert.equal(await realpath(work), work);
  assert.equal(dirname(work), temp);
  await rm(work, { recursive: true });
}
