// Thin wrapper around the JSON API. Native apps use the same endpoints.
import { t, tServer } from './i18n.js';

const BASE = '/api/v1';

export class ApiError extends Error {
  constructor(message, status, data) {
    super(message);
    this.status = status;
    this.data = data || {};
  }
}

async function request(method, path, body, isForm) {
  const init = { method, headers: {} };
  if (isForm) {
    init.body = body;
  } else if (body !== undefined) {
    init.headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(body);
  }
  let res;
  try {
    res = await fetch(BASE + path, init);
  } catch {
    throw new Error(t('The server did not answer. Check that Kinoteka is running.'));
  }
  const text = await res.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { /* not JSON */ }
  if (!res.ok) {
    // The session ended (or never existed): the app shows the sign-in form.
    if (res.status === 401 && data && data.sign_in) window.dispatchEvent(new CustomEvent('kinoteka:sign-in'));
    // The server writes in English; its common messages are shown in the language of the menus.
    throw new ApiError(data && data.error ? tServer(data.error) : t`Request failed (${res.status})`, res.status, data);
  }
  return data;
}

export const api = {
  get: (path) => request('GET', path),
  post: (path, body = {}) => request('POST', path, body),
  put: (path, body = {}) => request('PUT', path, body),
  del: (path, body) => request('DELETE', path, body),
  upload(path, file) {
    const form = new FormData();
    form.append('file', file);
    return request('POST', path, form, true);
  },
  query(params) {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== null && v !== '') q.set(k, v);
    const s = q.toString();
    return s ? `?${s}` : '';
  },
};
