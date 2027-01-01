import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const manifest = JSON.parse(fs.readFileSync(path.resolve(here, '..', '.generated', 'manifest.json'), 'utf8'));
export const mediaSizes = manifest.sizes;

const AD_PATTERN = /(^|[^a-z])(ad|ads|advert|advertisement|sponsor|sponsored|promo|preview)([^a-z]|$)/i;

const absoluteUrl = (value, base) => {
  if (!value) return null;
  try { return new URL(value, base).href; } catch (error) { return value; }
};

const hasPlayingEvent = (element) => element.events.some((event) => event.type === 'playing');

const hasPlaybackEvidence = (element) => hasPlayingEvent(element) && (element.rvfc.count > 0 || element.currentTime > 0.05);

const isAdMarked = (element) => {
  if (element.ancestors.some((ancestor) => ancestor.attrs && ancestor.attrs['data-ad'] && ancestor.attrs['data-ad'] !== 'false')) return true;
  const parts = [element.label || '', element.currentSrc || '', element.srcAttr || ''];
  for (const ancestor of element.ancestors) {
    for (const value of Object.values(ancestor.attrs || {})) parts.push(value);
  }
  return parts.some((part) => AD_PATTERN.test(part));
};

function collectElements(reports) {
  const output = [];
  for (const item of reports) {
    for (const element of item.report.elements) {
      output.push({
        ...element,
        key: `${item.report.instance}:${element.id}`,
        sessionId: item.sessionId,
        targetId: item.targetId,
        frameId: item.frameId,
        doc: item.report.doc,
        report: item.report,
        absoluteRegisteredAt: (item.report.doc.timeOrigin || 0) + element.registeredAt,
      });
    }
  }
  return output;
}

function selectPrimary(elements) {
  const candidates = elements.filter((element) => {
    const area = element.rect.width * element.rect.height;
    return area > 0 && element.maxIntersectionRatio > 0 && hasPlaybackEvidence(element);
  });
  const scored = candidates
    .filter((element) => !isAdMarked(element))
    .map((element) => ({
      element,
      score: element.rect.width * element.rect.height
        * (0.25 + element.maxIntersectionRatio)
        * (0.5 + 0.5 * Math.min(1, element.rvfc.count / 30)),
    }))
    .sort((a, b) => b.score - a.score || b.element.rvfc.count - a.element.rvfc.count || (a.element.key < b.element.key ? -1 : 1));
  const excluded = candidates.filter((element) => isAdMarked(element)).map((element) => ({
    id: element.key,
    label: element.label,
    reason: 'ad_marked',
  }));
  const noEvidence = elements.filter((element) => !hasPlaybackEvidence(element)).map((element) => ({
    id: element.key,
    label: element.label,
    reason: element.rect.width * element.rect.height === 0 ? 'not_visible' : 'no_playback_evidence',
  }));
  const ambiguous = scored.length > 1 && Math.abs(scored[0].score - scored[1].score) <= scored[0].score * 0.05;
  return {
    primary: scored.length > 0 ? scored[0].element : null,
    score: scored.length > 0 ? scored[0].score : null,
    ranked: scored.map((item) => ({ id: item.element.key, label: item.element.label, score: item.score })),
    excluded,
    noEvidence,
    ambiguous,
  };
}

function requestPath(request) {
  try {
    return new URL(request.responseUrl || request.url || request.initialUrl || '').pathname;
  } catch (error) {
    return '';
  }
}

function requestScheme(request) {
  try {
    return new URL(request.initialUrl || request.url || '').protocol;
  } catch (error) {
    return '';
  }
}

function requestQuery(request) {
  try {
    return new URL(request.responseUrl || request.url || request.initialUrl || '').search;
  } catch (error) {
    return '';
  }
}

function classifyRequest(request) {
  const scheme = requestScheme(request);
  if (scheme === 'blob:') return { classification: 'blob_local', reason: 'blob_scheme' };
  const pathname = requestPath(request);
  const mime = (request.mimeType || '').toLowerCase();
  const type = request.type || '';
  if (pathname.startsWith('/page/') || pathname.startsWith('/iframe/') || pathname === '/favicon.ico') {
    return { classification: 'non_media', reason: 'document' };
  }
  if (pathname.endsWith('.m3u8') || pathname.endsWith('.mpd') || mime.includes('mpegurl') || mime.includes('dash+xml')) {
    return { classification: 'manifest', reason: 'manifest' };
  }
  if (/(license|widevine|playready|fairplay|clearkey)/i.test(pathname)) {
    return { classification: 'license', reason: 'license_endpoint' };
  }
  if (mime.startsWith('video/') || type === 'Media' || /\.(mp4|webm|m4s|ts|flv|ogg|mov)$/i.test(pathname)) {
    return { classification: 'media_payload', reason: null };
  }
  if (mime.startsWith('text/html') || pathname === '/') {
    return { classification: 'non_media', reason: 'html' };
  }
  return { classification: 'unknown', reason: 'unclassified' };
}

function normalizeRequestUrls(request) {
  const urls = new Set();
  for (const value of [request.initialUrl, request.url, request.responseUrl]) {
    if (value) urls.add(absoluteUrl(value));
  }
  return urls;
}

