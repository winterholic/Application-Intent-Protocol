//! Authenticated object transfer endpoints. Local object bytes stream through
//! bounded channels to blocking filesystem workers; S3 transfers use short
//! lived URLs and small JSON control requests.

use crate::{auth::Session, cors, durable, infrastructure::ObjectStorage, server::Runtime};
use aip_execution::object_ledger::{
    Error as LedgerError, Kind as LedgerKind, MultipartEffect, ObjectLedger, Outcome, ScanPolicy, ScanTickReport, State as LedgerState,
};
use aip_execution::objects::{
    CompletedPart, Error as ObjectError, LocalStore, MultipartUpload, ObjectKey, S3Store, MAX_S3_OBJECT_BYTES, MAX_S3_PART_BYTES,
};
use serde_json::{json, Value};
use spike_v2_read::id_wire::IdWire;
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
    task::JoinHandle,
};

const IO_TIMEOUT: Duration = Duration::from_secs(30);
const PIPE_DEPTH: usize = 2;
const STREAM_CHUNK: usize = 64 * 1024;
const PRESIGN_SECONDS: u64 = 300;
/// A signed PUT is checked against the store this long after it was issued. The URL only has to be valid when the
/// transfer starts, so a large upload can still be running after it expires; the extra hour covers those.
const PUT_RECONCILE_SECONDS: u64 = PRESIGN_SECONDS + 3600;
/// A missing object at that first check does not prove the transfer is not still running, so the charge is kept for
/// one more look this much later and only then released. An upload that is still running after both looks is not
/// counted, which the bucket's own lifecycle rules have to cover.
const PUT_HOLD_SECONDS: u64 = 24 * 3600;
const DELETE_RECONCILE_SECONDS: u64 = PRESIGN_SECONDS + 60;
/// A multipart upload with no signed part for this long is aborted and its charge released.
const MULTIPART_IDLE_SECONDS: u64 = 24 * 3600;
const RECONCILE_BATCH: i64 = 100;
const RECONCILE_LEASE_SECONDS: u64 = 300;

/// Handles raw object paths and streams request/response bytes without loading
/// the full object into memory. Returns false only for paths owned by another
/// route family.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve<R, W>(
    reader: &mut R,
    writer: &mut W,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    content_length: Option<usize>,
    session: Option<&Session>,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    origin: Option<&str>,
) -> bool
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let head_only = method.eq_ignore_ascii_case("HEAD");
    if path != "/objects/put" && !path.starts_with("/objects/") {
        return false;
    }
    if path == "/objects/sign" || path == "/objects/confirm" || path.starts_with("/objects/multipart/") {
        return false;
    }
    let cors_headers = cors::actual_response_headers(origin);
    let _slot = match rt.object_slots.try_acquire() {
        Ok(permit) => permit,
        Err(_) => return send_json(writer, 503, "WIRE.OBJECT_CAPACITY", "동시 객체 전송 상한에 도달함", &cors_headers, head_only).await,
    };
    let Some(session) = session else {
        return send_json(writer, 401, "WIRE.UNAUTHENTICATED", "검증된 principal 세션이 필요함", &cors_headers, head_only).await;
    };
    if session.remaining_ms() == 0 {
        return send_json(writer, 401, "WIRE.TOKEN_EXPIRED", "세션 만료", &cors_headers, head_only).await;
    }
    let Some(_principal_slot) = rt.principal_slots.uploads.try_acquire(&crate::admission::principal(Some(session))) else {
        return send_json(writer, 503, "WIRE.OBJECT_CAPACITY", "principal별 동시 객체 전송 상한에 도달함", &cors_headers, head_only).await;
    };
    let owner = match validate_owner(rt, facts, wire, session).await {
        Ok(owner) => owner,
        Err(code) => return send_json(writer, status_for(code), code, "principal 또는 배포 상태 확인 실패", &cors_headers, head_only).await,
    };
    let storage = match &rt.infrastructure.objects {
        Some(storage) => storage.clone(),
        None => return send_json(writer, 503, "WIRE.NOT_AVAILABLE", "object storage 설정이 필요함", &cors_headers, head_only).await,
    };
    let store = match storage {
        ObjectStorage::Local(base) => match tokio::task::spawn_blocking(move || base.for_owner(&owner)).await {
            Ok(Ok(store)) => Arc::new(store),
            _ => return send_json(writer, 503, "WIRE.STORAGE_UNAVAILABLE", "object storage 준비 실패", &cors_headers, head_only).await,
        },
        ObjectStorage::S3(_) | ObjectStorage::GcsHmac(_) => {
            return send_json(writer, 405, "WIRE.METHOD_NOT_ALLOWED", "S3 객체는 presigned URL로 전송해야 함", &cors_headers, head_only).await;
        }
    };

    if path == "/objects/put" {
        if method != "POST" {
            return send_json(writer, 405, "WIRE.METHOD_NOT_ALLOWED", "POST만 지원함", &cors_headers, head_only).await;
        }
        let Some(length) = content_length else {
            return send_json(writer, 411, "WIRE.LENGTH_REQUIRED", "content-length가 필요함", &cors_headers, head_only).await;
        };
        let Some(content_type) = header(headers, "content-type").filter(|value| valid_content_type(value)) else {
            return send_json(writer, 400, "WIRE.BAD_REQUEST", "유효한 content-type이 필요함", &cors_headers, head_only).await;
        };
        if length as u64 > store.max_bytes() {
            return send_json(writer, 413, "WIRE.PAYLOAD_TOO_LARGE", "저장소 객체 크기 상한 초과", &cors_headers, head_only).await;
        }
        return receive_object(reader, writer, length, content_type.to_owned(), store, session, rt, facts, wire, &cors_headers).await;
    }

    let Some(key) = path.strip_prefix("/objects/").and_then(|value| ObjectKey::parse(value).ok()) else {
        return send_json(writer, 404, "WIRE.NOT_FOUND", "객체를 찾을 수 없음", &cors_headers, head_only).await;
    };
    match method {
        "GET" | "HEAD" => {
            // HEAD avoids opening object bytes in the filesystem backend.
            if method == "HEAD" {
                let key_for_worker = key.clone();
                let store_for_worker = store.clone();
                let metadata = match tokio::task::spawn_blocking(move || store_for_worker.stat(&key_for_worker)).await {
                    Ok(Ok(Some(metadata))) => metadata,
                    Ok(Ok(None)) => return send_json(writer, 404, "WIRE.NOT_FOUND", "객체를 찾을 수 없음", &cors_headers, head_only).await,
                    _ => return send_json(writer, 503, "WIRE.STORAGE_UNAVAILABLE", "object storage 조회 실패", &cors_headers, head_only).await,
                };
                if let Err(code) = validate_owner(rt, facts, wire, session).await {
                    return send_json(writer, status_for(code), code, "principal 상태 변경", &cors_headers, head_only).await;
                }
                return send_head(writer, metadata.size, &metadata.content_type, &metadata.etag, &cors_headers).await;
            }
            let key_for_worker = key.clone();
            let store_for_worker = store.clone();
            let opened = match tokio::task::spawn_blocking(move || store_for_worker.open(&key_for_worker)).await {
                Ok(Ok(opened)) => opened,
                Ok(Err(ObjectError::NotFound)) => {
                    return send_json(writer, 404, "WIRE.NOT_FOUND", "객체를 찾을 수 없음", &cors_headers, head_only).await
                }
                _ => return send_json(writer, 503, "WIRE.STORAGE_UNAVAILABLE", "object storage 읽기 실패", &cors_headers, head_only).await,
            };
            if let Err(code) = validate_owner(rt, facts, wire, session).await {
                return send_json(writer, status_for(code), code, "principal 상태 변경", &cors_headers, head_only).await;
            }
            return send_object(writer, opened.0, opened.1.size, &opened.1.content_type, &opened.1.etag, rt, facts, wire, session, &cors_headers)
                .await;
        }
        "DELETE" => {
            if let Err(code) = validate_owner(rt, facts, wire, session).await {
                return send_json(writer, status_for(code), code, "principal 상태 변경", &cors_headers, head_only).await;
            }
            let deleted = match tokio::task::spawn_blocking(move || store.delete(&key)).await {
                Ok(Ok(deleted)) => deleted,
                _ => return send_json(writer, 503, "WIRE.STORAGE_UNAVAILABLE", "object storage 삭제 실패", &cors_headers, head_only).await,
            };
            if deleted {
                send_empty(writer, 204, &cors_headers).await
            } else {
                send_json(writer, 404, "WIRE.NOT_FOUND", "객체를 찾을 수 없음", &cors_headers, head_only).await
            }
        }
        _ => send_json(writer, 405, "WIRE.METHOD_NOT_ALLOWED", "GET, HEAD, DELETE만 지원함", &cors_headers, head_only).await,
    }
}

