"""Independent registry view over the actual generated Python SDK."""
import json
import os
from html import escape
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit

from aip_sdk import connect
from binding import (
    CONTRACT_FINGERPRINT, read_collection, read_reference_sample,
    read_annotation, read_contributor,
)

NAV = os.environ["AIP_TEST_DISPLAY_NAME"]
BASE = os.environ["AIP_TEST_BASE"]
TOKEN = os.environ["AIP_TEST_VIEW_TOKEN"]

FAMILIES = {
    "collection": (read_collection, "Collection", "label", ("label", "description")),
    "sample": (read_reference_sample, "ReferenceSample", "title", ("title", "author_handle")),
    "annotation": (read_annotation, "Annotation", "content", ("content", "author_handle", "editor_handle")),
    "contributor": (read_contributor, "Contributor", "handle", ("handle",)),
}

def term_error(term):
    if not term:
        return "required"
    if not 3 <= len(term) <= 50:
        return "bounds"
    return None

def error(code):
    return f'<p role="alert" data-error="{escape(code, quote=True)}">{escape(code)}</p>'

def retrieve(client, family, term):
    read, resource, title, fields = FAMILIES[family]
    distinct = {}
    for field in fields:
        query = {"read": resource, "select": ["id", title], "filter": [{"field": field, "op": "contains", "value": term}]}
        for row in read(client, query):
            distinct[row["id"]] = row[title]
    return sorted(distinct.items(), key=lambda row: int(row[0]))

def search(qs):
    raw = qs.get("q", [""])[0]
    term = raw.strip()
    kind = qs.get("kind", [""])[0]
    problem = term_error(term)
    if problem or (kind != "all" and kind not in FAMILIES):
        return error(problem or "type")
    client = connect(BASE, TOKEN, CONTRACT_FINGERPRINT)
    families = FAMILIES if kind == "all" else (kind,)
    rows = [
        f'<li data-kind="{family}" data-id="{escape(str(row_id), quote=True)}">{escape(title)}</li>'
        for family in families
        for row_id, title in retrieve(client, family, term)
    ]
    return '<section id="results"><h2>' + escape(term) + '</h2><ul>' + "".join(rows) + "</ul></section>"

def directory(qs):
    present = "q" in qs
    term = qs.get("q", [""])[0].strip()
    problem = term_error(term) if present else None
    client = connect(BASE, TOKEN, CONTRACT_FINGERPRINT)
    query = {"read": "Contributor", "select": ["id", "handle"]}
    if present and not problem:
        query["filter"] = [{"field": "handle", "op": "contains", "value": term}]
    rows = read_contributor(client, query)
    table = "<table><tbody>" + "".join(
        f'<tr data-id="{escape(str(row["id"]),quote=True)}"><td><strong>{escape(row["handle"])}</strong></td></tr>'
        for row in rows
    ) + "</tbody></table>"
    heading = f'<h2 id="matching">{escape(term)}</h2>' if present and not problem else ""
    return (error(problem) if problem else "") + heading + table

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        url = urlsplit(self.path)
        qs = parse_qs(url.query, keep_blank_values=True)
        if url.path == "/find":
            page = search(qs)
        elif url.path == "/directory":
            page = directory(qs)
        else:
            self.send_error(404)
            return
        result = ("<main><nav>" + escape(NAV) + "</nav>" + page + "</main>").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(result)))
        self.end_headers()
        self.wfile.write(result)
    def log_message(self, *_args):
        pass

if __name__ == "__main__":
    server = HTTPServer(("127.0.0.1", 0), Handler)
    print(json.dumps({"port":server.server_port}),flush=True)
    server.serve_forever()
