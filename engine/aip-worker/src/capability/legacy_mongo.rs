//! Closed historical Mongo compatibility profile. Existing configured
//! capability names, actor ownership, read/write schemas, indexes and
//! virtual reducers are retained here; none is a new generic declaration
//! surface or caller-selectable policy. The bounded driver remains separate.
use super::*;

pub(super) const READ_COLLECTIONS: &[&str] = &["video_distribution", "youtube_watching_data", "video_timeline_emotion_count"];
pub(super) const READ_ACTOR_MISMATCH: &str = "다른 user_id filter는 허용하지 않음";
pub(super) const READ_FIELDS: &[&str] =
    &["_id", "video_id", "user_id", "dominant_emotion", "created_at", "emotion_score_timeline", "emotion_percentages", "total_frames"];

pub(super) fn actor_field(collection: &str) -> Option<&'static str> {
    (collection == "youtube_watching_data").then_some("user_id")
}

/// Top-level fields each writable collection accepts (the historical closed compatibility profile).
pub fn write_fields(collection: &str) -> &'static [&'static str] {
    match collection {
        "youtube_watching_data" => &[
            "user_id",
            "video_id",
            "video_view_log_id",
            "duration",
            "created_at",
            "updated_at",
            "completion_rate",
            "dominant_emotion",
            "emotion_percentages",
            "most_emotion_timeline",
            "emotion_score_timeline",
            "emotion_seconds",
            "finalized_at",
            "client_info",
            "frame_count",
            "emotion_sum",
        ],
        "video_distribution" => &[
            "video_id",
            "category",
            "duration",
            "total_frames",
            "average_completion_rate",
            "emotion_averages",
            "recommendation_scores",
            "dominant_emotion",
            "created_at",
            "updated_at",
        ],
        "video_timeline_emotion_count" => &["video_id", "emotion_labels", "counts", "created_at", "updated_at"],
        _ => &[],
    }
}

pub(super) fn write_indexes(collection: &str) -> &'static [super::MongoIndexSpec] {
    use super::MongoIndexSpec as Index;
    match collection {
        "youtube_watching_data" => &[
            Index { keys: &[("user_id", 1), ("created_at", -1)], unique: false },
            Index { keys: &[("user_id", 1), ("finalized_at", 1), ("video_view_log_id", 1)], unique: false },
            Index { keys: &[("video_id", 1), ("created_at", -1)], unique: false },
            Index { keys: &[("video_view_log_id", 1)], unique: true },
        ],
        "video_distribution" | "video_timeline_emotion_count" => &[Index { keys: &[("video_id", 1)], unique: true }],
        _ => &[],
    }
}

pub(crate) fn is_virtual_collection(collection: &str) -> bool {
    matches!(collection, TIMELINE_COLLECTION | USER_STATS_COLLECTION | HEALTH_COLLECTION | SERVER_COLLECTION | SESSION_STATS_COLLECTION)
}

pub(super) async fn dispatch_virtual(
    driver: &MongoDriverCapability,
    principal: &CapabilityPrincipal,
    collection: &str,
    input: &Value,
) -> Option<Result<Value, Reject>> {
    Some(match collection {
        TIMELINE_COLLECTION => driver.video_timeline(input).await,
        USER_STATS_COLLECTION => driver.user_watch_stats(principal, input).await,
        HEALTH_COLLECTION => driver.distribution_health(input).await,
        SERVER_COLLECTION => driver.server_status(input).await,
        SESSION_STATS_COLLECTION => driver.video_session_stats(input).await,
        _ => return None,
    })
}

/// Virtual collection served by [`MongoDriverCapability::video_timeline`]. It is a derived view over every viewer's
/// `youtube_watching_data.emotion_score_timeline`, so a grant to it never opens a raw session document.
pub const TIMELINE_COLLECTION: &str = "video_emotion_timeline";

pub const TIMELINE_EMOTIONS: [&str; 5] = ["neutral", "happy", "surprise", "sad", "angry"];
const TIMELINE_BUCKETS: usize = 100;
/// The original loads every session of the video; this port fails loudly instead of growing without bound.
const TIMELINE_MAX_DOCS: usize = 50_000;
const TIMELINE_MAX_ENTRIES: usize = 5_000_000;

/// One timeline key (centisecond offset) with the sum of every session's score per emotion and the number of sessions.
pub struct TimelineKey {
    pub key: String,
    pub sessions: u64,
    pub sums: [f64; 5],
}

/// Folds sessions into per-key sums the way `_get_compressed_timeline_data` does: keys in order of first appearance (sessions in
/// natural order, a session's keys in stored order) and each key's scores added one session at a time with plain float addition.
/// Mongo's own sum operator compensates its rounding error, which flips a bucket that sits exactly on a rounding boundary, so the
/// sums are not delegated to the server.
#[derive(Default)]
pub struct TimelineAccumulator {
    keys: Vec<TimelineKey>,
    index: HashMap<String, usize>,
    entries: usize,
}

impl TimelineAccumulator {
    pub fn add_session(&mut self, timeline: &mongodb::bson::Document) -> Result<(), Reject> {
        for (key, scores) in timeline {
            let mongodb::bson::Bson::Array(scores) = scores else { continue };
            if scores.len() < 5 {
                continue;
            }
            let mut values = [0.0_f64; 5];
            for (value, score) in values.iter_mut().zip(scores) {
                *value = match score {
                    mongodb::bson::Bson::Double(v) => *v,
                    mongodb::bson::Bson::Int32(v) => f64::from(*v),
                    mongodb::bson::Bson::Int64(v) => *v as f64,
                    _ => return Err(reject("WIRE.BAD_VALUE", "timeline 점수가 숫자가 아님")),
                };
            }
            self.entries += 1;
            if self.entries > TIMELINE_MAX_ENTRIES {
                return Err(reject("WIRE.BAD_VALUE", "timeline 항목 상한 초과"));
            }
            let position = match self.index.get(key) {
                Some(position) => *position,
                None => {
                    self.keys.push(TimelineKey { key: key.clone(), sessions: 0, sums: [0.0; 5] });
                    self.index.insert(key.clone(), self.keys.len() - 1);
                    self.keys.len() - 1
                }
            };
            let slot = &mut self.keys[position];
            for (sum, value) in slot.sums.iter_mut().zip(values) {
                *sum += value;
            }
            slot.sessions += 1;
        }
        Ok(())
    }