#[allow(clippy::too_many_arguments)]
async fn receive_object<R, W>(
    reader: &mut R,
    writer: &mut W,
    length: usize,
    content_type: String,
    store: Arc<LocalStore>,
    session: &Session,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    cors_headers: &str,
) -> bool
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (tx, mut rx) = mpsc::channel::<io::Result<Vec<u8>>>(PIPE_DEPTH);
    let store_for_worker = store.clone();
    let content_type_for_worker = content_type.clone();
    let worker: JoinHandle<Result<_, ObjectError>> = tokio::task::spawn_blocking(move || {
        let mut upload = store_for_worker.begin_upload(&content_type_for_worker)?;
        let mut received = 0usize;
        while let Some(chunk) = rx.blocking_recv() {
            let bytes = chunk?;
            received = received.checked_add(bytes.len()).ok_or(ObjectError::TooLarge)?;
            upload.write_chunk(&bytes)?;
        }
        if received != length {
            return Err(ObjectError::Protocol("request body length mismatch".into()));
        }
        Ok(upload)
    });
    let mut remaining = length;
    let mut buffer = vec![0u8; STREAM_CHUNK];
    while remaining > 0 {
        let take = remaining.min(buffer.len());
        let read = match tokio::time::timeout(transfer_budget(session.remaining_ms()), reader.read(&mut buffer[..take])).await {
            Ok(Ok(read)) if read > 0 => read,
            _ => {
                // A short body makes the staging worker discard the upload.
                // Do not block sending an error into a full channel.
                drop(tx);
                let _ = worker.await;
                if session.remaining_ms() == 0 {
                    return send_json(writer, 401, "WIRE.TOKEN_EXPIRED", "업로드 중 세션 만료", cors_headers, false).await;
                }
                return send_json(writer, 400, "WIRE.BAD_REQUEST", "요청 본문이 content-length보다 짧음", cors_headers, false).await;
            }
        };
        remaining -= read;
        if session.remaining_ms() == 0
            || !tokio::time::timeout(transfer_budget(session.remaining_ms()), tx.send(Ok(buffer[..read].to_vec())))
                .await
                .is_ok_and(|result| result.is_ok())
        {
            drop(tx);
            let error = match worker.await {
                Ok(Err(error)) => error,
                _ => ObjectError::TooLarge,
            };
            if session.remaining_ms() == 0 {
                return send_json(writer, 401, "WIRE.TOKEN_EXPIRED", "업로드 중 세션 만료", cors_headers, false).await;
            }
            return send_object_error(writer, error, cors_headers).await;
        }
    }
    drop(tx);
    let upload = match worker.await {
        Ok(Ok(upload)) => upload,
        Ok(Err(error)) => return send_object_error(writer, error, cors_headers).await,
        Err(_) => return send_json(writer, 503, "WIRE.STORAGE_UNAVAILABLE", "object storage worker 실패", cors_headers, false).await,
    };
    if session.remaining_ms() == 0 {
        return send_json(writer, 401, "WIRE.TOKEN_EXPIRED", "업로드 중 세션 만료", cors_headers, false).await;
    }
    if let Err(code) = validate_owner(rt, facts, wire, session).await {
        return send_json(writer, status_for(code), code, "업로드 중 principal 상태 변경", cors_headers, false).await;
    }
    match tokio::task::spawn_blocking(move || upload.finish()).await {
        Ok(Ok((key, metadata))) => {
            send_json_value(
                writer,
                201,
                &json!({
                    "ok": true,
                    "id": key.to_string(),
                    "size": metadata.size,
                    "etag": metadata.etag,
                    "contentType": metadata.content_type,
                }),
                cors_headers,
                false,
            )
            .await
        }
        Ok(Err(error)) => send_object_error(writer, error, cors_headers).await,
        Err(_) => send_json(writer, 503, "WIRE.STORAGE_UNAVAILABLE", "object storage 저장 실패", cors_headers, false).await,
    }
}

