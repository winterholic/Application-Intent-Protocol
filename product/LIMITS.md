# 표현력 한계와 확장 우회

AIP 1.0의 선언(`.aip`)은 읽기, 필터·정렬·페이지, 관계, 행·필드 권한, 상태 전이, 부분 수정, 원자 묶음을 서버 코드 없이 표현한다. 아래 E1~E9는 실제 앱에서 확인한 표현력 제약과 현재 경로다. E1·E2·E7은 PostgreSQL 제품 경로에서 개선됐다. 남은 제약에는 공식 서버 확장(`extension write`)이나 명시적인 호출 순서를 사용한다. 어떤 기능이 1.0 지원인지는 [지원 범위](SUPPORT.md)를 본다.

이 한계는 두 앱을 새로 설계해 끝까지 구현하면서 찾았다(다중 사용자 할일 공유, 테넌트별 재고·주문). 앱마다 확장 코드는 22~24줄이었고 서버 Controller·DTO·Service·Repository 코드는 없었다. 아래 예시 중 "실행"으로 표시한 것은 이 문서를 쓰며 실제 PostgreSQL 17과 `aip service serve`로 돌린 것이고, "check"는 `aip service check`만 통과시킨 것이다.

| # | 한계 | 우회 | 확인 |
| --- | --- | --- | --- |
| E1 | 부모·자식 원자 생성 | 한 `bundle`에서 앞 create의 ID를 `refs`로 전달 | HTTP·PostgreSQL |
| E2 | 가변량 증감 | 전이 `input`의 양수 항을 잠근 행 값에 더하거나 뺀다 | HTTP·PostgreSQL |
| E3 | `sumProduct(수량,단가)` 코드 추가; 일반 산식은 미지원 | 기존 확장 우회 유지 | 집중 PG SQL oracle 회귀 통과(12/8); 기존 우회 실행 |
| E4 | 참조 생성은 대상 행을 읽을 수 있어야 한다 | 디렉터리는 공개하고 민감 필드만 필드 정책으로 가린다 | check |
| E5 | 기존 cursor는 nullable 정렬을 거부; main 후보 `cursor; nullableCursor` 추가 | offset 또는 신규 opt-in | 기존 실행 확인; opt-in PG 전체 페이지 순회 회귀 통과(12/8) |
| E6 | 전이의 `from`은 필수다 | `from true` | check |
| E7 | PostgreSQL 쓰기 확장의 원자 생성 | `access create.<Resource>`와 `ctx.data.create` | HTTP·PostgreSQL |
| E8 | 일반 배열·저장 배열은 미지원; 확장 입출력은 제한된 primitive List만 추가 | `List(Int,32)` 등 선언된 한정 목록; 그 밖의 형태는 `Json`과 확장 검증 | 기존 일반 배열 거부 및 소비자 앱 변형 B 실행; DATA-17/18/19 실제 제한된 worker/HTTP/SDK 회귀 |
| E9 | `target.where`·효과가 잠그는 행은 연산 순서가 잠금 순서다 | `target.ids`·compose 대상은 서버가 순서를 정리하므로 그대로 둔다. `where` 대상은 모든 호출자가 같은 순서로 쓴다 | PostgreSQL 동시 시험 |
| E12 | DB 어댑터 간 차이: PostgreSQL 관리형과 MySQL 외부 채택은 같은 정의와 요청에 같은 `code`, 행, 변경 id를 낸다. 남은 차이는 아래 표다 | 정의를 쓸 때 `aip service preflight --adapter mysql`로 확인한다 | 실제 PostgreSQL 17과 MySQL 8.4 차등 시험 |

## 우회에 쓰는 확장의 모양

확장은 정의에 계약을 선언하고, 서버가 격리된 worker에서 실행한다. 확장이 쓸 수 있는 읽기와 전이는 `access`에 적은 것뿐이다. 호출자가 직접 부를 수 없는 전이는 `expose apply … internal`로 표시하면 확장만 부를 수 있다. 서버는 확장 안의 읽기와 쓰기에도 호출자의 행·필드 정책과 계약을 그대로 적용하고, 호출 전체를 한 트랜잭션과 바깥 멱등 키 아래에서 커밋한다.

```aip
extension write place {
  input { id: Order.Id }
  output { id: Order.Id; total: Int }
  access read.OrderLine, read.Product, Product.setStock, Order.finish   // 읽을 resource와 부를 전이
  effect db
  deadline 2s
  implementation "shop.place"
}
```

