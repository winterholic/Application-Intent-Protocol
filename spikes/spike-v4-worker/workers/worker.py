# AIP 확장 worker(Python). 서버와 stdin/stdout JSON 줄로만 통신한다. DB 연결 정보는 받지 않는다.
import asyncio, importlib.util, inspect, json, os, sys

MAX_FRAME_BYTES = 1024 * 1024
# Extension ABI major this worker implements (product/MANAGED-EXECUTION.md "확장 ABI"). A module may declare the ABI it needs with
# `AIP_ABI = 1`; a module without the declaration was written for ABI 1. Within one major the surface only grows.
ABI = 1
ABI_UNSUPPORTED = "WIRE.EXTENSION_ABI_UNSUPPORTED"

ext_dir = sys.argv[1]
pending = {}
seq = 0
protocol_failed = False


def encode(m):
    # Strict UTF-8 rejects lone surrogates regardless of stdout's configured error handler.
    return (json.dumps(m, ensure_ascii=False, allow_nan=False, separators=(",", ":")) + "\n").encode("utf-8")


def write_frame(frame):
    # Once the host protocol has failed, asyncio.run cancels pending invocations
    # during shutdown. Those cancellations are not extension outcomes: the host
    # must observe the worker failure rather than a synthetic completion frame.
    if protocol_failed:
        return
    sys.stdout.buffer.write(frame)
    sys.stdout.buffer.flush()


def send(m):
    write_frame(encode(m))


def send_error(invoke, error):
    # Fall back only for serialization, never retry an uncertain pipe write.
    try:
        frame = encode({"type": "done", "invoke": invoke, "error": error})
    except (TypeError, ValueError, RecursionError, OverflowError):
        frame = encode({"type": "done", "invoke": invoke,
                        "error": {"code": "WIRE.EXTENSION_ERROR", "message": "extension exception"}})
    write_frame(frame)


class AipError(Exception):
    def __init__(self, code, after_ms=None, app_code=None, message=None):
        super().__init__(code)
        self.code = code
        self.after_ms = after_ms
        self.app_code = app_code
        self.message = message


class AbiUnsupported(Exception):
    """Raised by the worker itself; an extension raising an AipError with the same code is an ordinary error."""


class Data:
    def __init__(self, ctx):
        self.ctx = ctx

    async def aggregate(self, res, name, inp):
        return await self.ctx.call("aggregate", f"{res}.{name}", inp)

    async def apply(self, res, name, ids, key=None, values=None, expect=None, input=None):
        inp = {"ids": [str(i) for i in ids]}
        if key is not None:
            inp["key"] = key
        # A patch transition (write extensions): the caller's values and the current values the row is expected to hold.
        if values is not None:
            inp["values"] = values
        if expect is not None:
            inp["expect"] = expect
        # A transition with an `input { ... }` block: the amounts it adds or subtracts (the server computes on the locked row).
        if input is not None:
            inp["input"] = input
        return await self.ctx.call("apply", f"{res}.{name}", inp)

    # durable job과 MySQL 쓰기 확장: 공개된 create(expose create)로 새 행 하나를 만들고 id를 돌려준다. key는 effect 장부에 남는다.
    async def create(self, res, values, key=None):
        out = await self.ctx.call("create", res, {"values": values, "key": key})
        created = out.get("created") or []
        return created[0].get("id") if created else None

    # durable job과 MySQL 쓰기 확장: 공개 read 요청을 호출자(job 주체)의 정책으로 실행한다.
    async def read(self, query):
        return await self.ctx.call("read", query.get("read") if isinstance(query, dict) else None, query)


