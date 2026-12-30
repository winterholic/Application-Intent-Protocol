# Independent equipment-control manifest

This is an original synthetic fixture for an ordinary operator reconciliation requirement. Sections and parameters have immutable codes, kinds, serialized values and optional constraints. An enabled curator or supervisor may create/revise; observer, inactive and anonymous actors cannot mutate. Native declarations perform ordinary data authorization and writes; the Python fixture tool only plans and submits SDK operations. This app-authored provisioning adapter is not a claim that AIP has a generic first-party manifest-import feature.

The default fixture policy adds missing items while preserving existing operator values; explicit reconciliation patches only differing fields (including group assignment). Every lookup uses exact key equality and a bounded result. Sections are committed before parameter reference resolution; incomplete resolution or refusal stops work. Operations are individually atomic; an interrupted run can have partial progress. An unsettled SDK write preserves its exact key/request and stops rather than guessing another write. The fixture tool accepts only explicit high-port loopback HTTP and a disposable fixture token in its environment.

Actual checks are invoked from the repository root:

    PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s product/tests/fixtures/control_manifest -p test_manifest_plan.py -v
    node --test product/tests/ordinary-control-manifest-native.test.mjs

Use the existing guarded isolated PG test environment and built product CLI. The native test generates the service contract, uses the official Python SDK against actual HTTP and PostgreSQL, verifies unchanged and changed physical rows plus audit, and stops only its fixture processes/schema. No original app, real customer data, worker, deployed service or formal product import-support assertion.
