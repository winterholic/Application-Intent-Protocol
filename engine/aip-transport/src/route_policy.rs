//! AUTH-05 (decision D-2): which kinds of credential may call a route.
//!
//! `auth.route_policies` only narrows. A route no policy names behaves exactly as before; a route a policy names admits a request only
//! when its credential kind is one the policy lists (or, for an unauthenticated request, when the policy says `anonymous: true`). A
//! policy never grants a credential anything the principal's own authorization would not: the session that passes is still the same
//! session, and every read, write and operation goes through its usual rules afterwards.
//!
//! The kind of a credential is a name on the verified [`Session`]: the configured name of the issuer whose token was verified
//! (`default` for `auth.issuer`, an `auth.issuers[].name`), or `accounts_session`, `accounts_cookie` or `api_key` for the built-in
//! accounts' own credentials. Routes are the route classes of [`crate::admission::ROUTE_KEYS`] and actions are spelled as rate policies
//! spell them (`Note`, `Note.close`, `Note.$create`, an extension or an operation name; `/jobs/enqueue` names its operation).
//!
//! The refusal is the one generic `WIRE.UNAUTHENTICATED` of a token that did not verify: which kinds a route accepts, and whether the
//! credential was refused or missing, is not told to the caller. The cause class `auth.credential_not_allowed` goes to the request log.

use crate::auth::Session;
use serde::Deserialize;

/// The credential kinds of the built-in accounts. Issuer names may not take these names.
pub const ACCOUNT_KINDS: [&str; 3] = ["accounts_session", "accounts_cookie", "api_key"];

pub const MAX_POLICIES: usize = 32;
const MAX_NAMES: usize = 64;

/// The cause class the request log records for a refused credential kind.
pub const CAUSE: &str = "auth.credential_not_allowed";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RoutePolicy {
    pub name: String,
    /// Route classes this policy covers (`crate::admission::ROUTE_KEYS`).
    pub routes: Vec<String>,
    /// Empty: the policy covers every request of its routes. Otherwise only requests naming one of these actions.
    #[serde(default)]
    pub actions: Vec<String>,
    /// Allowed credential kinds. Empty: every kind (the policy then only decides `anonymous`).
    #[serde(default)]
    pub credentials: Vec<String>,
    /// Whether a request without a credential passes. Where a policy exists the default is no.
    #[serde(default)]
    pub anonymous: bool,
}

