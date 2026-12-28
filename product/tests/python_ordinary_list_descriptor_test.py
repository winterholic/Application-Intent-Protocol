"""Ordinary collection descriptor and value parity for existing operation types."""
import unittest
from aip_sdk import _operation_scalar


class OrdinaryListDescriptorTest(unittest.TestCase):
    def test_lists_in_values_and_records(self):
        for wire in ("safe-number-v13", "decimal-string-v13"):
            for kind, item in (("Text", "workshop"), ("Int", 17), ("Bool", True)):
                for capacity in (1, 8, 9, 64, 65):
                    descriptor = {"type": f"List<{kind},{capacity}>", "nullable": False}
                    record = {"type": "Record", "nullable": False,
                              "fields": {"items": dict(descriptor, optional=True)}}
                    nested = {"type": "Record", "nullable": False, "fields": {"section": record}}
                    for length in (0, 1, capacity, capacity + 1):
                        with self.subTest(wire=wire, kind=kind, capacity=capacity, length=length):
                            values = [item] * length
                            self.assertEqual(_operation_scalar(values, descriptor, wire), capacity <= 64 and length <= capacity)
                            self.assertEqual(_operation_scalar({"items": values}, record, wire), capacity <= 8 and length <= capacity)
                            self.assertEqual(_operation_scalar({"section": {"items": values}}, nested, wire), capacity <= 8 and length <= capacity)
                    self.assertEqual(_operation_scalar({}, record, wire), capacity <= 8)
                    self.assertEqual(_operation_scalar({"section": {}}, nested, wire), capacity <= 8)
                    self.assertFalse(_operation_scalar(None, descriptor, wire))
                    self.assertEqual(_operation_scalar(None, dict(descriptor, nullable=True), wire), capacity <= 64)

    def test_ordinary_spelling_and_value_type(self):
        for wire in ("safe-number-v13", "decimal-string-v13"):
            for kind in ("List<Int,0>", "List<Int,01>", "List<Decimal,2>", "List<Int, 2>"):
                descriptor = {"type": kind, "nullable": True}
                self.assertFalse(_operation_scalar(None, descriptor, wire))
                self.assertFalse(_operation_scalar([], descriptor, wire))
                self.assertFalse(_operation_scalar({}, {
                    "type": "Record", "nullable": False,
                    "fields": {"values": dict(descriptor, optional=True)},
                }, wire))
            self.assertTrue(_operation_scalar([1, 2], {"type": "List<Int,2>", "nullable": False}, wire))
            self.assertFalse(_operation_scalar([1, "two"], {"type": "List<Int,2>", "nullable": False}, wire))


if __name__ == "__main__":
    unittest.main()
