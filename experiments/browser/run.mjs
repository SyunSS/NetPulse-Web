import { writeFile, mkdir } from 'node:fs/promises';
import { appendFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startFixtureServer } from './src/fixture-server.mjs';
import { DEFAULT_CHROME, cleanupExperimentProfiles } from './src/chrome.mjs';
import { runReuseScenario, runProfileExclusivityScenario, runCrashScenario } from './src/scenarios.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const resultsDir = path.join(here, 'results');
const startedAt = new Date();
const lines = [];
await mkdir(resultsDir, { recursive: true });
const progressFile = path.join(resultsDir, 'progress.log');
writeFileSync(progressFile, '');
const log = (...parts) => {
  const line = parts.map((part) => (typeof part === 'string' ? part : JSON.stringify(part))).join(' ');
  lines.push(line);
  appendFileSync(progressFile, `${line}\n`);
  console.log(line);
};

const only = process.argv.slice(2).filter((arg) => !arg.startsWith('--'));
const executable = process.env.CHROME_PATH ?? DEFAULT_CHROME;
await mkdir(resultsDir, { recursive: true });
const fixture = await startFixtureServer();
log(`fixture server: http://127.0.0.1:${fixture.port}`);
log(`chrome executable: ${executable}`);
log(`node: ${process.version}`);

const scenarios = [];
const events = [];
const failures = [];
const runOne = async (name, fn) => {
  if (only.length > 0 && !only.includes(name)) return;
  log(`\n=== scenario ${name} ===`);
  try {
    const result = await fn({ executable, fixture, log });
    scenarios.push(result);
    if (result.events) events.push(...result.events);
    for (const check of result.checks) {
      log(`${check.ok ? 'PASS' : 'FAIL'} ${check.name}${check.detail === null ? '' : ` :: ${JSON.stringify(check.detail)}`}`);
      if (!check.ok) failures.push({ scenario: name, check });
    }
  } catch (error) {
    log(`ERROR ${name}: ${error.stack ?? error}`);
    failures.push({ scenario: name, error: String(error.stack ?? error) });
  } finally {
    const leftovers = await cleanupExperimentProfiles();
    if (leftovers.length > 0) log('leftover profiles cleaned', leftovers);
  }
};

await runOne('reuse', runReuseScenario);
await runOne('profile', runProfileExclusivityScenario);
await runOne('crash', runCrashScenario);

const finishedAt = new Date();
const summary = {
  environment: {
    node: process.version,
    chromeExecutable: executable,
    platform: process.platform,
    arch: process.arch,
    fixturePort: fixture.port,
    startedAt: startedAt.toISOString(),
    finishedAt: finishedAt.toISOString(),
  },
  scenarios,
  failures,
  requests: fixture.requests,
};
await writeFile(path.join(resultsDir, 'latest.json'), JSON.stringify(summary, null, 2));
await writeFile(path.join(resultsDir, 'latest.log'), `${lines.join('\n')}\n`);
await writeFile(path.join(resultsDir, 'events.jsonl'), `${events.map((event) => JSON.stringify(event)).join('\n')}\n`);
log(`\nchecks: ${scenarios.reduce((total, scenario) => total + scenario.checks.length, 0)}, failures: ${failures.length}`);
log(`results: ${path.join(resultsDir, 'latest.json')}`);
await fixture.close();
process.exitCode = failures.length > 0 ? 1 : 0;
