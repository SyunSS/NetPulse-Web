import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const SERVER_ENTRY = join(dirname(fileURLToPath(import.meta.url)), 'server.mjs');

export function startFixtureServerProcess(options = {}) {
  const args = [SERVER_ENTRY, '--port', String(options.port ?? 0)];
  if (options.host) args.push('--host', options.host);
  if (options.mediaDir) args.push('--media-dir', options.mediaDir);
  if (options.stateFile) args.push('--state-file', options.stateFile);
  const child = spawn(process.execPath, args, {
    cwd: options.cwd,
    env: { ...process.env, ...options.env },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let stdout = '';
  let stderr = '';
  let resolved = false;
  child.stdout.setEncoding('utf8');
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', (chunk) => {
    stderr += chunk;
  });
  return new Promise((resolvePromise, rejectPromise) => {
    const timer = setTimeout(() => {
      child.kill('SIGKILL');
      rejectPromise(new Error(`fixture 服务启动超时\n${stderr}`));
    }, options.timeoutMs ?? 60000);
    child.stdout.on('data', (chunk) => {
      stdout += chunk;
      if (resolved) return;
      const match = /fixture server listening url=(\S+) pid=(\d+)/.exec(stdout);
      if (!match) return;
      resolved = true;
      clearTimeout(timer);
      resolvePromise({
        child,
        url: match[1],
        pid: Number(match[2]),
        output: () => ({ stdout, stderr }),
      });
    });
    child.once('exit', (code, signal) => {
      if (resolved) return;
      clearTimeout(timer);
      rejectPromise(
        new Error(`fixture 服务提前退出 code=${code} signal=${signal}\n${stderr}`),
      );
    });
  });
}

export async function stopFixtureServerProcess(handle, timeoutMs = 5000) {
  if (!handle || handle.child.exitCode !== null) return;
  const exited = once(handle.child, 'exit');
  handle.child.kill('SIGTERM');
  const timedOut = new Promise((resolvePromise) => {
    setTimeout(() => resolvePromise('timeout'), timeoutMs);
  });
  const result = await Promise.race([exited, timedOut]);
  if (result === 'timeout') {
    handle.child.kill('SIGKILL');
    await once(handle.child, 'exit');
  }
}
