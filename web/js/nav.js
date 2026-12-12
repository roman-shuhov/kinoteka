// Arrow-key ("D-pad") navigation so the client works with a TV remote or a
// keyboard: focus moves to the nearest focusable element in that direction.

import { t } from './i18n.js';

const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex="0"]';

function visible(el) {
  if (!el.offsetParent && getComputedStyle(el).position !== 'fixed') return false;
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0;
}

function scope() {
  // Stay inside the top-most layer: an open dialog, the player or the photo viewer.
  const dialogs = document.querySelectorAll('dialog[open]');
  if (dialogs.length) return dialogs[dialogs.length - 1];
  return document.querySelector('.player, .viewer') || document.body;
}

function candidates() {
  return [...scope().querySelectorAll(FOCUSABLE)].filter(visible);
}

export function focusFirst(root) {
  const el = [...(root || scope()).querySelectorAll(FOCUSABLE)].find(visible);
  if (el) el.focus({ preventScroll: true });
}

/**
 * Position in the document rather than on screen, so content that has
 * scrolled under the sticky header is still "above". The header itself is
 * treated as sitting at the very top of the page.
 */
function box(el) {
  const r = el.getBoundingClientRect();
  const pinned = el.closest('.top, .player, .viewer, dialog');
  const dy = pinned ? 0 : scrollY;
  return { left: r.left, right: r.right, width: r.width, height: r.height, top: r.top + dy, bottom: r.bottom + dy };
}

function move(dir) {
  const active = document.activeElement;
  const all = candidates();
  if (!active || active === document.body || !all.includes(active)) {
    // Nothing focused yet: start with the first thing on screen in the page body.
    const first = all.find((el) => el.closest('main') && el.dataset.nav !== 'skip' && el.getBoundingClientRect().bottom > 0) || all[0];
    if (first) first.focus();
    return true;
  }
  const a = box(active);
  const ax = a.left + a.width / 2, ay = a.top + a.height / 2;
  const horizontal = dir === 'left' || dir === 'right';
  const found = [];
  for (const el of all) {
    if (el === active || el.dataset.nav === 'skip') continue;
    const b = box(el);
    const bx = b.left + b.width / 2, by = b.top + b.height / 2;
    let along, across, shared;
    if (horizontal) {
      if (dir === 'right' ? bx <= ax : bx >= ax) continue;
      along = dir === 'right' ? b.left - a.right : a.left - b.right;
      across = Math.abs(by - ay);
      shared = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > Math.min(a.height, b.height) * 0.25;
    } else {
      if (dir === 'down' ? by <= ay : by >= ay) continue;
      along = dir === 'down' ? b.top - a.bottom : a.top - b.bottom;
      across = Math.abs(bx - ax);
      shared = Math.min(a.right, b.right) - Math.max(a.left, b.left) > 0;
    }
    if (along < -Math.min(horizontal ? a.width : a.height, horizontal ? b.width : b.height) * 0.5) continue;
    found.push({ el, along: Math.max(0, along), across, shared });
  }
  let best = null;
  if (horizontal) {
    // Left and right stay on the current line; at its end nothing happens.
    for (const c of found) if (c.shared && (!best || c.along < best.along)) best = c;
  } else if (found.length) {
    // Up and down go to the nearest line, then to whatever on it is closest.
    const nearest = Math.min(...found.map((c) => c.along));
    for (const c of found) {
      if (c.along > nearest + 32) continue;
      if (!best || (c.shared && !best.shared) || (c.shared === best.shared && c.across < best.across)) best = c;
    }
  }
  if (!best) return horizontal; // swallow the key at the end of a line so the page does not scroll sideways
  best.el.focus({ preventScroll: true });
  best.el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
  // Keep the row's heading in view when moving up to the first row.
  if (dir === 'up' && best.el.getBoundingClientRect().top < 200 && !document.querySelector('.player, .viewer, dialog[open]')) scrollBy({ top: -200, behavior: 'smooth' });
  return true;
}

export function installNavigation({ onBack }) {
  document.addEventListener('keydown', (e) => {
    if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
    const el = e.target;
    const typing = el instanceof HTMLTextAreaElement || (el instanceof HTMLInputElement && !['checkbox', 'radio', 'button', 'file', 'range'].includes(el.type));
    const dir = { ArrowLeft: 'left', ArrowRight: 'right', ArrowUp: 'up', ArrowDown: 'down' }[e.key];
    if (dir) {
      // Let text fields and menus keep their own arrow behaviour.
      if (typing && (dir === 'left' || dir === 'right')) return;
      if (t instanceof HTMLSelectElement && (dir === 'up' || dir === 'down')) return;
      if (move(dir)) e.preventDefault();
      return;
    }
    // Remote "back" buttons arrive as one of these.
    if ((e.key === 'Backspace' && !typing) || e.key === 'BrowserBack' || e.key === 'GoBack') {
      e.preventDefault();
      onBack();
    }
  });
}
