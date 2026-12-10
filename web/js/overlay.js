// Full-screen layers (player, photo viewer). Opening one adds a history entry,
// so the browser's or the remote's Back button closes it instead of leaving
// the page underneath.

const stack = [];

export function overlayOpen() {
  return stack.length > 0;
}

/** Shows `el` above everything. Returns a function that closes it. */
export function openOverlay(el, onClose) {
  const entry = { el, onClose, returnFocus: document.activeElement };
  stack.push(entry);
  document.getElementById('overlay-root').append(el);
  document.documentElement.style.overflow = 'hidden';
  history.pushState({ overlay: stack.length }, '');
  return () => {
    if (stack.includes(entry)) history.back();
  };
}

window.addEventListener('popstate', () => {
  const entry = stack.pop();
  if (!entry) return;
  entry.el.remove();
  if (!stack.length) document.documentElement.style.overflow = '';
  if (entry.onClose) entry.onClose();
  if (entry.returnFocus && entry.returnFocus.isConnected) entry.returnFocus.focus({ preventScroll: true });
});
