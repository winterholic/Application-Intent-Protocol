//! Explicit historical compatibility binding for the still-supported opt-in
//! FaceReview watch-frame profile. This is not a generic framework event
//! API. Keep its existing wire, authority and application callback behavior
//! intact until a separately approved compatibility retirement can remove it
//! from the formal runtime closure.

use crate::{
    admission, auth, realtime, recheck_tenant, resolve_tenant, run_relational_write_extension, same_write_principal, server,
    socketio::{self, AdmitFuture, EventReply, EventRequest, SocketIoOptions},
};
use serde_json::{json, Value};
use spike_v2_read::id_wire::IdWire;
use std::{future::Future, sync::Arc};

pub(crate) type FrameFuture = std::pin::Pin<Box<dyn Future<Output = Result<Value, &'static str>> + Send + 'static>>;

#[derive(Debug, PartialEq)]
pub(crate) struct WatchFrame {
    pub video_view_log_id: String,
    pub video_id: String,
    pub youtube_running_time: f64,
    pub duration: f64,
    pub frame_data: String,
}

const MAX_ID_LENGTH: usize = 128;
/// About eleven days: far beyond any video, small enough that the number still means something.
const MAX_SECONDS: f64 = 1_000_000.0;

fn bounded_id(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.len() <= MAX_ID_LENGTH && !text.chars().any(char::is_control))
}

fn seconds(value: &Value) -> Option<f64> {
    value.as_f64().filter(|seconds| seconds.is_finite() && (0.0..=MAX_SECONDS).contains(seconds))
}

/// The same required fields as the original `watch_frame`. `user_id` is not one of them: the server takes the user from
/// the authenticated principal, never from the payload. Messages follow the original's wording where it has one.
pub(crate) fn parse_watch_frame(payload: Option<&Value>) -> Result<WatchFrame, String> {
    const MISSING: &str = "Missing required fields";
    let object = payload.and_then(Value::as_object).ok_or_else(|| MISSING.to_owned())?;
    let present = |name: &str| object.get(name).is_some_and(|value| !value.is_null() && value.as_str() != Some(""));
    if !["video_view_log_id", "video_id", "youtube_running_time", "frame_data"].iter().all(|name| present(name)) {
        return Err(MISSING.to_owned());
    }
    let invalid = |name: &str| format!("Invalid field: {name}");
    if !bounded_id(&object["video_view_log_id"]) {
        return Err(invalid("video_view_log_id"));
    }
    if !bounded_id(&object["video_id"]) {
        return Err(invalid("video_id"));
    }
    let youtube_running_time = seconds(&object["youtube_running_time"]).ok_or_else(|| invalid("youtube_running_time"))?;
    let duration = match object.get("duration") {
        None | Some(Value::Null) => 0.0,
        Some(value) => seconds(value).ok_or_else(|| invalid("duration"))?,
    };
    let frame_data = object["frame_data"].as_str().ok_or_else(|| invalid("frame_data"))?.to_owned();
    Ok(WatchFrame {
        video_view_log_id: object["video_view_log_id"].as_str().unwrap_or_default().to_owned(),
        video_id: object["video_id"].as_str().unwrap_or_default().to_owned(),
        youtube_running_time,
        duration,
        frame_data,
    })
}


/// Preserve the legacy event name, validation, unknown-event acknowledgement
/// and terminal policy error envelope outside the neutral transport core.
pub(crate) async fn serve_with_handler<S, A, H>(io: S, options: &SocketIoOptions, authenticate: A, mut handle_frame: H) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    A: FnMut(&str, Option<&str>) -> AdmitFuture,
    H: FnMut(String, String, WatchFrame) -> FrameFuture,
{
    socketio::serve_events(io, options, authenticate, move |token, sid, event: EventRequest| -> socketio::EventFuture {
        if event.name != "watch_frame" {
            return Box::pin(async { EventReply::Acknowledge(json!({"status":"error","code":"WIRE.BAD_REQUEST","message":"Unknown event"})) });
        }
        match parse_watch_frame(event.arguments.first()) {
            Ok(frame) => {
                let result = handle_frame(token, sid, frame);
                Box::pin(async move {
                    match result.await {
                        Ok(body) => EventReply::Acknowledge(body),
                        Err(code) => EventReply::CloseAfterAck { body: json!({"status":"error","code":code}), code },
                    }
                })
            }
            Err(message) => Box::pin(async move { EventReply::Acknowledge(json!({"status":"error","code":"WIRE.BAD_REQUEST","message":message})) }),
        }
    })
    .await
}

