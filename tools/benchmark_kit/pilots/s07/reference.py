#!/usr/bin/env python3
"""Public S07 independent journal reference, no application or Worker."""
from __future__ import annotations

import argparse
from dataclasses import dataclass, field
import json
from pathlib import Path
import re

PHASES = ("initial", "change1", "change2")
MODES = ("native", "integration")
FIELDS = {
    "create": {"application_id", "steps"}, "review": {"application_id", "step_id", "review_id", "reviewer"},
    "reassign": {"application_id", "step_id", "reviewer"}, "read_application": {"application_id"},
    "read_reviews": {"application_id"}, "advance_clock": {"ticks"}, "restart": set(), "resume_due": {"application_id"},
}
HARNESS = {"advance_clock", "restart", "resume_due"}
STATUS = {"CREATED": 201, "REVIEWED": 201, "REASSIGNED": 200, "REPLAYED": 200, "READ_APPLICATION": 200,
          "READ_REVIEWS": 200, "NOT_FOUND": 404, "STATE_CONFLICT": 409, "ASSIGNMENT_MISMATCH": 409,
          "UNSUPPORTED_OPERATION": 405, "CLOCK_ADVANCED": None, "RESTARTED": None, "RESUMED": None}


def exact(value, keys):
    if type(value) is not dict or value.keys() != keys:
        raise ValueError("unexpected public fixture fields")


def identifier(value):
    if type(value) is not str or re.fullmatch(r"[A-Za-z0-9_-]+", value) is None:
        raise ValueError("invalid fixture identifier")
    return value


def tick(value):
    if type(value) is not int or not 0 <= value <= 2**53 - 1:
        raise ValueError("invalid logical tick")
    return value


def read_json(path):
    def pairs(items):
        result = {}
        for key, value in items:
            if key in result:
                raise ValueError("duplicate fixture key")
            result[key] = value
        return result
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=pairs)


@dataclass
class Step:
    key: str
    reviewer: str
    due: int
    review_id: str | None = None
    resumed: bool = False

    def view(self):
        return {"step_id": self.key, "reviewer": self.reviewer, "due_tick": self.due,
                "completed": self.review_id is not None, "review_id": self.review_id, "resumed": self.resumed}


@dataclass
class Application:
    key: str
    original: tuple
    steps: dict[str, Step]
    history: list[tuple] = field(default_factory=list)
    events: int = 1

    def step_views(self):
        return [step.view() for _, step in sorted(self.steps.items())]

    def view(self):
        return {"application_id": self.key, "state": "CONFIRMED" if len(self.history) == 2 else "PENDING",
                "completed_reviews": len(self.history), "steps": self.step_views(),
                "history": [{"review_id": rid, "step_id": step, "reviewer": label, "order": i+1}
                            for i, (rid, step, label) in enumerate(self.history)], "event_count": self.events}


