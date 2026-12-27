# FINAL-15 (toxiproxy 부분): ops-gaps `service-postgres-17`의 bind 충돌

## 증상

ops-gaps.yml run 52053737048 (a1251b5a), job `service-postgres-17`에서 `product/tests/ops09-network-partition.test.mjs`의 5개 테스트가 모두
`toxiproxy POST /proxies: 500 listen tcp 127.0.0.1:55660: bind: address already in use`로 실패했다. 다른 job은 성공했다.

## 원인

워크플로가 toxiproxy의 listen 주소(`127.0.0.1:55660`)를 `--network host`로 띄웠고, 55660은 Linux의 임시(ephemeral) 포트 범위
`32768-60999` 안에 있다. 앞선 soak 단계들이 만든 클라이언트 연결이 55660을 자기 출발 포트로 쥐고 있으면, 커널은 그 포트를 listen 용도로
bind 하지 못하게 한다. 즉 포트가 "다른 서버가 쓰는 중"이 아니라 "다른 연결의 출발 포트"여서 생기는 우연한 충돌이다.

### 재현 (Linux, 로컬 docker)

임시 포트 범위를 55660 한 개로 좁히면 결정적으로 재현된다. Go 프로그램이 로컬 listener에 접속한 뒤, 자기 출발 포트에 `net.Listen`을 한다.

```
docker run --sysctl net.ipv4.ip_local_port_range="55660 55660" golang:alpine ...
client source 127.0.0.1:55660
listen on the client's source port: listen tcp 127.0.0.1:55660: bind: address already in use
```

CI의 오류 메시지와 같은 `bind: address already in use`다.

## 수정 (원인 제거, 테스트를 느슨하게 하지 않음)

- `.github/workflows/ops-gaps.yml`: BIND와 LISTEN을 `127.0.0.1:25660`으로 옮긴다. 25660은 임시 범위(Linux 32768-60999, macOS 49152-65535) 밖이다.
- `.github/workflows/long-soak.yml`: 같은 이유로 55660을 25660, MySQL soak의 55661을 25661로 옮긴다.
- `product/tests/ops09-network-partition.test.mjs`: 기본값을 25660으로 바꾸고, 시작할 때 bind/listen 포트가 이 호스트의 임시 범위
  (Linux `/proc/sys/net/ipv4/ip_local_port_range`, macOS `sysctl net.inet.ip.portrange.first/last`) 안이면 이유를 적은 메시지로 즉시 실패시킨다.
  같은 실수가 다시 들어오면 CI에서 무작위로 터지는 대신 첫 줄에서 설명과 함께 실패한다.

## 검증

- 로컬: docker toxiproxy 컨테이너(`-p 127.0.0.1:25660:25660`), 업스트림 PostgreSQL 17.

```
node --test product/tests/ops09-network-partition.test.mjs
ℹ pass 5 / fail 0
OPS09_PARTITION: blackhole slowest 5006 ms, reset 7 ms, closed 4 ms
```

- CI 재검증: ops-gaps.yml run 52069125883 (e3bf1a35, workflow_dispatch on main), 전 job success. `service-postgres-17`의 toxiproxy 단계
  "Network partition between the service and PostgreSQL through toxiproxy (OPS-09)"가 success (이전 run 52053737048은 5건 모두 EADDRINUSE).

커밋: b98e35ef (main).
