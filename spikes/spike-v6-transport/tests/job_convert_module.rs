//! RT-06: the reusable convert module (`product/modules/convert`, Node and Python) runs as managed jobs against a real
//! service. Real PNG, CSV and text fixtures are made by an independent Python writer and the produced thumbnail is checked by
//! an independent decoder. The same inputs must give identical decoded pixels from both languages. Hostile inputs (a 60 MiB
//! decompression bomb behind a small header, a 40000x40000 header, forged and non-PNG bytes) end as a refused job with no
//! output, a converter that never ends is stopped by its deadline, and nothing (worker process, cgroup directory) is left
//! behind. With `AIP_TEST_CGROUP_V2_ROOT` (a delegated cgroup v2 directory) a converter that allocates without bound is also
//! killed by the memory limit and the next conversion still works.
mod exec_support;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use exec_support::*;
use serde_json::{json, Value};
use spike_v4_worker::{WorkerLaunchConfig, WorkerResourceLimits};
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// Independent fixture writer (no code shared with the module): every scanline filter, quadrant colours that box-average exactly.
const MAKER: &str = r#"
import base64, struct, sys, zlib
kind = sys.argv[1]
SIG = b"\x89PNG\r\n\x1a\n"
def chunk(t, d): return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
def png(w, h, color, channels, pixel):
    stride = w * channels
    rows = [bytes(pixel(i // channels, y)[i % channels] for i in range(stride)) for y in range(h)]
    scan = bytearray()
    for y in range(h):
        f = y % 5; scan.append(f)
        for i in range(stride):
            l = rows[y][i - channels] if i >= channels else 0
            u = rows[y - 1][i] if y else 0
            ul = rows[y - 1][i - channels] if y and i >= channels else 0
            p = l + u - ul; pa, pb, pc = abs(p - l), abs(p - u), abs(p - ul)
            pr = l if pa <= pb and pa <= pc else u if pb <= pc else ul
            scan.append((rows[y][i] - [0, l, u, (l + u) >> 1, pr][f]) & 255)
    return SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, color, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(scan))) + chunk(b"IEND", b"")
def quad(x, y): return ((255 if x < 32 and y < 16 else 0), (255 if x >= 32 and y < 16 else 0), (255 if x < 32 and y >= 16 else 0))
if kind == "photo": out = png(64, 32, 2, 3, quad)
elif kind == "bomb":
    out = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 1000, 1000, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(60 * 1024 * 1024))) + chunk(b"IEND", b"")
elif kind == "huge":
    out = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 40000, 40000, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(100))) + chunk(b"IEND", b"")
sys.stdout.write(base64.b64encode(out).decode())
"#;

/// Decodes any 8-bit RGB/RGBA PNG written by the module (filters None, Sub, Up) and prints dimensions and the RGBA sha256.
const RGBA: &str = r#"
import hashlib, struct, sys, zlib
raw = open(sys.argv[1], "rb").read()
assert raw[:8] == b"\x89PNG\r\n\x1a\n"
off, header, idat = 8, None, b""
while off < len(raw):
    n = struct.unpack(">I", raw[off:off+4])[0]; kind = raw[off+4:off+8]; data = raw[off+8:off+8+n]
    assert struct.unpack(">I", raw[off+8+n:off+12+n])[0] == zlib.crc32(kind + data) & 0xffffffff, "bad crc"
    if kind == b"IHDR": header = struct.unpack(">IIBBBBB", data)
    if kind == b"IDAT": idat += data
    off += 12 + n
w, h, depth, color = header[:4]
assert depth == 8 and color in (2, 6), header
ch = 4 if color == 6 else 3
scan = zlib.decompress(idat); stride = w * ch + 1
assert len(scan) == stride * h
rows = []
for y in range(h):
    f, line = scan[y*stride], bytearray(scan[y*stride+1:(y+1)*stride])
    assert f <= 2, f
    for i in range(ch * w):
        left = line[i-ch] if i >= ch else 0; up = rows[y-1][i] if y else 0
        line[i] = (line[i] + [0, left, up][f]) & 255
    rows.append(bytes(line))
rgba = b"".join(bytes(r[x*ch:x*ch+3]) + (bytes([r[x*ch+3]]) if ch == 4 else b"\xff") for r in rows for x in range(w))
print(w, h, hashlib.sha256(rgba).hexdigest())
"#;

