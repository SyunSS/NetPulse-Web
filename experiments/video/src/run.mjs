import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';
import { startFixtureServer } from './server.mjs';
import { ChromeBrowser, sleep } from './cdp.mjs';
import { build, mediaOutDir } from './generate-media.mjs';
import { scenarios } from './scenarios.mjs';
import { analyzeScenario, summarize } from './analyze.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const resultsDir = path.resolve(here, '..', 'results');
const probeSource = fs.readFileSync(path.join(here, 'probe.js'), 'utf8');
const manifestPath = path.join(mediaOutDir, 'manifest.json');

async function ensureMedia() {
  const force = process.argv.includes('--regen');
  const expected = ['main.mp4', 'preview.webm', 'ad.webm', 'stall.mp4', 'seek.mp4', 'mse/index.m3u8'];
  const missing = expected.some((name) => !fs.existsSync(path.join(mediaOutDir, name)));
  if (force || missing || !fs.existsSync(manifestPath)) await build();
  return JSON.parse(fs.readFileSync(manifestPath, 'utf8')).sizes;
}

function ffmpegVersion() {
  try {
    return execFileSync('ffmpeg', ['-version'], { encoding: 'utf8' }).split('\n')[0].trim();
  } catch (error) {
    return 'unavailable';
  }
}

async function main() {
  const mediaSizes = await ensureMedia();
  const server = await startFixtureServer();
  const browser = await ChromeBrowser.launch();
  browser.setProbeSource(probeSource);
  await browser.createPage();
  const userAgent = await browser.evaluate('navigator.userAgent');
  const environment = {
    chrome: browser.version.product,
    userAgent,
    node: process.version,
    ffmpeg: ffmpegVersion(),
    viewport: '1280x720',
    autoplayPolicy: 'document-user-activation-required',
    headless: true,
    cacheDisabledByDefault: true,
    probeVersion: 1,
    mediaSizes,
  };
  console.log('环境', JSON.stringify(environment));
  fs.mkdirSync(resultsDir, { recursive: true });

  const analyses = [];
  for (const scenario of scenarios) {
    const nonce = `${scenario.id}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
    let serverMark = 0;
    const ctx = {
      browser,
      server,
      origin: server.origin,
      nonce,
      async open(route, { cache = false } = {}) {
        await browser.setCacheEnabled(cache);
        browser.resetNetwork();
        serverMark = server.logs.length;
        await browser.navigate(`${server.origin}${route}?v=${nonce}`);
        await browser.waitForDocument(route);
      },
      async snapshot(label) {
        const reports = await browser.collectProbeReports();
        const network = browser.networkSnapshot();
        const serverLogs = JSON.parse(JSON.stringify(server.logs.slice(serverMark).filter((log) => {
          if (log.query.includes(`v=${nonce}`)) return true;
          return scenario.id === 'cache' && log.path === '/media/cached';
        })));
        return { label, at: Date.now(), reports, network, serverLogs };
      },
      async evaluate(expression) {
        return browser.evaluate(expression);
      },
      async clickSelector(selector) {
        const rect = await browser.evaluate(`(() => {
          const element = document.querySelector(${JSON.stringify(selector)});
          if (!element) return null;
          const box = element.getBoundingClientRect();
          return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
        })()`);
        if (!rect) throw new Error(`未找到可点击元素: ${selector}`);
        await browser.clickAt(rect.x, rect.y);
        return rect;
      },
      async waitFor(predicate, { timeoutMs = 10000, intervalMs = 150, description = '条件' } = {}) {
        const startedAt = Date.now();
        let lastError = null;
        while (Date.now() - startedAt < timeoutMs) {
          try {
            const reports = await browser.collectProbeReports();
            const network = browser.networkSnapshot();
            const top = reports.find((item) => item.report.doc.isTop);
            if (await predicate({ reports, network, top: top ? top.report : null, elapsedMs: Date.now() - startedAt })) {
              return reports;
            }
          } catch (error) {
            lastError = error;
          }
          await sleep(intervalMs);
        }
        throw new Error(`等待超时: ${description}${lastError ? ` (${lastError.message})` : ''}`);
      },
      sleep,
    };

    console.log(`\n场景 ${scenario.id}: ${scenario.title}`);
    let data = null;
    let scenarioError = null;
    try {
      data = await scenario.run(ctx);
    } catch (error) {
      scenarioError = error.message;
      try {
        const snapshot = await ctx.snapshot('error');
        data = { snapshots: [snapshot], actions: ['scenario error'] };
      } catch (snapshotError) {
        data = { snapshots: [], actions: ['scenario error'] };
      }
    }
    let analysis;
    try {
      analysis = data.snapshots.length > 0 ? analyzeScenario(scenario, data) : { id: scenario.id, title: scenario.title, error: scenarioError };
    } catch (error) {
      analysis = { id: scenario.id, title: scenario.title, error: `${scenarioError || ''} analyze: ${error.message}`.trim(), data };
    }
    analysis.nonce = nonce;
    if (scenarioError) analysis.scenarioError = scenarioError;
    analyses.push(analysis);
    const checks = analysis.checks ? Object.values(analysis.checks) : [];
    console.log(`  主内容=${analysis.primary ? analysis.primary.label : '无'} 校验=${checks.filter((check) => check.pass).length}/${checks.length}${analysis.attempt ? ` state=${analysis.attempt.playback.state} missing=${JSON.stringify(analysis.attempt.missing_reasons)}` : ''}${scenarioError ? ` error=${scenarioError}` : ''}`);

    await browser.navigate('about:blank');
    await browser.setCacheEnabled(false);
    await sleep(350);
  }

  const results = {
    generatedAt: new Date().toISOString(),
    environment,
    scenarios: analyses,
  };
  const stamp = new Date().toISOString().replace(/[:.]/g, '-');
  fs.writeFileSync(path.join(resultsDir, `experiments-${stamp}.json`), JSON.stringify(results, null, 2));
  fs.writeFileSync(path.join(resultsDir, 'experiments.json'), JSON.stringify(results, null, 2));
  fs.writeFileSync(path.join(resultsDir, 'summary.md'), summarize(results));
  console.log(`\n结果已写入 ${path.join(resultsDir, 'experiments.json')} 与 ${path.join(resultsDir, 'summary.md')}`);
  const failed = analyses.flatMap((analysis) => Object.entries(analysis.checks || {}).filter(([, check]) => !check.pass).map(([name, check]) => `${analysis.id}.${name}: ${check.detail}`));
  if (failed.length > 0) {
    console.log(`未通过校验 ${failed.length} 项:`);
    for (const line of failed) console.log(`  - ${line}`);
  }
  if (browser.errors.length > 0) console.log('浏览器采集错误:', browser.errors);
  await browser.close();
  await server.close();
  process.exitCode = failed.length > 0 ? 1 : 0;
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
