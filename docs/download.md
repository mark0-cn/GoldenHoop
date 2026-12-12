# Download GoldenHoop

[简体中文](download.zh-CN.md) · [Getting started](getting-started.md) · [All releases](https://github.com/mark0-cn/GoldenHoop/releases)

For a new Linux x86-64 installation, start with the installer below. If you already have an API URL and token, [connect your application](clients.md).

<a name="installer"></a>

## Start the installer

Open an empty directory on the installation host and paste the whole block into Bash. It downloads the installer for [v0.1.0-beta.3](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.3) and checks it against the same release’s SHA-256 list. Only a successful verification starts the menu.

<!-- snippet:source install-release -->
```bash
release_tag=v0.1.0-beta.3
(
  set -o pipefail
  base="https://github.com/mark0-cn/GoldenHoop/releases/download/$release_tag"
  curl -fsSL --retry 3 --proto '=https' "$base/goldenhoop-install.sh" -o goldenhoop-install.sh &&
  curl -fsSL --retry 3 --proto '=https' "$base/SHA256SUMS" |
    awk '$2 == "goldenhoop-install.sh" {print; n++} END {exit n != 1}' |
    sha256sum --strict -c - &&
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

The v0.1.0-beta.3 menu uses **2** for a standard sandbox, **1** for a hibernating desktop and **6** to deploy into an existing Kubernetes cluster. On that release, prepare Docker Engine, Compose v2 and gVisor (`runsc`) before choosing **2**. <!-- historical-release -->

For the published wizard, [read the managed settings](quickstart.md#managed-service) and run the Python or Rust example. With a console-enabled build, follow [the browser walkthrough](getting-started.md#first-sandbox). Check [host requirements](interactive-installation.md#start-installer) before installing.

<a name="assets"></a>

## Choose a release file

Download files from [the same release](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.3). The online wizard retrieves the components you select.

| Goal | Files |
| --- | --- |
| Start the wizard | [goldenhoop-install.sh](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.3/goldenhoop-install.sh) and [SHA256SUMS](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.3/SHA256SUMS) |
| Install without network access | Add [the offline archive](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.3/goldenhoop-offline-linux-amd64-0.1.0-beta.3.tar.gz) and prepare the [host dependencies](#offline). |
| Deploy manually | Use the [host programs](quickstart.md#download-release), [Docker Compose launcher](quickstart.md#docker-compose), [desktop bundle](desktop.md) or [Kubernetes package](kubernetes-installation.md). |
| Connect an application | Install the matching [Python SDK](quickstart.md) or [Rust SDK](quickstart-rust.md). Check the release assets for the TypeScript SDK. |
| Check versions and file integrity | [Release manifest](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.3/GOLDENHOOP-RELEASE.json) and [checksums](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-beta.3/SHA256SUMS) |

<a name="offline"></a>

## Install offline

Copy the script, checksum list and offline archive into one directory on the target host. Prepare the OS packages and runtime for the selected mode. If the release includes a matching Ubuntu dependency archive, put it in that directory as well. Keep the archives intact.

<!-- snippet:source install-offline -->
```bash
(
  set -euo pipefail
  offline=goldenhoop-offline-linux-amd64-0.1.0-beta.3.tar.gz
  for file in goldenhoop-install.sh "$offline"; do
    awk -v file="$file" '$2 == file {print; n++} END {exit n != 1}' SHA256SUMS |
      sha256sum --strict -c -
  done
  printf '%s\n' "$PWD/$offline"
  sudo bash goldenhoop-install.sh
)
```
<!-- /snippet -->

Select **Switch online or offline installation** (`S`), enter the printed archive path and choose the deployment. In v0.1.0-beta.3, enter **4** for the offline path and then choose the deployment. <!-- historical-release -->

<a name="development"></a>

## Try a development build

The screenshot in the repository shows the development console. The v0.1.0-beta.3 release uses the earlier wizard and supports an existing Kubernetes cluster. To try the console, K3s setup or TypeScript SDK, use a build that includes them. <!-- historical-release -->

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
