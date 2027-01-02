//! 관리형 Mongo/Redis capability 경계 및 호스트 인터페이스 (WBS 7.2.3 Slice13-A).
//!
//! 워커는 DB 연결 DSN이나 운영 자격증명을 직접 받지 않으며, 서버가 확정한 principal과 화이트리스트 정책 아래에서만
//! 데이터베이스/컬렉션/키/명령어에 접근한다. 허용되지 않은 컬렉션, 키 패턴, 쓰기 명령은 즉시 `WIRE.CAPABILITY_DENIED`로 거부된다.

use serde_json::{json, Value};
use spike_v2_read::id_wire::{parse_uuid, EntityId};
use spike_v2_read::plan::Reject;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod legacy_mongo;
mod write;
#[cfg(all(test, target_os = "linux"))]
use legacy_mongo::host_figures;
pub(crate) use legacy_mongo::is_virtual_collection;
pub use legacy_mongo::{
    compress_timeline, write_fields, TimelineAccumulator, TimelineKey, HEALTH_COLLECTION, SERVER_COLLECTION, SESSION_STATS_COLLECTION,
    TIMELINE_COLLECTION, TIMELINE_EMOTIONS, USER_STATS_COLLECTION,
};
#[cfg(test)]
use legacy_mongo::{
    cpu_busy_total, cpu_percent, disk_percent, estimated_watch_seconds, iso_of, memory_figures, parse_iso_millis, py_float, py_round4,
    round_one_decimal,
};
pub use write::{EffectOutcome, SAGA_COLLECTION};

pub type CapabilityFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Identity and exact capability grants derived by the server for this invocation.
#[derive(Clone, Debug, Default)]
pub struct CapabilityPrincipal {
    /// Internal numeric handle of the session actor (`aip_principals.actor_id`).
    pub actor_id: Option<i64>,
    /// Public id of a `User.id: Uuid` actor. Set only by `resolve_actor_uuid` from the server-verified session,
    /// never from the extension input or a caller filter. When present it, not the internal handle, owns private rows.
    pub actor_uuid: Option<EntityId>,
    pub grants: HashSet<String>,
}

/// Turns the session's server-verified public actor id into the Uuid that owns private Mongo rows.
/// `None` means an integer-keyed actor (the public id is absent or is that actor's own decimal id).
/// Any other value that is not the canonical lowercase UUID fails closed instead of falling back to the internal handle.
pub fn resolve_actor_uuid(actor_id: Option<i64>, public_id: Option<&str>) -> Result<Option<EntityId>, Reject> {
    let Some(public_id) = public_id else {
        return Ok(None);
    };
    match parse_uuid(public_id) {
        Ok(uuid) => Ok(Some(uuid)),
        Err(_) if actor_id.is_some_and(|id| id.to_string() == public_id) => Ok(None),
        Err(_) => Err(reject("WIRE.ACCESS_DENIED", "세션 actor 공개 id를 확인할 수 없음")),
    }
}

impl CapabilityPrincipal {
    /// Value the closed profile’s actor field must equal: the canonical UUID string, or the integer handle.
    fn private_user_id(&self) -> Option<Value> {
        // 인증된 actor_id가 없는 principal은 guest다. actor_uuid만으로 소유권을 인정하지 않는다.
        self.actor_id?;
        match self.actor_uuid {
            Some(id @ EntityId::Uuid(_)) => Some(json!(id.to_string())),
            Some(EntityId::Number(_)) => None,
            None => self.actor_id.map(|id| json!(id)),
        }
    }

    pub fn permits(&self, kind: &str, resource: &str) -> bool {
        let exact = format!("{kind}.{resource}");
        self.grants.contains(&exact)
            || (kind == "redis"
                && self.grants.iter().any(|grant| {
                    grant
                        .strip_suffix('*')
                        .is_some_and(|prefix| prefix.starts_with("redis.") && prefix.len() > "redis.".len() && exact.starts_with(prefix))
                }))
    }
}

/// Mongo 접근 capability 경계.
pub trait MongoCapability: Send + Sync {
    fn call<'a>(&'a self, principal: &'a CapabilityPrincipal, collection: &'a str, input: &'a Value) -> CapabilityFuture<'a, Result<Value, Reject>>;

    /// One write command of a write extension (`insert_one`, `update_one`, `find_one_and_update`, `delete_one`). A read-only
    /// capability refuses every write.
    fn write<'a>(
        &'a self,
        _principal: &'a CapabilityPrincipal,
        _collection: &'a str,
        _input: &'a Value,
    ) -> CapabilityFuture<'a, Result<EffectOutcome, Reject>> {
        Box::pin(async { Err(reject("WIRE.CAPABILITY_DENIED", "Mongo 쓰기 capability가 설정되지 않음")) })
    }

    /// Undoes one write from the record `write` returned.
    fn compensate<'a>(&'a self, _collection: &'a str, _record: &'a Value) -> CapabilityFuture<'a, Result<(), Reject>> {
        Box::pin(async { Err(reject("WIRE.CAPABILITY_DENIED", "Mongo 쓰기 capability가 설정되지 않음")) })
    }

    /// Saves the saga log document of an external-write transaction. A capability without a journal accepts and drops it.
    fn journal<'a>(&'a self, _record: &'a Value) -> CapabilityFuture<'a, Result<(), Reject>> {
        Box::pin(async { Ok(()) })
    }
}

/// Redis 접근 capability 경계.
pub trait RedisCapability: Send + Sync {
    fn call<'a>(&'a self, principal: &'a CapabilityPrincipal, key: &'a str, input: &'a Value) -> CapabilityFuture<'a, Result<Value, Reject>>;

    /// One write command of a write extension (`set_ex`, `set_nx_ex`, `del`, `getdel`, `incr_expire`, `expire`, `push_trim_expire`).
    fn write<'a>(
        &'a self,
        _principal: &'a CapabilityPrincipal,
        _key: &'a str,
        _input: &'a Value,
    ) -> CapabilityFuture<'a, Result<EffectOutcome, Reject>> {
        Box::pin(async { Err(reject("WIRE.CAPABILITY_DENIED", "Redis 쓰기 capability가 설정되지 않음")) })
    }

    /// Undoes one write from the record `write` returned.
    fn compensate<'a>(&'a self, _key: &'a str, _record: &'a Value) -> CapabilityFuture<'a, Result<(), Reject>> {
        Box::pin(async { Err(reject("WIRE.CAPABILITY_DENIED", "Redis 쓰기 capability가 설정되지 않음")) })
    }
}

/// 화이트리스트로 제한된 관리형 MongoDB capability.
#[derive(Clone)]
pub struct MemoryMongoCapability {
    pub allowed_collections: HashSet<String>,
    pub allowed_commands: HashSet<String>,
    data: Arc<Mutex<HashMap<String, Vec<Value>>>>,
}

