import { connect, isIdWire, validResultId, validTime, validDecimal, validScalar, validateRecord, type ApplyOptions } from "./transport.ts";
import { createJobsClient, createOAuthClient } from "./jobs.ts";
import type { ReadWebSocketOptions } from "./query-websocket.ts";
import { createInfrastructureClient } from "./infrastructure.ts";
import { createRagClient } from "./rag.ts";
import { createPrivacyClient } from "./privacy.ts";
import { encodeRequestJson, freezeDataTree, snapshotJsonValue } from "./json-validation.ts";
import type { ContractBinding, ContractShape, Root, SelectItem, CheckSel, FilterItem, SortItem, Row, DeepReadonly, ApplyBinding, ApplyContractShape, ApplyRequest, ApplyResult, PendingResult, IdWireKind, WriteBinding, CreateContractShape, ComposeContractShape, BundleRequest, BundleBuilder, BundleResult, ComposeRequest, ComposeResult, UpsertRoot, UpsertRequest, UpsertResult, PendingWrite, ExtensionContractShape, ExtensionDescriptors, OperationDescriptors, StreamOperationNames, ScalarDescriptor, ReadDescriptors, WriteExtensionDescriptors, WriteExtensionResult, OffsetOpt, CursorOpt, ReportRoot, ReportRow, ReportOptions, WindowRoot, WindowName, WindowField, WindowOptions, WindowRow, FilterOpt } from "../engine/generic.ts";

