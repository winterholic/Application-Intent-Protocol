//! Shared relational execution values; read planning, write/worker execution and database adapters consume these types.
//!
//! The contract carries already-produced SQL plan data, caller metadata and rejection values.
//! It does not decide authorization, SQL generation, provider selection or transaction policy.
use serde_json::Value;
use std::{future::Future, pin::Pin};

#[derive(Debug, Clone, PartialEq)]
pub struct Reject {
    pub code: &'static str,
    pub msg: String,
}

impl Reject {
    /// Names the field a refused value belonged to. A caller that sends several values cannot otherwise tell which one failed.
    /// Only the field name (the caller sent it) is added, never the value; a message that already names a field is kept.
    pub fn in_field(mut self, field: &str) -> Reject {
        if !self.msg.starts_with("필드 `") {
            self.msg = format!("필드 `{field}`: {}", self.msg);
        }
        self
    }
}

pub struct Plan {
    pub sql: String,
    pub params: Vec<Option<String>>,
    pub deadline_ms: u64,
    pub output_type: Value,
    pub cost: i64,
    /// 단독 집계에서 NULL 결과는 guard 거부다. 실행기가 ACCESS_DENIED로 바꾼다(R2B-01).
    pub null_is_denied: bool,
    /// 이 읽기가 실제로 읽는 resource. 생성 SQL이 참조하는 테이블에서 뽑는다(정책 하위조회 포함). 캐시 무효화 태그 후보.
    pub deps: Vec<String>,
}

pub struct Caller {
    pub actor_id: Option<i64>,
    pub now: String,
}

pub type BackendFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Poll, Waker};

    #[test]
    fn rejection_preserves_code_and_existing_field_context() {
        let original = Reject { code: "WIRE.BAD_VALUE", msg: "invalid".into() };
        let named = original.in_field("title");
        assert_eq!(named, Reject { code: "WIRE.BAD_VALUE", msg: "필드 `title`: invalid".into() });
        assert_eq!(named.clone().in_field("other"), named);
    }

    #[test]
    fn executable_values_and_borrowed_future_preserve_the_exact_shape() {
        let caller = Caller { actor_id: Some(7), now: "now".into() };
        let plan = Plan {
            sql: "SELECT 1".into(),
            params: vec![None, Some("label".into())],
            deadline_ms: 12,
            output_type: serde_json::json!({"object":{}}),
            cost: 3,
            null_is_denied: true,
            deps: vec!["Collection".into()],
        };
        let mut answer: BackendFuture<'_, _> = Box::pin(async { (caller.actor_id, plan.deadline_ms, plan.cost, plan.null_is_denied) });
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(answer.as_mut().poll(&mut cx), Poll::Ready((Some(7), 12, 3, true)));
        assert_eq!(plan.params, vec![None, Some("label".to_owned())]);
        assert_eq!(plan.deps, vec!["Collection"]);
        assert_eq!(plan.sql, "SELECT 1");
        assert_eq!(plan.output_type, serde_json::json!({"object":{}}));
        assert_eq!(caller.now, "now");
    }
}
