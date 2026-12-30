/* The release calendar on a television: a month at a time, the library's films of it first, then TMDB's best known.
 * A film the library lacks is pinned at a press (its details, trailers and extras join the films), or opened Online
 * where the provider's library has it, as on the web and the phones.
 * Films when the pages open, and shows at a press of Shows above the months: the shows that first aired in the
 * month, the library's and TMDB's. A show is not pinned; one the provider's library has opens Online. */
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
  // What the calendar is of: films when the pages open, and what was chosen last while they stay open.
  var of = 'movie';

  /**
   * Draws the calendar into `root`, the first page's scrolling part: a row of months, then the month chosen. `alive()`
   * says whether the first page still shows the calendar, so that an answer for another tab is dropped.
   */
  KT.showCalendar = function (root, alive, done) {
    var shift = KT.store.get('calendarShift', 0);
    var kinds = h('div', { 'class': 'chips kinds fg' });
    var months = h('div', { 'class': 'chips months fg' });
    var films = h('div', {});
    var canPin = false;
    var online = found[of];
    KT.clear(root);
    root.appendChild(kinds);
    root.appendChild(months);
    root.appendChild(films);
    KT.each([['movie', 'Movies'], ['show', 'Shows']], function (k) {
      // The one chosen is marked as the month chosen is, and is where the remote lands in this row.
      var chip = h('div', { 'class': 'chip f' + (k[0] === of ? ' now lead' : '') }, t(k[1]));
      chip._act = function () {
        if (of === k[0]) return;
        of = k[0];
        online = found[of];
        KT.each(kinds.childNodes, function (c) { KT.toggle(c, 'now', c === chip); KT.toggle(c, 'lead', c === chip); });
        load(month(shift));
      };
      kinds.appendChild(chip);
    });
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
      if (f.item) {
        return KT.tile({ id: f.item, title: f.title, year: f.date ? f.date.slice(0, 4) : '', images: f.poster ? { poster: f.poster } : null,
          wanted: f.pinned, release_date: f.date }, function () { KT.nav.open(KT.detailPage(f.item)); });
      }
      var there = online[f.tmdb] || 0;
      var el = KT.tile({ id: 0, title: f.title, year: f.date ? KT.day(f.date) : '', images: f.poster ? { poster: f.poster } : null }, function () { open(f); });
      el.classList.add('ghost');
      if (there) el.firstChild.appendChild(h('div', { 'class': 'online-mark' }, t('Online')));
      el._tmdb = f.tmdb;
      return el;
    }

    /** A film the library lacks: what TMDB says of it, and Pin, or Open Online where the provider's library has it. */
    function open(f) {
      var there = online[f.tmdb] || 0;
      var shows = of === 'show';
      var when = !f.date ? '' : KT.ahead(f.date) ? t(shows ? 'Starts {0}' : 'Comes out {0}', KT.day(f.date))
        : t(shows ? 'Started {0}' : 'Came out {0}', KT.day(f.date));
      var said = [when, f.rating ? '★ ' + (Math.round(f.rating * 10) / 10).toFixed(1) : ''].filter(function (x) { return !!x; }).join('  ·  ');
      var detail = (said ? said + '\n' : '') + (f.overview || '');
      var answers = [t('Close')];
      if (there) answers.push(t('Open Online'));
      else if (canPin) answers.push(t('Pin'));
      KT.ask(f.title, answers, detail).then(function (i) {
        if (i !== 1) return;
        if (there) { KT.nav.open(KT.portalItemPage(there)); return; }
        KT.busy(true);
        KT.api('POST', 'calendar/wanted', { tmdb: f.tmdb, title: f.title, date: f.date || null }).then(function (a) {
          KT.busy(false);
          f.item = a.item;
          f.pinned = a.created !== false;
          KT.nav.open(KT.detailPage(a.item));
        }, function (err) {
          KT.busy(false);
          KT.say(err.message);
        });
      });
    }

    /** Which of these films the provider's library has: asked of the server, again for those it still looks up. */
    function matchOnline(list, mine) {
      if (!KT.store.get('online', false)) return;
      var ask = KT.filter(list, function (f) { return !f.item && online[f.tmdb] === undefined; });
      var round = 0;
      var go = function () {
        if (!ask.length || round >= 12 || !mine()) return;
        round += 1;
        var body = { films: KT.map(ask, function (f) {
          return { tmdb: f.tmdb, title: f.title, original_title: f.original_title || undefined, year: f.date ? parseInt(f.date.slice(0, 4), 10) : undefined };
        }) };
        // Shows are looked for among the provider's series.
        if (of === 'show') body.kind = 'show';
        KT.api('POST', 'portal/match', body).then(function (a) {
          if (a.error || !mine()) return;
          var waiting = a.pending || [];
          KT.each(ask, function (f) { if (waiting.indexOf(f.tmdb) < 0) online[f.tmdb] = a.found[String(f.tmdb)] || 0; });
          // The tiles of films found get their mark.
          KT.each(films.querySelectorAll('.tile.ghost'), function (el) {
            if (online[el._tmdb] && !el.querySelector('.online-mark')) el.firstChild.appendChild(h('div', { 'class': 'online-mark' }, t('Online')));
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
      KT.busy(true);
      var shows = of === 'show';
      KT.api('GET', 'calendar/films?from=' + mo.from + '&to=' + mo.to + (shows ? '&kind=show' : '')).then(function (a) {
        KT.busy(false);
        if (!current()) return;
        // These pages may be newer than the server (an app carries them): one from before the calendar of shows
        // answers with films whatever it is asked, and says no kind.
        if (shows && a.kind !== 'show') {
          KT.put(films, h('p', { 'class': 'empty' }, t('The server has to be updated before shows are listed here.')));
          return;
        }
        canPin = a.can_pin === true;
        var owned = {};
        KT.each(a.own || [], function (it) { owned[it.id] = true; });
        var others = KT.filter(a.films || [], function (f) { return !(f.item && owned[f.item]); });
        KT.clear(films);
        if (a.own && a.own.length) {
          films.appendChild(h('div', { 'class': 'part' }, h('h2', {}, t('In your library'), h('span', { 'class': 'note' }, String(a.own.length))),
            h('div', { 'class': 'grid' }, KT.map(a.own, function (it) { return KT.tile(it, function () { KT.nav.open(KT.detailPage(it.id)); }); }))));
        }
        if (others.length) {
          films.appendChild(h('div', { 'class': 'part' }, h('h2', {}, shows ? (mo.shift > 0 ? t('Starting then') : t('Started then'))
            : (mo.shift > 0 ? t('Coming out then') : t('Out then'))),
            h('div', { 'class': 'grid' }, KT.map(others, tileOf))));
        }
        if (!films.firstChild) films.appendChild(h('p', { 'class': 'empty' }, a.tmdb_note || (shows ? t('No shows started then.') : t('No films came out then.'))));
        // Down from the months lands on the first of what is listed, as on the other tabs.
        var first = films.querySelector('.tile');
        if (first) first.classList.add('lead');
        matchOnline(others, current);
      }, function (err) {
        KT.busy(false);
        if (current()) KT.put(films, h('p', { 'class': 'empty' }, err.message));
      });
    }

    load(month(shift));
    if (done) done();
  };
})();
