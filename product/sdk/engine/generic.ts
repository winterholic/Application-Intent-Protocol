// 같은 타입 연산을 앱별 생성 Contract에 적용한다. 공개 계약이 정책 실행을 대신하지는 않는다.
export type ResourceShape = {
  readonly root: boolean;
  readonly fields: Record<string, unknown>;
  readonly traverse: Record<string, { readonly target: string; readonly select: string }>;
  /** Root budget permits nested declared to-one paths, at most three hops. */
  readonly traverseDepth?: 3 | 4;
  /** 1:N traverse. 정의가 선언한 resource에만 있다. 결과는 배열이고 maxLimit는 정의 상한이다. */
  readonly traverseMany?: Record<string, { readonly target: string; readonly select: string; readonly maxLimit: number }>;
  readonly filterFields: Record<string, unknown>;
  readonly filter: string;
  readonly sort: string;
  readonly maxRows: number;
  /** Only resources with a declared grouped report have this result shape. */
  readonly report?: Record<string, unknown>;
  /** Opt-in flat direct caller filter keys for this grouped report. */
  readonly reportFilter?: string;
  /** Only resources with declared window projections have this shape (fields a request may select, window result types, partition keys). */
  readonly window?: {
    readonly fields: Record<string, unknown>;
    readonly windows: Record<string, unknown>;
    readonly partition: Record<string, unknown>;
    readonly ranking: string;
  };
  /** 정의 budget이 offset을 opt-in했을 때만 있다. */
  readonly maxOffset?: number;
  /** 정의 budget이 cursor를 opt-in했을 때만 있다. */
  readonly cursor?: true;
  /** Nullable boundaries for explicitly declared policy-aware to-one sorts. */
  readonly relationCursorFields?: Record<string, unknown>;
};
export type ContractShape<C> = { [R in keyof C]: ResourceShape };
export type ReportRoot<C extends ContractShape<C>> = {
  [R in keyof C & string]: C[R] extends { readonly root: true; readonly report: Record<string, unknown> } ? R : never
}[keyof C & string];
export type ReportRow<C extends ContractShape<C>, R extends keyof C> =
  C[R] extends { readonly report: infer Row } ? Row : never;
export type ReportOptions<C extends ContractShape<C>, R extends keyof C> = {
  readonly limit?: number;
  readonly minCount?: number;
  readonly order?: "dimensions" | "countDesc" | ("sum" extends keyof ReportRow<C, R> ? "sumDesc" : never);
} & (C[R] extends { readonly reportFilter: infer K extends string }
  ? { readonly filter?: readonly FilterForKey<C, R, Extract<K, C[R]["filter"]>>[] }
  : {});
export type WindowRoot<C extends ContractShape<C>> = {
  [R in keyof C & string]: C[R] extends { readonly root: true; readonly window: object } ? R : never
}[keyof C & string];
type WindowDef<C extends ContractShape<C>, R extends keyof C> =
  C[R] extends { readonly window: infer W extends { readonly fields: Record<string, unknown>; readonly windows: Record<string, unknown>; readonly partition: Record<string, unknown>; readonly ranking: string } } ? W : never;
export type WindowName<C extends ContractShape<C>, R extends keyof C> = keyof WindowDef<C, R>["windows"] & string;
export type WindowField<C extends ContractShape<C>, R extends keyof C> = keyof WindowDef<C, R>["fields"] & string;
/** The caller names declared windows; it never sends a partition, order, frame or expression. */
export type WindowOptions<C extends ContractShape<C>, R extends keyof C, W extends string, S extends string> = {
  readonly window: readonly [W, ...W[]];
  readonly select?: readonly S[];
  /** Narrows whole partitions; each key must be a partition key of every requested window. */
  readonly partition?: { readonly [K in keyof WindowDef<C, R>["partition"]]?: WindowDef<C, R>["partition"][K] };
  readonly rankAtMost?: [W & WindowDef<C, R>["ranking"]] extends [never] ? never : { readonly [K in W & WindowDef<C, R>["ranking"]]?: number };
  readonly limit?: number;
};
export type WindowRow<C extends ContractShape<C>, R extends keyof C, W extends string, S extends string> =
  { readonly [K in S & keyof WindowDef<C, R>["fields"]]: WindowDef<C, R>["fields"][K] } &
  { readonly [K in W & keyof WindowDef<C, R>["windows"]]: WindowDef<C, R>["windows"][K] };