/// Existing configured HTTP listener binding. No generic event is publicly
/// activated; the original admission, captured principal, tenant and worker
/// policy are unchanged.
pub(crate) async fn serve<S>(
    io: S,
    options: &SocketIoOptions,
    runtime: Arc<server::Runtime>,
    facts: Arc<Value>,
    wire: IdWire,
    browser_slots: Option<Arc<realtime::BrowserSlots>>,
    session: Option<auth::Session>,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let admit_runtime = runtime.clone();
    let frame_runtime = runtime.clone();
    let frame_facts = facts.clone();
    let admitted = Arc::new(std::sync::Mutex::new(session.map(Arc::new)));
    let connect_admitted = admitted.clone();
    serve_with_handler(
        io,
        options,
        move |token: &str, tenant: Option<&str>| -> socketio::AdmitFuture {
            let (token, tenant, runtime, slots, admitted) =
                (token.to_owned(), tenant.map(str::to_owned), admit_runtime.clone(), browser_slots.clone(), connect_admitted.clone());
            Box::pin(async move {
                let current = realtime::admit_browser_session(&runtime, slots.as_deref(), &token).await?;
                // SEC-02: bind the connection to the tenant it named, after the membership check, once.
                resolve_tenant(&runtime, Some(&current), tenant.as_deref(), tokio::time::Instant::now() + server::DB_PREFLIGHT_TIMEOUT)
                    .await?;
                let mut pinned = admitted.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if pinned.as_ref().is_some_and(|original| !same_write_principal(original, &current)) {
                    return Err("WIRE.UNAUTHENTICATED");
                }
                let remaining = current.remaining_ms();
                if remaining == 0 {
                    return Err("WIRE.TOKEN_EXPIRED");
                }
                *pinned = Some(Arc::new(current));
                Ok(std::time::Duration::from_millis(remaining))
            })
        },
        move |token, sid, frame| -> FrameFuture {
            let (token, sid, runtime, facts) = (token, sid, frame_runtime.clone(), frame_facts.clone());
            let admitted = admitted.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
            Box::pin(async move {
                let admitted = admitted.ok_or("WIRE.UNAUTHENTICATED")?;
                start_watch_session(&runtime, &facts, wire, &token, &sid, frame, &admitted).await
            })
        },
    )
    .await
}

