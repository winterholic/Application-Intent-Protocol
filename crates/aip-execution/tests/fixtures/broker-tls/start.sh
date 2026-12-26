#!/bin/bash
set -e
id=$(/opt/kafka/bin/kafka-storage.sh random-uuid)
/opt/kafka/bin/kafka-storage.sh format -t "$id" -c /fixture/kafka.properties --add-scram 'SCRAM-SHA-512=[name=aipscram,password=scrampw]' --ignore-formatted
exec /opt/kafka/bin/kafka-server-start.sh /fixture/kafka.properties