export type ContractBinding<C extends ContractShape<C>> = {
  readonly identityKinds?: Readonly<Record<string,"uuid"|"bigint">>;
  readonly fingerprint: string;
  readonly __contract?: C;
  readonly readDescriptors?: ReadDescriptors<C>;
  readonly decimalAggregateDescriptors?: Readonly<Record<string, ScalarDescriptor>>;
};
export type RetryGuidance = "never" | "later" | "check-first" | "reauthenticate";
export type IdWireKind = "legacy" | "safe-number-v13" | "decimal-string-v13";
export type ApplyActionShape = {
  readonly idInput: unknown;
  readonly idOutput: unknown;
  readonly targets: "id" | "where";
  readonly where: Record<string, unknown>;
  readonly maxRows: number;
};
export type ApplyContractShape<A> = { [K in keyof A]: ApplyActionShape };
export type ApplyBinding<C extends ContractShape<C>, A extends ApplyContractShape<A>> = ContractBinding<C> & {
  readonly __apply?: A;
  readonly idWire: IdWireKind;
};
type ApplyWhere<A extends ApplyActionShape> = {
  [F in keyof A["where"] & string]: { readonly field: F; readonly op: "eq"; readonly value: A["where"][F] }
}[keyof A["where"] & string];
type ApplyTarget<A extends ApplyActionShape> =
  | ("id" extends A["targets"] ? { readonly ids: readonly A["idInput"][]; readonly where?: never } : never)
  | ("where" extends A["targets"] ? { readonly where: readonly ApplyWhere<A>[]; readonly ids?: never } : never);
type ApplyInput<A> = (A extends { readonly values: infer V } ? { readonly values: V } : { readonly values?: never })
  & (A extends { readonly expect: infer E } ? { readonly expect: E } : { readonly expect?: never })
  & (A extends { readonly input: infer I } ? { readonly input: I } : { readonly input?: never });
// `report: "all"` asks a refused bulk request to list every failed target (`failures` of the failure result; read it with `bulkFailures`).
// The request stays all-or-nothing; without it the result is the single first refusal.
export type ApplyRequest<A extends ApplyContractShape<A>, K extends keyof A & string = keyof A & string> = {
  [Name in K]: { readonly apply: Name; readonly target: ApplyTarget<A[Name]>; readonly report?: "all" } & ApplyInput<A[Name]>
}[K];
export type ApplyResult<I> =
  | { readonly ok: true; readonly changed: readonly I[]; readonly unchanged: readonly I[]; readonly tags: readonly string[]; readonly replayed?: boolean; readonly recovered?: boolean }
  | { readonly ok: false; readonly code: string; readonly msg?: string; readonly recovered?: boolean; readonly requestId?: string; readonly retry?: RetryGuidance; readonly appCode?: string; readonly failures?: readonly { readonly target: I; readonly code: string; readonly appCode?: string }[] };
export type PendingResult<A extends ApplyContractShape<A>> = ApplyResult<A[keyof A]["idOutput"]> & { readonly key: string };

/** 생성 binding에 create·compose 계약이 있을 때만 붙는다. 값은 타입 추론용이고 런타임에는 없다. */
export type WriteBinding<Cr = {}, Cp = {}> = { readonly __create?: Cr; readonly __compose?: Cp };

/** `expose create`: 호출자가 줄 수 있는 필드. `optional`은 null을 받는 필드라 비워 둘 수 있다. */
export type CreateShape = { readonly idOutput: unknown; readonly fields: Record<string, unknown>; readonly optional: string; readonly upsert?: { readonly onConflict: string } };
export type CreateContractShape<Cr> = { [K in keyof Cr]: CreateShape };
export type CreateValues<S extends CreateShape> =
  & { readonly [F in Exclude<keyof S["fields"] & string, S["optional"]>]: S["fields"][F] }
  & { readonly [F in S["optional"] & keyof S["fields"] & string]?: S["fields"][F] };
/** Resources whose definition declares `expose upsert` (natural-key create-or-update). */
export type UpsertRoot<Cr extends CreateContractShape<Cr>> = {
  [K in keyof Cr & string]: Cr[K] extends { readonly upsert: object } ? K : never
}[keyof Cr & string];
/**
 * Natural-key write: `values` is the candidate new row, `update` is the input of the declared conflict transition.
 * The caller cannot name the conflict key or the transition; the server reads both from its definition.
 */
export type UpsertRequest<A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr>, K extends UpsertRoot<Cr> = UpsertRoot<Cr>> = {
  [N in K]: Cr[N] extends { readonly upsert: { readonly onConflict: infer T extends keyof A & string } }
    ? { readonly upsert: N; readonly values: CreateValues<Cr[N]>; readonly update?: ApplyInput<A[T]> }
    : never
}[K];
export type UpsertResult<I> =
  | { readonly ok: true; readonly outcome: "created"; readonly id: I; readonly created: I; readonly tags: readonly string[]; readonly replayed?: boolean; readonly recovered?: boolean }
  | { readonly ok: true; readonly outcome: "updated"; readonly id: I; readonly changed: readonly I[]; readonly unchanged: readonly I[]; readonly tags: readonly string[]; readonly replayed?: boolean; readonly recovered?: boolean }
  | { readonly ok: false; readonly code: string; readonly msg?: string; readonly recovered?: boolean; readonly requestId?: string; readonly retry?: RetryGuidance; readonly appCode?: string };