/// S3 JSON control endpoints. Object bytes never pass through this handler.
pub(crate) async fn control(rt: &Runtime, facts: &Value, wire: IdWire, session: Option<&Session>, body: &Value, path: &str) -> Value {
    let _slot = match rt.object_slots.try_acquire() {
        Ok(permit) => permit,
        Err(_) => return failure("WIRE.OBJECT_CAPACITY"),
    };
    let Some(session) = session else {
        return failure("WIRE.UNAUTHENTICATED");
    };
    if session.remaining_ms() == 0 {
        return failure("WIRE.TOKEN_EXPIRED");
    }
    let Some(_principal_slot) = rt.principal_slots.uploads.try_acquire(&crate::admission::principal(Some(session))) else {
        return failure("WIRE.OBJECT_CAPACITY");
    };
    let owner = match validate_owner(rt, facts, wire, session).await {
        Ok(owner) => owner,
        Err(code) => return failure(code),
    };
    let base = match &rt.infrastructure.objects {
        Some(ObjectStorage::S3(base)) => base.as_ref().clone(),
        Some(ObjectStorage::GcsHmac(base)) => base.s3_compatible_store().clone(),
        _ => return failure("WIRE.NOT_AVAILABLE"),
    };
    let store = match base.for_owner(&owner) {
        Ok(store) => store,
        Err(_) => return failure("WIRE.BAD_REQUEST"),
    };
    let ledger = match ledger_for(rt, &base) {
        Ok(ledger) => ledger,
        Err(code) => return failure(code),
    };
    // Registration follows durable validation, so newly added principals enter the scan map on their first object
    // request while revoked principals cannot add a mapping.
    let (ledger_for_seed, owner_for_seed) = (ledger.clone(), owner.clone());
    let seeded = with_db(rt, move |mut db| async move {
        let result = ledger_for_seed.register_owner(&mut db, &owner_for_seed).await.map(|_| ());
        (db, result)
    })
    .await;
    if let Err(code) = seeded {
        return failure(code);
    }
    let response = match path {
        "/objects/sign" => sign_with_ledger(rt, &ledger, &owner, &store, body).await,
        "/objects/confirm" => confirm_with_ledger(rt, &ledger, &owner, &store, body).await,
        "/objects/multipart/start" => multipart_start_with_ledger(rt, &ledger, &owner, &store, body).await,
        "/objects/multipart/part" => multipart_part_with_ledger(rt, &ledger, &owner, &store, body).await,
        "/objects/multipart/complete" => multipart_complete_with_ledger(rt, &ledger, &owner, &store, body).await,
        "/objects/multipart/abort" => multipart_abort_with_ledger(rt, &ledger, &owner, &store, body).await,
        _ => failure("WIRE.NOT_FOUND"),
    };
    let postflight = if session.remaining_ms() == 0 { Err("WIRE.TOKEN_EXPIRED") } else { validate_owner(rt, facts, wire, session).await };
    if let Err(code) = postflight {
        if path == "/objects/multipart/start" && response["ok"] == true {
            // The start succeeded and is tracked. A failed or ambiguous
            // provider abort must not drop its reservation. Use the same
            // fenced cancellation and second-look policy as an explicit abort.
            let cleanup =
                multipart_abort_with_ledger(rt, &ledger, &owner, &store, &json!({"id":response["id"],"uploadId":response["uploadId"]})).await;
            if cleanup["ok"] != true {
                crate::log_line!("{}", json!({"event":"object_multipart_postflight_cleanup_failed","code":cleanup["code"]}));
            }
        }
        return failure(code);
    }
    response
}

fn ledger_for(rt: &Runtime, base: &S3Store) -> Result<ObjectLedger, &'static str> {
    let deployment = rt.deployment.as_ref().ok_or("WIRE.NOT_AVAILABLE")?;
    let schema = aip_execution::infrastructure_schema(&deployment.schema).map_err(|_| "WIRE.BAD_CONFIGURATION")?;
    let (bytes, objects) = base.owner_quota();
    ObjectLedger::new(schema, bytes, objects).map_err(|_| "WIRE.BAD_CONFIGURATION")
}

async fn connect(rt: &Runtime) -> Result<crate::pool::PooledConnection, &'static str> {
    rt.db_pool.as_ref().ok_or("WIRE.DB_UNAVAILABLE")?.acquire().await.map_err(|_| "WIRE.DB_UNAVAILABLE")
}

/// Ledger errors a caller can cause or recover from keep their own code; the rest are a database problem.
fn ledger_code(error: &LedgerError) -> &'static str {
    match error {
        LedgerError::QuotaExceeded => "WIRE.QUOTA_EXCEEDED",
        LedgerError::NotFound => "WIRE.NOT_FOUND",
        LedgerError::InvalidRequest => "WIRE.BAD_REQUEST",
        LedgerError::InvalidSchema | LedgerError::Database(_) => "WIRE.DB_UNAVAILABLE",
    }
}

/// Runs one ledger step on a pooled connection and hands the connection back reset.
async fn with_db<T, F, Fut>(rt: &Runtime, step: F) -> Result<T, &'static str>
where
    F: FnOnce(crate::pool::PooledConnection) -> Fut,
    Fut: std::future::Future<Output = (crate::pool::PooledConnection, Result<T, LedgerError>)>,
{
    let db = connect(rt).await?;
    let (db, result) = step(db).await;
    let _ = db.release().await;
    result.map_err(|error| ledger_code(&error))
}

async fn sign_with_ledger(rt: &Runtime, ledger: &ObjectLedger, owner: &str, store: &S3Store, body: &Value) -> Value {
    let response = sign(store, body);
    if response["ok"] != true {
        return response;
    }
    let (Some(method), Some(id)) = (response["method"].as_str(), response["id"].as_str()) else { return response };
    // The URL exists only in `response`; it is discarded if the ledger refuses, so a refused PUT leaves nothing usable.
    let step = match method {
        "PUT" => {
            let Some(size) = body["size"].as_u64() else { return failure("WIRE.BAD_REQUEST") };
            let (ledger, owner, id) = (ledger.clone(), owner.to_owned(), id.to_owned());
            with_db(rt, move |mut db| async move {
                let result = ledger.reserve_put(&mut db, &owner, &id, size, PUT_RECONCILE_SECONDS).await;
                (db, result)
            })
            .await
        }
        "DELETE" => {
            let (ledger, owner, id) = (ledger.clone(), owner.to_owned(), id.to_owned());
            with_db(rt, move |mut db| async move {
                let result = ledger.delete_signed(&mut db, &owner, &id, DELETE_RECONCILE_SECONDS).await;
                (db, result)
            })
            .await
        }
        _ => return response,
    };
    match step {
        Ok(()) => response,
        Err(code) => failure(code),
    }
}

