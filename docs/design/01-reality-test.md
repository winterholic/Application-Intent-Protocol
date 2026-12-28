# 01. Reality Test: design requirements

These are proposed independent test requirements, not evidence of current support. Prior examples derived from a private application are retired from the working tree; the unchanged Git history records them.

## Cases 1–12: framework requirements (independent fixtures required)

1. Typed registration with unique membership and bounded attachments.
2. Atomic batch decisions, deterministic errors, and bounded effects.
3. Consistent role changes and owner invariants.
4. Single and bulk state transitions governed by one declaration.
5. Account departure, related data retention, and external-effect settlement.
6. Identity or membership changes with dependent policy updates.
7. Overlap and uniqueness constraints on time-bound records.
8. Read projections with explicit cache and counter contracts.
9. Stable filtering, ordering and pagination.
10. Visible related rows and related-data policy.
11. Typed financial totals and transactional consistency.
12. Scheduled work, notification and retention deadlines.

Each needs an independently authored fixture, expected observable data and contract, runtime limits and error evidence. The remaining illustrative commerce cases were proposed as generic examples, not actual execution proof.

## Case 13. 주문 생성 + 재고 예약 + 쿠폰

**요구사항**: 주문 시 재고를 예약(15분 유지), 쿠폰은 1인 1회. 결제 안 하면 예약 해제.

**AIP 표현**
```aipoc
entity Coupon {
  owner: Member
  status: CouponStatus = ISSUED
  lifecycle status {
    ISSUED -> USED
    USED -> ISSUED
  }
}

command CreateOrder(lines: List<OrderLineInput> max 50, coupon: Coupon?) idempotent {
  allow authenticated
  require when coupon: coupon.owner = actor and coupon.status = ISSUED else COUPON_NOT_USABLE
  do {
    insert Order { customer: actor, status: PENDING } as order
    insert OrderItem from lines l { order, product: l.product, quantity: l.quantity, price: l.product.price }
    reserve stock of order.items for 15m else OUT_OF_STOCK          // L3 형식 (inventory)
    when coupon: set coupon.status = USED, order.coupon = coupon
    set order.total = sum(order.items i: i.price * i.quantity) - discount(coupon)
  }
  emit OrderCreated { order }
}

on StockReservationExpired e when e.order.status = PENDING do {
  release stock of e.order.items
  set e.order.status = EXPIRED
  when e.order.coupon: set e.order.coupon.status = ISSUED
}
```
`reserve stock ... for 15m`은 inventory L3 형식이다. 하강: 재고 행을 정렬 잠금 → 차감 → 예약 행 insert → 만료 타이머 등록.

**정적 보장**: 쿠폰 상태 전이 검사. 예약에는 반드시 해제 경로(만료 또는 확정)가 있어야 함(E-RESERVE-LEAK).
**런타임 보장**: 재고는 잠금 순서 고정으로 교착 없이 차감, `stock >= 0` 불변식은 CHECK. 만료는 내구성 타이머.
**누수 가능성**: 재고 모델이 도메인마다 다르다(옵션, 창고). inventory 형식은 표준 라이브러리 중 가장 추상화가 새기 쉬운 곳.

---

## Case 14. 결제

**요구사항**: 외부 PG로 결제. 네트워크 타임아웃이 나도 이중 결제는 없어야 한다. 결제 승인 후 서버가 죽어도 주문 상태가 결국 맞아야 한다. PG 웹훅으로도 확정될 수 있다.

**AIP 표현**
```aipoc
command PayOrder(order: Order, method: PaymentMethodToken) idempotent by order {
  allow order.customer = actor
  require order.status = PENDING else ORDER_NOT_PAYABLE
  do {
    payments.authorize(order.total, method, key: order.id) as auth      // reservable
    set order.status = PAID, order.paymentRef = auth.ref
    confirm stock of order.items
  }
  emit OrderPaid { order, amount: order.total }
}

webhook PaymentCaptured via payments.webhook {
  on CAPTURED(e) do { update Order o where o.paymentRef = e.ref and o.status = PAID set settledAt = now }
}
```

