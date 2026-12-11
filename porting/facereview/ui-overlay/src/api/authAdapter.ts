export type AuthState = {
  getAccessToken(): string;
  setAccessToken(token: string): void;
};

type AuthError = Error & { status?: number; code?: string; body?: unknown };

// The AIP service refuses a call with HTTP 200 and `{ ok: false, code }`; these two codes are the ones it documents as "reauthenticate".
const REAUTHENTICATE_CODES = new Set(['WIRE.TOKEN_EXPIRED', 'WIRE.UNAUTHENTICATED']);
// An error envelope is tiny; anything larger is a success body that is not worth reading twice.
const MAX_ENVELOPE_BYTES = 8192;

/** A refused access token: HTTP 401 (the original service) or a small AIP error envelope carrying a reauthenticate code. */
async function accessTokenRefused(response: Response): Promise<boolean> {
  if (response.status === 401) return true;
  if (!response.ok || !(response.headers.get('content-type') ?? '').includes('json')) return false;
  const length = Number(response.headers.get('content-length'));
  if (Number.isFinite(length) && length > MAX_ENVELOPE_BYTES) return false;
  const text = await response.clone().text();
  if (text.length > MAX_ENVELOPE_BYTES) return false;
  try {
    const body: unknown = JSON.parse(text);
    const record = body && typeof body === 'object' ? body as Record<string, unknown> : {};
    return record.ok === false && typeof record.code === 'string' && REAUTHENTICATE_CODES.has(record.code);
  } catch {
    return false;
  }
}

function responseError(response: Response): Promise<AuthError> {
  return response.clone().json().catch(() => ({})).then((body: unknown) => {
    const record = body && typeof body === 'object' ? body as Record<string, unknown> : {};
    return Object.assign(new Error(typeof record.msg === 'string' ? record.msg : `AIP request failed (${response.status})`), {
      status: response.status,
      code: typeof record.code === 'string' ? record.code : undefined,
      body,
    });
  });
}

export function createAuthTransport(options: {
  baseUrl: string;
  state: AuthState;
  fetchImpl?: typeof fetch;
  onUnauthorized?: () => void;
}) {
  const fetchImpl = options.fetchImpl ?? fetch;
  let currentToken = options.state.getAccessToken();
  let generation = 0;
  let authChanging = false;
  const priorTokens = new Set<string>();
  let refreshInFlight: { generation: number; promise: Promise<string> } | null = null;

  const scopeError = () => Object.assign(new Error('authentication scope changed'), { code: 'CLIENT.SCOPE_CONFLICT' });
  function observeState(): void {
    const token = options.state.getAccessToken();
    if (token !== currentToken) {
      currentToken = token;
      generation++;
      priorTokens.clear();
    }
  }

  function requireScope(expected: number): void {
    observeState();
    if (expected !== generation || authChanging) throw scopeError();
  }

  function refresh(): Promise<string> {
    observeState();
    if (authChanging) return Promise.reject(scopeError());
    const expected = generation;
    const original = currentToken;
    if (refreshInFlight?.generation === expected) return refreshInFlight.promise;
    const promise = (async () => {
      const base = options.baseUrl.replace(/\/$/, '');
      const response = await fetchImpl(`${base}/auth/reissue`, {
        method: 'POST',
        credentials: 'include',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      });
      if (!response.ok) throw await responseError(response);
      const body: unknown = await response.json();
      const token = body && typeof body === 'object' ? (body as Record<string, unknown>).access_token : undefined;
      if (typeof token !== 'string' || token.length === 0) {
        const record = body && typeof body === 'object' ? body as Record<string, unknown> : {};
        throw Object.assign(new Error(typeof record.msg === 'string' ? record.msg : 'AIP reissue response has no access token'), {
          code: typeof record.code === 'string' ? record.code : 'CLIENT.PROTOCOL_ERROR', status: response.status,
        });
      }
      requireScope(expected);
      // Only credentials rotated by this transport can be substituted for an SDK credential.
      // External state changes and login/logout invalidate this bounded lineage.
      if (original && original !== token) priorTokens.add(original);
      if (priorTokens.size > 16) priorTokens.delete(priorTokens.values().next().value!);
      currentToken = token;
      options.state.setAccessToken(token);
      return token;
    })().finally(() => {
      if (refreshInFlight?.promise === promise) refreshInFlight = null;
    });
    refreshInFlight = { generation: expected, promise };
    return promise;
  }

  async function fetchWithRefresh(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
    observeState();
    const expected = generation;
    requireScope(expected);
    const token = currentToken;
    const requestHeaders = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
    const supplied = requestHeaders.get('Authorization');
    if (supplied !== null && supplied !== `Bearer ${token}` &&
        ![...priorTokens].some(previous => supplied === `Bearer ${previous}`)) throw scopeError();
    const send = (accessToken: string) => {
      requireScope(expected);
      const headers = new Headers(requestHeaders);
      if (accessToken) headers.set('Authorization', `Bearer ${accessToken}`);
      else headers.delete('Authorization');
      return fetchImpl(input, { ...init, headers, credentials: init?.credentials ?? 'include' });
    };
    const response = await send(token);
    requireScope(expected);
    const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
    if (!token || url.includes('/auth/reissue')) return response;
    const refused = await accessTokenRefused(response);
    requireScope(expected);
    if (!refused) return response;

    try {
      // A delayed refusal from the old credential must reuse the completed
      // rotation, not spend the newly issued refresh cookie a second time.
      const nextToken = currentToken !== token ? currentToken : await refresh();
      requireScope(expected);
      const retry = await send(nextToken);
      requireScope(expected);
      return retry;
    } catch (error) {
      observeState();
      if (generation === expected && !authChanging) options.onUnauthorized?.();
      throw error;
    }
  }

  async function authPost<T>(path: string, payload: Record<string, unknown>): Promise<{ status: number; data: T }> {
    observeState();
    const changesScope = ['/auth/login', '/auth/signup', '/auth/logout'].includes(path);
    if (changesScope) {
      if (authChanging) throw scopeError();
      generation++;
      priorTokens.clear();
      authChanging = true;
    }
    const expected = generation;
    try {
      const base = options.baseUrl.replace(/\/$/, '');
      const response = await fetchImpl(`${base}${path}`, {
        method: 'POST',
        credentials: 'include',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      if (!response.ok) throw await responseError(response);
      const data = await response.json() as T;
      observeState();
      if (generation !== expected) throw scopeError();
      const token = data && typeof data === 'object' ? (data as Record<string, unknown>).access_token : undefined;
      if (typeof token === 'string' && token.length > 0) {
        if (token !== currentToken) {
          generation++;
          priorTokens.clear();
        }
        currentToken = token;
        options.state.setAccessToken(token);
      }
      return { status: response.status, data };
    } finally {
      if (changesScope) authChanging = false;
    }
  }

  return {
    fetch: fetchWithRefresh,
    refresh,
    authPost,
  };
}
