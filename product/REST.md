# Native REST aliases (explicit opt-in candidate)
The default remains the AIP protocol. A service operator can add a fixed mapping in service.json without writing a second HTTP server, route handler, authorization policy or database call. All mounted REST routes require a verified session and the **current** x-aip-contract fingerprint. They share the existing /operation or /apply execution admission, tenant membership, rollout, authorization, deployment and transaction/replay checks. Neither a URL nor the body can name a different operation or create a principal.
```json
{
  "rest_routes": [
    {"kind":"read","path":"/rest/projects/{project}","operation":"inspectProject"},
    {"kind":"read","path":"/rest/inspect","operation":"inspectProject"},
    {"kind":"apply","path":"/rest/projects/{id}/archive","transition":"Project.archive"},
    {"kind":"create","path":"/rest/notes","resource":"Note"}
  ]
}
```
Merge these keys into an existing valid service config; the operation/transition/resource must be in the compiled definition. The first two aliases are GET of an existing compiler-checked worker-free native keyed read operation (one non-null typed source Id and 2s deadline); project is its exact input field name. Either GET /rest/projects/10 or GET /rest/inspect?project=10, not both places or additional query fields. Canonical UTF-8 percent decoding, one parameter, bound URL size, no encoded separator or ambiguous duplicates. Numeric IDs use the selected original wire's representation, UUID syntax follows the same typed ID parser. Response is the existing operation envelope (including existing errors, not a new backend representation).
POST /rest/projects/10/archive requires application/json and one Idempotency-Key header. Body is the operation's existing typed values/expect/input object (or {} when none); no caller-supplied target/apply/operation. The adapter constructs the fixed one-id /apply envelope. The transition must declare target id and not be internal. POST /rest/notes body is the exact declared public create values object; missing fields and explicit null are preserved, and unknown or internal extras refused. It constructs the standard one-op atomic create. The same key + same canonical request sent via /apply replays the same journal result. Mismatched canonical request with the same key still fails; never assumes exactly-once external effects. No new idempotency namespace. Existing canonical statuses/error envelopes are retained, not a custom status/body mapping. The added Idempotency-Key CORS header is allowed only for REST POST preflight, never by widening canonical route headers.
Without rest_routes or an empty list, old route namespace and catalog bytes stay unchanged. Nonempty configuration reserves /rest and refuses overlapping static/file mounts, webhooks or ambiguous same-method templates before serving. Only GET/POST variants above; options preflight follows configured exact method/origin. REST does not allow delegated/peer contract calls in this initial scope. Native keyed GET is current PostgreSQL-only; unsupported relational adapter refuses configured GET. Create/apply preserve existing adapter limitations. No new canonical DSL, ABI, fingerprint, credential store, authorization model or app code. Catalog advertises configured aliases only on opted-in service.
Current source candidate and tests are not a release or support claim. Generic list/filter REST, arbitrary route/body/result/status/header mapping, native rest OpenAPI, multipart and bounded sync webhook remain product work. See canonical HTTP-01/02/03 acceptance and release gate.

## Offline OpenAPI and third-party clients

Generate a standard OpenAPI 3.1 JSON document directly from the same definition
and service route configuration:

```sh
aip service rest-openapi app.aip --config service.json > openapi.json
```

The command does not start a service, resolve secret-provider values, load
worker code, query a database, or publish the result. It checks the static
registered paths, compiled public target facts, mount/webhook namespace and
configured adapter; the runtime still performs its normal startup checks.
No configured routes produces an empty paths object, not invented endpoints.

The document includes bearer authentication, the exact contract-fingerprint
header, selected Id wire, path/query key, the required native idempotency
header and JSON request shapes from declared create/patch/expect/input fields.
URL Ids are text even when request/response JSON uses safe numbers. The
document preserves omitted fields and explicit null as distinct. Where scalar
domains require runtime-specific checks (e.g. decimal precision, byte-length
constraints, invisible characters, actual Id numeric upper bound in text),
the exact AIP type and relevant metadata are retained without asserting an
incorrect JSON Schema restriction.

The JSON response remains AIP's original envelope: HTTP 200 can contain
`ok:false` and an AIP error code. A generated client must inspect the
envelope rather than equating HTTP 200 with success. There is no static grant
of authorization, rate limit, row visibility, tenant membership or deployment
readiness. No auth token, issuer secret, service credentials, storage paths,
policy expression, hidden operation or arbitrary external-server endpoint
is generated.

For equivalent configured GET and POST path templates with different
placeholder names, OpenAPI uses one deterministic path key and retains the
original name in `x-aip-input-name` and original template in
`x-aip-configured-path`; literal URLs and the actual runtime matcher do not
change. OpenAPI is generated locally and not automatically served. It does
not document generic read/query, native streaming, signed webhook, multipart
or routes not in the REST configuration.