class HostStream:
    """Pull-based async iterator over a host-owned outbound stream (op http_stream or model_stream).

    Each step is one ctx call, so the provider connection is read only as fast as the extension consumes it. `summary` is set when the stream
    ends normally; leaving the loop early (or `await it.aclose()`) closes the provider request."""

    def __init__(self, ctx, op, name, opening):
        self._ctx, self._op, self._name, self._opening = ctx, op, name, opening
        self._handle = None
        self._finished = False
        self.summary = None

    def __aiter__(self):
        return self

    async def __anext__(self):
        if self._finished:
            raise StopAsyncIteration
        if self._handle is None:
            self._handle = (await self._ctx.call(self._op, self._name, {"action": "open", **self._opening}))["handle"]
        step = await self._ctx.call(self._op, self._name, {"action": "next", "handle": self._handle})
        if step.get("done"):
            self._finished = True
            self.summary = step.get("summary")
            raise StopAsyncIteration
        return step["chunk"]

    async def aclose(self):
        if self._handle is not None and not self._finished:
            self._finished = True
            try:
                await self._ctx.call(self._op, self._name, {"action": "close", "handle": self._handle})
            except AipError:
                pass


class Http:
    def __init__(self, ctx): self.ctx = ctx
    async def call(self, name, inp, key=None): return await self.ctx.call("http", name, {"input": inp, "key": key})
    # `operation stream` with `access http.<name>`: the named stream endpoint as an async iterator of provider frames.
    def stream(self, name, inp, key=None): return HostStream(self.ctx, "http_stream", name, {"input": inp, "key": key})


class Model:
    def __init__(self, ctx): self.ctx = ctx
    # `operation stream` with `access model.<name>`: a typed model call. Yields {"type": "text", "text": ...} frames; `.summary` carries the usage.
    def stream(self, name, request, key=None): return HostStream(self.ctx, "model_stream", name, {"request": request, "key": key})


class Stream:
    def __init__(self, ctx): self.ctx = ctx
    # `operation stream`: hand one typed chunk to the caller. Returns when the caller's connection took the frame; raises AipError
    # (code WIRE.STREAM_CANCELLED, ...) when the caller is gone, the grant was revoked or a limit ended the stream.
    async def emit(self, chunk): return await self.ctx.call("stream", "emit", {"chunk": chunk})

# durable job 전용: 업무 데이터의 구독자 URL로 서명한 이벤트를 보낸다(access http.<name>, 서버 설정 outbound_webhooks).
class Webhooks:
    def __init__(self, ctx): self.ctx = ctx
    async def deliver(self, name, url, payload, key): return await self.ctx.call("http", name, {"input": payload, "key": key, "url": url})

class Files:
    def __init__(self, ctx): self.ctx = ctx
    async def put(self, bucket, inp, key=None): return await self.ctx.call("files", bucket, {**inp, "action": "put", "key": key})
    async def get(self, bucket, id): return await self.ctx.call("files", bucket, {"action": "get", "id": id})

class Events:
    def __init__(self, ctx): self.ctx = ctx
    async def publish(self, stream, key, payload): return await self.ctx.call("events", stream, {"key": key, "payload": payload})

class Messages:
    def __init__(self, ctx): self.ctx = ctx
    async def publish(self, queue, payload, key): return await self.ctx.call("messages", queue, {"payload": payload, "key": key})

class Jobs:
    def __init__(self, ctx): self.ctx = ctx
    async def run(self, name, inp, key): return await self.ctx.call("jobs", name, {"input": inp, "key": key})

def _flag(inp, compensate, key=None):
    # A durable job names every write with a stable `key`, which the server journals.
    if compensate:
        inp["compensate"] = True
    if key is not None:
        inp["key"] = key
    return inp

