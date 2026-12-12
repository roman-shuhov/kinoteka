// Who is using this browser: signed in or not, at home or outside, and what
// they may do. Filled from /auth/me before anything else is drawn.

import { api } from './api.js';
import { h, run, dialog } from './ui.js';
import { t } from './i18n.js';

export const who = {
  name: 'Kinoteka', zone: 'home', address: '', user: null, role: null,
  sign_in_required: false, can_sign_in: false, can_manage: false, home_mode: null,
};

export async function loadWho() {
  Object.assign(who, await api.get('/auth/me'));
  return who;
}

/** The sign-in form. `onDone` runs after a successful sign-in; `onCancel` is offered when browsing works without one. */
export function signInForm({ onDone, onCancel }) {
  const name = h('input', { type: 'text', name: 'username', autocomplete: 'username', autocapitalize: 'none', spellcheck: false, required: true });
  const password = h('input', { type: 'password', name: 'password', autocomplete: 'current-password', required: true });
  const problem = h('p', { class: 'problem', role: 'alert' });
  const submit = h('button', { class: 'btn primary', type: 'submit' }, t('Sign in'));
  const form = h('form', {
    class: 'signin-card',
    onsubmit: async (e) => {
      e.preventDefault();
      problem.textContent = '';
      submit.disabled = true;
      try {
        await api.post('/auth/login', { name: name.value, password: password.value });
        await loadWho();
        onDone();
      } catch (err) {
        problem.textContent = err.status === 401 ? t('That name and password do not match.') : err.message;
        password.value = '';
        password.focus();
      } finally {
        submit.disabled = false;
      }
    },
  },
    h('p', { class: 'ticket' }, who.zone === 'outside' ? t('Outside the home network') : t('On the home network')),
    h('h1', {}, t`Sign in to ${who.name}`),
    !who.can_sign_in ? h('p', { class: 'note warn' }, t('This library has no accounts yet. Add one from a device on the home network, under Settings, Access.')) : null,
    // A password typed here travels unprotected unless something in front of the server adds HTTPS.
    who.zone === 'outside' && location.protocol !== 'https:' ? h('p', { class: 'note warn' },
      t('This connection is not encrypted, so the password could be read on the way. Use it only on a network you trust.')) : null,
    h('label', { class: 'field' }, h('span', {}, t('Name')), name),
    h('label', { class: 'field' }, h('span', {}, t('Password')), password),
    problem,
    h('div', { class: 'btn-row' }, submit,
      onCancel ? h('button', { class: 'btn quiet', type: 'button', onclick: onCancel }, t('Keep browsing')) : null));
  setTimeout(() => name.focus(), 50);
  return h('div', { class: 'signin' }, form);
}

export async function signOut() {
  await api.post('/auth/logout');
  location.hash = '#/';
  location.reload();
}

/** The small sheet behind the person icon in the header. */
export function accountSheet(onSignIn) {
  return dialog(who.user ? who.user.name : t('Account'), (close) => ({
    body: h('div', { style: { display: 'grid', gap: '.5rem' } },
      h('p', { class: 'lede', style: { margin: '0 0 .5rem' } }, who.user
        ? t`Signed in as ${who.user.role === 'admin' ? t('an admin') : t('a viewer')}, ${who.zone === 'home' ? t('on the home network') : t('from outside the home network')}.`
        : t('Anyone on the home network can watch. Sign in with an admin account to change the library or its settings.')),
      who.user ? h('a', { class: 'btn', href: '#/settings', style: { justifyContent: 'flex-start' }, onclick: () => close() }, t('Password and devices')) : null,
      who.user
        ? h('button', { class: 'btn', type: 'button', style: { justifyContent: 'flex-start' }, onclick: (e) => run(e.currentTarget, signOut) }, t('Sign out'))
        : h('button', { class: 'btn primary', type: 'button', onclick: () => { close(); onSignIn(); } }, t('Sign in'))),
  }));
}

