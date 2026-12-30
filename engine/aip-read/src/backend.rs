//! 관계형 저장소 어댑터 경계. 전송 계층은 이 trait만 보고, PostgreSQL 이외의 저장소 구현은 해당 어댑터 crate가 넣는다.
//!
//! 어댑터는 요청마다 배포 펜스를 통과한 읽기 전용 트랜잭션 하나에서 계획을 실행한다. 이 trait에 없는 능력(쓰기, 작업, 파일 등)은
//! 전송 계층이 조용히 흉내 내지 않고 `WIRE.ADAPTER_UNSUPPORTED`로 거부한다.
use crate::{
    id_wire::IdWire,
    plan::{Caller, Plan, Reject},
    sqlgen::Dialect,
};
pub use aip_execution::relational_contract::BackendFuture;
use serde_json::{json, Value};

/// Compiler write-access markers are "read", "create", "transition" or an
/// empty object for external grants. Older in-process fixtures also use empty
/// objects for relational grants; keep those compatible, but never treat a
/// false, null or unrelated marker as authorization.
pub fn write_grant_enabled(name: &str, marker: &Value) -> bool {
    let Some((head, target)) = name.split_once('.') else { return false };
    if head.is_empty() || target.is_empty() {
        return false;
    }
    let empty = marker.as_object().is_some_and(|object| object.is_empty());
    match head {
        "mongo" | "redis" => empty,
        "read" | "create" => empty || marker.as_str() == Some(head),
        _ => empty || marker.as_str() == Some("transition"),
    }
}

/// A read callback grants one resource, not the planner's aggregate/report
/// entry points, even when the caller includes a matching read discriminator.
pub fn worker_read_request_matches(resource: &str, request: &Value) -> bool {
    request.as_object().is_some_and(|object| {
        request["read"].as_str() == Some(resource)
            && !object.contains_key("aggregate")
            && !object.contains_key("report")
            && !object.contains_key("window")
    })
}

/// A server-owned write transaction opened by a relational adapter for one explicit worker action.
/// The same session remains alive until the worker output is validated and the caller commits it.
pub trait RelationalWorkerWrite: Send {
    fn apply<'a>(&'a mut self, transition: &'a str, request: &'a Value, caller: &'a Caller, wire: IdWire)
        -> BackendFuture<'a, Result<Value, Reject>>;
    fn commit(self: Box<Self>, output: Value) -> BackendFuture<'static, Result<Value, Reject>>;
}

pub enum RelationalWorkerWriteStart {
    Replay(Value),
    New(Box<dyn RelationalWorkerWrite>),
}

pub trait RelationalBackend: Send + Sync {
    /// 계획 생성에 쓸 SQL 방언.
    fn dialect(&self) -> Dialect;

    /// 공개 진단에 쓰는 어댑터 이름(`mysql` 등).
    fn adapter(&self) -> &'static str;

    /// `/ready`용 검사. 연결과 배포 marker·구조 지문을 확인하고, 실패하면 공개 오류 코드를 돌려준다.
    fn ready(&self) -> BackendFuture<'_, Result<(), &'static str>>;

    /// 요청 시각. 정책 식의 `now`는 항상 DB가 정한 UTC 시각 하나로 바인딩한다. 형식은 계획 바인딩이 받는 ISO-8601 UTC 문자열이다.
    fn now(&self) -> BackendFuture<'_, Result<String, &'static str>>;

    /// 읽기 계획 하나를 펜스된 읽기 전용 트랜잭션에서 실행하고, 계획 출력 타입에 맞게 정규화한 행 JSON을 돌려준다.
    fn read<'a>(&'a self, plan: &'a Plan, wire: IdWire) -> BackendFuture<'a, Result<Vec<serde_json::Value>, Reject>>;