export type CreateOp<Cr extends CreateContractShape<Cr>, K extends keyof Cr & string = keyof Cr & string> = {
  [N in K]: { readonly create: N; readonly values: CreateValues<Cr[N]> }
}[K];
/**
 * 같은 묶음 앞 create가 만든 행(P0-A). wire에서는 `{"created": 연산번호}`이고 서버가 그 행의 id로 풀어 `refs`와 apply 대상에 넣는다.
 * `R`은 만든 resource라서 그 resource를 가리키는 참조 필드(`Id<"R">`)와 그 resource의 전이 대상에만 맞는다.
 */
export interface Created<R extends string = string> { readonly created: number; readonly __resource?: R }
/** 필드 타입 `T`가 `Id<"R">`(null 허용)일 때의 `R`. 그 외 타입(문자열, 숫자, wire가 legacy라 구별이 없는 id)은 never다. */
type RefTarget<T> = [NonNullable<T>] extends [infer N]
  ? N extends { readonly __resource?: infer R extends string } ? (string extends R ? never : R) : never
  : never;
/** create 연산이 `refs`로 받을 수 있는 필드: 참조 필드 이름 → 그 필드가 가리키는 resource의 `Created`. */
export type CreateRefs<S extends CreateShape> = {
  readonly [F in keyof S["fields"] & string as [RefTarget<S["fields"][F]>] extends [never] ? never : F]?: Created<RefTarget<S["fields"][F]>>;
};
type ResourceOf<Name extends string> = Name extends `${infer R}.${string}` ? R : never;
/** 앞에서 만든 행을 대상으로 부르는 전이. 그 전이의 resource를 만든 연산의 핸들만 맞고, 서버가 `id` 대상을 열어 둔 전이만 받는다. */
export type BundleApplyRequest<A extends ApplyContractShape<A>, K extends keyof A & string = keyof A & string> = {
  [Name in K]: { readonly apply: Name; readonly target: ApplyTarget<A[Name]> | ("id" extends A[Name]["targets"] ? Created<ResourceOf<Name>> : never) } & ApplyInput<A[Name]>
}[K];
type LastOf<T> = U2I<T extends unknown ? () => T : never> extends () => infer L ? L : never;
type UnionTuple<U, L = LastOf<U>> = [U] extends [never] ? [] : [...UnionTuple<Exclude<U, L>>, L];
/**
 * 참조 필드마다 "refs로 채움 / values로 채움" 중 하나를 고른 모든 조합(공집합 제외). refs로 채운 필드는 `values`에서 빼고(중복 금지) 나머지 필수
 * 필드는 모두 요구한다. 참조 필드가 6개를 넘으면 조합이 너무 많아져 values를 `Partial`로 두던 이전 형식으로 돌아간다.
 */
type RefSplit<S extends CreateShape, Fs extends readonly string[], Skip, Rf> =
  Fs extends readonly [infer F extends string, ...infer Rest extends readonly string[]]
    ? RefSplit<S, Rest, Skip & { readonly [P in F]?: never }, Rf & { readonly [P in F]: Created<RefTarget<S["fields"][F]>> }> | RefSplit<S, Rest, Skip, Rf>
    : [keyof Rf] extends [never] ? never : { readonly values: Omit<CreateValues<S>, keyof Rf> & Skip; readonly refs: Rf };
type RefOp<N extends string, S extends CreateShape> = UnionTuple<keyof CreateRefs<S> & string> extends infer Fs extends readonly string[]
  ? Fs["length"] extends 0 ? never
    : `${Fs["length"]}` extends "1" | "2" | "3" | "4" | "5" | "6"
      ? { readonly create: N } & RefSplit<S, Fs, {}, {}>
      : { readonly create: N; readonly values: Partial<CreateValues<S>>; readonly refs: CreateRefs<S> }
  : never;
/** `refs`를 쓰는 create의 원시 형식. 참조로 채운 필드는 `values`에서 빼야 하고 나머지 필수 필드는 그대로 요구한다(필수 필드 검사는 서버도 한다). */
export type CreateOpWithRefs<Cr extends CreateContractShape<Cr>, K extends keyof Cr & string = keyof Cr & string> = {
  [N in K]: RefOp<N, Cr[N]>
}[K];
/** 한 요청에 묶는 공개 동작: 서버가 선언한 `expose apply` 전이와 `expose create`만 고를 수 있다. 하나 이상. */
export type BundleOp<A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr>, Cp extends ComposeContractShape<Cp> = {}> =
  | BundleApplyRequest<A> | CreateOp<Cr> | CreateOpWithRefs<Cr>
  // A compose in an atomic bundle may also target an earlier direct create of
  // its own resource. Standalone ComposeRequest remains IDs-only.
  | BundleComposeRequest<Cr, Cp>;
