"""Small independent maintenance board view; actual generated AIP Python SDK."""
from datetime import datetime, timedelta, timezone
from html import escape
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlsplit
import json
import os

from aip_sdk import connect
from binding import (
    CONTRACT_FINGERPRINT, read_board, read_bulletin, read_board_seen, read_bulletin_seen,
)

SITE = os.environ["AIP_TEST_BASE"]
TOKEN = os.environ.get("AIP_TEST_VIEW_TOKEN") or None
WIRE = os.environ["AIP_TEST_WIRE"]
NOW = datetime.fromisoformat(os.environ["AIP_TEST_VIEW_NOW"]).astimezone(timezone.utc)
WINDOW = int(os.environ.get("AIP_TEST_TRACKING_DAYS", "7"))
assert 0 <= WINDOW <= 365

def stamp(value):
    return datetime.fromisoformat(value.replace("Z", "+00:00")).astimezone(timezone.utc) if value else None

def key(value):
    return int(value) if WIRE == "safe" else str(value)

def unread_entry(updated, entry_ack, board_clear):
    """A specific acknowledgment supersedes a board-wide clear."""
    active = TOKEN is not None and WINDOW > 0
    updated_at = stamp(updated)
    last_ack = stamp(entry_ack if entry_ack is not None else board_clear)
    return active and updated_at >= NOW - timedelta(days=WINDOW) and (last_ack is None or updated_at > last_ack)

def unread_board(last_event, board_ack):
    """A board with no activity or no unacknowledged recent activity is quiet."""
    active = TOKEN is not None and WINDOW > 0
    latest = stamp(last_event)
    if not active or latest is None:
        return False
    cutoff = NOW - timedelta(days=WINDOW)
    seen_at = stamp(board_ack)
    return latest > cutoff if seen_at is None else latest >= cutoff and latest > seen_at

def li(title, row_id, unread):
    state = "unread" if unread else "read"
    return f'<li data-id="{escape(str(row_id), quote=True)}" class="{state}">{escape(title)}</li>'

def render(path):
    client = connect(SITE, TOKEN, CONTRACT_FINGERPRINT)
    boards = read_board(client, {"read": "Board", "select": ["id", "title", "last_event_at"]})
    boards_seen = read_board_seen(client, {"read": "BoardSeen", "select": ["board", "acknowledged_at", "cleared_at"]}) if TOKEN else []
    board_marks = {entry["board"]: entry for entry in boards_seen}
    if path == "/":
        return "<ul>" + "".join(li(b["title"], b["id"], unread_board(b["last_event_at"], board_marks.get(b["id"], {}).get("acknowledged_at"))) for b in boards) + "</ul>"
    if path.startswith("/board/"):
        board_id = key(path.removeprefix("/board/"))
        if not any(b["id"] == board_id for b in boards):
            return None
        entries = read_bulletin(client, {"read": "Bulletin", "select": ["id", "title", "updated_at"], "filter": [{"field": "board", "op": "eq", "value": board_id}]})
        marks = read_bulletin_seen(client, {"read": "BulletinSeen", "select": ["bulletin", "acknowledged_at"]}) if TOKEN else []
        seen = {mark["bulletin"]: mark["acknowledged_at"] for mark in marks}
        cleared = board_marks.get(board_id, {}).get("cleared_at")
        return "<ul>" + "".join(li(entry["title"],entry["id"],unread_entry(entry["updated_at"],seen.get(entry["id"]),cleared)) for entry in entries) + "</ul>"
    return None

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        body = render(urlsplit(self.path).path)
        if body is None:
            self.send_error(404)
            return
        raw = body.encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
    def log_message(self, *_args):
        pass

if __name__ == "__main__":
    server = HTTPServer(("127.0.0.1", 0), Handler)
    print(json.dumps({"port": server.server_port}), flush=True)
    server.serve_forever()
