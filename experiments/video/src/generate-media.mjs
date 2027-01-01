import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const outDir = path.resolve(here, '..', '.generated');
const font = '/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf';

function run(args) {
  return new Promise((resolve, reject) => {
    const child = spawn('ffmpeg', args, { stdio: ['ignore', 'ignore', 'pipe'] });
    let stderr = '';
    child.stderr.on('data', chunk => {
      stderr += chunk;
      if (stderr.length > 4000) stderr = stderr.slice(-4000);
    });
    child.on('error', reject);
    child.on('exit', code => {
      if (code === 0) resolve();
      else reject(new Error(`ffmpeg 退出码 ${code}\n${stderr}`));
    });
  });
}

function drawtext(label) {
  return `drawtext=fontfile=${font}:text='${label} frame %{n} t=%{pts}':fontsize=24:fontcolor=white:box=1:boxcolor=black@0.7:x=16:y=16`;
}

async function build() {
  fs.mkdirSync(outDir, { recursive: true });
  const mp4 = path.join(outDir, 'main.mp4');
  await run([
    '-y', '-loglevel', 'error',
    '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=25',
    '-f', 'lavfi', '-i', 'sine=frequency=440:sample_rate=48000',
    '-t', '8',
    '-vf', drawtext('MAIN'),
    '-c:v', 'libx264', '-profile:v', 'baseline', '-level', '3.0', '-pix_fmt', 'yuv420p',
    '-preset', 'veryfast', '-b:v', '1200k', '-g', '50', '-keyint_min', '50', '-sc_threshold', '0',
    '-c:a', 'aac', '-b:a', '96k', '-ar', '48000', '-ac', '2',
    '-movflags', '+faststart', mp4,
  ]);

  const preview = path.join(outDir, 'preview.webm');
  await run([
    '-y', '-loglevel', 'error',
    '-f', 'lavfi', '-i', 'testsrc2=size=160x90:rate=15',
    '-t', '4',
    '-vf', drawtext('PREVIEW'),
    '-c:v', 'libvpx-vp9', '-deadline', 'realtime', '-cpu-used', '4', '-b:v', '150k', '-g', '30',
    preview,
  ]);

  const ad = path.join(outDir, 'ad.webm');
  await run([
    '-y', '-loglevel', 'error',
    '-f', 'lavfi', '-i', 'testsrc2=size=320x180:rate=25',
    '-t', '6',
    '-vf', drawtext('AD'),
    '-c:v', 'libvpx-vp9', '-deadline', 'realtime', '-cpu-used', '4', '-b:v', '300k', '-g', '50',
    ad,
  ]);

  const stall = path.join(outDir, 'stall.mp4');
  await run([
    '-y', '-loglevel', 'error',
    '-f', 'lavfi', '-i', 'testsrc2=size=1280x720:rate=25',
    '-f', 'lavfi', '-i', 'sine=frequency=330:sample_rate=48000',
    '-t', '10',
    '-vf', drawtext('STALL'),
    '-c:v', 'libx264', '-profile:v', 'main', '-level', '3.1', '-pix_fmt', 'yuv420p',
    '-preset', 'veryfast', '-b:v', '2600k', '-maxrate', '3000k', '-bufsize', '6000k',
    '-g', '50', '-keyint_min', '50', '-sc_threshold', '0',
    '-c:a', 'aac', '-b:a', '128k', '-ar', '48000', '-ac', '2',
    '-movflags', '+faststart', stall,
  ]);

  const seek = path.join(outDir, 'seek.mp4');
  await run([
    '-y', '-loglevel', 'error',
    '-f', 'lavfi', '-i', 'testsrc2=size=960x540:rate=25',
    '-f', 'lavfi', '-i', 'sine=frequency=550:sample_rate=48000',
    '-t', '20',
    '-vf', drawtext('SEEK'),
    '-c:v', 'libx264', '-profile:v', 'main', '-level', '3.1', '-pix_fmt', 'yuv420p',
    '-preset', 'veryfast', '-b:v', '1100k', '-maxrate', '1300k', '-bufsize', '2600k',
    '-g', '50', '-keyint_min', '50', '-sc_threshold', '0',
    '-c:a', 'aac', '-b:a', '96k', '-ar', '48000', '-ac', '2',
    '-movflags', '+faststart', seek,
  ]);

  const mseDir = path.join(outDir, 'mse');
  fs.mkdirSync(mseDir, { recursive: true });
  await run([
    '-y', '-loglevel', 'error',
    '-i', mp4,
    '-c:v', 'libx264', '-profile:v', 'baseline', '-level', '3.0', '-pix_fmt', 'yuv420p',
    '-preset', 'veryfast', '-b:v', '800k', '-g', '50', '-keyint_min', '50', '-sc_threshold', '0',
    '-c:a', 'aac', '-b:a', '96k', '-ar', '48000', '-ac', '2',
    '-f', 'hls', '-hls_time', '2', '-hls_playlist_type', 'vod', '-hls_segment_type', 'fmp4',
    '-hls_fmp4_init_filename', 'init.mp4', '-hls_segment_filename', path.join(mseDir, 'seg-%03d.m4s'),
    path.join(mseDir, 'index.m3u8'),
  ]);

  const sizes = {};
  for (const name of ['main.mp4', 'preview.webm', 'ad.webm', 'stall.mp4', 'seek.mp4']) {
    sizes[name] = fs.statSync(path.join(outDir, name)).size;
  }
  for (const name of fs.readdirSync(mseDir)) {
    sizes[`mse/${name}`] = fs.statSync(path.join(mseDir, name)).size;
  }
  fs.writeFileSync(path.join(outDir, 'manifest.json'), JSON.stringify({ sizes }, null, 2));
  return sizes;
}

export const mediaOutDir = outDir;

if (import.meta.url === `file://${process.argv[1]}`) {
  build().then(sizes => {
    console.log(JSON.stringify(sizes, null, 2));
  }).catch(error => {
    console.error(error.message);
    process.exitCode = 1;
  });
}

export { build };
