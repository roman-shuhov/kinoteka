// What a film starts with on this device: the sound, the subtitles and the picture chosen under Settings → This
// device, and whether the next episode follows by itself. Kept in this browser and sent nowhere. Each starts at
// what the player did before it could be set: the film's own sound, no subtitles, the film as it is, and the next
// episode straight after the last.
//
// The rules are the apps' (PlayDefaults there) and the television pages' (web/tv/js/prefs.js). Nothing here touches
// the page, so they can be checked by themselves: scripts/web-checks.mjs.

const store = {
  get(key) {
    try { return globalThis.localStorage.getItem(key); } catch { return null; }
  },
  set(key, value) {
    try {
      if (value === null) globalThis.localStorage.removeItem(key);
      else globalThis.localStorage.setItem(key, value);
    } catch { /* storage unavailable: the choice lasts as long as this page */ }
  },
};

/** "The language of the menus", where a language is chosen. */
export const SAME = 'app';
/** When subtitles come on by themselves. */
export const RULES = ['off', 'forced', 'foreign', 'always'];
/** The largest picture to ask for. */
export const QUALITIES = ['auto', '1080', '720', '480'];

export const startPrefs = {
  /** The sound a film starts with: '' for the film's own, 'app' for the menus' language, or a language's two letters. */
  get sound() { return store.get('start-sound') || ''; },
  set sound(v) { store.set('start-sound', v || null); },
  /** When subtitles come on by themselves: 'off', 'forced', 'foreign' (the sound is in another language), 'always'. */
  get subtitles() {
    const v = store.get('start-subtitles');
    return RULES.includes(v) ? v : 'off';
  },
  set subtitles(v) { store.set('start-subtitles', v === 'off' ? null : v); },
  /** Their language: 'app' or two letters. */
  get subtitleLanguage() { return store.get('start-subtitle-language') || SAME; },
  set subtitleLanguage(v) { store.set('start-subtitle-language', !v || v === SAME ? null : v); },
  /** The largest picture a film is asked for: 'auto' (the film as it is, where this browser plays it) or a height. */
  get quality() {
    const v = store.get('start-quality');
    return QUALITIES.includes(v) ? v : 'auto';
  },
  set quality(v) { store.set('start-quality', v === 'auto' ? null : v); },
  /** Whether the next episode follows by itself when one ends: it does until switched off. */
  get next() { return store.get('next-episode') !== '0'; },
  set next(v) { store.set('next-episode', v ? null : '0'); },
};

// ── languages ──
// Files name them in three letters (both of the old sets), people choose them by two.
const THREE = {
  ara: 'ar', bel: 'be', bul: 'bg', ces: 'cs', cze: 'cs', dan: 'da', deu: 'de', ger: 'de', ell: 'el', gre: 'el', eng: 'en',
  spa: 'es', est: 'et', fas: 'fa', per: 'fa', fin: 'fi', fra: 'fr', fre: 'fr', heb: 'he', hin: 'hi', hrv: 'hr', hun: 'hu',
  hye: 'hy', arm: 'hy', ind: 'id', ita: 'it', jpn: 'ja', kat: 'ka', geo: 'ka', kaz: 'kk', kor: 'ko', lit: 'lt', lav: 'lv',
  nld: 'nl', dut: 'nl', nor: 'no', nob: 'no', nno: 'no', pol: 'pl', por: 'pt', ron: 'ro', rum: 'ro', rus: 'ru', slk: 'sk',
  slo: 'sk', srp: 'sr', swe: 'sv', tha: 'th', tur: 'tr', ukr: 'uk', vie: 'vi', zho: 'zh', chi: 'zh', cmn: 'zh', yue: 'zh',
};
const RENAMED = { iw: 'he', in: 'id', nb: 'no', nn: 'no' };
// What a file says when it does not say: undetermined, several, none.
const UNSAID = new Set(['', 'und', 'mul', 'zxx', 'mis', 'unknown', 'null']);

/** The languages offered for the sound and the subtitles, by their two letters: the apps' forty. */
export const OFFERED = ['ar', 'be', 'bg', 'cs', 'da', 'de', 'el', 'en', 'es', 'et', 'fa', 'fi', 'fr', 'he', 'hi', 'hr', 'hu', 'hy', 'id', 'it',
  'ja', 'ka', 'kk', 'ko', 'lt', 'lv', 'nl', 'no', 'pl', 'pt', 'ro', 'ru', 'sk', 'sr', 'sv', 'th', 'tr', 'uk', 'vi', 'zh'];

