// The adult PIN (the server's `pin`): titles rated above an age the owner chose, and titles marked by hand, ask for it
// before they play here or on a television. Entering it opens that title in this browser for a few hours.
import { api } from './api.js';
import { h, dialog } from './ui.js';
import { t } from './i18n.js';

/** A field for a PIN: digits only, never remembered by the browser. */
export function pinInput(attrs = {}) {
  return h('input', {
    type: 'password', inputmode: 'numeric', autocomplete: 'off', maxlength: '8', pattern: '[0-9]{4,8}',
    class: 'pin-input', spellcheck: false, 'aria-label': t('PIN'), ...attrs,
  });
}

/**
 * Asks for the PIN and hands it to `use`, which throws where it is not the PIN; asks again then. Resolves to what
 * `use` returned, or to undefined when the person gives up.
 */
export function askPin(heading, lede, use, okLabel = t('Open')) {
  return dialog(heading, (close) => {
    const input = pinInput({ required: true });
    const said = h('p', { class: 'pin-said', role: 'alert' });
    const ok = h('button', { class: 'btn primary', type: 'submit', form: 'pin-form' }, okLabel);
    const form = h('form', {
      id: 'pin-form',
      onsubmit: async (e) => {
        e.preventDefault();
        ok.disabled = true;
        try {
          close({ done: await use(input.value.trim()) });
        } catch (err) {
          said.textContent = err.status === 403 ? t('That is not the PIN.') : err.message;
          input.value = '';
          input.focus();
        } finally {
          ok.disabled = false;
        }
      },
    }, lede ? h('p', { class: 'lede' }, lede) : null, input, said);
    setTimeout(() => input.focus(), 30);
    return { body: form, footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')), ok] };
  }).then((r) => (r ? r.done : undefined));
}

/**
 * Before a file plays here or goes to a television: where its title asks for the PIN and this browser has not opened
 * it lately, asks for it. Resolves whether it may play.
 */
export async function openForPlay(fileId) {
  const state = await api.get(`/pin?file=${fileId}`);
  if (state.open !== false) return true;
  const opened = await askPin(t('This title asks for the PIN'), t('Enter the PIN to watch it on this device.'),
    (pin) => api.post('/pin/unlock', { file: fileId, pin }));
  return Boolean(opened);
}

/** A change refused because the title asks for the PIN: asks for it and makes the change again with it. */
export async function withPinCode(change) {
  try {
    return await change(undefined);
  } catch (e) {
    if (!(e && e.status === 403 && e.data && e.data.pin)) throw e;
    const done = await askPin(t('This title asks for the PIN'), t('Enter the PIN to change that.'), (code) => change(code).then((r) => r || true), t('Save'));
    if (done === undefined) return undefined;
    return done;
  }
}