class Mongo:
    def __init__(self, ctx): self.ctx = ctx
    async def find(self, collection, filter=None, projection=None, limit=None):
        inp = {"command": "find", "filter": filter or {}}
        if projection is not None: inp["projection"] = projection
        if limit is not None: inp["limit"] = limit
        res = await self.ctx.call("mongo", collection, inp)
        return res.get("docs", []) if isinstance(res, dict) else res
    async def find_one(self, collection, filter=None, projection=None):
        inp = {"command": "find_one", "filter": filter or {}}
        if projection is not None: inp["projection"] = projection
        res = await self.ctx.call("mongo", collection, inp)
        return res.get("doc") if isinstance(res, dict) else res
    async def count_documents(self, collection, filter=None):
        res = await self.ctx.call("mongo", collection, {"command": "count_documents", "filter": filter or {}})
        return res.get("count", 0) if isinstance(res, dict) else res
    # Writes (write extensions and durable jobs, `access mongo.<collection>`; a job passes key=... and has no saga). compensate=True keeps a way back: if the relational commit does not
    # happen the server undoes the write (insert: delete; upsert: delete or restore the old document; delete: insert it back).
    async def insert_one(self, collection, document, compensate=False, key=None):
        res = await self.ctx.call("mongo", collection, _flag({"command": "insert_one", "document": document}, compensate, key))
        return res.get("inserted_id")
    async def update_one(self, collection, filter, update, upsert=False, compensate=False, key=None):
        return await self.ctx.call("mongo", collection, _flag({"command": "update_one", "filter": filter, "update": update, "upsert": upsert}, compensate, key))
    async def find_one_and_update(self, collection, filter, update, upsert=False, compensate=False, key=None):
        res = await self.ctx.call("mongo", collection, _flag({"command": "find_one_and_update", "filter": filter, "update": update, "upsert": upsert}, compensate, key))
        return res.get("doc")
    async def delete_one(self, collection, filter, compensate=False, key=None):
        res = await self.ctx.call("mongo", collection, _flag({"command": "delete_one", "filter": filter}, compensate, key))
        return res.get("deleted", 0)

class Redis:
    def __init__(self, ctx): self.ctx = ctx
    async def get(self, key):
        res = await self.ctx.call("redis", key, {"command": "get"})
        return res.get("value") if isinstance(res, dict) else res
    async def hgetall(self, key):
        res = await self.ctx.call("redis", key, {"command": "hgetall"})
        return res.get("value") if isinstance(res, dict) else res
    async def exists(self, key):
        res = await self.ctx.call("redis", key, {"command": "exists"})
        return res.get("exists") if isinstance(res, dict) else False
    async def mget(self, keys):
        return await self.ctx.call("redis", keys[0] if keys else "", {"command": "mget", "keys": keys})
    async def lrange(self, key, start=0, stop=-1):
        res = await self.ctx.call("redis", key, {"command": "lrange", "start": start, "stop": stop})
        return res.get("values", [])
    async def replace_hash_ex(self, key, fields, ttl_seconds, effect_key=None):
        res = await self.ctx.call("redis", key, _flag({"command": "replace_hash_ex", "fields": fields, "ttl_seconds": ttl_seconds}, False, effect_key))
        return res.get("replaced", 0)
    # Writes (write extensions and durable jobs, `access redis "<key or prefix:*>"`; a job passes effect_key=...; replace_hash_ex and the TTL helpers take effect_key). Every key lives at most ttl_seconds (1 .. 30 days).
    async def set_ex(self, key, value, ttl_seconds, compensate=False, effect_key=None):
        await self.ctx.call("redis", key, _flag({"command": "set_ex", "value": value, "ttl_seconds": ttl_seconds}, compensate, effect_key))
    async def set_nx_ex(self, key, value, ttl_seconds, compensate=False, effect_key=None):
        res = await self.ctx.call("redis", key, _flag({"command": "set_nx_ex", "value": value, "ttl_seconds": ttl_seconds}, compensate, effect_key))
        return res.get("set", False)
    async def delete(self, key, compensate=False, effect_key=None):
        res = await self.ctx.call("redis", key, _flag({"command": "del"}, compensate, effect_key))
        return res.get("deleted", 0)
    async def getdel(self, key, compensate=False, effect_key=None):
        res = await self.ctx.call("redis", key, _flag({"command": "getdel"}, compensate, effect_key))
        return res.get("value")
    async def incr_expire(self, key, ttl_seconds, effect_key=None):
        res = await self.ctx.call("redis", key, _flag({"command": "incr_expire", "ttl_seconds": ttl_seconds}, False, effect_key))
        return res.get("value")
    async def expire(self, key, ttl_seconds, effect_key=None):
        res = await self.ctx.call("redis", key, _flag({"command": "expire", "ttl_seconds": ttl_seconds}, False, effect_key))
        return res.get("applied", False)
    async def push_trim_expire(self, key, value, max_len, ttl_seconds, effect_key=None):
        await self.ctx.call("redis", key, _flag({"command": "push_trim_expire", "value": value, "max_len": max_len, "ttl_seconds": ttl_seconds}, False, effect_key))

