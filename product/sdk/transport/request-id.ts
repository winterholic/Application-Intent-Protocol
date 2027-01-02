// 서버는 모든 응답 헤더 `x-request-id`에 요청 ID를 싣고, 실패 본문에도 같은 값을 `requestId`로, 재시도 지침을
// `retry`(never·later·check-first·reauthenticate)로 싣는다. 본문 값이 있으면 그것을 쓰고, 없으면(옛 서버, 프록시가
// 만든 응답) 헤더에서 읽어 파싱된 응답 객체에 연결해 둔 값을 쓴다. 실패 객체(던져지는 오류, 실패 결과)에 `requestId`와
// `retry`로 옮긴다. 실패를 신고할 때 이 값을 함께 주면 운영자가 같은 ID의 서버 로그 줄을 찾는다.
const SAFE_ID = /^[A-Za-z0-9._-]{8,64}$/;
const ids = new WeakMap<object, string>();

/** 응답 헤더에서 읽은 ID를 파싱된 본문 객체에 연결한다. 형식이 맞지 않는 값은 버린다. */
export function rememberRequestId(body: unknown, response: unknown): void {
  if (body === null || typeof body !== "object") return;
  const headers = (response as { headers?: { get?: (name: string) => string | null } } | null)?.headers;
  const id = headers?.get?.("x-request-id");
  if (typeof id === "string" && SAFE_ID.exec(id)?.[0] === id) ids.set(body, id);
}

// Diagnostic metadata is JSON data, never inherited properties or accessors.
function ownData(body: unknown, key: string): unknown {
  if (body === null || typeof body !== "object") return undefined;
  const descriptor = Object.getOwnPropertyDescriptor(body, key);
  return descriptor && "value" in descriptor ? descriptor.value : undefined;
}

// A malformed nominally successful response is not a trustworthy source of
// caller diagnostics in its body; use only independently validated transport metadata.
export function headerRequestIdOf(body: unknown): string | undefined {
  return body !== null && typeof body === "object" ? ids.get(body) : undefined;
}

export function requestIdOf(body: unknown): string | undefined {
  if (body === null || typeof body !== "object") return undefined;
  const inBody = ownData(body, "requestId");
  if (typeof inBody === "string" && SAFE_ID.exec(inBody)?.[0] === inBody) return inBody;
  return ids.get(body);
}

import type { RetryGuidance } from "../engine/generic.ts";
export type { RetryGuidance } from "../engine/generic.ts";
const GUIDANCE = new Set<string>(["never", "later", "check-first", "reauthenticate"]);

/** 실패 본문의 재시도 지침. 레지스트리에 없는 값은 믿지 않는다. */
export function retryOf(body: unknown): RetryGuidance | undefined {
  if (body === null || typeof body !== "object") return undefined;
  const retry = ownData(body, "retry");
  return typeof retry === "string" && GUIDANCE.has(retry) ? (retry as RetryGuidance) : undefined;
}

/** 응답 객체에 연결된 ID가 있을 때만 `requestId` 필드를 만든다. */
export function requestIdField(body: unknown): { requestId?: string } {
  const requestId = requestIdOf(body);
  return requestId === undefined ? {} : { requestId };
}

// Shared internal receipt predicates. The public helpers and job reader use
// the exact same existing worker rejection limits; they do not authorize a
// retry or infer a business refusal from unrelated error text.
export function validBusinessCode(value: unknown): value is string {
  return typeof value === "string" && /^[A-Z][A-Z0-9_]{0,47}$/.exec(value)?.[0] === value;
}
export function validBusinessText(text: unknown): text is string {
  return typeof text === "string" && text.trim().length > 0 && [...text].length <= 200 &&
    !/[\p{Cc}\uD800-\uDFFF\u00AD\u061C\u180E\u200B-\u200F\u2028-\u202E\u2060-\u206F\uFEFF\u{E0000}-\u{E007F}]/u.test(text);
}

export type RequestFailure = Error & { code: string; requestId?: string; retry?: RetryGuidance; appCode?: string };

