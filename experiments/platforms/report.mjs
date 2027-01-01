#!/usr/bin/env node
import { readFile, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(fileURLToPath(import.meta.url));
const RESULTS = join(ROOT, 'results');
const outIndex = process.argv.indexOf('--out');
const outFile = outIndex >= 0 ? process.argv[outIndex + 1] : join(RESULTS, 'summary.json');

const config = JSON.parse(await readFile(join(ROOT, 'targets.json'), 'utf8'));
const rows = [];
for (const target of config.targets) {
  let result;
  try {
    result = JSON.parse(await readFile(join(RESULTS, `${target.id}.json`), 'utf8'));
  } catch {
    rows.push({ id: target.id, platform: target.platform, url: target.url, error: 'result missing' });
    continue;
  }
  const page = result.page || {};
  rows.push({
    id: target.id,
    platform: target.platform,
    kind: target.kind,
    url: target.url,
    finalUrl: page.finalUrl || null,
    navigationError: result.navigation ? result.navigation.errorText : null,
    documents: result.network ? result.network.documents : [],
    isChromeErrorPage: page.isChromeErrorPage ?? null,
    title: page.title ?? null,
    textLength: page.textLength ?? null,
    videoCounts: result.videoCounts || null,
    iframeCount: page.iframeCountMainFrame ?? null,
    oopifCount: result.iframeAnalysis ? result.iframeAnalysis.oopifTargetCount : null,
    mediaRequestCount: result.network ? result.network.mediaRequests.length : null,
    networkFailureCount: result.network ? result.network.failureCount : null,
    signals: page.signals ? page.signals.textHits : null,
    eme: page.eme || null,
    playback: result.playback ? {
      progressed: result.playback.progressed,
      before: result.playback.before.before || null,
      after: result.playback.after || null,
    } : null,
    probePlay: result.probePlay,
    screenshot: result.screenshot || null,
    error: result.error ? result.error.message : null,
  });
}

await writeFile(outFile, `${JSON.stringify(rows, null, 2)}\n`);
process.stdout.write(`${JSON.stringify(rows, null, 2)}\n`);
