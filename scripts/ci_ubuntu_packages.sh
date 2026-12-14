#!/usr/bin/env bash
# Fixture tools come from the runner's signed Ubuntu archive. Other preinstalled
# repositories can expire independently and are not needed by these jobs.
set -euo pipefail
source_list=/etc/apt/sources.list.d/ubuntu.sources
if [[ ! -s $source_list ]]; then
    source_list=/etc/apt/sources.list
fi
test -s "$source_list"
apt=(sudo -n apt-get -qy -o Acquire::Retries=4
     -o "Dir::Etc::sourcelist=$source_list" -o Dir::Etc::sourceparts=-
     -o APT::Get::List-Cleanup=false)
"${apt[@]}" update
"${apt[@]}" install --no-install-recommends "$@"
