/* Live television and the provider's library on a television: channels as tiles, tuned in at a press and stepped
 * through with up and down, as a set's own channels are; the provider's films and series, played and gone on with.
 * A television watches at home, so nothing here is about being away. */
(function () {
  'use strict';
  var KT = window.KT, h = KT.h, t = KT.t, F = KT.focus;

  // ── A stream's player ───────────────────────────────────────────────────
  /**
   * Plays what the server streams for this television: a channel (o.live, with o.channels and o.index to step
   * through) or a film of the provider's library (o.start: where to begin; o.duration). o.tune(force, index) asks the
   * server and answers its play: `url`, `method`, and what o.keep and o.leave need. o.keep(play, at, length) runs
   * every few seconds while it plays (a channel's state, which also says somebody watches; a film's place), and may
   * answer the play again; o.leave(play, at, length) lets it go, before the next channel is asked for.
   */
  KT.streamPage = function (o) {
    var video = h('video', { preload: 'auto' });
    var name = h('h1', {}, o.title || ''), line = h('p', {}, o.sub || '');
    var fill = h('i', { 'class': 'fill' }), knob = h('i', { 'class': 'knob' });
    var seek = o.live ? null : h('div', { 'class': 'seek f first' }, h('div', { 'class': 'rail' }, fill, knob));
    var now = h('span', { 'class': 'now' }, '0:00'), whole = h('span', { 'class': 'whole' }, '');
    var several = o.live && o.channels && o.channels.length > 1;
    var toggle = KT.button(t('Pause'), function () { playPause(); }, 'lead' + (o.live ? ' first' : ''));
    var buttons = h('div', { 'class': 'pbtns fg' }, toggle,
      several ? KT.button(t('Previous channel'), function () { step(-1); }) : null,
      several ? KT.button(t('Next channel'), function () { step(1); }) : null,
      o.live ? null : KT.button(t('From the start'), function () { jump(0); }));
    var wait = h('div', { 'class': 'wait show' }, h('i', {}));
    var trouble = h('div', { 'class': 'trouble' });
    var osd = h('div', { 'class': 'osd show' },
      h('div', { 'class': 'top' }, name, line),
      h('div', { 'class': 'bottom' }, o.live ? null : h('div', { 'class': 'times' }, now, whole), seek, buttons));
    var el = h('div', { 'class': 'page player' + (o.live ? ' live' : '') }, video, osd, wait, trouble);

    var play = null, helper = null, closed = false, forced = false, started = false, turn = 0;
    var keepTimer = null, hideTimer = null, tick = null;
    var index = o.index || 0, want = o.start || 0, length = o.duration || 0;
    var pending = null, holds = 0;

    function position() { return pending !== null ? pending : (video.currentTime || want || 0); }

    function paint() {
      toggle.textContent = video.paused && started ? t('Play') : t('Pause');
      KT.toggle(el, 'paused', video.paused && started);
      if (o.live) return;
      var at = position();
      var part = length ? Math.max(0, Math.min(1, at / length)) : 0;
      fill.style.width = (part * 100) + '%';
      knob.style.left = (part * 100) + '%';
      now.textContent = KT.clock(at);
      whole.textContent = length ? KT.clock(length) : '';
    }

    /** What a channel shows now, from the server's word on it. */
    function describe(channel) {
      if (!o.live) return;
      var ch = o.channels ? o.channels[index] : null;
      name.textContent = (channel && channel.name) || (ch && ch.name) || o.title || '';
      var on = channel && channel.now;
      line.textContent = on ? on.title + (on.start && on.stop ? '  ·  ' + KT.hour(on.start) + '–' + KT.hour(on.stop) : '') : '';
    }

    // ── What is shown over it ─────────────────────────────────────────────
    function show(stay) {
      if (closed) return;
      osd.classList.add('show');
      el.classList.add('osd-on');
      if (hideTimer) clearTimeout(hideTimer);
      hideTimer = stay ? null : setTimeout(hide, 5000);
      if (!F.current || !osd.contains(F.current)) F.set(seek || toggle, { still: true });
    }
    function hide() {
      if (video.paused || pending !== null || closed) return;
      osd.classList.remove('show');
      el.classList.remove('osd-on');
    }
    function shown() { return osd.classList.contains('show'); }

    // ── Asking, playing, letting go ───────────────────────────────────────
    function detach() {
      if (helper) {
        try { helper.destroy(); } catch (e) { /* already gone */ }
        helper = null;
      }
    }

    function leaveNow() {
      if (keepTimer) clearInterval(keepTimer);
      keepTimer = null;
      var was = play;
      play = null;
      detach();
      if (was) o.leave(was, video.currentTime || want || 0, length);
    }

    function tune(force) {
      var mine = ++turn;
      forced = !!force;
      wait.classList.add('show');
      trouble.classList.remove('show');
      leaveNow();
      describe(null);
      o.tune(forced, index).then(function (got) {
        if (closed || mine !== turn) { o.leave(got, 0, 0); return; }
        play = got;
        if (got.duration) length = got.duration;
        describe(got.channel);
        attach(got);
        keepTimer = setInterval(keep, o.live ? 4000 : 10000);
      }, function (err) {
        if (closed || mine !== turn) return;
        fail(err.message);
      });
    }

    function keep() {
      if (!play || closed) return;
      var mine = play;
      o.keep(mine, video.currentTime || want || 0, length).then(function (told) {
        if (!told || mine !== play || closed) return;
        if (told.channel) describe(told.channel);
        if (told.state === 'failed') fail(told.error || t('The server could not keep the channel going.'));
      }, function () { /* asked again in a moment */ });
    }

    /** Hands the stream to the player: by its address, or through hls.js where this browser needs that. */
    function attach(got) {
      detach();
      var url = KT.url(got.url);
      if (got.method !== 'hls' || KT.platform.name !== 'browser' || KT.playsHls()) {
        video.src = url;
        video.load();
        return;
      }
      KT.withHls(function (Hls) {
        if (closed || play !== got) return;
        if (!Hls || !Hls.isSupported()) {
          fail(t('This browser cannot play a film that needs converting.'));
          return;
        }
        var mended = 0;
        helper = new Hls(o.live
          ? { liveSyncDurationCount: 3, liveMaxLatencyDurationCount: 10, maxBufferLength: 20, backBufferLength: 30 }
          : { startPosition: want > 0 ? want : -1, maxBufferLength: 40, maxMaxBufferLength: 90, backBufferLength: 60 });
        helper.on(Hls.Events.ERROR, function (event, data) {
          if (!data.fatal) return;
          if (data.type === Hls.ErrorTypes.MEDIA_ERROR && mended < 2) {
            mended++;
            helper.recoverMediaError();
          } else if (data.type === Hls.ErrorTypes.NETWORK_ERROR && mended < 3) {
            mended++;
            helper.startLoad();
          } else if (!convertInstead()) {
            fail(o.live ? t('The channel stopped') : t('The converted film did not start.'));
          }
        });
        helper.loadSource(url);
        helper.attachMedia(video);
      });
    }

    /** Its own picture, passed on as it is, did not play here: the server is asked to convert it, once. */
    function convertInstead() {
      if (forced) return false;
      want = video.currentTime || want;
      tune(true);
      return true;
    }

    function fail(message) {
      wait.classList.remove('show');
      KT.put(trouble, h('h2', {}, o.live ? t('This channel cannot be watched') : t('This film does not play here.')),
        h('p', {}, message || ''), h('p', { 'class': 'note' }, t('Back returns to the list.')));
      trouble.classList.add('show');
      show(true);
    }

    // ── Steering ──────────────────────────────────────────────────────────
    function playPause() {
      if (video.paused) {
        var going = video.play();
        if (going && going['catch']) going['catch'](function () {});
      } else {
        video.pause();
      }
      show();
    }

    function step(by) {
      if (!several) return;
      index = (index + by + o.channels.length) % o.channels.length;
      started = false;
      tune(false);
      show();
    }

    function jump(to) {
      to = Math.max(0, Math.min(to, length ? length - 3 : to));
      want = to;
      try { video.currentTime = to; } catch (e) { /* not loaded yet: it starts there */ }
      paint();
    }

    var commit = KT.later(function () {
      if (pending === null) return;
      var to = pending;
      pending = null;
      holds = 0;
      jump(to);
      show();
    }, 600);

    function scrub(direction) {
      holds++;
      var by = holds > 15 ? 60 : (holds > 5 ? 30 : 10);
      var from = pending !== null ? pending : (video.currentTime || 0);
      pending = Math.max(0, Math.min(from + direction * by, length ? length - 3 : from + direction * by));
      show(true);
      paint();
      commit();
    }

    if (seek) {
      seek._key = function (key) {
        if (key === 'left' || key === 'right') { scrub(key === 'left' ? -1 : 1); return true; }
        if (key === 'ok') { playPause(); return true; }
        if (key === 'up') { hide(); return true; }
        return false;
      };
    }

    function onKey(key) {
      if (trouble.classList.contains('show')) {
        if (key === 'back') return false;
        if (o.live && (key === 'up' || key === 'down')) { step(key === 'up' ? -1 : 1); return true; }
        return true;
      }
      if (key === 'back') return false;
      if (key === 'playpause') { playPause(); return true; }
      if (key === 'play') { if (video.paused) playPause(); return true; }
      if (key === 'pause') { if (!video.paused) playPause(); return true; }
      if (key === 'stop') { close(); return true; }
      if (!o.live && (key === 'forward' || key === 'rewind')) { F.set(seek, { still: true }); scrub(key === 'forward' ? 1 : -1); return true; }
      if (o.live && (key === 'forward' || key === 'rewind')) { step(key === 'forward' ? 1 : -1); return true; }
      if (!shown()) {
        // With nothing over the picture, up and down change the channel, as a set's own do; the rest brings the
        // bar up (and the arrows already move through a film).
        if (o.live && (key === 'up' || key === 'down')) { step(key === 'up' ? -1 : 1); return true; }
        show();
        if (!o.live && (key === 'left' || key === 'right')) scrub(key === 'left' ? -1 : 1);
        if (key === 'ok') playPause();
        return true;
      }
      show(video.paused);
      return false;
    }

    // ── What the stream itself says ───────────────────────────────────────
    video.addEventListener('loadedmetadata', function () {
      if (!o.live && want > 0 && !helper) {
        try { video.currentTime = want; } catch (e) { /* it starts at the beginning */ }
      }
      if (!o.live && video.duration && isFinite(video.duration) && !length) length = video.duration;
      var going = video.play();
      if (going && going['catch']) going['catch'](function () { paint(); show(true); });
    });
    video.addEventListener('playing', function () {
      KT.platform.watching(true);
      wait.classList.remove('show');
      if (!started) {
        started = true;
        show();
      }
      paint();
    });
    video.addEventListener('pause', function () { KT.platform.watching(false); if (!closed) { paint(); show(true); } });
    video.addEventListener('waiting', function () { wait.classList.add('show'); });
    video.addEventListener('seeking', function () { wait.classList.add('show'); });
    video.addEventListener('seeked', function () { wait.classList.remove('show'); paint(); });
    video.addEventListener('canplay', function () { wait.classList.remove('show'); });
    video.addEventListener('timeupdate', function () {
      if (video.currentTime > 0) want = video.currentTime;
      if (!o.live) paint();
    });
    video.addEventListener('ended', function () { if (!o.live) close(); });
    video.addEventListener('error', function () {
      // With hls.js at work, it mends what it can and reports the rest itself.
      if (closed || helper || !play) return;
      if (convertInstead()) return;
      fail(o.live ? t('The channel stopped') : t('The television could not read the file.'));
    });

    function close() {
      if (closed) return;
      closed = true;
      KT.platform.watching(false);
      if (hideTimer) clearTimeout(hideTimer);
      if (tick) clearInterval(tick);
      commit.cancel();
      try { video.pause(); } catch (e) { /* already stopped */ }
      leaveNow();
      video.removeAttribute('src');
      try { video.load(); } catch (e2) { /* nothing to let go of */ }
      KT.nav.back();
      if (o.closed) o.closed();
    }

    return {
      el: el,
      onKey: onKey,
      onBack: function () { close(); return true; },
      leave: function () { close(); },
      start: function () {
        F.set(seek || toggle, { still: true });
        tick = setInterval(paint, 1000);
        paint();
        tune(false);
      },
      stop: function () {
        if (closed) return;
        closed = true;
        try { video.pause(); } catch (e) { /* gone */ }
        leaveNow();
      }
    };
  };

  /** A clock time from Unix seconds, as the guide gives them. */
  KT.hour = function (seconds) {
    var d = new Date(seconds * 1000), m = d.getMinutes();
    return d.getHours() + ':' + (m < 10 ? '0' + m : m);
  };

  // ── Live television ─────────────────────────────────────────────────────
  /** A channel: its logo on a dark ground, its name, and what is on now. */
  KT.channelTile = function (ch, act) {
    var on = ch.now ? ch.now.title : '';
    var el = KT.wide({ title: (ch.number ? ch.number + '  ' : '') + ch.name, image: ch.logo, sub: on, badge: ch.favorite ? '★' : null }, act);
    el.classList.add('channel');
    return el;
  };

  /** Tunes in to one of these channels: up and down step through the rest. */
  KT.watchChannel = function (channels, index) {
    KT.nav.open(KT.streamPage({
      live: true,
      channels: channels,
      index: index,
      title: channels[index].name,
      tune: function (force, at) {
        return KT.api('POST', 'live/channels/' + channels[at].id + '/play', { caps: KT.caps(), quality: 'auto', force_transcode: force });
      },
      keep: function (p) { return KT.api('GET', 'live/play/' + p.play); },
      leave: function (p) { if (p && p.play) KT.api('DELETE', 'live/play/' + p.play).then(function () {}, function () {}); }
    }));
  };

  // ── The provider's library ──────────────────────────────────────────────
  function portalTile(it, act) {
    if (it.kind === 'folder' || it.kind === 'section') {
      var folder = h('div', { 'class': 'tile f folder', role: 'button', 'aria-label': it.title },
        h('div', { 'class': 'art' }, h('div', { 'class': 'blank' }, it.title)),
        h('div', { 'class': 'name' }, it.title), h('div', { 'class': 'sub' }, ''));
      folder._act = function () { act(it, folder); };
      return folder;
    }
    var picture = it.poster || it.picture;
    var tile = KT.tile({
      id: it.id, title: it.title, year: it.year, kind: it.kind === 'series' ? 'show' : 'movie',
      images: picture ? { poster: picture } : null,
      state: it.position && it.duration ? { position: it.position, duration: it.duration * 60, played: it.watched } : (it.watched ? { played: true } : null)
    }, function () { act(it, tile); });
    return tile;
  }
  KT.portalTile = portalTile;

  /** Opens what a tile of the provider's library stands for: a folder's page, or a film's or series' page. */
  KT.openPortal = function (it) {
    if (it.kind === 'folder' || it.kind === 'section') KT.nav.open(KT.portalListPage(it.id, it.title));
    else KT.nav.open(KT.portalItemPage(it.id));
  };

  /** Plays a film or an episode of the provider's library, from `start` seconds. */
  KT.watchPortal = function (it, start, version, done) {
    var length = it.duration ? it.duration * 60 : 0;
    var sent = 0;
    function told(id, at, whole) {
      if (!at || Date.now() - sent < 4000) return;
      sent = Date.now();
      KT.api('POST', 'portal/progress', { id: id, position: at, duration: whole || length }).then(function () {}, function () {});
    }
    KT.nav.open(KT.streamPage({
      title: it.seriesTitle || it.series_title || it.title,
      sub: it.series_title ? it.title : (it.year ? String(it.year) : ''),
      start: start || 0,
      duration: length,
      tune: function (force) {
        var body = { id: it.id, caps: KT.caps(), quality: 'auto', start: 0, force_transcode: force };
        if (version) body.version = version;
        return KT.api('POST', 'portal/play', body);
      },
      keep: function (p, at, whole) { told(it.id, at, whole); return Promise.resolve(null); },
      leave: function (p, at, whole) {
        if (at) { sent = 0; told(it.id, at, whole); }
        if (p && p.relay) KT.api('DELETE', 'portal/relay/' + p.relay).then(function () {}, function () {});
        else if (p && p.session) KT.api('DELETE', 'hls/' + p.session).then(function () {}, function () {});
      },
      closed: done
    }));
  };

  /** A section, a filter's choice or a folder of the provider's library: its tiles, page after page. */
  KT.portalListPage = function (id, title, extra) {
    var p = KT.page('browse portal-list');
    p.inner.classList.add('fg');
    var grid = h('div', { 'class': 'grid' });
    // The next page is asked for by the number the last one gave, as the first was by the list's own.
    var next = id, loading = false, count = 0;
    function more() {
      if (loading || next === null) return;
      loading = true;
      KT.api('GET', 'portal/list?id=' + next + (extra || '')).then(function (a) {
        loading = false;
        next = a.next === undefined || a.next === null ? null : a.next;
        KT.each(a.items || [], function (it) {
          var tile = portalTile(it, function () { KT.openPortal(it); });
          var at = count++;
          if (at === 0) tile.classList.add('lead');
          tile._enter = function () { if (at >= count - 14) more(); };
          grid.appendChild(tile);
        });
        if (!count) KT.put(p.inner, h('h1', {}, title), h('p', { 'class': 'empty' }, t('Nothing here.')));
        else if (!F.current || !p.el.contains(F.current)) F.first();
      }, function (err) {
        loading = false;
        KT.put(p.inner, h('h1', {}, title), h('p', { 'class': 'empty' }, err.message));
      });
    }
    return {
      el: p.el,
      start: function () {
        KT.put(p.inner, h('h1', { 'class': 'list-title' }, title), grid);
        more();
      }
    };
  };

  /** A film's or a series' page in the provider's library: Play, or Resume and From the start; a series' seasons and
   *  their episodes, and the one watched last to go on with. */
  KT.portalItemPage = function (id) {
    var p = KT.page('detail');
    var it = null, version = null, season = null, drawn = false;
    var actions = h('div', { 'class': 'actions fg' });
    var below = h('div', { 'class': 'below' });

    function load(first) {
      if (first) KT.busy(true);
      KT.api('GET', 'portal/item/' + id).then(function (a) {
        if (first) KT.busy(false);
        it = a;
        draw();
      }, function (err) {
        if (first) KT.busy(false);
        KT.put(p.inner, h('p', { 'class': 'empty' }, err.message));
      });
    }

    function paintActions() {
      KT.clear(actions);
      if (it.kind === 'series') {
        if (it.last) {
          var last = it.last;
          actions.appendChild(KT.button(t('Continue: {0}', last.title), function () {
            KT.watchPortal({ id: last.id, title: last.title, series_title: it.title, duration: last.duration }, last.watched ? 0 : (last.position || 0), null, function () { load(false); });
          }, 'primary first'));
        }
        return;
      }
      if (it.playable === false) {
        actions.appendChild(h('p', { 'class': 'note' }, t('The provider does not give this film to play.')));
        return;
      }
      var resume = it.position > 60 && !it.watched ? it.position : 0;
      var film = { id: it.id, title: it.title, year: it.year, duration: it.duration, series_title: it.series_title };
      var again = function () { load(false); };
      if (resume) {
        actions.appendChild(KT.button(t('Resume {0}', KT.clock(resume)), function () { KT.watchPortal(film, resume, version, again); }, 'primary first'));
        actions.appendChild(KT.button(t('From the start'), function () { KT.watchPortal(film, 0, version, again); }));
      } else {
        actions.appendChild(KT.button(t('Play'), function () { KT.watchPortal(film, 0, version, again); }, 'primary first'));
      }
      var versions = it.versions || [];
      if (versions.length > 1) {
        actions.appendChild(KT.button(t('Version: {0}', version || versions[0]), function () {
          KT.pick(t('Version'), KT.map(versions, function (v) { return { label: v, value: v, on: v === (version || versions[0]) }; })).then(function (v) {
            if (v) { version = v; paintActions(); }
          });
        }));
      }
    }

    function paintBelow() {
      KT.clear(below);
      if (it.kind !== 'series') return;
      var children = it.children || [];
      var seasons = KT.filter(children, function (c) { return c.kind === 'folder' || c.kind === 'season'; });
      var episodes = function (list) {
        return KT.map(list, function (e) {
          return KT.wide({ title: e.title, image: e.picture || e.poster, sub: e.duration ? KT.runtime(e.duration * 60) : '', seen: e.watched,
            state: e.position && e.duration ? { position: e.position, duration: e.duration * 60 } : null }, function () {
            KT.watchPortal({ id: e.id, title: e.title, series_title: it.title, duration: e.duration }, e.watched ? 0 : (e.position || 0), null, function () { load(false); });
          });
        });
      };
      if (!seasons.length) {
        below.appendChild(KT.row(t('Episodes'), episodes(children)));
        return;
      }
      var chips = h('div', { 'class': 'chips fg' });
      var list = h('div', {});
      KT.each(seasons, function (s) {
        var chip = h('div', { 'class': 'chip f' + (season && season.id === s.id ? ' now' : '') }, s.title);
        chip._act = function () {
          season = s;
          KT.each(chips.childNodes, function (c) { KT.toggle(c, 'now', c === chip); });
          // A season's episodes, all of them, page after page: a season is not long.
          var all = [], pages = 0;
          var page = function (at) {
            KT.api('GET', 'portal/list?id=' + at + '&series=' + it.id + '&season=' + s.id).then(function (a) {
              all = all.concat(a.items || []);
              pages += 1;
              if (a.next !== null && a.next !== undefined && pages < 20) { page(a.next); return; }
              if (season === s) KT.put(list, KT.row('', episodes(all)));
            }, function (err) { KT.say(err.message); });
          };
          page(s.id);
        };
        chips.appendChild(chip);
      });
      below.appendChild(chips);
      below.appendChild(list);
    }

    function draw() {
      if (!drawn) {
        var picture = it.poster || it.picture;
        var meta = [];
        if (it.year) meta.push(String(it.year));
        if (it.duration) meta.push(KT.runtime(it.duration * 60));
        if (it.age) meta.push(it.age + '+');
        KT.put(p.inner,
          h('div', { 'class': 'head' },
            picture ? h('div', { 'class': 'poster' }, h('img', { src: KT.url(picture, 480), alt: '' })) : null,
            h('div', { 'class': 'info' },
              h('h1', {}, it.title),
              it.series_title ? h('p', { 'class': 'tagline' }, it.series_title) : null,
              meta.length ? h('p', { 'class': 'meta' }, meta.join('  ·  ')) : null,
              it.description ? h('p', { 'class': 'story' }, it.description) : null,
              actions)),
          below);
      }
      paintActions();
      if (!drawn) paintBelow();
      if (!drawn) {
        drawn = true;
        F.first();
      } else if (!F.current || !p.el.contains(F.current)) {
        F.first();
      }
    }

    return {
      el: p.el,
      start: function () { load(true); },
      again: function () { if (it) load(false); }
    };
  };
})();
