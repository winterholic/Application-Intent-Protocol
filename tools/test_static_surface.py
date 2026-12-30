import unittest

from static_surface import extract_python_surface, extract_typescript_surface


class StaticSurfaceTest(unittest.TestCase):
    def test_blueprint_methods_guards_calls_and_explicit_dev_scope(self):
        source = """
catalogue = Blueprint('catalogue', __name__, url_prefix='/v3/items')
sandbox = Blueprint('sandbox', __name__, url_prefix='/scratch')
@catalogue.route('/current', methods=['GET', 'PATCH'])
@visitor_guard
def current():
    return Catalogue.present()
@sandbox.route('/preview', methods=['POST'])
def preview(): pass
"""
        rows = extract_python_surface(source, development=("sandbox",))
        self.assertEqual([r.endpoint for r in rows],
                         ["GET /v3/items/current", "PATCH /v3/items/current", "POST /scratch/preview"])
        self.assertEqual(rows[0].guards, ("visitor_guard",))
        self.assertEqual(rows[0].calls, ("Catalogue.present",))
        self.assertEqual(rows[-1].scope, "development-only")

    def test_dynamic_python_paths_or_unknown_owner_fail_closed(self):
        for source in (
            "@app.route(ROUTE)\ndef update(): pass",
            "@missing.route('/catalogue')\ndef update(): pass",
            "group = Blueprint('group', __name__, url_prefix=PREFIX)",
            "@app.route('/catalogue', methods=VERBS)\ndef update(): pass"
        ):
            with self.subTest(source=source), self.assertRaises(ValueError):
                extract_python_surface(source)

    def test_event_job_and_direct_route_surfaces_remain_distinct(self):
        source = """
@channel.on('refresh_panel')
def refresh(): pass
@queue.task(name='recount_records')
def recount(): pass
@app.route('/ready')
def ready(): pass
"""
        rows = extract_python_surface(source, sockets=("channel",))
        self.assertEqual([(r.kind, r.endpoint) for r in rows],
                         [("socket", "refresh_panel"), ("job", "recount_records"), ("http", "GET /ready")])

    def test_generic_multiline_template_and_jsx_path_shapes(self):
        source = """
client.get<ItemResult>(`/catalogue/${itemId}`);
client.post(
  '/submit', data);
channel.emit('refresh_panel', hint);
<Route path="/item/:id" element={<Panel />} />
"""
        rows = extract_typescript_surface(source)
        self.assertEqual({r.endpoint for r in rows},
                         {"GET /catalogue/${itemId}", "POST /submit",
                          "emit refresh_panel", "/item/:id"})
        self.assertEqual({r.kind for r in rows}, {"http", "socket", "view"})

    def test_dynamic_client_path_is_not_silently_dropped(self):
        for source in ("client.get(userPath)", "client.get('/a' + suffix)",
                       "client.get<{value:number}>(choosePath())"):
            with self.subTest(source=source), self.assertRaisesRegex(ValueError, "Unparsed"):
                extract_typescript_surface(source)

    def test_local_constants_follow_block_scope_and_pathless_layout(self):
        source = """
export const catalogue = () => { const target = '/catalogue'; return client.get(target); };
export const submit = () => { const target = '/submit'; return client.post(target); };
<Route element={<Container />}><Route path="/entry" /></Route>
"""
        rows = extract_typescript_surface(source)
        self.assertEqual([r.endpoint for r in rows],
                         ["GET /catalogue", "POST /submit", "/entry"])

    def test_inline_response_type_generics_do_not_hide_http(self):
        rows = extract_typescript_surface(
            "client.patch<{ count: number; result: string; }>('/refresh');")
        self.assertEqual([r.endpoint for r in rows], ["PATCH /refresh"])

    def test_unhandled_known_transport_forms_fail_closed(self):
        for source in ("fetch('/new-shape')", "client.request({url:'/new-shape'})",
                       "client.head('/new-shape')", "client['get']('/computed')",
                       "client?.get('/optional')", "const alias=client; alias.get('/new')",
                       "channel.send('unsupported')"):
            with self.subTest(source=source), self.assertRaisesRegex(ValueError, "Unsupported"):
                extract_typescript_surface(source)

    def test_comments_and_strings_are_not_transport_entries(self):
        rows = extract_typescript_surface("""
const label = "client.get('/not-a-call')";
/* fetch('/not-a-call') */
// client.get('/not-a-call')
client.get('/actual');
""")
        self.assertEqual([r.endpoint for r in rows], ["GET /actual"])

    def test_unresolved_local_shadow_or_dynamic_jsx_fails_closed(self):
        for source in (
            "const target='/outside'; { const target=dynamic; client.get(target); }",
            "<Route path={dynamic} />",
            "let target='/mutable'; client.get(target)",
            "const target='/outside'; { const target: string = dynamic; client.get(target); }",
            "client.get(`/catalogue/${computePath()}`)"
        ):
            with self.subTest(source=source), self.assertRaises(ValueError):
                extract_typescript_surface(source)