function attributeRequests({ requests, reports, elements, scenarioId }) {
  const elementUrls = new Map();
  for (const element of elements) {
    const urls = new Set();
    for (const value of [element.currentSrc, element.srcAttr]) {
      const normalized = absoluteUrl(value, element.doc.url);
      if (normalized) urls.add(normalized);
    }
    elementUrls.set(element.key, urls);
  }
  const fetchUrls = new Set();
  for (const item of reports) {
    for (const fetchEntry of item.report.fetches || []) {
      fetchUrls.add(absoluteUrl(fetchEntry.url, item.report.doc.url));
    }
  }
  const msByElement = new Map();
  for (const item of reports) {
    const sources = (item.report.mediaSources || []).filter((source) => source.elementIds && source.elementIds.length > 0);
    if (sources.length === 0) continue;
    for (const elementId of sources[0].elementIds) {
      if (!msByElement.has(elementId)) msByElement.set(elementId, sources.length);
    }
  }
  const blobsByElement = new Map();
  for (const item of reports) {
    for (const element of item.report.elements) {
      if (!element.currentSrc || !element.currentSrc.startsWith('blob:')) continue;
      const blob = (item.report.blobs || []).find((candidate) => candidate.url === element.currentSrc);
      if (blob) blobsByElement.set(`${item.report.instance}:${element.id}`, blob);
    }
  }

  const attributed = requests.map((request) => {
    const classification = classifyRequest(request);
    const urls = normalizeRequestUrls(request);
    const result = {
      ...request,
      ...classification,
      attribution: { elementId: null, method: null, confidence: null },
      includedInPrimary: false,
      shared: false,
      excludeReason: null,
    };
    if (classification.classification === 'non_media' || classification.classification === 'unknown' || classification.classification === 'license') {
      result.excludeReason = classification.reason || classification.classification;
      return result;
    }
    const directMatches = elements.filter((element) => {
      const urlsForElement = elementUrls.get(element.key);
      if (!urlsForElement) return false;
      if (![...urls].some((url) => urlsForElement.has(url))) return false;
      if (element.absoluteRegisteredAt && request.startedAt && element.absoluteRegisteredAt > request.startedAt + 50) return false;
      return true;
    });
    const directWithPlayback = directMatches.filter((element) => hasPlaybackEvidence(element));
    const fetchHit = [...urls].some((url) => fetchUrls.has(url));
    const mseElementIds = [];
    if (fetchHit) {
      for (const item of reports) {
        for (const source of item.report.mediaSources || []) {
          if (!source.elementIds || source.elementIds.length === 0) continue;
          for (const elementId of source.elementIds) {
            const key = `${item.report.instance}:${elementId}`;
            if (!mseElementIds.includes(key)) mseElementIds.push(key);
          }
        }
      }
    }
    const blobMatches = [];
    if (fetchHit) {
      for (const element of elements) {
        const blob = blobsByElement.get(element.key);
        if (!blob) continue;
        if (request.dataBytes > 0 && Math.abs(blob.size - request.dataBytes) <= 1) {
          blobMatches.push(element.key);
        }
      }
    }
    if (classification.classification === 'media_payload') {
      if (directWithPlayback.length === 1) {
        result.attribution = { elementId: directWithPlayback[0].key, method: 'current_src_url', confidence: 'high' };
      } else if (directWithPlayback.length > 1) {
        const target = directWithPlayback.find((element) => element.label === 'main') || directWithPlayback[0];
        result.attribution = { elementId: target.key, method: 'current_src_url', confidence: 'low' };
        result.shared = true;
      } else if (directMatches.length === 1) {
        result.attribution = { elementId: directMatches[0].key, method: 'current_src_url', confidence: 'medium' };
      } else if (mseElementIds.length === 1) {
        result.attribution = { elementId: mseElementIds[0], method: 'mse_fetch_hook', confidence: 'high' };
      } else if (mseElementIds.length > 1) {
        result.attribution = { elementId: mseElementIds[0], method: 'mse_fetch_hook', confidence: 'low' };
        result.shared = true;
      } else if (blobMatches.length === 1) {
        result.attribution = { elementId: blobMatches[0], method: 'blob_download_total', confidence: 'medium' };
      } else if (blobMatches.length > 1) {
        result.attribution = { elementId: blobMatches[0], method: 'blob_download_total', confidence: 'low' };
        result.shared = true;
      } else {
        result.excludeReason = 'unattributed_media_request';
      }
    } else if (classification.classification === 'manifest') {
      if (fetchHit && mseElementIds.length === 1) {
        result.attribution = { elementId: mseElementIds[0], method: 'mse_fetch_hook', confidence: 'high' };
      } else if (directWithPlayback.length === 1) {
        result.attribution = { elementId: directWithPlayback[0].key, method: 'current_src_url', confidence: 'medium' };
      }
    } else if (classification.classification === 'blob_local') {
      if (directMatches.length === 1) {
        result.attribution = { elementId: directMatches[0].key, method: 'blob_scheme', confidence: 'high' };
      }
    }
    return result;
  });
  return attributed;
}

function playbackTimeline(element) {
  const events = [...element.events].sort((a, b) => a.atMs - b.atMs);
  let activeStart = null;
  let activeMs = 0;
  let rebufferStart = null;
  let rebufferMs = 0;
  let rebufferCount = 0;
  let hasPlayed = false;
  for (const event of events) {
    if (event.type === 'playing') {
      if (rebufferStart !== null) {
        rebufferMs += Math.max(0, event.atMs - rebufferStart);
        rebufferStart = null;
      }
      activeStart = event.atMs;
      hasPlayed = true;
    } else if (event.type === 'waiting') {
      if (activeStart !== null) {
        activeMs += Math.max(0, event.atMs - activeStart);
        activeStart = null;
      }
      if (hasPlayed && !event.paused && !event.seeking && !element.ended) {
        if (rebufferStart === null) {
          rebufferStart = event.atMs;
          rebufferCount += 1;
        }
      }
    } else if (event.type === 'pause' || event.type === 'seeking' || event.type === 'ended' || event.type === 'emptied' || event.type === 'abort' || event.type === 'error') {
      if (activeStart !== null) {
        activeMs += Math.max(0, event.atMs - activeStart);
        activeStart = null;
      }
      if (rebufferStart !== null) {
        rebufferMs += Math.max(0, event.atMs - rebufferStart);
        rebufferStart = null;
      }
    }
  }
  const endAt = Math.max(0, ...events.map((event) => event.atMs), element.rvfc.lastAtMs || 0);
  if (activeStart !== null) activeMs += Math.max(0, endAt - activeStart);
  if (rebufferStart !== null) rebufferMs += Math.max(0, endAt - rebufferStart);
  return {
    active_play_ms: Math.round(activeMs),
    rebuffer_ms: Math.round(rebufferMs),
    rebuffer_count: rebufferCount,
    playing_event_count: events.filter((event) => event.type === 'playing').length,
    waiting_event_count: events.filter((event) => event.type === 'waiting').length,
    stalled_event_count: events.filter((event) => event.type === 'stalled').length,
  };
}

function findResourceTiming(urls, reports) {
  for (const item of reports) {
    for (const entry of item.report.resources || []) {
      if (urls.some((url) => url && entry.name === url)) return entry;
    }
  }
  return null;
}

function findFirstFrameAfter(element, playCallAt) {
  const times = element.rvfc.times || [];
  const after = times.find((time) => time >= playCallAt);
  if (after !== undefined) return after;
  if (element.rvfc.firstAtMs !== null && element.rvfc.firstAtMs >= playCallAt) return element.rvfc.firstAtMs;
  return null;
}

