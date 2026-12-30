# 이름 기반 RAG 실행

아래 설정과 TypeScript API는 현재 구현된 문법이다. 서버가 선언한 corpus와 제공자를 이용해 문서 분할, embedding, 영속 색인, 검색, 출처를 포함한 답변을 실행한다. 프론트는 모델 URL·credential·다른 owner·SQL 필터를 지정하지 않는다.

## 실제 서버 설정

기존 서비스 설정에 추가하는 필드다. endpoint는 **전체 요청 경로**다. 아래 모델 이름과 차원은 배포할 제공자의 계약에 맞춰 교체한다.

```json
{"rag":{
  "client_index":false,
  "embedding_providers":[{
    "name":"documents","endpoint":"https://models.example.com/v1/embeddings",
    "model":"deployment-embedding-model","api_key_env":"AIP_EMBEDDING_KEY",
    "timeout_ms":10000,"max_batch_items":16,"max_in_flight":8
  }],
  "answer_providers":[{
    "name":"assistant","endpoint":"https://models.example.com/v1/chat/completions",
    "model":"deployment-answer-model","api_key_env":"AIP_ANSWER_KEY","timeout_ms":15000,"max_in_flight":8
  }],
  "corpora":[{
    "name":"manuals","embedding_provider":"documents","answer_provider":"assistant",
    "dimensions":768,"chunk_chars":1024,"overlap_chars":128,
    "max_document_bytes":524288,"max_document_chunks":1000,"max_corpus_chunks":10000,"max_owner_chunks":2000,
    "max_top_k":10,"max_context_chars":16000,"max_prompt_tokens":24000,
    "max_answer_tokens":1024,"timeout_ms":30000
  }]
}}
```

OpenAI-compatible embedding/chat JSON API를 사용한다. HTTPS와 인증서 검증을 적용하고 proxy 환경 변수·redirect·암묵적 HTTP 재시도·자동 압축 해제를 사용하지 않는다. loopback HTTP는 로컬 모델 서버용으로 허용한다. endpoint는 신뢰한 배포 설정이며 DNS를 고정하는 외부 HTTP broker의 정책과 다르다. 사설 모델 접근과 egress는 운영 네트워크 정책으로 통제한다. 제공자 이름 중복, 없는 제공자, 잘못된 차원·크기·기한은 시작 시 거부한다. answer_provider를 생략하면 검색만 제공한다.

## 실제 client API

제품 connect(...)가 반환하는 client에서 호출한다.

```ts
const hits = await client.rag.search("manuals", "반품 처리 절차", {topK:5});
const result = await client.rag.answer("manuals", "반품 승인은 누가 하나요?", {topK:5});
console.log(result.answer, result.citations);
```

HTTP 경로는 POST /rag/search, /rag/answer, /rag/index, /rag/delete다. Bearer와 x-aip-contract가 필요하다. 활성화와 client 색인 허용 여부는 인증된 capability catalog에서 탐색한다. 고정 입력 필드만 허용하고 응답의 계약 지문도 검사한다. TypeScript SDK는 검색 점수 범위와 순서, minScore, 순차 sourceId 및 중복 문서/chunk 참조를 검사한다. 답변은 비어 있거나 NUL을 포함하거나 1MiB를 초과하면 제공자 오류로 거부한다.

색인·삭제의 client 접근은 기본 false다. client_index:true를 설정하면 인증된 사용자가 자신의 corpus 문서를 수정할 수 있다. 이때 모든 corpus에 `max_owner_chunks`(principal 하나가 쓸 수 있는 chunk 수, `max_document_chunks` 이상 `max_corpus_chunks` 이하)를 지정해야 시작한다. 한 사용자가 corpus를 채워 다른 사용자의 색인을 막는 일을 막고 검색이 메모리에 올리는 chunk 수도 이 값으로 묶인다. `max_corpus_chunks`는 전체 상한으로 남으므로 `예상 사용자 수 × max_owner_chunks` 이상으로 두어야 예상 사용자 모두가 각 상한까지 사용할 수 있다(엔진 전체 용량 상한도 적용). 업무 승인 정책이 필요하면 이 옵션을 열지 않고 신뢰한 서버에서 RagEngine::index_document와 delete_document를 호출한다. 허용한 배포에서만 다음 API를 쓴다.

```ts
await client.rag.index("manuals", "return-policy-v1", "사내 반품 정책", plainText);
await client.rag.delete("manuals", "return-policy-v1");
```

## 영속성과 실행 경계

기본 저장소는 PostgreSQL JSONB vector와 실행 엔진의 exact cosine 검색이다. pgvector 설치가 필요 없으며 owner·corpus 조건을 저장소 조회에 적용한다. 문서 재색인은 기존 chunk와 transaction으로 교체한다. corpus 용량 확인과 교체는 advisory transaction lock으로 직렬화한다. embedding profile이 달라진 문서는 재색인 전 검색에서 거부한다. 교체형 저장소에서도 반환된 owner·corpus·중복 chunk identity·정규화된 vector를 엔진이 다시 검사한다. 메모리/PG 교체는 동일 문서·profile·고유 chunk index를 확인한 뒤 수행한다. 문서 청크 상한은 반복 청크를 할당하기 전에 검사하고, 각 embedding batch의 결과 개수·차원·유한성·정규화 가능성을 다음 batch 요청 전에 검사하여 잘못된 응답 이후의 외부 호출과 색인을 중단한다. 검색 시 기존 저장소나 교체형 저장소에서 반환된 문서 ID·chunk index·출처·원문도 제품의 절대 크기 및 문자열 한도로 재검사한다. 위반한 row는 검색 결과 또는 답변 provider에 전달하지 않고 저장소 오류로 거부한다. corpus의 chunk 설정을 낮췄다는 이유만으로 과거의 정상 chunk를 손상으로 판정하지 않는다. 검색 전용 corpus의 답변 요청은 embedding 호출 전에 거부한다.

