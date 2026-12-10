import { connect, isIdWire, validResultId, type ApplyOptions } from "./transport.ts";
import { createJobsClient } from "./jobs.ts";
import { createInfrastructureClient } from "./infrastructure.ts";
import { createRagClient } from "./rag.ts";
import type { ContractBinding, ContractShape, Root, SelectItem, CheckSel, FilterItem, SortItem, Row, DeepReadonly, ApplyBinding, ApplyContractShape, ApplyRequest, ApplyResult, PendingResult, IdWireKind, WriteBinding, CreateContractShape, ComposeContractShape, BundleRequest, BundleBuilder, Created, BundleResult, ComposeRequest, ComposeResult, PendingWrite, ExtensionContractShape, ExtensionDescriptors, OperationDescriptors, ScalarDescriptor, ReadDescriptors, WriteExtensionDescriptors, WriteExtensionResult, OffsetOpt, CursorOpt, ReportRoot, ReportRow, ReportOptions, FilterOpt } from "../../spike-v5-sdk/sdk/generic.ts";

export function connectTypedApply<C extends ContractShape<C>, A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr> = {}, Cp extends ComposeContractShape<Cp> = {}>(base: string, token: string | null, binding: ApplyBinding<C, A> & WriteBinding<Cr, Cp>, fetchImpl: typeof fetch = fetch) {
  const idWire = binding?.idWire;
  if (!isIdWire(idWire)) throw Object.assign(new Error("생성 쓰기 계약의 Id wire 형식 오류"), { code: "CLIENT.PROTOCOL_ERROR" });
  const client = typedClient(base, token, binding, fetchImpl, idWire);
  return applyFacade<C, A, Cr, Cp>(client);
}

// 계약이 create·compose를 공개하지 않으면 미확정 쓰기 결과의 타입은 전이 하나의 것(PendingResult) 그대로다. 공개하면 묶음·조합 결과를 더한 합집합이다.
// 전이만 있는 계약에서 `bundle()`을 쓰면 그 pending 결과는 `applied` 유무로 좁혀 읽는다(README의 한계).
type PendingOf<A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr>, Cp extends ComposeContractShape<Cp>> = [keyof Cr | keyof Cp] extends [never] ? PendingResult<A> : PendingWrite<A, Cr, Cp>;

// 전이 하나(apply), 공개 동작 묶음(bundle), 대상 목록 조합(compose)은 같은 /apply 경로와 같은 멱등 키·재확정 규칙을 쓴다.
function applyFacade<C extends ContractShape<C>, A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr> = {}, Cp extends ComposeContractShape<Cp> = {}>(client: ReturnType<typeof typedClient<C>>) {
  const { callManaged, ...publicClient } = client;
  return {
    ...publicClient,
    apply<const K extends keyof A & string>(request: ApplyRequest<A, K> & { readonly apply: K }, options?: ApplyOptions): Promise<ApplyResult<A[K]["idOutput"]>> {
      return client.apply(request, options);
    },
    /**
     * 서버가 공개한 전이·create를 한 요청에 묶어 원자적으로 실행한다. 전부 성공하거나 아무것도 바뀌지 않는다.
     * 원시 요청(`{ atomic: [...] }`) 또는 빌더 함수를 받는다. 빌더의 `create`가 돌려주는 핸들은 뒤 연산의 `refs`·`target`에 넣어
     * 서버가 만든 행의 id로 풀게 한다(`bundle(b => { const o = b.create("Order", {...}); b.create("Line", {...}, { order: o }); })`).
     */
    bundle(request: BundleRequest<A, Cr, Cp> | ((builder: BundleBuilder<A, Cr, Cp>) => void), options?: ApplyOptions): Promise<BundleResult<A, Cr, Cp>> {
      let body: BundleRequest<A, Cr, Cp>;
      try {
        body = typeof request === "function" ? buildBundle<A, Cr, Cp>(request) : request;
      } catch (error) {
        return Promise.reject(error);
      }
      return client.apply(body, options) as Promise<BundleResult<A, Cr, Cp>>;
    },
    /** 서버가 공개한 조합(`expose compose`): 대상 목록에 허용된 전이·생성 단계를 조합한다. */
    compose<const K extends keyof Cp & string>(request: ComposeRequest<Cp, K> & { readonly compose: K }, options?: ApplyOptions): Promise<ComposeResult<Cp, K>> {
      return client.apply(request, options) as Promise<ComposeResult<Cp, K>>;
    },
    retryPending(): Promise<readonly PendingOf<A, Cr, Cp>[]> { return client.retryPending() as Promise<readonly PendingOf<A, Cr, Cp>[]>; },
    replaceSession(token: string): Promise<readonly PendingOf<A, Cr, Cp>[]> { return client.replaceSession(token) as Promise<readonly PendingOf<A, Cr, Cp>[]>; },
  };
}

