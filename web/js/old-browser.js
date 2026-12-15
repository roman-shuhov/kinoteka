/* For browsers too old for the web client (it is written as modules, which they do not know): old televisions,
 * mostly. Loaded with `nomodule`, so every browser that can run the web client skips this file. The television
 * pages are plain enough for them, and work with a remote, a keyboard or a mouse. */
(function () {
  'use strict';
  if (window.location.pathname.indexOf('/tv/') !== 0) window.location.replace('/tv/');
})();