/** `T`의 키 가운데 `Allowed`에 없는 것은 값을 never로 만들어 추론된 객체의 초과 키를 거부한다. */
export type NoExtraKeys<T, Allowed> = { readonly [K in Exclude<keyof T, keyof Allowed>]: never };
/**
 * 묶음 빌더(`client.bundle(b => { ... })`). 연산은 호출 순서대로 쌓이고 `create`가 돌려주는 핸들을 뒤 연산의 `refs`·`target`·compose `targets`에 넣는다.
 * 핸들은 이 빌더가 만든 것만 받는다. 요청은 빌더가 끝난 뒤 한 번에 보내진다.
 */
export interface BundleBuilder<A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr>, Cp extends ComposeContractShape<Cp> = {}> {
  create<const N extends keyof Cr & string, const Rf extends CreateRefs<Cr[N]> = {}>(
    resource: N,
    values: Omit<CreateValues<Cr[N]>, keyof Rf>,
    // 추론된 Rf는 초과 속성 검사를 받지 않아 참조 필드가 아닌 키(`{ qty: handle }`)가 통과한다. 허용 키 밖은 never로 막는다.
    refs?: Rf & NoExtraKeys<Rf, CreateRefs<Cr[N]>>,
  ): Created<N>;
  apply<const K extends keyof A & string>(request: BundleApplyRequest<A, K> & { readonly apply: K }): void;
  /** 서버가 공개한 조합을 묶음의 한 연산으로 더한다. 대상은 명시 ID 또는 같은 resource의 앞 직접 create 핸들이다. 조합 자체는 뒤 연산용 핸들을 돌려주지 않는다. */
  compose<const N extends keyof Cp & string>(request: BundleComposeRequest<Cr, Cp, N> & { readonly compose: N }): void;
}
export type BundleRequest<A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr> = {}, Cp extends ComposeContractShape<Cp> = {}> = {
  readonly atomic: readonly [BundleOp<A, Cr, Cp>, ...BundleOp<A, Cr, Cp>[]];
};
/** 만든 행. `id` 열이 없는 비공개 관계 테이블은 id가 null이다. */
export type CreatedRow<Cr extends CreateContractShape<Cr>> = {
  [N in keyof Cr & string]: { readonly resource: N; readonly id: Cr[N]["idOutput"] }
}[keyof Cr & string];
type AppliedRow<I> = { readonly changed: readonly I[]; readonly unchanged: readonly I[] };
/**
 * 묶음에 compose 연산이 있을 때만 오는 연산별 경계(P0-D). compose는 단계 수만큼 `applied`를, create 단계마다 대상 수만큼 `created`를 만들어
 * 연산 번호와 항목 번호가 어긋난다. `applied`·`created`는 그 연산의 항목이 `[시작, 끝)`인 구간이다.
 */
export type BundleOpSpan = { readonly kind: "apply" | "create" | "compose"; readonly applied: readonly [number, number]; readonly created: readonly [number, number] };
export type BundleResult<A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr> = {}, Cp extends ComposeContractShape<Cp> = {}> =
  | { readonly ok: true; readonly applied: readonly AppliedRow<A[keyof A]["idOutput"] | Cp[keyof Cp]["idOutput"]>[]; readonly created: readonly (CreatedRow<Cr> | ComposeCreated<Cp[keyof Cp]>)[]; readonly ops?: readonly BundleOpSpan[]; readonly tags: readonly string[]; readonly replayed?: boolean; readonly recovered?: boolean }
  | { readonly ok: false; readonly code: string; readonly msg?: string; readonly recovered?: boolean; readonly requestId?: string; readonly retry?: RetryGuidance; readonly appCode?: string };

/** `expose compose`: 대상 목록 하나에 서버가 허용한 전이·생성 단계를 조합한다. 값은 서버가 읽은 대상 행의 경로(`item`)나 상수(`const`)다. */
export type ComposeCreateShape = { readonly idOutput: unknown; readonly fields: Record<string, unknown>; readonly optional: string; readonly sources: Record<string, unknown>; readonly constants: string };
export type ComposeShape = { readonly idInput: unknown; readonly idOutput: unknown; readonly maxRows: number; readonly transitions: string; readonly self: boolean; readonly creates: Record<string, ComposeCreateShape>; readonly patchTransitions?: Record<string, Record<string, unknown>> };
export type ComposeContractShape<Cp> = { [K in keyof Cp]: ComposeShape };
type ComposeValue<C extends ComposeCreateShape, F extends keyof C["fields"] & string> =
  | { readonly item: { [S in keyof C["sources"] & string]: [C["sources"][S]] extends [C["fields"][F]] ? S : never }[keyof C["sources"] & string] }
  | (F extends C["constants"] ? { readonly const: C["fields"][F] } : never);
type ComposeCreateValues<C extends ComposeCreateShape> =
  & { readonly [F in Exclude<keyof C["fields"] & string, C["optional"]>]: ComposeValue<C, F> }
  & { readonly [F in C["optional"] & keyof C["fields"] & string]?: ComposeValue<C, F> };
