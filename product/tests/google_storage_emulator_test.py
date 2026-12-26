"""RT-08: the official google-cloud-storage SDK behind product/providers/google_storage.py against a real server process
(fake-gcs-server) instead of an injected double. Emulator only: IAM, ADC and CORS are not exercised. Needs
AIP_GCS_EMULATOR_HOST (host:port) and AIP_GCS_EMULATOR_BUCKET; a missing variable fails the run.
Run: python -m unittest product.tests.google_storage_emulator_test (with the SDK installed in that interpreter)."""

import io
import os
import unittest
import uuid

from product.providers.google_storage import create_google_storage_adapter


def _required(name):
    value = os.environ.get(name)
    if not value:
        raise AssertionError(f"{name} is required for the emulator test")
    return value


HOST = _required("AIP_GCS_EMULATOR_HOST")
BUCKET = _required("AIP_GCS_EMULATOR_BUCKET")
os.environ["STORAGE_EMULATOR_HOST"] = f"http://{HOST}"

from google.auth.credentials import AnonymousCredentials  # noqa: E402
from google.cloud import storage  # noqa: E402

CLIENT = storage.Client(project="aip-test", credentials=AnonymousCredentials(), client_options={"api_endpoint": f"http://{HOST}"})
ADAPTER = create_google_storage_adapter(storage=CLIENT, bucket=BUCKET, timeout_seconds=30)


def payload(length, seed):
    return bytes((i * 31 + seed) & 0xFF for i in range(length))


class EmulatorTest(unittest.TestCase):
    def test_round_trip_keeps_bytes_size_type_and_generation(self):
        owner = ADAPTER.for_owner(f"owner-{uuid.uuid4()}")
        object_id = str(uuid.uuid4())
        data = payload(3 * 1024 * 1024 + 17, 5)
        stored = owner.upload(object_id, io.BytesIO(data), size=len(data), content_type="application/octet-stream")
        self.assertEqual(stored["size"], len(data))
        self.assertEqual(stored["contentType"], "application/octet-stream")
        out = io.BytesIO()
        downloaded = owner.download(object_id, out)
        self.assertEqual(downloaded["generation"], stored["generation"])
        self.assertEqual(out.getvalue(), data)
        self.assertTrue(owner.delete(object_id))
        self.assertFalse(owner.delete(object_id), "a repeated delete of an absent object is not an error")
        with self.assertRaises(Exception) as caught:
            owner.head(object_id)
        self.assertEqual(getattr(caught.exception, "code", None), 404)

    def test_other_owner_namespace_cannot_read_or_delete(self):
        first = ADAPTER.for_owner(f"a-{uuid.uuid4()}")
        second = ADAPTER.for_owner(f"b-{uuid.uuid4()}")
        object_id = str(uuid.uuid4())
        data = payload(1024, 9)
        first.upload(object_id, io.BytesIO(data), size=len(data), content_type="text/plain")
        with self.assertRaises(Exception) as caught:
            second.head(object_id)
        self.assertEqual(getattr(caught.exception, "code", None), 404)
        self.assertFalse(second.delete(object_id))
        self.assertEqual(first.head(object_id)["size"], len(data))
        self.assertTrue(first.delete(object_id))

    def test_existing_object_is_never_overwritten(self):
        owner = ADAPTER.for_owner(f"owner-{uuid.uuid4()}")
        object_id = str(uuid.uuid4())
        first = payload(2048, 1)
        owner.upload(object_id, io.BytesIO(first), size=len(first), content_type="application/octet-stream")
        second = payload(2048, 2)
        with self.assertRaises(Exception) as caught:
            owner.upload(object_id, io.BytesIO(second), size=len(second), content_type="application/octet-stream")
        self.assertEqual(getattr(caught.exception, "code", None), 412)
        out = io.BytesIO()
        owner.download(object_id, out)
        self.assertEqual(out.getvalue(), first)
        owner.delete(object_id)

    def test_dying_stream_leaves_no_object_and_the_id_is_reusable(self):
        owner = ADAPTER.for_owner(f"owner-{uuid.uuid4()}")
        object_id = str(uuid.uuid4())
        size = 12 * 1024 * 1024

        class Dying(io.RawIOBase):
            def __init__(self):
                self.sent = 0

            def readable(self):
                return True

            def read(self, n=-1):
                if self.sent >= 9 * 1024 * 1024:
                    raise ConnectionError("client disconnected")
                n = 1024 * 1024 if n is None or n < 0 else min(n, 1024 * 1024)
                self.sent += n
                return payload(n, 3)

        with self.assertRaises(Exception):
            owner.upload(object_id, Dying(), size=size, content_type="application/octet-stream")
        with self.assertRaises(Exception) as caught:
            owner.head(object_id)
        self.assertEqual(getattr(caught.exception, "code", None), 404, "no partial object is visible")
        data = payload(4096, 4)
        stored = owner.upload(object_id, io.BytesIO(data), size=len(data), content_type="application/octet-stream")
        self.assertEqual(stored["size"], len(data))
        owner.delete(object_id)

    def test_declared_size_mismatch_is_refused_before_an_object_is_visible(self):
        owner = ADAPTER.for_owner(f"owner-{uuid.uuid4()}")
        for declared, actual in ((100, 99), (100, 101)):
            object_id = str(uuid.uuid4())
            with self.assertRaises(ValueError):
                owner.upload(object_id, io.BytesIO(payload(actual, 7)), size=declared, content_type="text/plain")
            with self.assertRaises(Exception) as caught:
                owner.head(object_id)
            self.assertEqual(getattr(caught.exception, "code", None), 404)


if __name__ == "__main__":
    unittest.main()