/** 서버 응답(`response`)에서 비롯된 실패. 응답이 요청 ID와 재시도 지침을 가졌으면 `requestId`와 `retry`를 싣는다. */
export function failure(code: string, message: string, response?: unknown): RequestFailure {
  const retry = retryOf(response);
  // Only intentional, validated business refusals carry user-facing text.
  // Never turn arbitrary worker diagnostics or unrelated error messages into appCode.
  const appCode = ownData(response, "appCode");
  const text = ownData(response, "msg");
  const business = (code === "WIRE.EXTENSION_REJECTED" || code === "WIRE.RULE_REFUSED") && ownData(response, "ok") === false && ownData(response, "code") === code &&
    validBusinessCode(appCode) && validBusinessText(text);
  return Object.assign(new Error(business ? text : message), { code }, requestIdField(response),
    retry === undefined ? {} : { retry }, business ? { appCode } : {});
}

export type RuleRefusal = { readonly code: "WIRE.RULE_REFUSED"; readonly appCode: string; readonly message: string; readonly requestId?: string; readonly retry?: RetryGuidance };

/**
 * The declared refusal in a failure result of `apply`, `bundle`, `compose`, `upsert` or a job enqueue, or `undefined` for any other result.
 * A definition that says `require cond else NAME` answers a call that fails the condition with `WIRE.RULE_REFUSED`, the declared
 * `appCode` and the declared text (`message`); nothing was written. An operation call throws the same facts (`error.appCode`) instead.
 */
export function ruleRefusal(result: unknown): RuleRefusal | undefined {
  if (ownData(result, "ok") !== false || ownData(result, "code") !== "WIRE.RULE_REFUSED") return undefined;
  const appCode = ownData(result, "appCode"), text = ownData(result, "msg");
  if (!validBusinessCode(appCode) || !validBusinessText(text)) return undefined;
  const retry = retryOf(result), requestId = requestIdOf(result);
  return { code: "WIRE.RULE_REFUSED", appCode, message: text, ...(requestId === undefined ? {} : { requestId }), ...(retry === undefined ? {} : { retry }) };
}

/** One refused target of a bulk `apply` that asked for `report: "all"`. `appCode` is present only for a declared `WIRE.RULE_REFUSED`. */
export type BulkFailure<I = string | number> = { readonly target: I; readonly code: string; readonly appCode?: string };

const MAX_BULK_FAILURES = 10_000;

/**
 * Every failed target of a refused bulk `apply` that was sent with `report: "all"`, refused rows first (in id order, the first is the row the top-level answer is about), then the targets nobody answered for, or `undefined` for any
 * other result (a success, a refusal without the option, a whole-request refusal such as `WIRE.BULK_LIMIT`, or a malformed list).
 * Nothing was written. A target the caller may not see is listed as `WIRE.MISSING_TARGET`, the same as one that does not exist,
 * so the list never tells more than a single-target call would.
 */
export function bulkFailures<I extends string | number = string | number>(result: unknown): readonly BulkFailure<I>[] | undefined {
  if (ownData(result, "ok") !== false) return undefined;
  const list = ownData(result, "failures");
  if (!Array.isArray(list) || list.length === 0 || list.length > MAX_BULK_FAILURES) return undefined;
  const found: BulkFailure<I>[] = [];
  for (let index = 0; index < list.length; index++) {
    const entry = Object.getOwnPropertyDescriptor(list, index)?.value;
    if (entry === null || typeof entry !== "object" || Array.isArray(entry) ||
        Reflect.ownKeys(entry).some(key => key !== "target" && key !== "code" && key !== "appCode")) return undefined;
    const target = ownData(entry, "target"), code = ownData(entry, "code"), appCode = ownData(entry, "appCode");
    // The helper is wire-neutral (string identities remain untouched; a
    // numeric identity must be exactly representable, including legacy
    // signed safe integers).
    if (typeof target !== "string" && !(typeof target === "number" && Number.isSafeInteger(target))) return undefined;
    if (typeof code !== "string" || /^WIRE\.[A-Z][A-Z0-9_]*$/.exec(code)?.[0] !== code) return undefined;
    if (appCode === undefined && Object.hasOwn(entry, "appCode")) return undefined;
    if (appCode !== undefined && (code !== "WIRE.RULE_REFUSED" || !validBusinessCode(appCode))) return undefined;
    found.push(Object.freeze(appCode === undefined ? { target: target as I, code } : { target: target as I, code, appCode }));
  }
  return Object.freeze(found);
}