    pub fn into_keys(self) -> Vec<TimelineKey> {
        self.keys
    }
}

/// The original `WatchService._get_compressed_timeline_data` arithmetic: each key contributes its per-session average to the
/// bucket its centisecond offset falls in (`duration` seconds split into 100 buckets), and a bucket reports the mean of its keys'
/// averages rounded to one decimal. `None` is the original's "default timeline" (no usable key at all). Keys that are not a finite
/// non-negative number are skipped (the original skips unparsable keys and would crash or wrap on the other odd ones).
pub fn compress_timeline(keys: &[TimelineKey], duration: Option<i64>) -> Option<Value> {
    if keys.is_empty() {
        return None;
    }
    let total_cs = match duration {
        Some(d) if d != 0 => d as f64 * 100.0,
        _ => 100.0,
    };
    let bucket_size = total_cs / TIMELINE_BUCKETS as f64;
    let mut sums = vec![[0.0_f64; 5]; TIMELINE_BUCKETS];
    let mut counts = vec![0_u32; TIMELINE_BUCKETS];
    for key in keys {
        let Some(cs) = key.key.trim().parse::<f64>().ok().filter(|cs| cs.is_finite() && *cs >= 0.0) else { continue };
        let index = ((cs / bucket_size) as usize).min(TIMELINE_BUCKETS - 1);
        for (sum, total) in sums[index].iter_mut().zip(key.sums) {
            *sum += total / key.sessions as f64;
        }
        counts[index] += 1;
    }
    let mut lists = serde_json::Map::new();
    for (i, emotion) in TIMELINE_EMOTIONS.iter().enumerate() {
        let points: Vec<Value> = (0..TIMELINE_BUCKETS)
            .map(|x| {
                let y = if counts[x] > 0 { round_one_decimal(sums[x][i] / f64::from(counts[x])) } else { 0.0 };
                json!({"x": x + 1, "y": y})
            })
            .collect();
        lists.insert((*emotion).to_string(), Value::Array(points));
    }
    Some(Value::Object(lists))
}

/// Python `round(x, 1)`: both round the exact binary value half to even, which `{:.1}` formatting does too.
pub(super) fn round_one_decimal(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(0.0)
}

impl MongoDriverCapability {
    /// Server-side aggregate of all viewers' timelines of one video (original `GET watch/video` timeline). The caller names the
    /// video and its duration and receives only the 100-bucket averages; no session document, user id or per-session value leaves.
    async fn video_timeline(&self, input: &Value) -> Result<Value, Reject> {
        let allowed = ["command", "video_id", "duration"];
        if input.as_object().is_none_or(|m| m.keys().any(|k| !allowed.contains(&k.as_str()))) || input["command"] != "timeline" {
            return Err(reject("WIRE.BAD_VALUE", "timeline 입력이 허용되지 않음"));
        }
        let Some(video_id) = input.get("video_id").and_then(Value::as_str).filter(|v| !v.is_empty() && v.len() <= 64) else {
            return Err(reject("WIRE.BAD_VALUE", "timeline video_id는 문자열이어야 함"));
        };
        let duration = match input.get("duration") {
            None | Some(Value::Null) => None,
            Some(v) if v.as_i64().is_some_and(|n| (0..=1_000_000).contains(&n)) => v.as_i64(),
            _ => return Err(reject("WIRE.BAD_VALUE", "timeline duration 범위 오류")),
        };
        let coll = self.client.database(&self.database).collection::<mongodb::bson::Document>("youtube_watching_data");
        let keys = tokio::time::timeout(self.timeout, async {
            use futures_util::StreamExt;
            let mut cursor = coll
                .find(mongodb::bson::doc! {"video_id": video_id})
                .projection(mongodb::bson::doc! {"emotion_score_timeline": 1, "_id": 0})
                .await
                .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo timeline 읽기 실패"))?;
            let mut accumulator = TimelineAccumulator::default();
            let mut sessions = 0usize;
            while let Some(doc) = cursor.next().await.transpose().map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo cursor 실패"))? {
                sessions += 1;
                if sessions > TIMELINE_MAX_DOCS {
                    return Err(reject("WIRE.BAD_VALUE", "timeline 세션 상한 초과"));
                }
                if let Ok(timeline) = doc.get_document("emotion_score_timeline") {
                    accumulator.add_session(timeline)?;
                }
            }
            Ok(accumulator.into_keys())
        })
        .await
        .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo timeline timeout"))??;
        Ok(json!({"timeline": compress_timeline(&keys, duration)}))
    }
}

/// Virtual collection served by [`MongoDriverCapability::distribution_health`] (WBS 7.2.9, the content health of the administrator
/// dashboard). It reduces every `video_distribution` document that has frames to the averages and the dominant emotion counts the
/// dashboard shows, so a grant to it never opens a raw document. The command takes no argument; who may ask is decided by the extension
/// that holds the grant (an administrator-only aggregate it must be able to call first).
pub const HEALTH_COLLECTION: &str = "video_distribution_stats";

/// Python `round(value, digits)`: the exact binary value rounded half to even, which is what formatting the exact expansion gives.
fn py_round(value: f64, digits: usize) -> f64 {
    format!("{value:.digits$}").parse().unwrap_or(value)
}

pub(super) fn py_round4(value: f64) -> f64 {
    py_round(value, 4)
}