// The canonical generator adds patchTransitions only for a definition that
// explicitly declares caller-valued compose steps. Keep the older generated
// shape's transition union untouched when that conditional descriptor is absent.
type NonemptyPatch<F extends Record<string, unknown>> = {
  [K in keyof F & string]: Readonly<Required<Pick<F, K>> & Partial<Omit<F, K>>>
}[keyof F & string];
type ComposeTransitionStep<S extends ComposeShape> =
  S extends { readonly patchTransitions: infer P extends Record<string, Record<string, unknown>> }
    ? { readonly transition: Exclude<S["transitions"], keyof P>; readonly on?: S["self"] extends true ? "targets" | "self" : "targets"; readonly values?: never }
      | { [T in keyof P & string]: { readonly transition: T; readonly on?: "targets"; readonly values: NonemptyPatch<P[T]> } }[keyof P & string]
    : { readonly transition: S["transitions"]; readonly on?: S["self"] extends true ? "targets" | "self" : "targets" };
export type ComposeStep<S extends ComposeShape> =
  | ComposeTransitionStep<S>
  | { [T in keyof S["creates"] & string]: { readonly create: T; readonly values: ComposeCreateValues<S["creates"][T]> } }[keyof S["creates"] & string];
export type ComposeRequest<Cp extends ComposeContractShape<Cp>, K extends keyof Cp & string = keyof Cp & string> = {
  [N in K]: { readonly compose: N; readonly targets: { readonly ids: readonly Cp[N]["idInput"][] }; readonly steps: readonly [ComposeStep<Cp[N]>, ...ComposeStep<Cp[N]>[]] }
}[K];
/** The nested bundle target is one earlier direct create of the same publicly
 * creatable resource, or the existing explicit IDs. The raw index is an
 * operation index; builders retain the existing matching-handle check. */
type BundleComposeRequest<Cr extends CreateContractShape<Cr>, Cp extends ComposeContractShape<Cp>, K extends keyof Cp & string = keyof Cp & string> = {
  [N in K]: { readonly compose: N; readonly targets:
    | { readonly ids: readonly Cp[N]["idInput"][]; readonly created?: never }
    | (N extends keyof Cr ? Created<N> & { readonly ids?: never } : never);
    readonly steps: readonly [ComposeStep<Cp[N]>, ...ComposeStep<Cp[N]>[]] }
}[K];
type ComposeCreated<S extends ComposeShape> = { [T in keyof S["creates"] & string]: { readonly resource: T; readonly id: S["creates"][T]["idOutput"] } }[keyof S["creates"] & string];
export type ComposeResult<Cp extends ComposeContractShape<Cp>, K extends keyof Cp & string = keyof Cp & string> =
  | { readonly ok: true; readonly applied: readonly AppliedRow<Cp[K]["idOutput"]>[]; readonly created: readonly ComposeCreated<Cp[K]>[]; readonly tags: readonly string[]; readonly replayed?: boolean; readonly recovered?: boolean }
  | { readonly ok: false; readonly code: string; readonly msg?: string; readonly recovered?: boolean; readonly requestId?: string; readonly retry?: RetryGuidance; readonly appCode?: string };
export type PendingWrite<A extends ApplyContractShape<A>, Cr extends CreateContractShape<Cr> = {}, Cp extends ComposeContractShape<Cp> = {}> =
  | PendingResult<A>
  | (BundleResult<A, Cr, Cp> & { readonly key: string })
  | (ComposeResult<Cp> & { readonly key: string });

export type DeepReadonly<T> = T extends string | number | boolean | bigint | symbol | null | undefined
  ? T : T extends object ? { readonly [K in keyof T]: DeepReadonly<T[K]> } : T;

export type Root<C extends ContractShape<C>> = { [R in keyof C]: C[R]["root"] extends true ? R : never }[keyof C];
type Fields<C extends ContractShape<C>, R extends keyof C> = C[R]["fields"];
type Trav<C extends ContractShape<C>, R extends keyof C> = C[R]["traverse"];
type TravMany<C extends ContractShape<C>, R extends keyof C> = C[R] extends { readonly traverseMany: infer M } ? M : {};
type TravManySel<M, K extends keyof M> = M[K] extends { select: infer S } ? S : never;
type TravManyTarget<C extends ContractShape<C>, M, K extends keyof M> = M[K] extends { target: infer T extends keyof C } ? T : never;
type TravSel<C extends ContractShape<C>, R extends keyof C, K extends keyof Trav<C, R>> = Trav<C, R>[K] extends { select: infer S } ? S : never;
type TravTarget<C extends ContractShape<C>, R extends keyof C, K extends keyof Trav<C, R>> = Trav<C, R>[K] extends { target: infer T extends keyof C } ? T : never;

type MoreDepth = 0 | 1 | 2;
type PreviousDepth<D extends MoreDepth> = D extends 2 ? 1 : 0;
type RootNestedDepth<C extends ContractShape<C>, R extends keyof C> =
  C[R] extends { readonly traverseDepth: 4 } ? 2 : C[R] extends { readonly traverseDepth: 3 } ? 1 : 0;