설정은 `"workers": {"directory": "./extensions", "language": "node", "enable_writes": true}`다. 확장 자체의 계약, 격리, `ctx` 호출은 [관리형 실행](MANAGED-EXECUTION.md)을 따르고, 확장 ABI는 1.0에서 확정 전이다([지원 범위](SUPPORT.md#지원-범위-표) 16번). 아래 초기 주문 예제는 `ctx.data.read`와 `ctx.data.apply`만 사용했다. `ctx.data.apply(resource, transition, ids, key, values, expect)`의 `key`는 `undefined`로 둔다(바깥 요청의 멱등 키가 이미 확장 호출 전체를 덮는다).

아래 E1~E3는 하나의 앱(재고와 주문)으로 실행했다.

```aip
actor Member
resource Member { fields { id: Id } rows read when id = actor }
resource Product {
  fields { id: Id; sku: Text(1..40); stock: Int(0..1000000) }
  rows read when actor != null
  transition setStock { allow actor != null; from true; patch stock; expect stock }
  expose read { select id, sku, stock; filter id.eq; sort id; budget { rows 50; depth 1; deadline 1s; cost 100 } }
  expose apply setStock { target id; bulk maxRows 1; internal }
}
resource Order {
  fields { id: Id; owner: Member; total: Int(0..1000000000); placed: Bool }
  rows read when owner = actor
  transition finish { allow owner = actor; from placed = false; patch total; to placed = true }
  expose read { select id, total, placed; filter id.eq; sort id; budget { rows 50; depth 1; deadline 1s; cost 100 } }
  expose create { allow owner = actor; fields owner, total, placed }
  expose apply finish { target id; bulk maxRows 1; internal }
  extension write place {
    input { id: Order.Id }
    output { id: Order.Id; total: Int }
    access read.OrderLine, read.Product, Product.setStock, Order.finish
    effect db
    deadline 2s
    implementation "shop.place"
  }
}
resource OrderLine {
  fields { id: Id; order: Order; product: Product; qty: Int(1..1000); unitPrice: Int(0..1000000) }
  rows read when order.owner = actor
  expose read { select id, qty, unitPrice, product; filter order.eq; sort id; budget { rows 50; depth 1; deadline 1s; cost 100 } }
  expose create { allow order.owner = actor; fields order, product, qty, unitPrice }
}
```

`Product.setStock`과 `Order.finish`는 `internal`이라 호출자가 직접 부르면 `WIRE.NOT_EXPOSED`(`Product.setStock는 공개된 쓰기 동작이 아님`)이다. 확장만 호출할 수 있어서, 호출자가 재고에 임의 값을 쓰는 통로가 되지 않는다.

## E1. 부모·자식 원자 생성

`bundle`의 앞 create가 돌려준 ID를 뒤 create의 참조 필드에 넣을 수 있다. TypeScript의 `b.create()`가 반환하는 핸들은 생성한 리소스 타입을 보존한다. 서버는 연산 순서, 참조 타입, 호출자의 행 가시성, 각 create의 허용 규칙을 검사한다. 주문 줄 생성이나 재고 차감이 실패하면 같은 묶음의 주문도 롤백된다.

```ts
await client.bundle((b) => {
  const order = b.create("Order", { owner: memberId, total: 700, placed: true });
  b.create("OrderLine", { product: productId, qty: 3, unitPrice: 200 }, { order });
  b.apply({ apply: "Product.take", target: { ids: [productId] }, input: { qty: 3 } });
}, { key: "order-1" });
```

이 예제의 리소스와 타입은 [주문 fixture](tests/fixtures/expr-apps/orders/orders.target.aip)를 기준으로 한다. 주문 합계를 서버에서 계산하려면 E3의 확장 경로를 사용한다. 참조 가능한 범위는 [SDK 묶음과 조합](SDK.md#묶음bundle과-조합compose)을 본다.

## E2. 입력 수량을 이용한 원자 증감

전이에서 `input { qty: Int(1..1000) }`, `from stock >= input.qty`, `to stock = stock - input.qty`로 재고를 차감한다. PostgreSQL은 대상을 잠근 뒤 현재 재고를 검사하고, 범위를 벗어나거나 계산 대상 또는 항이 NULL이면 해당 쓰기를 거절한다. 제한 산술의 허용 타입, 항, 조건 범위는 [정의 문법](../spec/definition-syntax.md)을 따른다.

예전의 읽기·계산·`patch expect` 경로는 서버 코드에서 합계를 계산하는 예제로도 사용할 수 있다. `expect stock`은 읽은 뒤 재고가 바뀌었으면 `WIRE.CONFLICT`로 거절한다. 다음 코드는 초기 주문 fixture의 흐름이다.

```js
// extensions/shop.mjs
export async function place(input, ctx) {
  const lines = await ctx.data.read({ read: "OrderLine", select: ["qty", "unitPrice", "product"],
    filter: [{ field: "order", op: "eq", value: input.id }] });
  if (lines.rows.length === 0) throw new Error("empty order");
  let total = 0;
  for (const line of lines.rows) {
    const productId = String(line.product.id ?? line.product);
    const page = await ctx.data.read({ read: "Product", select: ["id", "stock"],
      filter: [{ field: "id", op: "eq", value: productId }] });
    const stock = page.rows[0].stock;
    if (stock < line.qty) throw new Error("out of stock");
    await ctx.data.apply("Product", "setStock", [productId], undefined, { stock: stock - line.qty }, { stock });
    total += line.qty * line.unitPrice;
  }
  await ctx.data.apply("Order", "finish", [input.id], undefined, { total }, undefined);
  return { id: input.id, total };
}
```

실행 결과: 재고 10과 5에서 주문(3개, 2개) 뒤 7과 3이 됐다. 둘째 줄의 재고가 모자라는 주문(줄 1은 2개, 줄 2는 100개)은 호출자에게 `WIRE.EXTENSION_ERROR`(`공식 WRITE 확장 호출 거부`)를 돌려주고, 첫 줄의 차감도 되돌아가 재고는 7과 3 그대로, 주문은 `placed: false`로 남았다. `ctx.data.read`의 필터는 호출 대상 resource의 `expose read … filter`에 있는 항목만 쓸 수 있다(위 정의의 `order.eq`, `id.eq`). 목록에 없으면 호출이 거부되고 그 호출 전체가 실패 처리된다. 확장이 예외를 잡아도 되돌릴 수 없다. 이 초기 예제에서 재고 부족을 일반 예외로 던졌을 때 호출자는 `WIRE.EXTENSION_ERROR`를 받았다. 업무 거절 코드를 반환하는 예제는 [확장 예제](tests/fixtures/expr-apps/orders/extensions/shopb.mjs)를 본다.

## E3. 계산 집계의 제한

기존 지원 기준의 `release`는 `count`와 단일 필드의 `sum`, `min`, `max`다. 2026-12-06 main에 `countDistinct`, 행별 `avg`, Decimal `min`/`max` 코드 및 회귀를 추가했다(12/8 집중 PG 회귀 통과; 정식 지원 판정은 아직 변경하지 않음). `release sumProduct(qty,unitPrice)`로 두 숫자 필드의 곱 합산을 제품 경로에 추가했다(집중 PG SQL oracle 회귀 통과). 결과는 두 scale의 합과 같은 non-null Decimal이고 NULL 피연산자는 제외된다. 일반 산식·다중 항·MySQL은 미지원이다.

우회: 확장이 계산해서 값을 비정규화 필드에 저장한다. 위 `place`가 `total`을 합산해 `Order.finish`의 `patch total`로 쓴다. 실행 결과는 줄 `3×200 + 2×50`에서 `total: 700`이다. 저장된 합계는 줄을 바꾸는 다른 경로가 생기면 어긋날 수 있으므로, 줄을 바꾸는 경로를 이 확장 하나로 제한한다.

## E4. 참조 생성은 대상 행을 읽을 수 있어야 한다

`create`의 참조 값은 호출자가 **읽을 수 있는 행**이어야 한다. 안 보이는 행은 없는 행과 같은 `WIRE.MISSING_TARGET`이다. 목록 공유처럼 다른 사용자를 지정하려면 사용자 디렉터리를 읽을 수 있어야 한다. `Member`를 본인만 읽게 만들면 공유 생성이 항상 `MISSING_TARGET`으로 실패한다.

우회: 디렉터리 행은 읽게 하고, 민감한 필드만 필드 정책으로 가린다. 다른 사람의 `email`은 null로 보인다.

```aip
actor Member
resource Member {
  fields { id: Id; email: Email }
  rows read when actor != null
  field email read when id = actor.id
  expose read { select id, email; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
```

check로 통과를 확인했다. 필드 정책이 걸린 필드(`email`)는 filter, sort, 집계에 쓸 수 없다.

## E5. cursor 페이지는 nullable 정렬과 함께 못 쓴다

마감일처럼 nullable 필드로 정렬하는 목록에 cursor를 켜면 거부된다.

```
DEF.CURSOR_NULLABLE_SORT  cursor를 켜면 nullable 필드 `dueAt`는 sort에 쓸 수 없음
```

우회: `cursor` 대신 `offset N`을 쓴다(`budget { …; offset 200 }`). offset 페이지는 상한이 있어 뒤쪽 페이지를 깊게 넘길 수 없다. 거부 오류는 실행했고 offset 정의는 check로 통과를 확인했다. 정렬 필드를 non-null로 두는 방법(예: 마감일 없음을 먼 미래 값으로 저장)도 있으나 의미를 앱이 정해야 한다.

## E6. 전이의 `from`은 필수다

`patch`만 있는 전이도 `from`과 `allow`가 필수다. 빠지면 `DEF.MISSING_ITEM`이다. "조건 없는 수정"은 `from true`로 쓴다(`from version >= 0` 같은 항진식을 만들 필요가 없다).

```aip
transition setStock { allow actor != null; from true; patch stock; expect stock }
```

위 E1~E3 정의가 이 형태이고 check와 실행을 통과했다.

## E7. PostgreSQL 쓰기 확장에서 원자 생성

`access create.<Resource>`와 해당 리소스의 `expose create`를 선언하면 `ctx.data.create(resource, values)`를 부를 수 있다. 서버는 호출자의 정책으로 공개 create 경로를 실행하며, 생성 결과 ID를 확장 안의 다음 읽기·전이·생성에서 사용할 수 있다. 암호화 필드가 있는 리소스는 `WIRE.UNSUPPORTED`다. [관리형 실행](MANAGED-EXECUTION.md)에서 트랜잭션, 거절, 멱등 키 규칙을 확인할 수 있다.

주문·재고의 [확장 예제](tests/fixtures/expr-apps/orders/extensions/shopb.mjs)는 서버에서 합계를 계산한 뒤 주문과 줄 생성, 재고 차감, 합계 확정을 한 호출에서 처리한다. [실행 기록](../plan-docs/expressiveness-1.0/consumer-apps.md).

## E8. 확장 입력의 배열은 선언된 bounded List로 제한된다

일반 배열 문법인 `List<Int>`나 `Int[]`는 여전히 지원하지 않는다. 별도 main 후보 계약은 확장 입출력에 `List(Int,32)`처럼 Text·Int·Bool의 한정된 primitive List(최대 1~64개)를 허용하며, 구조화 타입의 실제 worker/HTTP/SDK 검증은 DATA-17/18/19 근거를 따른다. 중첩 배열·참조 원소·일반 저장 필드는 지원하지 않는다. 일반 주문 줄 객체 배열처럼 bounded primitive List로 표현할 수 없는 형태는 `Json` 필드를 사용하고 확장이 모양과 값을 직접 검증해야 한다(`Json`은 서버가 내용을 검사하지 않는다). 주문·재고 [확장 예제](tests/fixtures/expr-apps/orders/extensions/shopb.mjs)(변형 B)는 당시 이 제한 때문에 한 호출에 상품 하나만 받도록 작성했다. 여러 줄이 필요하면 E1의 `bundle`(`refs`)로 줄을 연산마다 만드는 쪽이 선언만으로 된다. 근거는 [소비자 앱 실행 기록 F14](../plan-docs/expressiveness-1.0/consumer-apps.md)다.

## E9. `target.where`·효과가 잠그는 행은 연산 순서가 잠금 순서다

`bundle`은 `atomic` 배열 순서대로 연산을 실행한다. 한 묶음이 `target.ids`나 `compose`로 이름 붙인 행이 둘 이상이면 서버가 **묶음을 시작할 때 그 행들을 `(resource, id)` 순서로 먼저 잠근다.** 연산의 실행 순서, 정책 판정 순서, 오류가 나는 순서와 결과는 바뀌지 않고 잠그는 시점만 앞선다. 호출자가 같은 상품들을 서로 반대 순서로 차감하는 묶음(`[take 1, take 2]`와 `[take 2, take 1]`)을 동시에 보내도 교착하지 않는다. PostgreSQL 17에서 동시 요청 2~12건, 대상 행 2~8개로 잰 결과 서버 로그의 교착 감지가 0건이었고 성공률은 100%였다. 이전에는 2건 겹쳐도 교착 한 번에 약 1.2초가 들고 4건 이상이 겹치면 대부분 `WIRE.DEADLINE_EXCEEDED`였다. 측정표는 [track-b.md](../plan-docs/stabilization-20261122/track-b.md)에 있다.

선잠금은 호출자가 읽을 수 있는 행(`rows read`)만 대상으로 하므로 안 보이는 행을 기다리지 않는다. 없거나 안 보이는 행은 건너뛰고 그 연산이 자기 차례에 `WIRE.MISSING_TARGET`을 낸다. 이름 붙은 행이 하나뿐이면 아무것도 바뀌지 않는다.

아직 남은 제약(순서를 맞추라는 지침은 이 경우에만 필요하다):
- **`target.where`가 고르는 행, 앞 연산이 만든 행, 전이 효과(`effects`)가 다른 resource에서 잠그는 행**은 계획 단계에 알 수 없어서 선잠금에 들지 않는다. 같은 행을 이런 경로로 서로 다른 순서로 잠그는 묶음은 여전히 교착할 수 있다. 서버는 교착(`40P01`)을 서버가 소유하는 선언형 트랜잭션에서 최대 3회 다시 실행하지만, 한 번의 교착 감지에 `deadlock_timeout`(기본 1초)이 들고 쓰기 기한이 2초라 실제로는 한 번 정도만 견딘다.
- 이름 붙은 행을 묶음 끝까지 쥐므로, 같은 행을 갱신하는 다른 호출은 이전보다 일찍부터 기다린다. 한 묶음이 앞 연산에서 일찍 실패해도 그 전에 뒤 연산의 대상 행 잠금을 기다릴 수 있다.
- 다른 모양의 묶음(효과 연쇄, 여러 resource)에서도 수렴한다는 보장은 아니다. 시험한 모양은 한 resource의 여러 행을 `target.ids`로 차감하는 묶음과 줄 생성(FK가 상품 행을 참조) 뒤의 전이다.

지침: **`target.where` 전이처럼 대상이 실행 때 정해지는 연산과 효과가 겹치는 묶음이면 같은 행을 건드리는 연산의 순서를 모든 호출자가 같게 쓴다.** `compose` 연산은 대상 수만큼 행을 잠그므로 대상이 많은 묶음일수록 교착 가능성이 커진다. 근거는 [소비자 앱 실행 기록 8.2절과 11절](../plan-docs/expressiveness-1.0/consumer-apps.md)과 [동시성 반례 탐색](../plan-docs/hardening-1.0/concurrency.md) 5절이다. 연산 순서 자체를 서버가 바꾸는 방안은 의미가 바뀌어 채택하지 않았다([결정 기록](../plan-docs/stabilization-20261122/decisions/b.md)).

## E10. 단독 집계의 시간 한도는 2초로 고정이다

`expose aggregate`로 여는 단독 집계는 정의에서 시간 한도를 정할 수 없다. 서버가 질의를 2초에 끊고 `WIRE.DEADLINE_EXCEEDED`를 돌려준다. 같은 조건에서 `budget { deadline 1s }`를 쓴 `expose read`는 1초에 끊긴다(실측: 읽기 1008 ms, 단독 집계 2007 ms, `product/tests/semantic-wire-measure.test.mjs`). 원본 표가 커서 2초 안에 못 끝나는 집계는 행별 집계(`groupKey`)나 확장으로 나눠야 한다. 정의에서 한도를 정하는 방법은 소유자 결정 대기다(`plan-docs/stabilization-20261122/decisions/d.md` D-DEC-3).

## E11. `Int`의 정확한 범위는 JavaScript 안전 정수까지다

범위를 쓰지 않은 `Int`는 int64 값을 저장하고 서버는 정확히 돌려주지만, TypeScript SDK는 안전 정수(±(2^53-1))를 넘는 값을 `CLIENT.PROTOCOL_ERROR`로 거부하고 쓰기로도 정확히 보낼 수 없다. Python SDK의 일반 `read`는 정확한 정수를 보존하지만 생성 계약을 검증하는 operation/extension의 Int는 JavaScript 안전 정수 범위로 제한된다. `aip service check --dev-checks`는 명시한 Int 범위가 안전 정수를 벗어나면 `DEF.ADVISORY_INT_JS_PRECISION`을 안내한다(정의와 wire는 변경하지 않는다). 앱 전체에서 큰 정수를 쓰려면 안전 정수 범위를 선언하거나 정확한 문자열 타입을 검토한다. 일반 저장 필드의 int64 전용 wire/SDK 타입과 기존 Int 변경은 별도 결정 대기다. 제한된 확장 I/O·operation output의 `Int64` 정규 십진 문자열과 유한 binary64 `Float` 근사 숫자 계약은 main 후보로 존재하며, 실제 worker/HTTP/SDK 근거는 DATA-17/18/19와 [정의 문법](../spec/definition-syntax.md)을 따른다. 저장 필드나 일반 정책 입력으로 확장하지 않는다.

## E12. DB 어댑터 간 차이

같은 정의와 같은 요청 46개를 PostgreSQL 관리형 배포와 MySQL 8.4 외부 채택 배포에 보내 응답과 결과 행을 비교했다(`crates/aip-cli/tests/adapter_differential.rs`, 공식 `aip service` 바이너리와 실제 DB). 생성·부분 수정·기대값 충돌·전이와 반복 무변경·벌크 한도·범위 한도·정원·commit 시점 check·멱등 재생과 key 재사용·번들·미공개 필터·익명·계약 불일치가 모두 같은 `code`와 같은 변경 id를 냈고, 요청이 끝난 뒤 note 행(id, 제목, Decimal 값, 버전, 플래그, 소유자)도 같았다. 비교에서 뺀 응답 필드는 `requestId`, 사람이 읽는 `msg`(문구는 어댑터마다 다르고 `code`가 계약이다), MySQL 번들 응답에만 붙는 `ops`, `contractFingerprint`(아래 별도 항목)다.

설계상의 차이(어댑터 선택 시 알아야 하는 것):

| 항목 | PostgreSQL 관리형 | MySQL 8.4 |
|---|---|---|
| 스키마 소유 | AIP가 `init`·`migrate`로 만들고 바꾼다 | 기존 업무 DB를 `adopt-external`로 채택만 한다. 정의 이행(`migrate`)은 없다 |
| `default database` | `init`이 `EXTERNAL_DEFAULT_REQUIRED`로 거부한다. `aip service preflight --adapter postgres`가 DB 없이 같은 코드로 먼저 알린다 | 허용(실제 DB default가 있어야 채택된다) |
| 개인정보 보호·객체 저장·broker·RAG·정적/파일 mount·저장 암호화 | 지원 범위 안 | 시작 전에 거부된다(`PRIVACY_UNSUPPORTED`, `DB_ADAPTER_UNSUPPORTED`, `ENCRYPTION_ADAPTER_UNSUPPORTED`). `preflight`가 같은 코드를 낸다 |
| integration `retry`(제공자 응답 상태로 job 재시도) | 지원 | 시작 전에 거부된다(`INTEGRATION_RETRY_UNSUPPORTED`). `preflight`가 같은 코드를 낸다. MySQL에서는 확장이 status를 읽고 `retryLater`를 던지는 기존 방식을 쓴다 |
| `service preflight --live` | marker·계획·compat 확인 | 확인하지 않는다(`checked:false`). `adopt-external` 계획 출력이 같은 역할 |
| MariaDB | 해당 없음 | `serve`·`adopt` 거부 |

**계약 지문**: 두 어댑터의 서버는 같은 정의에 같은 지문(`aip service gen`이 SDK에 쓰는 값)을 알리고 받는다. MySQL 서버가 `workers` 설정이 없을 때 생성 SDK가 보낼 수 없는 구형 apply 전용 지문을 쓰던 결함은 고쳤고, 차등 시험이 두 서버와 생성기의 지문이 같음을 확인한다.

## 구분자 규칙(자주 틀리는 점)

한 정의 안에서도 블록마다 구분자가 다르다.

- 전이의 `to` 절의 대입은 **쉼표**다: `to done = true, views = views + 1`. 세미콜론은 `from`, `allow`, `to`, `patch` 같은 서로 다른 항목 사이에 쓴다.
- 효과 블록(`create`, `update`의 중괄호) 안은 **세미콜론**이다: `update Member where id = author { score = 5; level = 2 }`.
- Decimal 리터럴은 따옴표 문자열이다(`"0.00"`). `0`, `0.00`은 `DEF.BAD_VALUE`로 거부되고 올바른 형식을 안내한다.

그 밖의 알려진 제한(단독 nullable `avg` 미지원, 관계 필터·정렬은 명시된 PostgreSQL 루트 read의 제한된 to-one scalar 경로와 to-many 가시 자식 eq/sameChild에 한정, 정렬은 opt-in nullableCursor 가능, 일반 중첩/all/negation·MySQL 관계 조건·다중 `groupKey` 미지원)은 [지원 범위](SUPPORT.md) 4번과 [정의 문법](../spec/definition-syntax.md)을 본다.