impl MemoryMongoCapability {
    pub fn new(allowed_collections: &[&str], allowed_commands: &[&str]) -> Self {
        Self {
            allowed_collections: allowed_collections.iter().map(|s| (*s).to_string()).collect(),
            allowed_commands: allowed_commands.iter().map(|s| (*s).to_string()).collect(),
            data: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// 테스트 또는 시드 데이터를 컬렉션에 주입한다.
    pub fn seed(&self, collection: &str, docs: Vec<Value>) {
        let mut map = self.data.lock().unwrap();
        map.insert(collection.to_string(), docs);
    }
}

impl MongoCapability for MemoryMongoCapability {
    fn call<'a>(&'a self, principal: &'a CapabilityPrincipal, collection: &'a str, input: &'a Value) -> CapabilityFuture<'a, Result<Value, Reject>> {
        Box::pin(async move {
            if !principal.permits("mongo", collection) {
                return Err(reject("WIRE.ACCESS_NOT_DECLARED", "Mongo capability가 확장에 선언되지 않음"));
            }
            // 1. 컬렉션 화이트리스트 검증
            if !self.allowed_collections.contains(collection) {
                return Err(Reject { code: "WIRE.CAPABILITY_DENIED", msg: format!("비인가 Mongo 컬렉션 접근 거부: `{collection}`") });
            }

            // 2. 명령어 검증 (읽기 전용 제한)
            let command = input["command"].as_str().unwrap_or("find");
            if !self.allowed_commands.contains(command) {
                return Err(Reject { code: "WIRE.CAPABILITY_DENIED", msg: format!("허용되지 않은 Mongo 명령: `{command}`") });
            }

            // 3. 인메모리/저장소 조회 수행
            let map = self.data.lock().unwrap();
            let docs = map.get(collection).cloned().unwrap_or_default();

            let filter = input.get("filter");
            if filter.is_some_and(|f| !f.is_object()) {
                return Err(reject("WIRE.BAD_VALUE", "Mongo filter는 객체여야 함"));
            }
            let private_actor = bound_actor(
                principal,
                legacy_mongo::actor_field(collection),
                filter.and_then(Value::as_object),
                "요청 actor가 인증 principal과 다름",
            )?;
            let filtered: Vec<Value> = if let Some(f) = filter.and_then(Value::as_object) {
                docs.into_iter()
                    .filter(|doc| {
                        private_actor.as_ref().is_none_or(|(field, actor)| doc.get(*field) == Some(actor))
                            && f.iter().all(|(k, v)| {
                                if let Some(in_arr) = v.as_object().and_then(|o| o.get("$in")).and_then(Value::as_array) {
                                    doc.get(k).is_some_and(|val| in_arr.contains(val))
                                } else {
                                    doc.get(k) == Some(v)
                                }
                            })
                    })
                    .collect()
            } else {
                docs.into_iter().filter(|doc| private_actor.as_ref().is_none_or(|(field, actor)| doc.get(*field) == Some(actor))).collect()
            };

            match command {
                "count_documents" => Ok(json!({ "count": filtered.len() })),
                "find_one" => Ok(json!({ "doc": filtered.into_iter().next() })),
                "find" => {
                    let mut res = filtered;
                    if let Some(sort_field) = input.get("sort_by").and_then(Value::as_str) {
                        let desc = input.get("desc").and_then(Value::as_bool).unwrap_or(false);
                        res.sort_by(|a, b| {
                            let cmp = a.get(sort_field).and_then(Value::as_str).cmp(&b.get(sort_field).and_then(Value::as_str));
                            if desc {
                                cmp.reverse()
                            } else {
                                cmp
                            }
                        });
                    }
                    if let Some(skip) = input.get("skip").and_then(Value::as_u64) {
                        if (skip as usize) < res.len() {
                            res = res.split_off(skip as usize);
                        } else {
                            res.clear();
                        }
                    }
                    if let Some(limit) = input.get("limit").and_then(Value::as_u64) {
                        res.truncate(limit as usize);
                    }
                    Ok(json!({ "docs": res }))
                }
                _ => Err(Reject { code: "WIRE.CAPABILITY_DENIED", msg: format!("미구현 Mongo 명령: `{command}`") }),
            }
        })
    }
}

/// 화이트리스트로 제한된 관리형 Redis capability.
#[derive(Clone)]
pub struct MemoryRedisCapability {
    pub allowed_prefixes: Vec<String>,
    pub allowed_commands: HashSet<String>,
    strings: Arc<Mutex<HashMap<String, String>>>,
    hashes: Arc<Mutex<HashMap<String, HashMap<String, String>>>>,
}

impl MemoryRedisCapability {
    pub fn new(allowed_prefixes: &[&str], allowed_commands: &[&str]) -> Self {
        Self {
            allowed_prefixes: allowed_prefixes.iter().map(|s| (*s).to_string()).collect(),
            allowed_commands: allowed_commands.iter().map(|s| (*s).to_string()).collect(),
            strings: Arc::new(Mutex::new(HashMap::new())),
            hashes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// 테스트용 문자열 키 주입
    pub fn set_str(&self, key: &str, val: &str) {
        let mut s = self.strings.lock().unwrap();
        s.insert(key.to_string(), val.to_string());
    }

    /// 테스트용 시드 주입 (set_str 별칭)
    pub fn seed(&self, key: &str, val: &str) {
        self.set_str(key, val);
    }

    /// 테스트용 해시 키 주입
    pub fn set_hash(&self, key: &str, fields: HashMap<String, String>) {
        let mut h = self.hashes.lock().unwrap();
        h.insert(key.to_string(), fields);
    }
}

impl RedisCapability for MemoryRedisCapability {
    fn call<'a>(&'a self, principal: &'a CapabilityPrincipal, key: &'a str, input: &'a Value) -> CapabilityFuture<'a, Result<Value, Reject>> {
        Box::pin(async move {
            if !principal.permits("redis", key) {
                return Err(reject("WIRE.ACCESS_NOT_DECLARED", "Redis key capability가 확장에 선언되지 않음"));
            }
            // 1. 키 패턴/네임스페이스 검증
            if !self.allowed_prefixes.iter().any(|prefix| key.starts_with(prefix)) {
                return Err(Reject { code: "WIRE.CAPABILITY_DENIED", msg: format!("비인가 Redis 키 접근 거부: `{key}`") });
            }

            // 2. 명령어 검증 (읽기 전용 제한)
            let command = input["command"].as_str().unwrap_or("get");
            if !self.allowed_commands.contains(command) {
                return Err(Reject { code: "WIRE.CAPABILITY_DENIED", msg: format!("허용되지 않은 Redis 명령: `{command}`") });
            }

            match command {
                "get" => {
                    let s = self.strings.lock().unwrap();
                    let val = s.get(key).cloned();
                    Ok(json!({ "value": val }))
                }
                "hgetall" => {
                    let h = self.hashes.lock().unwrap();
                    let val = h.get(key).cloned().unwrap_or_default();
                    Ok(json!({ "value": val }))
                }
                "exists" => {
                    let s = self.strings.lock().unwrap();
                    let h = self.hashes.lock().unwrap();
                    let exists = s.contains_key(key) || h.contains_key(key);
                    Ok(json!({ "exists": exists }))
                }
                "mget" => {
                    let Some(keys) = input.get("keys").and_then(Value::as_array) else {
                        return Err(reject("WIRE.BAD_VALUE", "Redis mget keys는 배열이어야 함"));
                    };
                    if keys.is_empty() || keys.len() > 64 {
                        return Err(reject("WIRE.BAD_VALUE", "Redis mget 키 개수 범위 오류"));
                    }
                    let strings = self.strings.lock().unwrap();
                    let mut values = Vec::with_capacity(keys.len());
                    for candidate in keys {
                        let Some(candidate) = candidate.as_str() else {
                            return Err(reject("WIRE.BAD_VALUE", "Redis key는 문자열이어야 함"));
                        };
                        if !principal.permits("redis", candidate) || !self.allowed_prefixes.iter().any(|p| candidate.starts_with(p)) {
                            return Err(reject("WIRE.CAPABILITY_DENIED", "Redis mget에 허용되지 않은 키가 포함됨"));
                        }
                        values.push(strings.get(candidate).cloned().map(Value::String).unwrap_or(Value::Null));
                    }
                    Ok(json!({ "values": values }))
                }
                _ => Err(Reject { code: "WIRE.CAPABILITY_DENIED", msg: format!("미구현 Redis 명령: `{command}`") }),
            }
        })
    }
}

fn reject(code: &'static str, msg: &str) -> Reject {
    Reject { code, msg: msg.to_string() }
}

// An immutable profile supplies field names; the caller cannot choose a
// different actor field. Validation order is controlled by each read/write
// path so existing malformed-value vs actor refusal behavior remains exact.
fn bound_actor(
    principal: &CapabilityPrincipal,
    actor_field: Option<&'static str>,
    input: Option<&serde_json::Map<String, Value>>,
    mismatch: &str,
) -> Result<Option<(&'static str, Value)>, Reject> {
    let Some(field) = actor_field else { return Ok(None) };
    let Some(actor) = principal.private_user_id() else {
        return Err(reject("WIRE.ACCESS_DENIED", "인증 principal이 필요함"));
    };
    if input.and_then(|map| map.get(field)).is_some_and(|value| value != &actor) {
        return Err(reject("WIRE.ACCESS_DENIED", mismatch));
    }
    Ok(Some((field, actor)))
}

struct MongoIndexSpec {
    keys: &'static [(&'static str, i32)],
    unique: bool,
}

/// Real MongoDB read capability. The client's own per-server pool is bounded by `max_pool_size`.
#[derive(Clone)]
pub struct MongoDriverCapability {
    client: mongodb::Client,
    database: String,
    allowed_collections: HashSet<String>,
    allowed_fields: HashSet<String>,
    write_collections: HashSet<String>,
    max_docs: i64,
    max_bytes: usize,
    timeout: Duration,
}

impl MongoDriverCapability {
    pub async fn connect(uri: &str, database: &str, max_pool_size: u32, timeout: Duration) -> Result<Self, Reject> {
        if database.is_empty()
            || database.len() > 63
            || max_pool_size == 0
            || max_pool_size > 64
            || timeout.is_zero()
            || timeout > Duration::from_secs(30)
        {
            return Err(reject("WIRE.BAD_CONFIG", "Mongo capability 설정 범위 오류"));
        }
        let mut options = tokio::time::timeout(timeout, mongodb::options::ClientOptions::parse(uri))
            .await
            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo 설정 조회 timeout"))?
            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo 설정을 읽지 못함"))?;
        options.max_pool_size = Some(max_pool_size);
        options.connect_timeout = Some(timeout);
        options.server_selection_timeout = Some(timeout);
        let client = mongodb::Client::with_options(options).map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo client 초기화 실패"))?;
        tokio::time::timeout(timeout, client.database(database).run_command(mongodb::bson::doc! {"ping": 1}))
            .await
            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo readiness timeout"))?
            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo readiness 실패"))?;
        let allowed_collections = legacy_mongo::READ_COLLECTIONS.iter().map(|name| (*name).to_owned()).collect();
        let allowed_fields = legacy_mongo::READ_FIELDS.iter().map(|name| (*name).to_owned()).collect();
        Ok(Self {
            client,
            database: database.into(),
            allowed_collections,
            allowed_fields,
            write_collections: HashSet::new(),
            max_docs: 100,
            max_bytes: 1_048_576,
            timeout,
        })
    }

    fn validate_filter(&self, collection: &str, filter: &Value, principal: &CapabilityPrincipal) -> Result<mongodb::bson::Document, Reject> {
        let Some(object) = filter.as_object() else {
            return Err(reject("WIRE.BAD_VALUE", "Mongo filter는 객체여야 함"));
        };
        let mut filter_value = filter.clone();
        if let Some((field, actor)) = bound_actor(principal, legacy_mongo::actor_field(collection), Some(object), legacy_mongo::READ_ACTOR_MISMATCH)?
        {
            filter_value[field] = actor;
        }
        fn validate(value: &Value, fields: &HashSet<String>, inside_field: bool) -> Result<(), Reject> {
            let Some(map) = value.as_object() else {
                return Err(reject("WIRE.BAD_VALUE", "Mongo filter 값 형식 오류"));
            };
            for (key, value) in map {
                if key.starts_with('$') {
                    if !inside_field || key != "$in" {
                        return Err(reject("WIRE.BAD_VALUE", "지원하지 않는 Mongo filter operator"));
                    }
                    let Some(items) = value.as_array() else {
                        return Err(reject("WIRE.BAD_VALUE", "$in은 배열이어야 함"));
                    };
                    if items.len() > 100 {
                        return Err(reject("WIRE.BAD_VALUE", "$in 개수 상한 초과"));
                    }
                } else {
                    if !fields.contains(key) {
                        return Err(reject("WIRE.BAD_VALUE", "Mongo filter field가 허용되지 않음"));
                    }
                    if value.is_object() {
                        validate(value, fields, true)?;
                    }
                }
            }
            Ok(())
        }
        validate(&filter_value, &self.allowed_fields, false)?;
        mongodb::bson::serialize_to_document(&filter_value).map_err(|_| reject("WIRE.BAD_VALUE", "Mongo filter 변환 실패"))
    }
}

// A malformed present document is never equivalent to a missing document.
fn mongo_read_document(doc: mongodb::bson::Document, max_bytes: usize) -> Result<(Value, usize), Reject> {
    let value = mongodb::bson::deserialize_from_document::<Value>(doc).map_err(|_| reject("WIRE.BAD_VALUE", "Mongo document serialization 실패"))?;
    let size = serde_json::to_vec(&value).map_err(|_| reject("WIRE.BAD_VALUE", "Mongo serialization 실패"))?.len();
    if size > max_bytes {
        return Err(reject("WIRE.BAD_VALUE", "Mongo result byte limit exceeded"));
    }
    Ok((value, size))
}

impl MongoCapability for MongoDriverCapability {
    fn call<'a>(&'a self, principal: &'a CapabilityPrincipal, collection: &'a str, input: &'a Value) -> CapabilityFuture<'a, Result<Value, Reject>> {
        Box::pin(async move {
            if !principal.permits("mongo", collection) {
                return Err(reject("WIRE.ACCESS_NOT_DECLARED", "Mongo capability가 확장에 선언되지 않음"));
            }
            if let Some(result) = legacy_mongo::dispatch_virtual(self, principal, collection, input).await {
                return result;
            }
            if !self.allowed_collections.contains(collection) {
                return Err(reject("WIRE.CAPABILITY_DENIED", "Mongo collection이 허용되지 않음"));
            }
            let Some(command) = input.get("command").and_then(Value::as_str) else {
                return Err(reject("WIRE.BAD_VALUE", "Mongo command 누락"));
            };
            if !["find", "find_one", "count_documents"].contains(&command) {
                return Err(reject("WIRE.CAPABILITY_DENIED", "Mongo read command가 허용되지 않음"));
            }
            let allowed_input = ["command", "filter", "projection", "limit", "skip", "sort", "sort_by", "desc"];
            if input.as_object().is_none_or(|m| m.keys().any(|k| !allowed_input.contains(&k.as_str()))) {
                return Err(reject("WIRE.BAD_VALUE", "Mongo command input field가 허용되지 않음"));
            }
            if command == "count_documents" && ["projection", "limit", "skip", "sort", "sort_by", "desc"].iter().any(|k| input.get(*k).is_some()) {
                return Err(reject("WIRE.BAD_VALUE", "count_documents는 filter만 받음"));
            }
            if command == "find_one" && ["skip", "sort", "sort_by", "desc"].iter().any(|k| input.get(*k).is_some()) {
                return Err(reject("WIRE.BAD_VALUE", "find_one은 skip/sort를 지원하지 않음"));
            }
            let filter = input.get("filter").unwrap_or(&Value::Null);
            let filter = self.validate_filter(collection, filter, principal)?;
            let limit = match input.get("limit") {
                None => {
                    if command == "find_one" {
                        1
                    } else {
                        100
                    }
                }
                Some(v) if v.as_i64().is_some_and(|n| n > 0 && n <= self.max_docs) => v.as_i64().unwrap(),
                _ => return Err(reject("WIRE.BAD_VALUE", "Mongo limit은 양수 bounded integer여야 함")),
            };
            let projection = input
                .get("projection")
                .map(|v| {
                    let Some(map) = v.as_object() else {
                        return Err(reject("WIRE.BAD_VALUE", "Mongo projection은 객체여야 함"));
                    };
                    let modes: HashSet<bool> = map
                        .iter()
                        .filter(|(key, _)| key.as_str() != "_id")
                        .filter_map(|(_, v)| {
                            if let Some(b) = v.as_bool() {
                                Some(b)
                            } else if v.as_i64() == Some(1) {
                                Some(true)
                            } else if v.as_i64() == Some(0) {
                                Some(false)
                            } else {
                                None
                            }
                        })
                        .collect();
                    if map.len() > self.allowed_fields.len()
                        || map.keys().any(|k| !self.allowed_fields.contains(k))
                        || modes.len() != 1
                        || map.values().any(|v| !v.is_boolean() && ![Some(0), Some(1)].contains(&v.as_i64()))
                    {
                        return Err(reject("WIRE.BAD_VALUE", "Mongo projection이 허용되지 않음"));
                    }
                    mongodb::bson::serialize_to_document(v).map_err(|_| reject("WIRE.BAD_VALUE", "Mongo projection 변환 실패"))
                })
                .transpose()?;
            if input.get("sort").is_some() && (input.get("sort_by").is_some() || input.get("desc").is_some()) {
                return Err(reject("WIRE.BAD_VALUE", "sort와 sort_by 방식은 함께 사용할 수 없음"));
            }
            let skip = match input.get("skip") {
                None => 0,
                Some(v) if v.as_u64().is_some_and(|n| n <= 100_000) => v.as_u64().unwrap(),
                _ => return Err(reject("WIRE.BAD_VALUE", "Mongo skip 범위 오류")),
            };
            let sort = input
                .get("sort")
                .map(|v| {
                    let Some(map) = v.as_object() else {
                        return Err(reject("WIRE.BAD_VALUE", "Mongo sort는 객체여야 함"));
                    };
                    if map.is_empty()
                        || map.len() > 4
                        || map.keys().any(|k| !self.allowed_fields.contains(k))
                        || map.values().any(|v| !matches!(v.as_i64(), Some(-1 | 1)))
                    {
                        return Err(reject("WIRE.BAD_VALUE", "Mongo sort field/direction이 허용되지 않음"));
                    }
                    mongodb::bson::serialize_to_document(v).map_err(|_| reject("WIRE.BAD_VALUE", "Mongo sort 변환 실패"))
                })
                .transpose()?;
            let coll = self.client.database(&self.database).collection::<mongodb::bson::Document>(collection);
            let result = tokio::time::timeout(self.timeout, async {
                match command {
                    "count_documents" => {
                        Ok(json!({"count": coll.count_documents(filter).await.map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo read 실패"))?}))
                    }
                    "find_one" => {
                        let mut action = coll.find_one(filter);
                        if let Some(projection) = projection {
                            action = action.projection(projection);
                        }
                        let doc = action.await.map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo read 실패"))?;
                        let value = doc.map(|d| mongo_read_document(d, self.max_bytes).map(|(value, _)| value)).transpose()?;
                        Ok(json!({"doc": value}))
                    }
                    _ => {
                        let mut action = coll.find(filter).limit(limit).skip(skip);
                        if let Some(projection) = projection {
                            action = action.projection(projection);
                        }
                        if let Some(sort) = sort {
                            action = action.sort(sort);
                        }
                        if let (Some(field), Some(desc)) = (input.get("sort_by"), input.get("desc")) {
                            let Some(field) = field.as_str() else {
                                return Err(reject("WIRE.BAD_VALUE", "sort_by는 문자열이어야 함"));
                            };
                            let Some(desc) = desc.as_bool() else {
                                return Err(reject("WIRE.BAD_VALUE", "desc는 boolean이어야 함"));
                            };
                            if !self.allowed_fields.contains(field) {
                                return Err(reject("WIRE.BAD_VALUE", "sort_by field가 허용되지 않음"));
                            }
                            action = action.sort(mongodb::bson::doc! { field: if desc { -1 } else { 1 } });
                        } else if input.get("sort_by").is_some() || input.get("desc").is_some() {
                            return Err(reject("WIRE.BAD_VALUE", "sort_by와 desc는 함께 지정해야 함"));
                        }
                        let mut cursor = action.await.map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo read 실패"))?;
                        let mut docs = Vec::new();
                        let mut bytes = 0usize;
                        use futures_util::StreamExt;
                        while let Some(doc) = cursor.next().await.transpose().map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo cursor 실패"))?
                        {
                            if docs.len() >= limit as usize {
                                return Err(reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo cursor result count exceeded"));
                            }
                            let (value, size) = mongo_read_document(doc, self.max_bytes.saturating_sub(bytes))?;
                            bytes = bytes.saturating_add(size);
                            docs.push(value);
                        }
                        Ok(json!({"docs": docs}))
                    }
                }
            })
            .await
            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo query timeout"))?;
            result
        })
    }

    fn write<'a>(
        &'a self,
        principal: &'a CapabilityPrincipal,
        collection: &'a str,
        input: &'a Value,
    ) -> CapabilityFuture<'a, Result<EffectOutcome, Reject>> {
        Box::pin(self.write_effect(principal, collection, input))
    }

    fn compensate<'a>(&'a self, collection: &'a str, record: &'a Value) -> CapabilityFuture<'a, Result<(), Reject>> {
        Box::pin(self.compensate_effect(collection, record))
    }

    fn journal<'a>(&'a self, record: &'a Value) -> CapabilityFuture<'a, Result<(), Reject>> {
        Box::pin(self.journal_record(record))
    }
}

/// The only way this build opens a Redis client. TLS is on exactly when the address says `rediss://`.
fn open_redis_client(uri: &str, ca_pem: Option<&[u8]>) -> Result<redis::Client, Reject> {
    use redis::{ConnectionAddr, IntoConnectionInfo};
    let unreadable = |_| reject("WIRE.ADAPTER_UNAVAILABLE", "Redis 설정을 읽지 못함");
    let info = uri.into_connection_info().map_err(unreadable)?;
    match info.addr() {
        ConnectionAddr::TcpTls { insecure: true, .. } => Err(reject("WIRE.BAD_CONFIG", "Redis TLS 인증서 검증을 끌 수 없음(#insecure 불가)")),
        ConnectionAddr::TcpTls { .. } => {
            // rustls needs a process-wide crypto provider; the workspace uses ring everywhere. Already installed is fine.
            let _ = rustls::crypto::ring::default_provider().install_default();
            redis::Client::build_with_tls(info, redis::TlsCertificates { client_tls: None, root_cert: ca_pem.map(<[u8]>::to_vec) })
                .map_err(unreadable)
        }
        _ if ca_pem.is_some() => Err(reject("WIRE.BAD_CONFIG", "Redis tls_ca_file은 rediss:// 주소에서만 쓸 수 있음")),
        _ => redis::Client::open(info).map_err(unreadable),
    }
}

/// Real Redis read-only capability with a reconnecting bounded single connection manager.
#[derive(Clone)]
pub struct RedisDriverCapability {
    manager: redis::aio::ConnectionManager,
    prefixes: Vec<String>,
    timeout: Duration,
    in_flight: Arc<tokio::sync::Semaphore>,
}

impl RedisDriverCapability {
    pub async fn connect(uri: &str, prefixes: Vec<String>, timeout: Duration) -> Result<Self, Reject> {
        Self::connect_with_limit(uri, prefixes, timeout, 32).await
    }
    pub async fn connect_with_limit(uri: &str, prefixes: Vec<String>, timeout: Duration, max_in_flight: u32) -> Result<Self, Reject> {
        Self::connect_with_tls(uri, None, prefixes, timeout, max_in_flight).await
    }
    /// `rediss://` connects over TLS and verifies the server certificate and host name (RT-12). `ca_pem` is the only CA then trusted
    /// (a private CA); without it the platform trust store is used. There is no plaintext fallback and no way to skip verification:
    /// `#insecure` is refused, a CA given for a `redis://` address is refused, and a handshake failure is `ADAPTER_UNAVAILABLE`.
    pub async fn connect_with_tls(
        uri: &str,
        ca_pem: Option<&[u8]>,
        prefixes: Vec<String>,
        timeout: Duration,
        max_in_flight: u32,
    ) -> Result<Self, Reject> {
        if prefixes.is_empty()
            || prefixes.iter().any(String::is_empty)
            || timeout.is_zero()
            || timeout > Duration::from_secs(30)
            || !(1..=256).contains(&max_in_flight)
        {
            return Err(reject("WIRE.BAD_CONFIG", "Redis capability 설정 범위 오류"));
        }
        let client = open_redis_client(uri, ca_pem)?;
        let manager = tokio::time::timeout(timeout, client.get_connection_manager())
            .await
            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Redis readiness timeout"))?
            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Redis readiness 실패"))?;
        let mut probe = manager.clone();
        let _: String = tokio::time::timeout(timeout, redis::cmd("PING").query_async(&mut probe))
            .await
            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Redis PING timeout"))?
            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Redis PING 실패"))?;
        Ok(Self { manager, prefixes, timeout, in_flight: Arc::new(tokio::sync::Semaphore::new(max_in_flight as usize)) })
    }
    fn allowed(&self, key: &str) -> bool {
        self.prefixes.iter().any(|prefix| key.starts_with(prefix))
    }
}

impl RedisCapability for RedisDriverCapability {
    fn call<'a>(&'a self, principal: &'a CapabilityPrincipal, key: &'a str, input: &'a Value) -> CapabilityFuture<'a, Result<Value, Reject>> {
        Box::pin(async move {
            let command = input.get("command").and_then(Value::as_str).ok_or_else(|| reject("WIRE.BAD_VALUE", "Redis command 누락"))?;
            if input.as_object().is_none_or(|m| m.keys().any(|k| !["command", "keys", "start", "stop"].contains(&k.as_str())))
                || (command != "mget" && input.get("keys").is_some())
                || (command != "lrange" && (input.get("start").is_some() || input.get("stop").is_some()))
            {
                return Err(reject("WIRE.BAD_VALUE", "Redis command input field가 허용되지 않음"));
            }
            let keys: Vec<&str> = if command == "mget" {
                let Some(values) = input.get("keys").and_then(Value::as_array) else {
                    return Err(reject("WIRE.BAD_VALUE", "Redis mget keys 형식 오류"));
                };
                if values.is_empty() || values.len() > 64 {
                    return Err(reject("WIRE.BAD_VALUE", "Redis mget key count 범위 오류"));
                }
                values.iter().map(|v| v.as_str().ok_or_else(|| reject("WIRE.BAD_VALUE", "Redis key는 문자열이어야 함"))).collect::<Result<_, _>>()?
            } else {
                vec![key]
            };
            for k in &keys {
                if k.is_empty() || k.len() > 512 {
                    return Err(reject("WIRE.BAD_VALUE", "Redis key length 범위 오류"));
                }
                if !principal.permits("redis", k) {
                    return Err(reject("WIRE.ACCESS_NOT_DECLARED", "Redis key capability가 확장에 선언되지 않음"));
                }
                if !self.allowed(k) {
                    return Err(reject("WIRE.CAPABILITY_DENIED", "Redis key namespace가 허용되지 않음"));
                }
            }
            if !["get", "hgetall", "exists", "mget", "lrange"].contains(&command) {
                return Err(reject("WIRE.CAPABILITY_DENIED", "Redis read command가 허용되지 않음"));
            }
            // Admission and dispatch share one finite read budget.
            let deadline = tokio::time::Instant::now() + self.timeout;
            let _permit = tokio::time::timeout_at(deadline, self.in_flight.clone().acquire_owned())
                .await
                .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Redis capacity timeout"))?
                .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Redis capability가 종료됨"))?;
            if tokio::time::Instant::now() >= deadline {
                return Err(reject("WIRE.ADAPTER_UNAVAILABLE", "Redis capacity timeout"));
            }
            let mut con = self.manager.clone();
            let future = async {
                match command {
                    "get" => {
                        let script = "local n=redis.call('STRLEN',KEYS[1]); if n>1048576 then return redis.error_reply('AIP_RESULT_LIMIT') end; return redis.call('GET',KEYS[1])";
                        let value: Option<String> =
                            redis::cmd("EVAL_RO").arg(script).arg(1).arg(key).query_async(&mut con).await.map_err(redis_failure)?;
                        redis_read_byte_limit(value.iter().map(String::len))?;
                        Ok(json!({"value":value}))
                    }
                    "lrange" => {
                        // Window of at most 1000 elements starting within the first 10000, as the original's metrics list (`lrange 0 -1`).
                        let index = |field: &str, default: i64| match input.get(field) {
                            None => Ok(default),
                            Some(value) => value.as_i64().ok_or_else(|| reject("WIRE.BAD_VALUE", "Redis lrange index는 정수여야 함")),
                        };
                        let start = index("start", 0)?;
                        let stop = index("stop", -1)?;
                        if !(0..=10_000).contains(&start) || !(-1..=10_000).contains(&stop) || (stop >= 0 && stop < start) {
                            return Err(reject("WIRE.BAD_VALUE", "Redis lrange 범위 오류"));
                        }
                        let last = if stop < 0 { start + 999 } else { stop.min(start + 999) };
                        let script = "local r=redis.call('LRANGE',KEYS[1],ARGV[1],ARGV[2]); local n=0; for _,v in ipairs(r) do n=n+#v; if n>1048576 then return redis.error_reply('AIP_RESULT_LIMIT') end end; return r";
                        let values: Vec<String> = redis::cmd("EVAL_RO")
                            .arg(script)
                            .arg(1)
                            .arg(key)
                            .arg(start)
                            .arg(last)
                            .query_async(&mut con)
                            .await
                            .map_err(redis_failure)?;
                        Ok(json!({"values": redis_list_receipt(values, (last - start + 1) as usize)?}))
                    }
                    "exists" => {
                        let value: bool = redis::cmd("EXISTS")
                            .arg(key)
                            .query_async(&mut con)
                            .await
                            .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Redis EXISTS 실패"))?;
                        Ok(json!({"exists":value}))
                    }
                    "hgetall" => {
                        let script = "local c=redis.call('HLEN',KEYS[1]); if c>10000 then return redis.error_reply('AIP_RESULT_LIMIT') end; local ks=redis.call('HKEYS',KEYS[1]); local n=0; local out={}; for _,k in ipairs(ks) do n=n+#k; if n>1048576 then return redis.error_reply('AIP_RESULT_LIMIT') end; local v=redis.call('HGET',KEYS[1],k); n=n+#v; if n>1048576 then return redis.error_reply('AIP_RESULT_LIMIT') end; table.insert(out,k); table.insert(out,v); end; return out";
                        let flat: Vec<String> =
                            redis::cmd("EVAL_RO").arg(script).arg(1).arg(key).query_async(&mut con).await.map_err(redis_failure)?;
                        Ok(json!({"value":redis_hash_receipt(flat)?}))
                    }
                    _ => {
                        let script = "local out={}; local n=0; for i,k in ipairs(KEYS) do local z=redis.call('STRLEN',k); n=n+z; if n>1048576 then return redis.error_reply('AIP_RESULT_LIMIT') end; out[i]=redis.call('GET',k); end; return out";
                        let values: Vec<Option<String>> =
                            redis::cmd("EVAL_RO").arg(script).arg(keys.len()).arg(&keys).query_async(&mut con).await.map_err(redis_failure)?;
                        Ok(json!({"values":redis_mget_receipt(values, keys.len())?}))
                    }
                }
            };
            tokio::time::timeout_at(deadline, future).await.map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Redis command timeout"))?
        })
    }

    fn write<'a>(
        &'a self,
        principal: &'a CapabilityPrincipal,
        key: &'a str,
        input: &'a Value,
    ) -> CapabilityFuture<'a, Result<EffectOutcome, Reject>> {
        Box::pin(self.write_effect(principal, key, input))
    }