async fn confirm_with_ledger(rt: &Runtime, ledger: &ObjectLedger, owner: &str, store: &S3Store, body: &Value) -> Value {
    if !exact(body, &["id"]) {
        return failure("WIRE.BAD_REQUEST");
    }
    let Some(key) = parse_key(body) else { return failure("WIRE.BAD_REQUEST") };
    // The bounded HEAD and its ledger write share the owner fence; an old
    // observation cannot be applied after a concurrent reservation/cleanup.
    let (ledger, owner, id, store, observed_key) = (ledger.clone(), owner.to_owned(), key.to_string(), store.clone(), key.clone());
    let result = with_db(rt, move |mut db| async move {
        let result = ledger.adopt_observed_with(&mut db, &owner, &id, || async { store.head_object(&observed_key).await }).await;
        (db, result)
    })
    .await;
    match result {
        Ok(Ok(Some(bytes))) => json!({"ok":true,"id":key.to_string(),"size":bytes}),
        Ok(Ok(None)) => failure("WIRE.NOT_FOUND"),
        Ok(Err(_)) => failure("WIRE.STORAGE_UNAVAILABLE"),
        Err(code) => failure(code),
    }
}

async fn multipart_start_with_ledger(rt: &Runtime, ledger: &ObjectLedger, owner: &str, store: &S3Store, body: &Value) -> Value {
    if !exact(body, &["contentType"]) {
        return failure("WIRE.BAD_REQUEST");
    }
    let Some(content_type) = body["contentType"].as_str().filter(|value| valid_content_type(value)) else {
        return failure("WIRE.BAD_REQUEST");
    };
    let key = ObjectKey::generate();
    let (ledger_owned, owner_owned, id, provider, content_type) =
        (ledger.clone(), owner.to_owned(), key.to_string(), store.clone(), content_type.to_owned());
    // Retain the receipt outside the DB future: a failed commit must not
    // discard the identity needed to compensate the remote initiation.
    let mut created = None;
    let receipt = &mut created;
    let recorded = with_db(rt, move |mut db| async move {
        let result = ledger_owned
            .start_multipart_with(&mut db, &owner_owned, &id, MULTIPART_IDLE_SECONDS, move || async move {
                let result = provider.create_multipart_for_key(key, &content_type).await;
                *receipt = result.as_ref().ok().cloned();
                result
            })
            .await;
        (db, result)
    })
    .await;
    match recorded {
        Ok(Ok(upload)) => json!({"ok":true,"id":upload.key.to_string(),"uploadId":upload.upload_id}),
        Ok(Err(_)) => failure("WIRE.OBJECT_STORE_ERROR"),
        Err(code) => {
            // Quota rejection never contacted the provider. If initiation
            // succeeded but recording failed, compensate the known receipt.
            if let Some(upload) = created {
                if !matches!(store.abort_multipart(&upload).await, Ok(()) | Err(ObjectError::NotFound)) {
                    crate::log_line!("{}", json!({"event":"object_multipart_start_compensation_failed","code":code}));
                }
            }
            failure(code)
        }
    }
}

async fn multipart_part_with_ledger(rt: &Runtime, ledger: &ObjectLedger, owner: &str, store: &S3Store, body: &Value) -> Value {
    let response = multipart_part(store, body);
    if response["ok"] != true {
        return response;
    }
    let (Some(id), Some(upload_id), Some(number), Some(size)) =
        (body["id"].as_str(), body["uploadId"].as_str(), body["partNumber"].as_u64().and_then(|n| u16::try_from(n).ok()), body["size"].as_u64())
    else {
        return failure("WIRE.BAD_REQUEST");
    };
    let Some(key) = ObjectKey::parse(id).ok() else { return failure("WIRE.BAD_REQUEST") };
    let (ledger, owner, id, upload_id) = (ledger.clone(), owner.to_owned(), key.to_string(), upload_id.to_owned());
    let charged = with_db(rt, move |mut db| async move {
        let result = ledger.reserve_part(&mut db, &owner, &id, &upload_id, number, size, MULTIPART_IDLE_SECONDS).await;
        (db, result)
    })
    .await;
    match charged {
        Ok(()) => response,
        Err(code) => failure(code),
    }
}

async fn multipart_complete_with_ledger(rt: &Runtime, ledger: &ObjectLedger, owner: &str, store: &S3Store, body: &Value) -> Value {
    let Some(upload) = parse_upload(body) else { return failure("WIRE.BAD_REQUEST") };
    let (ledger, owner, id, upload_id, store, body, key) =
        (ledger.clone(), owner.to_owned(), upload.key.to_string(), upload.upload_id, store.clone(), body.clone(), upload.key);
    let result = with_db(rt, move |mut db| async move {
        let result = ledger
            .multipart_effect(&mut db, &owner, &id, &upload_id, true, || async {
                let response = multipart_complete(&store, &body).await;
                // The parts ledger charges signed sizes, not necessarily the
                // bytes the provider completed (older part URLs can still exist).
                // Only a trusted HEAD establishes the actual stored size.
                let outcome = if response["ok"] == true {
                    match store.head_object(&key).await {
                        Ok(Some(bytes)) if i64::try_from(bytes).is_ok() => MultipartEffect::Stored(bytes),
                        _ => MultipartEffect::Missing,
                    }
                } else {
                    MultipartEffect::Keep
                };
                (response, outcome)
            })
            .await;
        (db, result)
    })
    .await;
    match result {
        Ok(response) => response,
        Err(code) => failure(code),
    }
}

