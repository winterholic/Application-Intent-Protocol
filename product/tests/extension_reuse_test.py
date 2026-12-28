"""Independently authored bounded projection and orchestration checks."""
import copy
import importlib.util
import unittest
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("warehouse", ROOT / "product/tests/fixtures/extension-reuse/warehouse.py")
WAREHOUSE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(WAREHOUSE)


class WarehouseRead:
    def __init__(self, count, refused=False):
        self.rows = [{"id": str(n), "label": f"Stock {n}", "quantity": n % 7} for n in range(1, count + 1)]
        self.calls = []
        self.refused = refused

    async def read(self, query):
        self.calls.append(copy.deepcopy(query))
        if self.refused:
            raise PermissionError("read refused")
        start = int(query.get("after", {}).get("id", 0))
        return {"rows": self.rows[start:start + query["limit"]]}


class WarehouseMove:
    def __init__(self, unavailable=None):
        self.calls = []
        self.unavailable = unavailable

    async def read(self, query):
        self.calls.append(("read", copy.deepcopy(query)))
        return {"rows": [{"id": "73", "bin": "2"}]}

    async def apply(self, resource, action, ids, **values):
        self.calls.append((resource, action, ids, values))
        if action == "checkAvailable" and ids == [self.unavailable]:
            raise ValueError("bin unavailable")


class ExtensionReuseTest(unittest.IsolatedAsyncioTestCase):
    async def test_request_and_job_share_exact_projection_and_cursor(self):
        first, second = WarehouseRead(205), WarehouseRead(205)
        result = await WAREHOUSE.request(SimpleNamespace(data=first))
        self.assertEqual(result, await WAREHOUSE.background(SimpleNamespace(data=second)))
        stocks, quantities = result
        self.assertEqual(len(stocks), 205)
        self.assertEqual(stocks[0], {"stockId": "1", "label": "Stock 1"})
        self.assertEqual(quantities["205"], 2)
        self.assertEqual(first.calls, second.calls)
        self.assertEqual([q.get("after") for q in first.calls], [None, {"id": "100"}, {"id": "200"}])
        for q in first.calls:
            self.assertEqual(q["read"], "Stock")
            self.assertEqual(q["select"], ["id", "label", "quantity"])
            self.assertEqual(q["sort"], [{"field": "id", "dir": "asc"}])
            self.assertNotIn("offset", q)

    async def test_request_bound_is_independent(self):
        source = WarehouseRead(5001)
        with self.assertRaisesRegex(ValueError, "more than 5000"):
            await WAREHOUSE.request(SimpleNamespace(data=source))
        self.assertEqual(len(source.calls), 51)
        result = await WAREHOUSE.background(SimpleNamespace(data=WarehouseRead(5001)))
        self.assertEqual(tuple(map(len, result)), (5001, 5001))

    async def test_job_bound_is_independent(self):
        source = WarehouseRead(15001)
        with self.assertRaisesRegex(ValueError, "more than 15000"):
            await WAREHOUSE.background(SimpleNamespace(data=source))
        self.assertEqual(len(source.calls), 151)

    async def test_empty_projection(self):
        self.assertEqual(await WAREHOUSE.request(SimpleNamespace(data=WarehouseRead(0))), ([], {}))
        self.assertEqual(await WAREHOUSE.background(SimpleNamespace(data=WarehouseRead(0))), ([], {}))

    async def test_read_failure_has_no_further_projection_calls(self):
        source = WarehouseRead(1, refused=True)
        with self.assertRaisesRegex(PermissionError, "read refused"):
            await WAREHOUSE.background(SimpleNamespace(data=source))
        self.assertEqual(len(source.calls), 1)


    async def test_same_bin_still_validates_before_noop(self):
        source = WarehouseMove()
        self.assertEqual(await WAREHOUSE.relocate(source, "73", "2"), {"changed": False})
        self.assertEqual(source.calls[1:], [("Bin", "checkAvailable", ["2"], {})])

    async def test_unavailable_destination_leaves_stock_unchanged(self):
        source = WarehouseMove(unavailable="8")
        with self.assertRaisesRegex(ValueError, "bin unavailable"):
            await WAREHOUSE.relocate(source, "73", "8")
        self.assertEqual(source.calls[1:], [("Bin", "checkAvailable", ["2"], {}),
                                            ("Bin", "checkAvailable", ["8"], {})])

    async def test_move_then_refresh_both_projection_rows(self):
        source = WarehouseMove()
        self.assertEqual(await WAREHOUSE.relocate(source, "73", "8"), {"changed": True})
        self.assertEqual(source.calls[1:], [("Bin", "checkAvailable", ["2"], {}),
                                            ("Bin", "checkAvailable", ["8"], {}),
                                            ("Stock", "move", ["73"], {"values": {"bin": "8"}}),
                                            ("Bin", "refreshInventory", ["2"], {}),
                                            ("Bin", "refreshInventory", ["8"], {})])


if __name__ == "__main__":
    unittest.main()
