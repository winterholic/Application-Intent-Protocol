#!/usr/bin/env python3
"""Generates or checks product/FEATURE-CATALOG.md from the engine's own feature registry (DX-01).

    python3 tools/feature_catalog_doc.py --write   # regenerate after a registry change
    python3 tools/feature_catalog_doc.py           # exit 1 when the committed document is stale

The registry is `aip service catalog --public`'s featureCatalog, produced by spikes/spike-v5-sdk/src/public_catalog.rs, so a
feature added to the engine without a documented entry (or a doc entry the engine no longer has) fails the check.
"""
import json
import os
import subprocess
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
AIP = os.environ.get("AIP_BIN", os.path.join(ROOT, "target", "debug", "aip"))
DOC = os.path.join(ROOT, "product", "FEATURE-CATALOG.md")
SAMPLE = os.path.join(ROOT, "product", "examples", "folder-notes", "app.aip")
AREAS = [("data", "데이터"), ("execution", "실행"), ("communication", "통신"), ("security", "보안"), ("operations", "운영")]
SOURCES = {"definition": "정의 선언", "access": "operation `access` 선언", "operator": "운영자 설정·명령"}


def registry():
    env = {k: os.environ[k] for k in ("PATH", "HOME", "TMPDIR", "LANG") if k in os.environ}
    out = subprocess.run([AIP, "service", "catalog", SAMPLE, "--public"], capture_output=True, check=True, timeout=60, env=env, cwd=ROOT).stdout
    return json.loads(out)["featureCatalog"]


def render(catalog):
    lines = [
        "# 기능 카탈로그",
        "",
        "<!-- 생성 문서: `python3 tools/feature_catalog_doc.py --write`. 직접 고치지 않는다. 원천은 `spikes/spike-v5-sdk/src/public_catalog.rs`의 레지스트리다. -->",
        "",
        f"엔진이 지원하는 기능 전체 목록(`{catalog['version']}`)이다. 배포가 무엇을 켰는지가 아니라 엔진이 무엇을 할 수 있는지를 적는다. "
        "정의 하나가 쓰는 기능은 `aip service catalog FILE --public`의 `declarations.featuresInUse`, 실행 중인 서버가 관측하는 설정 여부는 "
        "인증된 `POST /capabilities {\"projection\":\"aip-public-declarations/1\"}`의 `runtime.configured`에 있다(관측할 수 없는 운영자 설정은 목록에 없다. 없다는 말이 꺼짐은 아니다). "
        "스키마는 [`spec/feature-catalog.schema.json`](../spec/feature-catalog.schema.json), 호출자에게 보이는 선언의 스키마는 [`spec/public-declarations.schema.json`](../spec/public-declarations.schema.json)이다.",
        "",
        "정기 실행, webhook 수신, 후속 알림, 멱등, 동시성 충돌, 파일, 실시간처럼 **하려는 일**에서 시작해 쓸 기능을 찾으려면 "
        "[시작 가이드의 요구사항에서 기능 찾기](GETTING-STARTED.md#요구사항에서-기능-찾기)를 먼저 본다. 스케줄(`schedules`), webhook(`webhooks`), outbox 핸들러(`outbox_handlers`)는 "
        "정의 선언이 아니라 서비스 설정이라 이 레지스트리에 항목이 없다.",
        "",
        "지원 adapter에 없는 DB에서 기능을 쓰려 하면 에뮬레이션하지 않고 `WIRE.ADAPTER_UNSUPPORTED` 또는 시작 거부로 닫힌다.",
        "",
    ]
    for key, title in AREAS:
        items = [item for item in catalog["features"] if item["area"] == key]
        if not items:
            continue
        lines += [f"## {title}", "", "| id | 설명 | 선언 위치 | adapter | 문서 |", "| --- | --- | --- | --- | --- |"]
        for item in items:
            lines.append(
                f"| `{item['id']}` | {item['title']} | {SOURCES[item['source']]} | {', '.join(item['adapters'])} | [{item['docs'].split('#')[0]}](../{item['docs']}) |"
            )
        lines.append("")
    return "\n".join(lines)


def main():
    text = render(registry())
    if "--write" in sys.argv:
        with open(DOC, "w", encoding="utf-8") as handle:
            handle.write(text)
        print(f"wrote {os.path.relpath(DOC, ROOT)}")
        return 0
    current = open(DOC, encoding="utf-8").read() if os.path.exists(DOC) else ""
    if current != text:
        print("product/FEATURE-CATALOG.md is stale; run: python3 tools/feature_catalog_doc.py --write", file=sys.stderr)
        return 1
    print("product/FEATURE-CATALOG.md is current")
    return 0


if __name__ == "__main__":
    sys.exit(main())