/** 빌더가 쌓은 연산을 원시 묶음 요청으로 만든다. 핸들은 `{ created: 연산번호 }`로 직렬화되고 이 빌더가 만든 것만 받는다. */
function buildBundle<A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr>, Cp extends ComposeContractShape<Cp>>(build: (builder: BundleBuilder<A, Cr, Cp>) => void): BundleRequest<A, Cr, Cp> {
  const ops: unknown[] = [];
  const mine = new WeakSet<object>();
  const wire = (handle: unknown): { created: number } => {
    if (typeof handle !== "object" || handle === null || !mine.has(handle)) {
      throw Object.assign(new Error("묶음 빌더가 만든 핸들만 참조로 쓸 수 있다"), { code: "CLIENT.PROTOCOL_ERROR" });
    }
    return { created: (handle as Created).created };
  };
  const builder = {
    create(resource: string, values: object, refs?: Record<string, unknown>) {
      const wired = refs === undefined ? {} : Object.fromEntries(Object.entries(refs).map(([field, handle]) => [field, wire(handle)]));
      ops.push({ create: resource, values, ...(Object.keys(wired).length === 0 ? {} : { refs: wired }) });
      const handle = Object.freeze({ created: ops.length - 1 });
      mine.add(handle);
      return handle;
    },
    apply(request: { readonly target: unknown }) {
      const target = request.target;
      const isHandle = typeof target === "object" && target !== null && mine.has(target);
      ops.push(isHandle ? { ...request, target: wire(target) } : request);
    },
    compose(request: object) {
      ops.push(request);
    },
  };
  build(builder as unknown as BundleBuilder<A, Cr, Cp>);
  if (ops.length === 0) throw Object.assign(new Error("묶음에 연산이 하나는 있어야 한다"), { code: "CLIENT.PROTOCOL_ERROR" });
  return { atomic: ops } as unknown as BundleRequest<A, Cr, Cp>;
}

export type ReadEnvelope<T> = {
  readonly rows: readonly DeepReadonly<T>[];
  readonly cached: boolean;
  readonly stale: boolean;
  readonly stored?: boolean;
};

export function connectTyped<C extends ContractShape<C>>(base: string, token: string | null, binding: ContractBinding<C>, fetchImpl: typeof fetch = fetch) {
  return typedClient(base, token, binding, fetchImpl);
}