impl MongoDriverCapability {
    /// The original `AdminService._get_content_health` Mongo part: the same `$facet` pipeline run by the server (so Mongo's own
    /// averaging is used), rounded like the original. Dominant emotions with equal counts are ordered by name (the original leaves the
    /// order of equal counts to Mongo).
    async fn distribution_health(&self, input: &Value) -> Result<Value, Reject> {
        if input != &json!({"command": "health"}) {
            return Err(reject("WIRE.BAD_VALUE", "health 입력이 허용되지 않음"));
        }
        use mongodb::bson::{doc, Bson};
        let coll = self.client.database(&self.database).collection::<mongodb::bson::Document>("video_distribution");
        let pipeline = vec![
            doc! {"$match": {"total_frames": {"$gt": 0}}},
            doc! {"$facet": {
                "averages": [{"$group": {
                    "_id": Bson::Null,
                    "avg_completion_rate": {"$avg": "$average_completion_rate"},
                    "avg_neutral": {"$avg": "$emotion_averages.neutral"},
                    "avg_happy": {"$avg": "$emotion_averages.happy"},
                    "avg_surprise": {"$avg": "$emotion_averages.surprise"},
                    "avg_sad": {"$avg": "$emotion_averages.sad"},
                    "avg_angry": {"$avg": "$emotion_averages.angry"},
                }}],
                "dominant_counts": [
                    {"$group": {"_id": "$dominant_emotion", "count": {"$sum": 1}}},
                    {"$sort": {"count": -1, "_id": 1}},
                ],
            }},
        ];
        let facet = tokio::time::timeout(self.timeout, async {
            use futures_util::StreamExt;
            let mut cursor = coll.aggregate(pipeline).await.map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo health 읽기 실패"))?;
            cursor.next().await.transpose().map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo cursor 실패"))
        })
        .await
        .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo health timeout"))??
        .unwrap_or_default();
        let averages = facet.get_array("averages").ok().and_then(|rows| rows.first()).and_then(Bson::as_document).cloned().unwrap_or_default();
        let average = |name: &str| py_round4(averages.get(name).and_then(bson_number).unwrap_or(0.0));
        let mut dominant = Vec::new();
        for row in facet.get_array("dominant_counts").map(|rows| rows.as_slice()).unwrap_or_default() {
            let Some(row) = row.as_document() else { continue };
            let count = match row.get("count") {
                Some(Bson::Int32(n)) => i64::from(*n),
                Some(Bson::Int64(n)) => *n,
                _ => continue,
            };
            // The original skips a document whose dominant emotion is missing or empty.
            if let Some(emotion) = row.get_str("_id").ok().filter(|emotion| !emotion.is_empty()) {
                dominant.push(json!({"emotion": emotion, "video_count": count}));
            }
        }
        Ok(json!({
            "avg_completion_rate": average("avg_completion_rate"),
            "emotion_distribution": {"neutral": average("avg_neutral"), "happy": average("avg_happy"), "surprise": average("avg_surprise"),
                "sad": average("avg_sad"), "angry": average("avg_angry")},
            "dominant": dominant,
        }))
    }
}

/// Virtual collection served by [`MongoDriverCapability::server_status`] (WBS 7.2.9, the system status of the administrator dashboard).
/// It answers an allowlist of server figures and nothing else: `host` the CPU, memory and disk usage of the machine this server runs
/// on (Linux; `null` elsewhere), `ping` whether the MongoDB deployment answers. Who may ask is decided by the extension that holds the
/// grant (an administrator-only aggregate it must be able to call first).
pub const SERVER_COLLECTION: &str = "server_status";

/// The busy and the total CPU time of the first line of `/proc/stat`, the way psutil counts them on Linux: the total leaves out the
/// guest times (already inside user and nice), the busy time leaves out idle and iowait.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn cpu_busy_total(stat: &str) -> Option<(f64, f64)> {
    let line = stat.lines().find(|line| line.starts_with("cpu "))?;
    let mut ticks = [0.0_f64; 10];
    for (slot, field) in ticks.iter_mut().zip(line.split_whitespace().skip(1)) {
        *slot = field.parse().ok()?;
    }
    let total = ticks.iter().sum::<f64>() - ticks[8] - ticks[9];
    Some((total - ticks[3] - ticks[4], total))
}

/// psutil `cpu_percent` between two samples: busy share of the elapsed CPU time, 0 to 100, one decimal.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn cpu_percent(before: (f64, f64), after: (f64, f64)) -> f64 {
    let (busy, total) = (after.0 - before.0, after.1 - before.1);
    if total <= 0.0 {
        return 0.0;
    }
    py_round((busy / total * 100.0).clamp(0.0, 100.0), 1)
}

/// psutil `virtual_memory`: the used share `(total - available) / total` and the total in MiB, one decimal each.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn memory_figures(meminfo: &str) -> Option<(f64, f64)> {
    let kilobytes = |name: &str| -> Option<f64> {
        let line = meminfo.lines().find(|line| line.starts_with(name) && line[name.len()..].starts_with(':'))?;
        line[name.len() + 1..].split_whitespace().next()?.parse::<f64>().ok()
    };
    let (total, available) = (kilobytes("MemTotal")? * 1024.0, kilobytes("MemAvailable")? * 1024.0);
    if total <= 0.0 {
        return None;
    }
    Some((py_round((total - available) / total * 100.0, 1), py_round(total / (1024.0 * 1024.0), 1)))
}

/// psutil `disk_usage(...).percent`: used over what a user can still reach plus what is used, one decimal.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn disk_percent(blocks: f64, free: f64, available: f64, fragment: f64) -> f64 {
    let used = (blocks - free) * fragment;
    let reachable = used + available * fragment;
    if reachable <= 0.0 {
        return 0.0;
    }
    py_round(used / reachable * 100.0, 1)
}

