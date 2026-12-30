//! Core execution durable principal and error value contract.
//!
//! Provider token validation, transport diagnostics and database/pool integration remain in their respective adapters.
//! The historically exposed transport types reexport these exact representations and operations.
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq)]
pub enum AuthError {
    Malformed,
    BadSignature,
    Expired,
    Unavailable,
    /// Refused for a reason the authenticator can name (`auth.bad_signature`, `auth.issuer_mismatch`, `auth.principal_unbound`, ...).
    /// The caller still gets the one generic `WIRE.UNAUTHENTICATED` (a reply that told a forger which check failed would help the
    /// forger); the class goes to the request log, and to the response only when `developer_diagnostics` is on.
    Rejected(&'static str),
}

impl AuthError {
    /// The cause class for the request log, when the failure has one.
    pub fn cause(&self) -> Option<&'static str> {
        match self {
            AuthError::Rejected(cause) => Some(cause),
            AuthError::Expired => Some("auth.expired"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurablePrincipal {
    pub issuer: String,
    pub subject: String,
    pub actor_id: i64,
    pub issued_at: i64,
    pub min_iat: i64,
}

impl DurablePrincipal {
    /// Structural checks shared by the session constructor and persisted-grant consumers.
    /// Provider-specific subject and issuer constraints are checked at the provider boundary.
    pub fn valid_shape(&self) -> bool {
        !self.issuer.is_empty()
            && !self.subject.is_empty()
            && self.actor_id > 0
            && self.min_iat >= 0
            && self.issued_at >= self.min_iat
    }

    /// Recheck the binding that was observed when this grant was issued.
    /// A changed revocation floor invalidates the entire grant, not just older tokens.
    pub fn matches_binding(&self, actor_id: i64, enabled: bool, min_iat: i64) -> bool {
        self.valid_shape() && enabled && actor_id == self.actor_id && min_iat == self.min_iat
    }

    /// Some stores use non-binary collations for key lookups. Retain exact
    /// issuer and subject equality when the store returns the identity columns.
    pub fn matches_identity(&self, issuer: &str, subject: &str) -> bool {
        issuer == self.issuer && subject == self.subject
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    fn grant() -> DurablePrincipal {
        DurablePrincipal { issuer: "https://issuer.example".into(), subject: "fixture-subject".into(), actor_id: 7, issued_at: 100, min_iat: 50 }
    }

    #[test]
    fn durable_binding_rechecks_identity_enabled_actor_and_floor() {
        let g = grant();
        assert!(g.matches_identity("https://issuer.example", "fixture-subject"));
        assert!(g.matches_binding(7, true, 50));
        assert!(!g.matches_identity("https://other.example", "fixture-subject"));
        assert!(!g.matches_identity("https://issuer.example", "other-subject"));
        assert!(!g.matches_binding(7, false, 50));
        assert!(!g.matches_binding(8, true, 50));
        assert!(!g.matches_binding(7, true, 51));
        assert!(!g.matches_binding(7, true, 49));
    }

    #[test]
    fn malformed_grants_are_not_valid_bindings() {
        let edits: [fn(&mut DurablePrincipal); 5] = [
            |g| g.issuer.clear(),
            |g| g.subject.clear(),
            |g| g.actor_id = 0,
            |g| g.min_iat = -1,
            |g| g.issued_at = 49,
        ];
        for edit in edits {
            let mut g = grant();
            edit(&mut g);
            assert!(!g.valid_shape());
            assert!(!g.matches_binding(g.actor_id, true, g.min_iat));
        }
    }

    #[test]
    fn durable_grant_wire_shape_and_error_causes_are_stable() {
        let grant = grant();
        let expected = serde_json::json!({
            "issuer":"https://issuer.example","subject":"fixture-subject","actor_id":7,"issued_at":100,"min_iat":50
        });
        assert_eq!(serde_json::to_value(&grant).unwrap(), expected);
        assert_eq!(serde_json::from_value::<DurablePrincipal>(expected).unwrap(), grant);
        assert_eq!(AuthError::Malformed.cause(), None);
        assert_eq!(AuthError::BadSignature.cause(), None);
        assert_eq!(AuthError::Unavailable.cause(), None);
        assert_eq!(AuthError::Expired.cause(), Some("auth.expired"));
        assert_eq!(AuthError::Rejected("auth.principal_revoked").cause(), Some("auth.principal_revoked"));
    }
}
