"""Offline regression of the existing bounded projection and orchestration paths."""
import asyncio
import copy
import importlib.util
import unittest
from pathlib import Path
from types import SimpleNamespace


ROOT = Path(__file__).resolve().parents[2]
EXT = ROOT / "product/tests/fixtures/facereview-mysql/extensions"


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


REC = load("recommendation_request", EXT / "slice13d_recommend.py")
JOB = load("recommendation_job", EXT / "slice14a_pool.py")
TOPIC = load("flaskbb_topic_move", ROOT / "porting/flaskbb/mail/topic.py")


def row(n):
    return {"id": str(n), "youtube_url": f"video-{n}", "title": f"title-{n}",
            "category": "music", "view_count": n, "created_at": "2026-01-01", "likeCount": n % 3}


class ReadStub:
    def __init__(self, count, fail=False):
        self.rows = [row(n) for n in range(1, count + 1)]
        self.calls = []
        self.fail = fail

    async def read(self, query):
        self.calls.append(copy.deepcopy(query))
        if self.fail:
            raise PermissionError("read refused")
        start = int(query.get("after", {}).get("id", 0))
        return {"rows": self.rows[start:start + query["limit"]]}


class TopicStub:
    def __init__(self, refuse=None):
        self.calls = []
        self.refuse = refuse

    async def read(self, query):
        self.calls.append(("read", copy.deepcopy(query)))
        return {"rows": [{"id": "42", "forum": "5"}]}

    async def apply(self, resource, action, ids, **kw):
        self.calls.append((resource, action, ids, kw))
        if action == "authorizeTopicMove" and ids == [self.refuse]:
            raise PermissionError("destination refused")


class ExtensionReuseTest(unittest.IsolatedAsyncioTestCase):
    async def test_request_and_job_preserve_projection_shape_and_keyset_calls(self):
        request_stub, job_stub = ReadStub(205), ReadStub(205)
        request = await REC._active_videos(SimpleNamespace(data=request_stub))
        job = await JOB._videos(SimpleNamespace(data=job_stub))
        self.assertEqual(request, job)
        videos, likes = job
        self.assertEqual(len(videos), 205)
        self.assertEqual(videos[0], {"video_id": "1", "youtube_url": "video-1", "title": "title-1",
                                     "category": "music", "view_count": 1, "created_at": "2026-01-01",
                                     "is_deleted": 0})
        self.assertEqual(likes["205"], 1)
        self.assertEqual(request_stub.calls, job_stub.calls)
        self.assertEqual([q.get("after") for q in job_stub.calls], [None, {"id": "100"}, {"id": "200"}])
        for q in job_stub.calls:
            self.assertEqual(q["read"], "Video")
            self.assertEqual(q["select"], ["id", "youtube_url", "title", "category", "view_count", "created_at", "likeCount"])
            self.assertEqual(q["sort"], [{"field": "id", "dir": "asc"}])
            self.assertNotIn("offset", q)

    async def test_request_bound_is_not_replaced_with_job_bound(self):
        small = ReadStub(5001)
        with self.assertRaisesRegex(Exception, "more than 5000"):
            await REC._active_videos(SimpleNamespace(data=small))
        self.assertEqual(len(small.calls), 51)
        large = ReadStub(5001)
        videos, likes = await JOB._videos(SimpleNamespace(data=large))
        self.assertEqual((len(videos), len(likes), len(large.calls)), (5001, 5001, 51))

    async def test_job_bound_still_fails_loudly(self):
        stub = ReadStub(15001)
        with self.assertRaisesRegex(Exception, "more than 15000"):
            await JOB._videos(SimpleNamespace(data=stub))
        self.assertEqual(len(stub.calls), 151)

    async def test_empty_pools_are_identical(self):
        self.assertEqual(await REC._active_videos(SimpleNamespace(data=ReadStub(0))), ([], {}))
        self.assertEqual(await JOB._videos(SimpleNamespace(data=ReadStub(0))), ([], {}))

    async def test_denied_read_stops_job_before_effects(self):
        stub = ReadStub(1, fail=True)
        # No redis or Mongo member is provided. Their access would fail for
        # any accidental fall-through, instead of preserving the read refusal.
        with self.assertRaisesRegex(PermissionError, "read refused"):
            await JOB.rebuildRecommendationPool({}, SimpleNamespace(data=stub))
        self.assertEqual(len(stub.calls), 1)

    async def test_flaskbb_authorizes_before_noop(self):
        stub = TopicStub()
        self.assertEqual(await TOPIC.moveToForum({"topic": "42", "destination": "5"},
                                                SimpleNamespace(data=stub)), {"moved": False})
        self.assertEqual(stub.calls[1:], [("Forum", "authorizeTopicMove", ["5"], {})])

    async def test_flaskbb_destination_refusal_does_not_relocate(self):
        stub = TopicStub(refuse="9")
        with self.assertRaisesRegex(PermissionError, "destination refused"):
            await TOPIC.moveToForum({"topic": "42", "destination": "9"}, SimpleNamespace(data=stub))
        self.assertEqual(stub.calls[1:], [("Forum", "authorizeTopicMove", ["5"], {}),
                                          ("Forum", "authorizeTopicMove", ["9"], {})])

    async def test_flaskbb_mutation_projection_order_is_retained(self):
        stub = TopicStub()
        self.assertEqual(await TOPIC.moveToForum({"topic": "42", "destination": "9"},
                                                SimpleNamespace(data=stub)), {"moved": True})
        self.assertEqual(stub.calls[1:], [("Forum", "authorizeTopicMove", ["5"], {}),
                                          ("Forum", "authorizeTopicMove", ["9"], {}),
                                          ("Topic", "relocate", ["42"], {"values": {"forum": "9"}}),
                                          ("Forum", "refreshTopicMoveProjection", ["5"], {}),
                                          ("Forum", "refreshTopicMoveProjection", ["9"], {})])


if __name__ == "__main__":
    unittest.main()