type NestedSelection<C extends ContractShape<C>, T extends keyof C, A, D extends MoreDepth> =
  | A
  | (D extends 0 ? never : {
      [K in keyof Trav<C, T> & A & string]: {
        readonly [P in K]: { readonly select: readonly NestedSelection<C, TravTarget<C, T, K>, TravSel<C, T, K>, PreviousDepth<D>>[] }
      }
    }[keyof Trav<C, T> & A & string]);

/** select 항목: 공개 필드 이름, 또는 공개 관계와 그 대상의 허용된 선택 목록. */
export type SelectItem<C extends ContractShape<C>, R extends keyof C> =
  | (keyof Fields<C, R> & string)
  | { [K in keyof Trav<C, R> & string]: { readonly [P in K]: { readonly select: readonly NestedSelection<C, TravTarget<C, R, K>, TravSel<C, R, K>, RootNestedDepth<C, R>>[] } } }[keyof Trav<C, R> & string]
  // 1:N 관계는 select와 (정의 상한 이하의) limit만 받는다. 자식 안의 관계는 타입에서도 열지 않는다.
  | { [K in keyof TravMany<C, R> & string]: { readonly [P in K]: { readonly select: readonly TravManySel<TravMany<C, R>, K>[]; readonly limit?: number } } }[keyof TravMany<C, R> & string];

// filter 값 타입은 select 공개와 별개인 filterFields에서 온다(F03).
type ValueOf<C extends ContractShape<C>, R extends keyof C, F extends string> = F extends keyof C[R]["filterFields"] ? C[R]["filterFields"][F] : never;
// in은 값 배열(서버 상한 50), isNull은 bool이다. 나머지 연산은 필드 값 하나를 받는다.
type OpValue<O extends string, V> = O extends "in" ? readonly V[] : O extends "isNull" ? boolean : V;
type FilterForKey<C extends ContractShape<C>, R extends keyof C, K extends string> = {
  [F in keyof C[R]["filterFields"] & string]: K extends `${F}.${infer O}`
    ? O extends "eq" | "in" | "isNull" | "gte" | "lte" | "gt" | "lt" | "prefix" | "contains" | "like" | "fullText"
      ? { readonly field: F; readonly op: O; readonly value: OpValue<O, ValueOf<C, R, F>> }
      : never
    : never;
}[keyof C[R]["filterFields"] & string];
export type FilterItem<C extends ContractShape<C>, R extends keyof C> = {
  [K in C[R]["filter"] & string]: FilterForKey<C, R, K>;
}[C[R]["filter"] & string];
export type FilterTree<C extends ContractShape<C>, R extends keyof C> =
  | (C[R] extends {readonly treeFilter: infer K extends string} ? FilterForKey<C, R, K> : never)
  | {readonly and: readonly FilterTree<C, R>[]; readonly or?: never; readonly not?: never; readonly field?: never}
  | {readonly or: readonly FilterTree<C, R>[]; readonly and?: never; readonly not?: never; readonly field?: never}
  | {readonly not: FilterTree<C, R>; readonly and?: never; readonly or?: never; readonly field?: never};
type SameChildGroup<C extends ContractShape<C>, R extends keyof C> = {
  [Rel in keyof TravMany<C, R> & string]: {
    readonly sameChild: readonly [
      FilterForKey<C, R, Extract<C[R]["filter"], `${Rel}.${string}.eq`>>,
      FilterForKey<C, R, Extract<C[R]["filter"], `${Rel}.${string}.eq`>>,
      ...FilterForKey<C, R, Extract<C[R]["filter"], `${Rel}.${string}.eq`>>[]
    ];
    readonly field?: never;
    readonly op?: never;
    readonly value?: never;
  }
}[keyof TravMany<C, R> & string];
export type FilterOpt<C extends ContractShape<C>, R extends keyof C> =
  | {readonly filter?: readonly (FilterItem<C, R> | SameChildGroup<C, R>)[]; readonly filterTree?: never}
  | (C[R] extends {readonly treeFilter: string} ? {readonly filter?: never; readonly filterTree: FilterTree<C, R>} : never);
export type SortItem<C extends ContractShape<C>, R extends keyof C> = { readonly field: C[R]["sort"] & string; readonly dir?: "asc" | "desc" };

/** offset은 budget이 opt-in한 resource에만 연다. 값 범위(0..=maxOffset)는 타입이 아니라 서버가 검사한다. */
export type OffsetOpt<C extends ContractShape<C>, R extends keyof C> = C[R] extends { readonly maxOffset: number } ? { readonly offset?: number } : {};

