import { subjectOf } from './authAdapter.ts';

/**
 * One SDK client per signed-in user. The SDK's replaceSession moves pending writes to a refreshed token of the SAME principal and
 * refuses another one (ScopeConflict), so a different user signing in after a logout must get a new client, not the old one: nothing
 * the first user read or left pending is handed to the second. The token itself is only compared by its subject here; the server
 * verifies the signature on every call.
 */
export interface SessionSdk {
  replaceSession(token: string): Promise<unknown>;
  pending?(): readonly string[];
}

export function createSessionClientProvider<C extends SessionSdk>(options: {
  getToken: () => string;
  connectWith: (token: string) => C;
  getScope?: () => number;
}) {
  let current: C | null = null;
  let currentToken: string | null = null;
  let currentSubject: string | null = null;
  let currentScope: number | undefined;
  // Parallel callers share one replacement: each extra replaceSession would bump the SDK generation and discard their reads.
  let ready: Promise<void> = Promise.resolve();

  return {
    /** A write decision must not use a previously cached read. A transient client
     * owns only this read; the shared client and its pending writes stay intact. */
    async freshRead<T>(read: (client: C) => Promise<T>): Promise<T> {
      const scope = options.getScope?.();
      const token = options.getToken();
      if (!token) throw Object.assign(new Error('a signed-in user is required'), { code: 'WIRE.UNAUTHENTICATED' });
      let subject: string;
      try {
        subject = subjectOf(token);
      } catch {
        throw Object.assign(new Error('access token has no usable subject'), { code: 'WIRE.UNAUTHENTICATED' });
      }
      const fresh = options.connectWith(token);
      const result = await read(fresh);
      const latest = options.getToken();
      let latestSubject: string | undefined;
      try { if (latest) latestSubject = subjectOf(latest); } catch { /* refuse malformed replacement below */ }
      if (options.getScope?.() !== scope || latestSubject !== subject) {
        throw Object.assign(new Error('authentication scope changed'), { code: 'CLIENT.SCOPE_CONFLICT' });
      }
      return result;
    },
    async client(): Promise<C> {
      const scope = options.getScope?.();
      const token = options.getToken();
      if (!token) throw Object.assign(new Error('a signed-in user is required'), { code: 'WIRE.UNAUTHENTICATED' });
      let subject: string;
      try {
        subject = subjectOf(token);
      } catch {
        throw Object.assign(new Error('access token has no usable subject'), { code: 'WIRE.UNAUTHENTICATED' });
      }
      // An explicit re-login can invalidate an old SDK credential before its first
      // /session. Reconnect only if there are provably no unresolved writes.
      if (current === null || currentSubject !== subject ||
          (scope !== currentScope && current.pending?.().length === 0)) {
        current = options.connectWith(token);
        ready = Promise.resolve();
      } else if (currentToken !== token) {
        const replacing = current;
        ready = replacing.replaceSession(token).then(
          () => {},
          (error: unknown) => {
            // A failed replacement is retried by the next call instead of being remembered as done.
            if (current === replacing && currentToken === token) currentToken = null;
            throw error;
          },
        );
      }
      currentToken = token;
      currentSubject = subject;
      currentScope = scope;
      const client = current;
      await ready;
      const latest = options.getToken();
      if (current !== client || options.getScope?.() !== scope || !latest || subjectOf(latest) !== subject) {
        throw Object.assign(new Error('authentication scope changed'), { code: 'CLIENT.SCOPE_CONFLICT' });
      }
      return client;
    },
  };
}
