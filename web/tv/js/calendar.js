/* The release calendar on a television: a month at a time, the library's own titles of it first, then TMDB's best known.
 * Its films and its shows have a switch each above the months: one of them or both together, never neither, and what
 * was chosen is kept on the set (films the first time). Listed with films, a show carries a mark. Beside the switches
 * stands Genre, which narrows the calendar to one of TMDB's genres for as long as the pages are open.
 * A title the library lacks opens a look at it: what TMDB tells of it over its backdrop, and its trailer, which the
 * server pulls (from the moment the remote rests on its tile) and which plays right there once it is down. Pin keeps
 * it among the films, or the shows, with its details, trailers and extras; one the provider's library has opens
 * Online instead, as on the web and the phones. */
(function () {
  'use strict';
  var KT = window.KT, h = KT.h, t = KT.t, F = KT.focus;

  var NAMES = {
    en: ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'],
    ru: ['Январь', 'Февраль', 'Март', 'Апрель', 'Май', 'Июнь', 'Июль', 'Август', 'Сентябрь', 'Октябрь', 'Ноябрь', 'Декабрь']
  };
  function two(n) { return n < 10 ? '0' + n : String(n); }

  /** The month `shift` months from this one: its year, its month (0 to 11), its first and last days. */
  function month(shift) {
    var now = new Date();
    var first = new Date(now.getFullYear(), now.getMonth() + shift, 1);
    var last = new Date(first.getFullYear(), first.getMonth() + 1, 0);
    var y = first.getFullYear(), m = first.getMonth();
    return { shift: shift, y: y, m: m, from: y + '-' + two(m + 1) + '-01', to: y + '-' + two(m + 1) + '-' + two(last.getDate()),
      name: NAMES[KT.lang][m] + (y !== now.getFullYear() ? ' ' + y : '') };
  }

  // The films the provider's library has, by TMDB's id: the number its page opens by (0: asked, and it has not).
  // The shows are kept apart: TMDB counts its films and its shows apart.
  var found = { movie: {}, show: {} };

  // The genre the calendar is narrowed to, by TMDB's number (0: none), for as long as these pages are open: coming
  // back to the calendar from a title, or from another tab, finds it as it was left.
  var genreKept = 0;

  /** What the calendar is of, as the set keeps it: films, shows, or both together. */
  function kept() {
    var of = KT.store.get('calendarKind', 'movie');
    return of === 'show' || of === 'all' ? of : 'movie';
  }

  /** What is asked of the server for a title: TMDB counts its films and its shows apart. */
  function which(f) { return f.kind === 'show' ? '?kind=show' : ''; }

  /** What tells a show from the films around it, on its poster. */
  function kindMark() { return h('div', { 'class': 'kind-mark' }, t('TV show')); }

  // ── Resting on a title ────────────────────────────────────────────────────
  // A trailer takes the server a few seconds to bring down. The one of the title the remote rests on is asked for
  // before the title is opened, so that it is there, or nearly, when it is; one the remote moved on from is let go
  // of if it still waited for its turn.
  var REST = 1200;
  var rested = null, restTimer = null;
  function letGo() {
    if (restTimer) { clearTimeout(restTimer); restTimer = null; }
    if (rested && rested.asked && !rested.opened) {
      KT.api('DELETE', 'calendar/films/' + rested.f.tmdb + '/trailer' + which(rested.f)).then(function () {}, function () {});
    }
    rested = null;
  }
  function restOn(f, el) {
    if (rested && rested.f === f) return;
    letGo();
    var mine = rested = { f: f, asked: false, opened: false };
    restTimer = setTimeout(function () {
      restTimer = null;
      if (rested !== mine || F.current !== el) return;
      mine.asked = true;
      KT.api('GET', 'calendar/films/' + f.tmdb + which(f)).then(function () {}, function () {});
    }, REST);
  }

  // ── A look at a title ─────────────────────────────────────────────────────
  /**
   * The page of a title the library lacks: its poster and what TMDB tells of it, over its backdrop; its trailer plays
   * there once the server has it (Full screen leaves the trailer alone on the screen). `ctx`: `there`, the number
   * the provider's library has it by (or 0); `canPin`; `pinned(item, made)`, called once it was pinned.
   */
  function lookPage(f, ctx) {
    var p = KT.page('detail look');
    var shows = f.kind === 'show';
    var info = null, failed = null, timer = null, closed = false, video = null, full = false, ended = false, unplayable = false;
    var picture = h('img', { alt: '' });
    picture.onerror = function () { if (picture.parentNode) picture.parentNode.removeChild(picture); };
    var stage = h('div', { 'class': 'stage' });
    var bar = h('i', {});
    var status = h('p', { 'class': 'look-status' }, h('span', {}), h('b', { 'class': 'bar' }, bar));
    var meta = h('p', { 'class': 'meta' });
    var tagline = h('p', { 'class': 'tagline' });
    var people = h('p', { 'class': 'people' });
    var story = h('p', { 'class': 'story' });
    var actions = h('div', { 'class': 'actions fg' });
    p.el.insertBefore(stage, p.view);

    function coming() { return !!(info && info.trailer && (info.trailer.state === 'queued' || info.trailer.state === 'running')); }
    function trailer() { return (info && info.trailer) || { state: 'none' }; }

    function say(line, percent) {
      status.firstChild.textContent = line || '';
      KT.toggle(status, 'busy', percent !== undefined);
      bar.style.width = (percent || 0) + '%';
      status.style.display = line ? '' : 'none';
    }

    function paintText() {
      var d = info || f;
      var when = !d.date ? '' : KT.ahead(d.date) ? t(shows ? 'Starts {0}' : 'Comes out {0}', KT.day(d.date))
        : t(shows ? 'Started {0}' : 'Came out {0}', KT.day(d.date));
      var parts = [when, d.rating ? '★ ' + (Math.round(d.rating * 10) / 10).toFixed(1) : '',
        d.runtime ? KT.runtime(d.runtime * 60) : '',
        shows && d.seasons ? KT.count(d.seasons, ['season', 'seasons'], ['сезон', 'сезона', 'сезонов']) : '',
        d.certification || '', d.genres && d.genres.length ? d.genres.slice(0, 3).join(', ') : ''];
      meta.textContent = KT.filter(parts, function (x) { return !!x; }).join('  ·  ');
      tagline.textContent = d.tagline || '';
      tagline.style.display = d.tagline ? '' : 'none';
      var made = shows ? (d.creators || []) : (d.directors || []);
      var cast = KT.map((d.cast || []).slice(0, 4), function (c) { return c.name; });
      var lines = [];
      if (made.length) lines.push(t(shows ? 'Creator' : 'Director') + ': ' + made.slice(0, 2).join(', '));
      if (cast.length) lines.push(cast.join(', '));
      people.textContent = lines.join('  ·  ');
      people.style.display = lines.length ? '' : 'none';
      story.textContent = d.overview || '';
    }

    function paintStage() {
      var tr = trailer();
      if (tr.state === 'ready' && tr.url && !video && !unplayable) {
        video = h('video', { preload: 'auto' });
        video.setAttribute('playsinline', '');
        video.addEventListener('playing', function () { ended = false; p.el.classList.add('playing'); KT.platform.watching(true); paintActions(); });
        video.addEventListener('pause', function () { KT.platform.watching(false); paintActions(); });
        video.addEventListener('ended', function () { ended = true; setFull(false); p.el.classList.remove('playing'); KT.platform.watching(false); paintActions(); });
        video.addEventListener('error', function () {
          // What this set cannot play leaves the picture where it was, and the page says so.
          unplayable = true;
          setFull(false);
          p.el.classList.remove('playing');
          KT.platform.watching(false);
          if (video && video.parentNode) video.parentNode.removeChild(video);
          video = null;
          paintStage();
          paintActions();
        });
        stage.appendChild(video);
        video.src = KT.url(tr.url);
        var started = video.play();
        // A browser that will not start a film by itself leaves it for the button.
        if (started && started.then) started.then(function () {}, function () { paintActions(); });
      }
      var back = info ? (info.backdrop || info.poster) : null;
      if (back && picture.getAttribute('src') !== KT.url(back, 1280)) {
        picture.src = KT.url(back, 1280);
        if (!picture.parentNode) stage.insertBefore(picture, stage.firstChild);
      }
      if (failed) say(failed);
      else if (unplayable) say(t('The trailer cannot be played here.'));
      else if (tr.state === 'ready') say('');
      else if (coming()) say(tr.state === 'running' && tr.percent >= 1 ? t('Getting the trailer: {0}%', Math.round(tr.percent)) : t('Getting the trailer…'), tr.state === 'running' ? Math.min(100, tr.percent || 0) : 0);
      else if (tr.state === 'failed') say(t('The trailer could not be fetched: {0}', tr.why || ''));
      else if (tr.state === 'none' && tr.why) say(tr.why);
      else if (info && tr.state === 'none' && tr.listed === false && !info.item) say(shows ? t('TMDB lists no trailer of this show yet.') : t('TMDB lists no trailer of this film yet.'));
      else say('');
    }

    function setFull(on) {
      if (full === on) return;
      full = on;
      KT.toggle(p.el, 'full', on);
    }

    function playPause() {
      if (!video) return;
      if (video.paused || ended) {
        if (ended) { try { video.currentTime = 0; } catch (e) { /* not yet */ } }
        var started = video.play();
        if (started && started.then) started.then(function () {}, function () {});
      } else video.pause();
    }

    function paintActions() {
      var keep = F.current && actions.contains(F.current) ? F.current._id : null;
      var had = actions.children.length > 0;
      KT.clear(actions);
      function add(idOf, label, act, kind) {
        var b = KT.button(label, act, kind);
        b._id = idOf;
        actions.appendChild(b);
        return b;
      }
      var theirs = info && info.item;
      // The one thing to do with the title comes first, and is where the remote starts; the trailer plays by itself.
      if (theirs) {
        add('page', t('Open its page'), function () { var to = info.item; KT.nav.back(); KT.nav.open(KT.detailPage(to)); }, 'primary first');
      } else if (ctx.there) {
        add('online', t('Open Online'), function () { var to = ctx.there; KT.nav.back(); KT.nav.open(KT.portalItemPage(to)); }, 'primary first');
      } else if (info ? (shows ? info.can_pin_shows === true : info.can_pin === true) : ctx.canPin) {
        add('pin', t('Pin'), pin, 'primary first');
      }
      if (video) {
        add('trailer', video.paused || ended ? t('Trailer') : t('Pause'), playPause, actions.children.length ? '' : 'primary first');
        add('full', t('Full screen'), function () { if (video.paused || ended) playPause(); setFull(true); });
      }
      var same = keep ? KT.find(actions.children, function (b) { return b._id === keep; }) : null;
      if (same) F.set(same, { still: true });
      else if (onTop() && (!had || !F.current)) F.first(p.el);
    }

    function onTop() {
      var top = KT.nav.stack[KT.nav.stack.length - 1];
      return !!top && top.el === p.el && F.top() === p.layer;
    }

    function pin() {
      var d = info || f;
      KT.busy(true);
      var body = { tmdb: f.tmdb, title: d.title || f.title, date: d.date || f.date || null };
      if (shows) body.kind = 'show';
      KT.api('POST', 'calendar/wanted', body).then(function (a) {
        KT.busy(false);
        // Its trailer is the pinned title's own from here on: nothing of the look is let go of.
        pinnedAs = a.item;
        KT.nav.back();
        // Its tile on the calendar is the pinned title's now, and is where Back from its page returns to.
        if (ctx.pinned) ctx.pinned(a.item, a.created !== false);
        KT.nav.open(KT.detailPage(a.item));
      }, function (err) {
        KT.busy(false);
        KT.say(err.message);
      });
    }
    var pinnedAs = null;

    function ask() {
      KT.api('GET', 'calendar/films/' + f.tmdb + which(f)).then(function (a) {
        info = a;
        failed = null;
      }, function (err) {
        // What the calendar knew of it stays; it can still be pinned.
        if (!info) failed = err.message;
      }).then(function () {
        if (closed) return;
        paintText();
        paintStage();
        paintActions();
        if (coming()) timer = setTimeout(ask, 1200);
      });
    }

    KT.put(p.inner,
      h('div', { 'class': 'head' },
        f.poster ? h('div', { 'class': 'poster' }, h('img', { src: KT.url(f.poster, 480), alt: '' })) : null,
        h('div', { 'class': 'info' },
          h('h1', {}, f.title),
          f.original_title && f.original_title !== f.title ? h('p', { 'class': 'original' }, f.original_title) : null,
          tagline, meta, people, status, story, actions)));
    paintText();
    say('');

    p.start = function () {
      paintActions();
      ask();
    };
    p.onKey = function (key) {
      if (!video) return false;
      if (key === 'playpause') { playPause(); return true; }
      if (key === 'play') { if (video.paused || ended) playPause(); return true; }
      if (key === 'pause') { if (!video.paused) playPause(); return true; }
      if (key === 'stop') { video.pause(); setFull(false); return true; }
      if (!full) return false;
      // The trailer alone on the screen: OK stops and starts it, the arrows move through it, Back brings the page back.
      if (key === 'back') return false;
      if (key === 'ok') playPause();
      else if (key === 'left' || key === 'rewind') { try { video.currentTime = Math.max(0, video.currentTime - 10); } catch (e) { /* not yet */ } }
      else if (key === 'right' || key === 'forward') { try { video.currentTime = Math.min(video.duration || 0, video.currentTime + 10); } catch (e2) { /* not yet */ } }
      return true;
    };
    p.onBack = function () {
      if (full) { setFull(false); return true; }
      return false;
    };
    function quiet() {
      if (!video) return;
      try { video.pause(); } catch (e) { /* gone already */ }
      KT.platform.watching(false);
    }
    p.leave = function () { quiet(); setFull(false); };
    p.stop = function () {
      closed = true;
      if (timer) clearTimeout(timer);
      quiet();
      if (video) {
        // A set keeps a film's player until it is told there is nothing to play.
        video.removeAttribute('src');
        try { video.load(); } catch (e) { /* nothing to let go of */ }
      }
      // Nobody looks any more: a trailer that still waits for its turn is not pulled. A pinned title's comes all the same.
      if (!pinnedAs && coming()) KT.api('DELETE', 'calendar/films/' + f.tmdb + '/trailer' + which(f)).then(function () {}, function () {});
    };
    return p;
  }

  /**
   * Draws the calendar into `root`, the first page's scrolling part: the two switches, a row of months, then the month
   * chosen. `alive()` says whether the first page still shows the calendar, so that an answer for another tab is dropped.
   */
  KT.showCalendar = function (root, alive, done) {
    var shift = KT.store.get('calendarShift', 0);
    var of = kept();
    var kinds = h('div', { 'class': 'chips kinds fg' });
    var months = h('div', { 'class': 'chips months fg' });
    var films = h('div', {});
    var canPin = { movie: false, show: false };
    // Whether what is listed is films and shows together: each show then carries its mark.
    var mixed = false;
    KT.clear(root);
    root.appendChild(kinds);
    root.appendChild(months);
    root.appendChild(films);

    function has(kind) { return of === 'all' || of === kind; }
    function paintKinds() {
      var led = false;
      KT.each(kinds.childNodes, function (c) {
        // Genre stands in this row too, and is no switch.
        if (!c._kind) return;
        var on = has(c._kind);
        KT.toggle(c, 'now', on);
        // The first one that is on is where the remote lands in this row.
        KT.toggle(c, 'lead', on && !led);
        c.setAttribute('aria-pressed', on ? 'true' : 'false');
        if (on) led = true;
      });
    }
    KT.each([['movie', 'Movies'], ['show', 'Shows']], function (k) {
      var chip = h('div', { 'class': 'chip f', role: 'button' }, t(k[1]));
      chip._kind = k[0];
      chip._act = function () {
        var other = k[0] === 'movie' ? 'show' : 'movie';
        // On becomes off and off on; the last one on stays on.
        var next = has(k[0]) ? (has(other) ? other : null) : (has(other) ? 'all' : k[0]);
        if (!next) return;
        of = next;
        KT.store.set('calendarKind', of);
        paintKinds();
        // The genres are the new kinds' own. One chosen already is asked after first: it may be called otherwise
        // among them, or be no genre of theirs.
        if (genre) tellGenres(function () { load(month(shift)); });
        else {
          load(month(shift));
          tellGenres();
        }
      };
      kinds.appendChild(chip);
    });
    paintKinds();

    // A genre to narrow the calendar to, one at a time: TMDB's, as the server tells them for the kinds the calendar
    // is of. The chip is there once the server has told them, and not at all where it tells none (TMDB cannot be
    // asked, or the server is from before it narrowed the calendar to a genre).
    var genre = genreKept;
    var genres = [];
    var genreChip = h('div', { 'class': 'chip f genre', role: 'button' });
    genreChip._act = function () {
      KT.pick(t('Genre'), [{ label: t('All genres'), value: 0, on: !genre }].concat(KT.map(genres, function (g) {
        return { label: g.name, value: g.id, on: g.id === genre };
      }))).then(function (choice) {
        if (choice === undefined || choice === genre) return;
        genre = genreKept = choice;
        paintGenre();
        load(month(shift));
      });
    };
    function paintGenre() {
      var chosen = KT.find(genres, function (g) { return g.id === genre; });
      KT.put(genreChip, t('Genre'), chosen ? h('span', {}, chosen.name) : null);
      KT.toggle(genreChip, 'now', !!chosen);
      if (genres.length && !genreChip.parentNode) kinds.appendChild(genreChip);
      if (!genres.length && genreChip.parentNode) {
        // The remote does not stay on a chip that is gone.
        if (F.current === genreChip) F.set(kinds.querySelector('.chip.now'));
        kinds.removeChild(genreChip);
      }
    }
    var told = 0;
    /**
     * Asks which genres the calendar's kinds have. One chosen before becomes the one of them that stands for it
     * (action, of shows, is action and adventure), or none where these kinds have no such genre. `then` runs once
     * that is settled, whatever the server answered.
     */
    function tellGenres(then) {
      var mine = ++told;
      var had = genre;
      var settle = function (list, now) {
        if (mine !== told || !alive()) return;
        if (genre !== had) {
          // Another genre was chosen while the server was asked: it is asked again, about that one, and the month
          // listed afresh where that one turns out to be none of these kinds'.
          tellGenres(then || function (changed) { if (changed) load(month(shift)); });
          return;
        }
        var changed = now !== genre;
        genres = list;
        genre = genreKept = now;
        paintGenre();
        if (then) then(changed);
      };
      KT.api('GET', 'calendar/genres?kind=' + of + (had ? '&genre=' + had : '')).then(function (a) {
        settle(a && a.genres ? a.genres : [], had && a && a.chosen ? a.chosen : 0);
      }, function () {
        settle([], 0);
      });
    }

    for (var s = -6; s <= 6; s++) {
      (function (mo) {
        var chip = h('div', { 'class': 'chip f' + (mo.shift === shift ? ' now lead' : '') }, mo.name);
        chip._act = function () {
          shift = mo.shift;
          KT.store.set('calendarShift', shift);
          KT.each(months.childNodes, function (c) { KT.toggle(c, 'now', c === chip); });
          load(mo);
        };
        months.appendChild(chip);
      })(month(s));
    }

    function tileOf(f) {
      var el;
      if (f.item) {
        el = KT.tile({ id: f.item, kind: f.kind, title: f.title, year: f.date ? f.date.slice(0, 4) : '', images: f.poster ? { poster: f.poster } : null,
          wanted: f.pinned, release_date: f.date }, function () { KT.nav.open(KT.detailPage(f.item)); });
      } else {
        var there = found[f.kind][f.tmdb] || 0;
        el = KT.tile({ id: 0, title: f.title, year: f.date ? KT.day(f.date) : '', images: f.poster ? { poster: f.poster } : null }, function () { open(f, el); });
        el.classList.add('ghost');
        if (there) el.firstChild.appendChild(h('div', { 'class': 'online-mark' }, t('Online')));
        else el._enter = function () { restOn(f, el); };
        el._tmdb = f.tmdb;
        el._kind = f.kind;
      }
      if (mixed && f.kind === 'show') el.firstChild.appendChild(kindMark());
      return el;
    }

    /** A title the library lacks: a look at it, with its trailer, Pin, or Open Online where the provider's library has it. */
    function open(f, el) {
      if (rested && rested.f === f) rested.opened = true;
      KT.nav.open(lookPage(f, {
        there: found[f.kind][f.tmdb] || 0,
        canPin: canPin[f.kind],
        pinned: function (item, made) {
          f.item = item;
          f.pinned = made;
          // Its tile is the pinned title's from here on (or the library's own, where it had it after all).
          if (el.parentNode) {
            var now = tileOf(f);
            var held = F.current === el;
            if (el.classList.contains('lead')) now.classList.add('lead');
            el.parentNode.replaceChild(now, el);
            if (held) F.set(now, { still: true });
          }
        }
      }));
    }

    /** Which of these titles the provider's library has: asked of the server a kind at a time, again for those it still looks up. */
    function matchOnline(list, kind, mine) {
      if (!KT.store.get('online', false)) return;
      var online = found[kind];
      var ask = KT.filter(list, function (f) { return f.kind === kind && !f.item && online[f.tmdb] === undefined; });
      var round = 0;
      var go = function () {
        if (!ask.length || round >= 12 || !mine()) return;
        round += 1;
        var body = { films: KT.map(ask, function (f) {
          return { tmdb: f.tmdb, title: f.title, original_title: f.original_title || undefined, year: f.date ? parseInt(f.date.slice(0, 4), 10) : undefined };
        }) };
        // Shows are looked for among the provider's series.
        if (kind === 'show') body.kind = 'show';
        KT.api('POST', 'portal/match', body).then(function (a) {
          if (a.error || !mine()) return;
          var waiting = a.pending || [];
          KT.each(ask, function (f) { if (waiting.indexOf(f.tmdb) < 0) online[f.tmdb] = a.found[String(f.tmdb)] || 0; });
          // The tiles of titles found get their mark, and no trailer is asked for them: they open Online.
          KT.each(films.querySelectorAll('.tile.ghost'), function (el) {
            if (el._kind === kind && online[el._tmdb] && !el.querySelector('.online-mark')) {
              el.firstChild.appendChild(h('div', { 'class': 'online-mark' }, t('Online')));
              el._enter = null;
            }
          });
          ask = KT.filter(ask, function (f) { return waiting.indexOf(f.tmdb) >= 0; });
          if (ask.length) setTimeout(go, 1000);
        }, function () { /* no marks this time */ });
      };
      go();
    }

    var asked = 0;
    function load(mo) {
      var mine = ++asked;
      var current = function () { return mine === asked && alive(); };
      var wanted = of;
      letGo();
      KT.busy(true);
      KT.api('GET', 'calendar/films?from=' + mo.from + '&to=' + mo.to + (wanted === 'movie' ? '' : '&kind=' + wanted)
        + (genre ? '&genre=' + genre : '')).then(function (a) {
        KT.busy(false);
        if (!current()) return;
        // These pages may be newer than the server (an app carries them). One from before the calendar of shows
        // answers with films whatever it is asked, and says no kind; one from before films and shows were listed
        // together answers with films when asked for both.
        if (wanted === 'show' && a.kind !== 'show') {
          KT.put(films, h('p', { 'class': 'empty' }, t('The server has to be updated before shows are listed here.')));
          return;
        }
        var behind = wanted === 'all' && a.kind !== 'all';
        var shows = wanted === 'show';
        mixed = wanted === 'all' && !behind;
        canPin = { movie: a.can_pin === true, show: a.can_pin_shows === true };
        // Each of TMDB's says what it is; an older server's are all of the one kind asked for.
        KT.each(a.films || [], function (f) { f.kind = f.kind === 'show' || (shows && !f.kind) ? 'show' : 'movie'; });
        var owned = {};
        KT.each(a.own || [], function (it) { owned[it.id] = true; });
        var others = KT.filter(a.films || [], function (f) { return !(f.item && owned[f.item]); });
        KT.clear(films);
        if (behind) films.appendChild(h('p', { 'class': 'note behind' }, t('The server has to be updated before films and shows are listed together.')));
        if (a.own && a.own.length) {
          films.appendChild(h('div', { 'class': 'part' }, h('h2', {}, t('In your library'), h('span', { 'class': 'note' }, String(a.own.length))),
            h('div', { 'class': 'grid' }, KT.map(a.own, function (it) {
              var el = KT.tile(it, function () { KT.nav.open(KT.detailPage(it.id)); });
              if (mixed && it.kind === 'show') el.firstChild.appendChild(kindMark());
              return el;
            }))));
        }
        if (others.length) {
          films.appendChild(h('div', { 'class': 'part' }, h('h2', {}, shows ? (mo.shift > 0 ? t('Starting then') : t('Started then'))
            : (mo.shift > 0 ? t('Coming out then') : t('Out then'))),
            h('div', { 'class': 'grid' }, KT.map(others, tileOf))));
        }
        if (!films.querySelector('.tile')) {
          var none = KT.filter([shows ? '' : t('No films came out then.'), shows || mixed ? t('No shows started then.') : ''], function (x) { return !!x; }).join(' ');
          films.appendChild(h('p', { 'class': 'empty' }, a.tmdb_note || none));
        }
        // Down from the months lands on the first of what is listed, as on the other tabs.
        var first = films.querySelector('.tile');
        if (first) first.classList.add('lead');
        matchOnline(others, 'movie', current);
        matchOnline(others, 'show', current);
      }, function (err) {
        KT.busy(false);
        if (current()) KT.put(films, h('p', { 'class': 'empty' }, err.message));
      });
    }

    // With a genre kept from before, the genres come first: it is what the month is asked for.
    if (genre) tellGenres(function () { load(month(shift)); });
    else {
      load(month(shift));
      tellGenres();
    }
    if (done) done();
  };
})();