impl MongoDriverCapability {
    async fn server_status(&self, input: &Value) -> Result<Value, Reject> {
        match input.get("command").and_then(Value::as_str) {
            Some("ping") if input.as_object().is_some_and(|m| m.len() == 1) => {
                let db = self.client.database(&self.database);
                tokio::time::timeout(self.timeout, db.run_command(mongodb::bson::doc! {"ping": 1}))
                    .await
                    .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo ping timeout"))?
                    .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo ping 실패"))?;
                Ok(json!({"ok": true}))
            }
            Some("host") if input.as_object().is_some_and(|m| m.len() == 1) => Ok(host_figures().await),
            _ => Err(reject("WIRE.BAD_VALUE", "알 수 없는 server_status command")),
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) async fn host_figures() -> Value {
    let before = tokio::fs::read_to_string("/proc/stat").await.ok().as_deref().and_then(cpu_busy_total);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = tokio::fs::read_to_string("/proc/stat").await.ok().as_deref().and_then(cpu_busy_total);
    let cpu = before.zip(after).map(|(before, after)| cpu_percent(before, after));
    let memory = tokio::fs::read_to_string("/proc/meminfo").await.ok().as_deref().and_then(memory_figures);
    // SAFETY: statvfs fills the zeroed struct for a NUL-terminated path; the result is only read when the call succeeds.
    let disk = unsafe {
        let mut stats: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(c"/".as_ptr(), &mut stats) == 0)
            .then(|| disk_percent(stats.f_blocks as f64, stats.f_bfree as f64, stats.f_bavail as f64, stats.f_frsize as f64))
    };
    json!({"cpu_usage": cpu, "memory_usage": memory.map(|m| m.0), "memory_total_mb": memory.map(|m| m.1), "disk_usage": disk})
}

/// Only Linux has the counters this reads; elsewhere the figures are `null` rather than another system's numbers.
#[cfg(not(target_os = "linux"))]
async fn host_figures() -> Value {
    json!({"cpu_usage": null, "memory_usage": null, "memory_total_mb": null, "disk_usage": null})
}

/// Virtual collection served by [`MongoDriverCapability::video_session_stats`] (WBS 7.2.9, the dummy data of the administrator). It adds up
/// the sessions of every viewer of one video the way `WatchingDataService._update_video_distribution` reads them, so a job can recompute the
/// video's distribution without the sessions themselves (private to their viewers) leaving: only the sums come back.
pub const SESSION_STATS_COLLECTION: &str = "video_session_stats";
/// The original reads the 1000 newest sessions of the video.
const SESSION_STATS_LIMIT: i64 = 1000;

impl MongoDriverCapability {
    async fn video_session_stats(&self, input: &Value) -> Result<Value, Reject> {
        let allowed = ["command", "video_id"];
        if input.as_object().is_none_or(|m| m.keys().any(|k| !allowed.contains(&k.as_str()))) || input["command"] != "distribution_sums" {
            return Err(reject("WIRE.BAD_VALUE", "distribution_sums 입력이 허용되지 않음"));
        }
        let Some(video_id) = input.get("video_id").and_then(Value::as_str).filter(|v| !v.is_empty() && v.len() <= 64) else {
            return Err(reject("WIRE.BAD_VALUE", "distribution_sums video_id는 문자열이어야 함"));
        };
        let coll = self.client.database(&self.database).collection::<mongodb::bson::Document>("youtube_watching_data");
        tokio::time::timeout(self.timeout, async {
            use futures_util::StreamExt;
            let mut cursor = coll
                .find(mongodb::bson::doc! {"video_id": video_id})
                .sort(mongodb::bson::doc! {"created_at": -1})
                .limit(SESSION_STATS_LIMIT)
                .projection(mongodb::bson::doc! {"emotion_percentages": 1, "completion_rate": 1, "emotion_score_timeline": 1, "_id": 0})
                .await
                .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo session stats 읽기 실패"))?;
            let (mut count, mut sums, mut completion, mut frames) = (0u64, [0.0_f64; 5], 0.0_f64, 0u64);
            let bad = || reject("WIRE.BAD_VALUE", "세션의 감정 비율 또는 완주율이 숫자가 아님");
            while let Some(doc) = cursor.next().await.transpose().map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo cursor 실패"))? {
                count += 1;
                // The original adds float(x) in this order; a missing value is the dataclass default 0.0 and a non-number fails the whole update.
                let percentages = match doc.get("emotion_percentages") {
                    None | Some(mongodb::bson::Bson::Null) => None,
                    Some(mongodb::bson::Bson::Document(percentages)) => Some(percentages),
                    Some(_) => return Err(bad()),
                };
                for (sum, emotion) in sums.iter_mut().zip(STATS_EMOTIONS) {
                    if let Some(value) = percentages.and_then(|p| p.get(emotion)) {
                        *sum += bson_number(value).ok_or_else(bad)?;
                    }
                }
                completion += match doc.get("completion_rate") {
                    None => 0.0,
                    Some(value) => bson_number(value).ok_or_else(bad)?,
                };
                if let Ok(timeline) = doc.get_document("emotion_score_timeline") {
                    frames += timeline.len() as u64;
                }
            }
            Ok(json!({"count": count, "sums": {"neutral": sums[0], "happy": sums[1], "surprise": sums[2], "sad": sums[3], "angry": sums[4]},
                "completion_sum": completion, "frames": frames}))
        })
        .await
        .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo session stats timeout"))?
    }
}

/// Virtual collection served by [`MongoDriverCapability::user_watch_stats`] (WBS 7.2.8). It reduces the caller's own
/// `youtube_watching_data` sessions, whose per-frame timelines are too large to hand to an extension, to the figures the my page
/// screens need. A grant to it never opens a raw session document, and every command reads only the verified caller's sessions.
pub const USER_STATS_COLLECTION: &str = "user_watch_stats";

const STATS_EMOTIONS: [&str; 5] = ["neutral", "happy", "surprise", "sad", "angry"];
const STATS_MAX_DOCS: usize = 20_000;
const STATS_MAX_ROWS: usize = 20_000;
const COMPRESS_BUCKETS: usize = 40;
const PEAK_THRESHOLD: f64 = 80.0;
const WINDOW_FRAMES: usize = 60;

/// Python `float(x)` of a stored number; anything else is not a score.
fn bson_number(value: &mongodb::bson::Bson) -> Option<f64> {
    match value {
        mongodb::bson::Bson::Double(v) => Some(*v),
        mongodb::bson::Bson::Int32(v) => Some(f64::from(*v)),
        mongodb::bson::Bson::Int64(v) => Some(*v as f64),
        _ => None,
    }
}

/// The original `_extract_emotion_scores`: the object form (missing emotions are 0) or the old array form, in the order
/// neutral, happy, surprise, sad, angry.
fn extract_scores(scores: &mongodb::bson::Bson) -> Result<[f64; 5], Reject> {
    let bad = || reject("WIRE.BAD_VALUE", "감정 점수가 숫자가 아님");
    let mut result = [0.0_f64; 5];
    match scores {
        mongodb::bson::Bson::Document(map) => {
            for (slot, emotion) in result.iter_mut().zip(STATS_EMOTIONS) {
                if let Some(value) = map.get(emotion) {
                    *slot = bson_number(value).ok_or_else(bad)?;
                }
            }
        }
        mongodb::bson::Bson::Array(list) => {
            for (slot, value) in result.iter_mut().zip(list) {
                *slot = bson_number(value).ok_or_else(bad)?;
            }
        }
        _ => {}
    }
    Ok(result)
}

