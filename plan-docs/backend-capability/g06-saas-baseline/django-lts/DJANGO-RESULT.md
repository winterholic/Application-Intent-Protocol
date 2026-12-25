# G-06 Django ORM sequential normalized SaaS baseline
Review target root-integrated main 8feeea23; unchanged cases.json and contract_runner.py from prior G06 baseline (basis 3af20bff90e8e179f794501f7a6ae7682d868e06).
Observed Python 3.12.16, Django 5.2.20 LTS, SQLite 3.55.0, asgiref 3.14.0 and sqlparse 0.6.1 in isolated venv. Official current LTS patch 5.2.20 (2026-12-02); 5.2 explicitly supports Python 3.12. Official 6.0 also supports 3.12; chose current LTS instead, not a Python-version prohibition.
- https://www.djangoproject.com/download/ (release series table, verified 2026-12-25)
- https://docs.djangoproject.com/en/5.2/releases/5.2/
- https://docs.djangoproject.com/en/5.2/releases/5.2.20/
- https://docs.djangoproject.com/en/5.2/topics/db/transactions/ (atomic rollback)
- https://docs.djangoproject.com/en/5.2/ref/models/querysets/ (scoped QuerySet update, affected rows)
- https://docs.djangoproject.com/en/5.2/ref/models/expressions/ (database F increment)
- https://docs.djangoproject.com/en/5.2/topics/testing/tools/ (in-process test client)
- https://docs.djangoproject.com/en/5.2/ref/databases/ (SQLite IMMEDIATE mode)
Actual 19/19 normalized cases passed, each with HTTP status, exact body, ordered full DB business table raw SQL oracle, receipt count. Foreign key PRAGMA enabled, check empty; receipt actor/key/digest/result independently checked. The fixture is independent model/ORM implementation with transaction.atomic() and conditional F('version') increment, relational foreign keys, unique receipt(actor,key), and explicit application tenant/role/field policy. It does not pretend those bespoke policies or key semantics come automatically from Django. Only built-in Django JSON HttpResponse, routing, Client, ORM, no DRF or added ORM.
Additional separate fault control: real DB BEFORE INSERT receipt trigger abort applied after scoped update. HTTP 500 and all rows unchanged; after dropping trigger, same request successfully writes once; retry returns replay with unchanged state. 2/2 unittest methods, shared denominator still 19; fault is not an extra shared case.
No real JWT/provider/server/production, concurrency, crash durability, PG or native full AIP parity. No timing or LOC claims. G06 remains IN_PROGRESS. Exact shared AIP original SaaS run is from earlier source-pinned AIP7/7 group evidence, not interchangeable with this normalized subset.
Reproduce from this archive directory:
  python3 -m venv .venv
  .venv/bin/python -m pip install --only-binary=:all: --require-hashes -r django-lts/requirements.hashes
  .venv/bin/python -B test_django_baseline.py
  .venv/bin/python -m pip check
Wheel hashes generated from approved downloads of the exact installed versions. Venv and wheels excluded; no project dependency modification.
fa6b6a80211584fb40dc4e863c22f3df9d9ec09461b04d4072e41ad79b6fc236  aip-g06-framework-baseline/AIP-G06-Django-LTS.zip
No errors detected in compressed data of aip-g06-framework-baseline/AIP-G06-Django-LTS.zip.

Durable source/test evidence libfile_192bcccd8e588191a2c6d8ca898dc4f7 (11,607 bytes, SHA-256 fa6b6a80211584fb40dc4e863c22f3df9d9ec09461b04d4072e41ad79b6fc236). No dependency change to default AIP project. Broader G06 remains IN_PROGRESS.