/** after는 budget이 cursor를 opt-in한 resource에만 연다. id는 필수이고 정렬 필드는 선택 값이다. 정확한 키 조합은 서버가 요청 sort와 대조한다. */
type CursorFields<C extends ContractShape<C>, R extends keyof C> = {
  readonly id: C[R]["fields"]["id"];
} & {
  readonly [K in Exclude<((C[R]["sort"] & string) | "id") & keyof C[R]["fields"], "id">]?: C[R]["fields"][K];
} & (C[R] extends { readonly relationCursorFields: infer F } ? Readonly<Partial<F>> : {});
export type CursorOpt<C extends ContractShape<C>, R extends keyof C> = C[R] extends { readonly cursor: true }
  ? { readonly after?: CursorFields<C, R> }
  : {};

export type Query<C extends ContractShape<C>, R extends Root<C>> = {
  readonly read: R;
  readonly select: readonly SelectItem<C, R>[];
  readonly sort?: readonly SortItem<C, R>[];
  readonly limit?: number;
} & OffsetOpt<C, R> & CursorOpt<C, R> & FilterOpt<C, R>;

type U2I<U> = (U extends unknown ? (x: U) => void : never) extends (x: infer I) => void ? I : never;
type Simplify<T> = { [K in keyof T]: T[K] } & {};
type One<C extends ContractShape<C>, R extends keyof C, I> = I extends keyof Fields<C, R> & string
  ? { [P in I]: Fields<C, R>[P] }
  : I extends object
    ? {
        [Rel in keyof I & keyof Trav<C, R> & string]: I[Rel] extends { readonly select: infer A extends readonly unknown[] }
          ? Simplify<RelRow<C, TravTarget<C, R, Rel>, A>> | null
          : never;
      } & {
        // 1:N: 자식 행 배열. 자식이 없거나 정책상 안 보이면 빈 배열이고 null이 아니다.
        [Rel in keyof I & keyof TravMany<C, R> & string]: I[Rel] extends { readonly select: infer A extends readonly unknown[] }
          ? Simplify<RelRow<C, TravManyTarget<C, TravMany<C, R>, Rel>, A>>[]
          : never;
      }
    : never;
// 관계 안 select도 루트와 같은 규칙: tuple은 항목별, 조건부 항목은 union, 길이 미정 배열은 선택적(r5 R5-04).
type OneF<C extends ContractShape<C>, T extends keyof C, F> = F extends keyof Fields<C, T> & string
  ? { [P in F]: Fields<C, T>[P] }
  : F extends object ? {
      [K in keyof F & keyof Trav<C, T> & string]: F[K] extends { readonly select: infer A extends readonly unknown[] }
        ? Simplify<RelRow<C, TravTarget<C, T, K>, A>> | null
        : never
    } : never;
type AllOfF<C extends ContractShape<C>, T extends keyof C, A extends readonly unknown[]> = A extends readonly [infer H, ...infer Rest] ? OneF<C, T, H> & AllOfF<C, T, Rest> : unknown;
type RelRow<C extends ContractShape<C>, T extends keyof C, A extends readonly unknown[]> = number extends A["length"] ? Partial<U2I<OneF<C, T, A[number]>>> : AllOfF<C, T, A>;
// 고정 tuple은 항목별 교집합을 만든다. 한 항목이 union(조건부 선택)이면 결과도 union으로 남긴다(F01).
type AllOf<C extends ContractShape<C>, R extends keyof C, T extends readonly unknown[]> = T extends readonly [infer H, ...infer Rest] ? One<C, R, H> & AllOf<C, R, Rest> : unknown;
/** 결과 행 타입. 관계는 대상 행 정책으로 가려질 수 있어 null을 포함한다.
 *  길이를 모르는 배열(동적으로 만든 select)은 모든 필드를 선택적으로 본다. */
export type Row<C extends ContractShape<C>, R extends keyof C, S extends readonly unknown[]> = number extends S["length"]
  ? Simplify<Partial<U2I<One<C, R, S[number]>>>>
  : Simplify<AllOf<C, R, S>>;

type IsUnion<T> = [T] extends [U2I<T>] ? false : true;
/** select 형식 검사: 빈 select 금지, 관계 항목은 관계 키 정확히 하나(F02). */
type CheckItem<I> = I extends string ? I : I extends object ? (IsUnion<keyof I> extends true ? never : I) : never;
/** 이미 나온 select 항목(필드 이름 또는 관계 이름)을 다시 쓰는지. 서버는 중복을 `WIRE.DUPLICATE`로 거절한다. 길이가 정해진 tuple만 본다. */
type SelectKey<I> = I extends string ? I : I extends object ? (IsUnion<keyof I> extends true ? never : keyof I & string) : never;
type HasDuplicate<S extends readonly unknown[]> = S extends readonly [infer H, ...infer T]
  ? [SelectKey<H>] extends [never] ? HasDuplicate<T> : [SelectKey<H>] extends [SelectKey<T[number]>] ? true : HasDuplicate<T>
  : false;
export type CheckSel<S extends readonly unknown[]> = S extends readonly [] ? never : HasDuplicate<S> extends true ? never : { [K in keyof S]: CheckItem<S[K]> };

