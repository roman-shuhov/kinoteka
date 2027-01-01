/* The pieces pages are made of: tiles, buttons, lists to choose from, and the pile of pages itself. */
(function () {
  'use strict';
  var KT = window.KT, h = KT.h, t = KT.t, F = KT.focus;

  // ── Pages ───────────────────────────────────────────────────────────────
  // A page: {el, start(), again(), stop(), leave(), onKey, onBack, onEdge}. Pages pile up; Back takes the top one
  // away. `leave` is for a page that plays: the app went into the background.
  var nav = KT.nav = { stack: [] };
  var app = function () { return document.getElementById('app'); };

  nav.open = function (page) {
    var under = nav.stack[nav.stack.length - 1];
    if (under) under.el.classList.add('under');
    // A page's theme does not play on under the page that covers it, least of all under a film. (The apps' first
    // page shares this file without the music: there is none to stop there.)
    if (KT.music) KT.music.stop();
    nav.stack.push(page);
    app().appendChild(page.el);
    page.layer = F.push(page.el, {
      onKey: page.onKey,
      onEdge: page.onEdge,
      onBack: function () {
        if (page.onBack && page.onBack() === true) return;
        nav.back();
      }
    });
    if (page.start) page.start();
    return page;
  };

  nav.back = function () {
    if (nav.stack.length < 2) {
      // An LG set asks by itself ("Do you want to exit the app?") when an app leaves with Back, so the app does
      // not ask first: asking twice is what the set showed when both did.
      if (KT.platform.name === 'webos' && window.PalmSystem) {
        KT.platform.exit();
        return;
      }
      KT.ask(t('Leave Kinoteka?'), [t('Stay'), t('Leave')]).then(function (answer) {
        if (answer === 1) KT.platform.exit();
      });
      return;
    }
    var page = nav.stack.pop();
    if (KT.music) KT.music.stop();
    if (page.stop) page.stop();
    F.pop(page.layer);
    page.el.parentNode.removeChild(page.el);
    var now = nav.stack[nav.stack.length - 1];
    now.el.classList.remove('under');
    if (!F.current) F.first();
    if (now.again) now.again();
  };

  // Kinoteka's own app put into the background (the set's Home key, another app) lets go of the film it was playing,
  // as Back does, and is on the film's page when it comes back: Samsung asks this of every app, and a set gives the
  // player to whatever is in front. A list open over the film goes first.
  document.addEventListener('visibilitychange', function () {
    var page = nav.stack[nav.stack.length - 1];
    if (!document.hidden || !KT.base || !page || !page.leave) return;
    for (var tries = 0; tries < 5; tries++) {
      var over = F.layers[F.layers.length - 1];
      if (!over || over === page.layer || !over.onBack) break;
      over.onBack();
    }
    page.leave();
  });

  // The set lost its network, or found it again: said once each, over whatever is shown.
  KT.platform.onNetwork(function (there) {
    KT.say(there ? t('The network is back.') : t('The television is not connected to the network.'));
  });

  /** Takes every page away and starts over with this one. */
  nav.reset = function (page) {
    if (KT.music) KT.music.stop();
    while (nav.stack.length) {
      var old = nav.stack.pop();
      if (old.stop) old.stop();
      F.pop(old.layer);
      if (old.el.parentNode) old.el.parentNode.removeChild(old.el);
    }
    return nav.open(page);
  };

  /** A page that slides: `inner` holds what scrolls under whatever is appended to `el` before `view`. */
  KT.page = function (name) {
    var inner = h('div', { 'class': 'inner' });
    var view = h('div', { 'class': 'view' }, inner);
    var el = h('div', { 'class': 'page ' + name }, view);
    return { el: el, view: view, inner: inner };
  };

  // ── Buttons ─────────────────────────────────────────────────────────────
  KT.button = function (label, act, kind) {
    var el = h('div', { 'class': 'btn f' + (kind ? ' ' + kind : ''), role: 'button' }, label);
    el._act = act;
    return el;
  };

  // ── Tiles ───────────────────────────────────────────────────────────────
  function art(src, width, title, alt) {
    if (!src) return h('div', { 'class': 'blank' }, title || '');
    var img = h('img', { src: KT.url(src, width), alt: alt || '' });
    // A picture that does not come leaves the title in its place.
    img.onerror = function () {
      if (img.parentNode) img.parentNode.replaceChild(h('div', { 'class': 'blank' }, title || ''), img);
    };
    return img;
  }

  function progress(state) {
    if (!state || state.played || !state.duration || !state.position) return null;
    var part = Math.max(2, Math.min(100, Math.round(100 * state.position / state.duration)));
    return h('div', { 'class': 'prog' }, h('i', { style: 'width:' + part + '%' }));
  }

  /** The storage services a title may be kept with: what each is called, and the letter its mark carries. */
  var SERVICES = { dropbox: ['Dropbox', 'D'] };

  /** Where a title is kept, when that is not the server's own disks: a small cloud in the bottom left corner of its
   *  picture, with the service's first letter. */
  KT.from = function (it) {
    var service = it && it.source && SERVICES[it.source];
    return service ? h('div', { 'class': 'from ' + it.source, title: t('Kept with {0}', service[0]) }, h('b', {}, service[1])) : null;
  };

  /** A film, a show, or a series of films standing for all of them. */
  KT.tile = function (it, act, grouped) {
    var series = grouped && it.series ? it.series : null;
    var title = series ? series.name : it.title;
    var sub = series ? KT.count(series.count, ['film', 'films'], ['фильм', 'фильма', 'фильмов'])
      : (it.kind === 'show' && it.unplayed ? KT.count(it.unplayed, ['new episode', 'new episodes'], ['новая серия', 'новые серии', 'новых серий'])
        : (it.year || ''));
    // A film pinned from the release calendar: greyed, saying that only its trailers and extras are here.
    var pinned = !series && it.wanted;
    var el = h('div', { 'class': 'tile f' + (pinned ? ' wanted' : ''), role: 'button', 'aria-label': title },
      h('div', { 'class': 'art' },
        art(it.images && (it.images.poster || it.images.thumb), 320, title),
        series ? h('div', { 'class': 'stack' }, String(series.count)) : null,
        it.state && it.state.played ? h('div', { 'class': 'seen' }) : null,
        series ? null : KT.from(it),
        !series && it.locked ? h('div', { 'class': 'lock', title: t('Asks for the PIN') }) : null,
        pinned ? KT.wantedBadge(it) : null,
        progress(it.state)),
      h('div', { 'class': 'name' }, title),
      h('div', { 'class': 'sub' }, String(sub)));
    el._act = function () { act(it, el); };
    el._item = it;
    return el;
  };

  /** On a pinned film's poster: "Trailers only", and the day it comes out or came out; on a pinned show's, the day it
   *  starts or started. */
  KT.wantedBadge = function (it) {
    var day = KT.day(it.release_date), coming = KT.ahead(it.release_date), show = it.kind === 'show';
    return h('div', { 'class': 'wanted-badge' + (coming ? ' coming' : '') }, h('b', {}, t('Trailers only')),
      day ? h('span', {}, coming ? t(show ? 'Starts {0}' : 'Comes out {0}', day) : t(show ? 'Started {0}' : 'Out {0}', day)) : null);
  };

  /** A wide tile: an episode, an extra, something to go on with. */
  KT.wide = function (options, act) {
    var el = h('div', { 'class': 'wide f', role: 'button', 'aria-label': options.title },
      h('div', { 'class': 'art' },
        art(options.image, 480, options.title),
        options.badge ? h('div', { 'class': 'badge' }, options.badge) : null,
        options.seen ? h('div', { 'class': 'seen' }) : null,
        progress(options.state)),
      h('div', { 'class': 'name' }, options.title),
      h('div', { 'class': 'sub' }, options.sub || ''));
    el._act = function () { act(el); };
    return el;
  };

  /** A collection: its own poster, a studio's logo, a person's portrait, or up to four of its films. */
  KT.collectionTile = function (c, act) {
    var picture;
    if (c.kind === 'studio' && c.logo) {
      picture = h('div', { 'class': 'art logo' }, art(c.logo, 320, c.name));
    } else if (c.poster) {
      picture = h('div', { 'class': 'art' }, art(c.poster, 320, c.name));
    } else {
      var covers = KT.filter(c.covers || [], function (src) { return !!src; }).slice(0, 4);
      picture = h('div', { 'class': 'art quad n' + covers.length },
        covers.length ? KT.map(covers, function (src) { return art(src, 160, ''); }) : h('div', { 'class': 'blank' }, c.name));
    }
    // All of its films are kept with one storage service.
    var from = KT.from(c);
    if (from) picture.appendChild(from);
    var el = h('div', { 'class': 'tile f', role: 'button', 'aria-label': c.name },
      picture,
      h('div', { 'class': 'name' }, c.name),
      h('div', { 'class': 'sub' }, KT.count(c.count, ['film', 'films'], ['фильм', 'фильма', 'фильмов'])));
    el._act = function () { act(c, el); };
    return el;
  };

  /** A row that slides sideways under a heading. */
  KT.row = function (title, tiles, note) {
    // A row is entered where it was left, and the first time at its start.
    if (tiles.length) tiles[0].classList.add('lead');
    var track = h('div', { 'class': 'track fg' }, tiles);
    return h('div', { 'class': 'part' },
      title ? h('h2', {}, title, note ? h('span', { 'class': 'note' }, note) : null) : null,
      h('div', { 'class': 'row' }, track));
  };

  // ── Over the page ───────────────────────────────────────────────────────
  var spinner = null, waits = 0;
  /** Shows that something is on its way, after a moment (a quick answer never flashes it). */
  KT.busy = function (on) {
    waits = Math.max(0, waits + (on ? 1 : -1));
    if (!spinner) {
      spinner = h('div', { 'class': 'busy' }, h('i', {}));
      document.body.appendChild(spinner);
    }
    KT.toggle(spinner, 'show', waits > 0);
  };

  var toast = null, toastTimer = null;
  /** A line at the foot of the screen for a few seconds. */
  KT.say = function (text) {
    if (!toast) {
      toast = h('div', { 'class': 'toast' });
      document.body.appendChild(toast);
    }
    KT.put(toast, h('span', {}, text));
    toast.classList.add('show');
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { toast.classList.remove('show'); }, 4200);
  };

  /** A list to choose from. options: [{label, note, value, on}]. Answers the value, or undefined when left by Back. */
  KT.pick = function (title, options) {
    return new Promise(function (resolve) {
      var list = h('div', { 'class': 'inner' });
      var sheet = h('div', { 'class': 'sheet' }, h('h2', {}, title), h('div', { 'class': 'view' }, list));
      var veil = h('div', { 'class': 'veil' }, sheet);
      var layer;
      var done = function (value) {
        F.pop(layer);
        document.body.removeChild(veil);
        resolve(value);
      };
      var first = null;
      KT.each(options, function (o) {
        var row = h('div', { 'class': 'opt f' + (o.on ? ' picked' : '') },
          h('span', { 'class': 'label' }, o.label), o.note ? h('span', { 'class': 'note' }, o.note) : null);
        row._act = function () { done(o.value); };
        if (o.on) first = row;
        list.appendChild(row);
      });
      document.body.appendChild(veil);
      layer = F.push(veil, { onBack: function () { done(undefined); } });
      if (!F.set(first)) F.first(veil);
    });
  };

  /** A question with a few answers. Answers the position of the one chosen; Back is the first. With `auto`
   *  ({seconds, answer, says}) it answers itself once the seconds have run out, saying meanwhile how many are left
   *  (`says(left)`), and the remote starts on that answer. */
  KT.ask = function (text, answers, detail, auto) {
    return new Promise(function (resolve) {
      var buttons = h('div', { 'class': 'answers fg' });
      var said = detail || auto ? h('p', {}, auto ? auto.says(auto.seconds) : detail) : null;
      var box = h('div', { 'class': 'sheet ask' }, h('h2', {}, text), said, buttons);
      var veil = h('div', { 'class': 'veil' }, box);
      var layer, timer = null, left = auto ? auto.seconds : 0, answered = false;
      var done = function (i) {
        if (answered) return;
        answered = true;
        if (timer) clearInterval(timer);
        F.pop(layer);
        document.body.removeChild(veil);
        resolve(i);
      };
      var made = KT.map(answers, function (label, i) {
        var b = KT.button(label, function () { done(i); }, i === answers.length - 1 ? 'primary' : '');
        buttons.appendChild(b);
        return b;
      });
      document.body.appendChild(veil);
      layer = F.push(veil, { onBack: function () { done(0); } });
      if (!auto || !F.set(made[auto.answer])) F.first(veil);
      if (auto) {
        timer = setInterval(function () {
          left -= 1;
          if (left <= 0) done(auto.answer);
          else said.textContent = auto.says(left);
        }, 1000);
      }
    });
  };

  /** The adult PIN, asked for with the remote: a pad of digits, or the remote's own number keys. Back takes away the
   *  last digit, and leaves once there is none. `unlock(pin)` answers a promise that fails where it is not the PIN.
   *  Answers whether it took it. */
  KT.askPin = function (text, unlock) {
    return new Promise(function (resolve) {
      var code = '';
      var busy = false;
      var dots = h('div', { 'class': 'pin-dots' });
      var said = h('p', { 'class': 'pin-said' });
      var pad = h('div', { 'class': 'pin-pad fg' });
      var veil, layer;
      function paint() {
        KT.put(dots);
        for (var i = 0; i < Math.max(4, code.length); i++) dots.appendChild(h('i', { 'class': i < code.length ? 'on' : '' }));
      }
      function done(ok) {
        document.removeEventListener('keydown', digits, true);
        F.pop(layer);
        document.body.removeChild(veil);
        resolve(ok);
      }
      function type(d) {
        if (busy || code.length >= 8) return;
        code += d;
        said.textContent = '';
        paint();
      }
      function erase() {
        code = code.slice(0, -1);
        paint();
      }
      function send() {
        if (busy || code.length < 4) return;
        busy = true;
        unlock(code).then(function () {
          busy = false;
          done(true);
        }, function (err) {
          busy = false;
          code = '';
          paint();
          said.textContent = err && err.status === 403 ? t('That is not the PIN.') : (err && err.message) || '';
        });
      }
      // A remote's number keys, and a keyboard's: they type, whatever is picked out on the pad.
      function digits(e) {
        var k = e.keyCode;
        var d = k >= 48 && k <= 57 ? k - 48 : k >= 96 && k <= 105 ? k - 96 : -1;
        if (d < 0) return;
        e.preventDefault();
        e.stopPropagation();
        type(String(d));
      }
      KT.each(['1', '2', '3', '4', '5', '6', '7', '8', '9'], function (d) {
        pad.appendChild(KT.button(d, function () { type(d); }));
      });
      var back = KT.button('\u232b', erase);
      back.setAttribute('aria-label', t('Delete'));
      pad.appendChild(back);
      pad.appendChild(KT.button('0', function () { type('0'); }));
      pad.appendChild(KT.button(t('OK'), send, 'primary'));
      veil = h('div', { 'class': 'veil' }, h('div', { 'class': 'sheet pin' }, h('h2', {}, text), dots, pad, said));
      paint();
      document.body.appendChild(veil);
      document.addEventListener('keydown', digits, true);
      layer = F.push(veil, { onBack: function () { if (code) erase(); else done(false); } });
      F.first(veil);
    });
  };

  /** A whole page of one message, with what to do about it. */
  KT.messagePage = function (title, text, buttons) {
    var p = KT.page('message');
    var row = h('div', { 'class': 'answers fg' });
    KT.each(buttons || [], function (b, i) { row.appendChild(KT.button(b.label, b.act, i === 0 ? 'primary first' : '')); });
    KT.put(p.inner, h('div', { 'class': 'mark' }), h('h1', {}, title), text ? h('p', {}, text) : null, row);
    return { el: p.el, start: function () { F.first(); } };
  };
})();