/// Independent decoder: the thumbnail must be 16x8 and its four quadrants must be the source quadrant colours.
const ORACLE: &str = r#"
import hashlib, struct, sys, zlib
raw = open(sys.argv[1], "rb").read()
assert raw[:8] == b"\x89PNG\r\n\x1a\n"
off, header, idat = 8, None, b""
while off < len(raw):
    n = struct.unpack(">I", raw[off:off+4])[0]; kind = raw[off+4:off+8]; data = raw[off+8:off+8+n]
    assert struct.unpack(">I", raw[off+8+n:off+12+n])[0] == zlib.crc32(kind + data) & 0xffffffff, "bad crc"
    if kind == b"IHDR": header = struct.unpack(">IIBBBBB", data)
    if kind == b"IDAT": idat += data
    off += 12 + n
w, h = header[0], header[1]
assert (w, h, header[2], header[3]) == (16, 8, 8, 2), header
scan = zlib.decompress(idat); stride = w * 3 + 1
assert len(scan) == stride * h
rows = []
for y in range(h):
    f, line = scan[y*stride], bytearray(scan[y*stride+1:(y+1)*stride])
    assert f <= 2, f
    for i in range(3 * w):
        left = line[i-3] if i >= 3 else 0; up = rows[y-1][i] if y else 0
        line[i] = (line[i] + [0, left, up][f]) & 255
    rows.append(bytes(line))
def px(x, y):
    return tuple(rows[y][3*x:3*x+3])
assert px(1, 1) == (255, 0, 0) and px(14, 1) == (0, 255, 0) and px(1, 6) == (0, 0, 255) and px(14, 6) == (0, 0, 0)
print("ok", hashlib.sha256(b"".join(rows)).hexdigest())
"#;

fn fixture(kind: &str) -> Vec<u8> {
    let out = Command::new("python3").args(["-I", "-c", MAKER, kind]).output().expect("python3");
    assert!(out.status.success(), "{kind}: {}", String::from_utf8_lossy(&out.stderr));
    B64.decode(out.stdout).unwrap()
}

fn format_fixture(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../product/modules/tests/fixtures/convert").join(name)).unwrap()
}

