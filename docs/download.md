# Download GoldenHoop

[简体中文](download.zh-CN.md) · [Getting started](getting-started.md) · [All releases](https://github.com/mark0-cn/GoldenHoop/releases)

For a new Linux x86-64 installation, start with the installer below. If you already have an API URL and token, [connect your application](clients.md).

<a name="installer"></a>

## Start the installer

Open an empty directory on the installation host and paste the whole block into Bash. It downloads the installer for [v0.1.0-beta.5](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.5) and checks it against the same release’s SHA-256 list. Only a successful verification starts the menu.

<!-- snippet:source install-release -->
```bash
release_tag=v0.1.0-beta.5
(
  set -euo pipefail
  base="https://github.com/mark0-cn/GoldenHoop/releases/download/$release_tag"
  sums=$(mktemp)
  trap 'rm -f -- "$sums"' EXIT
  fetch=(-q -fsSL --proto '=https' --proto-redir '=https' --http1.1
         --connect-timeout 12 --speed-limit 1 --speed-time 45 --retry 5 --retry-all-errors)
  curl "${fetch[@]}" "$base/goldenhoop-install.sh" -o goldenhoop-install.sh
  curl "${fetch[@]}" "$base/SHA256SUMS" -o "$sums"
  awk '$2 == "goldenhoop-install.sh" {print; n++} END {exit n != 1}' "$sums" |
    sha256sum --strict -c -
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

The published beta.5 installer displays Chinese prompts. To try the language selector and resumable downloads, use a [development build](#development) and its [download settings](interactive-installation.md#downloads). <!-- historical-release -->

On a new host, an interactive terminal offers **1** for a single host, **2** for a hibernating desktop, **3** for Kubernetes, **4** for a host and a cluster together, or **5** for custom installation. To create a cluster, choose **3**, then **1** for K3s on this host or **2** for multiple servers.

In the earlier v0.1.0-beta.3 menu, **6** requires an existing cluster. Download the wizard above to create a new one. <!-- historical-release -->

Check the [host requirements](interactive-installation.md#start-installer). After installation, [run your first sandbox in the console](getting-started.md#first-sandbox) or [read your connection settings](quickstart.md#managed-service) to run the Python or Rust example.

<a name="assets"></a>

## Choose a release file

Download files from [the same release](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.5). The online wizard retrieves the components you select.

| Goal | Files |
| --- | --- |
| Start the wizard | [goldenhoop-install.sh](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/goldenhoop-install.sh) and [SHA256SUMS](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/SHA256SUMS) |
| Install without network access | Add [the offline archive](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/goldenhoop-offline-linux-amd64-0.1.0-beta.5.tar.gz) and prepare the [host dependencies](#offline). |
| Deploy manually | Use the [host programs](quickstart.md#download-release), [Docker Compose launcher](quickstart.md#docker-compose), [desktop bundle](desktop.md) or [Kubernetes package](kubernetes-installation.md). |
| Connect an application | Install the matching [Python SDK](quickstart.md) or [Rust SDK](quickstart-rust.md). Check the release assets for the TypeScript SDK. |
| Check versions and file integrity | [Release manifest](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/GOLDENHOOP-RELEASE.json) and [checksums](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.5/SHA256SUMS) |

<a name="offline"></a>

## Install offline

Copy the script, checksum list and offline archive into one directory on the target host. Prepare the OS packages and runtime for the selected mode. If the release includes a matching Ubuntu dependency archive, put it in that directory as well. Keep the archives intact.

<!-- snippet:source install-offline -->
```bash
(
  set -euo pipefail
  offline=goldenhoop-offline-linux-amd64-0.1.0-beta.5.tar.gz
  for file in goldenhoop-install.sh "$offline"; do
    awk -v file="$file" '$2 == file {print; n++} END {exit n != 1}' SHA256SUMS |
      sha256sum --strict -c -
  done
  printf '%s\n' "$PWD/$offline"
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

Press **S** to switch to offline installation, enter the printed archive path and choose the deployment. In v0.1.0-beta.3, enter **4** for the offline path and then choose the deployment. <!-- historical-release -->

<a name="development"></a>

## Try a development build

To try changes that have yet to ship, run the examples from source or download the packages from one successful check on a dedicated test host.

**Run the source examples.** On an Ubuntu 24.04 x86-64 test machine, prepare [Docker and the build tools](development/verification.md#run-the-quickstart-from-source). This builds the checked-out code, runs the Python, Rust and CLI examples, verifies cleanup and stops the demo service.

```bash
git clone --depth 1 https://github.com/mark0-cn/GoldenHoop.git
cd GoldenHoop
python3 -B scripts/check.py source-quickstart
```

**Install a candidate on a test host.** For normal use, choose the [published installer](#installer). A candidate is useful when you need a specific reviewed change before release.

1. Copy the full 40-character SHA of the desired commit on [main](https://github.com/mark0-cn/GoldenHoop/commits/main/). For a merged PR, use its merge commit.
2. Open a successful [scheduled Acceptance run](https://github.com/mark0-cn/GoldenHoop/actions/workflows/stage-acceptance.yml?query=event%3Aschedule) or the merged PR’s full **Checks and documentation** run. Under **Artifacts** look for both `release-acceptance-report` and `goldenhoop-installers-candidate`. Copy the number after `/actions/runs/` from the run URL. Ordinary documentation deployments have no installer.
3. In an empty directory, run the block below with an authenticated GitHub CLI (`gh`) and `jq`. GitHub tests a temporary merge for PRs, so the command compares the tested file tree with your chosen commit and checks the two installer files against the acceptance report.

<!-- snippet:source install-candidate -->
```bash
(
  set -euo pipefail
  repo=mark0-cn/GoldenHoop
  read -rp 'Successful run ID: ' run
  read -rp 'Reviewed main commit (40 hex characters): ' commit
  [[ $run =~ ^[0-9]+$ && $commit =~ ^[0-9a-f]{40}$ ]]
  gh api "repos/$repo/actions/runs/$run" | jq -e --arg repo "$repo" '
    .conclusion == "success" and .head_repository.full_name == $repo and
    ((.event == "schedule" and .head_branch == "main" and .path == ".github/workflows/stage-acceptance.yml")
     or (.event == "pull_request" and .path == ".github/workflows/ci.yml"))' >/dev/null
  gh run download "$run" -R "$repo" -n release-acceptance-report
  tested=$(jq -er --arg id "$run" 'select(.run_id == $id and .result == "passed") |
    .source_commit' release-acceptance-report.json)
  [[ $tested =~ ^[0-9a-f]{40}$ ]]
  tree=$(gh api "repos/$repo/git/commits/$commit" --jq .tree.sha)
  [[ $tree =~ ^[0-9a-f]{40}$ && $tree == "$(gh api "repos/$repo/git/commits/$tested" --jq .tree.sha)" ]]
  gh run download "$run" -R "$repo" -n goldenhoop-installers-candidate
  version=$(jq -er --arg id "$run" --arg sha "$tested" \
    'select(.run_id == $id and .source_commit == $sha) | .version' installer-acceptance.json)
  [[ $version =~ ^[0-9][a-z0-9.-]*$ ]]
  offline="goldenhoop-offline-linux-amd64-$version.tar.gz"
  for file in goldenhoop-install.sh "$offline"; do
    digest=$(jq -er --arg file "$file" '.installer.assets[$file]' release-acceptance-report.json)
    [[ $digest =~ ^[0-9a-f]{64}$ ]]
    printf '%s  %s\n' "$digest" "$file" | sha256sum --strict -c -
  done
  printf '%s\n' "$PWD/$offline"
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

Choose **S** (or **4** on earlier menus), enter the printed path and select **Single-host sandbox**. For K3s or host dependencies, fetch the matching dependency archive from that run. If either artifact has expired, use the [source example](development/verification.md#run-the-quickstart-from-source) or a later verified build.
