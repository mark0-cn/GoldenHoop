#!/usr/bin/env bash
# Only used by the isolated backup fixture when the runner lacks matching
# clients. The service file contains credentials for the disposable servers.
set -euo pipefail
tool=${0##*/}
client=(docker run --rm --pull=never --read-only --cap-drop ALL --security-opt no-new-privileges
        --user "$(id -u):$(id -g)" --label "dev.goldenhoop.backup-client=$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT"
        --entrypoint "/usr/lib/postgresql/17/bin/$tool")
case "$tool" in
  psql|pg_dump)
    [[ $PGSERVICEFILE == "$TMPDIR"/gh-backup-contract-*/pg_service.conf && -f $PGSERVICEFILE && ! -L $PGSERVICEFILE ]]
    # The two test servers publish random ports only on the disposable runner's loopback.
    exec "${client[@]}" --network host -e PGCONNECT_TIMEOUT -e PGSERVICEFILE=/run/services \
      --mount "type=bind,src=$PGSERVICEFILE,dst=/run/services,readonly" postgres:17-bookworm "$@"
    ;;
  pg_restore)
    [[ $# == 3 && $1 == --exit-on-error && $2 == --file=- && $3 == "$TMPDIR"/gh-backup-contract-*/*.dump ]]
    exec "${client[@]}" --network none -i postgres:17-bookworm "$1" "$2" < "$3"
    ;;
  *) exit 64 ;;
esac
