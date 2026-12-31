#!/usr/bin/env python3
"""Public S02 reviewer reference: pure fictional reservation accounting only."""
from __future__ import annotations

import argparse
from collections import Counter
from dataclasses import dataclass
import json
from pathlib import Path
import re

PHASES = ("initial", "change1", "change2")
MODES = ("native", "integration")
FIELDS = {
    "place": {"order_id", "lines"}, "provider_result": {"order_id", "result"},
    "cancel_line": {"order_id", "line_id"}, "read_order": {"order_id"}, "read_inventory": set(),
}
STATUS = {
    "PLACED": 201, "CONFIRMED": 200, "DECLINED": 200, "CANCELLED": 200, "REPLAYED": 200,
    "READ_ORDER": 200, "READ_INVENTORY": 200, "NOT_FOUND": 404,
    "INSUFFICIENT_STOCK": 409, "STATE_CONFLICT": 409, "UNSUPPORTED_OPERATION": 405,
}


def exact(value, fields):
    if type(value) is not dict or value.keys() != fields:
        raise ValueError("unexpected public fixture fields")


def ident(value):
    if type(value) is not str or re.fullmatch(r"[A-Za-z0-9_-]+", value) is None:
        raise ValueError("invalid fixture identifier")
    return value


def integer(value, low, high):
    if type(value) is not int or not low <= value <= high:
        raise ValueError("invalid fixture integer")
    return value


def read_json(path: Path):
    def strict(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError("duplicate fixture JSON key")
            result[key] = value
        return result
    def bad_number(_):
        raise ValueError("non-finite fixture number")
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=strict, parse_constant=bad_number)


@dataclass
class Balance:
    initial: int
    unit: int
    available: int
    reserved: int = 0
    committed: int = 0

    def view(self, sku):
        if self.initial != self.available + self.reserved + self.committed or min(self.available, self.reserved, self.committed) < 0:
            raise AssertionError("reference balance invariant")
        return {"sku": sku, "initial": self.initial, "available": self.available, "reserved": self.reserved, "committed": self.committed}


@dataclass
class Line:
    key: str
    sku: str
    quantity: int
    unit: int
    discount: int
    state: str = "RESERVED"

    @property
    def total(self):
        return self.quantity * self.unit - self.discount

    def view(self):
        return {"line_id": self.key, "sku": self.sku, "quantity": self.quantity, "unit_cents": self.unit,
                "discount_cents": self.discount, "line_total_cents": self.total, "state": self.state}


@dataclass
class Order:
    key: str
    body: tuple
    lines: list[Line]
    state: str = "RESERVED"

    def view(self):
        return {"order_id": self.key, "state": self.state,
                "quoted_total_cents": sum(row.total for row in self.lines),
                "remaining_total_cents": sum(row.total for row in self.lines if row.state in ("RESERVED", "CONFIRMED")),
                "lines": [line.view() for line in sorted(self.lines, key=lambda row: row.key)]}


