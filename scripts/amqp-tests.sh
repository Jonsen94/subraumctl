#!/usr/bin/env bash
# Run the ignored AMQP tests against a throwaway RabbitMQ container.
# Opt-in and local only: needs Docker (or CONTAINER_RUNTIME=podman).
set -euo pipefail

runtime="${CONTAINER_RUNTIME:-docker}"
port="${SUBRAUMCTL_TEST_AMQP_PORT:-25672}"
name="subraumctl-amqp-test-$$"

"$runtime" run --detach --rm --name "$name" \
  --publish "127.0.0.1:${port}:5672" rabbitmq:4-alpine >/dev/null
trap '"$runtime" stop "$name" >/dev/null' EXIT

echo "Waiting for RabbitMQ on 127.0.0.1:${port}…"
for _ in $(seq 60); do
  # Read the log rather than exec'ing a diagnostics command: running the CLI
  # tools while the server boots races it for the Erlang cookie.
  if "$runtime" logs "$name" 2>&1 | grep -q "Server startup complete"; then
    ready=1
    break
  fi
  sleep 1
done
[ -n "${ready:-}" ] || { echo "RabbitMQ did not start" >&2; exit 1; }

export SUBRAUMCTL_TEST_AMQP_URL="amqp://127.0.0.1:${port}/%2f"
cargo test --all-features --test heizung_amqp --test pizzamat_amqp \
  --test soundboard_amqp -- --ignored "$@"
