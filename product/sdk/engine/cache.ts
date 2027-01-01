// SDK 캐시 런타임(실험). 서버가 준 읽기 deps와 쓰기 태그로 무효화한다.
import { freezeDataTree } from "../transport/json-validation.ts";
export type WriteOutcome = { status: "ok"; changed: string[] } | { status: "unknown" };
type ReadResult = { rows: unknown[]; deps: string[]; maxAgeMs?: number };
type Entry = { rows: readonly unknown[]; deps: string[]; expiresAt: number; readOrder: number };
export class ScopeChanged extends Error {
  name = "ScopeChanged";
  readonly code = "CLIENT.SCOPE_CHANGED";
}

// 캐시와 호출자가 같은 객체를 나눠 갖지 않게 한다. 화면이 고쳐도 캐시는 서버 값 그대로(r5 R5-03).
const own = <T>(v: T): T => freezeDataTree(structuredClone(v));

// Object member order is not JSON request identity; array order is. First
// serialize exactly as before (including omission/null/toJSON behavior for
// direct cache callers), then normalize only the admitted JSON representation.
function queryIdentity(query: unknown): string {
  const encoded = JSON.stringify(query);
  if (encoded === undefined) return encoded;
  return JSON.stringify(JSON.parse(encoded), (_key, value) =>
    value && typeof value === "object" && !Array.isArray(value)
      ? Object.fromEntries(Object.keys(value).sort().map(key => [key, value[key]]))
      : value);
}

export function createCache({ now = () => performance.now(), maxEntries = 128 }: { now?: () => number; maxEntries?: number } = {}) {
  if (!Number.isSafeInteger(maxEntries) || maxEntries < 0 || maxEntries > 1024) throw new RangeError("Invalid cache capacity");
  let actor: string | null = null;
  let actorEpoch = 0;
  // Monotonic upper bound from the verified session, not a wall-clock JWT guess.
  let deadline = Infinity;
  const entries = new Map<string, Entry>();
  // resource별 무효화 번호. 읽기 시작 뒤 바뀌었으면 그 응답은 최신이 아니다.
  const epoch = new Map<string, number>();
  let globalEpoch = 0;
  let nextReadOrder = 0;
  // Track completed read order only while at least one read of this key is pending.
  // Unlike resident entries, this survives eviction/expiry and does not retain idle keys.
  const active = new Map<string, { pending: number; newest: number }>();
  const maxTrackedResources = 1024;
  // Epoch snapshots must remain bounded too. A global reset invalidates every
  // in-flight snapshot before dropping resource counters.
  const clearAll = () => {
    entries.clear();
    epoch.clear();
    globalEpoch++;
  };
  // 결과를 모르는 쓰기가 끝나기 전에는 캐시에 저장하지 않는다(r5 R5-02).
  let unresolved = 0;
  const ep = (r: string) => epoch.get(r) ?? 0;

  async function fetchOnce(fetch: () => Promise<ReadResult>) {
    const startedAt = now();
    const readOrder = ++nextReadOrder;
    const startGlobal = globalEpoch;
    const startActor = actor;
    const snapshot = new Map(epoch);
    const res = await fetch();
    // fetchOnce를 await한 사이에도 쓰기·세션 변경이 끼어들 수 있어 반환·저장 직전에 검사한다.
    const isCurrent = () => {
      if (actor !== startActor) throw new ScopeChanged("읽는 동안 사용자가 바뀜");
      return globalEpoch === startGlobal && res.deps.every((d) => ep(d) === (snapshot.get(d) ?? 0));
    };
    const age = res.maxAgeMs;
    const expiresAt = Math.min(deadline, startedAt + (typeof age === "number" && Number.isFinite(age) && age > 0 ? age : 0));
    return { res, isCurrent, expiresAt, readOrder };
  }

  return {
    size: () => entries.size,
    invalidate() {
      clearAll();
    },
    setDeadline(next: number) {
      if (typeof next !== "number" || Number.isNaN(next) || next < 0) throw new RangeError("Invalid cache deadline");
      if (next < deadline) clearAll();
      deadline = next;
    },
    setActor(next: string | null) {
      if (next !== actor) {
        actorEpoch++;
        clearAll();
      }
      actor = next;
    },
    async read(query: unknown, fetch: () => Promise<ReadResult>, acceptCached?: (rows: readonly unknown[]) => boolean) {
      const scope = actorEpoch;
      const key = queryIdentity(query);
      const hit = entries.get(key);
      if (hit && now() < Math.min(hit.expiresAt, deadline) && (!acceptCached || acceptCached(hit.rows))) {
        entries.delete(key);
        entries.set(key, hit);
        return { rows: own(hit.rows), cached: true, stale: false };
      }
      if (hit) entries.delete(key);
      const flight = active.get(key) ?? { pending: 0, newest: 0 };
      active.set(key, flight);
      flight.pending++;
      try {
        // 읽는 도중 관련 쓰기가 있었으면 그 응답을 돌려주지 않고 다시 읽는다(최대 2번 더).
        for (let i = 0; i < 3; i++) {
          const { res, isCurrent, expiresAt, readOrder } = await fetchOnce(fetch);
          if (scope !== actorEpoch) throw new ScopeChanged("읽는 동안 사용자가 바뀜");
          if (isCurrent()) {
            // Even an expired, evicted or uncacheable newer response supersedes this read.
            const existing = entries.get(key);
            const newest = Math.max(flight.newest, existing?.readOrder ?? 0);
            const freshOrder = readOrder > newest;
            flight.newest = Math.max(flight.newest, readOrder);
            const stored = freshOrder && maxEntries > 0 && unresolved === 0 && now() < Math.min(expiresAt, deadline);
            if (freshOrder && !stored && existing) entries.delete(key);
            if (stored) {
              for (const [k, entry] of entries) if (now() >= entry.expiresAt) entries.delete(k);
              entries.delete(key);
              while (entries.size >= maxEntries) {
                const oldest = entries.keys().next();
                if (oldest.done) break;
                entries.delete(oldest.value);
              }
              entries.set(key, { rows: own(res.rows), deps: [...res.deps], expiresAt, readOrder });
            }
            return { rows: own(res.rows), cached: false, stale: false, stored };
          }
        }
        throw new Error("관련 쓰기가 계속 일어나 최신 결과를 얻지 못함");
      } finally {
        if (--flight.pending === 0) active.delete(key);
      }
    },
    onWrite(outcome: WriteOutcome) {
      if (outcome.status === "unknown") {
        // 커밋됐는지 모른다. 전부 버리고, 확인될 때까지 새 결과도 저장하지 않는다.
        unresolved++;
        clearAll();
        return;
      }
      const changed = new Set(outcome.changed);
      let newResources = 0;
      for (const r of changed) {
        if (!epoch.has(r)) newResources++;
        if (epoch.size + newResources > maxTrackedResources) {
          clearAll();
          return;
        }
      }
      for (const r of changed) epoch.set(r, ep(r) + 1);
      for (const [k, e] of entries) if (e.deps.some((d) => changed.has(d))) entries.delete(k);
    },
    /** 상태 조회 등으로 미확정 쓰기의 결과를 확인했을 때. 그 사이 저장 안 한 결과는 다시 읽게 비운다. */
    resolveUnknown() {
      if (unresolved > 0) unresolved--;
      clearAll();
    },
  };
}