function computeElementMetrics(element, context) {
  const { requests, reports } = context;
  const attributed = requests.filter((request) => request.attribution.elementId === element.key);
  const mediaRequests = attributed.filter((request) => request.classification === 'media_payload');
  const manifestRequests = attributed.filter((request) => request.classification === 'manifest');
  const blobLocalRequests = attributed.filter((request) => request.classification === 'blob_local');
  const timeline = playbackTimeline(element);
  const started = hasPlayingEvent(element);
  const resolvedPlayCalls = element.playCalls.filter((call) => call.resolved);
  const playCall = resolvedPlayCalls.length > 0 ? resolvedPlayCalls[0] : element.playCalls[0];
  const playCallAt = playCall ? playCall.atMs : null;
  const firstFrameAt = playCallAt === null ? null : findFirstFrameAfter(element, playCallAt);
  const startupMs = started && firstFrameAt !== null && playCallAt !== null
    ? Math.max(0, firstFrameAt - playCallAt)
    : null;
  const mseBacked = mediaRequests.some((request) => request.attribution.method === 'mse_fetch_hook');
  const blobBacked = Boolean(element.currentSrc && element.currentSrc.startsWith('blob:')) && !mseBacked;
  const blobLocalReadBytes = blobLocalRequests.reduce((sum, request) => sum + request.dataBytes, 0);
  const mediaPayloadBytes = blobBacked ? null : mediaRequests.reduce((sum, request) => sum + request.dataBytes, 0);
  const manifestBytes = manifestRequests.reduce((sum, request) => sum + request.dataBytes, 0);
  const bytesFromCache = mediaRequests.some((request) => request.fromDiskCache || request.servedFromCache)
    || (mediaRequests.length === 0 && started && !blobBacked && !mseBacked && context.cacheSharedUrl);
  const mediaRequestUrls = new Set();
  for (const request of mediaRequests) {
    for (const value of [request.initialUrl, request.url, request.responseUrl]) {
      if (value) mediaRequestUrls.add(absoluteUrl(value));
    }
  }
  const resourceEntry = findResourceTiming([...mediaRequestUrls], reports);
  let dnsMs = null;
  let tcpMs = null;
  let timingSource = null;
  if (resourceEntry) {
    dnsMs = resourceEntry.domainLookupEnd > 0 && resourceEntry.domainLookupStart > 0
      ? Math.round((resourceEntry.domainLookupEnd - resourceEntry.domainLookupStart) * 100) / 100
      : 0;
    tcpMs = resourceEntry.connectEnd > 0 && resourceEntry.connectStart > 0
      ? Math.round((resourceEntry.connectEnd - resourceEntry.connectStart) * 100) / 100
      : 0;
    timingSource = 'resource_timing';
  }
  const firstMediaRequest = mediaRequests.find((request) => request.dataBytes > 0) || mediaRequests[0] || null;
  const firstByteAt = mediaRequests.reduce((min, request) => {
    if (request.firstByteAt === null) return min;
    return min === null || request.firstByteAt < min ? request.firstByteAt : min;
  }, null);
  const lastByteAt = mediaRequests.reduce((max, request) => {
    const end = request.finishedAt || request.failedAt;
    if (!end) return max;
    return max === null || end > max ? end : max;
  }, null);
  let downloadRate = null;
  if (!blobBacked && mediaPayloadBytes !== null && firstByteAt !== null && lastByteAt !== null && lastByteAt > firstByteAt) {
    downloadRate = Math.round((mediaPayloadBytes * 1000 / (lastByteAt - firstByteAt)) * 100) / 100;
  }
  const quality = element.quality || {};
  const presentedDelta = (element.rvfc.lastPresentedFrames || 0) - (element.rvfc.firstPresentedFrames || 0);
  const observedFps = timeline.active_play_ms > 0 && presentedDelta > 0
    ? Math.round((presentedDelta / (timeline.active_play_ms / 1000)) * 100) / 100
    : null;
  const rateChanged = element.rateChanges.some((change) => change.value !== 1) || element.playbackRate !== 1;
  const invalidReasons = [];
  if (rateChanged) invalidReasons.push('playback_rate_changed');
  if (element.doc.visibilityState !== 'visible') invalidReasons.push('document_hidden');
  let state = 'not_started';
  if (element.error) state = 'failed';
  else if (element.playCalls.some((call) => call.rejectedName === 'NotAllowedError') && !started) state = 'blocked';
  else if (started || element.ended) state = 'played';
  const canceled = element.events.some((event) => event.type === 'abort' || event.type === 'emptied')
    && element.events.some((event) => event.type === 'playing');
  const metrics = {
    'video.startup_ms': startupMs === null ? null : Math.round(startupMs * 100) / 100,
    'video.media_payload_bytes': mediaPayloadBytes,
    'video.manifest_bytes': manifestBytes,
    'video.segment_count': mediaRequests.length,
    'video.download_rate_bytes_per_second': downloadRate,
    'video.rebuffer_count': timeline.rebuffer_count,
    'video.rebuffer_ms': timeline.rebuffer_ms,
    'video.active_play_ms': timeline.active_play_ms,
    'video.rebuffer_ratio': timeline.active_play_ms + timeline.rebuffer_ms > 0
      ? Math.round((timeline.rebuffer_ms / (timeline.active_play_ms + timeline.rebuffer_ms)) * 10000) / 10000
      : 0,
    'video.observed_fps': observedFps,
    'video.dropped_frames': quality.droppedVideoFrames === undefined ? null : quality.droppedVideoFrames,
    'video.decoded_frames': quality.totalVideoFrames === undefined ? null : quality.totalVideoFrames,
    'video.duration_ms': Number.isFinite(element.duration) ? Math.round(element.duration * 1000) : null,
    'video.dns_ms': dnsMs,
    'video.tcp_ms': tcpMs,
    'video.http_status': firstMediaRequest ? firstMediaRequest.status : null,
  };
  const missingReasons = [];
  if (element.playCalls.some((call) => call.rejectedName === 'NotAllowedError')) missingReasons.push('autoplay_blocked');
  if ((state === 'blocked' || state === 'failed') && element.rvfc.count === 0) missingReasons.push('no_first_frame');
  if (!element.report.rvfcSupported) missingReasons.push('rvfc_unavailable');
  if (element.doc.visibilityState !== 'visible') missingReasons.push('document_hidden');
  if (blobBacked) missingReasons.push('bytes_unattributed_blob');
  if (context.mseUnattributed) missingReasons.push('bytes_unattributed_mse');
  if (bytesFromCache) missingReasons.push('bytes_from_cache');
  if (attributed.some((request) => request.shared)) missingReasons.push('shared_resource');
  if (canceled && !element.ended) missingReasons.push('canceled_partial');
  if (element.hasMediaKeys) missingReasons.push('drm_protected');
  if (element.error && element.error.code === 4) missingReasons.push('codec_unsupported');
  if (dnsMs === null || tcpMs === null) missingReasons.push('resource_timing_unavailable');
  if (context.windowClosed) missingReasons.push('window_closed');
  return {
    metrics,
    state,
    started,
    ended: element.ended,
    canceled,
    play_success: started && state === 'played',
    startup_evidence: startupMs !== null ? 'rvfc' : (started && element.events.some((event) => event.type === 'loadeddata') ? 'loadeddata' : null),
    first_frame: {
      presented: element.rvfc.count > 0,
      count: element.rvfc.count,
      first_at_ms: element.rvfc.firstAtMs,
      first_media_time: element.rvfc.firstMediaTime,
      first_width: element.rvfc.firstWidth,
      first_height: element.rvfc.firstHeight,
      max_gap_ms: element.rvfc.maxGapMs,
      presented_frames: element.rvfc.lastPresentedFrames,
    },
    timeline,
    attribution: {
      media_requests: mediaRequests.map((request) => ({
        key: request.key,
        initial_url: request.initialUrl,
        response_url: request.responseUrl,
        status: request.status,
        method: request.attribution.method,
        confidence: request.attribution.confidence,
        data_bytes: request.dataBytes,
        final_encoded_bytes: request.finalEncodedDataLength,
        from_cache: request.fromDiskCache || request.servedFromCache,
        range: request.range,
      })),
      manifest_requests: manifestRequests.map((request) => ({
        key: request.key,
        url: request.initialUrl,
        data_bytes: request.dataBytes,
        method: request.attribution.method,
      })),
      blob_local_read_bytes: blobLocalReadBytes,
      blob_backed: blobBacked,
      mse_backed: mseBacked,
      bytes_from_cache: bytesFromCache,
      shared: attributed.some((request) => request.shared),
    },
    timing_source: timingSource,
    validity: invalidReasons.length === 0 ? 'valid' : 'invalid',
    invalid_reasons: invalidReasons,
    missing_reasons: [...new Set(missingReasons)],
    duration_ms: Number.isFinite(element.duration) ? Math.round(element.duration * 1000) : null,
    current_time: element.currentTime,
    playback_rate: element.playbackRate,
    ready_state: element.readyState,
    video_width: element.videoWidth,
    video_height: element.videoHeight,
    label: element.label,
    element_id: element.id,
    element_key: element.key,
    rect: element.rect,
    max_intersection_ratio: element.maxIntersectionRatio,
    ad_marked: isAdMarked(element),
    quality,
    events: element.events,
    seeks: element.seeks,
    play_calls: element.playCalls,
    buffer_ranges: element.buffered,
    dns_tcp_source: timingSource,
  };
}

