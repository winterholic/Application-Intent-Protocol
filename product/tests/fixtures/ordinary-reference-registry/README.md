# Reference registry

Independent resource search and directory example. A collection groups catalogued reference samples and their annotations. An editor updates an annotation and records the editor handle; a directory shows contributor handles but not contact addresses.

The example's small HTML consumer uses the generated Python SDK, validates query bounds and type before issuing lookup reads, merges per-field matches by ID, and scopes results to markup. It is consumer code, not an AIP built-in full-text search or UI framework. The native test uses real service HTTP, generated TypeScript and Python SDKs, direct PostgreSQL reference queries and a local counted read relay.
