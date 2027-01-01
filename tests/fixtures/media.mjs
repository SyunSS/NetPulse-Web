import { execFile, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { join } from 'node:path';
import { promisify } from 'node:util';

const execFileAsync = promisify(execFile);

const GENERATOR_VERSION = 1;

export const MEDIA_SPECS = Object.freeze([
  {
    id: 'ad',
    file: 'ad.mp4',
    source: 'testsrc',
    width: 320,
    height: 180,
    fps: 20,
    durationSeconds: 4,
    audioHz: 440,
    crf: 36,
  },
  {
    id: 'feature',
    file: 'feature.mp4',
    source: 'testsrc2',
    width: 640,
    height: 360,
    fps: 24,
    durationSeconds: 12,
    audioHz: 660,
    crf: 36,
  },
  {
    id: 'feature-b',
    file: 'feature-b.mp4',
    source: 'testsrc2',
    width: 480,
    height: 270,
    fps: 15,
    durationSeconds: 8,
    audioHz: 550,
    crf: 34,
  },
  {
    id: 'landing',
    file: 'landing.mp4',
    source: 'testsrc',
    width: 640,
    height: 360,
    fps: 24,
    durationSeconds: 6,
    audioHz: 880,
    crf: 36,
  },
].map((spec) => ({ ...spec, path: `/media/${spec.file}` })));

function specSignature() {
  return createHash('sha256')
    .update(JSON.stringify({ version: GENERATOR_VERSION, specs: MEDIA_SPECS }))
    .digest('hex');
}

async function readFfmpegVersion() {
  try {
    const { stdout } = await execFileAsync('ffmpeg', ['-version'], { encoding: 'utf8' });
    return stdout.split('\n')[0].trim();
  } catch (error) {
    if (error.code === 'ENOENT') {
      throw new Error('ffmpeg 不可用，请安装 ffmpeg 后重新启动 fixture 服务');
    }
    throw error;
  }
}

function encodeArgs(spec, outputPath) {
  const duration = String(spec.durationSeconds);
  return [
    '-hide_banner',
    '-loglevel',
    'error',
    '-y',
    '-f',
    'lavfi',
    '-i',
    `${spec.source}=size=${spec.width}x${spec.height}:rate=${spec.fps}:duration=${duration}`,
    '-f',
    'lavfi',
    '-i',
    `sine=frequency=${spec.audioHz}:sample_rate=48000:duration=${duration}`,
    '-map',
    '0:v:0',
    '-map',
    '1:a:0',
    '-c:v',
    'libx264',
    '-preset',
    'ultrafast',
    '-crf',
    String(spec.crf),
    '-pix_fmt',
    'yuv420p',
    '-g',
    String(spec.fps * 2),
    '-c:a',
    'aac',
    '-b:a',
    '32k',
    '-ac',
    '1',
    '-ar',
    '48000',
    '-movflags',
    '+faststart',
    '-shortest',
    '-map_metadata',
    '-1',
    '-fflags',
    '+bitexact',
    '-flags:v',
    '+bitexact',
    '-flags:a',
    '+bitexact',
    outputPath,
  ];
}

function encodeClip(spec, mediaDir) {
  const outputPath = join(mediaDir, `.${spec.file}.${process.pid}.tmp.mp4`);
  const targetPath = join(mediaDir, spec.file);
  return new Promise((resolve, reject) => {
    const child = spawn('ffmpeg', encodeArgs(spec, outputPath), {
      stdio: ['ignore', 'ignore', 'pipe'],
    });
    let stderr = '';
    child.stderr.setEncoding('utf8');
    child.stderr.on('data', (chunk) => {
      stderr = `${stderr}${chunk}`.slice(-4000);
    });
    child.on('error', (error) => {
      if (error.code === 'ENOENT') {
        reject(new Error('ffmpeg 不可用，请安装 ffmpeg 后重新启动 fixture 服务'));
        return;
      }
      reject(error);
    });
    child.on('close', (code) => {
      if (code !== 0) {
        rmSync(outputPath, { force: true });
        reject(new Error(`ffmpeg 编码失败 ${spec.id}: ${stderr.trim()}`));
        return;
      }
      renameSync(outputPath, targetPath);
      resolve();
    });
  });
}

function readValidManifest(mediaDir, signature) {
  const manifestPath = join(mediaDir, 'manifest.json');
  if (!existsSync(manifestPath)) return null;

  let manifest;
  try {
    manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  } catch {
    return null;
  }
  if (manifest.signature !== signature || !Array.isArray(manifest.clips)) return null;
  if (manifest.clips.length !== MEDIA_SPECS.length) return null;

  for (const spec of MEDIA_SPECS) {
    const clip = manifest.clips.find((entry) => entry.id === spec.id);
    if (!clip || clip.file !== spec.file || clip.path !== spec.path) return null;
    const filePath = join(mediaDir, clip.file);
    if (!existsSync(filePath)) return null;
    if (statSync(filePath).size !== clip.bytes) return null;
  }
  return manifest;
}

function writeManifest(mediaDir, manifest) {
  const manifestPath = join(mediaDir, 'manifest.json');
  const tempPath = join(mediaDir, `.manifest.${process.pid}.tmp.json`);
  writeFileSync(tempPath, `${JSON.stringify(manifest, null, 2)}\n`);
  renameSync(tempPath, manifestPath);
}

async function generateMedia(mediaDir, signature) {
  const ffmpegVersion = await readFfmpegVersion();
  for (const spec of MEDIA_SPECS) {
    await encodeClip(spec, mediaDir);
  }

  const clips = MEDIA_SPECS.map((spec) => ({
    id: spec.id,
    file: spec.file,
    path: spec.path,
    bytes: statSync(join(mediaDir, spec.file)).size,
    durationSeconds: spec.durationSeconds,
    width: spec.width,
    height: spec.height,
    fps: spec.fps,
    videoCodec: 'h264',
    audioCodec: 'aac',
  }));
  const manifest = {
    generatorVersion: GENERATOR_VERSION,
    signature,
    ffmpegVersion,
    generatedAt: new Date().toISOString(),
    clips,
  };
  writeManifest(mediaDir, manifest);
  return manifest;
}

export async function ensureMedia(mediaDir) {
  mkdirSync(mediaDir, { recursive: true });
  const signature = specSignature();
  const manifest = readValidManifest(mediaDir, signature) ?? (await generateMedia(mediaDir, signature));
  const buffers = new Map();
  for (const clip of manifest.clips) {
    buffers.set(clip.path, readFileSync(join(mediaDir, clip.file)));
  }
  return { manifest, buffers };
}