class Journal:
    def __init__(self, phase, clock):
        self.phase, self.clock = phase, clock
        self.events: list[dict] = []
        self.apps: dict[str, Application] = {}

    def apply_event(self, event):
        key, kind = event["application_id"], event["kind"]
        if kind == "created":
            original = tuple(tuple(step) for step in event["steps"])
            assert key not in self.apps
            self.apps[key] = Application(key, original, {s[0]: Step(*s) for s in original})
            return
        app = self.apps[key]
        step = app.steps[event["step_id"]]
        if kind == "reviewed":
            assert step.review_id is None and event["reviewer"] == step.reviewer
            assert all(row[0] != event["review_id"] for row in app.history)
            step.review_id = event["review_id"]
            app.history.append((step.review_id, step.key, step.reviewer))
        elif kind == "reassigned":
            assert step.review_id is None and step.reviewer != event["reviewer"]
            step.reviewer = event["reviewer"]
        elif kind == "resumed":
            assert step.review_id is None and not step.resumed and step.due <= event["clock"]
            step.resumed = True
        else:
            raise ValueError("unknown committed event")
        app.events += 1

    def append(self, event):
        self.apply_event(event)
        self.events.append(event)

    def restart(self):
        # Pure fixture replay through serialization, never a real durable store.
        durable = json.dumps(self.events, separators=(",", ":"))
        self.apps = {}
        self.events = json.loads(durable)
        for event in self.events:
            self.apply_event(event)

    def create(self, key, steps):
        if type(steps) is not list or len(steps) != 2:
            raise ValueError("exactly two fixture review steps required")
        body = []
        for step in steps:
            exact(step, {"step_id", "reviewer", "due_tick"})
            body.append((identifier(step["step_id"]), identifier(step["reviewer"]), tick(step["due_tick"])))
        if len({row[0] for row in body}) != 2:
            raise ValueError("duplicate fixture step id")
        if key in self.apps:
            app = self.apps[key]
            return ("REPLAYED", app) if app.original == tuple(body) else ("STATE_CONFLICT", None)
        self.append({"kind": "created", "application_id": key, "steps": body})
        return "CREATED", self.apps[key]

    def review(self, app, step_id, review_id, reviewer):
        if app is None:
            return "NOT_FOUND", None, None
        for recorded in app.history:
            if recorded[0] == review_id:
                return ("REPLAYED", app, review_id) if recorded == (review_id, step_id, reviewer) else ("STATE_CONFLICT", None, None)
        step = app.steps.get(step_id)
        if step is None:
            return "NOT_FOUND", None, None
        if step.review_id is not None:
            return "STATE_CONFLICT", None, None
        if step.reviewer != reviewer:
            return "ASSIGNMENT_MISMATCH", None, None
        self.append({"kind": "reviewed", "application_id": app.key, "step_id": step_id, "review_id": review_id, "reviewer": reviewer})
        return "REVIEWED", app, review_id

    def reassign(self, app, step_id, reviewer):
        if self.phase == "initial":
            return "UNSUPPORTED_OPERATION", None
        if app is None or step_id not in app.steps:
            return "NOT_FOUND", None
        step = app.steps[step_id]
        if step.review_id is not None:
            return "STATE_CONFLICT", None
        if step.reviewer == reviewer:
            return "REPLAYED", app
        self.append({"kind": "reassigned", "application_id": app.key, "step_id": step_id, "reviewer": reviewer})
        return "REASSIGNED", app

    def resume(self, app):
        if self.phase != "change2":
            return "UNSUPPORTED_OPERATION", None, None
        if app is None:
            return "NOT_FOUND", None, None
        steps = []
        for key, step in sorted(app.steps.items()):
            if step.review_id is None and not step.resumed and step.due <= self.clock:
                self.append({"kind": "resumed", "application_id": app.key, "step_id": key, "clock": self.clock})
                steps.append(key)
        return "RESUMED", app, steps

    def command(self, op):
        kind = op.get("kind") if type(op) is dict else None
        if type(kind) is not str or kind not in FIELDS:
            raise ValueError("invalid fixture action")
        exact(op, FIELDS[kind] | {"kind", "request_id"})
        rid = identifier(op["request_id"])
        app = reviews = review_id = resumed = None
        if kind == "advance_clock":
            self.clock = tick(self.clock + tick(op["ticks"]))
            code = "CLOCK_ADVANCED"
        elif kind == "restart":
            if self.phase == "change2":
                self.restart()
                code = "RESTARTED"
            else:
                code = "UNSUPPORTED_OPERATION"
        else:
            key = identifier(op["application_id"])
            current = self.apps.get(key)
            if kind == "create":
                code, app = self.create(key, op["steps"])
            elif kind == "review":
                code, app, review_id = self.review(current, identifier(op["step_id"]), identifier(op["review_id"]), identifier(op["reviewer"]))
            elif kind == "reassign":
                code, app = self.reassign(current, identifier(op["step_id"]), identifier(op["reviewer"]))
            elif kind == "resume_due":
                code, app, resumed = self.resume(current)
            elif kind == "read_application":
                code, app = ("READ_APPLICATION", current) if current is not None else ("NOT_FOUND", None)
            else:
                code, reviews = ("READ_REVIEWS", current.step_views()) if current is not None else ("NOT_FOUND", None)
        return {"request_id": rid, "code": code, "application": None if app is None else app.view(),
                "reviews": reviews, "review_id": review_id, "resumed_steps": resumed, "http_status": None}


def reference(pack, modes=MODES):
    exact(pack, {"schema_version", "cases"})
    if type(pack["schema_version"]) is not int or pack["schema_version"] != 1 or type(pack["cases"]) is not list:
        raise ValueError("invalid fixture pack")
    if not modes or len(set(modes)) != len(modes) or any(mode not in MODES for mode in modes):
        raise ValueError("invalid fixture mode")
    out, seen = [], set()
    for case in pack["cases"]:
        exact(case, {"case_id", "phase", "clock_start", "operations"})
        key, phase = identifier(case["case_id"]), case["phase"]
        if phase not in PHASES or (phase, key) in seen or type(case["operations"]) is not list:
            raise ValueError("invalid fixture case")
        seen.add((phase, key))
        journal, observations, requests = Journal(phase, tick(case["clock_start"])), [], set()
        for op in case["operations"]:
            row = journal.command(op)
            if row["request_id"] in requests:
                raise ValueError("duplicate fixture request id")
            requests.add(row["request_id"])
            observations.append((op["kind"], row))
        for mode in modes:
            out.append({"case_id": key, "phase": phase, "mode": mode, "observations": [
                {**row, "http_status": STATUS[row["code"]] if mode == "integration" and kind not in HARNESS else None}
                for kind, row in observations]})
    return {"schema_version": 1, "cases": out}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--mode", choices=("both", *MODES), default="both")
    args = parser.parse_args()
    print(json.dumps(reference(read_json(args.input), MODES if args.mode == "both" else (args.mode,)), indent=2))


if __name__ == "__main__":
    main()
