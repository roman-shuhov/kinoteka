// How a film travels, in a few short words: the picture that goes out, how fast, how much so far, and how long
// answers take. The server counts what it sends (`flow` in its answers); how far away the server is, is how long
// a question to it took. Shown on the remote of a television and, when asked for, in a corner of the picture.

import { fmt } from './ui.js';
import { t } from './i18n.js';

const CODECS = { h264: 'H.264', hevc: 'HEVC', av1: 'AV1', vp9: 'VP9', vp8: 'VP8', mpeg2video: 'MPEG-2', mpeg4: 'MPEG-4', vc1: 'VC-1' };

/** The picture that goes out: "1080p to 720p", "720p, converted", "Original picture, 1080p H.264" for a film whose
 *  picture is passed on untouched in another wrapping, or "Original, 1080p HEVC" for the file as it is. */
export function picture(now) {
  const { transcode, source } = now || {};
  if (transcode && transcode.copy) {
    const codec = source ? CODECS[source.codec] || String(source.codec || '').toUpperCase() : '';
    return t`Original picture, ${`${transcode.height}p ${codec}`.trim()}`;
  }
  if (transcode) {
    return source && source.height && source.height !== transcode.height
      ? t`${source.height}p to ${transcode.height}p`
      : t`${transcode.height}p, converted`;
  }
  if (!source) return '';
  const codec = CODECS[source.codec] || String(source.codec || '').toUpperCase();
  return t`Original, ${`${source.height}p ${codec}`.trim()}`;
}

/** What has gone out, and how fast it goes now: "5.9 Mbps, 412 MB so far". */
export function gone(flow) {
  if (!flow) return '';
  return flow.bytes ? t`${fmt.rate(flow.kbps)}, ${fmt.bytes(flow.bytes)} so far` : t('Nothing fetched yet');
}

/** What the whole film comes to in this picture: "4.4 GB" for a file as it is, "about 1.6 GB" for a conversion. */
export function whole(flow) {
  if (!flow || !flow.total) return '';
  return flow.estimate ? t`about ${fmt.bytes(flow.total)}` : fmt.bytes(flow.total);
}

/** The most a quality comes to for a film this long: what it sends in a second, for every second. */
export function upTo(kbps, seconds) {
  return kbps > 0 && seconds > 0 ? t`up to ${fmt.bytes(kbps * 125 * seconds)}` : '';
}

/** A wait: "12 ms" or, from a second up, "2.4 s". */
export function wait(ms) {
  return ms < 1000 ? t`${Math.max(1, Math.round(ms))} ms` : t`${(ms / 1000).toFixed(1)} s`;
}

/** A conversion that makes whoever watches wait for it: the last piece took this long to begin. */
export const SLOW_MS = 2000;

/**
 * How far away the server is: the shortest of the last few answers, there and back, in milliseconds. One slow
 * answer says the server was busy, not that it moved.
 */
export function distance() {
  const last = [];
  return {
    add(ms) {
      last.push(ms);
      if (last.length > 5) last.shift();
    },
    get ms() { return last.length ? Math.min(...last) : null; },
  };
}