function typedClient<C extends ContractShape<C>>(base: string, token: string | null, binding: ContractBinding<C>, fetchImpl: typeof fetch, idWire?: IdWireKind, validateWrite?: (request: unknown, response: unknown) => void) {
  const fingerprint = binding?.fingerprint;
  if (typeof fingerprint !== "string" || !/^[a-f0-9]{64}$/.test(fingerprint)) {
    throw Object.assign(new Error("생성 계약 식별값 형식 오류"), { code: "CLIENT.PROTOCOL_ERROR" });
  }
  const descriptors = binding.readDescriptors === undefined ? undefined : structuredClone(binding.readDescriptors);
  const decimalAggregates = structuredClone(binding.decimalAggregateDescriptors ?? {});
  const client = connect(base, token, fetchImpl, {
    contractFingerprint: fingerprint, idWire, validateWrite, identityKinds: binding.identityKinds,
    validateRead: descriptors === undefined ? undefined : (query, rows) => validateReadRows(query, rows, descriptors, idWire ?? "legacy", decimalAggregates),
  });
  return {
    ...client,
    cache: { size: client.cache.size },
    /** Grouped report over server-declared dimensions and measures. */
    async report<R extends ReportRoot<C>>(resource: R, options: ReportOptions<C, R> = {}): Promise<ReadEnvelope<ReportRow<C, R>>> {
      const descriptor = descriptors && Object.hasOwn(descriptors, resource) ? descriptors[resource].report : undefined;
      if (!descriptor) throw Object.assign(new Error("Report is not declared; regenerate the binding"), {code:"WIRE.NOT_EXPOSED"});
      if (!options || typeof options !== "object" || Array.isArray(options) || Object.keys(options).some(key => !["limit", "minCount", "order"].includes(key))) {
        throw Object.assign(new Error("Invalid report options"), {code:"WIRE.BAD_VALUE"});
      }
      if (!validReportOptions(options, descriptor)) {
        throw Object.assign(new Error("Invalid report bounds or order"), {code:"WIRE.BAD_VALUE"});
      }
      const query = {read:resource, report:true, ...options};
      return client.read(query) as Promise<ReadEnvelope<ReportRow<C, R>>>;
    },
    /** One administrator-style aggregate the contract exposes (`expose aggregate`): a total or a count with its own input and filter. */
    async aggregate(request: { readonly aggregate: string; readonly input?: Readonly<Record<string, unknown>>; readonly filter?: readonly unknown[] }): Promise<number | null> {
      if (!request || typeof request.aggregate !== "string" || !/^[A-Z][A-Za-z0-9]*\.[a-z][A-Za-z0-9]*$/.test(request.aggregate)) {
        throw Object.assign(new Error("aggregate 이름은 Resource.name 형식이어야 함"), { code: "WIRE.BAD_VALUE" });
      }
      if (Object.hasOwn(decimalAggregates, request.aggregate)) {
        throw Object.assign(new Error("Decimal aggregate requires aggregateDecimal"), { code: "WIRE.BAD_VALUE" });
      }
      // An aggregate that takes no caller filter refuses the key itself, even an empty list, so it is sent only when the caller gives one.
      const reply = await client.read({ aggregate: request.aggregate, input: request.input ?? {}, ...(request.filter === undefined ? {} : { filter: request.filter }) }) as { rows: unknown[] };
      if (reply.rows.length !== 1 || (reply.rows[0] !== null && (typeof reply.rows[0] !== "number" || !Number.isSafeInteger(reply.rows[0])))) {
        throw Object.assign(new Error("Invalid integer aggregate response"), { code: "CLIENT.PROTOCOL_ERROR" });
      }
      return reply.rows[0] as number | null;
    },
    /** A declared standalone Decimal sum, kept as an exact fixed-point string rather than a JS number. */
    async aggregateDecimal(request: { readonly aggregate: string; readonly input?: Readonly<Record<string, unknown>>; readonly filter?: readonly unknown[] }): Promise<string> {
      if (!request || typeof request.aggregate !== "string" || !Object.hasOwn(decimalAggregates, request.aggregate)) {
        throw Object.assign(new Error("No declared Decimal aggregate; regenerate the binding if needed"), { code: "WIRE.NOT_EXPOSED" });
      }
      const descriptor = decimalAggregates[request.aggregate];
      if (typeof descriptor?.type !== "string" || !descriptor.type.startsWith("Decimal<")) {
        throw Object.assign(new Error("Invalid Decimal aggregate descriptor"), { code: "CLIENT.PROTOCOL_ERROR" });
      }
      const reply = await client.read({ aggregate: request.aggregate, input: request.input ?? {}, ...(request.filter === undefined ? {} : { filter: request.filter }) }) as { rows: unknown[] };
      const value = reply.rows[0];
      if (reply.rows.length !== 1 || typeof value !== "string" || !validDecimal(value, descriptor.type)) {
        throw Object.assign(new Error("Invalid Decimal aggregate response"), { code: "CLIENT.PROTOCOL_ERROR" });
      }
      return value;
    },
    read<R extends Root<C>, const S extends readonly SelectItem<C, R>[]>(query: {
      readonly read: R;
      readonly select: S & CheckSel<S>;
      readonly sort?: readonly SortItem<C, R>[];
      readonly limit?: number;
    } & OffsetOpt<C, R> & CursorOpt<C, R> & FilterOpt<C, R>): Promise<ReadEnvelope<Row<C, R, S>>> {
      return client.read(query) as Promise<ReadEnvelope<Row<C, R, S>>>;
    },
    subscribeRead<R extends Root<C>, const S extends readonly SelectItem<C, R>[]>(query: {
      readonly read: R;
      readonly select: S & CheckSel<S>;
      readonly sort?: readonly SortItem<C, R>[];
      readonly limit?: number;
    } & OffsetOpt<C, R> & CursorOpt<C, R> & FilterOpt<C, R>, signal?: AbortSignal): AsyncGenerator<{
      readonly type: "snapshot" | "changed";
      readonly rows: readonly DeepReadonly<Row<C, R, S>>[];
    }, void, unknown> {
      return client.subscribeRead(structuredClone(query), signal) as AsyncGenerator<{
        readonly type: "snapshot" | "changed";
        readonly rows: readonly DeepReadonly<Row<C, R, S>>[];
      }, void, unknown>;
    },
  };
}

function validTime(value: string): boolean {
  if (value.length < 20 || value.length > 35) return false;
  const m = /^(\d{4})-(\d{2})-(\d{2})[Tt](\d{2}):(\d{2}):(\d{2})(?:\.\d+)?(?:[Zz]|([+-])(\d{2}):(\d{2}))$/.exec(value);
  if (!m || m[0] !== value) return false;
  const [year, month, day, hour, minute, second] = m.slice(1, 7).map(Number);
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  return year > 0 && month >= 1 && month <= 12 && day >= 1 && day <= days[month - 1] && hour <= 23 && minute <= 59 && second <= 60 &&
    (!m[7] || Number(m[8]) <= 23 && Number(m[9]) <= 59);
}

