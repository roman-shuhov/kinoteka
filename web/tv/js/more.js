/* Search, and the little there is to set on a television. */
(function () {
  'use strict';
  var KT = window.KT, h = KT.h, t = KT.t, F = KT.focus;

  // ── Search ──────────────────────────────────────────────────────────────
  KT.searchPage = function () {
    var p = KT.page('search');
    var field = h('input', { 'class': 'field f first', type: 'text', placeholder: t('Title, year, actor, director…'), autocomplete: 'off', autocapitalize: 'off', spellcheck: 'false' });
    var note = h('p', { 'class': 'note' }, t('Type with the remote. Down goes to what was found.'));
    var grid = h('div', { 'class': 'grid fg' });
    var asked = 0;
    p.el.insertBefore(h('div', { 'class': 'bar' }, h('div', { 'class': 'brand' }, h('i', { 'class': 'logo' }), h('b', {}, t('Search'))), field), p.view);
    KT.put(p.inner, note, grid);

    var look = KT.later(function () {
      var q = field.value.trim();
      var mine = ++asked;
      if (q.length < 2) {
        KT.clear(grid);
        note.textContent = t('Type with the remote. Down goes to what was found.');
        return;
      }
      KT.api('GET', 'items?kind=movie,show&limit=60&q=' + encodeURIComponent(q)).then(function (answer) {
        if (mine !== asked) return;
        F.slide(p.inner, 0, 0);
        KT.put(grid, KT.map(answer.items, function (it, i) {
          var tile = KT.tile(it, function () { KT.nav.open(KT.detailPage(it.id)); }, false);
          if (i === 0) tile.classList.add('lead');
          return tile;
        }));
        note.textContent = answer.items.length
          ? KT.count(answer.total, ['title', 'titles'], ['название', 'названия', 'названий'])
          : t('Nothing found for “{0}”.', q);
      }, function (err) {
        if (mine === asked) note.textContent = err.message;
      });
    }, 450);
    field.addEventListener('input', look);
    // OK on the field (the keyboard's "done") goes down to what was found.
    field._act = function () { F.move('down'); };

    return {
      el: p.el,
      start: function () { F.set(field); }
    };
  };

  // ── Settings ────────────────────────────────────────────────────────────
  KT.settingsPage = function () {
    var p = KT.page('settings');
    function line(label, value) {
      return h('div', { 'class': 'line' }, h('span', {}, label), h('b', {}, value || '—'));
    }
    var me = KT.me || {};
    var buttons = h('div', { 'class': 'answers fg' });
    buttons.appendChild(KT.button(t('Pair this television again'), function () {
      KT.ask(t('Pair this television again?'), [t('No'), t('Pair again')],
        t('The server will list it as a new device. The old entry can be removed in the web client, under Settings.')).then(function (yes) {
        if (yes !== 1) return;
        KT.store.set('token', null);
        KT.token = null;
        KT.boot();
      });
    }, 'first'));
    if (KT.platform.inShell || KT.base) {
      buttons.appendChild(KT.button(t('Choose another server'), function () { KT.leaveServer(); }));
    }
    KT.put(p.inner,
      h('h1', {}, t('Settings')),
      h('div', { 'class': 'lines' },
        line(t('Home server'), me.name),
        line(t('Its address'), KT.base || window.location.host),
        line(t('This television is listed as'), KT.store.get('device', null)),
        line(t('Server version'), KT.serverVersion)),
      h('p', { 'class': 'note' }, t('Films are added, fetched and tidied in the web client, on a computer or a phone. The television only watches.')),
      buttons);
    return { el: p.el, start: function () { F.first(); } };
  };
})();