function serverBytesForMediaRequests(mediaRequests, serverLogs) {
  const used = new Set();
  let total = 0;
  for (const request of mediaRequests) {
    let parsed;
    try {
      parsed = new URL(request.response_url || request.responseUrl || request.initial_url || request.initialUrl);
    } catch (error) {
      continue;
    }
    const index = serverLogs.findIndex((log, candidate) => {
      if (used.has(candidate)) return false;
      if (log.path !== parsed.pathname) return false;
      if (log.query !== parsed.search) return false;
      if (log.host && log.host !== parsed.host) return false;
      if (request.range) return log.range === request.range;
      return true;
    });
    if (index >= 0) {
      used.add(index);
      total += serverLogs[index].bodyBytes;
    }
  }
  return total;
}

function scenarioChecks(scenarioId, analysis) {
  const { primary, primaryMetrics, elements, requests, networkSummary, serverLogs, snapshots, mediaSizes: sizes } = analysis;
  const checks = {};
  const add = (name, pass, detail) => { checks[name] = { pass: Boolean(pass), detail }; };
  const mediaPayloadRequests = requests.filter((request) => request.classification === 'media_payload');
  const blobLocalRequests = requests.filter((request) => request.classification === 'blob_local');
  const nonMediaRequests = requests.filter((request) => request.classification === 'non_media');
  if (scenarioId === 'direct') {
    add('ended', primaryMetrics.ended, `ended=${primaryMetrics.ended}`);
    add('media_bytes_match_file', primaryMetrics.metrics['video.media_payload_bytes'] === sizes['main.mp4'], `payload=${primaryMetrics.metrics['video.media_payload_bytes']} file=${sizes['main.mp4']}`);
    add('cdp_body_matches_server', networkSummary.mediaPayloadBytes === serverLogs.filter((log) => log.path === '/media/main').reduce((sum, log) => sum + log.bodyBytes, 0), `cdp=${networkSummary.mediaPayloadBytes} server=${serverLogs.filter((log) => log.path === '/media/main').reduce((sum, log) => sum + log.bodyBytes, 0)}`);
    add('startup_positive', primaryMetrics.metrics['video.startup_ms'] !== null && primaryMetrics.metrics['video.startup_ms'] > 0, `startup=${primaryMetrics.metrics['video.startup_ms']}`);
    add('observed_fps', primaryMetrics.metrics['video.observed_fps'] !== null && primaryMetrics.metrics['video.observed_fps'] >= 20 && primaryMetrics.metrics['video.observed_fps'] <= 30, `fps=${primaryMetrics.metrics['video.observed_fps']}`);
    add('no_rebuffer', primaryMetrics.metrics['video.rebuffer_count'] === 0, `rebuffer_count=${primaryMetrics.metrics['video.rebuffer_count']}`);
    add('playback_rate_one', primaryMetrics.playback_rate === 1, `rate=${primaryMetrics.playback_rate}`);
  }
  if (scenarioId === 'multi') {
    add('primary_is_main', primary && primary.label === 'main', `primary=${primary && primary.label}`);
    add('main_bytes_match', primaryMetrics.metrics['video.media_payload_bytes'] === sizes['main.mp4'], `main=${primaryMetrics.metrics['video.media_payload_bytes']}`);
    const ad = elements.find((element) => element.label === 'ad');
    const preview = elements.find((element) => element.label === 'preview');
    const hidden = elements.find((element) => element.label === 'hidden');
    add('ad_excluded', ad && ad.metrics['video.media_payload_bytes'] === sizes['ad.webm'], `ad=${ad && ad.metrics['video.media_payload_bytes']} file=${sizes['ad.webm']}`);
    add('preview_excluded', preview && preview.metrics['video.media_payload_bytes'] === sizes['preview.webm'], `preview=${preview && preview.metrics['video.media_payload_bytes']} file=${sizes['preview.webm']}`);
    add('hidden_no_playback', hidden && !hidden.started && hidden.metrics['video.media_payload_bytes'] === 0, `hidden_started=${hidden && hidden.started} hidden_bytes=${hidden && hidden.metrics['video.media_payload_bytes']}`);
    add('primary_attribution_high', primaryMetrics.attribution.media_requests.every((request) => request.confidence === 'high'), JSON.stringify(primaryMetrics.attribution.media_requests.map((request) => request.confidence)));
    add('non_media_excluded', nonMediaRequests.every((request) => request.classification !== 'media_payload'), `non_media=${nonMediaRequests.length}`);
  }
  if (scenarioId === 'stall') {
    add('rebuffer_detected', primaryMetrics.metrics['video.rebuffer_count'] >= 1, `rebuffer_count=${primaryMetrics.metrics['video.rebuffer_count']}`);
    add('rebuffer_duration', primaryMetrics.metrics['video.rebuffer_ms'] >= 1000, `rebuffer_ms=${primaryMetrics.metrics['video.rebuffer_ms']}`);
    add('rvfc_gap', primaryMetrics.first_frame.max_gap_ms >= 500, `max_gap_ms=${primaryMetrics.first_frame.max_gap_ms}`);
    add('startup_positive', primaryMetrics.metrics['video.startup_ms'] !== null && primaryMetrics.metrics['video.startup_ms'] > 0, `startup=${primaryMetrics.metrics['video.startup_ms']}`);
    add('active_play_positive', primaryMetrics.metrics['video.active_play_ms'] > 0, `active_play_ms=${primaryMetrics.metrics['video.active_play_ms']}`);
  }
  if (scenarioId === 'autoplay') {
    const blockedSnapshot = snapshots.find((snapshot) => snapshot.label === 'blocked');
    const blockedElement = blockedSnapshot && findElementInSnapshot(blockedSnapshot, 'main');
    const blockedNetwork = blockedSnapshot ? blockedSnapshot.network : [];
    add('blocked_without_gesture', blockedElement && blockedElement.playCalls.some((call) => call.rejectedName === 'NotAllowedError') && !blockedElement.events.some((event) => event.type === 'playing') && blockedElement.paused, blockedElement ? `rejected=${blockedElement.playCalls.map((call) => call.rejectedName).join(',')} playing=${blockedElement.events.some((event) => event.type === 'playing')} paused=${blockedElement.paused}` : 'no blocked snapshot');
    add('first_frame_while_paused', blockedElement && blockedElement.rvfc.count > 0 && blockedElement.paused, `rvfc=${blockedElement && blockedElement.rvfc.count} paused=${blockedElement && blockedElement.paused}`);
    const blockedMedia = blockedNetwork.filter((request) => request.initialUrl && request.initialUrl.includes('/media/'));
    add('download_before_play', blockedMedia.some((request) => request.dataBytes > 0), `bytes=${blockedMedia.reduce((sum, request) => sum + request.dataBytes, 0)}`);
    add('gesture_play', primaryMetrics.started && primaryMetrics.current_time > 0.1, `started=${primaryMetrics.started} currentTime=${primaryMetrics.current_time}`);
    add('second_play_resolved', primaryMetrics.play_calls.some((call) => call.resolved), `resolved=${primaryMetrics.play_calls.filter((call) => call.resolved).length}`);
  }
  if (scenarioId === 'pause-seek') {
    const playingSnapshot = snapshots.find((snapshot) => snapshot.label === 'playing');
    const pausedSnapshot = snapshots.find((snapshot) => snapshot.label === 'paused');
    const afterSeekSnapshot = snapshots.find((snapshot) => snapshot.label === 'after-seek');
    const playingEl = playingSnapshot && findElementInSnapshot(playingSnapshot, 'main');
    const pausedEl = pausedSnapshot && findElementInSnapshot(pausedSnapshot, 'main');
    const afterSeekEl = afterSeekSnapshot && findElementInSnapshot(afterSeekSnapshot, 'main');
    const seekRequests = afterSeekSnapshot ? afterSeekSnapshot.network.filter((request) => request.initialUrl && request.initialUrl.includes('/media/seek')) : [];
    add('pause_holds_time', playingEl && pausedEl && Math.abs(pausedEl.currentTime - playingEl.currentTime) < 0.1, playingEl && pausedEl ? `delta=${(pausedEl.currentTime - playingEl.currentTime).toFixed(3)}` : 'missing');
    add('pause_stops_frames', playingEl && pausedEl && pausedEl.rvfc.count - playingEl.rvfc.count <= 1, playingEl && pausedEl ? `frames_delta=${pausedEl.rvfc.count - playingEl.rvfc.count}` : 'missing');
    add('seek_position', afterSeekEl && afterSeekEl.currentTime >= 14, `currentTime=${afterSeekEl && afterSeekEl.currentTime}`);
    add('seek_event', afterSeekEl && afterSeekEl.events.some((event) => event.type === 'seeked'), `seeks=${afterSeekEl && afterSeekEl.seeks.length}`);
    add('seek_range_request', seekRequests.some((request) => request.range && /^bytes=\d+/.test(request.range) && Number(request.range.slice(6).split('-')[0]) > 0), JSON.stringify(seekRequests.map((request) => request.range)));
    add('frames_resume', afterSeekEl && afterSeekEl.rvfc.count > (pausedEl ? pausedEl.rvfc.count : 0), `paused_frames=${pausedEl && pausedEl.rvfc.count} after_frames=${afterSeekEl && afterSeekEl.rvfc.count}`);
    add('seek_not_counted_as_rebuffer', primaryMetrics.metrics['video.rebuffer_count'] === 0, `rebuffer_count=${primaryMetrics.metrics['video.rebuffer_count']}`);
  }
  if (scenarioId === 'mse') {
    const element = primary;
    const mediaSource = element && element.report.mediaSources.find((source) => source.elementIds.includes(element.id));
    const appended = mediaSource ? mediaSource.sourceBuffers.reduce((sum, buffer) => sum + buffer.appendedBytes, 0) : 0;
    const expected = sizes['mse/init.mp4'] + sizes['mse/seg-000.m4s'] + sizes['mse/seg-001.m4s'] + sizes['mse/seg-002.m4s'] + sizes['mse/seg-003.m4s'];
    add('media_source_bound', Boolean(mediaSource), `elementIds=${mediaSource && mediaSource.elementIds.join(',')}`);
    add('appended_bytes', appended === expected, `appended=${appended} expected=${expected}`);
    add('network_bytes_match_appended', primaryMetrics.metrics['video.media_payload_bytes'] === appended, `network=${primaryMetrics.metrics['video.media_payload_bytes']} appended=${appended}`);
    add('manifest_separate', primaryMetrics.metrics['video.manifest_bytes'] === sizes['mse/index.m3u8'], `manifest=${primaryMetrics.metrics['video.manifest_bytes']} file=${sizes['mse/index.m3u8']}`);
    add('segment_count', primaryMetrics.metrics['video.segment_count'] === 5, `segments=${primaryMetrics.metrics['video.segment_count']}`);
    add('octet_stream_classified', mediaPayloadRequests.some((request) => request.mimeType === 'application/octet-stream' && request.classification === 'media_payload'), JSON.stringify(mediaPayloadRequests.map((request) => `${requestPath(request)}:${request.mimeType}:${request.classification}`)));
    add('mse_attribution', primaryMetrics.attribution.media_requests.every((request) => request.method === 'mse_fetch_hook'), JSON.stringify(primaryMetrics.attribution.media_requests.map((request) => request.method)));
  }
  if (scenarioId === 'blob') {
    const blobElement = primary;
    const fetchRequest = requests.find((request) => request.classification === 'media_payload' && request.initialUrl && request.initialUrl.includes('/media/main'));
    const blobRequest = blobLocalRequests.find((request) => request.initialUrl && request.initialUrl.startsWith('blob:'));
    const laterSnapshot = snapshots.find((snapshot) => snapshot.label === 'later');
    add('fetch_download_bytes', fetchRequest && fetchRequest.dataBytes === sizes['main.mp4'], `fetch=${fetchRequest && fetchRequest.dataBytes} file=${sizes['main.mp4']}`);
    add('blob_local_not_network', blobRequest && blobRequest.dataBytes === sizes['main.mp4'], `blob_local=${blobRequest && blobRequest.dataBytes}`);
    add('media_payload_null', primaryMetrics.metrics['video.media_payload_bytes'] === null, `value=${primaryMetrics.metrics['video.media_payload_bytes']}`);
    add('blob_reason', primaryMetrics.missing_reasons.includes('bytes_unattributed_blob'), JSON.stringify(primaryMetrics.missing_reasons));
    add('blob_playback', primaryMetrics.started && blobElement.rvfc.count > 0, `started=${primaryMetrics.started} frames=${blobElement.rvfc.count}`);
    add('blob_size', blobElement.report.blobs.some((blob) => blob.size === sizes['main.mp4'] && blob.url === blobElement.currentSrc), JSON.stringify(blobElement.report.blobs.map((blob) => blob.size)));
    const laterMediaCount = laterSnapshot ? laterSnapshot.network.filter((request) => request.initialUrl && (request.initialUrl.includes('/media/') || request.initialUrl.startsWith('blob:'))).length : 0;
    const finalMediaCount = requests.filter((request) => request.initialUrl && (request.initialUrl.includes('/media/') || request.initialUrl.startsWith('blob:'))).length;
    add('later_no_new_network', laterSnapshot && laterMediaCount === finalMediaCount, laterSnapshot ? `later=${laterMediaCount} final=${finalMediaCount}` : 'missing');
  }
  if (scenarioId === 'iframe') {
    const reportItems = snapshots[snapshots.length - 1].reports;
    const targets = new Set(reportItems.map((item) => item.targetId));
    const sessions = new Set(reportItems.map((item) => item.sessionId));
    const origins = new Set(reportItems.map((item) => item.report.doc.origin));
    const mainRequests = mediaPayloadRequests.filter((request) => request.initialUrl && request.initialUrl.includes('/media/main'));
    const requestTargets = new Set(mainRequests.map((request) => request.targetId));
    add('multiple_targets', targets.size >= 2, `targets=${targets.size}`);
    add('multiple_sessions', sessions.size >= 2, `sessions=${sessions.size}`);
    add('multiple_origins', origins.size >= 2, `origins=${origins.size}`);
    add('two_main_requests', mainRequests.length === 2, `count=${mainRequests.length}`);
    add('media_across_targets', requestTargets.size >= 2, `targets=${[...requestTargets].join(',')}`);
    add('unique_request_keys', new Set(requests.map((request) => request.key)).size === requests.length, `keys=${new Set(requests.map((request) => request.key)).size} requests=${requests.length}`);
    add('playback_in_iframes', elements.filter((element) => element.started).length >= 3, `playing=${elements.filter((element) => element.started).length}`);
  }
  if (scenarioId === 'redirect') {
    const redirectRequest = mediaPayloadRequests.find((request) => request.redirects.length > 0);
    add('redirect_observed', Boolean(redirectRequest), redirectRequest ? JSON.stringify(redirectRequest.redirects) : 'none');
    add('bytes_once', primaryMetrics.metrics['video.media_payload_bytes'] === sizes['main.mp4'], `payload=${primaryMetrics.metrics['video.media_payload_bytes']} file=${sizes['main.mp4']}`);
    add('segment_count_one', primaryMetrics.metrics['video.segment_count'] === 1, `segments=${primaryMetrics.metrics['video.segment_count']}`);
    add('redirect_body_zero', serverLogs.filter((log) => log.path === '/media/redirect').every((log) => log.bodyBytes === 0), JSON.stringify(serverLogs.filter((log) => log.path === '/media/redirect').map((log) => log.bodyBytes)));
  }
  if (scenarioId === 'cancel') {
    const canceledRequest = mediaPayloadRequests.find((request) => request.failed || request.canceled);
    add('loading_failed_canceled', canceledRequest && canceledRequest.canceled, canceledRequest ? `${canceledRequest.errorText} canceled=${canceledRequest.canceled}` : 'none');
    add('partial_bytes', canceledRequest && canceledRequest.dataBytes > 0 && canceledRequest.dataBytes < sizes['seek.mp4'], canceledRequest ? `bytes=${canceledRequest.dataBytes} file=${sizes['seek.mp4']}` : 'none');
    add('aborted_event', primary.events.some((event) => event.type === 'abort' || event.type === 'emptied'), JSON.stringify(primary.events.filter((event) => event.type === 'abort' || event.type === 'emptied').map((event) => event.type)));
    add('not_ended', !primaryMetrics.ended, `ended=${primaryMetrics.ended}`);
    add('canceled_flag', primaryMetrics.canceled, `canceled=${primaryMetrics.canceled}`);
    add('server_aborted', serverLogs.some((log) => log.path === '/media/seek' && log.aborted), JSON.stringify(serverLogs.filter((log) => log.path === '/media/seek').map((log) => ({ aborted: log.aborted, bytes: log.bodyBytes }))));
  }
  if (scenarioId === 'cache') {
    const round1 = elements.find((element) => element.label === 'round1');
    const round2 = elements.find((element) => element.label === 'round2');
    const cachedRequests = requests.filter((request) => request.initialUrl && request.initialUrl.includes('/media/cached'));
    add('both_rounds_ended', round1 && round2 && round1.ended && round2.ended, `round1=${round1 && round1.ended} round2=${round2 && round2.ended}`);
    add('single_network_request', cachedRequests.length === 1, `requests=${cachedRequests.length}`);
    add('round1_bytes', round1 && round1.metrics['video.media_payload_bytes'] === sizes['preview.webm'], `round1=${round1 && round1.metrics['video.media_payload_bytes']}`);
    add('round2_cache_bytes', round2 && round2.metrics['video.media_payload_bytes'] === 0 && round2.attribution.bytes_from_cache, `round2=${round2 && round2.metrics['video.media_payload_bytes']} cache=${round2 && round2.attribution.bytes_from_cache}`);
    add('round2_reason', round2 && round2.missing_reasons.includes('bytes_from_cache'), JSON.stringify(round2 && round2.missing_reasons));
    add('server_single_download', serverLogs.filter((log) => log.path === '/media/cached').length === 1, `server=${serverLogs.filter((log) => log.path === '/media/cached').length}`);
  }
  return checks;
}

