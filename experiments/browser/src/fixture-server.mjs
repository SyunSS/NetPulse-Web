import http from 'node:http';

function page(title, body) {
  return `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>${title}</title></head>
<body>${body}</body>
</html>`;
}

export async function startFixtureServer() {
  let port = 0;
  const requests = [];
  const sockets = new Set();

  const send = (res, status, contentType, body) => {
    res.writeHead(status, {
      'content-type': contentType,
      'cache-control': 'no-store',
      'access-control-allow-origin': '*',
    });
    res.end(body);
  };

  const handle = (req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    const record = { at: Date.now(), method: req.method, host: req.headers.host, url: url.pathname, aborted: false };
    requests.push(record);
    req.on('aborted', () => {
      record.aborted = true;
    });
    res.on('close', () => {
      if (!res.writableEnded) record.aborted = true;
    });

    if (url.pathname === '/basic') {
      send(
        res,
        200,
        'text/html; charset=utf-8',
        page(
          'basic',
          `<script>
            document.documentElement.dataset.npProbe = String(globalThis.__npProbe?.tag ?? 'missing');
            console.log('np-console', document.documentElement.dataset.npProbe);
            fetch('/api/beacon');
            setTimeout(() => { throw new Error('np-uncaught'); }, 50);
          </script><div id="basic">basic</div>`,
        ),
      );
      return;
    }
    if (url.pathname === '/plain') {
      send(res, 200, 'text/html; charset=utf-8', page('plain', '<div id="plain">plain</div>'));
      return;
    }
    if (url.pathname === '/host') {
      send(
        res,
        200,
        'text/html; charset=utf-8',
        page(
          'host',
          `<iframe id="outer" src="http://127.0.0.2:${port}/ooframe"></iframe>`,
        ),
      );
      return;
    }
    if (url.pathname === '/ooframe') {
      send(
        res,
        200,
        'text/html; charset=utf-8',
        page(
          'ooframe',
          `<script>
            document.documentElement.dataset.npProbe = String(globalThis.__npProbe?.tag ?? 'missing');
            console.log('np-oopif', document.documentElement.dataset.npProbe);
            fetch('/oopif-data.json');
          </script><iframe id="inner" src="http://127.0.0.3:${port}/inner-frame"></iframe><div>ooframe</div>`,
        ),
      );
      return;
    }
    if (url.pathname === '/inner-frame') {
      send(
        res,
        200,
        'text/html; charset=utf-8',
        page(
          'inner-frame',
          `<script>
            document.documentElement.dataset.npProbe = String(globalThis.__npProbe?.tag ?? 'missing');
            fetch('/inner-data.json');
          </script><div>inner</div>`,
        ),
      );
      return;
    }
    if (url.pathname === '/slow') {
      const timer = setTimeout(() => {
        if (!res.writableEnded) send(res, 200, 'text/html; charset=utf-8', page('slow', '<div>slow</div>'));
      }, 8000);
      timer.unref();
      res.on('close', () => clearTimeout(timer));
      return;
    }
    if (url.pathname === '/api/beacon' || url.pathname === '/oopif-data.json' || url.pathname === '/inner-data.json') {
      send(res, 200, 'application/json', JSON.stringify({ route: url.pathname }));
      return;
    }
    send(res, 404, 'text/plain; charset=utf-8', 'not found');
  };
  const servers = [];
  for (const host of ['127.0.0.1', '127.0.0.2', '127.0.0.3']) {
  const server = http.createServer(handle);
  servers.push(server);
  server.on('connection', (socket) => {
    sockets.add(socket);
    socket.on('close', () => sockets.delete(socket));
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(port, host, resolve);
  });
  port = server.address().port;
  }

  return {
    port,
    requests,
    urlFor(host, pathname) {
      return `http://${host}:${port}${pathname}`;
    },
    async close() {
      for (const socket of sockets) socket.destroy();
      await Promise.all(servers.map(server=>new Promise(resolve=>server.close(resolve))));
    },
  };
}