    /// `/apply`: one write request (`body` is the whole request body with `key` and `request`) in one transaction behind the
    /// deployment fence. The answer is the wire response itself. An adapter without a write path refuses by name.
    fn apply<'a>(&'a self, _facts: &'a Value, _body: &'a Value, _caller: &'a Caller, _wire: IdWire) -> BackendFuture<'a, Value> {
        let adapter = self.adapter();
        Box::pin(async move {
            json!({"ok": false, "code": "WIRE.ADAPTER_UNSUPPORTED", "msg": format!("{adapter} adapter는 /apply를 아직 지원하지 않음")})
        })
    }

    /// `/status`: the stored result of a write key.
    fn status<'a>(&'a self, _body: &'a Value, _caller: &'a Caller, _wire: IdWire) -> BackendFuture<'a, Value> {
        let adapter = self.adapter();
        Box::pin(async move {
            json!({"ok": false, "code": "WIRE.ADAPTER_UNSUPPORTED", "msg": format!("{adapter} adapter는 /status를 아직 지원하지 않음")})
        })
    }

    /// Begin the write session for an explicitly declared worker action. Adapters must keep callback writes,
    /// idempotency records and the final worker result in one server-owned transaction.
    fn begin_worker_write<'a>(
        &'a self,
        _facts: &'a Value,
        _key: &'a str,
        _request: &'a Value,
        _caller: &'a Caller,
        _wire: IdWire,
    ) -> BackendFuture<'a, Result<RelationalWorkerWriteStart, Reject>> {
        let adapter = self.adapter();
        Box::pin(async move {
            Err(Reject { code: "WIRE.ADAPTER_UNSUPPORTED", msg: format!("{adapter} adapter는 worker write action을 아직 지원하지 않음") })
        })
    }
}

#[cfg(test)]
mod worker_access_tests {
    use super::*;

    #[test]
    fn grants_require_a_known_marker_and_matching_kind() {
        for (name, marker) in [
            ("read.Order", json!("read")),
            ("create.Order", json!("create")),
            ("Order.pay", json!("transition")),
            ("redis.public:*", json!({})),
            ("Order.pay", json!({})),
        ] {
            assert!(write_grant_enabled(name, &marker));
        }
        for (name, marker) in [
            ("read.Order", json!("create")),
            ("Order.pay", json!(false)),
            ("Order.pay", json!(null)),
            ("redis.public:*", json!(true)),
            ("Order.pay", json!({"enabled":false})),
            ("broken", json!({})),
        ] {
            assert!(!write_grant_enabled(name, &marker));
        }
    }

    #[test]
    fn read_grant_cannot_select_another_planner_entry() {
        assert!(worker_read_request_matches("Order", &json!({"read":"Order","select":["id"]})));
        for request in [
            json!({"read":"Other"}),
            json!({"read":"Order","aggregate":"Other.total"}),
            json!({"read":"Order","report":"Other"}),
            json!({"read":"Order","window":["top"],"select":["id"]}),
            json!(null),
        ] {
            assert!(!worker_read_request_matches("Order", &request));
        }
    }
}

#[cfg(test)]
mod relational_contract_reexport_tests {
    use super::*;

    #[test]
    fn existing_public_adapter_paths_are_the_execution_types() {
        let caller: aip_execution::relational_contract::Caller = Caller { actor_id: None, now: "now".into() };
        let plan: aip_execution::relational_contract::Plan =
            Plan { sql: "SELECT 1".into(), params: vec![], deadline_ms: 1, output_type: Value::Null, cost: 1, null_is_denied: false, deps: vec![] };
        let error: aip_execution::relational_contract::Reject = Reject { code: "WIRE.BAD_VALUE", msg: "invalid".into() };
        let old_name: BackendFuture<'_, _> = Box::pin(async { caller.actor_id });
        let _same: aip_execution::relational_contract::BackendFuture<'_, _> = old_name;
        assert_eq!(plan.sql, "SELECT 1");
        assert_eq!(error.code, "WIRE.BAD_VALUE");
    }
}
