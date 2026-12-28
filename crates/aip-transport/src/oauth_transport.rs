//! `/oauth/*` routes (HTTP-06): a signed-in principal links, inspects and unlinks its own account at a configured OAuth
//! provider. Shared by the PostgreSQL and MySQL adapters, which verify the principal and the contract before calling this.
//! The `owner` is the verified principal; nothing in a request can name another one, a provider URL, a client id or a redirect.
use aip_execution::user_oauth::{Error, LinkInfo, UserOAuth};
use serde_json::{json, Value};

type Result<T> = std::result::Result<T, &'static str>;

fn exact(body: &Value, keys: &[&str]) -> bool {
    body.as_object().is_some_and(|object| object.len() == keys.len() && keys.iter().all(|key| object.contains_key(*key)))
}

fn text<'a>(body: &'a Value, key: &str) -> Result<&'a str> {
    body[key].as_str().ok_or("WIRE.BAD_VALUE")
}

fn link_json(link: &LinkInfo) -> Value {
    json!({"provider":link.provider,"scopes":link.scopes,"expiresAt":link.expires_at,"needsReauthorization":link.needs_reauthorization})
}

pub fn wire_code(error: Error) -> &'static str {
    match error {
        Error::UnknownProvider => "WIRE.NOT_EXPOSED",
        Error::InvalidState => "WIRE.OAUTH_STATE_INVALID",
        Error::ProviderRejected | Error::IdTokenInvalid => "WIRE.OAUTH_EXCHANGE_FAILED",
        Error::ProviderUnavailable => "WIRE.OAUTH_PROVIDER_UNAVAILABLE",
        Error::NotLinked | Error::ReauthRequired => "WIRE.USER_AUTHORIZATION_REQUIRED",
        Error::TooManyFlows => "WIRE.QUOTA_EXCEEDED",
        Error::InvalidInput => "WIRE.BAD_VALUE",
        Error::Storage | Error::Crypto => "WIRE.DB_UNAVAILABLE",
    }
}

pub async fn handle(service: Option<&UserOAuth>, owner: &str, path: &str, body: &Value) -> Result<Value> {
    let service = service.ok_or("WIRE.NOT_AVAILABLE")?;
    match path {
        "/oauth/begin" => {
            if !exact(body, &["provider"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let (url, ttl) = service.begin(owner, text(body, "provider")?).await.map_err(wire_code)?;
            Ok(json!({"ok":true,"authorizeUrl":url,"expiresInSeconds":ttl}))
        }
        "/oauth/complete" => {
            if !exact(body, &["state", "code"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let link = service.complete(owner, text(body, "state")?, text(body, "code")?).await.map_err(wire_code)?;
            Ok(json!({"ok":true,"link":link_json(&link)}))
        }
        "/oauth/status" => {
            if !exact(body, &["provider"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let link = service.status(owner, text(body, "provider")?).await.map_err(wire_code)?;
            Ok(json!({"ok":true,"link":link.as_ref().map(link_json)}))
        }
        "/oauth/unlink" => {
            if !exact(body, &["provider"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let (unlinked, revoked) = service.unlink(owner, text(body, "provider")?).await.map_err(wire_code)?;
            Ok(json!({"ok":true,"unlinked":unlinked,"revoked":revoked}))
        }
        _ => Err("WIRE.NOT_FOUND"),
    }
}