/// `datetime.isoformat()` of a naive UTC datetime stored with millisecond precision.
pub(super) fn iso_of(millis: i64) -> String {
    let days = millis.div_euclid(86_400_000);
    let rest = millis.rem_euclid(86_400_000);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year_of_era = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + i64::from(month <= 2);
    let (hour, minute, second, ms) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000);
    let base = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
    if ms == 0 {
        base
    } else {
        format!("{base}.{ms:03}000")
    }
}

fn millis_of(doc: &mongodb::bson::Document, field: &str) -> Option<i64> {
    doc.get_datetime(field).ok().map(|date| date.timestamp_millis())
}

/// Python `int(text)` for the keys of a timeline (whitespace and a sign are allowed, nothing else).
fn python_int(text: &str) -> Option<i64> {
    text.trim().parse::<i64>().ok()
}

/// Peak moments of one session: the strongest frame of each 60-frame window, kept when it reaches the threshold (the original
/// `get_moments` loop). A session whose keys are not all integers yields none, as the original skips it.
fn session_moments(timeline: &mongodb::bson::Document) -> Result<Vec<(i64, usize, f64)>, Reject> {
    let mut frames: Vec<(i64, &mongodb::bson::Bson)> = Vec::with_capacity(timeline.len());
    for (key, scores) in timeline {
        match python_int(key) {
            Some(offset) => frames.push((offset, scores)),
            None => return Ok(Vec::new()),
        }
    }
    frames.sort_by_key(|(offset, _)| *offset);
    let mut found = Vec::new();
    let mut best: Option<(f64, i64, usize)> = None;
    let mut window_start = 0usize;
    for (index, (offset, scores)) in frames.iter().enumerate() {
        let values = extract_scores(scores)?;
        let mut peak = 0usize;
        for (slot, value) in values.iter().enumerate() {
            if *value > values[peak] {
                peak = slot;
            }
        }
        let score = values[peak];
        if index - window_start >= WINDOW_FRAMES {
            if let Some((best_score, best_offset, best_emotion)) = best.take().filter(|(s, _, _)| *s >= PEAK_THRESHOLD) {
                found.push((best_offset, best_emotion, best_score));
            }
            window_start = index;
            best = None;
        }
        if score >= PEAK_THRESHOLD && best.is_none_or(|(held, _, _)| score > held) {
            best = Some((score, *offset, peak));
        }
    }
    if let Some((best_score, best_offset, best_emotion)) = best.filter(|(s, _, _)| *s >= PEAK_THRESHOLD) {
        found.push((best_offset, best_emotion, best_score));
    }
    Ok(found)
}

/// Python `float(x)` of a stored value for the summary rules: numbers, booleans and numeric text. `None` is the original's
/// `TypeError`/`ValueError`, which each rule catches or lets fail as its own code does.
pub(super) fn py_float(value: Option<&mongodb::bson::Bson>) -> Option<f64> {
    use mongodb::bson::Bson;
    match value? {
        Bson::Double(v) => Some(*v),
        Bson::Int32(v) => Some(f64::from(*v)),
        Bson::Int64(v) => Some(*v as f64),
        Bson::Boolean(v) => Some(f64::from(u8::from(*v))),
        Bson::String(text) => text.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
        _ => None,
    }
}

/// Python `int(x)` of a stored value (truncation of numbers); anything else counts as 0 like the original's `except`.
fn py_int_or_zero(value: Option<&mongodb::bson::Bson>) -> i64 {
    py_float(value).map_or(0, |v| v as i64)
}

/// The original `_estimate_watch_seconds_from_summary` for a session document without its frame timelines.
pub(super) fn estimated_watch_seconds(doc: &mongodb::bson::Document, with_timeline_len: bool) -> f64 {
    if let (Some(duration), Some(completion)) = (py_float(doc.get("duration")), py_float(doc.get("completion_rate"))) {
        if duration > 0.0 && completion > 0.0 {
            return (duration * completion.min(1.0)).max(0.0);
        }
    }
    if with_timeline_len {
        let length = py_int_or_zero(doc.get("timeline_len"));
        if length > 0 {
            return length as f64 / 2.0;
        }
    }
    let frames = py_int_or_zero(doc.get("frame_count"));
    if frames > 0 {
        return frames as f64 / 2.0;
    }
    0.0
}

/// `datetime.fromisoformat` of the UTC text the service writes for a `Time` field (`Z`, `+00:00` or no zone), as milliseconds since the epoch.
pub(super) fn parse_iso_millis(text: &str) -> Option<i64> {
    let text = text.strip_suffix("+00:00").or_else(|| text.strip_suffix('Z')).unwrap_or(text);
    let (date, time) = text.split_once('T').or_else(|| text.split_once(' '))?;
    let mut ymd = date.split('-');
    let (year, month, day): (i64, i64, i64) = (ymd.next()?.parse().ok()?, ymd.next()?.parse().ok()?, ymd.next()?.parse().ok()?);
    if ymd.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (clock, fraction) = time.split_once('.').map_or((time, ""), |(clock, fraction)| (clock, fraction));
    let mut hms = clock.split(':');
    let (hour, minute, second): (i64, i64, i64) = (hms.next()?.parse().ok()?, hms.next()?.parse().ok()?, hms.next().unwrap_or("0").parse().ok()?);
    if hms.next().is_some() || hour > 23 || minute > 59 || second > 59 || !fraction.bytes().all(|b| b.is_ascii_digit()) || fraction.len() > 9 {
        return None;
    }
    let millis: i64 = format!("{fraction:0<3}")[..3].parse().ok()?;
    // Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm, the inverse of `iso_of`).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis)
}

