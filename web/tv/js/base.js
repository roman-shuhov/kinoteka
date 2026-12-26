/* Kinoteka on a television: the few helpers everything else leans on.
 *
 * Written for old television browsers as much as new ones (LG from 2016,
 * Samsung from 2017): plain ES5, XMLHttpRequest, flexbox. No build step. */
(function () {
  'use strict';

  var KT = window.KT = {};

  // ── What old engines lack ───────────────────────────────────────────────
  if (!String.prototype.trim) {
    String.prototype.trim = function () { return this.replace(/^\s+|\s+$/g, ''); };
  }
  if (!Element.prototype.matches) {
    Element.prototype.matches = Element.prototype.webkitMatchesSelector || Element.prototype.msMatchesSelector;
  }
  KT.closest = function (el, selector) {
    while (el && el.nodeType === 1) {
      if (el.matches(selector)) return el;
      el = el.parentNode;
    }
    return null;
  };
  KT.find = function (list, test) {
    for (var i = 0; i < list.length; i++) if (test(list[i], i)) return list[i];
    return null;
  };
  KT.each = function (list, fn) {
    for (var i = 0; i < (list ? list.length : 0); i++) fn(list[i], i);
  };
  KT.map = function (list, fn) {
    var out = [];
    for (var i = 0; i < (list ? list.length : 0); i++) out.push(fn(list[i], i));
    return out;
  };
  KT.filter = function (list, fn) {
    var out = [];
    for (var i = 0; i < (list ? list.length : 0); i++) if (fn(list[i], i)) out.push(list[i]);
    return out;
  };

  // ── DOM ─────────────────────────────────────────────────────────────────
  /** h('div', {class: 'card'}, child, 'text', [more]) */
  KT.h = function (tag, attrs) {
    var el = document.createElement(tag);
    var k;
    if (attrs) {
      for (k in attrs) {
        if (!attrs.hasOwnProperty(k) || attrs[k] === null || attrs[k] === undefined || attrs[k] === false) continue;
        if (k === 'text') el.textContent = attrs[k];
        else if (k.charAt(0) === '_') el[k] = attrs[k];
        else el.setAttribute(k, attrs[k] === true ? '' : attrs[k]);
      }
    }
    for (var i = 2; i < arguments.length; i++) append(el, arguments[i]);
    return el;
  };
  function append(el, child) {
    if (child === null || child === undefined || child === false) return;
    if (Object.prototype.toString.call(child) === '[object Array]') {
      for (var i = 0; i < child.length; i++) append(el, child[i]);
    } else if (child.nodeType) {
      el.appendChild(child);
    } else {
      el.appendChild(document.createTextNode(String(child)));
    }
  }
  KT.clear = function (el) {
    while (el.firstChild) el.removeChild(el.firstChild);
    return el;
  };
  KT.put = function (el) {
    KT.clear(el);
    for (var i = 1; i < arguments.length; i++) append(el, arguments[i]);
    return el;
  };
  KT.toggle = function (el, name, on) {
    if (on) el.classList.add(name); else el.classList.remove(name);
  };

  // ── What this television remembers ──────────────────────────────────────
  KT.store = {
    get: function (key, fallback) {
      try {
        var raw = window.localStorage.getItem('kt.tv.' + key);
        return raw === null ? fallback : JSON.parse(raw);
      } catch (e) {
        return fallback;
      }
    },
    set: function (key, value) {
      try {
        if (value === null || value === undefined) window.localStorage.removeItem('kt.tv.' + key);
        else window.localStorage.setItem('kt.tv.' + key, JSON.stringify(value));
      } catch (e) { /* a television that keeps nothing still plays */ }
    }
  };

  // ── Where the server is ─────────────────────────────────────────────────
  // Served by the server (/tv/), the pages ask the address they came from. Carried inside an app (Kinoteka for
  // Samsung televisions), they ask the server its first page found: KT.base then says where that is.
  KT.base = '';
  KT.token = null;
  // What lets a page that is not the server's own show its pictures and films: the server tells it (auth/me).
  KT.pass = null;

  /** A server path ("/api/v1/images/3") as an address, a picture at the width asked for. */
  KT.url = function (path, width) {
    if (!path) return '';
    var full = /^https?:/.test(path) ? path : KT.base + path;
    if (width) full += (full.indexOf('?') < 0 ? '?' : '&') + 'w=' + width;
    if (KT.base && KT.pass && full.indexOf(KT.base + '/api/') === 0) full += (full.indexOf('?') < 0 ? '?' : '&') + 'pass=' + KT.pass;
    return full;
  };

  /** One call to the API. Answers a promise of the parsed JSON; a refusal rejects with {status, message, body}. */
  KT.api = function (method, path, body, options) {
    options = options || {};
    return new Promise(function (resolve, reject) {
      var xhr = new XMLHttpRequest();
      var url = /^(\/|https?:)/.test(path) ? KT.url(path) : KT.base + '/api/v1/' + path;
      xhr.open(method, url, true);
      xhr.timeout = options.timeout || 20000;
      xhr.setRequestHeader('Accept', 'application/json');
      if (KT.token && !options.bare) xhr.setRequestHeader('Authorization', 'Bearer ' + KT.token);
      if (KT.base) xhr.setRequestHeader('X-Kinoteka-App', KT.platform.platformId());
      if (body !== undefined && body !== null) xhr.setRequestHeader('Content-Type', 'application/json');
      xhr.onreadystatechange = function () {
        if (xhr.readyState !== 4) return;
        var data = null;
        if (options.text) data = xhr.responseText;
        else {
          try { data = xhr.responseText ? JSON.parse(xhr.responseText) : null; } catch (e) { data = null; }
        }
        if (xhr.status >= 200 && xhr.status < 300) resolve(data);
        else {
          reject({
            status: xhr.status,
            body: data,
            message: xhr.status === 0 ? KT.t('The server does not answer.') : (data && data.error) || (KT.t('The server answered {0}.', xhr.status))
          });
        }
      };
      xhr.send(body !== undefined && body !== null ? JSON.stringify(body) : null);
    });
  };

  // ── Words ───────────────────────────────────────────────────────────────
  // The language chosen in Settings on this television, or else the television's own.
  KT.lang = (function () {
    var kept = KT.store.get('lang', null);
    if (kept === 'en' || kept === 'ru') return kept;
    return /^ru\b/i.test(window.navigator.language || '') ? 'ru' : 'en';
  })();
  KT.words = { ru: {} };
  /** t('Resume {0}', '12:40'): the text in the television's language, English where a line is missing. */
  KT.t = function (text) {
    var out = (KT.words[KT.lang] && KT.words[KT.lang][text]) || text;
    for (var i = 1; i < arguments.length; i++) out = out.split('{' + (i - 1) + '}').join(String(arguments[i]));
    return out;
  };
  /** "3 films": Russian has three forms, English two. forms = [one, few, many] or [one, many]. */
  KT.count = function (n, en, ru) {
    var forms = KT.lang === 'ru' ? ru : en;
    var pick;
    if (KT.lang === 'ru') {
      var d = n % 10, dd = n % 100;
      pick = d === 1 && dd !== 11 ? 0 : (d >= 2 && d <= 4 && (dd < 12 || dd > 14) ? 1 : 2);
    } else {
      pick = n === 1 ? 0 : 1;
    }
    return n + ' ' + forms[pick];
  };

  // ── Time, as a player and a page say it ─────────────────────────────────
  function two(n) { return n < 10 ? '0' + n : String(n); }
  var MONTHS = {
    en: ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'],
    ru: ['января', 'февраля', 'марта', 'апреля', 'мая', 'июня', 'июля', 'августа', 'сентября', 'октября', 'ноября', 'декабря']
  };
  /** A day from "2099-06-01", as people write it: "June 1, 2099", "1 июня 2099". Without Intl, which old sets lack. */
  KT.day = function (iso) {
    var m = /^(\d{4})-(\d{2})-(\d{2})/.exec(iso || '');
    if (!m) return '';
    var month = MONTHS[KT.lang][parseInt(m[2], 10) - 1], day = parseInt(m[3], 10);
    return KT.lang === 'ru' ? day + ' ' + month + ' ' + m[1] : month + ' ' + day + ', ' + m[1];
  };
  /** Whether a day ("2099-06-01") is still to come. */
  KT.ahead = function (iso) {
    var now = new Date();
    return !!iso && iso.slice(0, 10) > now.getFullYear() + '-' + two(now.getMonth() + 1) + '-' + two(now.getDate());
  };
  KT.clock = function (seconds) {
    seconds = Math.max(0, Math.floor(seconds || 0));
    var h = Math.floor(seconds / 3600), m = Math.floor(seconds % 3600 / 60), s = seconds % 60;
    return h > 0 ? h + ':' + two(m) + ':' + two(s) : m + ':' + two(s);
  };
  KT.runtime = function (seconds) {
    var minutes = Math.round((seconds || 0) / 60);
    if (minutes < 1) return '';
    var h = Math.floor(minutes / 60), m = minutes % 60;
    if (h === 0) return KT.t('{0} min', m);
    return m === 0 ? KT.t('{0} h', h) : KT.t('{0} h {1} min', h, m);
  };

  /** Runs `fn` once things have been quiet for `wait` ms. */
  KT.later = function (fn, wait) {
    var timer = null;
    var run = function () {
      var args = arguments;
      if (timer) clearTimeout(timer);
      timer = setTimeout(function () { timer = null; fn.apply(null, args); }, wait);
    };
    run.cancel = function () { if (timer) clearTimeout(timer); timer = null; };
    return run;
  };
})();