class Ctx:
    def __init__(self, token, job=None, actor=None):
        self.token = token
        # 이 worker가 구현한 확장 ABI major. 확장은 `ctx.abi`로 기능을 가려 쓸 수 있다.
        self.abi = ABI
        # durable job 전용: 실행 id와 몇 번째 시도인지(1부터). job이 아니면 None이다.
        self.job = job
        # 호출자: 서버가 검증한 세션의 actor id(`{"id": ...}`), actor가 없으면 None. 읽기 전용 정보이며 권한을 늘리지 않는다(실험적).
        self.actor = actor
        self.data = Data(self)
        self.http = Http(self)
        self.model = Model(self)
        self.stream = Stream(self)
        self.webhooks = Webhooks(self)
        self.files = Files(self)
        self.events = Events(self)
        self.jobs = Jobs(self)
        self.messages = Messages(self)
        self.mongo = Mongo(self)
        self.redis = Redis(self)

    # durable job 전용: `raise ctx.retry_later("이유")`로 같은 job을 backoff 뒤 다시 시도하게 한다.
    # `after_ms`를 주면 기본 backoff 대신 그 시간(서버가 1초~1시간으로 맞춘다) 뒤에 다시 시도한다.
    def retry_later(self, reason=None, after_ms=None):
        return AipError("WIRE.RETRY_LATER", after_ms)

    # 쓰기 확장: `raise ctx.reject("INSUFFICIENT_STOCK", "재고가 부족합니다")`는 업무상 거절이다. 서버가 쓴 것을 모두 되돌리고 호출자에게
    # WIRE.EXTENSION_REJECTED와 이 코드·메시지를 돌려준다. 코드는 대문자·숫자·밑줄 48자 이하, 메시지는 200자 이하(서버가 검사한다).
    # 코드 버그로 난 예외는 이 경로가 아니고 WIRE.EXTENSION_ERROR로 남는다.
    def reject(self, app_code, message=None):
        text = app_code if message is None else message
        # Do not invoke application conversion callbacks or turn arbitrary
        # object contents into user-facing business rejection metadata.
        if type(app_code) is not str or type(text) is not str:
            return AipError("WIRE.EXTENSION_ERROR")
        return AipError("WIRE.EXTENSION_REJECTED", app_code=app_code, message=text)

    async def call(self, op, name, inp, **extra):
        global seq
        seq += 1
        fut = asyncio.get_running_loop().create_future()
        call_id = seq
        pending[call_id] = fut
        try:
            send({"type": "call", "call": call_id, "token": self.token, "op": op, "name": name, "input": inp, **extra})
            return await fut
        finally:
            pending.pop(call_id, None)


modules = {}


def load(mod):
    # Node의 import처럼 worker 수명 동안 한 번만 실행한다. 모듈 전역 상태는 호출 사이에 남는다.
    if mod not in modules:
        spec = importlib.util.spec_from_file_location(mod, os.path.join(ext_dir, f"{mod}.py"))
        m = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(m)
        modules[mod] = m
    return modules[mod]