export type ExtensionShape = { readonly input: Record<string, unknown>; readonly output: Record<string, unknown> };
export type ExtensionContractShape<E> = { [K in keyof E]: ExtensionShape };
export type ScalarDescriptor = { readonly type: string; readonly nullable: boolean; readonly values?: readonly string[]; readonly range?: readonly [number, number]; readonly optional?: boolean; readonly fields?: Readonly<Record<string, ScalarDescriptor>> };
export type ExtensionDescriptors<E> = { readonly [K in keyof E]: { readonly input: Readonly<Record<string, ScalarDescriptor>>; readonly output: Readonly<Record<string, ScalarDescriptor>> } };
export type ExtensionBinding<C extends ContractShape<C>, A extends ApplyContractShape<A>, E extends ExtensionContractShape<E>> = ApplyBinding<C, A> & {
  readonly __extensions?: E;
  readonly extensions: ExtensionDescriptors<E>;
  readonly readDescriptors: ReadDescriptors<C>;
};

export type WriteExtensionDescriptors<W> = ExtensionDescriptors<W> & {
  readonly [K in keyof W]: { readonly access: readonly string[] };
};
export type PrototypeBinding<C extends ContractShape<C>, A extends ApplyContractShape<A>, E extends ExtensionContractShape<E>, W extends ExtensionContractShape<W>> = ExtensionBinding<C, A, E> & {
  readonly __writes?: W;
  readonly writeExtensions: WriteExtensionDescriptors<W>;
};
export type OperationDescriptors<O> = ExtensionDescriptors<O> & {
  readonly [K in keyof O]: { readonly lifetime: "sync" | "durable" | "stream"; readonly effect: "none" | "managed"; readonly deadlineMs: number; readonly dependencies: { readonly worker: readonly string[]; readonly authorization: readonly string[] } }
    & ({ readonly lifetime: "stream"; readonly chunk: Readonly<Record<string, ScalarDescriptor>>; readonly maxChunks: number; readonly maxBytes: number } | { readonly lifetime: "sync" | "durable" });
};
/** Operations whose declared lifetime is `stream`: their `chunk` shape is the typed frame the caller iterates. */
export type StreamOperationNames<O> = { [K in keyof O]: O[K] extends { readonly chunk: Record<string, unknown> } ? K : never }[keyof O] & string;
export type OperationBinding<C extends ContractShape<C>, A extends ApplyContractShape<A>, E extends ExtensionContractShape<E>, W extends ExtensionContractShape<W>, O extends ExtensionContractShape<O>> = ExtensionBinding<C, A, E> & {
  readonly __writes?: W;
  readonly writeExtensions?: WriteExtensionDescriptors<W>;
  readonly __operations?: O;
  readonly operations: OperationDescriptors<O>;
};
/**
 * 쓰기 확장의 결과. 실패 중 `code`가 `WIRE.EXTENSION_REJECTED`이면 확장이 `ctx.reject(code, message)`로 업무상 거절한 것이고,
 * `appCode`가 확장이 고른 업무 코드(분기에 쓴다), `msg`가 사용자에게 보일 문장이다. 쓴 것은 모두 되돌려졌다.
 * `WIRE.EXTENSION_ERROR`는 확장 코드의 실패다. 개발 모드 서버만 원인 분류 `cause`와 `detail`을 함께 돌려준다.
 */
export type WriteExtensionResult<O> =
  | { readonly ok: true; readonly output: DeepReadonly<O>; readonly tags: readonly string[]; readonly replayed?: boolean; readonly recovered?: boolean }
  | { readonly ok: false; readonly code: string; readonly msg?: string; readonly recovered?: boolean; readonly requestId?: string; readonly retry?: RetryGuidance; readonly appCode?: string; readonly cause?: string; readonly detail?: string };


export type ReadDescriptors<C extends ContractShape<C>> = {
  readonly [R in keyof C]: {
    readonly root: boolean;
    readonly maxRows: number;
    readonly traverseDepth?: 3 | 4;
    readonly fields: Readonly<{ [F in keyof C[R]["fields"]]: ScalarDescriptor }>;
    readonly traverse: Readonly<{ [T in keyof C[R]["traverse"]]: { readonly target: string; readonly select: readonly string[] } }>;
    readonly traverseMany?: Readonly<{ [T in keyof TravMany<C, R>]: { readonly target: string; readonly select: readonly string[]; readonly maxLimit: number } }>;
    readonly report?: { readonly maxRows: number; readonly fields: Readonly<Record<string, ScalarDescriptor>> };
    readonly window?: {
      readonly maxRows: number;
      readonly fields: Readonly<Record<string, ScalarDescriptor>>;
      readonly windows: Readonly<Record<string, { readonly ranking: boolean; readonly partition: readonly string[]; readonly type: ScalarDescriptor }>>;
    };
  };
};