서비스는 앱 schema 이름에서 파생한 aip_infra_<digest> schema에 저장하여 앱 migration 구조 지문에 인프라 테이블을 섞지 않는다. 별도 schema의 백업·삭제와 전용 RAG pool의 연결 예산은 [인프라 운영 경계](INFRASTRUCTURE.md)를 따른다.

엔진 상한은 차원 4096, corpus 100,000 chunks와 총 20,000,000 vector 값, topK 100, chunk 2048 Unicode 문자, 문서 4MiB다. 실제 설정은 더 작게 둔다. HTTP 본문은 기존 1MiB, SDK 색인 text는 900KiB다. JSON escaping이 많은 내용은 HTTP 한도에 먼저 도달할 수 있다. embedding batch 최대 32개, 입력당 8192 UTF-8 bytes 및 한 요청당 256KiB, 제공자 응답 8MiB, 답변 토큰 최대 4096이다. OpenAI-compatible named provider별 `max_in_flight`(기본 8, 1~64)를 적용하며 포화 시 `WIRE.LIMIT_EXCEEDED`를 반환하고 대기열을 늘리지 않는다. HTTP timeout은 `WIRE.REQUEST_TIMEOUT`으로 구별한다. 취소 후 로컬 슬롯은 회수되지만 원격 제공자의 실행·과금 취소는 보장하지 않으며, 제한은 프로세스·provider 인스턴스별 동시 호출 수이지 전역 token/금액 예산이 아니다. max_prompt_tokens는 tokenizer 측정치가 아니라 고정 template 여유 1024와 UTF-8 byte 수를 사용하는 보수적 예산이다.

검색은 owner 영역의 제한된 전체 chunk를 읽고 점수를 계산한다. 점수 계산은 64개마다 scheduler에 양보하고 기한을 검사하며 상위 topK만 유지해 전체 corpus 정렬을 피한다. ANN, hybrid/BM25, reranker, GraphRAG, 자동 데이터 동기화는 구현하지 않았다. 큰 corpus나 특수 모델에는 RagStore, EmbeddingProvider, AnswerProvider, RagAuthorizer를 서버에서 교체한다. JS/TS·Python 파서나 모델은 신뢰한 서버 bridge에 연결할 수 있지만 sandbox worker에 ctx.rag를 자동 주입하지는 않는다.

HTTP 실행은 worker 동시 quota와 제공자·전체 기한을 적용한다. 실행 전후 principal과 배포 상태를 검사해 처리 중 폐기된 신원에 결과를 반환하지 않는다. 색인·삭제가 커밋된 뒤 인증 폐기나 응답 유실이 일어날 수 있다. 외부 embedding 비용과 DB commit은 단일 transaction이 아니며 외부 요청의 exactly-once를 보장하지 않는다.

선택된 검색 결과는 반환 직전에, 답변용 출처는 생성 호출 전후에 owner·corpus·profile·문서 ID·chunk index·원문·출처를 다시 확인한다. PostgreSQL은 선택된 chunk만 단일 SQL snapshot에서 확인하고 메모리 저장소도 해당 key만 조회한다. 불일치 시 기존 `WIRE.DB_UNAVAILABLE`로 실패하며 오래된 답변을 그대로 반환하지 않는다. 엔진 authorizer도 반환 전, 답변 provider 호출 전, 색인 저장 전에 재검사한다. 여러 embedding batch를 쓰는 색인은 각 batch 전후에도 권한을 확인해 폐기 후의 추가 호출과 저장을 중단한다. 검색·답변은 최초 query embedding profile을 선택된 출처의 재검증까지 유지하고, 호출 중 profile 변경을 감지하면 provider 오류로 중단한다. 이는 관찰 시점 검증이며 외부 모델의 실제 변경이나 이미 진행 중인 호출을 강제로 막지는 않는다. 이 검사는 시점 단위이며 마지막 확인 이후의 변경까지 막는 분산 잠금이나 이미 전송된 provider 데이터를 회수하는 기능은 아니다. 겹친 색인/삭제의 최종 순서, 외부 저장소의 일관성은 별도 경계다.

검색 문서는 신뢰하지 않는 JSON data로 모델에 전달하고 tool 실행 권한을 주지 않는다. 출처는 검색한 문서 참조이며 답변의 사실성·인용 정확성·prompt injection 완전 차단을 증명하지 않는다. 실제 사용자 데이터 평가와 제공자의 데이터 보존 정책은 배포에서 확인한다.

## 검증과 근거

rag_engine, rag_pg_store, rag_providers 검사는 owner 격리, 교체 원자성, 용량 경쟁, 잘못된 vector·profile·응답, 기한·입력 크기를 확인한다. v6 rag_transport는 실제 HTTP·PostgreSQL에서 권한 폐기와 인프라 활성화 뒤 migration preflight를 검사한다. 통제된 provider HTTP fixture와 SDK 검사는 실제 유료 모델 계정 호출을 대신하지 않는다.

공식 계약은 [embedding](https://platform.openai.com/docs/api-reference/embeddings/create), [chat completion](https://platform.openai.com/docs/api-reference/chat/create), [PostgreSQL advisory lock](https://www.postgresql.org/docs/current/explicit-locking.html#ADVISORY-LOCKS)을 참고했다. 타 프로젝트 구현을 복사하지 않았다.