impl MongoDriverCapability {
    async fn user_watch_stats(&self, principal: &CapabilityPrincipal, input: &Value) -> Result<Value, Reject> {
        let Some(user) = principal.private_user_id() else {
            return Err(reject("WIRE.ACCESS_DENIED", "인증 principal이 필요함"));
        };
        let Some(command) = input.get("command").and_then(Value::as_str) else {
            return Err(reject("WIRE.BAD_VALUE", "stats command 누락"));
        };
        let allowed: &[&str] = match command {
            "sessions" => &["command", "emotion", "skip", "limit"],
            "compress" => &["command", "items"],
            "calendar" => &["command", "start", "end"],
            "moments" => &["command", "limit"],
            "dna" | "highlight" => &["command"],
            "emotion_seconds" => &["command", "after"],
            _ => return Err(reject("WIRE.BAD_VALUE", "알 수 없는 stats command")),
        };
        if input.as_object().is_none_or(|m| m.keys().any(|k| !allowed.contains(&k.as_str()))) {
            return Err(reject("WIRE.BAD_VALUE", "stats 입력 field가 허용되지 않음"));
        }
        let user = user.as_str().map(str::to_owned).ok_or_else(|| reject("WIRE.ACCESS_DENIED", "principal id 형식 오류"))?;
        let coll = self.client.database(&self.database).collection::<mongodb::bson::Document>("youtube_watching_data");
        let unavailable = || reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo stats 읽기 실패");
        let uint = |name: &str, max: u64, default: u64| -> Result<u64, Reject> {
            match input.get(name) {
                None => Ok(default),
                Some(v) if v.as_u64().is_some_and(|n| n <= max) => Ok(v.as_u64().unwrap_or(default)),
                _ => Err(reject("WIRE.BAD_VALUE", "stats 숫자 범위 오류")),
            }
        };
        tokio::time::timeout(self.timeout, async {
            use futures_util::StreamExt;
            match command {
                "sessions" => {
                    let (skip, limit) = (uint("skip", 100_000, 0)?, uint("limit", 51, 11)?);
                    let mut filter = mongodb::bson::doc! {"user_id": &user};
                    match input.get("emotion") {
                        None | Some(Value::Null) => {}
                        Some(Value::String(emotion)) if STATS_EMOTIONS.contains(&emotion.as_str()) => {
                            filter.insert("dominant_emotion", emotion.as_str());
                        }
                        _ => return Err(reject("WIRE.BAD_VALUE", "stats emotion 오류")),
                    }
                    let mut cursor = coll
                        .find(filter)
                        .projection(mongodb::bson::doc! {"video_id": 1, "dominant_emotion": 1, "emotion_percentages": 1, "created_at": 1})
                        .sort(mongodb::bson::doc! {"created_at": -1})
                        .skip(skip)
                        .limit(limit as i64)
                        .await
                        .map_err(|_| unavailable())?;
                    let mut rows = Vec::new();
                    while let Some(doc) = cursor.next().await.transpose().map_err(|_| unavailable())? {
                        let percentages: Value = doc
                            .get_document("emotion_percentages")
                            .ok()
                            .and_then(|map| mongodb::bson::deserialize_from_document(map.clone()).ok())
                            .unwrap_or(Value::Null);
                        rows.push(json!({
                            "session": doc.get_object_id("_id").map(|id| id.to_hex()).unwrap_or_default(),
                            "video_id": doc.get_str("video_id").unwrap_or_default(),
                            "dominant_emotion": doc.get_str("dominant_emotion").ok(),
                            "emotion_percentages": percentages,
                            "created_at": millis_of(&doc, "created_at").map(iso_of),
                        }));
                    }
                    Ok(json!({"sessions": rows}))
                }
                "compress" => {
                    let Some(items) = input.get("items").and_then(Value::as_array).filter(|items| items.len() <= 51) else {
                        return Err(reject("WIRE.BAD_VALUE", "stats items 오류"));
                    };
                    let mut out = Vec::new();
                    for item in items {
                        let (Some(session), duration) = (item.get("session").and_then(Value::as_str), item.get("duration").and_then(Value::as_i64)) else {
                            return Err(reject("WIRE.BAD_VALUE", "stats item 오류"));
                        };
                        let id = mongodb::bson::oid::ObjectId::parse_str(session).map_err(|_| reject("WIRE.BAD_VALUE", "stats session id 오류"))?;
                        let doc = coll
                            .find_one(mongodb::bson::doc! {"_id": id, "user_id": &user})
                            .projection(mongodb::bson::doc! {"emotion_score_timeline": 1})
                            .await
                            .map_err(|_| unavailable())?;
                        let timeline = doc.as_ref().and_then(|doc| doc.get_document("emotion_score_timeline").ok());
                        let usable = duration.filter(|d| *d != 0);
                        let (Some(timeline), Some(duration)) = (timeline.filter(|t| !t.is_empty()), usable) else {
                            out.push(Value::Null);
                            continue;
                        };
                        let bucket_size = duration as f64 * 100.0 / COMPRESS_BUCKETS as f64;
                        let mut sums = vec![[0.0_f64; 5]; COMPRESS_BUCKETS];
                        let mut counts = vec![0_u64; COMPRESS_BUCKETS];
                        for (key, scores) in timeline {
                            let Some(cs) = key.trim().parse::<f64>().ok().filter(|cs| cs.is_finite()) else { continue };
                            let position = (cs / bucket_size).trunc() as i64;
                            // Python indexes a list with a negative number from the end.
                            let position = if position < 0 { position + COMPRESS_BUCKETS as i64 } else { position.min(COMPRESS_BUCKETS as i64 - 1) };
                            let Some(index) = usize::try_from(position).ok().filter(|i| *i < COMPRESS_BUCKETS) else {
                                return Err(reject("WIRE.BAD_VALUE", "timeline 키가 범위를 벗어남"));
                            };
                            let values = extract_scores(scores)?;
                            for (sum, value) in sums[index].iter_mut().zip(values) {
                                *sum += value;
                            }
                            counts[index] += 1;
                        }
                        out.push(json!({"sums": sums, "counts": counts}));
                    }
                    Ok(json!({"timelines": out}))
                }
                "calendar" => {
                    let bound = |name: &str| -> Result<mongodb::bson::DateTime, Reject> {
                        input
                            .get(name)
                            .and_then(Value::as_i64)
                            .map(mongodb::bson::DateTime::from_millis)
                            .ok_or_else(|| reject("WIRE.BAD_VALUE", "stats 기간 오류"))
                    };
                    let filter = mongodb::bson::doc! {"user_id": &user, "created_at": {"$gte": bound("start")?, "$lt": bound("end")?}};
                    let mut cursor = coll
                        .find(filter)
                        .projection(mongodb::bson::doc! {"dominant_emotion": 1, "emotion_percentages": 1, "created_at": 1, "emotion_score_timeline": 1})
                        .await
                        .map_err(|_| unavailable())?;
                    let mut rows = Vec::new();
                    while let Some(doc) = cursor.next().await.transpose().map_err(|_| unavailable())? {
                        if rows.len() >= STATS_MAX_ROWS {
                            return Err(reject("WIRE.BAD_VALUE", "stats 행 상한 초과"));
                        }
                        let dominant = doc.get_str("dominant_emotion").unwrap_or("neutral").to_owned();
                        let intensity =
                            doc.get_document("emotion_percentages").ok().and_then(|map| map.get(&dominant)).and_then(bson_number).unwrap_or(0.0);
                        let length = doc.get_document("emotion_score_timeline").map(|t| t.len()).unwrap_or(0);
                        rows.push(json!({"created_at": millis_of(&doc, "created_at").map(iso_of), "dominant": dominant, "intensity": intensity, "timeline_len": length}));
                    }
                    Ok(json!({"rows": rows}))
                }
                "moments" => {
                    let limit = uint("limit", 200, 200)?;
                    let mut cursor = coll
                        .find(mongodb::bson::doc! {"user_id": &user})
                        .projection(mongodb::bson::doc! {"video_id": 1, "created_at": 1, "emotion_score_timeline": 1})
                        .sort(mongodb::bson::doc! {"created_at": -1})
                        .limit(limit as i64)
                        .await
                        .map_err(|_| unavailable())?;
                    let mut sessions = Vec::new();
                    let mut total = 0usize;
                    while let Some(doc) = cursor.next().await.transpose().map_err(|_| unavailable())? {
                        let moments = match doc.get_document("emotion_score_timeline") {
                            Ok(timeline) => session_moments(timeline)?,
                            Err(_) => Vec::new(),
                        };
                        total += moments.len();
                        if total > STATS_MAX_ROWS {
                            return Err(reject("WIRE.BAD_VALUE", "stats 모먼트 상한 초과"));
                        }
                        let list: Vec<Value> = moments.iter().map(|(offset, emotion, score)| json!({"offset": offset, "emotion": STATS_EMOTIONS[*emotion], "score": score})).collect();
                        sessions.push(json!({"video_id": doc.get_str("video_id").unwrap_or_default(), "created_at": millis_of(&doc, "created_at").map(iso_of), "moments": list}));
                    }
                    Ok(json!({"sessions": sessions}))
                }
                "highlight" => {
                    // The original's `get_highlight` reads the latest 500 sessions with only the video and the shares.
                    let mut cursor = coll
                        .find(mongodb::bson::doc! {"user_id": &user})
                        .projection(mongodb::bson::doc! {"video_id": 1, "emotion_percentages": 1})
                        .sort(mongodb::bson::doc! {"created_at": -1})
                        .limit(500)
                        .await
                        .map_err(|_| unavailable())?;
                    let mut rows = Vec::new();
                    while let Some(doc) = cursor.next().await.transpose().map_err(|_| unavailable())? {
                        let percentages: Value = doc
                            .get_document("emotion_percentages")
                            .ok()
                            .and_then(|map| mongodb::bson::deserialize_from_document(map.clone()).ok())
                            .unwrap_or(Value::Null);
                        rows.push(json!({"video_id": doc.get_str("video_id").unwrap_or_default(), "emotion_percentages": percentages}));
                    }
                    Ok(json!({"sessions": rows}))
                }
                "dna" => {
                    let mut cursor = coll
                        .find(mongodb::bson::doc! {"user_id": &user})
                        .projection(mongodb::bson::doc! {"video_id": 1, "created_at": 1, "completion_rate": 1, "emotion_percentages": 1})
                        .await
                        .map_err(|_| unavailable())?;
                    let (mut count, mut night, mut completion) = (0u64, 0u64, 0.0_f64);
                    let mut sums = [0.0_f64; 5];
                    let mut videos: Vec<String> = Vec::new();
                    let mut seen = HashSet::new();
                    while let Some(doc) = cursor.next().await.transpose().map_err(|_| unavailable())? {
                        count += 1;
                        if count as usize > STATS_MAX_DOCS {
                            return Err(reject("WIRE.BAD_VALUE", "stats 세션 상한 초과"));
                        }
                        if let Ok(percentages) = doc.get_document("emotion_percentages") {
                            for (sum, emotion) in sums.iter_mut().zip(STATS_EMOTIONS) {
                                if let Some(value) = percentages.get(emotion) {
                                    *sum += bson_number(value).ok_or_else(|| reject("WIRE.BAD_VALUE", "감정 비율이 숫자가 아님"))?;
                                }
                            }
                        }
                        completion += doc.get("completion_rate").and_then(bson_number).unwrap_or(0.0);
                        if let Some(millis) = millis_of(&doc, "created_at") {
                            let hour = millis.rem_euclid(86_400_000) / 3_600_000;
                            if hour >= 22 || hour <= 3 {
                                night += 1;
                            }
                        }
                        if let Ok(video) = doc.get_str("video_id") {
                            if seen.insert(video.to_owned()) {
                                videos.push(video.to_owned());
                            }
                        }
                    }
                    Ok(json!({"count": count, "night": night, "completion": completion, "sums": sums, "videos": videos}))
                }
                "emotion_seconds" => {
                    // The original `get_emotion_summary`: without a checkpoint the whole history is summed (its timelines, once), with one
                    // only the sessions finalized after it (their stored `emotion_seconds`), oldest first, so the last one is the new
                    // checkpoint. The sums stay unrounded: the original truncates the total, not each session.
                    let after = match input.get("after") {
                        None | Some(Value::Null) => None,
                        Some(Value::Object(after)) if after.keys().all(|k| k == "at" || k == "session") => {
                            let at = after.get("at").and_then(Value::as_str).and_then(parse_iso_millis);
                            let session = after.get("session").and_then(Value::as_str);
                            match (at, session) {
                                (Some(at), Some(session)) if session.len() <= 64 => Some((at, session.to_owned())),
                                _ => return Err(reject("WIRE.BAD_VALUE", "stats after 오류")),
                            }
                        }
                        _ => return Err(reject("WIRE.BAD_VALUE", "stats after 오류")),
                    };
                    let mut sums = [0.0_f64; 5];
                    let mut count = 0u64;
                    let mut last: Option<(i64, String)> = None;
                    let bad = |message: &'static str| reject("WIRE.BAD_VALUE", message);
                    let mut cursor = match &after {
                        None => {
                            coll.find(mongodb::bson::doc! {"user_id": &user})
                                .projection(mongodb::bson::doc! {"most_emotion_timeline": 1, "emotion_percentages": 1, "duration": 1, "completion_rate": 1, "frame_count": 1})
                                .await
                        }
                        Some((at, session)) => {
                            let at = mongodb::bson::DateTime::from_millis(*at);
                            coll.find(mongodb::bson::doc! {"user_id": &user, "$or": [
                                {"finalized_at": {"$gt": at}},
                                {"finalized_at": at, "video_view_log_id": {"$gt": session}},
                            ]})
                            .projection(mongodb::bson::doc! {"emotion_score_timeline": 0, "most_emotion_timeline": 0, "client_info": 0})
                            .sort(mongodb::bson::doc! {"finalized_at": 1, "video_view_log_id": 1})
                            .await
                        }
                    }
                    .map_err(|_| unavailable())?;
                    while let Some(doc) = cursor.next().await.transpose().map_err(|_| unavailable())? {
                        count += 1;
                        if count as usize > STATS_MAX_DOCS {
                            return Err(bad("stats 세션 상한 초과"));
                        }
                        if after.is_some() {
                            let (Some(at), Ok(session)) = (millis_of(&doc, "finalized_at"), doc.get_str("video_view_log_id")) else {
                                return Err(bad("마감 시각 또는 세션 id가 없음"));
                            };
                            last = Some((at, session.to_owned()));
                            if let Ok(precomputed) = doc.get_document("emotion_seconds") {
                                for (sum, emotion) in sums.iter_mut().zip(STATS_EMOTIONS) {
                                    *sum += py_float(precomputed.get(emotion)).unwrap_or(0.0);
                                }
                                continue;
                            }
                        } else {
                            let per_second = match doc.get("most_emotion_timeline") {
                                None | Some(mongodb::bson::Bson::Null) => None,
                                Some(mongodb::bson::Bson::Document(timeline)) => {
                                    let mut seconds: std::collections::BTreeMap<i64, usize> = Default::default();
                                    for (key, value) in timeline {
                                        let Some(slot) = value.as_str().and_then(|name| STATS_EMOTIONS.iter().position(|e| *e == name)) else { continue };
                                        let Ok(offset) = key.trim().parse::<f64>() else { continue };
                                        if offset.is_nan() {
                                            continue;
                                        }
                                        if offset.is_infinite() {
                                            return Err(bad("timeline 키가 유한하지 않음"));
                                        }
                                        seconds.insert((offset / 100.0).floor() as i64, slot);
                                    }
                                    Some(seconds).filter(|seconds| !seconds.is_empty())
                                }
                                Some(_) => return Err(bad("most_emotion_timeline 형식 오류")),
                            };
                            if let Some(seconds) = per_second {
                                for slot in seconds.values() {
                                    sums[*slot] += 1.0;
                                }
                                continue;
                            }
                        }
                        let percentages = match doc.get("emotion_percentages") {
                            None | Some(mongodb::bson::Bson::Null) => None,
                            Some(mongodb::bson::Bson::Document(percentages)) => Some(percentages),
                            Some(_) => return Err(bad("emotion_percentages 형식 오류")),
                        };
                        let seconds = estimated_watch_seconds(&doc, after.is_some());
                        if let Some(percentages) = percentages {
                            for (sum, emotion) in sums.iter_mut().zip(STATS_EMOTIONS) {
                                if let Some(value) = percentages.get(emotion) {
                                    *sum += py_float(Some(value)).ok_or_else(|| bad("감정 비율이 숫자가 아님"))? * seconds;
                                }
                            }
                        }
                    }
                    let checkpoint = match (&after, last) {
                        (Some(_), Some((at, session))) => json!({"at": iso_of(at), "session": session}),
                        (Some(_), None) => Value::Null,
                        (None, _) => {
                            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
                            json!({"at": iso_of(now), "session": ""})
                        }
                    };
                    // The verified caller's id is answered so a first call can create the member's own summary row.
                    Ok(json!({"user": user, "count": count, "seconds": sums, "checkpoint": checkpoint}))
                }
                _ => Err(reject("WIRE.BAD_VALUE", "알 수 없는 stats command")),
            }
        })
        .await
        .map_err(|_| reject("WIRE.ADAPTER_UNAVAILABLE", "Mongo stats timeout"))?
    }
}