function findElementInSnapshot(snapshot, label) {
  for (const item of snapshot.reports) {
    const element = item.report.elements.find((candidate) => candidate.label === label);
    if (element) return element;
  }
  return null;
}

export function analyzeScenario(scenario, data) {
  const finalSnapshot = data.snapshots[data.snapshots.length - 1];
  const reports = finalSnapshot.reports;
  const requests = attributeRequests({
    requests: finalSnapshot.network,
    reports,
    elements: collectElements(reports),
    scenarioId: scenario.id,
  });
  const elements = collectElements(reports);
  for (const element of elements) {
    element.metrics = null;
  }
  const primarySelection = selectPrimary(elements);
  let primary = primarySelection.primary;
  const overrideLabel = scenario.id === 'cache' ? 'round2' : null;
  if (overrideLabel) {
    const override = elements.find((element) => element.label === overrideLabel);
    if (override) primary = override;
  }
  const cacheSharedUrl = scenario.id === 'cache';
  const mseUnattributed = reports.some((item) => (item.report.mediaSources || []).some((source) => !source.elementIds || source.elementIds.length === 0))
    && requests.some((request) => request.classification === 'media_payload' && !request.attribution.elementId);
  const context = {
    requests,
    reports,
    scenarioId: scenario.id,
    cacheSharedUrl,
    mseUnattributed,
    windowClosed: false,
  };
  for (const element of elements) {
    const metrics = computeElementMetrics(element, context);
    element.metrics = metrics.metrics;
    element.analysis = metrics;
  }
  for (const request of requests) {
    request.includedInPrimary = Boolean(primary && request.attribution.elementId === primary.key && request.classification === 'media_payload');
  }
  const primaryElement = primary;
  const primaryMetrics = primaryElement ? primaryElement.analysis : null;
  const networkSummary = {
    totalRequests: requests.length,
    totalBytes: requests.reduce((sum, request) => sum + request.dataBytes, 0),
    mediaPayloadBytes: requests.filter((request) => request.classification === 'media_payload').reduce((sum, request) => sum + request.dataBytes, 0),
    manifestBytes: requests.filter((request) => request.classification === 'manifest').reduce((sum, request) => sum + request.dataBytes, 0),
    blobLocalBytes: requests.filter((request) => request.classification === 'blob_local').reduce((sum, request) => sum + request.dataBytes, 0),
    nonMediaBytes: requests.filter((request) => request.classification === 'non_media').reduce((sum, request) => sum + request.dataBytes, 0),
    licenseBytes: requests.filter((request) => request.classification === 'license').reduce((sum, request) => sum + request.dataBytes, 0),
    unknownBytes: requests.filter((request) => request.classification === 'unknown').reduce((sum, request) => sum + request.dataBytes, 0),
    counts: {
      media_payload: requests.filter((request) => request.classification === 'media_payload').length,
      manifest: requests.filter((request) => request.classification === 'manifest').length,
      blob_local: requests.filter((request) => request.classification === 'blob_local').length,
      non_media: requests.filter((request) => request.classification === 'non_media').length,
      license: requests.filter((request) => request.classification === 'license').length,
      unknown: requests.filter((request) => request.classification === 'unknown').length,
    },
  };
  const serverLogs = finalSnapshot.serverLogs;
  const primaryMediaRequests = primaryMetrics ? primaryMetrics.attribution.media_requests : [];
  const serverBytesForPrimary = serverBytesForMediaRequests(primaryMediaRequests, serverLogs);
  const finalValues = primaryMediaRequests.map((request) => request.final_encoded_bytes);
  const allFinalAvailable = finalValues.length > 0 && finalValues.every((value) => value !== null && value !== undefined);
  const primaryFinalEncoded = allFinalAvailable ? finalValues.reduce((sum, value) => sum + value, 0) : null;
  const primaryCdpBodyBytes = primaryMediaRequests.reduce((sum, request) => sum + request.data_bytes, 0);
  const analysis = {
    id: scenario.id,
    title: scenario.title,
    scenarioActions: data.actions || [],
    gesture: data.gesture || null,
    snapshots: data.snapshots.map((snapshot) => ({
      label: snapshot.label,
      at: snapshot.at,
      reportCount: snapshot.reports.length,
      targetIds: [...new Set(snapshot.reports.map((item) => item.targetId))],
      networkRequestCount: snapshot.network.length,
    })),
    primary: primaryElement ? {
      id: primaryElement.key,
      elementId: primaryElement.id,
      label: primaryElement.label,
      currentSrc: primaryElement.currentSrc,
      doc: primaryElement.doc,
      selectionOverride: overrideLabel,
    } : null,
    primarySelection: {
      selected: primarySelection.primary ? primarySelection.primary.label : null,
      score: primarySelection.score,
      ranked: primarySelection.ranked,
      excluded: primarySelection.excluded,
      noEvidence: primarySelection.noEvidence,
      ambiguous: primarySelection.ambiguous,
      overrideLabel,
    },
    primaryMetrics,
    elements: elements.map((element) => ({
      id: element.id,
      key: element.key,
      label: element.label,
      currentSrc: element.currentSrc,
      docUrl: element.doc.url,
      docOrigin: element.doc.origin,
      targetId: element.targetId,
      sessionId: element.sessionId,
      adMarked: isAdMarked(element),
      started: element.analysis.started,
      state: element.analysis.state,
      ended: element.analysis.ended,
      canceled: element.analysis.canceled,
      playback_rate: element.analysis.playback_rate,
      duration_ms: element.analysis.duration_ms,
      metrics: element.analysis.metrics,
      first_frame: element.analysis.first_frame,
      timeline: element.analysis.timeline,
      attribution: element.analysis.attribution,
      missing_reasons: element.analysis.missing_reasons,
      validity: element.analysis.validity,
      invalid_reasons: element.analysis.invalid_reasons,
      events: element.analysis.events,
      seeks: element.analysis.seeks,
      play_calls: element.analysis.play_calls,
      buffer_ranges: element.analysis.buffer_ranges,
      quality: element.analysis.quality,
      dns_tcp_source: element.analysis.dns_tcp_source,
      startup_evidence: element.analysis.startup_evidence,
    })),
    requests: requests.map((request) => ({
      key: request.key,
      sessionId: request.sessionId,
      targetId: request.targetId,
      requestId: request.requestId,
      initialUrl: request.initialUrl,
      url: request.url,
      responseUrl: request.responseUrl,
      type: request.type,
      status: request.status,
      mimeType: request.mimeType,
      range: request.range,
      redirects: request.redirects,
      classification: request.classification,
      excludeReason: request.excludeReason,
      attribution: request.attribution,
      includedInPrimary: request.includedInPrimary,
      shared: request.shared,
      dataBytes: request.dataBytes,
      encodedDataBytes: request.encodedDataBytes,
      finalEncodedDataLength: request.finalEncodedDataLength,
      failed: request.failed,
      canceled: request.canceled,
      errorText: request.errorText,
      fromDiskCache: request.fromDiskCache,
      fromServiceWorker: request.fromServiceWorker,
      servedFromCache: request.servedFromCache,
      startedAt: request.startedAt,
      firstByteAt: request.firstByteAt,
      responseAt: request.responseAt,
      finishedAt: request.finishedAt,
      failedAt: request.failedAt,
    })),
    networkSummary,
    byteReconciliation: {
      primaryCdpBodyBytes,
      primaryCdpFinalEncodedBytes: primaryFinalEncoded,
      primaryServerBodyBytes: serverBytesForPrimary,
      primaryHeaderOverheadBytes: primaryFinalEncoded === null ? null : primaryFinalEncoded - primaryCdpBodyBytes,
      blobLocalReadBytes: primaryMetrics ? primaryMetrics.attribution.blob_local_read_bytes : 0,
      note: 'CDP dataLength 为响应体字节；loadingFinished.encodedDataLength 含响应头，请求未完成时为 null；blob: 请求为本地读取，不计网络字节。',
    },
    serverLogs,
    mediaSizes: {
      'main.mp4': mediaSizes['main.mp4'],
      'preview.webm': mediaSizes['preview.webm'],
      'ad.webm': mediaSizes['ad.webm'],
      'stall.mp4': mediaSizes['stall.mp4'],
      'seek.mp4': mediaSizes['seek.mp4'],
      'mse/index.m3u8': mediaSizes['mse/index.m3u8'],
      'mse/init.mp4': mediaSizes['mse/init.mp4'],
      'mse/seg-000.m4s': mediaSizes['mse/seg-000.m4s'],
      'mse/seg-001.m4s': mediaSizes['mse/seg-001.m4s'],
      'mse/seg-002.m4s': mediaSizes['mse/seg-002.m4s'],
      'mse/seg-003.m4s': mediaSizes['mse/seg-003.m4s'],
    },
    checks: {},
    notes: [],
  };
  analysis.checks = scenarioChecks(scenario.id, {
    primary: primaryElement,
    primaryMetrics,
    elements: elements.map((element) => ({
      ...element,
      metrics: element.metrics,
      started: element.analysis.started,
      ended: element.analysis.ended,
      missing_reasons: element.analysis.missing_reasons,
      attribution: element.analysis.attribution,
      report: element.report,
      play_calls: element.analysis.play_calls,
      events: element.analysis.events,
      currentTime: element.currentTime,
      rvfc: element.rvfc,
      paused: element.paused,
      seeks: element.analysis.seeks,
    })),
    requests,
    networkSummary,
    serverLogs,
    snapshots: data.snapshots,
    mediaSizes,
  });
  if (primaryMetrics) {
    analysis.attempt = {
      status: primaryMetrics.canceled ? 'cancelled' : (primaryMetrics.state === 'failed' || (primaryMetrics.state === 'blocked' && !primaryMetrics.started)) ? 'failed' : 'completed',
      playback: {
        state: primaryMetrics.state,
        play_success: primaryMetrics.play_success,
        ended: primaryMetrics.ended,
        canceled: primaryMetrics.canceled,
        startup_evidence: primaryMetrics.startup_evidence,
      },
      validity: primaryMetrics.validity,
      invalid_reasons: primaryMetrics.invalid_reasons,
      missing_reasons: primaryMetrics.missing_reasons,
    };
  }
  return analysis;
}

