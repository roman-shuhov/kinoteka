/* What this television is set to (Settings): the language of the sound and of the subtitles a film starts with,
 * the theme music of a title's page, and whether the next episode starts by itself. Kept on the television,
 * sent nowhere. Each starts at what the pages did before it could be set. */
(function () {
  'use strict';
  var KT = window.KT;

  // ── Languages ───────────────────────────────────────────────────────────
  // Files name them in three letters (both of the old sets), people choose them by two. Old sets have no Intl to
  // name them, so the names are here, in the two languages the pages speak.
  var NAMES = {
    ar: ['Arabic', 'Арабский'], be: ['Belarusian', 'Белорусский'], bg: ['Bulgarian', 'Болгарский'], cs: ['Czech', 'Чешский'],
    da: ['Danish', 'Датский'], de: ['German', 'Немецкий'], el: ['Greek', 'Греческий'], en: ['English', 'Английский'],
    es: ['Spanish', 'Испанский'], et: ['Estonian', 'Эстонский'], fa: ['Persian', 'Персидский'], fi: ['Finnish', 'Финский'],
    fr: ['French', 'Французский'], he: ['Hebrew', 'Иврит'], hi: ['Hindi', 'Хинди'], hr: ['Croatian', 'Хорватский'],
    hu: ['Hungarian', 'Венгерский'], hy: ['Armenian', 'Армянский'], id: ['Indonesian', 'Индонезийский'], it: ['Italian', 'Итальянский'],
    ja: ['Japanese', 'Японский'], ka: ['Georgian', 'Грузинский'], kk: ['Kazakh', 'Казахский'], ko: ['Korean', 'Корейский'],
    lt: ['Lithuanian', 'Литовский'], lv: ['Latvian', 'Латышский'], nl: ['Dutch', 'Нидерландский'], no: ['Norwegian', 'Норвежский'],
    pl: ['Polish', 'Польский'], pt: ['Portuguese', 'Португальский'], ro: ['Romanian', 'Румынский'], ru: ['Russian', 'Русский'],
    sk: ['Slovak', 'Словацкий'], sr: ['Serbian', 'Сербский'], sv: ['Swedish', 'Шведский'], th: ['Thai', 'Тайский'],
    tr: ['Turkish', 'Турецкий'], uk: ['Ukrainian', 'Украинский'], vi: ['Vietnamese', 'Вьетнамский'], zh: ['Chinese', 'Китайский']
  };
  var THREE = {
    ara: 'ar', bel: 'be', bul: 'bg', ces: 'cs', cze: 'cs', dan: 'da', deu: 'de', ger: 'de', ell: 'el', gre: 'el', eng: 'en',
    spa: 'es', est: 'et', fas: 'fa', per: 'fa', fin: 'fi', fra: 'fr', fre: 'fr', heb: 'he', hin: 'hi', hrv: 'hr', hun: 'hu',
    hye: 'hy', arm: 'hy', ind: 'id', ita: 'it', jpn: 'ja', kat: 'ka', geo: 'ka', kaz: 'kk', kor: 'ko', lit: 'lt', lav: 'lv',
    nld: 'nl', dut: 'nl', nor: 'no', nob: 'no', nno: 'no', pol: 'pl', por: 'pt', ron: 'ro', rum: 'ro', rus: 'ru', slk: 'sk',
    slo: 'sk', srp: 'sr', swe: 'sv', tha: 'th', tur: 'tr', ukr: 'uk', vie: 'vi', zho: 'zh', chi: 'zh', cmn: 'zh', yue: 'zh'
  };
  var RENAMED = { iw: 'he', 'in': 'id', nb: 'no', nn: 'no' };
  // What a file says when it does not say: undetermined, several, none.
  var UNSAID = { '': 1, und: 1, mul: 1, zxx: 1, mis: 1, unknown: 1 };

  var L = KT.languages = {
    /** A language as a file names it ("rus", "RU", "pt-BR"), by its two letters; null when it says nothing. A name
     *  not known here stays as it is, in small letters, so that it still matches itself. */
    short: function (code) {
      var base = String(code === null || code === undefined ? '' : code).toLowerCase().split(/[-_]/)[0];
      if (UNSAID[base]) return null;
      return (THREE.hasOwnProperty(base) && THREE[base]) || (RENAMED.hasOwnProperty(base) && RENAMED[base]) || base;
    },
    /** Its name in the pages' language. */
    name: function (code) {
      var names = NAMES.hasOwnProperty(code) ? NAMES[code] : null;
      return names ? names[KT.lang === 'ru' ? 1 : 0] : code;
    },
    /** The languages offered, by name. */
    choices: function () {
      var out = [];
      for (var code in NAMES) if (NAMES.hasOwnProperty(code)) out.push({ code: code, name: L.name(code) });
      return out.sort(function (a, b) { return a.name < b.name ? -1 : (a.name > b.name ? 1 : 0); });
    }
  };

  // ── The settings ────────────────────────────────────────────────────────
  var P = KT.prefs = {
    /** The pages' language: null for the television's own, or 'en' / 'ru'. */
    lang: function () {
      var kept = KT.store.get('lang', null);
      return kept === 'en' || kept === 'ru' ? kept : null;
    },
    /** The sound a film starts with: 'last' (the language last chosen while watching, as before there were
     *  settings), 'own' (the track the file marks as its own), 'app' (the pages' language), or two letters. */
    sound: function () { return String(KT.store.get('sound.pref', 'last')); },
    /** When subtitles come on by themselves: 'last' (in the language last chosen while watching, as before), 'off',
     *  'forced', 'foreign' (when the sound is in another language), 'always'. */
    subs: function () { return String(KT.store.get('subs.pref', 'last')); },
    /** Their language, for the rules that have one: 'app' or two letters. */
    subsLang: function () { return String(KT.store.get('subs.lang', 'app')); },
    /** The largest picture a film is asked for: 'auto' (the film as it is, where the television plays it), or a
     *  height the server makes a larger film smaller to. */
    quality: function () {
      var kept = String(KT.store.get('quality', 'auto'));
      return P.qualities.indexOf(kept) >= 0 ? kept : 'auto';
    },
    qualities: ['auto', '1080', '720', '480'],
    /** Whether a title's page plays its theme quietly as it opens. */
    theme: function () { return KT.store.get('theme', false) === true; },
    /** Whether the next episode starts by itself when one ends. */
    next: function () { return KT.store.get('next', false) === true; }
  };

  function wanted(kept) {
    return kept === 'app' ? KT.lang : L.short(kept);
  }

  KT.starts = {
    /** The position of the sound track a film starts with, or null for the one the file marks as its own. */
    audio: function (tracks) {
      var pref = P.sound(), i;
      if (pref === 'own' || !tracks || tracks.length < 2) return null;
      var lang = pref === 'last' ? L.short(KT.store.get('sound', null)) : wanted(pref);
      if (!lang) return null;
      var own = 0;
      for (i = 0; i < tracks.length; i++) if (tracks[i]['default']) { own = i; break; }
      if (L.short(tracks[own].language) === lang) return null;
      for (i = 0; i < tracks.length; i++) if (L.short(tracks[i].language) === lang) return i;
      return null;
    },
    /** The subtitles that come on by themselves, if any: only ones this television can show. `sound` is the
     *  language of the track that is heard, where the file says it. */
    subtitle: function (texts, sound) {
      var usable = KT.filter(texts || [], function (s) { return s.supported !== false; });
      var pref = P.subs();
      if (pref === 'off') return null;
      if (pref === 'last') {
        var liked = KT.store.get('subs', null);
        return liked ? KT.find(usable, function (s) { return s.language === liked; }) : null;
      }
      var lang = wanted(P.subsLang()) || KT.lang;
      // A film's signs and foreign lines, in the viewer's language where the film has them so.
      var forced = KT.find(usable, function (s) { return s.forced && L.short(s.language) === lang; }) ||
        KT.find(usable, function (s) { return s.forced; });
      // Everything that is said, in the viewer's language.
      var inIt = KT.filter(usable, function (s) { return !s.forced && L.short(s.language) === lang; });
      var whole = KT.find(inIt, function (s) { return s['default']; }) || inIt[0] || null;
      if (pref === 'always') return whole || forced;
      // A sound track that does not say its language is taken for the viewer's own: most are.
      if (pref === 'foreign') return sound && sound !== lang ? (whole || forced) : forced;
      return forced;
    },
    /** The picture a file starts in: as it is where it is no larger than Settings ask for; else the largest the
     *  server offers that is no larger, or the smallest it offers when none is that small. The apps' rule. A server
     *  that converts nothing offers none, and the film comes as it is. */
    quality: function (file) {
      var limit = parseInt(P.quality(), 10);
      if (!limit) return 'auto';
      var own = file && file.video && file.video.height;
      if (own && own <= limit) return 'auto';
      var offered = (file && file.qualities) || [], under = 0, least = 0;
      for (var i = 0; i < offered.length; i++) {
        if (offered[i] <= limit && offered[i] > under) under = offered[i];
        if (!least || offered[i] < least) least = offered[i];
      }
      return under || least ? String(under || least) : 'auto';
    }
  };

  // ── Theme music ─────────────────────────────────────────────────────────
  // One player for the pages. A theme starts softly as a title's or a collection's page opens, where Settings ask
  // for it, and stops when the page is left or a film starts.
  var audio = null, fade = null, playing = null;
  var QUIET = 0.35;

  KT.music = {
    /** Starts the theme at `path` softly. Nothing where Settings do not ask for it, or it is the one playing. */
    quietly: function (path) {
      if (!path || !P.theme() || playing === path) return;
      KT.music.stop();
      try {
        audio = new window.Audio();
      } catch (e) {
        audio = null;
        return;
      }
      playing = path;
      var mine = audio;
      mine.preload = 'auto';
      mine.volume = 0;
      mine.src = KT.url(path);
      mine.onerror = function () { if (audio === mine) KT.music.stop(); };
      mine.onended = function () { if (audio === mine) KT.music.stop(); };
      var rise = function () {
        if (audio !== mine) return;
        fade = setInterval(function () {
          if (audio !== mine) return;
          mine.volume = Math.min(QUIET, mine.volume + 0.025);
          if (mine.volume >= QUIET) { clearInterval(fade); fade = null; }
        }, 120);
      };
      var going;
      try { going = mine.play(); } catch (e2) { going = null; }
      // A browser that keeps sound back until something is pressed says so, and the page stays silent.
      if (going && going.then) going.then(rise, function () { if (audio === mine) KT.music.stop(); });
      else rise();
    },
    stop: function () {
      if (fade) clearInterval(fade);
      fade = null;
      var old = audio;
      audio = null;
      playing = null;
      if (!old) return;
      old.onerror = null;
      old.onended = null;
      try { old.pause(); old.removeAttribute('src'); old.load(); } catch (e) { /* already gone */ }
    },
    /** What plays now, by its address; null when nothing does. */
    playing: function () { return playing; },
    /** How it is going, for whoever checks the pages: where the track is, and how loud. */
    state: function () {
      return audio ? { path: playing, time: audio.currentTime, volume: audio.volume, paused: audio.paused } : null;
    }
  };

  /** A title's theme among its music, by its address; null where it has none. */
  KT.themeOf = function (item) {
    var track = KT.find((item && item.music) || [], function (m) { return m.extra_type === 'theme'; });
    return track ? '/api/v1/files/' + track.id + '/stream' : null;
  };
})();
