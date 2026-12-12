#!/usr/bin/env bash
# Only promote the archive already covered by the published release attestation.
set -euo pipefail
scratch=$(mktemp -d "$RUNNER_TEMP/gh-npm.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
version=${RELEASE_TAG#v}
file="goldenhoop-client-$version.tgz"
bash scripts/ci_published_release.sh "$scratch" --pattern "$file"
cd "$scratch"
hash=$(jq -er --arg file "$file" '.files[$file].sha256 | select(test("^[a-f0-9]{64}$"))' GOLDENHOOP-RELEASE.json)
printf '%s  %s\n' "$hash" "$file" | sha256sum --strict --check
tar -xOzf "$file" package/package.json |
  jq -e --arg version "$version" '.name == "@goldenhoop/client" and .version == $version' >/dev/null
unset GH_TOKEN NODE_AUTH_TOKEN NPM_TOKEN
registry=https://registry.npmjs.org
metadata="$registry/@goldenhoop%2fclient/$version"
integrity="sha512-$(openssl dgst -sha512 -binary "$file" | openssl base64 -A)"
status=$(curl --silent --show-error --max-time 30 --retry 3 --output metadata.json --write-out '%{http_code}' "$metadata")
case "$status" in
  200) ;;
  404)
    channel=latest
    if [[ $version == *-* ]]; then channel=next; fi
    npm publish "$file" --provenance --access public --tag "$channel" --ignore-scripts --registry "$registry"
    curl --fail --silent --show-error --retry-all-errors --retry 5 --max-time 30 --output metadata.json "$metadata"
    ;;
  *) printf 'npm returned HTTP %s\n' "$status" >&2; exit 1 ;;
esac
jq -e --arg version "$version" --arg hash "$integrity" \
  '.name == "@goldenhoop/client" and .version == $version and .dist.integrity == $hash' metadata.json >/dev/null
printf 'Verified npm archive `%s` and its SHA-512 integrity.\n' "$file" >> "$GITHUB_STEP_SUMMARY"
