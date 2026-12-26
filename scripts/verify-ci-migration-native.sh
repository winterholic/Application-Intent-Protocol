#!/usr/bin/env bash
# Dedicated, direct-endpoint PostgreSQL for Verify's migration backend-interruption
# regressions. The existing mapped service remains available to the other crates.
set -euo pipefail
set +x
umask 077

if [[ "${AIP_VERIFY_CI_NATIVE_MIGRATION:-}" != 1 || "${GITHUB_ACTIONS:-}" != true || "${RUNNER_OS:-}" != Linux || ! -d "${RUNNER_TEMP:-}" ]]; then
  echo "Dedicated migration fixture requires explicit Linux GitHub Actions mode." >&2
  exit 2
fi
for tool in docker psql cargo python3 timeout; do
  command -v "$tool" >/dev/null || { echo "Missing migration fixture tool: $tool" >&2; exit 1; }
done
cd "$(dirname "$0")/.."

nonce=$(python3 -c 'import secrets; print(secrets.token_hex(12))')
[[ "$nonce" =~ ^[0-9a-f]{24}$ ]]
name="aip-verify-migrate-$nonce"
label="org.aip.verify.migration-fixture"
state=$(mktemp -d "$RUNNER_TEMP/aip-migration-native.XXXXXXXX")
cid=''
cleanup() {
  local result=$? candidate='' owned=''
  trap - EXIT HUP INT TERM
  # Only remove a container bearing this run's unguessable ownership marker.
  # The name fallback covers an interrupted create before cidfile was saved.
  candidate="$cid"
  if [[ -z "$candidate" && -s "$state/cid" ]]; then
    candidate=$(cat "$state/cid")
  fi
  if [[ -z "$candidate" ]]; then
    candidate="$name"
  elif [[ ! "$candidate" =~ ^[0-9a-f]{64}$ ]]; then
    echo "Malformed migration fixture container ID; refusing cleanup." >&2
    result=1
    candidate=''
  fi
  if [[ -n "$candidate" ]]; then
    if owned=$(docker inspect --format '{{ index .Config.Labels "org.aip.verify.migration-fixture" }}' "$candidate" 2>/dev/null); then
      if [[ "$owned" != "$nonce" ]]; then
        echo "Migration fixture ownership mismatch; refusing cleanup." >&2
        result=1
      elif ! docker rm --force --volumes "$candidate" >/dev/null; then
        echo "Migration fixture cleanup failed." >&2
        result=1
      fi
    elif [[ -n "$cid" || -s "$state/cid" ]]; then
      echo "Could not verify migration fixture cleanup." >&2
      result=1
    fi
  fi
  rm -rf -- "$state"
  exit "$result"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

# A race after this probe can only fail the run: the fresh random login and
# verified SQL endpoint below must both match before any migration test runs.
port=$(python3 - <<'PY'
import secrets
import socket
for _ in range(100):
    port = 55000 + secrets.randbelow(4500)
    with socket.socket() as s:
        try:
            s.bind(("127.0.0.1", port))
        except OSError:
            continue
        print(port)
        break
else:
    raise SystemExit("No private migration fixture port available")
PY
)
if [[ ! "$port" =~ ^[0-9]{5}$ ]] || (( port < 55000 || port >= 59500 )); then
  echo "Invalid dedicated migration fixture port." >&2
  exit 1
fi
export POSTGRES_USER="aip_migrate_$nonce"
export POSTGRES_DB="aip_test_migrate_$nonce"
export POSTGRES_PASSWORD
POSTGRES_PASSWORD=$(python3 -c 'import secrets; print(secrets.token_hex(32))')
[[ "$POSTGRES_PASSWORD" =~ ^[0-9a-f]{64}$ ]]
# Ephemeral synthetic secret, not a service credential. Mask it if a failing
# test prints any connection details. Never pass it in Docker command args.
printf '::add-mask::%s\n' "$POSTGRES_PASSWORD"
export POSTGRES_INITDB_ARGS='--auth-host=scram-sha-256 --auth-local=scram-sha-256'
export POSTGRES_HOST_AUTH_METHOD=scram-sha-256
db="$POSTGRES_DB"
role="$POSTGRES_USER"
export AIP_TEST_DATABASE_URL="host=127.0.0.1 port=$port dbname=$db user=$role password=$POSTGRES_PASSWORD"
export AIP_TEST_ADMIN_URL="host=127.0.0.1 port=$port dbname=postgres user=$role password=$POSTGRES_PASSWORD"

# Reuse the official postgres:17 image already pulled for the core service.
# No host mounts, no extra capabilities, and no published/translated ports.
# Host networking is needed only for this direct-endpoint fixture; the server
# itself binds exclusively to the explicit high loopback port.
docker create --pull=never --network host --name "$name" --label "$label=$nonce" --cidfile "$state/cid" \
  --env POSTGRES_USER --env POSTGRES_DB --env POSTGRES_PASSWORD --env POSTGRES_INITDB_ARGS --env POSTGRES_HOST_AUTH_METHOD \
  postgres:17 -c listen_addresses=127.0.0.1 -c "port=$port" -c fsync=on -c synchronous_commit=on -c password_encryption=scram-sha-256 >/dev/null
cid=$(cat "$state/cid")
[[ "$cid" =~ ^[0-9a-f]{64}$ ]]
[[ $(docker inspect --format '{{ index .Config.Labels "org.aip.verify.migration-fixture" }}' "$cid") == "$nonce" ]]
unset POSTGRES_USER POSTGRES_DB POSTGRES_PASSWORD POSTGRES_INITDB_ARGS POSTGRES_HOST_AUTH_METHOD
docker start "$cid" >/dev/null

# Verify actual server identity on both explicit endpoints, not just readiness.
identity() {
  local dsn="$1" expected_db="$2"
  timeout 5s psql -X -q -v ON_ERROR_STOP=1 -At "$dsn" -c "
    SELECT CASE WHEN host(inet_server_addr())='127.0.0.1'
      AND inet_server_port()=$port AND current_database()='$expected_db'
      AND current_user='$role'
      AND current_setting('server_version_num')::int BETWEEN 170000 AND 179999
      AND current_setting('listen_addresses')='127.0.0.1'
      AND current_setting('fsync')='on' AND current_setting('synchronous_commit')='on'
      AND current_setting('password_encryption')='scram-sha-256'
      AND EXISTS (SELECT 1 FROM pg_hba_file_rules WHERE type LIKE 'host%')
      AND NOT EXISTS (SELECT 1 FROM pg_hba_file_rules WHERE error IS NOT NULL
        OR (type LIKE 'host%' AND auth_method <> 'scram-sha-256'))
      THEN 'ok' ELSE 'unsafe' END;"
}
ready=0
for (( attempt=0; attempt<90; attempt++ )); do
  if db_identity=$(identity "$AIP_TEST_DATABASE_URL" "$db" 2>/dev/null) &&
     [[ "$db_identity" == ok ]] &&
     admin_identity=$(identity "$AIP_TEST_ADMIN_URL" postgres 2>/dev/null) &&
     [[ "$admin_identity" == ok ]]; then
    ready=1
    break
  fi
  sleep 1
done
if (( ready != 1 )); then
  echo "Dedicated PostgreSQL 17 fixture failed strict server identity preflight." >&2
  exit 1
fi
printf 'Dedicated migration PostgreSQL 17 direct loopback fixture verified (port %s).\n' "$port"

# Full package, default feature set, no skips and no fail-fast, just as before
# the workspace split. A failure (or failed fixture cleanup) fails Verify.
cargo test -p aip-migrate --locked --no-fail-fast
