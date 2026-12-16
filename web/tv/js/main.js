/* Starting up: is this a Kinoteka server, may this television watch, is it paired; then the first page. */
(function () {
  'use strict';
  var KT = window.KT, t = KT.t;

  function gate(title, text) {
    KT.nav.reset(KT.messagePage(title, text, [{ label: t('Try again'), act: function () { KT.boot(); } }]));
  }

  /** Goes back to choosing a server: the app's first page does that, so this page hands over to it. */
  KT.leaveServer = function () {
    KT.store.set('token', null);
    try { window.name = 'kinoteka:choose'; } catch (e) { /* the first page then simply opens */ }
    if (window.history.length > 1) window.history.back();
  };

  KT.boot = function () {
    KT.platform.claimKeys();
    KT.token = KT.store.get('token', null);
    KT.busy(true);
    KT.api('GET', 'ping', null, { bare: true, timeout: 8000 }).then(function (ping) {
      if (!ping || ping.product !== 'kinoteka') throw { message: t('This address is not a Kinoteka server.') };
      KT.serverVersion = ping.version || '';
      return KT.api('GET', 'auth/me');
    }).then(function (me) {
      KT.me = me;
      if (me.device) return me;
      if (!me.role) throw { signIn: true };
      // The public demo pairs nobody: everyone there watches as they are.
      if (me.demo) return me;
      // Not paired yet (or unpaired by the owner): at home that takes one call, and nothing to type.
      KT.token = null;
      return KT.api('POST', 'devices', { name: KT.platform.deviceName(), platform: KT.platform.platformId() }).then(function (paired) {
        KT.token = paired.token;
        KT.store.set('token', paired.token);
        return KT.api('GET', 'auth/me');
      }).then(function (again) {
        KT.me = again;
        return again;
      });
    }).then(function (me) {
      KT.busy(false);
      KT.store.set('device', me.device ? me.device.name : null);
      KT.nav.reset(KT.browsePage());
    }, function (err) {
      KT.busy(false);
      if (err.signIn || (err.body && err.body.sign_in)) {
        gate(t('This television cannot watch yet'),
          t('The server asks everyone at home to sign in, and a television cannot. In the web client, under Settings → Access, set “On the home network” to Open or Watch freely.'));
      } else if (err.body && err.body.refused) {
        gate(t('The server turned this television away'), t('It is reached from outside the home network here. A television watches at home.'));
      } else {
        gate(t('The server does not answer'), err.message || '');
      }
    });
  };

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', KT.boot);
  else KT.boot();
})();