**컴파일러의 배치** (`aip explain PayOrder`)
1. 멱등 키(order.id) 선점
2. `payments.authorize` 실행 (커밋 전, reservable). 타임아웃이면 결과는 "모름" → 같은 키로 `payments.lookup` 조회 후 판정
3. DB 트랜잭션: 주문 잠금, 상태 재확인, 갱신, 재고 확정, outbox(capture 요청, OrderPaid)
4. 커밋 실패 → `payments.void(auth)` 보상 (saga 기록에서)
5. 커밋 성공 → outbox가 `payments.capture` 실행(멱등 재시도)
6. 프로세스가 3과 4 사이에 죽으면 → 복구 시 saga 기록을 보고 lookup 후 void 또는 확정

**정적 보장**: reservable 효과에 보상(void)이 서명에 존재, 재시도 가능한 효과는 멱등 키 또는 lookup capability 필수(E-EFFECT-RETRY-UNSAFE). 이 명령은 커밋 전 외부 효과가 있으므로 직렬화 실패 시 **자동 재시도 불가**로 판정되고, 대신 멱등 키 재요청으로 안전하게 재시도하라고 계약에 적힌다.
**런타임 보장**: saga 상태가 Postgres에 기록되어 크래시 후 복구.
**누수 가능성**: PG마다 authorize/capture 모델이 다르다(즉시 매입만 지원하는 PG). 그 경우 extension이 `reservable` 대신 `irreversible + refundable`로 서명을 낮추고, 컴파일러는 배치를 바꾼다(커밋 후 결제 + 실패 시 환불). **서로 다른 PG를 같다고 가장하지 않는다.**

---

## Case 15. 주문 취소

**요구사항**: 배송 전까지 취소 가능. 결제된 주문이면 환불. 재고 복원, 쿠폰 복원, 주문 목록 캐시 무효화, 이벤트를 Kafka로 발행.

**AIP 표현**
```aipoc
command CancelOrder(order: Order) idempotent by order {
  allow order.customer = actor or actor.role = ADMIN
  require order.status in [PENDING, PAID, PREPARING] else ORDER_NOT_CANCELLABLE
  do {
    when order.status = PAID or order.status = PREPARING:
      payments.refund(order.paymentRef, order.total, key: order.id)   // deferred, idempotent
    update Product p via order.items i set p.stock += sum(i.quantity)
    when order.coupon: set order.coupon.status = ISSUED
    set order.status = CANCELLED
  }
  emit OrderCancelled { order } to kafka topic "orders" key order.id
}

query MyOrders cached 60s per actor { ... }   // 무효화 대상은 컴파일러가 도출
```

**정적 보장**: `MyOrders`의 읽기 집합(Order.status 등)과 `CancelOrder`의 쓰기 집합이 겹치므로 무효화가 자동 생성됨. Kafka 발행은 outbox 경유(at-least-once), 소비자 계약에 "중복 가능, key 단위 순서"가 명시됨.
**런타임 보장**: 환불은 커밋 후 멱등 재시도. 환불이 영구 실패하면 → 주문은 이미 CANCELLED. 이것이 도메인이 답해야 할 질문이다("환불 실패한 취소"를 어떤 상태로 둘 것인가). 컴파일러는 **이 질문이 존재한다는 것**을 알려준다: deferred 효과에 실패 처리 선언이 없으면 W-EFFECT-NO-FAILURE-PATH.
**누수 가능성**: 부분 환불, 부분 취소. 금액 계산 규칙이 커지면 순수 함수(`fn`) escape hatch.

---

## Acceptance

Prove the above on independent fixtures and clearly separate static diagnostics, native runtime results, and unsupported expressiveness. Include transaction/effect outcomes, cache consistency and scheduler recovery. No private application parity claim is inferred.
