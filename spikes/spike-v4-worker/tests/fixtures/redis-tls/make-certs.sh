#!/bin/bash
# Throwaway CA and a Redis server certificate valid for the DNS name `localhost` only (no IP address: connecting by 127.0.0.1 must fail
# host-name verification), plus an unrelated CA that must never be trusted. Fixture material only; nothing here is a secret.
# Usage: make-certs.sh <output directory>
set -euo pipefail
cd "$1"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=aip-redis-fixture-ca" -keyout ca.key -out ca.crt 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout server.key -out server.csr 2>/dev/null
printf 'subjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n' > ext.cnf
openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 2 -extfile ext.cnf -out server.crt 2>/dev/null
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=aip-redis-fixture-other-ca" -keyout other.key -out other.crt 2>/dev/null
# Redis runs as an unprivileged user inside its container.
chmod 644 ./*.crt ./*.key
