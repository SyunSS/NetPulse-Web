#!/usr/bin/env node
import { createServer } from 'node:http';

const args = process.argv.slice(2);
let port = 3900;
let host = '127.0.0.1';
for (let index = 0; index < args.length; index += 1) {
  if (args[index] === '--port' && args[index + 1]) {
    port = Number(args[index + 1]);
    index += 1;
  } else if (args[index] === '--host' && args[index + 1]) {
    host = args[index + 1];
    index += 1;
  }
}

function parseCookies(header) {
  const value = {};
  for (const part of (header ?? '').split(';')) {
    const separator = part.indexOf('=');
    if (separator < 0) continue;
    value[part.slice(0, separator).trim()] = part.slice(separator + 1).trim();
  }
  return value;
}

function safeUser(raw) {
  const value = String(raw ?? '').replace(/[^A-Za-z0-9_-]/g, '').slice(0, 32);
  return value || 'guest';
}

function html(response, body) {
  const payload = Buffer.from(body, 'utf8');
  response.writeHead(200, {
    'Content-Type': 'text/html; charset=utf-8',
    'Content-Length': payload.length,
    'Cache-Control': 'no-store',
  });
  response.end(payload);
}

function loginPage() {
  return `<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><title>login</title>
<style>
  html,body{margin:0;height:100%;font-family:system-ui,sans-serif;background:#f5f6f8}
  main{display:flex;align-items:center;justify-content:center;height:100%}
  form{display:flex;flex-direction:column;gap:12px;padding:24px;background:#fff;border-radius:8px;box-shadow:0 2px 12px rgba(0,0,0,.08);width:280px}
  input,button{font-size:16px;padding:10px 12px}
  input{position:absolute;left:0;top:0;width:200px;height:40px;box-sizing:border-box}
  button{position:absolute;left:0;top:60px;width:120px;height:40px;box-sizing:border-box}
  .spacer{height:120px}
</style></head>
<body><main><form method="GET" action="/login-submit" id="form">
  <div class="spacer"></div>
  <input id="user" name="user" autocomplete="off" placeholder="用户名">
  <button id="submit" type="submit">登录</button>
</form></main></body></html>`;
}

function homePage(user) {
  const text = user ? `已登录：${user}` : '未登录';
  const title = user ? `home-${user}` : 'home-guest';
  return `<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><title>${title}</title>
<style>html,body{margin:0;height:100%;font-family:system-ui,sans-serif;background:#f5f6f8}main{display:flex;align-items:center;justify-content:center;height:100%;font-size:20px}</style>
</head><body><main id="state">${text}</main></body></html>`;
}

function scrollPage() {
  return `<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><title>scroll</title>
<style>html,body{margin:0}body{height:3000px;background:linear-gradient(#fff,#dde)}</style></head>
<body><div style="height:3000px"></div>
<script>window.addEventListener('wheel', function (event) { document.title = 'wheel-' + Math.round(event.deltaY); });</script>
</body></html>`;
}

const server = createServer((request, response) => {
  const target = request.url ?? '/';
  const [path, query = ''] = target.split('?');
  const cookies = parseCookies(request.headers.cookie);
  const cookieUser = cookies.np_session ? safeUser(cookies.np_session) : '';
  if (path === '/login') {
    html(response, loginPage());
    return;
  }
  if (path === '/login-submit') {
    const user = safeUser(query.split('&').find((pair) => pair.startsWith('user='))?.slice(5));
    response.writeHead(302, {
      Location: `/home?user=${encodeURIComponent(user)}`,
      'Set-Cookie': `np_session=${user}; Max-Age=3600; Path=/; HttpOnly`,
      'Content-Length': 0,
    });
    response.end();
    return;
  }
  if (path === '/home') {
    html(response, homePage(cookieUser));
    return;
  }
  if (path === '/scroll') {
    html(response, scrollPage());
    return;
  }
  response.writeHead(404, { 'Content-Length': 0 });
  response.end();
});

server.listen(port, host, () => {
  const address = server.address();
  const actualPort = typeof address === 'object' && address ? address.port : port;
  console.log(`url=http://${host}:${actualPort}/login`);
  console.log('routes: /login /login-submit /home /scroll');
});