async fn multipart_abort_with_ledger(rt: &Runtime, ledger: &ObjectLedger, owner: &str, store: &S3Store, body: &Value) -> Value {
    let Some(upload) = parse_upload(body) else { return failure("WIRE.BAD_REQUEST") };
    let (ledger, owner, id, upload_id, store, body) =
        (ledger.clone(), owner.to_owned(), upload.key.to_string(), upload.upload_id.clone(), store.clone(), body.clone());
    let result = with_db(rt, move |mut db| async move {
        let result = ledger
            .multipart_effect(&mut db, &owner, &id, &upload_id, false, || async {
                let response = multipart_abort(&store, &body).await;
                if response["ok"] == true {
                    return (response, MultipartEffect::Abort);
                }
                if response["code"] != "WIRE.NOT_FOUND" {
                    return (response, MultipartEffect::Keep);
                }
                // A missing upload may have completed: retain the reservation
                // and use the existing second-look reconciliation policy.
                let response = match store.head_object(&upload.key).await {
                    Ok(Some(_)) => failure("WIRE.OBJECT_STORE_ERROR"),
                    Ok(None) => json!({"ok":true,"id":upload.key.to_string()}),
                    Err(_) => failure("WIRE.STORAGE_UNAVAILABLE"),
                };
                (response, MultipartEffect::Missing)
            })
            .await;
        (db, result)
    })
    .await;
    match result {
        Ok(response) => response,
        Err(code) => failure(code),
    }
}

fn sign(store: &S3Store, body: &Value) -> Value {
    let Some(method) = body.get("method").and_then(Value::as_str) else {
        return failure("WIRE.BAD_REQUEST");
    };
    let has_id = body.get("id").is_some();
    let has_type = body.get("contentType").is_some();
    let valid_keys = match method {
        "PUT" => (exact(body, &["method", "contentType", "size"]) && !has_id) || (exact(body, &["method", "id", "contentType", "size"]) && has_id),
        "GET" | "HEAD" | "DELETE" => exact(body, &["method", "id"]) && !has_type,
        _ => false,
    };
    if !valid_keys {
        return failure("WIRE.BAD_REQUEST");
    }
    if method == "PUT" && !body["size"].as_u64().is_some_and(|size| size <= MAX_S3_OBJECT_BYTES) {
        return failure("WIRE.PAYLOAD_TOO_LARGE");
    }
    let key = if has_id {
        // A supplied but malformed id is not a request for a fresh object.
        let Some(key) = parse_key(body) else { return failure("WIRE.BAD_REQUEST") };
        key
    } else {
        ObjectKey::generate()
    };
    let url = match method {
        "PUT" => body["contentType"]
            .as_str()
            .filter(|value| valid_content_type(value))
            .ok_or(ObjectError::InvalidMetadata)
            .and_then(|content_type| store.presign_put_sized(&key, content_type, body["size"].as_u64().unwrap_or(u64::MAX), PRESIGN_SECONDS)),
        "GET" => store.presign_get(&key, PRESIGN_SECONDS),
        "HEAD" => store.presign_head(&key, PRESIGN_SECONDS),
        "DELETE" => store.presign_delete(&key, PRESIGN_SECONDS),
        _ => unreachable!(),
    };
    match url {
        Ok(url) => {
            if method == "PUT" {
                json!({"ok":true,"id":key.to_string(),"method":method,"url":url,"headers":{"content-type":body["contentType"],"content-length":body["size"].as_u64().unwrap().to_string()},"expiresIn":PRESIGN_SECONDS})
            } else {
                json!({"ok":true,"id":key.to_string(),"method":method,"url":url,"expiresIn":PRESIGN_SECONDS})
            }
        }
        Err(_) => failure("WIRE.BAD_REQUEST"),
    }
}

fn multipart_part(store: &S3Store, body: &Value) -> Value {
    if !exact(body, &["id", "uploadId", "partNumber", "size"]) {
        return failure("WIRE.BAD_REQUEST");
    }
    let Some(key) = parse_key(body) else {
        return failure("WIRE.BAD_REQUEST");
    };
    let Some(upload_id) = body["uploadId"].as_str() else {
        return failure("WIRE.BAD_REQUEST");
    };
    let Some(part_number) = body["partNumber"].as_u64().and_then(|n| u16::try_from(n).ok()) else {
        return failure("WIRE.BAD_REQUEST");
    };
    if !body["size"].as_u64().is_some_and(|size| size > 0 && size <= MAX_S3_PART_BYTES) {
        return failure("WIRE.PAYLOAD_TOO_LARGE");
    }
    let size = body["size"].as_u64().unwrap();
    match store.presign_part_sized(&key, upload_id, part_number, size, PRESIGN_SECONDS) {
        Ok(url) => {
            json!({"ok":true,"id":key.to_string(),"partNumber":part_number,"method":"PUT","url":url,"headers":{"content-length":size.to_string()},"expiresIn":PRESIGN_SECONDS})
        }
        Err(_) => failure("WIRE.BAD_REQUEST"),
    }
}

async fn multipart_complete(store: &S3Store, body: &Value) -> Value {
    if !exact(body, &["id", "uploadId", "parts"]) {
        return failure("WIRE.BAD_REQUEST");
    }
    let Some(upload) = parse_upload(body) else {
        return failure("WIRE.BAD_REQUEST");
    };
    let Some(parts) = body["parts"].as_array().filter(|parts| !parts.is_empty() && parts.len() <= 10_000) else {
        return failure("WIRE.BAD_REQUEST");
    };
    let mut completed = Vec::with_capacity(parts.len());
    for part in parts {
        if !exact(part, &["number", "etag"]) {
            return failure("WIRE.BAD_REQUEST");
        }
        let Some(number) = part["number"].as_u64().and_then(|n| u16::try_from(n).ok()) else {
            return failure("WIRE.BAD_REQUEST");
        };
        let Some(etag) = part["etag"].as_str().filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)) else {
            return failure("WIRE.BAD_REQUEST");
        };
        completed.push(CompletedPart { number, etag: etag.to_owned() });
    }
    match store.complete_multipart(&upload, &completed).await {
        Ok(()) => json!({"ok":true,"id":upload.key.to_string(),"completed":true}),
        Err(ObjectError::InvalidMultipart) => failure("WIRE.BAD_REQUEST"),
        Err(_) => failure("WIRE.OBJECT_STORE_ERROR"),
    }
}

