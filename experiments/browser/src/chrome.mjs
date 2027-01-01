import { spawn } from 'node:child_process';
import { mkdtemp, readFile, rm, lstat, readlink, realpath } from 'node:fs/promises';
import { readdirSync, readFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export const DEFAULT_CHROME = process.env.CHROME_PATH ?? '/home/fjgt/.local/bin/google-chrome';

const BASE_ARGS = [
  '--headless=new',
  '--no-sandbox',
  '--disable-gpu',
  '--no-proxy-server',
  '--no-first-run',
  '--no-default-browser-check',
  '--disable-background-networking',
  '--disable-component-update',
  '--disable-default-apps',
  '--disable-sync',
  '--metrics-recording-only',
  '--mute-audio',
  '--hide-scrollbars',
  '--window-size=1280,800',
  '--no-startup-window',
];

export function chromeArgs(profileDir, { remoteDebuggingPort = 0, extraArgs = [], headless = true } = {}) {
  const args = [...BASE_ARGS, `--user-data-dir=${profileDir}`, `--remote-debugging-port=${remoteDebuggingPort}`, ...extraArgs];
  if (!headless) args.splice(args.indexOf('--headless=new'), 1);
  return args;
}

const owned = new Map();
export async function createProfileDir(prefix = 'netpulse-browser-exp-') {
  const dir = await realpath(await mkdtemp(path.join(os.tmpdir(), prefix)));
  owned.set(dir, new Set());
  return dir;
}

export async function launchChrome({
  executable = DEFAULT_CHROME,
  profileDir,
  extraArgs = [],
  headless = true,
  launchTimeoutMs = 15000,
} = {}) {
  const dir = profileDir ?? (await createProfileDir());
  let previousActivePort = null;
  try {
    previousActivePort = await readFile(path.join(dir, 'DevToolsActivePort'), 'utf8');
  } catch {}
  const proc = spawn(executable, chromeArgs(dir, { extraArgs, headless }), {
    detached: true,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let stdout = '';
  let stderr = '';
  proc.stdout.on('data', (chunk) => {
    stdout += chunk;
  });
  proc.stderr.on('data', (chunk) => {
    stderr += chunk;
  });
  owned.get(dir)?.add(proc);
  proc.on('error', error => { stderr += error.message; });
  const exit = new Promise((resolve) => {
    proc.once('exit', (code, signal) => resolve({ code, signal }));
  });

  const deadline = Date.now() + launchTimeoutMs;
  let wsUrl = null;
  let port = null;
  while (Date.now() < deadline) {
    if (proc.exitCode !== null) {
      throw new Error(`Chrome exited before CDP was ready: code=${proc.exitCode}\n${stderr}`);
    }
    try {
      const activePort = await readFile(path.join(dir, 'DevToolsActivePort'), 'utf8');
      if (activePort !== previousActivePort) {
        const [activePortNumber, browserPath] = activePort.trim().split('\n');
        if (activePortNumber && browserPath) {
          port = Number(activePortNumber);
          wsUrl = `ws://127.0.0.1:${port}${browserPath}`;
          break;
        }
      }
    } catch {}
    await sleep(50);
  }
  if (!wsUrl) {
    await terminateProcessTree(proc.pid);
    throw new Error(`Chrome did not expose DevToolsActivePort within ${launchTimeoutMs}ms\n${stderr}`);
  }
  return {
    proc,
    pid: proc.pid,
    profileDir: dir,
    port,
    wsUrl,
    args: chromeArgs(dir, { extraArgs, headless }),
    exit,
    stdout: () => stdout,
    stderr: () => stderr,
  };
}

export function spawnChromeWithoutWait({ executable = DEFAULT_CHROME, profileDir, extraArgs = [], headless = true }) {
  const proc = spawn(executable, chromeArgs(profileDir, { extraArgs, headless }), {
    detached: true,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  owned.get(profileDir)?.add(proc);
  let stdout = '';
  let stderr = '';
  proc.stdout.on('data', (chunk) => {
    stdout += chunk;
  });
  proc.stderr.on('data', (chunk) => {
    stderr += chunk;
  });
  const exit = new Promise((resolve) => {
    proc.once('exit', (code, signal) => resolve({ code, signal }));
  });
  return { proc, pid: proc.pid, exit, stdout: () => stdout, stderr: () => stderr };
}

export function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export function processesForProfile(profileDir) {
  const expected = `--user-data-dir=${profileDir}`;
  const rows = [];
  for (const entry of readdirSync('/proc')) {
    if (!/^\d+$/.test(entry)) continue;
    try {
      const args = readFileSync(`/proc/${entry}/cmdline`, 'utf8').split('\0').filter(Boolean);
      if (!args.some((arg) => arg === expected || arg.split(' ').includes(expected))) continue;
      const stat = readFileSync(`/proc/${entry}/stat`, 'utf8');
      const rest = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
      rows.push({ pid: Number(entry), ppid: Number(rest[1]), state: rest[0], args });
    } catch {}
  }
  return rows;
}

export async function waitForExit(proc, timeoutMs = 10000) {
  let timer;
  const timeout = new Promise((resolve) => {
    timer = setTimeout(() => resolve({ timedOut: true }), timeoutMs);
  });
  const result = await Promise.race([
    new Promise((resolve) => proc.once('exit', (code, signal) => resolve({ code, signal }))),
    timeout,
  ]);
  clearTimeout(timer);
  return result;
}

export function signalGroup(pid, signal) {
  try {
    process.kill(-pid, signal);
    return true;
  } catch (error) {
    if (error.code === 'ESRCH') return false;
    throw error;
  }
}

export function signalProcess(pid, signal) {
  try {
    process.kill(pid, signal);
    return true;
  } catch (error) {
    if (error.code === 'ESRCH') return false;
    throw error;
  }
}

export async function terminateProcessTree(pid, { gracefulWaitMs = 1500, killWaitMs = 3000 } = {}) {
  if (!signalGroup(pid, 'SIGTERM')) return { terminated: true, forced: false };
  const deadline = Date.now() + gracefulWaitMs;
  while (Date.now() < deadline) {
    if (!pidAlive(pid)) return { terminated: true, forced: false };
    await sleep(50);
  }
  signalGroup(pid, 'SIGKILL');
  const killDeadline = Date.now() + killWaitMs;
  while (Date.now() < killDeadline) {
    if (!pidAlive(pid)) return { terminated: true, forced: true };
    await sleep(50);
  }
  return { terminated: !pidAlive(pid), forced: true };
}

function pidAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code !== 'ESRCH';
  }
}

export async function waitForNoProcesses(profileDir, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  let remaining = processesForProfile(profileDir);
  while (remaining.length > 0 && Date.now() < deadline) {
    await sleep(50);
    remaining = processesForProfile(profileDir);
  }
  return remaining;
}

export async function readSingletonState(profileDir) {
  const names = ['SingletonLock', 'SingletonSocket', 'SingletonCookie'];
  const state = {};
  for (const name of names) {
    const file = path.join(profileDir, name);
    try {
      const info = await lstat(file);
      let target = null;
      try {
        target = await readlink(file);
      } catch {}
      state[name] = { present: true, isSymbolicLink: info.isSymbolicLink(), target, mtimeMs: info.mtimeMs };
    } catch {
      state[name] = { present: false };
    }
  }
  return state;
}

export async function removeProfileDir(profileDir) {
  if (!owned.has(profileDir) || await realpath(profileDir) !== profileDir) throw Error('临时目录归属错误');
  await rm(profileDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  owned.delete(profileDir);
}

export async function pathExists(file) {
  try {
    await access(file);
    return true;
  } catch {
    return false;
  }
}


export async function cleanupExperimentProfiles() {
  const removed = [];
  for (const [profileDir, children] of owned) {
    for (const child of children) {
      if (child.pid && child.exitCode === null && child.signalCode === null) signalGroup(child.pid, 'SIGKILL');
    }
    const remaining = await waitForNoProcesses(profileDir, 2000);
    if (!remaining.length) await removeProfileDir(profileDir);
    removed.push({ profileDir, remaining: remaining.map((row) => row.pid) });
  }
  return removed;
}
