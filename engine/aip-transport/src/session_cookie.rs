//! The server-session cookie credential (`accounts.session.mode = "cookie"`): how an ordinary service request that carries no bearer is
//! authenticated by the opaque session cookie the account provider set at login.
//!
//! The transport only turns the cookie into the bearer string `aips_<64 hex>` that the provider's authenticator verifies like any other
//! credential (database lookup at every request, the same principal resolution and revocation checks as a token). It decides nothing
//! about the session itself.
//!
//! Cross-site request forgery: a browser attaches a cookie to requests the user did not intend, so the cookie is accepted only on a
//! request that also carries `X-AIP-Session: 1`. A page on another origin cannot add that header without a CORS preflight, and the
//! preflight is answered only for the origins in `allowed_origins`; an HTML form, an image or a link cannot set it at all. Without the
//! header the cookie is ignored and the request is the anonymous one it would be without a cookie, so nothing is refused that an
//! attacker could not already do. `SameSite` (default `Lax`) is a second, browser-side layer; this header is the server-side one and
//! does not depend on the browser.

/// The request header that marks a request as deliberately made by the application's own client.
pub const CSRF_HEADER: &str = "x-aip-session";
pub const CSRF_VALUE: &str = "1";

/// The bearer prefix of a session cookie token. No JWT starts with it (a compact JWT starts with `eyJ`) and an API key has `aipk_`.
pub const BEARER_PREFIX: &str = "aips_";

/// Whether the request carries the marker, exactly once.
pub(crate) fn marker_present(headers: &[(String, String)]) -> bool {
    let mut markers = headers.iter().filter(|(name, _)| name == CSRF_HEADER);
    matches!((markers.next(), markers.next()), (Some((_, value)), None) if value == CSRF_VALUE)
}

/// The opaque token of the cookie called `name`: exactly one `Cookie` header, exactly one cookie of that name, 64 lowercase hex
/// characters (what the provider issues). Anything else is no credential.
pub fn cookie_token<'a>(name: &str, cookie_header: &'a str) -> Option<&'a str> {
    let mut found = None;
    for part in cookie_header.split(';').map(str::trim) {
        let Some((key, value)) = part.split_once('=') else { continue };
        if key == name {
            if found.is_some() || value.len() != 64 || !value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return None;
            }
            found = Some(value);
        }
    }
    found
}

/// The bearer value for a request without an `authorization` header, or `None`: no cookie, a malformed or repeated one, or no marker.
pub(crate) fn bearer(name: &str, headers: &[(String, String)]) -> Option<String> {
    if !marker_present(headers) {
        return None;
    }
    let mut cookies = headers.iter().filter(|(key, _)| key == "cookie");
    let (Some((_, cookie)), None) = (cookies.next(), cookies.next()) else { return None };
    cookie_token(name, cookie).map(|token| format!("{BEARER_PREFIX}{token}"))
}

/// The `Access-Control-Request-Headers` of a preflight without the marker header, which a server-session deployment allows in addition to
/// the fixed set. `None` when nothing else was requested (an absent list is allowed).
pub(crate) fn without_marker(requested: Option<&str>) -> Option<String> {
    let kept: Vec<&str> = requested?.split(',').filter(|header| !header.trim().eq_ignore_ascii_case(CSRF_HEADER)).collect();
    (!kept.is_empty()).then(|| kept.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
    }

    #[test]
    fn the_cookie_is_a_credential_only_with_the_marker() {
        let token = "ab".repeat(32);
        let cookie = format!("theme=dark; aip_session={token}");
        assert_eq!(bearer("aip_session", &headers(&[("cookie", &cookie), ("x-aip-session", "1")])), Some(format!("aips_{token}")));
        assert_eq!(bearer("aip_session", &headers(&[("cookie", &cookie)])), None);
        for marker in ["0", "", "true", "1 "] {
            assert_eq!(bearer("aip_session", &headers(&[("cookie", &cookie), ("x-aip-session", marker)])), None, "{marker:?}");
        }
        assert_eq!(bearer("aip_session", &headers(&[("cookie", &cookie), ("x-aip-session", "1"), ("x-aip-session", "1")])), None);
    }

    #[test]
    fn a_preflight_may_ask_for_the_marker_header_and_nothing_else_new() {
        assert_eq!(without_marker(None), None);
        assert_eq!(without_marker(Some("x-aip-session")), None);
        assert_eq!(without_marker(Some("X-AIP-Session, content-type")).as_deref(), Some(" content-type"));
        assert_eq!(without_marker(Some("content-type,x-aip-session,x-evil")).as_deref(), Some("content-type,x-evil"));
        assert_eq!(without_marker(Some("content-type")).as_deref(), Some("content-type"));
    }

    #[test]
    fn only_a_single_well_formed_cookie_of_the_configured_name_counts() {
        let token = "0f".repeat(32);
        let marked = |cookie: &str| headers(&[("cookie", cookie), ("x-aip-session", "1")]);
        assert_eq!(bearer("aip_session", &marked(&format!("aip_session={token}"))), Some(format!("aips_{token}")));
        assert_eq!(bearer("other", &marked(&format!("aip_session={token}"))), None);
        assert_eq!(bearer("aip_session", &marked(&format!("aip_session={token}; aip_session={token}"))), None);
        assert_eq!(bearer("aip_session", &marked("aip_session=short")), None);
        assert_eq!(bearer("aip_session", &marked(&format!("aip_session={}", token.to_uppercase()))), None);
        assert_eq!(bearer("aip_session", &marked(&format!("xaip_session={token}"))), None);
        let twice = headers(&[("cookie", &format!("aip_session={token}")), ("cookie", &format!("aip_session={token}")), ("x-aip-session", "1")]);
        assert_eq!(bearer("aip_session", &twice), None);
    }
}
