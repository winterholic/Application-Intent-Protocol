"""Python side of the OPS-06 wire-parity test (`sdk-parity-wire.test.mjs`).

Runs every scenario against the loopback server the Node test started and prints one JSON object
`{scenario: {"result": ...} | {"error": {...}}}`. The Node test runs the same scenarios through the TypeScript SDK against the
same canned replies and compares the recorded requests and the canonical results.
"""
import asyncio
import json
import os
import sys
import warnings

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))

from aip_sdk import AipError, WriteUnsettled, connect, created, extension_rejection  # noqa: E402

FP = "a" * 64
JOB = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d"
TOKEN = "parity-token"


def client(base, **options):
    return connect(base, TOKEN, FP, **options)


def error_of(exc):
    return {"code": getattr(exc, "code", type(exc).__name__), "retry": getattr(exc, "retry", None)}


def s_session(base):
    return client(base).session()


def s_read(base):
    return client(base).read({"read": "Item", "select": ["id", "title"], "limit": 2})


def s_base_url_trailing(base):
    c = client(base + "///")
    session = c.session()
    rows = c.read({"read": "Item", "select": ["id", "title"], "limit": 2})
    applied = c.apply({"apply": "Item.archive", "target": {"ids": [1]}}, key="prefix-archive-1")
    operation = c.operation("length", {"text": "ready"})
    job = c.jobs.status(JOB)
    head = c.events.head("equipment")
    stream = c.stream("feed", {"prompt": "hi"})
    chunks = list(stream)
    return {"session": session, "rows": rows, "applied": applied, "operation": operation,
            "job": job.get("state", job.get("status")), "head": head, "chunks": chunks, "result": stream.result}


def s_read_refused(base):
    try:
        client(base).read({"read": "Item", "select": ["id"]})
    except AipError as exc:
        return {"thrown": error_of(exc)}
    return {"thrown": None}


def s_read_contract_mismatch(base):
    try:
        client(base).read({"read": "Item", "select": ["id"]})
    except AipError as exc:
        return {"thrown": error_of(exc)}
    return {"thrown": None}


def s_aggregate(base):
    return client(base).aggregate("Item.count", {"scope": "all"})


def s_aggregate_decimal(base):
    return client(base).aggregate_decimal("Item.total")


def s_extension(base):
    return client(base).extension("Item.score", {"n": 3})


def s_apply(base):
    return client(base).apply({"apply": "Item.archive", "target": {"ids": [1]}}, key="k-apply")


def s_apply_rejected(base):
    return client(base).apply({"apply": "Item.archive", "target": {"ids": [1]}}, key="k-rej")


def s_create(base):
    return client(base).create("Item", {"title": "x"}, key="k-create")


def s_upsert(base):
    return client(base).upsert("Item", {"code": "sku", "title": "x"}, {}, key="k-upsert")


def s_operation(base):
    return client(base).operation("length", {"text": "hello"})


def s_stream(base):
    stream = client(base).stream("feed", {"prompt": "hi"})
    chunks = [chunk for chunk in stream]
    return {"chunks": chunks, "result": stream.result}


def s_stream_truncated(base):
    stream = client(base).stream("feed", {"prompt": "hi"})
    chunks = []
    try:
        for chunk in stream:
            chunks.append(chunk)
    except AipError as exc:
        return {"chunks": chunks, "thrown": error_of(exc)}
    return {"chunks": chunks, "thrown": None}


def s_stream_business_refusal(base):
    c = client(base)
    results = []

    def diagnostics(exc):
        return {"code": exc.code, "appCode": exc.app_code, "message": str(exc),
                "requestId": exc.request_id, "retry": exc.retry}

    def availability(stream):
        try:
            stream.result
        except AipError as exc:
            assert exc.code == "CLIENT.STREAM_UNFINISHED"
            return False
        return True

    async def consume_async():
        chunks = []
        refusal = None
        async with c.astream("feed", {"prompt": "hi"}) as stream:
            try:
                async for chunk in stream:
                    chunks.append(chunk)
            except AipError as exc:
                refusal = diagnostics(exc)
            return {"chunks": chunks, "refusal": refusal, "resultAvailable": availability(stream)}

    for i in range(4):
        if i % 2:
            results.append(asyncio.run(consume_async()))
        else:
            stream = c.stream("feed", {"prompt": "hi"})
            chunks = []
            refusal = None
            try:
                for chunk in stream:
                    chunks.append(chunk)
            except AipError as exc:
                refusal = diagnostics(exc)
            results.append({"chunks": chunks, "refusal": refusal, "resultAvailable": availability(stream)})
    return results