fn child_dirs(root: &Path) -> BTreeSet<String> {
    std::fs::read_dir(root)
        .map(|entries| entries.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

fn policy() -> aip_execution::file_policy::FilePolicy {
    serde_json::from_value(json!({
        "bucket": "uploads",
        "types": [
            {"media_type": "image/png", "extensions": ["png"]},
            {"media_type": "image/jpeg", "extensions": ["jpg", "jpeg"]},
            {"media_type": "image/gif", "extensions": ["gif"]},
            {"media_type": "image/webp", "extensions": ["webp"]},
            {"media_type": "application/pdf", "extensions": ["pdf"]},
            {"media_type": "text/csv", "extensions": ["csv"]},
            {"media_type": "text/plain", "extensions": ["txt"]},
        ],
    }))
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reusable_convert_module_converts_real_files_in_both_languages_and_contains_hostile_inputs() {
    let cgroup: Option<PathBuf> = std::env::var_os("AIP_TEST_CGROUP_V2_ROOT").map(PathBuf::from);
    assert!(cgroup.is_some() || std::env::var("AIP_TEST_REQUIRE_CGROUP").as_deref() != Ok("1"), "AIP_TEST_CGROUP_V2_ROOT is required");
    let env = Env::new("convmod", include_str!("fixtures/convert-module.aip"), "INSERT INTO {schema}.aip_actors VALUES(1),(2)", 2).await;
    let root = TempDir::new("convmod");
    let modules = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../product/modules/convert");
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/convert-module");
    let (photo, bomb, huge) = (fixture("photo"), fixture("bomb"), fixture("huge"));
    assert!(bomb.len() < 700 * 1024, "the bomb must fit the managed file limit to reach the converter: {}", bomb.len());
    let mut pixel_digests: Vec<String> = vec![];
    let mut format_digests: Vec<(&str, String)> = vec![];

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        let extensions = root.0.join(format!("extensions-{label}"));
        std::fs::create_dir_all(extensions.join("lib")).unwrap();
        let (app_file, module_file) = if lang == WorkerLang::Node { ("app.mjs", "aip-convert.mjs") } else { ("app.py", "aip_convert.py") };
        std::fs::copy(app.join(app_file), extensions.join(app_file)).unwrap();
        std::fs::copy(modules.join(module_file), extensions.join("lib").join(module_file)).unwrap();
        let mut launch = WorkerLaunchConfig::default();
        if let Some(root) = &cgroup {
            launch.cgroup_root = Some(root.clone());
            launch.resource_limits =
                Some(WorkerResourceLimits { memory_bytes: 256 << 20, pids_max: 64, cpu_quota_micros: 100_000, cpu_period_micros: 100_000 });
        }
        let baseline_dirs = cgroup.as_deref().map(child_dirs);
        let infrastructure =
            Infrastructure { worker_launch: launch, file_policies: [("uploads".to_owned(), policy())].into(), ..Infrastructure::default() };
        let server = env.start_full(lang, extensions.clone(), false, true, infrastructure, aip_test_support::test_database_url!().into()).await;
        let addr = server.address;
        let upload = |token: &'static str, name: &str, media: &str, bytes: &[u8]| {
            let (fp, body) = (env.fp.clone(), json!({"bucket":"uploads","name":name,"mediaType":media,"base64":B64.encode(bytes)}));
            async move {
                let reply = post(addr, token, "/files/put", &fp, body).await;
                assert_eq!(reply["ok"], true, "{reply}");
                reply["file"]["id"].as_str().unwrap().to_owned()
            }
        };
        let convert = |token: &'static str, operation: &str, input: Value, key: String| {
            let operation = operation.to_owned();
            let env = &env;
            async move { env.run(addr, token, &operation, input, &key).await }
        };
        let count = |bucket: &'static str| {
            let env = &env;
            async move {
                env.db
                    .query_one(&format!("SELECT count(*) FROM {}.aip_files WHERE bucket=$1", env.schema), &[&bucket])
                    .await
                    .unwrap()
                    .get::<_, i64>(0)
            }
        };

        // Image: real PNG in, 16x8 thumbnail out, checked by an independent decoder; both languages produce the same pixels.
        let image = upload("a1", "photo.png", "image/png", &photo).await;
        let (run, status) = convert("a1", "thumbnail", json!({"fileId":image,"maxSide":16}), format!("thumb-{label}")).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{label}: {status}");
        let output = env.output(addr, "a1", &run).await;
        assert_eq!(
            (output["width"].as_i64(), output["height"].as_i64(), output["sourceWidth"].as_i64()),
            (Some(16), Some(8), Some(64)),
            "{label}: {output}"
        );
        assert_eq!(output["sourceFormat"], "png", "{label}: {output}");
        let stored = post(addr, "a1", "/files/get", &env.fp, json!({"id":output["fileId"]})).await;
        let thumb = B64.decode(stored["base64"].as_str().unwrap()).unwrap();
        assert_eq!((stored["file"]["mediaType"].as_str(), thumb.len() as i64), (Some("image/png"), output["bytes"].as_i64().unwrap()), "{label}");
        let path = root.0.join(format!("thumb-{label}.png"));
        std::fs::write(&path, &thumb).unwrap();
        let verdict = Command::new("python3").args(["-I", "-c", ORACLE]).arg(&path).output().expect("python3");
        assert!(verdict.status.success(), "{label}: the independent decoder rejected the thumbnail: {}", String::from_utf8_lossy(&verdict.stderr));
        pixel_digests.push(String::from_utf8_lossy(&verdict.stdout).trim().to_owned());
        // JPEG, GIF and lossless WebP inputs (libjpeg / libwebp / LZW-encoder fixtures): the thumbnail is a PNG that decodes to the same
        // pixels from both languages, and the source format is reported.
        for (name, media, format) in [
            ("jpeg-64-prog420.jpg", "image/jpeg", "jpeg"),
            ("gif-transparent-offset.gif", "image/gif", "gif"),
            ("webp-37-alpha.webp", "image/webp", "webp"),
        ] {
            let id = upload("a1", name, media, &format_fixture(name)).await;
            let (run, status) = convert("a1", "thumbnail", json!({"fileId":id,"maxSide":12}), format!("{name}-ok-{label}")).await;
            assert_eq!(status["run"]["state"], "SUCCEEDED", "{label} {name}: {status}");
            let output = env.output(addr, "a1", &run).await;
            assert_eq!(output["sourceFormat"], format, "{label} {name}: {output}");
            let stored = post(addr, "a1", "/files/get", &env.fp, json!({"id":output["fileId"]})).await;
            let path = root.0.join(format!("fmt-{name}-{label}.png"));
            std::fs::write(&path, B64.decode(stored["base64"].as_str().unwrap()).unwrap()).unwrap();
            let verdict = Command::new("python3").args(["-I", "-c", RGBA]).arg(&path).output().expect("python3");
            assert!(verdict.status.success(), "{label} {name}: {}", String::from_utf8_lossy(&verdict.stderr));
            format_digests.push((name, String::from_utf8_lossy(&verdict.stdout).trim().to_owned()));
        }
        // Lossy WebP is the honest residual: a stable refusal, nothing written.
        let lossy = upload("a1", "lossy.webp", "image/webp", &format_fixture("webp-lossy.webp")).await;
        let outputs_before = count("thumbnails").await;
        let (_, refused) = convert("a1", "thumbnail", json!({"fileId":lossy,"maxSide":12}), format!("lossy-{label}")).await;
        assert_eq!(refused["run"]["error"], "WIRE.EXTENSION_REJECTED", "{label}: {refused}");
        assert_eq!(count("thumbnails").await, outputs_before, "{label}: a refused conversion published nothing");

        // PDF: page count and text, bounded.
        let pdf = upload("a1", "text.pdf", "application/pdf", &format_fixture("pdf-text.pdf")).await;
        let (run, status) = convert("a1", "pdfinfo", json!({"fileId":pdf}), format!("pdfinfo-{label}")).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{label}: {status}");
        assert_eq!(env.output(addr, "a1", &run).await, json!({"pages":2}), "{label}");
        let (run, status) = convert("a1", "pdftext", json!({"fileId":pdf,"maxPages":50}), format!("pdftext-{label}")).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{label}: {status}");
        let output = env.output(addr, "a1", &run).await;
        assert_eq!(
            (output["pages"].as_i64(), output["extractedPages"].as_i64(), output["truncated"].as_bool()),
            (Some(2), Some(2), Some(false)),
            "{label}: {output}"
        );
        let stored = post(addr, "a1", "/files/get", &env.fp, json!({"id":output["fileId"]})).await;
        assert_eq!(stored["file"]["mediaType"], "text/plain", "{label}");
        assert_eq!(
            String::from_utf8(B64.decode(stored["base64"].as_str().unwrap()).unwrap()).unwrap(),
            "Hello PDF world\nSecond line with (parens) and caf\u{e9}\n\nWorld spaced\nnext",
            "{label}"
        );
        let (_, limited) = convert("a1", "pdftext", json!({"fileId":pdf,"maxPages":1}), format!("pdftext1-{label}")).await;
        assert_eq!(limited["run"]["state"], "SUCCEEDED", "{label}: {limited}");
        for (name, bytes) in [("bomb.pdf", format_fixture("pdf-bomb.pdf")), ("encrypted.pdf", format_fixture("pdf-encrypted.pdf"))] {
            let id = upload("a1", name, "application/pdf", &bytes).await;
            let before = count("documents").await;
            let (_, status) = convert("a1", "pdftext", json!({"fileId":id,"maxPages":50}), format!("{name}-{label}")).await;
            assert_eq!(
                (status["run"]["state"].as_str(), status["run"]["error"].as_str()),
                (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")),
                "{label} {name}: {status}"
            );
            assert_eq!(count("documents").await, before, "{label} {name}: a refused conversion published nothing");
        }

        // Another principal reaches neither the input nor the output.
        assert_eq!(post(addr, "a2", "/files/get", &env.fp, json!({"id":output["fileId"]})).await["code"], "WIRE.NOT_FOUND", "{label}");
        let (_, stolen) = convert("a2", "thumbnail", json!({"fileId":image,"maxSide":16}), format!("steal-{label}")).await;
        assert_eq!(stolen["run"]["state"], "FAILED", "{label}: {stolen}");

        // Documents: CRLF text normalised, CSV summarised, a ragged CSV refused with no output.
        let text = upload("a1", "notes.txt", "text/plain", "\u{feff}one\r\ntwo\rthree\n".as_bytes()).await;
        let (run, status) = convert("a1", "normalize", json!({"fileId":text}), format!("text-{label}")).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{label}: {status}");
        let output = env.output(addr, "a1", &run).await;
        assert_eq!((output["bytes"].as_i64(), output["lines"].as_i64()), (Some(14), Some(3)), "{label}: {output}");
        let stored = post(addr, "a1", "/files/get", &env.fp, json!({"id":output["fileId"]})).await;
        assert_eq!(B64.decode(stored["base64"].as_str().unwrap()).unwrap(), b"one\ntwo\nthree\n", "{label}");
        let csv = upload("a1", "data.csv", "text/csv", b"name,qty\n\"bolt, m4\",2\nnut,5\n").await;
        let (run, status) = convert("a1", "summarize", json!({"fileId":csv}), format!("csv-{label}")).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{label}: {status}");
        assert_eq!(env.output(addr, "a1", &run).await, json!({"rows":2,"columns":2,"total":7}), "{label}");
        let ragged = upload("a1", "bad.csv", "text/csv", b"a,b\n1\n").await;
        let (_, refused) = convert("a1", "summarize", json!({"fileId":ragged}), format!("ragged-{label}")).await;
        assert_eq!(
            (refused["run"]["state"].as_str(), refused["run"]["error"].as_str()),
            (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")),
            "{label}: {refused}"
        );

        // Hostile images that pass the upload policy (valid PNG structure) are stopped by the module before any large allocation.
        let outputs_before = count("thumbnails").await;
        for (name, bytes) in [("bomb.png", &bomb), ("huge.png", &huge)] {
            let id = upload("a1", name, "image/png", bytes).await;
            let started = Instant::now();
            let (_, status) = convert("a1", "thumbnail", json!({"fileId":id,"maxSide":16}), format!("{name}-{label}")).await;
            assert_eq!(
                (status["run"]["state"].as_str(), status["run"]["error"].as_str()),
                (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")),
                "{label} {name}: {status}"
            );
            assert!(started.elapsed() < Duration::from_secs(15), "{label} {name}: refusal took {:?}", started.elapsed());
        }
        assert_eq!(count("thumbnails").await, outputs_before, "{label}: refused conversions published nothing");
        // The upload policy itself refuses a text file posing as an image before any job exists.
        let forged = post(
            addr,
            "a1",
            "/files/put",
            &env.fp,
            json!({"bucket":"uploads","name":"x.png","mediaType":"image/png","base64":B64.encode(b"<html>")}),
        )
        .await;
        assert_eq!(forged["code"], "WIRE.FILE_REJECTED", "{label}: {forged}");

        // A converter that never returns is stopped by the declared deadline; under a cgroup the memory hog is killed too.
        let started = Instant::now();
        let (_, spinning) = convert("a1", "spin", json!({"fileId":csv}), format!("spin-{label}")).await;
        assert_eq!(spinning["run"]["state"], "FAILED", "{label}: {spinning}");
        assert!(started.elapsed() < Duration::from_secs(25), "{label}: deadline enforcement took {:?}", started.elapsed());
        if cgroup.is_some() {
            let started = Instant::now();
            let (_, hogged) = convert("a1", "hog", json!({"fileId":csv}), format!("hog-{label}")).await;
            assert_eq!(hogged["run"]["state"], "FAILED", "{label}: the memory limit did not stop the converter: {hogged}");
            assert!(started.elapsed() < Duration::from_secs(40), "{label}: the memory limit took {:?}", started.elapsed());
        }
        // The service still converts afterwards.
        let (_, again) = convert("a1", "summarize", json!({"fileId":csv}), format!("csv-after-{label}")).await;
        assert_eq!(again["run"]["state"], "SUCCEEDED", "{label}: {again}");

        server.shutdown().await.unwrap();
        let left = no_process_mentions(extensions.to_str().unwrap()).await;
        assert!(left.is_empty(), "{label}: worker processes survived the server: {left:?}");
        if let Some(root) = &cgroup {
            let mut dirs = child_dirs(root);
            for _ in 0..40 {
                if Some(&dirs) == baseline_dirs.as_ref() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
                dirs = child_dirs(root);
            }
            assert_eq!(Some(&dirs), baseline_dirs.as_ref(), "{label}: cgroup directories survived the server");
        }
    }
    // The compressed bytes depend on the zlib build of each runtime (Node and Python differ on Linux), so parity is on the decoded
    // pixels, which are specified exactly (integer box filter with round-half-up).
    assert_eq!(pixel_digests[0], pixel_digests[1], "the Node and Python modules must produce identical thumbnail pixels");
    assert!(pixel_digests[0].starts_with("ok "), "{pixel_digests:?}");
    // Same for the new input formats: per fixture the Node and Python thumbnails decode to the same pixels.
    assert_eq!(format_digests.len(), 6);
    let (node, python) = format_digests.split_at(3);
    assert_eq!(node, python, "the Node and Python modules must produce identical thumbnail pixels for JPEG, GIF and WebP");
}