async fn multipart_abort(store: &S3Store, body: &Value) -> Value {
    if !exact(body, &["id", "uploadId"]) {
        return failure("WIRE.BAD_REQUEST");
    }
    let Some(upload) = parse_upload(body) else {
        return failure("WIRE.BAD_REQUEST");
    };
    match store.abort_multipart(&upload).await {
        Ok(()) => json!({"ok":true,"id":upload.key.to_string()}),
        Err(ObjectError::InvalidMultipart) => failure("WIRE.BAD_REQUEST"),
        Err(ObjectError::NotFound) => failure("WIRE.NOT_FOUND"),
        Err(_) => failure("WIRE.OBJECT_STORE_ERROR"),
    }
}

/// Settles ledger rows whose timer ran out against what the store holds. Runs on every instance; the lease taken in
/// `claim_due` keeps instances off each other's rows.
pub(crate) async fn reconcile_loop(rt: Arc<Runtime>) {
    loop {
        tokio::time::sleep(rt.infrastructure.object_reconcile_interval).await;
        if let Err(code) = reconcile_once(&rt).await {
            crate::log_line!("{}", json!({"event":"object_reconcile_failed","code":code}));
        }
        if rt.infrastructure.object_scan.is_some() {
            match scan_once(&rt).await {
                Ok(tick) if tick.pages > 0 => crate::log_line!(
                    "{}",
                    json!({"event":"object_scan","pages":tick.pages,"ownersCompleted":tick.owners_completed,"ownersFailed":tick.owners_failed,
                           "adopted":tick.rows.adopted,"unchanged":tick.rows.unchanged,"skippedMultipart":tick.rows.skipped_multipart,
                           "skippedFenced":tick.rows.skipped_fenced,"skippedKeys":tick.skipped_keys})
                ),
                Ok(_) => {}
                Err(code) => crate::log_line!("{}", json!({"event":"object_scan_failed","code":code})),
            }
        }
    }
}

/// One opt-in `ListObjectsV2` pass (see `ObjectScan`). Every instance may run it; the owner lease taken in
/// `claim_scan_targets` keeps them off each other's prefixes, and the page budget caps what one tick can bill.
pub(crate) async fn scan_once(rt: &Runtime) -> Result<ScanTickReport, &'static str> {
    let Some(scan) = rt.infrastructure.object_scan else { return Ok(ScanTickReport::default()) };
    let base = match &rt.infrastructure.objects {
        Some(ObjectStorage::S3(base)) => base.as_ref().clone(),
        Some(ObjectStorage::GcsHmac(base)) => base.s3_compatible_store().clone(),
        _ => return Ok(ScanTickReport::default()),
    };
    let ledger = ledger_for(rt, &base)?;
    seed_active_principal_owners(rt, &ledger).await?;
    let policy = ScanPolicy {
        page_keys: scan.page_keys,
        max_pages: scan.max_pages_per_tick,
        lease_secs: scan.lease.as_secs(),
        rescan_secs: scan.interval.as_secs(),
        resume_secs: rt.infrastructure.object_reconcile_interval.as_secs().max(1),
    };
    with_db(rt, move |mut db| async move {
        let result = ledger
            .scan_tick(&mut db, &policy, |target, token, max_keys| {
                let base = base.clone();
                async move { base.for_owner(&target.owner)?.list_objects_v2(max_keys, token.as_deref()).await }
            })
            .await;
        (db, result)
    })
    .await
}

/// Seeds the persistent owner-prefix map from the deployment's currently active principals once per object-ledger
/// schema. Ledger writes and validated object requests register subsequent principals in-band.
async fn seed_active_principal_owners(rt: &Runtime, ledger: &ObjectLedger) -> Result<(), &'static str> {
    let deployment = rt.deployment.as_ref().ok_or("WIRE.NOT_AVAILABLE")?;
    let deployment_schema = deployment.schema.clone();
    let ledger = ledger.clone();
    with_db(rt, move |mut db| async move {
        let result: Result<(), LedgerError> = async {
            if ledger.owner_seed_completed(&db).await? {
                return Ok(());
            }
            let rows = db
                .query(
                    &format!(
                        "SELECT issuer,subject,actor_id FROM {deployment_schema}.aip_principals WHERE enabled=true ORDER BY issuer,subject,actor_id"
                    ),
                    &[],
                )
                .await
                .map_err(|error| LedgerError::Database(error.to_string()))?;
            let owners: Vec<String> = rows
                .into_iter()
                .map(|row| -> Result<String, LedgerError> {
                    let principal = crate::auth::DurablePrincipal {
                        issuer: row.try_get(0).map_err(|error| LedgerError::Database(error.to_string()))?,
                        subject: row.try_get(1).map_err(|error| LedgerError::Database(error.to_string()))?,
                        actor_id: row.try_get(2).map_err(|error| LedgerError::Database(error.to_string()))?,
                        issued_at: 0,
                        min_iat: 0,
                    };
                    Ok(durable::owner(&principal))
                })
                .collect::<Result<_, _>>()?;
            ledger.seed_owners_once(&mut db, &owners).await?;
            Ok(())
        }
        .await;
        (db, result)
    })
    .await
}

pub(crate) async fn reconcile_once(rt: &Runtime) -> Result<usize, &'static str> {
    let base = match &rt.infrastructure.objects {
        Some(ObjectStorage::S3(base)) => base.as_ref().clone(),
        Some(ObjectStorage::GcsHmac(base)) => base.s3_compatible_store().clone(),
        _ => return Ok(0),
    };
    let ledger = ledger_for(rt, &base)?;
    let claim_ledger = ledger.clone();
    let due = with_db(rt, move |mut db| async move {
        let result = claim_ledger.claim_due(&mut db, RECONCILE_BATCH, RECONCILE_LEASE_SECONDS).await;
        (db, result)
    })
    .await?;
    let mut settled = 0;
    for item in due {
        let Ok(store) = base.for_owner(&item.owner) else { continue };
        let Ok(key) = ObjectKey::parse(&item.object_id) else { continue };
        let ledger = ledger.clone();
        let resolved = with_db(rt, move |mut db| async move {
            let result = ledger
                .reconcile_claim_with(&mut db, &item, || async {
                    // A failed call leaves the reservation leased. All calls
                    // use the S3 client's existing bounded request timeout.
                    match store.head_object(&key).await {
                        Ok(Some(size)) => Some(Outcome::Stored(size)),
                        Ok(None) if item.kind == LedgerKind::Multipart && item.state == LedgerState::Pending => {
                            let upload_id = item.upload_id.clone()?;
                            match store.abort_multipart(&MultipartUpload { key: key.clone(), upload_id }).await {
                                Ok(()) => Some(Outcome::Absent),
                                Err(ObjectError::NotFound) => match store.head_object(&key).await {
                                    Ok(Some(size)) => Some(Outcome::Stored(size)),
                                    Ok(None) => Some(Outcome::NotYetStored { hold_secs: PUT_HOLD_SECONDS }),
                                    Err(_) => None,
                                },
                                Err(_) => None,
                            }
                        }
                        Ok(None) => Some(Outcome::NotYetStored { hold_secs: PUT_HOLD_SECONDS }),
                        Err(_) => None,
                    }
                })
                .await;
            (db, result)
        })
        .await;
        if matches!(resolved, Ok(true)) {
            settled += 1;
        }
    }
    Ok(settled)
}