#[cfg(test)]
mod profile_contract_tests {
    use super::*;

    #[test]
    fn historical_closed_profile_retains_exact_ordered_indexes_and_no_new_collection() {
        assert_eq!(READ_COLLECTIONS, ["video_distribution", "youtube_watching_data", "video_timeline_emotion_count"]);
        assert_eq!(actor_field("youtube_watching_data"), Some("user_id"));
        assert_eq!(actor_field("video_distribution"), None);
        assert_eq!(actor_field("unknown_collection"), None);
        for name in READ_COLLECTIONS {
            assert!(!write_fields(name).is_empty());
            assert!(!is_virtual_collection(name));
        }
        for name in [TIMELINE_COLLECTION, USER_STATS_COLLECTION, HEALTH_COLLECTION, SERVER_COLLECTION, SESSION_STATS_COLLECTION] {
            assert!(is_virtual_collection(name));
            assert!(write_fields(name).is_empty());
            assert!(write_indexes(name).is_empty());
        }
        assert!(!is_virtual_collection("unknown_collection"));
        assert!(write_fields("unknown_collection").is_empty());
        assert!(write_indexes("unknown_collection").is_empty());
        let specs = write_indexes("youtube_watching_data");
        assert_eq!(
            specs.iter().map(|spec| (spec.keys, spec.unique)).collect::<Vec<_>>(),
            vec![
                (&[("user_id", 1), ("created_at", -1)][..], false),
                (&[("user_id", 1), ("finalized_at", 1), ("video_view_log_id", 1)][..], false),
                (&[("video_id", 1), ("created_at", -1)][..], false),
                (&[("video_view_log_id", 1)][..], true),
            ]
        );
        for name in ["video_distribution", "video_timeline_emotion_count"] {
            let indexes = write_indexes(name);
            assert_eq!(indexes.len(), 1);
            assert_eq!(indexes[0].keys, &[("video_id", 1)]);
            assert!(indexes[0].unique);
        }
    }
}