    fn compensate<'a>(&'a self, key: &'a str, record: &'a Value) -> CapabilityFuture<'a, Result<(), Reject>> {
        Box::pin(self.compensate_effect(key, record))
    }
}

fn redis_hash_receipt(flat: Vec<String>) -> Result<HashMap<String, String>, Reject> {
    if !flat.len().is_multiple_of(2) || flat.len() > 20_000 {
        return Err(reject("WIRE.ADAPTER_UNAVAILABLE", "Redis HGETALL 응답 형식 오류"));
    }
    redis_read_byte_limit(flat.iter().map(String::len))?;
    let mut value = HashMap::with_capacity(flat.len() / 2);
    let mut fields = flat.into_iter();
    while let (Some(key), Some(item)) = (fields.next(), fields.next()) {
        if value.insert(key, item).is_some() {
            return Err(reject("WIRE.ADAPTER_UNAVAILABLE", "Redis HGETALL 중복 key"));
        }
    }
    Ok(value)
}

fn redis_mget_receipt(values: Vec<Option<String>>, expected: usize) -> Result<Vec<Option<String>>, Reject> {
    if values.len() != expected {
        return Err(reject("WIRE.ADAPTER_UNAVAILABLE", "Redis MGET 응답 개수 오류"));
    }
    redis_read_byte_limit(values.iter().flatten().map(String::len))?;
    Ok(values)
}