/// A kind name as an operator may write it: the shape of an issuer name.
pub fn valid_kind(name: &str) -> bool {
    !name.is_empty() && name.len() <= 32 && name.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

impl RoutePolicy {
    pub fn validate(&self) -> Result<(), String> {
        let name = &self.name;
        if !valid_kind(name) {
            return Err(format!("route policy `{name}`: name must be 1 to 32 characters of a-z, 0-9, _ and -"));
        }
        if self.routes.is_empty() || self.routes.iter().any(|route| !crate::admission::ROUTE_KEYS.contains(&route.as_str())) {
            return Err(format!("route policy `{name}`: routes must name route classes ({})", crate::admission::ROUTE_KEYS.join(", ")));
        }
        if self.actions.len() > MAX_NAMES || self.actions.iter().any(|a| a.is_empty() || a.len() > 128 || a.chars().any(char::is_control)) {
            return Err(format!("route policy `{name}`: at most {MAX_NAMES} well-formed action names"));
        }
        if self.credentials.len() > MAX_NAMES || self.credentials.iter().any(|kind| !valid_kind(kind)) {
            return Err(format!("route policy `{name}`: credentials must be issuer names or {}", ACCOUNT_KINDS.join(", ")));
        }
        if self.credentials.is_empty() && self.anonymous {
            return Err(format!("route policy `{name}`: anonymous with no credential list allows everyone and narrows nothing"));
        }
        let mut seen = std::collections::BTreeSet::new();
        if !self.credentials.iter().all(|kind| seen.insert(kind.as_str())) {
            return Err(format!("route policy `{name}`: a credential kind is listed twice"));
        }
        Ok(())
    }

    fn covers(&self, route: &str) -> bool {
        self.routes.iter().any(|candidate| candidate == route)
    }

    /// Whether `session` (None: no credential) passes this policy.
    fn admits(&self, session: Option<&Session>) -> bool {
        match session {
            None => self.anonymous,
            Some(session) => {
                self.credentials.is_empty() || session.credential.as_deref().is_some_and(|kind| self.credentials.iter().any(|c| c == kind))
            }
        }
    }
}

pub fn validate_policies(policies: &[RoutePolicy]) -> Result<(), String> {
    if policies.len() > MAX_POLICIES {
        return Err(format!("at most {MAX_POLICIES} route policies"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for policy in policies {
        policy.validate()?;
        if !seen.insert(policy.name.as_str()) {
            return Err(format!("route policy `{}` is declared twice", policy.name));
        }
    }
    Ok(())
}

/// Route stage: every policy of `route` that names no action. Decided before the body is read.
pub fn allows_route(policies: &[RoutePolicy], session: Option<&Session>, route: &str) -> bool {
    policies.iter().filter(|policy| policy.actions.is_empty() && policy.covers(route)).all(|policy| policy.admits(session))
}

/// Whether any policy of `route` names actions, so the request body has to be read to decide.
pub fn wants_actions(policies: &[RoutePolicy], route: &str) -> bool {
    policies.iter().any(|policy| !policy.actions.is_empty() && policy.covers(route))
}

/// Action stage: every policy of `route` naming an action the request performs. A bundle performs all of its steps, so one step a
/// policy covers is enough for the policy to apply to the whole bundle.
pub fn allows_actions(policies: &[RoutePolicy], session: Option<&Session>, route: &str, actions: &[String]) -> bool {
    policies
        .iter()
        .filter(|policy| !policy.actions.is_empty() && policy.covers(route) && policy.actions.iter().any(|named| actions.contains(named)))
        .all(|policy| policy.admits(session))
}

/// The action names a request performs for this purpose: those of `crate::request_actions` and the operation a `/jobs/enqueue` queues.
pub(crate) fn actions_of(path: &str, body: &serde_json::Value) -> Vec<String> {
    let mut actions = crate::request_actions(path, body);
    if path == "/jobs/enqueue" {
        actions.extend(body["operation"].as_str().map(str::to_owned));
    }
    actions
}

/// The reply body: the one generic unauthenticated refusal. Under `developer_diagnostics` (a development setting) it also names the cause,
/// as for a token that did not verify.
pub(crate) fn refusal(trace: &mut crate::trace::Trace, developer: bool) -> String {
    trace.set_cause(CAUSE);
    let mut body = serde_json::json!({ "ok": false, "code": "WIRE.UNAUTHENTICATED", "msg": "토큰 검증 실패" });
    if developer {
        body["cause"] = serde_json::json!(CAUSE);
        if let Some(detail) = crate::auth::explain_cause(CAUSE) {
            body["detail"] = serde_json::json!(detail);
        }
    }
    body.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn policy(value: serde_json::Value) -> RoutePolicy {
        serde_json::from_value(value).expect("parses")
    }

    fn session(kind: Option<&str>) -> Session {
        let mut session = Session::new(1, i64::MAX / 2).unwrap();
        session.credential = kind.map(str::to_owned);
        session
    }

    #[test]
    fn a_route_no_policy_names_is_unchanged_and_a_named_route_is_narrowed() {
        let policies = [policy(json!({"name": "admin", "routes": ["operation"], "credentials": ["staff"]}))];
        let (blank, partner, staff) = (session(None), session(Some("partner")), session(Some("staff")));
        for candidate in [None, Some(&blank), Some(&partner)] {
            assert!(allows_route(&policies, candidate, "read"), "an unnamed route is never narrowed");
        }
        assert!(allows_route(&policies, Some(&staff), "operation"));
        assert!(!allows_route(&policies, Some(&partner), "operation"));
        assert!(!allows_route(&policies, None, "operation"), "anonymous is refused where a policy exists unless it says otherwise");
        assert!(!allows_route(&policies, Some(&blank), "operation"), "a session with no credential kind fails closed");
    }

    #[test]
    fn anonymous_is_its_own_switch_and_an_empty_credential_list_means_any_kind() {
        let open = [policy(json!({"name": "a", "routes": ["read"], "credentials": ["staff"], "anonymous": true}))];
        let (staff, partner, blank, any) = (session(Some("staff")), session(Some("partner")), session(None), session(Some("anything")));
        assert!(allows_route(&open, None, "read") && allows_route(&open, Some(&staff), "read"));
        assert!(!allows_route(&open, Some(&partner), "read"));
        let signed_in = [policy(json!({"name": "a", "routes": ["read"]}))];
        assert!(allows_route(&signed_in, Some(&any), "read") && allows_route(&signed_in, Some(&blank), "read"));
        assert!(!allows_route(&signed_in, None, "read"));
    }

    #[test]
    fn policies_combine_by_and_and_action_policies_apply_only_to_their_actions() {
        let policies = [
            policy(json!({"name": "a", "routes": ["write"], "credentials": ["staff", "api_key"]})),
            policy(json!({"name": "b", "routes": ["write"], "actions": ["Note.close"], "credentials": ["api_key"]})),
        ];
        let staff = session(Some("staff"));
        let key = session(Some("api_key"));
        assert!(allows_route(&policies, Some(&staff), "write") && allows_route(&policies, Some(&key), "write"));
        assert!(wants_actions(&policies, "write") && !wants_actions(&policies, "read"));
        let close = vec!["Note.close".to_owned()];
        let other = vec!["Note.$create".to_owned()];
        assert!(!allows_actions(&policies, Some(&staff), "write", &close), "both the route policy and the action policy must allow");
        assert!(allows_actions(&policies, Some(&key), "write", &close));
        assert!(allows_actions(&policies, Some(&staff), "write", &other), "an action no policy names is left to the route policy");
        assert!(!allows_actions(&policies, Some(&staff), "write", &[other[0].clone(), close[0].clone()]), "one covered step covers the bundle");
    }

    #[test]
    fn shape_is_validated() {
        let bad = |value: serde_json::Value| policy(value).validate().is_err();
        assert!(!bad(json!({"name": "ok", "routes": ["read"], "credentials": ["default", "accounts_cookie"]})));
        assert!(bad(json!({"name": "Bad Name", "routes": ["read"]})));
        assert!(bad(json!({"name": "a", "routes": []})));
        assert!(bad(json!({"name": "a", "routes": ["nope"]})));
        assert!(bad(json!({"name": "a", "routes": ["read"], "credentials": ["Not A Kind"]})));
        assert!(bad(json!({"name": "a", "routes": ["read"], "credentials": ["x", "x"]})));
        assert!(bad(json!({"name": "a", "routes": ["read"], "anonymous": true})), "anonymous for everyone narrows nothing");
        assert!(serde_json::from_value::<RoutePolicy>(json!({"name": "a", "routes": ["read"], "extra": 1})).is_err(), "unknown keys are refused");
        let twice = [policy(json!({"name": "a", "routes": ["read"]})), policy(json!({"name": "a", "routes": ["write"]}))];
        assert!(validate_policies(&twice).is_err());
    }

    #[test]
    fn a_recheck_that_finds_another_credential_kind_is_not_the_same_principal() {
        let grant = crate::auth::DurablePrincipal { issuer: "i".into(), subject: "s".into(), actor_id: 7, issued_at: 10, min_iat: 0 };
        let mut original = Session::new_durable(grant.clone(), i64::MAX / 2).unwrap();
        original.credential = Some("staff".into());
        let mut current = Session::new_durable(grant, i64::MAX / 2).unwrap();
        current.credential = Some("staff".into());
        assert!(crate::same_write_principal(&original, &current));
        current.credential = Some("api_key".into());
        assert!(!crate::same_write_principal(&original, &current), "the policy decided for the first kind");
        current.credential = None;
        assert!(!crate::same_write_principal(&original, &current));
    }

    #[test]
    fn jobs_enqueue_names_its_operation() {
        assert_eq!(actions_of("/jobs/enqueue", &json!({"operation": "gate"})), vec!["gate".to_owned()]);
        assert_eq!(actions_of("/operation", &json!({"operation": "gate"})), vec!["gate".to_owned()]);
        assert_eq!(actions_of("/read", &json!({"query": {"read": "Note"}})), vec!["Note".to_owned()]);
    }
}