function requestSnapshot<T>(input: T, strict = false): T {
  try {
    return (strict ? snapshotJsonValue(input, Number.MAX_SAFE_INTEGER) : JSON.parse(encodeRequestJson(input))) as T;
  } catch {
    throw Object.assign(new Error("Invalid request JSON"), {code:"WIRE.BAD_VALUE"});
  }
}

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
  const { callManaged, eventScope, invalidateMutationReceipt, ...publicClient } = client;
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
    /**
     * 서버가 공개한 자연키 쓰기(`expose upsert`): 같은 키의 행이 없으면 `values`로 만들고, 호출자에게 보이는 행이 있으면 선언한
     * 전이를 `update` 입력으로 적용한다. 충돌 키와 전이는 서버 정의가 정하며 호출자가 보내지 않는다. 같은 멱등 키·재확정 규칙을 쓴다.
     */
    upsert<const K extends UpsertRoot<Cr>>(request: UpsertRequest<A, Cr, K>, options?: ApplyOptions): Promise<UpsertResult<Cr[K]["idOutput"]>> {
      return client.apply(request, options) as unknown as Promise<UpsertResult<Cr[K]["idOutput"]>>;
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
  const mine = new WeakMap<object, { index: number; resource: string }>();
  let open = true;
  const fail = (message: string): never => { throw Object.assign(new Error(message), { code: "CLIENT.PROTOCOL_ERROR" }); };
  const requireOpen = () => { if (!open) fail("Bundle builder is closed"); };
  // Inspect own data descriptors before reading reference identities or
  // copying request properties. JSON round-tripping would erase handle identity.
  const data = (value: unknown): Record<string, unknown> => {
    if (!value || typeof value !== "object" || Array.isArray(value) ||
        ![null, Object.prototype].includes(Object.getPrototypeOf(value)) ||
        Object.getOwnPropertySymbols(value).length !== 0) {
      return fail("Bundle builder expects a data object");
    }
    const entries: [string, unknown][] = [];
    for (const [key, descriptor] of Object.entries(Object.getOwnPropertyDescriptors(value))) {
      if (!descriptor.enumerable) {
        if (key === "toJSON") fail("Bundle builder rejects serialization hooks");
        continue;
      }
      if (!("value" in descriptor)) fail("Bundle builder rejects accessors");
      entries.push([key, descriptor.value]);
    }
    return Object.fromEntries(entries);
  };
  const wire = (handle: unknown, resource?: string): { created: number } => {
    const entry = typeof handle === "object" && handle !== null ? mine.get(handle) : undefined;
    if (!entry || (resource !== undefined && entry.resource !== resource)) {
      return fail("Bundle reference must be a matching handle from this builder");
    }
    return { created: entry.index };
  };
  const builder = {
    create(resource: string, values: object, refs?: Record<string, unknown>) {
      requireOpen();
      if (typeof resource !== "string") fail("Invalid bundle resource");
      const wired = refs === undefined ? {} : Object.fromEntries(Object.entries(data(refs)).map(([field, handle]) => [field, wire(handle)]));
      const op = requestSnapshot({ create: resource, values, ...(Object.keys(wired).length === 0 ? {} : { refs: wired }) });
      const handle = Object.freeze({ created: ops.length });
      mine.set(handle, { index: ops.length, resource });
      ops.push(op);
      return handle;
    },
    apply(request: { readonly target: unknown }) {
      requireOpen();
      const record = data(request);
      const target = record.target;
      if (typeof target === "object" && target !== null && (mine.has(target) || Object.hasOwn(target, "created"))) {
        if (typeof record.apply !== "string") fail("Invalid bundle transition");
        const name = record.apply as string;
        record.target = wire(target, name.split(".")[0]);
      }
      ops.push(requestSnapshot(record));
    },
    compose(request: object) {
      requireOpen();
      // The new nested reference is a matching direct-create handle, never
      // an arbitrary numeric index passed through the callback builder.
      // Existing ID-target requests retain their original JSON snapshot path.
      let targets: unknown;
      let createdTarget: boolean;
      try {
        const descriptor = request !== null && typeof request === "object"
          ? Object.getOwnPropertyDescriptor(request, "targets") : undefined;
        targets = descriptor && descriptor.enumerable && "value" in descriptor ? descriptor.value : undefined;
        createdTarget = typeof targets === "object" && targets !== null && (mine.has(targets) || Object.hasOwn(targets, "created"));
      } catch {
        throw Object.assign(new Error("Invalid request JSON"), {code:"WIRE.BAD_VALUE"});
      }
      if (createdTarget && typeof targets === "object" && targets !== null) {
        const record = data(request);
        if (typeof record.compose !== "string" || Object.hasOwn(targets, "ids")) fail("Invalid bundle compose target");
        record.targets = wire(targets, record.compose as string);
        ops.push(requestSnapshot(record));
      } else {
        ops.push(requestSnapshot(request));
      }
    },
  };
  try {
    const result: unknown = build(builder as unknown as BundleBuilder<A, Cr, Cp>);
    // A void callback can still be async in TypeScript. Reject it instead of
    // sending only the synchronous prefix; observe a later rejection.
    let asynchronous = result instanceof Promise;
    if (asynchronous) {
      void (result as Promise<unknown>).catch(() => {});
    } else {
      // instanceof is realm-local. Ask the native Promise intrinsic to
      // observe a genuine foreign Promise's rejection as well, without
      // reading or calling an arbitrary returned object's then property.
      try {
        void Promise.prototype.then.call(result, undefined, () => {});
        asynchronous = true;
      } catch {
        // Ordinary synchronous return values are not Promise receivers.
      }
    }
    if (asynchronous) fail("Bundle builder callback must be synchronous");
    if (ops.length === 0) fail("묶음에 연산이 하나는 있어야 한다");
  } finally {
    open = false;
  }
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

function validIntegerAggregateRows(rows: readonly unknown[]): rows is readonly [number | null] {
  return rows.length === 1 && (rows[0] === null || (typeof rows[0] === "number" && Number.isSafeInteger(rows[0])));
}

function validDecimalAggregateRows(rows: readonly unknown[], descriptor: ScalarDescriptor | undefined): rows is readonly [string] {
  return rows.length === 1 && typeof descriptor?.type === "string" &&
    typeof rows[0] === "string" && validDecimal(rows[0], descriptor.type);
}

/** Optional typed-read checks; the legacy response representation is unchanged by default. */
export type TypedReadOptions = { readonly rejectUnsafeJsonIntegers?: boolean };

/** Inspect a previously validated JSON data tree without recursive traversal.
 * This is not lexical decimal fidelity: JSON.parse has already rounded numbers.
 */
function hasUnsafeJsonInteger(value: unknown): boolean {
  const pending: unknown[] = [value];
  while (pending.length) {
    const next = pending.pop();
    if (typeof next === "number" && Number.isInteger(next) && !Number.isSafeInteger(next)) return true;
    if (next !== null && typeof next === "object") {
      for (const child of Object.values(next)) pending.push(child);
    }
  }
  return false;
}

function typedClient<C extends ContractShape<C>>(base: string, token: string | null, binding: ContractBinding<C>, fetchImpl: typeof fetch, idWire?: IdWireKind, validateWrite?: (request: unknown, response: unknown, observational?: boolean) => void, rejectUnsafeJsonIntegers = false) {
  const fingerprint = binding?.fingerprint;
  if (typeof fingerprint !== "string" || !/^[a-f0-9]{64}$/.test(fingerprint)) {
    throw Object.assign(new Error("생성 계약 식별값 형식 오류"), { code: "CLIENT.PROTOCOL_ERROR" });
  }
  const descriptors = binding.readDescriptors === undefined ? undefined : structuredClone(binding.readDescriptors);
  const decimalAggregates = structuredClone(binding.decimalAggregateDescriptors ?? {});
  const validateRead = descriptors !== undefined
    ? (query: unknown, rows: unknown[]) => validateReadRows(query, rows, descriptors, idWire ?? "legacy", decimalAggregates, rejectUnsafeJsonIntegers)
    : Object.keys(decimalAggregates).length === 0 ? undefined : (query: unknown, rows: unknown[]) => {
      // A compatibility binding may omit root read descriptors but still
      // declare Decimal aggregates. Validate those known results before cache;
      // unrelated legacy raw reads keep their existing behavior.
      const name = query && typeof query === "object" && !Array.isArray(query)
        ? (query as {aggregate?: unknown}).aggregate : undefined;
      if (typeof name === "string" && Object.hasOwn(decimalAggregates, name) &&
          !validDecimalAggregateRows(rows, decimalAggregates[name])) {
        throw Object.assign(new Error("Invalid Decimal aggregate response"), { code: "CLIENT.PROTOCOL_ERROR" });
      }
    };
  const client = connect(base, token, fetchImpl, {
    contractFingerprint: fingerprint, idWire, validateWrite, identityKinds: binding.identityKinds, validateRead,
  });
  return {
    ...client,
    cache: { size: client.cache.size },
    invalidateMutationReceipt: () => client.cache.invalidate(),
    /** Grouped report over server-declared dimensions and measures. */
    async report<R extends ReportRoot<C>>(resource: R, options: ReportOptions<C, R> = {} as ReportOptions<C, R>): Promise<ReadEnvelope<ReportRow<C, R>>> {
      const descriptor: ReportDescription | undefined = descriptors && Object.hasOwn(descriptors, resource) ? descriptors[resource].report : undefined;
      if (!descriptor) throw Object.assign(new Error("Report is not declared; regenerate the binding"), {code:"WIRE.NOT_EXPOSED"});
      const allowedFilters = descriptor.definition?.filter;
      const permitsFilter = Array.isArray(allowedFilters) && allowedFilters.length > 0;
      if (!options || typeof options !== "object" || Array.isArray(options) || Object.keys(options).some(key =>
          !["limit", "minCount", "order"].includes(key) && !(key === "filter" && permitsFilter))) {
        throw Object.assign(new Error("Invalid report options"), {code:"WIRE.BAD_VALUE"});
      }
      options = requestSnapshot(options);
      const filter = (options as {readonly filter?: unknown}).filter;
      if (!validReportOptions(options, descriptor)) {
        throw Object.assign(new Error("Invalid report bounds or order"), {code:"WIRE.BAD_VALUE"});
      }
      if (filter !== undefined && !validReportCallerFilter(filter, allowedFilters)) {
        throw Object.assign(new Error("Invalid declared report caller filter"), {code:"WIRE.BAD_VALUE"});
      }
      const query = {read:resource, report:true, ...options};
      return client.read(query) as Promise<ReadEnvelope<ReportRow<C, R>>>;
    },
    /** Declared window projections: rank, row number, running or moving aggregates over policy-visible rows, bounded by the definition. */
    async window<R extends WindowRoot<C>, W extends WindowName<C, R>, S extends WindowField<C, R> = never>(resource: R, options: WindowOptions<C, R, W, S>): Promise<ReadEnvelope<WindowRow<C, R, W, S>>> {
      const descriptor = descriptors && Object.hasOwn(descriptors, resource) ? descriptors[resource].window : undefined;
      if (!descriptor) throw Object.assign(new Error("Window is not declared; regenerate the binding"), {code:"WIRE.NOT_EXPOSED"});
      if (!options || typeof options !== "object" || Array.isArray(options) || Object.keys(options).some(key => !["window", "select", "partition", "rankAtMost", "limit"].includes(key))) {
        throw Object.assign(new Error("Invalid window options"), {code:"WIRE.BAD_VALUE"});
      }
      options = requestSnapshot(options);
      if (!validWindowOptions(options, descriptor)) throw Object.assign(new Error("Invalid window request"), {code:"WIRE.BAD_VALUE"});
      const query = {read:resource, ...options, select: options.select ?? []};
      return client.read(query) as Promise<ReadEnvelope<WindowRow<C, R, W, S>>>;
    },
    /** One administrator-style aggregate the contract exposes (`expose aggregate`): a total or a count with its own input and filter. */
    async aggregate(request: { readonly aggregate: string; readonly input?: Readonly<Record<string, unknown>>; readonly filter?: readonly unknown[] }): Promise<number | null> {
      request = requestSnapshot(request);
      if (!request || typeof request.aggregate !== "string" || !/^[A-Z][A-Za-z0-9]*\.[a-z][A-Za-z0-9]*$/.test(request.aggregate)) {
        throw Object.assign(new Error("aggregate 이름은 Resource.name 형식이어야 함"), { code: "WIRE.BAD_VALUE" });
      }
      if (Object.hasOwn(decimalAggregates, request.aggregate)) {
        throw Object.assign(new Error("Decimal aggregate requires aggregateDecimal"), { code: "WIRE.BAD_VALUE" });
      }
      // An aggregate that takes no caller filter refuses the key itself, even an empty list, so it is sent only when the caller gives one.
      const reply = await client.read({ aggregate: request.aggregate, input: request.input ?? {}, ...(request.filter === undefined ? {} : { filter: request.filter }) }, validIntegerAggregateRows) as { rows: unknown[] };
      if (!validIntegerAggregateRows(reply.rows)) {
        throw Object.assign(new Error("Invalid integer aggregate response"), { code: "CLIENT.PROTOCOL_ERROR" });
      }
      return reply.rows[0] as number | null;
    },
    /** A declared standalone Decimal sum, kept as an exact fixed-point string rather than a JS number. */
    async aggregateDecimal(request: { readonly aggregate: string; readonly input?: Readonly<Record<string, unknown>>; readonly filter?: readonly unknown[] }): Promise<string> {
      request = requestSnapshot(request);
      if (!request || typeof request.aggregate !== "string" || !Object.hasOwn(decimalAggregates, request.aggregate)) {
        throw Object.assign(new Error("No declared Decimal aggregate; regenerate the binding if needed"), { code: "WIRE.NOT_EXPOSED" });
      }
      const descriptor = decimalAggregates[request.aggregate];
      if (typeof descriptor?.type !== "string" || !descriptor.type.startsWith("Decimal<")) {
        throw Object.assign(new Error("Invalid Decimal aggregate descriptor"), { code: "CLIENT.PROTOCOL_ERROR" });
      }
      const reply = await client.read({ aggregate: request.aggregate, input: request.input ?? {}, ...(request.filter === undefined ? {} : { filter: request.filter }) }, rows => validDecimalAggregateRows(rows, descriptor)) as { rows: unknown[] };
      if (!validDecimalAggregateRows(reply.rows, descriptor)) {
        throw Object.assign(new Error("Invalid Decimal aggregate response"), { code: "CLIENT.PROTOCOL_ERROR" });
      }
      return reply.rows[0];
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
      return client.subscribeRead(query, signal) as AsyncGenerator<{
        readonly type: "snapshot" | "changed";
        readonly rows: readonly DeepReadonly<Row<C, R, S>>[];
      }, void, unknown>;
    },
    subscribeReadWebSocket<R extends Root<C>, const S extends readonly SelectItem<C, R>[]>(query: {
      readonly read: R;
      readonly select: S & CheckSel<S>;
      readonly sort?: readonly SortItem<C, R>[];
      readonly limit?: number;
    } & OffsetOpt<C, R> & CursorOpt<C, R> & FilterOpt<C, R>, options?: ReadWebSocketOptions): AsyncGenerator<{
      readonly type: "snapshot" | "changed";
      readonly rows: readonly DeepReadonly<Row<C, R, S>>[];
    }, void, unknown> {
      return client.subscribeReadWebSocket(query, options) as AsyncGenerator<{
        readonly type: "snapshot" | "changed";
        readonly rows: readonly DeepReadonly<Row<C, R, S>>[];
      }, void, unknown>;
    },
  };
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

type ReadDescription = {
  readonly root: boolean;
  readonly maxRows: number;
  readonly traverseDepth?: 3 | 4;
  readonly fields: Readonly<Record<string, ScalarDescriptor>>;
  readonly traverse: Readonly<Record<string, {readonly target: string; readonly select: readonly string[]}>>;
  readonly traverseMany?: Readonly<Record<string, {readonly target: string; readonly select: readonly string[]; readonly maxLimit: number}>>;
  readonly report?: ReportDescription;
  readonly window?: WindowDescription;
};

type WindowDescription = {
  readonly maxRows: number;
  readonly fields: Readonly<Record<string, ScalarDescriptor>>;
  readonly windows: Readonly<Record<string, {readonly ranking: boolean; readonly partition: readonly string[]; readonly type: ScalarDescriptor}>>;
};
const MAX_WINDOWS = 4;
const MAX_RANK_AT_MOST = 1000;
function validWindowOptions(request: {window?: unknown; select?: unknown; partition?: unknown; rankAtMost?: unknown; limit?: unknown}, d: WindowDescription): boolean {
  const names = request.window;
  if (!Array.isArray(names) || names.length < 1 || names.length > MAX_WINDOWS || new Set(names).size !== names.length ||
      !names.every(n => typeof n === "string" && Object.hasOwn(d.windows, n))) return false;
  // Only omission uses the default projection; explicit JSON null is not an array.
  const select = request.select === undefined ? [] : request.select;
  if (!Array.isArray(select) || new Set(select).size !== select.length || !select.every(f => typeof f === "string" && Object.hasOwn(d.fields, f))) return false;
  if (request.limit !== undefined && !(typeof request.limit === "number" && Number.isSafeInteger(request.limit) && request.limit >= 1 && request.limit <= d.maxRows)) return false;
  if (request.partition !== undefined) {
    const p = request.partition;
    if (!p || typeof p !== "object" || Array.isArray(p)) return false;
    for (const [key, value] of Object.entries(p)) {
      if (!Object.hasOwn(d.fields, key) || !(names as string[]).every(n => d.windows[n].partition.includes(key)) ||
          !(value === null || ["string", "number", "boolean"].includes(typeof value))) return false;
    }
  }
  if (request.rankAtMost !== undefined) {
    const r = request.rankAtMost;
    if (!r || typeof r !== "object" || Array.isArray(r)) return false;
    for (const [key, value] of Object.entries(r)) {
      if (!(names as string[]).includes(key) || !d.windows[key].ranking ||
          !(typeof value === "number" && Number.isSafeInteger(value) && value >= 1 && value <= MAX_RANK_AT_MOST)) return false;
    }
  }
  return true;
}

type ReportDescription = {
  readonly maxRows: number;
  readonly fields: Readonly<Record<string, ScalarDescriptor>>;
  // Existing private generated descriptor, not a new wire field.
  readonly definition?: {
    readonly dimensions?: readonly { readonly field: string; readonly bucket: string }[];
    readonly filter?: readonly string[];
  };
};
function reportBoundaryDate(value: unknown, bucket: string | undefined): boolean {
  // A valid four-digit AD Time can cross at most one UTC date at either
  // year boundary. PostgreSQL's UTC bucket starts are exactly these strings.
  return bucket === "day" ? value === "10000-01-01" || value === "0001-12-31 BC"
    : bucket === "week" ? value === "0001-12-25 BC"
    : bucket === "month" ? value === "10000-01-01" || value === "0001-12-01 BC"
    : false;
}
// Only the typed convenience method checks this new explicit declaration.
// Scalar-domain values, policy and SQL remain authoritative in the server.
function validReportCallerFilter(filter: unknown, allowed: readonly string[] | undefined): boolean {
  return Array.isArray(allowed) && allowed.length > 0 && Array.isArray(filter) && filter.every(item => {
    if (!item || typeof item !== "object" || Array.isArray(item)) return false;
    const keys = Object.keys(item);
    return keys.length === 3 && ["field", "op", "value"].every(key => Object.hasOwn(item, key)) &&
      typeof item.field === "string" && typeof item.op === "string" &&
      allowed.includes(item.field + "." + item.op);
  });
}
function validReportOptions(request: {limit?: unknown; minCount?: unknown; order?: unknown}, descriptor: ReportDescription): boolean {
  return Number.isSafeInteger(descriptor.maxRows) && descriptor.maxRows >= 1 && descriptor.maxRows <= 100 &&
    (request.limit === undefined || (typeof request.limit === "number" && Number.isSafeInteger(request.limit) && request.limit >= 1 && request.limit <= descriptor.maxRows)) &&
    (request.minCount === undefined || (typeof request.minCount === "number" && Number.isSafeInteger(request.minCount) && request.minCount >= 1)) &&
    (request.order === undefined || request.order === "dimensions" || request.order === "countDesc" ||
      (request.order === "sumDesc" && Object.hasOwn(descriptor.fields, "sum")));
}

function validateReadRows(query: unknown, rows: unknown[], descriptors: Readonly<Record<string, ReadDescription>>, wire: IdWireKind, decimalAggregates: Readonly<Record<string, ScalarDescriptor>>, rejectUnsafeJsonIntegers: boolean) {
  function reject(): never { throw Object.assign(new Error("읽기 값이 생성 계약과 다름"), {code: "CLIENT.PROTOCOL_ERROR"}); }
  if (!query || typeof query !== "object" || Array.isArray(query)) reject();
  if (Object.hasOwn(query, "report")) {
    const request = query as {read?: unknown; report?: unknown; limit?: number; minCount?: number; order?: unknown};
    if (request.report !== true || typeof request.read !== "string" || !Object.hasOwn(descriptors, request.read)) reject();
    const description = descriptors[request.read];
    const descriptor = description.report;
    if (!descriptor || !descriptor.fields || typeof descriptor.fields !== "object" || Array.isArray(descriptor.fields) ||
        !validReportOptions(request, descriptor) || rows.length > Math.min(request.limit ?? descriptor.maxRows, descriptor.maxRows)) reject();
    // Canonical report dimensions are one to three scalar groupN fields.
    // The same shape contract covers generated and manually supplied
    // descriptors. Only exact tuples are compared; do not infer DB collation
    // or re-interpret values. Noncanonical legacy shapes retain their
    // existing per-row contract.
    const groupNames = Object.keys(descriptor.fields).filter(name => /^group[0-2]$/.test(name)).sort();
    const canonicalGroups = groupNames.length > 0 &&
      groupNames.every((name, index) => name === `group${index}` &&
        ["Int", "Bool", "Text", "Date"].includes(descriptor.fields[name]?.type ?? "")) &&
      Object.keys(descriptor.fields).every(name => groupNames.includes(name) || name === "count" || name === "sum");
    const seenGroups = new Set<string>();
    const timeBuckets = new Map<string, string>();
    const valueRanges = new Map<string, ScalarDescriptor>();
    if (description.fields && typeof description.fields === "object" && !Array.isArray(description.fields) &&
        Array.isArray(descriptor.definition?.dimensions)) {
      for (const [index, dimension] of descriptor.definition.dimensions.entries()) {
        if (!dimension || typeof dimension.field !== "string" || !Object.hasOwn(description.fields, dimension.field)) continue;
        const key = `group${index}`;
        const source = description.fields[dimension.field];
        const group = Object.hasOwn(descriptor.fields, key) ? descriptor.fields[key] : undefined;
        if (source?.type === "Time" && group?.type === "Date" &&
            ["day", "week", "month"].includes(dimension.bucket)) timeBuckets.set(key, dimension.bucket);
        // A direct value group is a stored scalar, not a new computed
        // measure. The generated binding already contains its private read
        // range; reuse it without changing the historical public descriptor.
        if (dimension.bucket === "value" && group && source?.range !== undefined &&
            (source.type === "Int" || source.type === "Text") && source.type === group.type) {
          valueRanges.set(key, { ...group, range: source.range });
        }
      }
    }
    for (const row of rows) {
      if (timeBuckets.size === 0) validateRecord(row, descriptor.fields, wire, "CLIENT.PROTOCOL_ERROR");
      else {
        if (!row || typeof row !== "object" || Array.isArray(row)) reject();
        const value = row as Record<string, unknown>;
        if ((Object.getPrototypeOf(value) !== Object.prototype && Object.getPrototypeOf(value) !== null) ||
            Object.getOwnPropertySymbols(value).length !== 0 || Object.keys(value).length !== Object.keys(descriptor.fields).length ||
            !Object.entries(descriptor.fields).every(([key, d]) => Object.hasOwn(value, key) && d &&
              (validScalar(value[key], d, wire) || (d.type === "Date" && d.range === undefined &&
                reportBoundaryDate(value[key], timeBuckets.get(key)))))) reject();
      }
      const value = row as Record<string, unknown>;
      // Keep the original report shape checks above, then independently
      // apply source range checks to the groups that actually derive from it.
      for (const [key, descriptor] of valueRanges) {
        if (!validScalar(value[key], descriptor, wire)) reject();
      }
      const count = value.count;
      if (typeof count !== "number" || count < (request.minCount ?? 1)) reject();
      if (canonicalGroups) {
        const tuple = JSON.stringify(groupNames.map(name => value[name]));
        if (seenGroups.has(tuple)) reject();
        seenGroups.add(tuple);
      }
    }
    return;
  }
  if (Object.hasOwn(query, "window")) {
    const request = query as {read?: unknown; window?: unknown; select?: unknown; partition?: unknown; rankAtMost?: unknown; limit?: number};
    if (typeof request.read !== "string" || !Object.hasOwn(descriptors, request.read)) reject();
    const descriptor = descriptors[request.read].window;
    if (!descriptor || !validWindowOptions(request, descriptor) || rows.length > Math.min(request.limit ?? descriptor.maxRows, descriptor.maxRows)) reject();
    const fields: Record<string, ScalarDescriptor> = {};
    for (const name of (request.select as string[] | undefined) ?? []) fields[name] = descriptor.fields[name];
    for (const name of request.window as string[]) fields[name] = descriptor.windows[name].type;
    const hasTime = Object.values(fields).some(d => d.type === "Time");
    const rankingNames = (request.window as string[]).filter(name => descriptor.windows[name].ranking);
    const rankBounds = (request.rankAtMost ?? {}) as Readonly<Record<string, number>>;
    for (const row of rows) {
      // Window projections are database reads, not worker outputs. Keep the
      // ordinary flat record checks, admitting only the existing read Time domain.
      if (!hasTime) {
        validateRecord(row, fields, wire, "CLIENT.PROTOCOL_ERROR");
      } else {
        if (!row || typeof row !== "object" || Array.isArray(row)) reject();
        const value = row as Record<string, unknown>;
        if ((Object.getPrototypeOf(value) !== Object.prototype && Object.getPrototypeOf(value) !== null) ||
            Object.getOwnPropertySymbols(value).length !== 0 || Object.keys(value).length !== Object.keys(fields).length ||
            !Object.entries(fields).every(([key, d]) => Object.hasOwn(value, key) &&
              (validScalar(value[key], d, wire) || (d.type === "Time" && d.range === undefined &&
                typeof value[key] === "string" && validReadTime(value[key]))))) reject();
      }
      // SQL rank/denseRank/rowNumber start at one; rankAtMost is applied to
      // each named ranking expression before the final row limit. Check this
      // declared response invariant before the read cache can retain it.
      const value = row as Record<string, unknown>;
      if (rejectUnsafeJsonIntegers && Object.entries(fields).some(([key, d]) => d.type === "Json" && hasUnsafeJsonInteger(value[key]))) reject();
      for (const name of rankingNames) {
        const rank = value[name];
        if (typeof rank !== "number" || !Number.isSafeInteger(rank) || rank < 1 ||
            (Object.hasOwn(rankBounds, name) && rank > rankBounds[name])) reject();
      }
    }
    return;
  }
  // A standalone aggregate (`expose aggregate`) answers one scalar row; the server decides who may ask and for which input.
  const aggregate = (query as {aggregate?: unknown}).aggregate;
  if (typeof aggregate === "string") {
    if (Object.hasOwn(decimalAggregates, aggregate)) {
      if (!validDecimalAggregateRows(rows, decimalAggregates[aggregate])) reject();
    } else if (!validIntegerAggregateRows(rows)) reject();
    return;
  }
  const request = query as {read: string; select: unknown[]; limit?: number};
  const resource = Object.hasOwn(descriptors, request.read) ? descriptors[request.read] : undefined;
  if (!resource?.root || !Array.isArray(request.select) || request.select.length === 0 ||
    (request.limit !== undefined && (!Number.isSafeInteger(request.limit) || request.limit < 1 || request.limit > resource.maxRows)) ||
    rows.length > Math.min(request.limit ?? resource.maxRows, resource.maxRows)) reject();
  const maxDepth = resource.traverseDepth ?? 2;
  if (maxDepth !== 2 && maxDepth !== 3 && maxDepth !== 4) reject();
  // A successful empty result attests the same projection as a populated
  // result. Validate the full selection independently of row cardinality,
  // including null to-one/missing to-many child rows, before cache or yield.
  function checkSelection(description: ReadDescription, selection: unknown[], allowed: readonly string[] | undefined, remaining: number) {
    const seen = new Set<string>();
    for (const item of selection) {
      const key = typeof item === "string" ? item : item && typeof item === "object" && !Array.isArray(item) && Object.keys(item).length === 1 ? Object.keys(item)[0] : reject();
      if ((allowed && !allowed.includes(key)) || seen.has(key)) reject();
      seen.add(key);
      if (typeof item === "string") {
        if (!Object.hasOwn(description.fields, key)) reject();
        continue;
      }
      if (remaining < 1) reject();
      const sub = (item as Record<string, unknown>)[key];
      if (!sub || typeof sub !== "object" || Array.isArray(sub) || !Object.hasOwn(sub, "select")) reject();
      const fields = (sub as {select: unknown}).select;
      if (!Array.isArray(fields)) reject();
      if (Object.hasOwn(description.traverse, key)) {
        const relation = description.traverse[key];
        const target = Object.hasOwn(descriptors, relation.target) ? descriptors[relation.target] : undefined;
        if (!target || Object.keys(sub).length !== 1) reject();
        checkSelection(target, fields, relation.select, remaining - 1);
      } else {
        // Collection traversal is a root-only bounded scalar projection.
        const relations = description.traverseMany;
        if (allowed || !relations || !Object.hasOwn(relations, key)) reject();
        const relation = relations[key];
        const target = Object.hasOwn(descriptors, relation.target) ? descriptors[relation.target] : undefined;
        if (!target || fields.length === 0 || !Number.isSafeInteger(relation.maxLimit) || relation.maxLimit < 1 ||
            Object.keys(sub).some(k => k !== "select" && k !== "limit")) reject();
        const requestedLimit = (sub as {limit?: unknown}).limit;
        const limit = requestedLimit === undefined ? relation.maxLimit : requestedLimit;
        if (!Number.isSafeInteger(limit) || (limit as number) < 1 || (limit as number) > relation.maxLimit) reject();
        checkSelection(target, fields, relation.select, 0);
      }
    }
  }
  checkSelection(resource, request.select, undefined, maxDepth - 1);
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
        if (!scalarValid || (rejectUnsafeJsonIntegers && d.type === "Json" && hasUnsafeJsonInteger(row[key]))) reject();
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
          checkSelection(target, fields, relation.select, remaining - 1);
          if (row[key] !== null) record(row[key], target, fields, relation.select, remaining - 1);
        } else {
          const relations = description.traverseMany;
          if (!relations || !Object.hasOwn(relations, key)) reject();
          const relation = relations[key];
          const target = Object.hasOwn(descriptors, relation.target) ? descriptors[relation.target] : undefined;
          const keys = Object.keys(sub);
          if (!target || fields.length === 0 || !Number.isSafeInteger(relation.maxLimit) || relation.maxLimit < 1 || keys.some(k => k !== "select" && k !== "limit")) reject();
          const requestedLimit = (sub as {limit?: unknown}).limit;
          const limit = requestedLimit === undefined ? relation.maxLimit : requestedLimit;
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

/**
 * One `operation stream` call: iterate it for the typed chunks, read `result` for the typed terminal output.
 *
 * - The server is contacted when the iteration starts; the stream is single-use.
 * - `result` resolves with the output of the terminal frame only after every chunk was delivered and the server reported success. It rejects with
 *   the server's terminal error code, `CLIENT.STREAM_TRUNCATED` when the connection ended without a terminal frame, or an `AbortError` when the
 *   caller stopped early. Chunks already yielded are not a complete result unless `result` resolves.
 * - Leaving the loop (`break`, `return`, a thrown error), calling `cancel()` or aborting `options.signal` closes the connection, which cancels the
 *   operation on the server.
 */
export interface OperationStream<Chunk, Output> extends AsyncIterable<DeepReadonly<Chunk>> {
  readonly result: Promise<DeepReadonly<Output>>;
  cancel(reason?: unknown): void;
}
export type StreamOptions = { readonly signal?: AbortSignal };

export function connectTypedExtensions<C extends ContractShape<C>, A extends ApplyContractShape<A>, E extends ExtensionContractShape<E> = {}, W extends ExtensionContractShape<W> = {}, O extends ExtensionContractShape<O> = {}, Cr extends CreateContractShape<Cr> = {}, Cp extends ComposeContractShape<Cp> = {}>(
  base: string, token: string | null,
  binding: ApplyBinding<C, A> & WriteBinding<Cr, Cp> & { readonly readDescriptors: ReadDescriptors<C>; readonly __extensions?: E; readonly extensions?: ExtensionDescriptors<E>; readonly __writes?: W; readonly writeExtensions?: WriteExtensionDescriptors<W>; readonly __operations?: O; readonly operations?: ExtensionDescriptors<O> },
  fetchImpl: typeof fetch = fetch,
  options: TypedReadOptions = {},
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
  const raw = typedClient<C>(base, token, stable, fetchImpl, wire, (request, response, observational) => {
    const req = request as Record<string, unknown>;
    const res = response as Record<string, unknown>;
    const name = req.extension;
    // Historical status inspection can refer to an extension no longer
    // described in the caller binding. Do not add a new local prohibition.
    if (observational && (typeof name !== "string" || !Object.hasOwn(writes, name))) return;
    if (typeof name !== "string" || !Object.hasOwn(writes, name) || res.contractFingerprint !== fingerprint) {
      throw Object.assign(new Error("생성 WRITE 응답 계약과 서버 계약이 다름"), {code:"CLIENT.PROTOCOL_ERROR"});
    }
    validateRecord(res.output, writes[name as keyof W].output, wire, "CLIENT.PROTOCOL_ERROR");
  }, options.rejectUnsafeJsonIntegers === true);
  const { callExtension, callOperation, ...client } = applyFacade<C, A, Cr, Cp>(raw);
  const managed = hasDurableOperations
    ? createJobsClient((path, body, signal) => raw.callManaged(path, body, signal), {
      fingerprint, idWire: wire, operations: operations as OperationDescriptors<O>,
    }, raw.eventScope, raw.invalidateMutationReceipt)
    : undefined;
  const managedApi = managed ? (({ files, events, oauth, ...jobs }) => ({ jobs, files, events, oauth }))(managed) : undefined;
  return {
    ...client,
    ...createInfrastructureClient((route, body) => raw.callManaged(route, body), fingerprint),
    rag: createRagClient((route, body) => raw.callManaged(route, body), fingerprint),
    privacy: createPrivacyClient((route, body) => raw.callManaged(route, body), fingerprint),
    ...(managedApi ?? {}),
    oauth: managedApi?.oauth ?? createOAuthClient((path, body) => raw.callManaged(path, body), fingerprint),
    async extension<const K extends keyof E & string>(name: K, input: E[K]["input"]): Promise<DeepReadonly<E[K]["output"]>> {
      if (!Object.hasOwn(descriptors, name)) throw Object.assign(new Error("생성 계약에 없는 확장"), { code: "WIRE.NOT_EXPOSED" });
      const descriptor = descriptors[name];
      const snapshot = requestSnapshot(input, true);
      validateRecord(snapshot, descriptor.input, wire, "WIRE.BAD_VALUE");
      const output = await callExtension(name, snapshot, value => validateRecord(value, descriptor.output, wire, "CLIENT.PROTOCOL_ERROR"));
      return freezeDataTree(output) as DeepReadonly<E[K]["output"]>;
    },
    stream<const K extends StreamOperationNames<O>>(name: K, input: O[K]["input"], options: StreamOptions = {}): OperationStream<O[K] extends { readonly chunk: infer Ch } ? Ch : never, O[K]["output"]> {
      if (!Object.hasOwn(operations, name)) throw Object.assign(new Error("생성 계약에 없는 operation"), {code:"WIRE.NOT_EXPOSED"});
      const descriptor = operations[name] as unknown as { readonly lifetime?: string; readonly input: Record<string, ScalarDescriptor>; readonly chunk?: Record<string, ScalarDescriptor>; readonly output: Record<string, ScalarDescriptor>; readonly maxChunks?: number };
      if (descriptor.lifetime !== "stream" || !descriptor.chunk || typeof descriptor.maxChunks !== "number") {
        throw Object.assign(new Error("stream으로 선언되지 않은 operation"), {code:"CLIENT.NOT_STREAM"});
      }
      const snapshot = requestSnapshot(input, true);
      validateRecord(snapshot, descriptor.input, wire, "WIRE.BAD_VALUE");
      const chunkShape = descriptor.chunk;
      const controller = new AbortController();
      const callerSignal = options.signal;
      let settle!: { resolve(value: unknown): void; reject(reason: unknown): void };
      const result = new Promise<unknown>((resolve, reject) => { settle = { resolve, reject }; });
      // The caller may only iterate; an unread rejection must not surface as an unhandled one.
      result.catch(() => {});
      const abortError = () => controller.signal.reason ?? new DOMException("operation stream이 취소되었습니다", "AbortError");
      function cancel(reason?: unknown): void {
        controller.abort(reason ?? new DOMException("operation stream이 취소되었습니다", "AbortError"));
        callerSignal?.removeEventListener("abort", forward);
        settle.reject(abortError());
      }
      function forward(): void { cancel(callerSignal?.reason); }
      if (callerSignal?.aborted) forward();
      else callerSignal?.addEventListener("abort", forward, { once: true });
      let started = false;
      let finished = false;
      const source = raw.streamOperation(name, snapshot, value => validateRecord(value, chunkShape, wire, "CLIENT.PROTOCOL_ERROR"),
        value => validateRecord(value, descriptor.output, wire, "CLIENT.PROTOCOL_ERROR"), { maxChunks: descriptor.maxChunks }, controller.signal);
      const iterator: AsyncIterator<unknown> = {
        async next() {
          if (finished) return { done: true, value: undefined };
          try {
            const step = await source.next();
            if (step.done) {
              // Only the first terminal step has the validated output. Queued
              // or later next() calls on a completed generator return undefined.
              if (!finished) {
                finished = true;
                callerSignal?.removeEventListener("abort", forward);
                settle.resolve(step.value.output);
              }
              return { done: true, value: undefined };
            }
            return { done: false, value: step.value };
          } catch (cause) {
            finished = true;
            callerSignal?.removeEventListener("abort", forward);
            settle.reject(cause);
            throw cause;
          }
        },
        async return() {
          if (!finished) {
            finished = true;
            cancel();
            await source.return(undefined as never).catch(() => {});
          }
          return { done: true, value: undefined };
        },
      };
      return {
        [Symbol.asyncIterator]() {
          if (started) throw Object.assign(new Error("operation stream은 한 번만 순회할 수 있음"), {code:"CLIENT.PROTOCOL_ERROR"});
          started = true;
          return iterator;
        },
        result: result as Promise<never>,
        cancel,
      } as unknown as OperationStream<O[K] extends { readonly chunk: infer Ch } ? Ch : never, O[K]["output"]>;
    },
    async operation<const K extends keyof O & string>(name: K, input: O[K]["input"]): Promise<DeepReadonly<O[K]["output"]>> {
      if (!Object.hasOwn(operations, name)) throw Object.assign(new Error("생성 계약에 없는 operation"), {code:"WIRE.NOT_EXPOSED"});
      const descriptor = operations[name];
      if ((descriptor as { readonly lifetime?: string }).lifetime === "stream") throw Object.assign(new Error("stream operation은 stream()으로 호출해야 함"), {code:"CLIENT.STREAM_ONLY"});
      const snapshot = requestSnapshot(input, true);
      validateRecord(snapshot, descriptor.input, wire, "WIRE.BAD_VALUE");
      const output = await callOperation(name, snapshot, value => validateRecord(value, descriptor.output, wire, "CLIENT.PROTOCOL_ERROR"));
      return freezeDataTree(output) as DeepReadonly<O[K]["output"]>;
    },
    async writeExtension<const K extends keyof W & string>(name: K, input: W[K]["input"], options?: ApplyOptions): Promise<WriteExtensionResult<W[K]["output"]>> {
      if (!Object.hasOwn(writes, name)) throw Object.assign(new Error("생성 계약에 없는 WRITE 확장"), {code:"WIRE.NOT_EXPOSED"});
      const snapshot = requestSnapshot(input, true);
      validateRecord(snapshot, writes[name].input, wire, "WIRE.BAD_VALUE");
      return raw.apply({extension:name, input:snapshot}, options);
    },
    retryPending(): Promise<readonly ((PendingOf<A, Cr, Cp> | PendingWriteExtension<W>) & {readonly key:string})[]> { return raw.retryPending() as Promise<readonly ((PendingOf<A, Cr, Cp> | PendingWriteExtension<W>) & {readonly key:string})[]>; },
    replaceSession(token: string): Promise<readonly ((PendingOf<A, Cr, Cp> | PendingWriteExtension<W>) & {readonly key:string})[]> { return raw.replaceSession(token) as Promise<readonly ((PendingOf<A, Cr, Cp> | PendingWriteExtension<W>) & {readonly key:string})[]>; },
  };
}