fn redis_list_receipt(values: Vec<String>, max_items: usize) -> Result<Vec<String>, Reject> {
    if values.len() > max_items {
        return Err(reject("WIRE.ADAPTER_UNAVAILABLE", "Redis LRANGE 응답 개수 오류"));
    }
    redis_read_byte_limit(values.iter().map(String::len))?;
    Ok(values)
}

fn redis_read_byte_limit(sizes: impl Iterator<Item = usize>) -> Result<(), Reject> {
    if sizes.fold(0usize, usize::saturating_add) > 1_048_576 {
        return Err(reject("WIRE.BAD_VALUE", "Redis result limit exceeded"));
    }
    Ok(())
}

fn redis_failure(error: redis::RedisError) -> Reject {
    if error.to_string().contains("AIP_RESULT_LIMIT") {
        reject("WIRE.BAD_VALUE", "Redis result limit exceeded")
    } else {
        reject("WIRE.ADAPTER_UNAVAILABLE", "Redis read failed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redis_read_receipts_reject_ambiguous_or_incomplete_results() {
        let strings = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect();
        assert!(redis_hash_receipt(strings(&["a"])).is_err());
        assert!(redis_hash_receipt(strings(&["a", "1", "a", "2"])).is_err());
        assert!(redis_hash_receipt(vec!["a".into(); 20_002]).is_err());
        assert_eq!(redis_hash_receipt(strings(&["a", "1", "b", "2"])).unwrap().get("b").map(String::as_str), Some("2"));
        assert!(redis_mget_receipt(vec![None], 2).is_err());
        assert!(redis_mget_receipt(vec![None, None], 1).is_err());
        assert_eq!(redis_mget_receipt(vec![None, Some("value".into())], 2).unwrap(), vec![None, Some("value".into())]);
    }

    #[test]
    fn mongo_read_document_preserves_present_value_and_bounds_json_bytes() {
        let doc = mongodb::bson::doc! {"value": "hello"};
        let (value, size) = mongo_read_document(doc.clone(), 1024).unwrap();
        assert_eq!(value, json!({"value":"hello"}));
        assert_eq!(size, serde_json::to_vec(&value).unwrap().len());
        assert!(mongo_read_document(doc.clone(), size - 1).is_err());
        assert_eq!(mongo_read_document(doc, size).unwrap().0, value);
    }

    #[test]
    fn redis_read_receipts_enforce_list_count_and_byte_budget() {
        assert!(redis_list_receipt(vec!["a".into(), "b".into()], 1).is_err());
        assert_eq!(redis_list_receipt(vec!["a".into()], 2).unwrap(), vec!["a"]);
        assert!(redis_read_byte_limit([1_048_576, 1].into_iter()).is_err());
        assert!(redis_read_byte_limit([usize::MAX, 1].into_iter()).is_err());
        assert!(redis_read_byte_limit([1_048_576].into_iter()).is_ok());
        let oversized = "x".repeat(1_048_577);
        assert!(redis_list_receipt(vec![oversized.clone()], 1).is_err());
        assert!(redis_mget_receipt(vec![Some(oversized.clone())], 1).is_err());
        assert!(redis_hash_receipt(vec!["key".into(), oversized]).is_err());
    }

    // Reference values: a python:3.13 container (Linux, psutil 7.2.2) read /proc and asked psutil in the same instants.
    #[test]
    fn host_figures_equal_psutil_on_a_linux_capture() {
        let before = cpu_busy_total("cpu  2265256 0 5558056 597084404 111996 0 580719 0 0 0\ncpu0 1 2 3\n").unwrap();
        let after = cpu_busy_total("cpu  2265356 0 5558056 597085205 111996 0 580720 0 0 0\n").unwrap();
        assert_eq!(cpu_percent(before, after), 11.2);
        assert_eq!(cpu_percent(after, after), 0.0, "no elapsed time");
        // Guest time sits inside user and is left out of the total: the same counters with 50 guest ticks in both samples.
        assert_eq!(cpu_busy_total("cpu  100 0 100 800 0 0 0 0 50 0").unwrap(), (200.0, 1000.0));
        let meminfo = "MemTotal:       16423016 kB\nMemFree:        11522368 kB\nMemAvailable:   13454768 kB\nBuffers:             152 kB\n";
        assert_eq!(memory_figures(meminfo), Some((18.1, 16038.1)));
        assert_eq!(memory_figures("MemTotal: 10 kB\n"), None, "no MemAvailable (kernels before 3.14)");
        assert_eq!(disk_percent(64225280.0, 58782806.0, 58782806.0, 4096.0), 8.5);
        assert_eq!(disk_percent(0.0, 0.0, 0.0, 4096.0), 0.0);
    }

    // On Linux the real counters answer: every figure is a number in range (the values themselves change every moment).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn host_figures_read_this_linux_machine() {
        let figures = host_figures().await;
        for name in ["cpu_usage", "memory_usage", "disk_usage"] {
            assert!(figures[name].as_f64().is_some_and(|v| (0.0..=100.0).contains(&v)), "{name}: {figures}");
        }
        assert!(figures["memory_total_mb"].as_f64().is_some_and(|v| v > 0.0), "{figures}");
    }

    #[test]
    fn health_averages_round_like_python_round_to_four_places() {
        // Reference values from Python 3.13 round(x, 4); 0.28125 is an exact tie (half to even), 0.12345 is just above its tie.
        for (value, want) in [
            (0.0, 0.0),
            (0.12345, 0.1235),
            (0.123451, 0.1235),
            (0.99995, 1.0),
            (0.00005, 0.0001),
            (1.0, 1.0),
            (0.33333333, 0.3333),
            (0.00015, 0.0001),
            (0.28125, 0.2812),
            (2.00005, 2.0),
        ] {
            assert_eq!(py_round4(value), want, "{value}");
        }
    }

    fn timeline_key(key: &str, sessions: u64, sums: [f64; 5]) -> TimelineKey {
        TimelineKey { key: key.into(), sessions, sums }
    }

    #[test]
    fn the_checkpoint_text_of_a_time_field_is_read_in_every_form_the_service_writes() {
        // 2026-03-01T10:00:00Z = 1772359200 s; a fraction keeps its first three digits.
        for text in ["2026-03-01T10:00:00", "2026-03-01T10:00:00Z", "2026-03-01T10:00:00+00:00", "2026-03-01 10:00:00", "2026-03-01T10:00:00.000000"]
        {
            assert_eq!(parse_iso_millis(text), Some(1_772_359_200_000), "{text}");
        }
        assert_eq!(parse_iso_millis("2026-03-01T10:00:00.4"), Some(1_772_359_200_400));
        assert_eq!(parse_iso_millis("2026-03-01T10:00:00.600000+00:00"), Some(1_772_359_200_600));
        assert_eq!(parse_iso_millis("1970-01-01T00:00:00"), Some(0));
        assert_eq!(parse_iso_millis("2024-02-29T23:59:59.999"), Some(1_709_251_199_999));
        for bad in ["", "2026-03-01", "2026-13-01T00:00:00", "2026-03-01T24:00:00", "2026-03-01T10:00:00+09:00", "x", "2026-03-01T10:00:00.12x"] {
            assert_eq!(parse_iso_millis(bad), None, "{bad}");
        }
        // The round trip with the text the server answers.
        for millis in [0, 1_772_359_200_400, 1_709_251_199_999, 951_782_400_000] {
            assert_eq!(parse_iso_millis(&iso_of(millis)), Some(millis));
        }
    }

    #[test]
    fn watch_seconds_follow_the_originals_estimate_order() {
        let estimate = |doc: mongodb::bson::Document, with_timeline_len: bool| estimated_watch_seconds(&doc, with_timeline_len);
        use mongodb::bson::doc;
        assert_eq!(estimate(doc! {"duration": 100, "completion_rate": 0.5}, false), 50.0);
        assert_eq!(estimate(doc! {"duration": 40.0, "completion_rate": 1.5}, false), 40.0, "completion above 1 counts as 1");
        // Only one of the two usable: fall through to the frame count.
        assert_eq!(estimate(doc! {"duration": 100, "completion_rate": 0.0, "frame_count": 9}, false), 4.5);
        assert_eq!(
            estimate(doc! {"duration": "abc", "completion_rate": 0.5, "frame_count": 21}, false),
            10.5,
            "text that is not a number drops both"
        );
        assert_eq!(estimate(doc! {"timeline_len": 40, "frame_count": 10}, true), 20.0);
        assert_eq!(estimate(doc! {"timeline_len": 40, "frame_count": 10}, false), 5.0, "the first pass never reads timeline_len");
        assert_eq!(estimate(doc! {}, true), 0.0);
        assert_eq!(py_float(Some(&mongodb::bson::Bson::String(" 2.5 ".into()))), Some(2.5));
        assert_eq!(py_float(Some(&mongodb::bson::Bson::String("nan".into()))), None);
        assert_eq!(py_float(Some(&mongodb::bson::Bson::Null)), None);
    }

    #[test]
    fn timeline_buckets_average_each_key_first_then_each_bucket_like_the_original() {
        assert!(compress_timeline(&[], Some(10)).is_none());
        // 10 s video: bucket width is 10 cs. Keys 0 and 5 share bucket 0, key 10 is bucket 1.
        // key "0": two sessions summing neutral 30 -> avg 15; key "5": one session neutral 50; bucket 0 mean = (15 + 50) / 2 = 32.5.
        let keys = [
            timeline_key("0", 2, [30.0, 10.0, 0.0, 0.0, 0.0]),
            timeline_key("5", 1, [50.0, 0.0, 0.0, 0.0, 0.0]),
            timeline_key("10", 1, [7.25, 0.0, 0.0, 0.0, 100.0]),
            timeline_key("not-a-number", 1, [99.0; 5]),
            timeline_key("-5", 1, [99.0; 5]),
        ];
        let timeline = compress_timeline(&keys, Some(10)).unwrap();
        assert_eq!(timeline["neutral"][0], json!({"x": 1, "y": 32.5}));
        assert_eq!(timeline["neutral"].as_array().unwrap().len(), 100);
        assert_eq!(timeline["happy"][0], json!({"x": 1, "y": 2.5}));
        assert_eq!(timeline["neutral"][1], json!({"x": 2, "y": 7.2}), "7.25 rounds half to even like Python");
        assert_eq!(timeline["angry"][1], json!({"x": 2, "y": 100.0}));
        assert_eq!(timeline["sad"][99], json!({"x": 100, "y": 0.0}));
        // A key past the end lands in the last bucket; a missing or zero duration means one second, as `duration or 1`.
        let late = compress_timeline(&[timeline_key("999999", 1, [40.0, 0.0, 0.0, 0.0, 0.0])], None).unwrap();
        assert_eq!(late["neutral"][99], json!({"x": 100, "y": 40.0}));
        let zero = compress_timeline(&[timeline_key("50", 1, [40.0, 0.0, 0.0, 0.0, 0.0])], Some(0)).unwrap();
        assert_eq!(zero["neutral"][50], json!({"x": 51, "y": 40.0}));
    }

    #[test]
    fn one_decimal_rounding_matches_python_round_half_even_on_the_binary_value() {
        // Python: round(0.25, 1) == 0.2, round(0.35, 1) == 0.3 (0.35 is below .35), round(2.675, 2) differs but we only use 1 decimal.
        assert_eq!(round_one_decimal(0.25), 0.2);
        assert_eq!(round_one_decimal(0.35), 0.3);
        assert_eq!(round_one_decimal(0.45), 0.5);
        assert_eq!(round_one_decimal(12.34999), 12.3);
    }

    #[test]
    fn mongo_scope_requires_exact_grant_while_redis_prefix_grants_stay_namespaced() {
        let mongo_wildcard = CapabilityPrincipal { actor_id: Some(1), actor_uuid: None, grants: ["mongo.*".into()].into_iter().collect() };
        assert!(!mongo_wildcard.permits("mongo", "youtube_watching_data"));
        let redis_prefix =
            CapabilityPrincipal { actor_id: Some(1), actor_uuid: None, grants: ["redis.facereview:reco:*".into()].into_iter().collect() };
        assert!(redis_prefix.permits("redis", "facereview:reco:popular"));
        assert!(!redis_prefix.permits("redis", "facereview:session:private"));
    }

    fn mongo_test() -> MemoryMongoCapability {
        MemoryMongoCapability::new(&["video_distribution", "youtube_watching_data"], &["find", "find_one", "count_documents"])
    }
    fn redis_test() -> MemoryRedisCapability {
        MemoryRedisCapability::new(&["facereview:reco:"], &["get", "hgetall", "exists", "mget"])
    }

    fn test_principal() -> CapabilityPrincipal {
        CapabilityPrincipal {
            actor_id: Some(1),
            actor_uuid: None,
            grants: [
                "mongo.youtube_watching_data".to_string(),
                "mongo.video_distribution".to_string(),
                "mongo.admin_secrets".to_string(),
                "redis.facereview:reco:*".to_string(),
                "redis.other_app:secret".to_string(),
            ]
            .into_iter()
            .collect(),
        }
    }

    #[tokio::test]
    async fn mongo_capability_allows_whitelisted_collection_and_read_command() {
        let mongo = mongo_test();
        mongo.seed(
            "video_distribution",
            vec![
                json!({ "video_id": 1, "dominant_emotion": "happy" }),
                json!({ "video_id": 2, "dominant_emotion": "neutral" }),
                json!({ "video_id": 3, "dominant_emotion": "happy" }),
            ],
        );

        // find with filter
        let res = mongo
            .call(
                &test_principal(),
                "video_distribution",
                &json!({
                    "command": "find",
                    "filter": { "dominant_emotion": "happy" }
                }),
            )
            .await
            .unwrap();
        assert_eq!(res["docs"].as_array().unwrap().len(), 2);

        // count_documents
        let count_res = mongo
            .call(
                &test_principal(),
                "video_distribution",
                &json!({
                    "command": "count_documents",
                    "filter": { "dominant_emotion": "neutral" }
                }),
            )
            .await
            .unwrap();
        assert_eq!(count_res["count"], 1);

        // find_one
        let one_res = mongo
            .call(
                &test_principal(),
                "video_distribution",
                &json!({
                    "command": "find_one",
                    "filter": { "video_id": 2 }
                }),
            )
            .await
            .unwrap();
        assert_eq!(one_res["doc"]["video_id"], 2);
    }

    #[tokio::test]
    async fn mongo_capability_rejects_unauthorized_collection_or_write_command() {
        let mongo = mongo_test();

        // 1. 비인가 컬렉션 거부
        let err = mongo.call(&test_principal(), "admin_secrets", &json!({ "command": "find" })).await.unwrap_err();
        assert_eq!(err.code, "WIRE.CAPABILITY_DENIED");
        assert!(err.msg.contains("비인가 Mongo 컬렉션"));

        // 2. 비인가 쓰기 명령 거부
        let err_write = mongo
            .call(
                &test_principal(),
                "video_distribution",
                &json!({
                    "command": "insert",
                    "doc": { "video_id": 99 }
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err_write.code, "WIRE.CAPABILITY_DENIED");
        assert!(err_write.msg.contains("허용되지 않은 Mongo 명령"));

        // 3. 삭제 명령 거부
        let err_del = mongo
            .call(
                &test_principal(),
                "video_distribution",
                &json!({
                    "command": "delete",
                    "filter": { "video_id": 1 }
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err_del.code, "WIRE.CAPABILITY_DENIED");
    }

    #[tokio::test]
    async fn redis_capability_allows_whitelisted_keys_and_read_commands() {
        let redis = redis_test();
        redis.set_str("facereview:reco:pool", "[\"v1\",\"v2\"]");
        let mut cat_fields = HashMap::new();
        cat_fields.insert("Comedy".to_string(), "[\"v1\"]".to_string());
        redis.set_hash("facereview:reco:category", cat_fields);

        // get
        let get_res = redis.call(&test_principal(), "facereview:reco:pool", &json!({ "command": "get" })).await.unwrap();
        assert_eq!(get_res["value"], "[\"v1\",\"v2\"]");

        // hgetall
        let hash_res = redis.call(&test_principal(), "facereview:reco:category", &json!({ "command": "hgetall" })).await.unwrap();
        assert_eq!(hash_res["value"]["Comedy"], "[\"v1\"]");

        // exists
        let exists_res = redis.call(&test_principal(), "facereview:reco:pool", &json!({ "command": "exists" })).await.unwrap();
        assert_eq!(exists_res["exists"], true);
    }

    #[tokio::test]
    async fn redis_capability_rejects_unauthorized_keys_or_write_commands() {
        let redis = redis_test();

        // 1. 비인가 키 네임스페이스 거부
        let err_key = redis.call(&test_principal(), "other_app:secret", &json!({ "command": "get" })).await.unwrap_err();
        assert_eq!(err_key.code, "WIRE.CAPABILITY_DENIED");
        assert!(err_key.msg.contains("비인가 Redis 키 접근 거부"));

        // 2. 비인가 쓰기 명령 거부
        let err_set = redis
            .call(
                &test_principal(),
                "facereview:reco:pool",
                &json!({
                    "command": "set",
                    "value": "injected"
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err_set.code, "WIRE.CAPABILITY_DENIED");
        assert!(err_set.msg.contains("허용되지 않은 Redis 명령"));

        // 3. 비인가 삭제 명령 거부
        let err_del = redis
            .call(
                &test_principal(),
                "facereview:reco:pool",
                &json!({
                    "command": "del"
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err_del.code, "WIRE.CAPABILITY_DENIED");
    }

    #[tokio::test]
    async fn advertised_mget_reads_all_keys_from_the_backend() {
        let redis = redis_test();
        redis.seed("facereview:reco:first", "one");
        redis.seed("facereview:reco:second", "two");
        let result = redis
            .call(
                &test_principal(),
                "facereview:reco:first",
                &json!({
                    "command":"mget", "keys":["facereview:reco:first", "facereview:reco:second"]
                }),
            )
            .await
            .unwrap();
        assert_eq!(result["values"], json!(["one", "two"]));
    }

    #[tokio::test]
    async fn private_watch_data_forces_the_principal_actor_and_rejects_spoofed_filters() {
        let mongo = mongo_test();
        mongo.seed("youtube_watching_data", vec![json!({"user_id": 7, "video_id": 1}), json!({"user_id": 8, "video_id": 2})]);
        let principal =
            CapabilityPrincipal { actor_id: Some(7), actor_uuid: None, grants: ["mongo.youtube_watching_data".to_string()].into_iter().collect() };
        let ok = mongo.call(&principal, "youtube_watching_data", &json!({"command":"find","filter":{}})).await.unwrap();
        assert_eq!(ok["docs"].as_array().unwrap().len(), 1);
        assert_eq!(ok["docs"][0]["video_id"], 1);
        let implicit = mongo.call(&principal, "youtube_watching_data", &json!({"command":"find"})).await.unwrap();
        assert_eq!(implicit, ok);
        let count = mongo.call(&principal, "youtube_watching_data", &json!({"command":"count_documents"})).await.unwrap();
        assert_eq!(count["count"], 1);
        let one = mongo.call(&principal, "youtube_watching_data", &json!({"command":"find_one"})).await.unwrap();
        assert_eq!(one["doc"]["user_id"], 7);
        let forged = mongo.call(&principal, "youtube_watching_data", &json!({"command":"find","filter":{"user_id": 8}})).await.unwrap_err();
        assert_eq!(forged.code, "WIRE.ACCESS_DENIED");
        let guest =
            CapabilityPrincipal { actor_id: None, actor_uuid: None, grants: ["mongo.youtube_watching_data".to_string()].into_iter().collect() };
        assert_eq!(mongo.call(&guest, "youtube_watching_data", &json!({"command":"find","filter":{}})).await.unwrap_err().code, "WIRE.ACCESS_DENIED");
    }

    #[tokio::test]
    async fn uuid_actor_owns_uuid_string_documents_not_the_internal_handle_documents() {
        const ALICE: &str = "0b1f4c7e-52a1-4d3e-9c1a-7f2b8d6e4a10";
        const BOB: &str = "9d3c2b1a-8e7f-4a6b-b5c4-1e0f9a8b7c6d";
        let mongo = mongo_test();
        mongo.seed(
            "youtube_watching_data",
            vec![
                json!({"user_id": ALICE, "video_id": 1}),
                json!({"user_id": BOB, "video_id": 2}),
                json!({"user_id": 7, "video_id": 3}),
                json!({"user_id": "7", "video_id": 4}),
            ],
        );
        let grants: HashSet<String> = ["mongo.youtube_watching_data".to_string()].into_iter().collect();
        let alice = CapabilityPrincipal { actor_id: Some(7), actor_uuid: Some(parse_uuid(ALICE).unwrap()), grants: grants.clone() };
        let ok = mongo.call(&alice, "youtube_watching_data", &json!({"command":"find","filter":{}})).await.unwrap();
        assert_eq!(mongo.call(&alice, "youtube_watching_data", &json!({"command":"find"})).await.unwrap(), ok);
        assert_eq!(ok["docs"].as_array().unwrap().len(), 1);
        assert_eq!(ok["docs"][0]["video_id"], 1);
        for filter in [
            json!({"user_id": BOB}),
            json!({"user_id": 7}),
            json!({"user_id": "7"}),
            json!({"user_id": {"$ne": ALICE}}),
            json!({"user_id": {"$in": [ALICE, BOB]}}),
        ] {
            let rejected = mongo.call(&alice, "youtube_watching_data", &json!({"command":"find","filter":filter})).await.unwrap_err();
            assert_eq!(rejected.code, "WIRE.ACCESS_DENIED");
        }
        // UUID가 아닌 actor_uuid는 숫자 handle로 대체되지 않고 거부된다.
        let not_uuid = CapabilityPrincipal { actor_id: Some(7), actor_uuid: Some(EntityId::Number(7)), grants: grants.clone() };
        assert_eq!(
            mongo.call(&not_uuid, "youtube_watching_data", &json!({"command":"find","filter":{}})).await.unwrap_err().code,
            "WIRE.ACCESS_DENIED"
        );
        // 정수 actor는 기존대로 숫자 문서만 본다.
        let integer = CapabilityPrincipal { actor_id: Some(7), actor_uuid: None, grants };
        let docs = mongo.call(&integer, "youtube_watching_data", &json!({"command":"find","filter":{}})).await.unwrap();
        assert_eq!(docs["docs"].as_array().unwrap().len(), 1);
        assert_eq!(docs["docs"][0]["video_id"], 3);
    }
}

#[cfg(test)]
mod neutral_mongo_policy_tests {
    use super::*;

    #[test]
    fn bound_actor_uses_only_profile_selected_field_and_verified_principal() {
        let principal = CapabilityPrincipal { actor_id: Some(7), ..Default::default() };
        let untrusted = json!({"owner":8,"label":"specimen"});
        let map = untrusted.as_object().unwrap();
        // No owner binding unless the closed profile declares it.
        assert_eq!(bound_actor(&principal, None, Some(map), "mismatch").unwrap(), None);
        let wrong = bound_actor(&principal, Some("owner"), Some(map), "mismatch").unwrap_err();
        assert_eq!((wrong.code, wrong.msg.as_str()), ("WIRE.ACCESS_DENIED", "mismatch"));
        let unrelated = json!({"label":"specimen","other_owner":99});
        assert_eq!(bound_actor(&principal, Some("owner"), unrelated.as_object(), "mismatch").unwrap(), Some(("owner", json!(7))));
        let exact = json!({"owner":7});
        assert_eq!(bound_actor(&principal, Some("owner"), exact.as_object(), "mismatch").unwrap(), Some(("owner", json!(7))));
        assert_eq!(bound_actor(&CapabilityPrincipal::default(), Some("owner"), None, "mismatch").unwrap_err().code, "WIRE.ACCESS_DENIED");
        let public = "4edff7a2-80d5-4ae3-8bf4-1a74569cd6a4";
        let uuid_principal =
            CapabilityPrincipal { actor_id: Some(9), actor_uuid: resolve_actor_uuid(Some(9), Some(public)).unwrap(), ..Default::default() };
        assert_eq!(bound_actor(&uuid_principal, Some("owner"), None, "mismatch").unwrap(), Some(("owner", json!(public))));
    }
}