// PostgreSQL normalizes a legal RFC3339 input to UTC. Crossing the year boundary
// can produce year 10000 or 1 BC even when the input used a four-digit AD year.
// Read outputs must accept that exact representation without widening input validation.
function validReadTime(value: string): boolean {
  if (validTime(value)) return true;
  const m = /^(10000|0001)-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.\d{1,6})?\+00:00( BC)?$/.exec(value);
  if (!m || m[0] !== value || (m[1] === "0001") !== (m[7] === " BC")) return false;
  const [, year, monthText, dayText, hourText, minuteText, secondText] = m;
  const month = Number(monthText), day = Number(dayText);
  // 1 BC corresponds to astronomical year 0; both boundary years are leap years.
  const days = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  return (year === "10000" || year === "0001") && month >= 1 && month <= 12 && day >= 1 && day <= days[month - 1] &&
    Number(hourText) <= 23 && Number(minuteText) <= 59 && Number(secondText) <= 60;
}

function validEmail(value: string): boolean {
  if (value.includes("\0") || /\p{White_Space}/u.test(value)) return false;
  const at = value.indexOf("@");
  if (at <= 0 || at !== value.lastIndexOf("@")) return false;
  const domain = value.slice(at + 1);
  return domain.length > 0 && domain.includes(".") && !domain.startsWith(".") && !domain.endsWith(".");
}

function validDate(value: string): boolean {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!m || m[0] !== value) return false;
  const [year, month, day] = m.slice(1).map(Number);
  if (year === 0 || month < 1 || month > 12) return false;
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  return day >= 1 && day <= days[month - 1];
}

function validDecimal(value: string, type: string): boolean {
  const match = /^Decimal<(0|[1-9][0-9]*),(0|[1-9][0-9]*)>$/.exec(type);
  if (!match || match[0] !== type) return false;
  const precision = Number(match[1]);
  const scale = Number(match[2]);
  if (!Number.isInteger(precision) || precision < 1 || precision > 38 || !Number.isInteger(scale) || scale < 0 || scale > precision || value.length > 41) return false;
  const valueMatch = /^(-?)(0|[1-9][0-9]*)(?:\.([0-9]+))?$/.exec(value);
  if (!valueMatch || valueMatch[0] !== value) return false;
  const [, , integer, fraction] = valueMatch;
  if ((fraction?.length ?? 0) > scale || (scale === 0 && fraction !== undefined)) return false;
  const integerDigits = integer === "0" ? 0 : integer.length;
  return integerDigits <= precision - scale;
}