/// What a valid `watch_frame` does before model inference exists (WBS 7.2.6 slices 2 and 4).
///
/// The token is verified again for every frame, the user id comes from that verified session and never from the payload, and the
/// declared write extension `User.startWatching` makes the view log and the Redis session. The extension is idempotent for the
/// same connection and view log id, and a reconnect (new Socket.IO sid) rebuilds only the cache. The frame bytes are not sent
/// anywhere. A server-only frame extension idempotently creates the Mongo session timeline with empty emotion maps when no model
/// scores have been staged. The answer remains `WIRE.NOT_AVAILABLE` because no model runtime is connected.
async fn start_watch_session(
    runtime: &Arc<server::Runtime>,
    facts: &Arc<Value>,
    wire: IdWire,
    token: &str,
    socket_sid: &str,
    frame: WatchFrame,
    admitted: &auth::Session,
) -> Result<Value, &'static str> {
    let busy = |code: &str| Ok(json!({"status":"error","code":code}));
    let Some(provider) = runtime.authenticator.as_ref() else { return Err("WIRE.UNAUTHENTICATED") };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let session = match tokio::time::timeout_at(deadline, provider.verify_session(token)).await {
        Ok(Ok(session)) if session.remaining_ms() > 0 && session.durable.is_some() => session,
        Ok(Ok(_)) | Ok(Err(auth::AuthError::Expired)) => return Err("WIRE.TOKEN_EXPIRED"),
        Ok(Err(auth::AuthError::Unavailable)) | Err(_) => return busy("WIRE.DB_UNAVAILABLE"),
        Ok(Err(_)) => return Err("WIRE.UNAUTHENTICATED"),
    };
    if admitted.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    if !same_write_principal(admitted, &session) {
        return Err("WIRE.UNAUTHENTICATED");
    }
    // SEC-02: every frame re-asks whether the tenant the connection was bound to at CONNECT still has this member.
    recheck_tenant(runtime, deadline).await?;
    let principal = admission::principal(Some(&session));
    if let Some(admission) = runtime.admission.as_ref() {
        match admission.check(&principal, admission::Route::Realtime, deadline).await {
            Ok(admission::Outcome::Allowed) => {}
            Ok(admission::Outcome::Limited { .. }) => return busy("WIRE.RATE_LIMITED"),
            Err(_) => return busy("WIRE.DB_UNAVAILABLE"),
        }
    }
    // Only a relational deployment serves the session write: the PostgreSQL path of this transport has no declared extension for it.
    let Some(backend) = runtime.infrastructure.relational.as_ref() else { return busy("WIRE.ADAPTER_UNSUPPORTED") };
    let Some(user_id) = session.actor_resource_id.clone() else { return Err("WIRE.UNAUTHENTICATED") };
    let Ok(_extension_slot) = runtime.extension_slots.try_acquire() else { return busy("WIRE.WORKER_BUSY") };
    let Some(_principal_slot) = runtime.principal_slots.workers.try_acquire(&principal) else { return busy("WIRE.WORKER_BUSY") };
    if frame.duration.fract() != 0.0 || frame.duration > 1_000_000.0 {
        return Ok(json!({"status":"error","code":"WIRE.BAD_REQUEST","message":"Invalid field: duration"}));
    }
    use base64::Engine as _;
    use sha2::Digest as _;
    let key_material = format!("{socket_sid}:{}", frame.video_view_log_id);
    let key = format!("watch-start:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(key_material.as_bytes())));
    let request = json!({
        "extension": "User.startWatching",
        "input": {"id": frame.video_view_log_id, "video": frame.video_id, "user": user_id, "duration": frame.duration as i64}
    });
    let result = run_relational_write_extension(runtime, backend, facts, wire, Some(&session), token, deadline, &key, &request, None).await;
    if result["ok"] == true {
        let centi = (frame.youtube_running_time * 100.0).round() as i64;
        let timeline_key_material = format!("{socket_sid}:{}:{centi}", frame.video_view_log_id);
        let timeline_key = format!(
            "watch-frame:{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(timeline_key_material.as_bytes()))
        );
        let timeline_request = json!({
            "extension": "User.recordFrame",
            "input": {"id": frame.video_view_log_id, "centi": centi}
        });
        let timeline =
            run_relational_write_extension(runtime, backend, facts, wire, Some(&session), token, deadline, &timeline_key, &timeline_request, None)
                .await;
        if timeline["ok"] != true {
            return match timeline["code"].as_str().unwrap_or("WIRE.EXTENSION_ERROR") {
                "WIRE.TOKEN_EXPIRED" => Err("WIRE.TOKEN_EXPIRED"),
                "WIRE.UNAUTHENTICATED" => Err("WIRE.UNAUTHENTICATED"),
                code => busy(code),
            };
        }
        return Ok(
            json!({"status":"error","code":"WIRE.NOT_AVAILABLE","message":"Session and empty timeline are stored; model inference is not connected"}),
        );
    }
    match result["code"].as_str().unwrap_or("WIRE.EXTENSION_ERROR") {
        "WIRE.TOKEN_EXPIRED" => Err("WIRE.TOKEN_EXPIRED"),
        "WIRE.UNAUTHENTICATED" => Err("WIRE.UNAUTHENTICATED"),
        code => busy(code),
    }
}

