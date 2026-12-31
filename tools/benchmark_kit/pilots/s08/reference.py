#!/usr/bin/env python3
"""Independent public S08 reviewer reference, not an AIP or HTTP implementation.

The reference consumes only the public, well-formed input specification. It
never reads the example expected output or comparator, and never calls an app.
"""
from __future__ import annotations

import argparse
from collections import defaultdict
from dataclasses import dataclass, replace
from datetime import date, datetime, timedelta, timezone
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import re
from zoneinfo import ZoneInfo

PHASES = ("initial", "change1", "change2")
MODES = ("native", "integration")
FIELDS = {
    "ingest": {"id", "station", "event_time", "weight_grams"},
    "refresh": set(), "read": {"day"},
    "adjust": {"id", "record_id", "delta_grams"},
    "configure": {"interval_seconds"}, "advance_clock": {"seconds"},
}
STATUS = {
    "INGESTED": 201, "REFRESHED": 200, "READ": 200, "ADJUSTED": 201,
    "CONFIGURED": 200, "DUPLICATE_ID": 409, "NOT_FOUND": 404,
    "NEGATIVE_WEIGHT": 422, "UNSUPPORTED_OPERATION": 405, "CLOCK_ADVANCED": None,
}


def zone_from_pin(path: Path, digest: str) -> ZoneInfo:
    raw = path.read_bytes()
    if sha256(raw).hexdigest() != digest:
        raise ValueError("timezone file SHA256 mismatch")
    return ZoneInfo.from_file(BytesIO(raw), key="America/New_York")


def exact_keys(value, fields):
    if type(value) is not dict or value.keys() != fields:
        raise ValueError("unexpected public input fields")


def identifier(value):
    if type(value) is not str or re.fullmatch(r"[A-Za-z0-9_-]+", value) is None:
        raise ValueError("invalid fixture identifier")
    return value


def whole(value, low, high=None):
    if type(value) is not int or value < low or (high is not None and value > high):
        raise ValueError("invalid fixture integer")
    return value


def instant(value):
    if type(value) is not str or re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z", value) is None:
        raise ValueError("invalid fixture UTC instant")
    return datetime.fromisoformat(value[:-1] + "+00:00")


def calendar_day(value):
    if value is None:
        return None
    if type(value) is not str or re.fullmatch(r"\d{4}-\d{2}-\d{2}", value) is None:
        raise ValueError("invalid fixture day")
    return date.fromisoformat(value)


@dataclass(frozen=True)
class Record:
    station: str
    event_time: datetime
    grams: int