function validJson(value: unknown, seen = new Set<object>()): boolean {
  if (value === null || typeof value === "string" || typeof value === "boolean") return true;
  if (typeof value === "number") return Number.isFinite(value);
  if (typeof value !== "object" || seen.has(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  if (!Array.isArray(value) && prototype !== Object.prototype && prototype !== null) return false;
  if (Object.getOwnPropertySymbols(value).length !== 0) return false;
  seen.add(value);
  const valid = Array.isArray(value)
    ? Object.keys(value).length === value.length && value.every((item) => validJson(item, seen))
    : Object.values(value).every((item) => validJson(item, seen));
  seen.delete(value);
  return valid;
}

// Validate the whole bounded descriptor even when a nullable or optional value is absent.
// This mirrors the compiler's two Record levels, eight fields and nested List cap.
function validRecordDescriptor(d: ScalarDescriptor, depth: number): boolean {
  if (!d || typeof d !== "object" || Array.isArray(d) || typeof d.type !== "string") return false;
  if (d.type === "Record") {
    if (depth >= 2 || !d.fields || typeof d.fields !== "object" || Array.isArray(d.fields)) return false;
    const keys = Object.keys(d.fields);
    return keys.length >= 1 && keys.length <= 8 && keys.every(key =>
      /^[A-Za-z_][A-Za-z0-9_]{0,63}$/.exec(key)?.[0] === key &&
      !["__proto__", "constructor", "prototype"].includes(key) &&
      validRecordDescriptor(d.fields![key], depth + 1));
  }
  if (["Text", "Int", "Bool"].includes(d.type)) return true;
  const list = /^List<(Text|Int|Bool),([1-9][0-9]?)>$/.exec(d.type);
  return !!list && list[0] === d.type && Number(list[2]) <= 8;
}

function validScalar(value: unknown, d: ScalarDescriptor, wire: IdWireKind, depth = 0): boolean {
  if (!d || typeof d !== "object" || Array.isArray(d) || typeof d.type !== "string") return false;
  if (d.type === "Record") {
    if (depth === 0 && !validRecordDescriptor(d, depth)) return false;
    if (depth >= 2 || !d.fields) return false;
    const keys = Object.keys(d.fields);
    if (value === null) return d.nullable === true;
    if (!value || typeof value !== "object" || Array.isArray(value)) return false;
    const prototype = Object.getPrototypeOf(value);
    if (prototype !== Object.prototype && prototype !== null) return false;
    if (Object.getOwnPropertySymbols(value).length !== 0 || Object.keys(value).some(key => !Object.hasOwn(d.fields!, key))) return false;
    const record = value as Record<string, unknown>;
    return keys.every(key => Object.hasOwn(record, key) ? validScalar(record[key], d.fields![key], wire, depth + 1) : d.fields![key]?.optional === true);
  }
  if (depth > 0 && !["Text", "Int", "Bool"].includes(d.type) && !d.type.startsWith("List<")) return false;
  if (depth > 0 && d.type === "Text" && value !== null) {
    return typeof value === "string" && !value.includes("\0") && !/[\uD800-\uDFFF]/u.test(value) && new TextEncoder().encode(value).length <= 4096;
  }
  if (d.type.startsWith("List<")) {
    const match = /^List<(Text|Int|Bool),([1-9][0-9]?)>$/.exec(d.type);
    if (!match || match[0] !== d.type || Number(match[2]) > (depth > 0 ? 8 : 64)) return false;
    if (value === null) return d.nullable === true;
    if (!Array.isArray(value) || value.length > Number(match[2]) || Object.keys(value).length !== value.length) return false;
    for (let i = 0; i < value.length; i++) if (!Object.hasOwn(value, i)) return false;
    return value.every(item => {
      switch (match[1]) {
        case "Text": return typeof item === "string" && !item.includes("\0") && !/[\uD800-\uDFFF]/u.test(item) && new TextEncoder().encode(item).length <= 4096;
        case "Int": return typeof item === "number" && Number.isSafeInteger(item);
        case "Bool": return typeof item === "boolean";
        default: return false;
      }
    });
  }
  if (value === null) return d.type === "Json" || d.nullable === true;
  if (d.range !== undefined) {
    if (!Array.isArray(d.range) || d.range.length !== 2 || !d.range.every(Number.isSafeInteger)) return false;
    const measured = typeof value === "string" ? [...value].length : typeof value === "number" ? value : NaN;
    if (!Number.isSafeInteger(measured) || measured < d.range[0] || measured > d.range[1]) return false;
  }
  if (d.type.startsWith("Decimal<")) return typeof value === "string" && validDecimal(value, d.type);
  switch (d.type) {
    case "Id": case "Ref":
      return wire === "legacy" ? typeof value === "string" && /^[0-9]+$/.test(value) : validResultId(value, wire);
    case "Uuid": return typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value);
    case "Bool": return typeof value === "boolean";
    // The JS decoder rejects an Int that cannot retain its exact integer value.
    case "Int": return typeof value === "number" && Number.isSafeInteger(value);
    case "Int64": {
      if (typeof value !== "string" || value.length > 20 || !/^(0|-?[1-9][0-9]*)$/.test(value)) return false;
      const n = BigInt(value);
      return n >= -9223372036854775808n && n <= 9223372036854775807n && n.toString() === value;
    }
    case "Float": return typeof value === "number" && Number.isFinite(value);
    case "Text": case "Url": return typeof value === "string" && !value.includes("\0");
    case "Email": return typeof value === "string" && validEmail(value);
    case "Date": return typeof value === "string" && validDate(value);
    case "Time": return typeof value === "string" && validTime(value);
    case "Json": return validJson(value);
    case "Enum": return typeof value === "string" && Array.isArray(d.values) && d.values.includes(value);
    default: return false;
  }
}

function validateRecord(value: unknown, fields: Readonly<Record<string, ScalarDescriptor>>, wire: IdWireKind, code: string): asserts value is Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value) || !fields || typeof fields !== "object" || Array.isArray(fields)) {
    throw Object.assign(new Error("확장 값은 계약에 맞는 객체여야 함"), { code });
  }
  const record = value as Record<string, unknown>;
  if (Object.keys(record).length !== Object.keys(fields).length ||
      !Object.entries(fields).every(([key, d]) => Object.hasOwn(record, key) && d && validScalar(record[key], d, wire))) {
    throw Object.assign(new Error("확장 값이 생성 계약과 다름"), { code });
  }
}

type ReadDescription = {
  readonly root: boolean;
  readonly maxRows: number;
  readonly traverseDepth?: 3 | 4;
  readonly fields: Readonly<Record<string, ScalarDescriptor>>;
  readonly traverse: Readonly<Record<string, {readonly target: string; readonly select: readonly string[]}>>;
  readonly traverseMany?: Readonly<Record<string, {readonly target: string; readonly select: readonly string[]; readonly maxLimit: number}>>;
  readonly report?: ReportDescription;
};