async def run_invoke(m):
    mod, fn = m["impl"].split(".")
    try:
        module = load(mod)
        # Fail closed before the function runs: a module that asks for a newer ABI (or declares a malformed one) must not execute.
        if hasattr(module, "AIP_ABI"):
            declared = module.AIP_ABI
            if type(declared) is not int or declared < 1 or declared > ABI:
                raise AbiUnsupported()
        out = getattr(module, fn)(m["input"], Ctx(m["token"], m.get("job"), m.get("actor")))
        if inspect.isawaitable(out):
            out = await out
        send({"type": "done", "invoke": m["invoke"], "output": out})
    except asyncio.CancelledError:
        # A self-cancelled extension is not a confirmed job cancellation.
        # Report a generic failure; the host still decides the effect outcome.
        send_error(m["invoke"], {"code": "WIRE.EXTENSION_ERROR", "message": "extension exception"})
    except AbiUnsupported:
        send_error(m["invoke"], {"code": ABI_UNSUPPORTED, "message": "extension ABI unsupported"})
    except AipError as e:
        # Only native scalar metadata belongs in the error envelope. A
        # malformed exception must not escape this handler or delay the host.
        try:
            code = e.code
            if type(code) is not str or code == ABI_UNSUPPORTED:
                raise ValueError("invalid error code")
            error = {"code": code, "message": code}
            if code == "WIRE.EXTENSION_REJECTED":
                app_code, message = e.app_code, e.message
                if type(app_code) is not str or type(message) is not str:
                    raise ValueError("invalid rejection metadata")
                error["appCode"] = app_code
                error["message"] = message
            if code == "WIRE.RETRY_LATER":
                after_ms = e.after_ms
                if type(after_ms) is int and 0 <= after_ms <= 9007199254740991:
                    error["afterMs"] = after_ms
        except (Exception, asyncio.CancelledError):
            error = {"code": "WIRE.EXTENSION_ERROR", "message": "extension exception"}
        send_error(m["invoke"], error)
    except Exception as e:  # noqa: BLE001 확장 코드의 모든 실패를 서버에 보고한다
        try:
            message = str(e)
        except Exception:
            message = "extension exception"
        send_error(m["invoke"], {"code": "WIRE.EXTENSION_ERROR", "message": message})


async def main():
    global protocol_failed
    loop = asyncio.get_running_loop()
    # StreamReader's limit counts bytes before `\n`; the host frame cap includes it.
    reader = asyncio.StreamReader(limit=MAX_FRAME_BYTES - 1)
    await loop.connect_read_pipe(lambda: asyncio.StreamReaderProtocol(reader), sys.stdin)
    try:
        while line := await reader.readline():
            m = json.loads(line)
            if m["type"] == "reply":
                fut = pending.pop(m["call"], None)
                # 확장이 기다리던 ctx 작업을 취소했으면 응답을 버린다(r6 F04). 서버 쪽 작업은 이미 끝났다.
                if fut is None or fut.done():
                    continue
                # A matched host reply has a present value (including
                # JSON null) or an error with a nonempty native code. Do not
                # turn malformed/contradictory replies into catchable outcomes.
                has_value, has_error = "value" in m, "error" in m
                if has_value == has_error or (has_error and (
                        type(m["error"]) is not dict or type(m["error"].get("code")) is not str
                        or not m["error"]["code"])):
                    raise ValueError("invalid matched host reply")
                if has_error:
                    fut.set_exception(AipError(m["error"]["code"]))
                else:
                    fut.set_result(m["value"])
            elif m["type"] == "invoke":
                asyncio.create_task(run_invoke(m))
            else:
                # The host sends only `invoke` and `reply`. Anything else is a host this worker does not understand: fail closed.
                raise ValueError("unknown host frame type")
    except Exception:
        # Record a fatal protocol error before asyncio.run tears down tasks.
        # A self-cancelled extension in an open session still reports failure.
        protocol_failed = True
        raise


asyncio.run(main())
