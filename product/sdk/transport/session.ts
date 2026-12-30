// Session metadata is not authorization. Only the server can authorize a request.
export type SessionInfo = Readonly<{actorId: string | null; remainingMs: number | null}>;
export function sessionInfo(reply: unknown, authenticated: boolean): SessionInfo | undefined {
  if (!reply || typeof reply !== "object" || Array.isArray(reply)) return undefined;
  const value = reply as Record<string, unknown>;
  const principal = value.principal;
  if (value.ok !== true || !principal || typeof principal !== "object" || Array.isArray(principal) ||
      !Object.hasOwn(principal, "actorId") || !Object.hasOwn(value,"remainingMs")) return undefined;
  const actorId = (principal as Record<string, unknown>).actorId;
  const remainingMs = value.remainingMs;
  if (!authenticated) return actorId === null && remainingMs === null ? {actorId:null,remainingMs:null} : undefined;
  if (typeof actorId !== "string" || typeof remainingMs !== "number" || !Number.isSafeInteger(remainingMs) || remainingMs <= 0) return undefined;
  const uuid = actorId.length === 36 && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u.exec(actorId)?.[0] === actorId;
  if (!uuid) {
    if (actorId.length > 20 || /^(0|-?[1-9][0-9]*)$/u.exec(actorId)?.[0] !== actorId) return undefined;
    const n=BigInt(actorId);
    if (n < -(1n<<63n) || n >= (1n<<63n)) return undefined;
  }
  return {actorId,remainingMs};
}
