#!/bin/bash
# Throwaway CA, a broker certificate for 127.0.0.1/localhost, a PKCS12 keystore for Kafka, and an unrelated CA that must never be trusted.
# Usage: make-certs.sh <output directory>. Fixture material only; nothing here is a secret.
set -euo pipefail
cd "$1"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=aip-fixture-ca" -keyout ca.key -out ca.crt 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout server.key -out server.csr 2>/dev/null
printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n' > ext.cnf
openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 2 -extfile ext.cnf -out server.crt 2>/dev/null
openssl pkcs12 -export -in server.crt -inkey server.key -certfile ca.crt -name broker -passout pass:fixturepw -out server.p12
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=aip-fixture-other-ca" -keyout other.key -out other.crt 2>/dev/null
# The brokers run as unprivileged users inside their containers.
chmod 644 ./*.crt ./*.key ./*.p12
