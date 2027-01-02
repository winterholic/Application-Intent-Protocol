# Workshop roster — independent native authoring illustration (S03-adjacent)

This is a newly authored ordinary business application informed by the public S03 requirements, not a port, public reference execution, comparator result, or benchmark submission. It uses managed PostgreSQL and existing native AIP request forms only. Identity is an existing bound actor; the test fixture provisions synthetic principals. It does not test account signup, IdP, tenant middleware, migration between authentication schemes, or independent app security acceptance.

| Phase | Declared behavior | Nonblank declaration LOC | Native request glue LOC |
| --- | --- | ---: | ---: |
| initial | Two workshops, organizer default actor, ordinary membership, scoped roster, department/team and member links | 52 | 19 |
| change1 | Add planner enum, organizer-only promotion and declared refusal, planner may create a team within its own workshop | 56 | 22 |
| change2 | Planner/organizer can patch department of an existing team; final same-workshop check preserves references | 58 | 25 |

The ordinary membership default is server-owned; a dual member may see both rosters but a member of only one may not read the other. Membership uniqueness and same-workshop relationship checks are declarative. The actual native consumer is `request.mjs` in each phase. It does not implement or duplicate the access rules, SQL, relationships, write transaction, identity management, or receipt logic. Stable server-generated numeric/decimal-string identities and natural keys are used; this does not implement the pilot's exact external caller-assigned ID contract.

The native test provisions only the synthetic actor rows using fixture SQL. All application changes are performed through the real SDK or HTTP; SQL is an independent inspection oracle. It checks same-org membership, unrelated organization refusal, duplicate/concurrent membership, default actor, no self-promotion, authorized role change, same-key replay, actual partial move with stable team/member IDs, cross-org move rollback, and both generated SDK languages. Each phase is initialized independently; the test does not prove an in-place cross-version schema upgrade.

```sh
AIP_BIN=/absolute/aip AIP_TEST_DATABASE_URL=... node --test product/tests/manual/public-s03-workshop-roster-native.test.mjs
```

Use the repository's owned PostgreSQL fixture conventions. No app-authored backend, gateway, extension, migration, infrastructure configuration or operations script is included; the standard harness/server configuration and test code are separate. Prior source `9756e676` native run: 0/6 FAIL due to the long-lived SDK observer retaining its client-local pre-write cache across independent writer/raw requests, while SQL/fresh Python established committed state. The observer-only correction uses fresh generated TS clients for each independent readback and leaves every assertion and runtime unchanged; affected rerun NOT_RUN. This does not claim cross-client cache invalidation. Source inventory is not a comparison with another framework, held-out acceptance, or release result.