export function summarize(results) {
  const format = (value) => (value === null || value === undefined ? '' : value);
  const lines = [];
  lines.push('# 视频采集实验实测结果');
  lines.push('');
  lines.push(`生成时间：${results.generatedAt}`);
  lines.push('');
  lines.push('## 环境');
  lines.push('');
  lines.push(`- Chrome：${results.environment.chrome}`);
  lines.push(`- Node：${results.environment.node}`);
  lines.push(`- ffmpeg：${results.environment.ffmpeg}`);
  lines.push(`- 视口：${results.environment.viewport}；自动播放策略：${results.environment.autoplayPolicy}`);
  lines.push(`- 本地媒体：${Object.entries(results.environment.mediaSizes).map(([name, size]) => `${name}=${size}`).join('，')}`);
  lines.push('');
  lines.push('## 场景结果');
  lines.push('');
  lines.push('| 场景 | 主内容 | state | startup_ms | 媒体载荷字节 | 清单字节 | 段数 | 再缓冲次数 | 再缓冲时长 ms | 活跃播放 ms | 观测 fps | 校验 |');
  lines.push('| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |');
  for (const scenario of results.scenarios) {
    const metrics = scenario.primaryMetrics ? scenario.primaryMetrics.metrics : null;
    const checksPassed = Object.values(scenario.checks || {}).filter((check) => check.pass).length;
    const checksTotal = Object.keys(scenario.checks || {}).length;
    lines.push(`| ${scenario.id} | ${scenario.primary ? scenario.primary.label : '无'} | ${scenario.primaryMetrics ? scenario.primaryMetrics.state : '无'} | ${metrics ? metrics['video.startup_ms'] : ''} | ${metrics ? metrics['video.media_payload_bytes'] : ''} | ${metrics ? metrics['video.manifest_bytes'] : ''} | ${metrics ? metrics['video.segment_count'] : ''} | ${metrics ? metrics['video.rebuffer_count'] : ''} | ${metrics ? metrics['video.rebuffer_ms'] : ''} | ${metrics ? metrics['video.active_play_ms'] : ''} | ${metrics ? metrics['video.observed_fps'] : ''} | ${checksPassed}/${checksTotal} |`);
  }
  lines.push('');
  lines.push('## 校验明细');
  lines.push('');
  for (const scenario of results.scenarios) {
    lines.push(`### ${scenario.id} · ${scenario.title}`);
    lines.push('');
    for (const [name, check] of Object.entries(scenario.checks || {})) {
      lines.push(`- ${check.pass ? '通过' : '失败'} · ${name}：${check.detail}`);
    }
    if (scenario.attempt) {
      lines.push(`- Attempt：status=${scenario.attempt.status}，state=${scenario.attempt.playback.state}，play_success=${scenario.attempt.playback.play_success}，ended=${scenario.attempt.playback.ended}，canceled=${scenario.attempt.playback.canceled}，startup_evidence=${scenario.attempt.playback.startup_evidence}，validity=${scenario.attempt.validity}，missing=${JSON.stringify(scenario.attempt.missing_reasons)}`);
    }
    lines.push('');
  }
  lines.push('## 字节核对');
  lines.push('');
  lines.push('| 场景 | CDP 响应体 | CDP 最终编码长度 | 服务器响应体 | 响应头开销 | blob 本地读取 |');
  lines.push('| --- | --- | --- | --- | --- | --- |');
  for (const scenario of results.scenarios) {
    const bytes = scenario.byteReconciliation;
    lines.push(`| ${scenario.id} | ${format(bytes.primaryCdpBodyBytes)} | ${format(bytes.primaryCdpFinalEncodedBytes)} | ${format(bytes.primaryServerBodyBytes)} | ${format(bytes.primaryHeaderOverheadBytes)} | ${format(bytes.blobLocalReadBytes)} |`);
  }
  lines.push('');
  lines.push('## 请求分类汇总');
  lines.push('');
  lines.push('| 场景 | 请求数 | 媒体载荷 | 清单 | blob 本地 | 非媒体 | 未知 | 总字节 | 媒体字节 | blob 本地字节 | 非媒体字节 |');
  lines.push('| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |');
  for (const scenario of results.scenarios) {
    const summary = scenario.networkSummary;
    lines.push(`| ${scenario.id} | ${summary.totalRequests} | ${summary.counts.media_payload} | ${summary.counts.manifest} | ${summary.counts.blob_local} | ${summary.counts.non_media} | ${summary.counts.unknown} | ${summary.totalBytes} | ${summary.mediaPayloadBytes} | ${summary.blobLocalBytes} | ${summary.nonMediaBytes} |`);
  }
  lines.push('');
  return `${lines.join('\n')}\n`;
}