fn parse_upload(body: &Value) -> Option<MultipartUpload> {
    Some(MultipartUpload { key: ObjectKey::parse(body["id"].as_str()?).ok()?, upload_id: body["uploadId"].as_str()?.to_owned() })
}
fn parse_key(body: &Value) -> Option<ObjectKey> {
    ObjectKey::parse(body["id"].as_str()?).ok()
}
fn exact(body: &Value, keys: &[&str]) -> bool {
    body.as_object().is_some_and(|object| object.len() == keys.len() && keys.iter().all(|key| object.contains_key(*key)))
}
fn valid_content_type(value: &str) -> bool {
    aip_execution::files::valid_media_type(value)
}
fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
}
async fn validate_owner(rt: &Runtime, facts: &Value, wire: IdWire, session: &Session) -> Result<String, &'static str> {
    if session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    let result = crate::budget::timeout(crate::server::DB_PREFLIGHT_TIMEOUT, durable::validate_principal(rt, facts, wire, session))
        .await
        .map_err(|_| "WIRE.DB_UNAVAILABLE")?;
    if session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    result
}
fn status_for(code: &str) -> u16 {
    match code {
        "WIRE.UNAUTHENTICATED" | "WIRE.TOKEN_EXPIRED" => 401,
        "WIRE.NOT_AVAILABLE" | "WIRE.DB_UNAVAILABLE" | "WIRE.DEPLOYMENT_CHANGED" => 503,
        _ => 403,
    }
}
fn failure(code: &str) -> Value {
    json!({"ok":false,"code":code})
}
fn object_error_code(error: &ObjectError) -> &'static str {
    match error {
        ObjectError::TooLarge | ObjectError::QuotaExceeded => "WIRE.PAYLOAD_TOO_LARGE",
        ObjectError::Capacity => "WIRE.OBJECT_CAPACITY",
        ObjectError::InvalidKey | ObjectError::InvalidMetadata | ObjectError::InvalidMultipart => "WIRE.BAD_REQUEST",
        ObjectError::NotFound => "WIRE.NOT_FOUND",
        _ => "WIRE.STORAGE_UNAVAILABLE",
    }
}
async fn send_object_error<W: AsyncWrite + Unpin>(writer: &mut W, error: ObjectError, cors_headers: &str) -> bool {
    let code = object_error_code(&error);
    let status = match code {
        "WIRE.PAYLOAD_TOO_LARGE" => 413,
        "WIRE.OBJECT_CAPACITY" => 503,
        "WIRE.BAD_REQUEST" => 400,
        "WIRE.NOT_FOUND" => 404,
        _ => 503,
    };
    send_json(writer, status, code, "object storage 처리 실패", cors_headers, false).await
}
async fn send_json<W: AsyncWrite + Unpin>(writer: &mut W, status: u16, code: &str, message: &str, cors_headers: &str, head_only: bool) -> bool {
    send_json_value(writer, status, &json!({"ok":false,"code":code,"msg":message}), cors_headers, head_only).await
}
async fn send_json_value<W: AsyncWrite + Unpin>(writer: &mut W, status: u16, value: &Value, cors_headers: &str, head_only: bool) -> bool {
    let body = value.to_string();
    let content_length = body.len();
    let body = if head_only { "" } else { &body };
    let response = format!(
        "HTTP/1.1 {status} {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\ncache-control: private, no-store\r\nx-content-type-options: nosniff\r\n{cors_headers}connection: close\r\n\r\n{body}",
        reason(status),
        content_length
    );
    timed_write(writer, response.as_bytes()).await
}
async fn send_head<W: AsyncWrite + Unpin>(writer: &mut W, size: u64, content_type: &str, etag: &str, cors_headers: &str) -> bool {
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {size}\r\ncontent-type: {content_type}\r\netag: \"{etag}\"\r\ncontent-disposition: attachment\r\ncache-control: private, no-store\r\nx-content-type-options: nosniff\r\n{cors_headers}connection: close\r\n\r\n"
    );
    timed_write(writer, response.as_bytes()).await
}
async fn send_empty<W: AsyncWrite + Unpin>(writer: &mut W, status: u16, cors_headers: &str) -> bool {
    let response = format!(
        "HTTP/1.1 {status} {}\r\ncontent-length: 0\r\ncache-control: private, no-store\r\nx-content-type-options: nosniff\r\n{cors_headers}connection: close\r\n\r\n",
        reason(status)
    );
    timed_write(writer, response.as_bytes()).await
}
#[allow(clippy::too_many_arguments)]
async fn send_object<W: AsyncWrite + Unpin>(
    writer: &mut W,
    file: std::fs::File,
    size: u64,
    content_type: &str,
    etag: &str,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    session: &Session,
    cors_headers: &str,
) -> bool {
    if session.remaining_ms() == 0 {
        return send_json(writer, 401, "WIRE.TOKEN_EXPIRED", "세션 만료", cors_headers, false).await;
    }
    if let Err(code) = validate_owner(rt, facts, wire, session).await {
        return send_json(writer, status_for(code), code, "principal 상태 변경", cors_headers, false).await;
    }
    let response = format!(
        "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ncontent-type: {content_type}\r\netag: \"{etag}\"\r\ncontent-disposition: attachment\r\ncache-control: private, no-store\r\nx-content-type-options: nosniff\r\n{cors_headers}connection: close\r\n\r\n"
    );
    if !session_write(writer, response.as_bytes(), session).await {
        return true;
    }
    let (tx, mut rx) = mpsc::channel::<io::Result<Vec<u8>>>(PIPE_DEPTH);
    let reader = tokio::task::spawn_blocking(move || -> io::Result<()> {
        let mut file = file;
        let mut remaining = size;
        let mut buffer = vec![0u8; STREAM_CHUNK];
        while remaining > 0 {
            let take = remaining.min(buffer.len() as u64) as usize;
            let n = std::io::Read::read(&mut file, &mut buffer[..take])?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "stored object ended early"));
            }
            remaining -= n as u64;
            if tx.blocking_send(Ok(buffer[..n].to_vec())).is_err() {
                return Ok(());
            }
        }
        Ok(())
    });
    let mut next_revalidation = tokio::time::Instant::now() + Duration::from_secs(1);
    loop {
        if session.remaining_ms() == 0 {
            return true;
        }
        let chunk = match tokio::time::timeout(transfer_budget(session.remaining_ms()), rx.recv()).await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(_) => return true,
        };
        if tokio::time::Instant::now() >= next_revalidation || session.remaining_ms() == 0 {
            if session.remaining_ms() == 0 {
                return true;
            }
            if validate_owner(rt, facts, wire, session).await.is_err() {
                return true;
            }
            next_revalidation = tokio::time::Instant::now() + Duration::from_secs(1);
        }
        let bytes = match chunk {
            Ok(bytes) => bytes,
            Err(_) => return true,
        };
        let prefix = format!("{:X}\r\n", bytes.len());
        if !session_write(writer, prefix.as_bytes(), session).await
            || !session_write(writer, &bytes, session).await
            || !session_write(writer, b"\r\n", session).await
        {
            return true;
        }
    }
    if !matches!(reader.await, Ok(Ok(()))) {
        return true;
    }
    if session.remaining_ms() == 0 || validate_owner(rt, facts, wire, session).await.is_err() {
        return true;
    }
    let _ = session_write(writer, b"0\r\n\r\n", session).await;
    true
}

