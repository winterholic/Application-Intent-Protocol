//! `operation stream` at the worker boundary: typed chunks, terminal outcome, limits, backpressure and the refusals that end a stream.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::plan::{Caller, Reject};
use spike_v4_worker::{invoke_stream, Isolation, Lang, StreamSink, Worker};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const EXT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/extensions");

fn facts(max_chunks: u32, max_bytes: u32, deadline: &str) -> Value {
    let op = |name: &str| {
        format!(
            "operation stream {name} {{ input {{ n: Int(0..5000) }} chunk {{ text: Text(0..100) }} output {{ count: Int(0..100000) }} allow actor != null effect none deadline {deadline} maxChunks {max_chunks} maxBytes {max_bytes} implementation \"streaming.{name}\" }}\n"
        )
    };
    let names = [
        "count",
        "badType",
        "extraKey",
        "bigChunk",
        "slow",
        "swallow",
        "usesData",
        "reject",
        "crash",
        "badOutput",
        "hang",
        "parallelEmits",
        "rawEmit",
    ];
    let mut source = String::from("actor principal\n");
    for name in names {
        source.push_str(&op(name));
    }
    load_str(&source, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution
}

/// Python extensions are snake_case; the facts name the Node spelling, so the implementation is rewritten per language.
fn for_lang(mut facts: Value, lang: Lang) -> Value {
    if lang == Lang::Python {
        for (_, op) in facts["operations"].as_object_mut().unwrap().iter_mut() {
            let implementation = op["implementation"].as_str().unwrap().to_string();
            let (module, function) = implementation.split_once('.').unwrap();
            let snake: String =
                function.chars().flat_map(|c| if c.is_ascii_uppercase() { vec!['_', c.to_ascii_lowercase()] } else { vec![c] }).collect();
            op["implementation"] = json!(format!("{module}.{snake}"));
        }
    }
    facts
}

#[derive(Default)]
struct Recorder {
    chunks: Arc<Mutex<Vec<(u64, Value)>>>,
    delay: Duration,
    fail_after: Option<u64>,
    in_flight: Arc<Mutex<(u32, u32)>>,
}

impl StreamSink for Recorder {
    fn chunk<'a>(&'a mut self, seq: u64, chunk: &'a Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Reject>> + Send + 'a>> {
        Box::pin(async move {
            {
                let mut gauge = self.in_flight.lock().unwrap();
                gauge.0 += 1;
                gauge.1 = gauge.1.max(gauge.0);
            }
            tokio::time::sleep(self.delay).await;
            self.in_flight.lock().unwrap().0 -= 1;
            if self.fail_after.is_some_and(|after| seq > after) {
                return Err(Reject { code: "WIRE.STREAM_CANCELLED", msg: "caller gone".into() });
            }
            self.chunks.lock().unwrap().push((seq, chunk.clone()));
            Ok(())
        })
    }
}

async fn run(
    lang: Lang,
    facts: &Value,
    name: &str,
    n: i64,
    mut sink: Recorder,
) -> (Result<spike_v4_worker::StreamOutcome, Reject>, Vec<(u64, Value)>) {
    let facts = for_lang(facts.clone(), lang);
    let mut worker = Worker::start_with(lang, EXT, Isolation::None).await;
    let caller = Caller { actor_id: Some(1), now: "2026-12-26T00:00:00Z".into() };
    let result = invoke_stream(&mut worker, &facts, name, &json!({ "n": n }), &caller, IdWire::DecimalString, &mut sink, None).await;
    worker.stop().await;
    let chunks = sink.chunks.lock().unwrap().clone();
    (result, chunks)
}

fn langs() -> [Lang; 2] {
    [Lang::Node, Lang::Python]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chunks_arrive_in_order_then_one_typed_terminal_output() {
    let facts = facts(64, 65536, "10s");
    for lang in langs() {
        let (result, chunks) = run(lang, &facts, "count", 5, Recorder::default()).await;
        let outcome = result.unwrap_or_else(|e| panic!("{lang:?}: {} {}", e.code, e.msg));
        assert_eq!(outcome.output, json!({"count": 5}), "{lang:?}");
        assert_eq!((outcome.chunks, outcome.bytes), (5, 5 * 13), "{lang:?}");
        let texts: Vec<_> = chunks.iter().map(|(seq, c)| (*seq, c["text"].as_str().unwrap().to_string())).collect();
        assert_eq!(texts, (1..=5).map(|i| (i as u64, format!("t{i}"))).collect::<Vec<_>>(), "{lang:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chunk_outside_the_declared_shape_ends_the_stream_before_the_sink_sees_it() {
    let facts = facts(64, 65536, "10s");
    for lang in langs() {
        for name in ["badType", "extraKey"] {
            let (result, chunks) = run(lang, &facts, name, 1, Recorder::default()).await;
            assert_eq!(result.unwrap_err().code, "WIRE.STREAM_CHUNK_INVALID", "{lang:?} {name}");
            assert!(chunks.is_empty(), "{lang:?} {name}: an invalid chunk must never reach the caller");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frame_and_byte_limits_end_the_stream_and_the_extension_cannot_swallow_them() {
    for lang in langs() {
        let (result, chunks) = run(lang, &facts(3, 65536, "10s"), "count", 10, Recorder::default()).await;
        assert_eq!(result.unwrap_err().code, "WIRE.STREAM_LIMIT", "{lang:?} maxChunks");
        assert_eq!(chunks.len(), 3, "{lang:?}: exactly the allowed frames were delivered");
        let (result, chunks) = run(lang, &facts(64, 30, "10s"), "count", 10, Recorder::default()).await;
        assert_eq!(result.unwrap_err().code, "WIRE.STREAM_LIMIT", "{lang:?} maxBytes");
        assert_eq!(chunks.len(), 2, "{lang:?}: 13 bytes a frame, 30 allowed");
        // `swallow` catches the emit failure and returns normally; the host has already decided.
        let (result, _) = run(lang, &facts(2, 65536, "10s"), "swallow", 10, Recorder::default()).await;
        assert_eq!(result.unwrap_err().code, "WIRE.STREAM_LIMIT", "{lang:?} swallowed limit");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sink_refusal_cancels_the_stream_even_when_the_extension_catches_the_error() {
    let facts = facts(64, 65536, "10s");
    for lang in langs() {
        let sink = Recorder { fail_after: Some(2), ..Recorder::default() };
        let (result, chunks) = run(lang, &facts, "swallow", 10, sink).await;
        assert_eq!(result.unwrap_err().code, "WIRE.STREAM_CANCELLED", "{lang:?}");
        assert_eq!(chunks.len(), 2, "{lang:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_reader_paces_the_extension_one_chunk_at_a_time() {
    let facts = facts(64, 65536, "20s");
    for lang in langs() {
        let in_flight = Arc::new(Mutex::new((0, 0)));
        let sink = Recorder { delay: Duration::from_millis(80), in_flight: in_flight.clone(), ..Recorder::default() };
        let started = Instant::now();
        // Three emits fired without awaiting each other: the host still hands them over strictly one at a time.
        let (result, chunks) = run(lang, &facts, "parallelEmits", 0, sink).await;
        result.unwrap_or_else(|e| panic!("{lang:?}: {} {}", e.code, e.msg));
        assert_eq!(chunks.len(), 3, "{lang:?}");
        assert!(started.elapsed() >= Duration::from_millis(240), "{lang:?}: the sink delay is the pace of the stream");
        assert_eq!(in_flight.lock().unwrap().1, 1, "{lang:?}: never more than one chunk in flight");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_whole_stream_shares_one_deadline() {
    for lang in langs() {
        let started = Instant::now();
        let (result, chunks) = run(lang, &facts(64, 65536, "1s"), "slow", 20, Recorder::default()).await;
        assert_eq!(result.unwrap_err().code, "WIRE.DEADLINE_EXCEEDED", "{lang:?}");
        assert!(!chunks.is_empty() && chunks.len() < 20, "{lang:?}: some chunks, not all ({})", chunks.len());
        assert!(started.elapsed() < Duration::from_millis(3500), "{lang:?}: ended at the deadline, not later");
        let (result, chunks) = run(lang, &facts(64, 65536, "1s"), "hang", 0, Recorder::default()).await;
        assert_eq!(result.unwrap_err().code, "WIRE.DEADLINE_EXCEEDED", "{lang:?} hang");
        assert_eq!(chunks.len(), 1, "{lang:?} hang");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extension_failures_end_the_stream_with_the_existing_error_contract() {
    let facts = facts(64, 65536, "10s");
    for lang in langs() {
        let (result, chunks) = run(lang, &facts, "reject", 0, Recorder::default()).await;
        let error = result.unwrap_err();
        assert_eq!(error.code, "WIRE.EXTENSION_REJECTED", "{lang:?}");
        assert!(error.msg.contains("NOT_TODAY"), "{lang:?}: {}", error.msg);
        assert_eq!(chunks.len(), 1, "{lang:?}: the chunk before the refusal was already delivered");
        let (result, _) = run(lang, &facts, "crash", 0, Recorder::default()).await;
        assert_eq!(result.unwrap_err().code, "WIRE.EXTENSION_ERROR", "{lang:?}");
        let (result, _) = run(lang, &facts, "badOutput", 0, Recorder::default()).await;
        assert_eq!(result.unwrap_err().code, "WIRE.OUTPUT_INVALID", "{lang:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_cannot_reach_data_or_forge_a_ctx_call() {
    let facts = facts(64, 65536, "10s");
    for lang in langs() {
        let (result, _) = run(lang, &facts, "usesData", 0, Recorder::default()).await;
        assert_eq!(result.unwrap_err().code, "WIRE.ACCESS_NOT_DECLARED", "{lang:?}: read is not a stream capability");
    }
    for name in ["rawEmit"] {
        let (result, chunks) = run(Lang::Node, &facts, name, 0, Recorder::default()).await;
        assert!(result.is_err(), "{name}");
        assert!(chunks.is_empty(), "{name}: a malformed or forged emit delivers nothing");
    }
}

#[test]
fn validate_stream_refuses_other_kinds_and_bad_input_before_a_worker_starts() {
    let facts = facts(64, 65536, "10s");
    assert!(spike_v4_worker::validate_stream(&facts, "count", &json!({"n": 3}), IdWire::DecimalString).is_ok());
    assert_eq!(spike_v4_worker::validate_stream(&facts, "count", &json!({"n": 5001}), IdWire::DecimalString).unwrap_err().code, "WIRE.BAD_VALUE");
    assert_eq!(spike_v4_worker::validate_stream(&facts, "count", &json!({}), IdWire::DecimalString).unwrap_err().code, "WIRE.BAD_VALUE");
    assert_eq!(spike_v4_worker::validate_stream(&facts, "missing", &json!({"n": 3}), IdWire::DecimalString).unwrap_err().code, "WIRE.NOT_EXPOSED");
}
