#!/usr/bin/env bash
set -euo pipefail

args=(--batch-mode --strict-checksums -DskipTests -Dmaven.javadoc.skip=true -Dcheckstyle.skip package)
case "${1:?expected MAVEN_OFFLINE}" in
  1) exec mvn --offline "${args[@]}" ;;
  0) ;;
  *) echo 'MAVEN_OFFLINE must be 0 or 1' >&2; exit 1 ;;
esac

# Retry only a failed dependency transfer, keeping the partial local repository.
# The second invocation ignores Maven's negative cache for the failed transfer.
log=$(mktemp)
trap 'rm -f -- "$log"' EXIT
if mvn "${args[@]}" 2>&1 | tee "$log"; then
  exit 0
fi
if ! grep -Eiq 'Could not transfer artifact .*([Ss]tatus( code)?[: ]+(429|502|503|504)\b|Too Many Requests|Connection reset|Read timed out)' "$log"; then
  exit 1
fi
echo 'Maven dependency transfer temporarily unavailable; retrying once after 60s.' >&2
sleep 60
mvn --update-snapshots "${args[@]}"