class Garden:
    def __init__(self, catalogue, phase):
        if type(catalogue) is not list:
            raise ValueError("invalid fixture catalogue")
        self.phase = phase
        self.stock: dict[str, Balance] = {}
        self.orders: dict[str, Order] = {}
        for row in catalogue:
            exact(row, {"sku", "stock", "unit_cents"})
            sku = ident(row["sku"])
            if sku in self.stock:
                raise ValueError("duplicate fixture SKU")
            count, unit = integer(row["stock"], 0, 1_000_000), integer(row["unit_cents"], 1, 100_000)
            self.stock[sku] = Balance(count, unit, count)

    def inventory(self):
        return [balance.view(sku) for sku, balance in sorted(self.stock.items())]

    def place(self, order_id, lines):
        if type(lines) is not list or len(lines) != 2:
            raise ValueError("fixture order must have two lines")
        body = []
        for row in lines:
            exact(row, {"line_id", "sku", "quantity"})
            body.append((ident(row["line_id"]), ident(row["sku"]), integer(row["quantity"], 1, 1_000_000)))
        if len({row[0] for row in body}) != 2:
            raise ValueError("duplicate fixture line id")
        frozen = tuple(body)
        if order_id in self.orders:
            existing = self.orders[order_id]
            return ("REPLAYED", existing) if existing.body == frozen else ("STATE_CONFLICT", None)
        demand = Counter()
        for _, sku, amount in body:
            demand[sku] += amount
        if any(sku not in self.stock for sku in demand):
            return "NOT_FOUND", None
        if any(self.stock[sku].available < amount for sku, amount in demand.items()):
            return "INSUFFICIENT_STOCK", None
        rows = []
        for key, sku, quantity in body:
            balance = self.stock[sku]
            subtotal = balance.unit * quantity
            discount = (subtotal + 5) // 10 if self.phase != "initial" and quantity >= 5 else 0
            rows.append(Line(key, sku, quantity, balance.unit, discount))
        # The precheck aggregates same-SKU demand; do not mutate until both fit.
        for sku, amount in demand.items():
            balance = self.stock[sku]
            balance.available -= amount
            balance.reserved += amount
        order = Order(order_id, frozen, rows)
        self.orders[order_id] = order
        return "PLACED", order

    def provider(self, order, result):
        if result not in ("confirmed", "declined"):
            raise ValueError("invalid simulated fixture result")
        if order is None:
            return "NOT_FOUND", None
        terminal = result.upper()
        if order.state != "RESERVED":
            return ("REPLAYED", order) if order.state == terminal else ("STATE_CONFLICT", None)
        for line in order.lines:
            if line.state != "RESERVED":
                continue
            balance = self.stock[line.sku]
            balance.reserved -= line.quantity
            if terminal == "CONFIRMED":
                balance.committed += line.quantity
                line.state = "CONFIRMED"
            else:
                balance.available += line.quantity
                line.state = "RELEASED"
        order.state = terminal
        return terminal, order

    def cancel(self, order, line_id):
        if self.phase != "change2":
            return "UNSUPPORTED_OPERATION", None
        if order is None:
            return "NOT_FOUND", None
        line = next((row for row in order.lines if row.key == line_id), None)
        if line is None:
            return "NOT_FOUND", None
        if line.state == "CANCELLED":
            return "REPLAYED", order
        if order.state != "RESERVED" or any(row.state == "CANCELLED" for row in order.lines):
            return "STATE_CONFLICT", None
        balance = self.stock[line.sku]
        balance.reserved -= line.quantity
        balance.available += line.quantity
        line.state = "CANCELLED"
        return "CANCELLED", order

    def apply(self, op):
        kind = op.get("kind") if type(op) is dict else None
        if type(kind) is not str or kind not in FIELDS:
            raise ValueError("invalid fixture operation")
        exact(op, FIELDS[kind] | {"request_id", "kind"})
        request = ident(op["request_id"])
        inventory = None
        order = None
        if kind == "read_inventory":
            code, inventory = "READ_INVENTORY", self.inventory()
        else:
            key = ident(op["order_id"])
            if kind == "place":
                code, order = self.place(key, op["lines"])
            elif kind == "provider_result":
                code, order = self.provider(self.orders.get(key), op["result"])
            elif kind == "cancel_line":
                code, order = self.cancel(self.orders.get(key), ident(op["line_id"]))
            else:
                order = self.orders.get(key)
                code = "READ_ORDER" if order is not None else "NOT_FOUND"
        self.inventory()  # Independently check stock invariant after every operation.
        return {"request_id": request, "code": code, "order": None if order is None else order.view(),
                "inventory": inventory, "http_status": None}


def reference(pack, modes=MODES):
    exact(pack, {"schema_version", "cases"})
    if type(pack["schema_version"]) is not int or pack["schema_version"] != 1 or type(pack["cases"]) is not list:
        raise ValueError("invalid fixture pack")
    if not modes or len(set(modes)) != len(modes) or any(mode not in MODES for mode in modes):
        raise ValueError("invalid fixture modes")
    cases, seen = [], set()
    for item in pack["cases"]:
        exact(item, {"case_id", "phase", "catalogue", "operations"})
        key, phase = ident(item["case_id"]), item["phase"]
        if phase not in PHASES or (phase, key) in seen or type(item["operations"]) is not list:
            raise ValueError("invalid fixture case")
        seen.add((phase, key))
        garden, observations, requests = Garden(item["catalogue"], phase), [], set()
        for op in item["operations"]:
            observation = garden.apply(op)
            request = observation["request_id"]
            if request in requests:
                raise ValueError("duplicate fixture request id")
            requests.add(request)
            observations.append(observation)
        for mode in modes:
            rows = [{**row, "http_status": STATUS[row["code"]] if mode == "integration" else None} for row in observations]
            cases.append({"case_id": key, "phase": phase, "mode": mode, "observations": rows})
    return {"schema_version": 1, "cases": cases}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", required=True, type=Path)
    parser.add_argument("--mode", default="both", choices=("both", *MODES))
    args = parser.parse_args()
    print(json.dumps(reference(read_json(args.input), MODES if args.mode == "both" else (args.mode,)), indent=2))


if __name__ == "__main__":
    main()