class Dashboard:
    def __init__(self, phase, start, ny):
        self.phase = phase
        self.zone = timezone.utc if phase == "initial" else ny
        self.clock = start
        # Public pilot assumption: initial empty snapshot is materialized at
        # the declared case start, so last_refresh has a defined initial time.
        self.last_refresh = start
        self.interval = 60
        self.records: dict[str, Record] = {}
        self.adjustments: set[str] = set()
        self.snapshot: tuple[Record, ...] = ()

    def refresh(self):
        # Record values are immutable; the next write cannot mutate a snapshot.
        self.snapshot = tuple(self.records.values())
        self.last_refresh = self.clock

    def read(self, day):
        if self.phase == "change2" and self.clock >= self.last_refresh + timedelta(seconds=self.interval):
            self.refresh()
        totals = defaultdict(lambda: [0, 0])
        for record in self.snapshot:
            if day is None or record.event_time.astimezone(self.zone).date() == day:
                totals[record.station][0] += 1
                totals[record.station][1] += record.grams
        return [{"station": station, "count": count, "weight_grams": whole(grams, 0, 1_000_000_000)}
                for station, (count, grams) in sorted(totals.items())]

    def apply(self, operation):
        kind = operation.get("kind") if type(operation) is dict else None
        if type(kind) is not str or kind not in FIELDS:
            raise ValueError("invalid fixture operation")
        exact_keys(operation, FIELDS[kind] | {"kind", "request_id"})
        identifier(operation["request_id"])
        if kind == "ingest":
            key = identifier(operation["id"])
            record = Record(identifier(operation["station"]), instant(operation["event_time"]),
                            whole(operation["weight_grams"], 1, 1_000_000))
            if key in self.records:
                return "DUPLICATE_ID", None
            self.records[key] = record
            return "INGESTED", None
        if kind == "refresh":
            self.refresh()
            return "REFRESHED", None
        if kind == "read":
            return "READ", self.read(calendar_day(operation["day"]))
        if kind == "advance_clock":
            self.clock += timedelta(seconds=whole(operation["seconds"], 0))
            return "CLOCK_ADVANCED", None
        if kind == "configure":
            interval = whole(operation["interval_seconds"], 1, 3600)
            if self.phase != "change2":
                return "UNSUPPORTED_OPERATION", None
            self.interval = interval
            return "CONFIGURED", None
        key = identifier(operation["id"])
        record_id = identifier(operation["record_id"])
        delta = whole(operation["delta_grams"], -1_000_000, 1_000_000)
        if delta == 0:
            raise ValueError("zero fixture adjustment")
        if self.phase != "change2":
            return "UNSUPPORTED_OPERATION", None
        if key in self.adjustments:
            return "DUPLICATE_ID", None
        record = self.records.get(record_id)
        if record is None:
            return "NOT_FOUND", None
        if record.grams + delta < 0:
            return "NEGATIVE_WEIGHT", None
        # Only committed adjustments own an adjustment id; a refused attempt
        # changed neither weight nor identity state.
        self.records[record_id] = replace(record, grams=record.grams + delta)
        self.adjustments.add(key)
        return "ADJUSTED", None


def reference(pack, ny, modes=MODES):
    exact_keys(pack, {"schema_version", "cases"})
    if type(pack["schema_version"]) is not int or pack["schema_version"] != 1 or type(pack["cases"]) is not list:
        raise ValueError("invalid public input pack")
    if not modes or len(set(modes)) != len(modes) or any(mode not in MODES for mode in modes):
        raise ValueError("unknown reference mode")
    out, seen = [], set()
    for case in pack["cases"]:
        exact_keys(case, {"case_id", "phase", "clock_start", "operations"})
        key = identifier(case["case_id"])
        phase = case["phase"]
        if phase not in PHASES or (phase, key) in seen or type(case["operations"]) is not list:
            raise ValueError("invalid or duplicate fixture case")
        seen.add((phase, key))
        board, observations, requests = Dashboard(phase, instant(case["clock_start"]), ny), [], set()
        for op in case["operations"]:
            code, groups = board.apply(op)
            rid = op["request_id"]
            if rid in requests:
                raise ValueError("duplicate fixture request id")
            requests.add(rid)
            observations.append((rid, code, groups))
        for mode in modes:
            out.append({"case_id": key, "phase": phase, "mode": mode,
                        "observations": [{"request_id": rid, "code": code, "groups": groups,
                                          "http_status": STATUS[code] if mode == "integration" else None}
                                         for rid, code, groups in observations]})
    return {"schema_version": 1, "cases": out}


def strict_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate public input key")
        result[key] = value
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--zoneinfo", type=Path, required=True, help="reviewer-approved America/New_York TZif")
    parser.add_argument("--zone-sha256", required=True)
    parser.add_argument("--mode", choices=(*MODES, "both"), default="both")
    args = parser.parse_args()
    zone = zone_from_pin(args.zoneinfo, args.zone_sha256)
    pack = json.loads(args.input.read_text(encoding="utf-8"), object_pairs_hook=strict_object)
    print(json.dumps(reference(pack, zone, MODES if args.mode == "both" else (args.mode,)), indent=2))


if __name__ == "__main__":
    main()