type ReportDescription = { readonly maxRows: number; readonly fields: Readonly<Record<string, ScalarDescriptor>> };
function validReportOptions(request: {limit?: unknown; minCount?: unknown; order?: unknown}, descriptor: ReportDescription): boolean {
  return Number.isSafeInteger(descriptor.maxRows) && descriptor.maxRows >= 1 && descriptor.maxRows <= 100 &&
    (request.limit === undefined || (typeof request.limit === "number" && Number.isSafeInteger(request.limit) && request.limit >= 1 && request.limit <= descriptor.maxRows)) &&
    (request.minCount === undefined || (typeof request.minCount === "number" && Number.isSafeInteger(request.minCount) && request.minCount >= 1)) &&
    (request.order === undefined || request.order === "dimensions" || request.order === "countDesc" ||
      (request.order === "sumDesc" && Object.hasOwn(descriptor.fields, "sum")));
}

function validateReadRows(query: unknown, rows: unknown[], descriptors: Readonly<Record<string, ReadDescription>>, wire: IdWireKind, decimalAggregates: Readonly<Record<string, ScalarDescriptor>>) {
  function reject(): never { throw Object.assign(new Error("읽기 값이 생성 계약과 다름"), {code: "CLIENT.PROTOCOL_ERROR"}); }
  if (!query || typeof query !== "object" || Array.isArray(query)) reject();
  if (Object.hasOwn(query, "report")) {
    const request = query as {read?: unknown; report?: unknown; limit?: number; minCount?: number; order?: unknown};
    if (request.report !== true || typeof request.read !== "string" || !Object.hasOwn(descriptors, request.read)) reject();
    const descriptor = descriptors[request.read].report;
    if (!descriptor || !validReportOptions(request, descriptor) || rows.length > Math.min(request.limit ?? descriptor.maxRows, descriptor.maxRows)) reject();
    for (const row of rows) {
      validateRecord(row, descriptor.fields, wire, "CLIENT.PROTOCOL_ERROR");
      if (typeof row.count !== "number" || row.count < (request.minCount ?? 1)) reject();
    }
    return;
  }
  // A standalone aggregate (`expose aggregate`) answers one scalar row; the server decides who may ask and for which input.
  const aggregate = (query as {aggregate?: unknown}).aggregate;
  if (typeof aggregate === "string") {
    if (rows.length !== 1) reject();
    const value = rows[0];
    if (Object.hasOwn(decimalAggregates, aggregate)) {
      const descriptor = decimalAggregates[aggregate];
      if (typeof descriptor?.type !== "string" || typeof value !== "string" || !validDecimal(value, descriptor.type)) reject();
    } else if (value !== null && (typeof value !== "number" || !Number.isSafeInteger(value))) reject();
    return;
  }
  const request = query as {read: string; select: unknown[]; limit?: number};
  const resource = Object.hasOwn(descriptors, request.read) ? descriptors[request.read] : undefined;
  if (!resource?.root || !Array.isArray(request.select) || request.select.length === 0 ||
    (request.limit !== undefined && (!Number.isSafeInteger(request.limit) || request.limit < 1 || request.limit > resource.maxRows)) ||
    rows.length > Math.min(request.limit ?? resource.maxRows, resource.maxRows)) reject();
  const maxDepth = resource.traverseDepth ?? 2;
  if (maxDepth !== 2 && maxDepth !== 3 && maxDepth !== 4) reject();
  // Validate the entire declared selection even when a relation is null in the response.
  function checkToOneSelection(description: ReadDescription, selection: unknown[], allowed: readonly string[], remaining: number) {
    const seen = new Set<string>();
    for (const item of selection) {
      const key = typeof item === "string" ? item : item && typeof item === "object" && !Array.isArray(item) && Object.keys(item).length === 1 ? Object.keys(item)[0] : reject();
      if (!allowed.includes(key) || seen.has(key)) reject();
      seen.add(key);
      if (typeof item === "string") {
        if (!Object.hasOwn(description.fields, key)) reject();
        continue;
      }
      if (remaining < 1 || !Object.hasOwn(description.traverse, key)) reject();
      const relation = description.traverse[key];
      const target = Object.hasOwn(descriptors, relation.target) ? descriptors[relation.target] : undefined;
      const sub = (item as Record<string, unknown>)[key];
      if (!target || !sub || typeof sub !== "object" || Array.isArray(sub) || Object.keys(sub).length !== 1 || !Object.hasOwn(sub, "select")) reject();
      const fields = (sub as {select: unknown}).select;
      if (!Array.isArray(fields)) reject();
      checkToOneSelection(target, fields, relation.select, remaining - 1);
    }
  }
  function record(value: unknown, description: ReadDescription, selection: unknown[], allowed?: readonly string[], remaining = maxDepth - 1) {
    if (!value || typeof value !== "object" || Array.isArray(value)) reject();
    const row = value as Record<string, unknown>;
    const selected = new Set<string>();
    for (const item of selection) {
      const key = typeof item === "string" ? item : item && typeof item === "object" && !Array.isArray(item) && Object.keys(item).length === 1 ? Object.keys(item)[0] : reject();
      if (selected.has(key)) reject();
      if (!Object.hasOwn(row, key)) reject();
      selected.add(key);
      if (typeof item === "string") {
        if ((allowed && !allowed.includes(key)) || !Object.hasOwn(description.fields, key)) reject();
        const d = description.fields[key];
        const scalarValid = d.type === "Id" || d.type === "Ref" ? row[key] === null ? d.nullable : validResultId(row[key], wire)
          : d.type === "Time" ? row[key] === null ? d.nullable : typeof row[key] === "string" && validReadTime(row[key])
          : validScalar(row[key], d, wire);
        if (!scalarValid) reject();
      } else {
        if (remaining < 1 || (allowed && (!allowed.includes(key) || !Object.hasOwn(description.traverse, key)))) reject();
        const sub = (item as Record<string, unknown>)[key];
        if (!sub || typeof sub !== "object" || Array.isArray(sub) || !Object.hasOwn(sub, "select")) reject();
        const fields = (sub as {select: unknown[]}).select;
        if (!Array.isArray(fields) || new Set(fields).size !== fields.length) reject();
        if (Object.hasOwn(description.traverse, key)) {
          const relation = description.traverse[key];
          const target = Object.hasOwn(descriptors, relation.target) ? descriptors[relation.target] : undefined;
          if (Object.keys(sub).length !== 1 || !target) reject();
          checkToOneSelection(target, fields, relation.select, remaining - 1);
          if (row[key] !== null) record(row[key], target, fields, relation.select, remaining - 1);
        } else {
          const relations = description.traverseMany;
          if (!relations || !Object.hasOwn(relations, key)) reject();
          const relation = relations[key];
          const target = Object.hasOwn(descriptors, relation.target) ? descriptors[relation.target] : undefined;
          const keys = Object.keys(sub);
          if (!target || fields.length === 0 || !Number.isSafeInteger(relation.maxLimit) || relation.maxLimit < 1 || keys.some(k => k !== "select" && k !== "limit")) reject();
          const limit = (sub as {limit?: unknown}).limit ?? relation.maxLimit;
          if (!Number.isSafeInteger(limit) || (limit as number) < 1 || (limit as number) > relation.maxLimit ||
            !fields.every(field => typeof field === "string" && relation.select.includes(field)) ||
            !Array.isArray(row[key]) || (row[key] as unknown[]).length > (limit as number)) reject();
          for (const child of row[key] as unknown[]) record(child, target, fields, relation.select, 0);
        }
      }
    }
    if (Object.keys(row).length !== selected.size) reject();
  }
  for (const row of rows) record(row, resource, request.select);
}

