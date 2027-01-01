# Native managed-file FormData

A browser can submit a file directly to the existing owner-scoped managed
file endpoint without manually encoding its bytes as base64 or writing an
external HTTP server.

Opt into this additional encoding in the service configuration:

```json
{"multipart_file_ingress":true,"workers":{"directory":"workers","language":"node","enable_file_uploads":true}}
```

The normal service configuration still needs its definition, schema, auth and
any existing required worker configuration. The definition must declare the
managed file bucket in a job's access list. This is not a new upload grant:
all original managed file checks remain in force. It is disabled by default.

```js
const form = new FormData();
form.append("bucket", "documents");
form.append("file", file, file.name);
const res = await fetch(base + "/files/put", {
  method: "POST",
  headers: {
    "Authorization": "Bearer " + sessionToken,
    "x-aip-contract": deployedFingerprint,
  },
  body: form
});
const result = await res.json();
if (!result.ok) throw new Error(result.code);
```

The browser constructs Content-Type and its boundary; do not set it manually.
Exactly two parts are accepted, in either order: a bare text `bucket`, and
`file` with the original safe component filename and one bare media type.
The existing managed metadata rules require ASCII alphanumeric, hyphen,
underscore or period components of 1–128 characters (not dot or double-dot).
Nested multipart, transfer encoding, extra fields, duplicates, preamble,
epilogue, escaped filename, malformed boundaries and paths are refused.
The browser-generated ASCII alphanumeric/hyphen/underscore boundary subset
is supported, quoted or unquoted, up to 70 bytes. Binary payload bytes are
never interpreted as text.

This is the existing bounded buffered managed-file lifecycle, **not**
unbounded streaming. The full HTTP body must be ≤1 MiB; the file must be
≤785408 bytes (the same existing canonical base64 envelope allowance);
a larger equivalent JSON request is not admitted. The existing large object
stream/presigned/multipart storage routes keep their separate contracts.

The native response, owner and tenant identity, exact current contract,
admission, deployed fence, existing bucket exposure, media-content policy,
quarantine, per-owner quota, expiry, same-name canonical replay/mismatch,
read/delete and cleanup semantics remain the same. Normal JSON
`/files/put` is still supported and requires no changes. A multipart upload
and its equivalent canonical JSON request refer to the same native file
identity. HTTP response code alone does not establish success: inspect
`ok` and `code`.

No upload body/filename is added to tracing or diagnostics. No temporary
payload file or provider path is created by the decoder. The canonical
adapter retains its existing transactional storage and failure handling.