/**
 * A language as a file or a browser names it ("rus", "RU", "pt-BR", "zh-Hans"), by its two letters; null when it
 * says nothing. A name not known here stays as it is, in small letters, so that it still matches itself.
 */
export function short(code) {
  const base = String(code === null || code === undefined ? '' : code).toLowerCase().split(/[-_]/)[0];
  if (UNSAID.has(base)) return null;
  return THREE[base] || RENAMED[base] || base;
}

/**
 * What this device asks for, with "the menus' language" (`menus`, as i18n's `language()` says it) filled in:
 * `sound` (two letters, or null for the film's own), `rule`, and `subtitles` (two letters).
 */
export function wanted(menus) {
  const said = (kept) => short(kept === SAME ? menus : kept);
  return { sound: startPrefs.sound ? said(startPrefs.sound) : null, rule: startPrefs.subtitles, subtitles: said(startPrefs.subtitleLanguage) || short(menus) || 'en' };
}

/**
 * The sound track a film starts with, by its `ord`; null for the one the file marks as its own, which the server
 * then picks: where no language is asked for, the film has one track, has the language as its own already, or lacks it.
 */
export function startAudio(tracks, language) {
  if (!language || !tracks || tracks.length < 2) return null;
  const own = tracks.find((a) => a.default) || tracks[0];
  if (short(own.language) === language) return null;
  const match = tracks.find((a) => short(a.language) === language);
  return match ? match.ord : null;
}

/**
 * The subtitles that come on by themselves, one of `texts` or null: only those this player shows. `sound` is the
 * language of the track that is heard, where the file says it.
 */
export function startSubtitle(texts, rule, language, sound) {
  if (rule === 'off' || !RULES.includes(rule)) return null;
  const usable = (texts || []).filter((s) => s.supported !== false);
  // A film's signs and foreign lines, in the viewer's language where the film has them so.
  const forced = usable.find((s) => s.forced && short(s.language) === language) || usable.find((s) => s.forced) || null;
  if (rule === 'forced') return forced;
  // Everything that is said, in the viewer's language.
  const inIt = usable.filter((s) => !s.forced && short(s.language) === language);
  const whole = inIt.find((s) => s.default) || inIt[0] || null;
  if (rule === 'always') return whole || forced;
  // A sound track that does not say its language is taken for the viewer's own: most are.
  return sound && sound !== language ? whole || forced : forced;
}

/**
 * The picture a file starts in under a cap ('auto', or a height): as it is where it is no larger; else the largest
 * the server offers that is no larger, or the smallest it offers when none is that small. A server that converts
 * nothing offers none, and the film comes as it is.
 */
export function startQuality(file, cap) {
  const limit = parseInt(cap, 10);
  if (!limit) return 'auto';
  const own = file && file.video && file.video.height;
  if (own && own <= limit) return 'auto';
  const offered = (file && file.qualities) || [];
  const under = offered.filter((q) => q <= limit);
  const pick = under.length ? Math.max(...under) : offered.length ? Math.min(...offered) : 0;
  return pick ? String(pick) : 'auto';
}

/**
 * Among versions that play untouched (largest first), the one to take under a cap: the largest that is no larger
 * than it, so that a film kept in two sizes is not made smaller from the large one; else the largest.
 */
export function fitVersion(untouched, cap) {
  const limit = parseInt(cap, 10);
  return (limit && untouched.find((f) => f.video && f.video.height <= limit)) || untouched[0] || null;
}

/**
 * The subtitles to go on with in another file (the next episode) after some were chosen by hand in the last one:
 * `chosen` is null where they were switched off, or the track that was chosen. Those in the same language, forced
 * or not as that one was; null where the file has none.
 */
export function sameSubtitle(texts, chosen) {
  if (!chosen) return null;
  const usable = (texts || []).filter((s) => s.supported !== false);
  const lang = short(chosen.language);
  const inIt = usable.filter((s) => short(s.language) === lang);
  return inIt.find((s) => !!s.forced === !!chosen.forced) || inIt[0] || null;
}