def s_jobs(base):
    c = client(base)
    enqueued = c.jobs.enqueue("notify", {"text": "hi"}, "job-key")
    status = c.jobs.status(JOB)
    signalled = c.jobs.signal(JOB, "approve", {"by": "ops"}, "sig-key")
    cancelled = c.jobs.cancel(JOB)
    result = c.jobs.result(JOB)
    return {"enqueued": [enqueued["id"], enqueued.get("state", enqueued.get("status"))],
            "status": status.get("state", status.get("status")),
            "signal": signalled.get("state", signalled.get("status")),
            "cancel": cancelled.get("state", cancelled.get("status")), "result": result}


def s_jobs_rejection(base):
    c = client(base)
    failed = c.jobs.status(JOB)
    try:
        c.jobs.status(JOB)
        untrusted = {"thrown": None}
    except AipError as exc:
        untrusted = {"thrown": error_of(exc)}
    return {"status": failed.get("state", failed.get("status")), "error": failed.get("error"), "rejection": failed.get("rejection"),
            "untrusted": untrusted}


def s_files(base):
    c = client(base)
    meta = c.files.put("reports", "a.txt", b"hello", "text/plain")
    data = c.files.get("file-1")
    return {"put": meta, "get": list(data), "delete": c.files.delete("file-1")}


def s_oauth(base):
    c = client(base)
    state = "A" * 43
    return {"begin": c.oauth.begin("acme"), "complete": c.oauth.complete(state, "code-1"), "status": c.oauth.status("acme"), "unlink": c.oauth.unlink("acme")}


def s_events(base):
    c = client(base)
    page = c.events.read("notifications", after="cursor/x", limit=10)
    return {"cursor": page["cursor"], "events": page["events"], "head": c.events.head("notifications")}


def s_privacy(base):
    p = client(base).privacy
    started = p.verify_start("contact_email", "a@example.com")
    p.verify_confirm("contact_email", "a@example.com", "123456")
    status = p.verify_status()
    p.consent_give("marketing", "v1")
    p.consent_withdraw("marketing", "v1")
    consents = p.consents()
    exported = p.export_data()
    got = p.get_export(JOB)
    erased = p.erase()
    erase_status = p.erase_status()
    return {"start": started["expires_in_secs"], "status": status, "consents": consents, "export": [exported["id"], exported["bytes"]],
            "get": got["export"], "erase": [erased["complete"], erased["request"]["state"]], "eraseStatus": erase_status["state"]}


def s_rag(base):
    r = client(base).rag
    return {"search": r.search("kb", "alpha", top_k=3, min_score=0.1), "answer": r.answer("kb", "what is first?"),
            "index": r.index("kb", "d1", "doc://d1", "alpha beta"), "delete": r.delete("kb", "d1")}


def s_messages(base):
    m = client(base).messages
    message = m.enqueue("mail", "k1", {"to": "a"}, delay_ms=0, max_deliveries=5)
    lease = m.claim("mail", "w1", lease_ms=30000)
    return {"enqueue": [message["id"], message["state"], message["maxDeliveries"]], "lease": lease,
            "ack": m.ack("mail", lease), "nack": m.nack("mail", lease, error="boom"),
            "dead": m.dead("mail", limit=10), "redrive": m.redrive("mail", JOB, max_deliveries=3)}


def s_messages_presence(base):
    m = client(base).messages

    def enqueue():
        return m.enqueue("equipment", "calibration-1", None)

    def claim():
        return m.claim("equipment", "inspector")

    def dead(cursor=None):
        return m.dead("equipment", limit=1, cursor=cursor)

    def refused(fn):
        try:
            fn()
        except AipError as exc:
            return {"code": exc.code, "requestId": exc.request_id}
        return None

    message = enqueue()
    bad_message = [refused(enqueue), refused(enqueue)]
    empty = claim()
    lease = claim()
    bad_claim = [refused(claim), refused(claim)]
    missing_payload = {k: v for k, v in lease.items() if k != "payload"}
    bad_input = [refused(lambda: m.ack("equipment", missing_payload)), refused(lambda: m.nack("equipment", missing_payload))]
    ack, nack = m.ack("equipment", lease), m.nack("equipment", lease)
    first = dead()
    last = dead(first["nextCursor"])
    bad_dead = [refused(dead), refused(dead), refused(dead)]
    return {"message": message, "empty": empty, "lease": lease, "ack": ack, "nack": nack, "first": first, "last": last,
            "badMessage": bad_message, "badClaim": bad_claim, "badInput": bad_input, "badDead": bad_dead}