type PendingWriteExtension<W extends ExtensionContractShape<W>> = keyof W extends never ? never : WriteExtensionResult<W[keyof W]["output"]>;

export function connectTypedExtensions<C extends ContractShape<C>, A extends ApplyContractShape<A>, E extends ExtensionContractShape<E> = {}, W extends ExtensionContractShape<W> = {}, O extends ExtensionContractShape<O> = {}, Cr extends CreateContractShape<Cr> = {}, Cp extends ComposeContractShape<Cp> = {}>(
  base: string, token: string | null,
  binding: ApplyBinding<C, A> & WriteBinding<Cr, Cp> & { readonly readDescriptors: ReadDescriptors<C>; readonly __extensions?: E; readonly extensions?: ExtensionDescriptors<E>; readonly __writes?: W; readonly writeExtensions?: WriteExtensionDescriptors<W>; readonly __operations?: O; readonly operations?: ExtensionDescriptors<O> },
  fetchImpl: typeof fetch = fetch,
) {
  if (!binding?.readDescriptors || typeof binding.readDescriptors !== "object" || Array.isArray(binding.readDescriptors)) {
    throw Object.assign(new Error("생성 읽기 descriptor가 필요함. prototype binding을 다시 생성해야 함"), {code: "CLIENT.PROTOCOL_ERROR"});
  }
  const wire = binding.idWire;
  if (!isIdWire(wire)) throw Object.assign(new Error("생성 계약의 Id wire 형식 오류"), {code:"CLIENT.PROTOCOL_ERROR"});
  const fingerprint = binding.fingerprint;
  const descriptors = structuredClone(binding.extensions ?? {}) as ExtensionDescriptors<E>;
  const writes = structuredClone(binding.writeExtensions ?? {}) as WriteExtensionDescriptors<W>;
  const operations = structuredClone(binding.operations ?? {}) as ExtensionDescriptors<O> & Partial<Record<keyof O, { readonly lifetime?: "sync" | "durable" }>>;
  const hasDurableOperations = Object.values(operations as Record<string, { readonly lifetime?: string }>).some((descriptor) => descriptor?.lifetime === "durable");
  const stable = {fingerprint, idWire:wire, identityKinds:binding.identityKinds, readDescriptors:structuredClone(binding.readDescriptors), decimalAggregateDescriptors:structuredClone(binding.decimalAggregateDescriptors ?? {})};
  const raw = typedClient<C>(base, token, stable, fetchImpl, wire, (request, response) => {
    const req = request as Record<string, unknown>;
    const res = response as Record<string, unknown>;
    const name = req.extension;
    if (typeof name !== "string" || !Object.hasOwn(writes, name) || res.contractFingerprint !== fingerprint) {
      throw Object.assign(new Error("생성 WRITE 응답 계약과 서버 계약이 다름"), {code:"CLIENT.PROTOCOL_ERROR"});
    }
    validateRecord(res.output, writes[name as keyof W].output, wire, "CLIENT.PROTOCOL_ERROR");
  });
  const { callExtension, callOperation, ...client } = applyFacade<C, A, Cr, Cp>(raw);
  const managed = hasDurableOperations
    ? createJobsClient((path, body) => raw.callManaged(path, body), {
      fingerprint, idWire: wire, operations: operations as OperationDescriptors<O>,
    })
    : undefined;
  const managedApi = managed ? (({ files, events, ...jobs }) => ({ jobs, files, events }))(managed) : undefined;
  return {
    ...client,
    ...createInfrastructureClient((route, body) => raw.callManaged(route, body), fingerprint),
    rag: createRagClient((route, body) => raw.callManaged(route, body), fingerprint),
    ...(managedApi ?? {}),
    async extension<const K extends keyof E & string>(name: K, input: E[K]["input"]): Promise<DeepReadonly<E[K]["output"]>> {
      if (!Object.hasOwn(descriptors, name)) throw Object.assign(new Error("생성 계약에 없는 확장"), { code: "WIRE.NOT_EXPOSED" });
      const descriptor = descriptors[name];
      const snapshot = structuredClone(input);
      validateRecord(snapshot, descriptor.input, wire, "WIRE.BAD_VALUE");
      const output = await callExtension(name, snapshot);
      validateRecord(output, descriptor.output, wire, "CLIENT.PROTOCOL_ERROR");
      return Object.freeze(output) as DeepReadonly<E[K]["output"]>;
    },
    async operation<const K extends keyof O & string>(name: K, input: O[K]["input"]): Promise<DeepReadonly<O[K]["output"]>> {
      if (!Object.hasOwn(operations, name)) throw Object.assign(new Error("생성 계약에 없는 operation"), {code:"WIRE.NOT_EXPOSED"});
      const descriptor = operations[name];
      const snapshot = structuredClone(input);
      validateRecord(snapshot, descriptor.input, wire, "WIRE.BAD_VALUE");
      const output = await callOperation(name, snapshot);
      validateRecord(output, descriptor.output, wire, "CLIENT.PROTOCOL_ERROR");
      return Object.freeze(output) as DeepReadonly<O[K]["output"]>;
    },
    async writeExtension<const K extends keyof W & string>(name: K, input: W[K]["input"], options?: ApplyOptions): Promise<WriteExtensionResult<W[K]["output"]>> {
      if (!Object.hasOwn(writes, name)) throw Object.assign(new Error("생성 계약에 없는 WRITE 확장"), {code:"WIRE.NOT_EXPOSED"});
      const snapshot = structuredClone(input);
      validateRecord(snapshot, writes[name].input, wire, "WIRE.BAD_VALUE");
      return raw.apply({extension:name, input:snapshot}, options);
    },
    retryPending(): Promise<readonly ((PendingOf<A, Cr, Cp> | PendingWriteExtension<W>) & {readonly key:string})[]> { return raw.retryPending() as Promise<readonly ((PendingOf<A, Cr, Cp> | PendingWriteExtension<W>) & {readonly key:string})[]>; },
    replaceSession(token: string): Promise<readonly ((PendingOf<A, Cr, Cp> | PendingWriteExtension<W>) & {readonly key:string})[]> { return raw.replaceSession(token) as Promise<readonly ((PendingOf<A, Cr, Cp> | PendingWriteExtension<W>) & {readonly key:string})[]>; },
  };
}