fn transfer_budget(remaining_ms: u64) -> Duration {
    IO_TIMEOUT.min(Duration::from_millis(remaining_ms))
}

async fn session_write<W: AsyncWrite + Unpin>(writer: &mut W, bytes: &[u8], session: &Session) -> bool {
    let budget = transfer_budget(session.remaining_ms());
    if budget.is_zero() {
        return false;
    }
    tokio::time::timeout(budget, writer.write_all(bytes)).await.is_ok_and(|result| result.is_ok())
}

async fn timed_write<W: AsyncWrite + Unpin>(writer: &mut W, bytes: &[u8]) -> bool {
    tokio::time::timeout(IO_TIMEOUT, writer.write_all(bytes)).await.is_ok_and(|result| result.is_ok())
}
fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn head_json_errors_preserve_get_length_without_sending_body() {
        let mut response = Vec::new();
        send_json(&mut response, 404, "WIRE.NOT_FOUND", "missing", "", true).await;
        let split = response.windows(4).position(|bytes| bytes == b"\r\n\r\n").unwrap();
        let headers = std::str::from_utf8(&response[..split]).unwrap();
        let body = &response[split + 4..];
        let expected = json!({"ok":false,"code":"WIRE.NOT_FOUND","msg":"missing"}).to_string().len();
        assert!(headers.lines().any(|line| line.eq_ignore_ascii_case(&format!("content-length: {expected}"))));
        assert!(body.is_empty());
    }

    #[test]
    fn transfer_budget_cannot_outlive_session_or_idle_limit() {
        assert_eq!(transfer_budget(0), Duration::ZERO);
        assert_eq!(transfer_budget(12), Duration::from_millis(12));
        assert_eq!(transfer_budget(60_000), IO_TIMEOUT);
        for invalid in ["text/plain/extra", "text//plain", "text/", "/plain"] {
            assert!(!valid_content_type(invalid));
        }
    }

    #[test]
    fn object_control_put_requires_bounded_signed_size_and_exact_schema() {
        let store = S3Store::new(aip_execution::objects::S3Config::new("https://objects.example.test", "bucket", "us-east-1", "ak", "sk")).unwrap();
        let signed = sign(&store, &json!({"method":"PUT","size":64,"contentType":"image/png"}));
        assert_eq!(signed["ok"], true);
        assert!(signed["url"].as_str().unwrap().contains("X-Amz-SignedHeaders=content-length%3Bcontent-type%3Bhost"));
        assert_eq!(signed["headers"]["content-length"].as_str(), Some("64"));
        for invalid in [json!(null), json!(123), json!({}), json!("not-an-id")] {
            assert_eq!(sign(&store, &json!({"method":"PUT","id":invalid,"size":64,"contentType":"image/png"}))["code"], "WIRE.BAD_REQUEST");
            for method in ["GET", "HEAD", "DELETE"] {
                assert_eq!(sign(&store, &json!({"method":method,"id":invalid}))["code"], "WIRE.BAD_REQUEST");
            }
        }
        assert_eq!(sign(&store, &json!({"method":"PUT","size":u64::MAX,"contentType":"image/png"}))["code"], "WIRE.PAYLOAD_TOO_LARGE");
        assert_eq!(sign(&store, &json!({"method":"PUT","size":64,"contentType":"image/png","path":"/tmp/x"}))["code"], "WIRE.BAD_REQUEST");
        assert!(exact(&json!({"method":"PUT","contentType":"image/png","size":64}), &["method", "contentType", "size"]));
        assert!(valid_content_type("application/octet-stream"));
        assert!(!valid_content_type("text/plain\r\nX-Evil: yes"));
    }

    #[test]
    fn multipart_part_signs_its_declared_length_and_rejects_invalid_fields() {
        let store = S3Store::new(aip_execution::objects::S3Config::new("https://objects.example.test", "bucket", "us-east-1", "ak", "sk")).unwrap();
        let key = ObjectKey::generate().to_string();
        let body = json!({"id":key,"uploadId":"opaque+id","partNumber":2,"size":128});
        let signed = multipart_part(&store, &body);
        assert_eq!(signed["ok"], true);
        assert!(signed["url"].as_str().unwrap().contains("X-Amz-SignedHeaders=content-length%3Bhost"));
        assert_eq!(signed["headers"]["content-length"].as_str(), Some("128"));
        let mut invalid = body.clone();
        invalid["extra"] = json!(true);
        assert_eq!(multipart_part(&store, &invalid)["code"], "WIRE.BAD_REQUEST");
    }
}