def s_objects(base):
    o = client(base).objects
    signed = o.sign("PUT", size=5, content_type="text/plain")
    confirmed = o.confirm(JOB)
    started = o.multipart_start("text/plain")
    part = o.part(JOB, "up-1", 1, 5)
    done = o.complete(JOB, "up-1", [{"number": 1, "etag": "e1"}])
    aborted = o.abort(JOB, "up-1")
    return {"sign": signed, "confirm": confirmed, "start": started, "part": part, "complete": done, "abort": aborted}


def s_pending_recovery(base):
    c = client(base)
    result = c.apply({"apply": "Item.archive", "target": {"ids": [1]}}, key="k-pend", retries=2)
    return {"result": result, "pending": c.pending()}


def s_pending_unsettled(base):
    c = client(base)
    first = None
    try:
        c.apply({"apply": "Item.archive", "target": {"ids": [1]}}, key="k-lost", retries=0)
    except WriteUnsettled as exc:
        first = {"unsettled": True, "key": exc.key if hasattr(exc, "key") else None}
    pending_before = c.pending()
    second = None
    try:
        c.apply({"apply": "Item.archive", "target": {"ids": [1]}}, key="k-lost", retries=0)
    except WriteUnsettled:
        second = {"unsettled": True}
    settled = c.retry_pending()
    return {"first": first, "pendingBefore": pending_before, "second": second,
            "settled": [{"key": s["key"], "replayed": s.get("replayed")} for s in settled], "pendingAfter": c.pending()}


def s_bundle(base):
    return client(base).bundle([{"create": "Item", "values": {"title": "x"}}, {"apply": "Item.archive", "target": created(0)}], key="k-bundle")


def s_compose(base):
    return client(base).compose("Item", [1], [{"transition": "archive"}, {"create": "Log", "values": {"name": {"const": "x"}}}], key="k-compose")


def s_write_status(base):
    c = client(base)
    request = {"apply": "Item.archive", "target": {"ids": [1]}}
    missing = c.status(request, "k-stat")
    found = c.status(request, "k-stat")
    return {"missing": [missing["ok"], missing.get("code")], "found": [found["ok"], found.get("replayed")], "pending": c.pending()}


def s_jobs_wait(base):
    run = client(base).jobs.wait(JOB, timeout=5, interval=0.01)
    return {"id": run["id"], "status": run.get("state", run.get("status"))}


def s_tenant(base):
    c = client(base, tenant="42")
    c.read({"read": "Item", "select": ["id"]})
    c.apply({"apply": "Item.archive", "target": {"ids": [1]}}, key="k-ten")
    c.extension("Item.score", {"n": 3})
    c.operation("length", {"text": "hello"})
    c.jobs.status(JOB)
    return {"done": True}


def s_delegation(base):
    c = client(base, on_behalf_of="member-42")
    c.read({"read": "Item", "select": ["id"]})
    c.apply({"apply": "Item.archive", "target": {"ids": [1]}}, key="k-del")
    c.extension("Item.score", {"n": 3})
    c.jobs.enqueue("notify", {"text": "hi"}, "job-del")
    c.jobs.status(JOB)
    return {"done": True}


SCENARIOS = {
    "session": s_session, "read": s_read, "base-url-trailing": s_base_url_trailing, "read-refused": s_read_refused, "read-contract-mismatch": s_read_contract_mismatch,
    "aggregate": s_aggregate, "aggregate-decimal": s_aggregate_decimal, "extension": s_extension, "apply": s_apply,
    "apply-rejected": s_apply_rejected, "create": s_create, "upsert": s_upsert, "operation": s_operation, "stream": s_stream,
    "stream-truncated": s_stream_truncated, "stream-business-refusal": s_stream_business_refusal, "jobs": s_jobs, "jobs-rejection": s_jobs_rejection, "files": s_files, "events": s_events, "oauth": s_oauth, "privacy": s_privacy, "rag": s_rag,
    "messages": s_messages, "messages-presence": s_messages_presence, "objects": s_objects, "pending-recovery": s_pending_recovery, "pending-unsettled": s_pending_unsettled,
    "bundle": s_bundle, "compose": s_compose, "write-status": s_write_status, "jobs-wait": s_jobs_wait, "tenant": s_tenant, "delegation": s_delegation,
}


def main():
    base, only = sys.argv[1], sys.argv[2:]
    out = {}
    warnings.simplefilter("ignore")
    for name, fn in SCENARIOS.items():
        if only and name not in only:
            continue
        try:
            out[name] = {"result": fn(f"{base}/py/{name}")}
        except AipError as exc:
            out[name] = {"error": error_of(exc)}
        except Exception as exc:  # a harness defect must be visible, not look like a parity failure
            out[name] = {"harness": f"{type(exc).__name__}: {exc}"}
    json.dump(out, sys.stdout, sort_keys=True)


if __name__ == "__main__":
    main()
