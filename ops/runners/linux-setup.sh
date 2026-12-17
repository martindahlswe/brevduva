#!/bin/bash
# First-boot setup of brevduva-ci-linux (Ubuntu 22.04), run by cloud-init as root. create.sh fills in
# __RUNNER_TOKEN__ (a registration token, valid one hour) when it starts the machine: the token is never in git.
# Everything the CI and Release jobs need is installed once and kept: the machine is not rebuilt between jobs.
set -euo pipefail
exec > >(tee -a /var/log/brevduva-ci-setup.log) 2>&1

REPO=martindahlswe/brevduva
RUNNER_NAME=brevduva-ci-linux
RUNNER_LABELS=brevduva-linux
RUNNER_VERSION=2.339.1
RUNNER_SHA256=54f810059f43463d2caf9d57fec2fc04fab8f57fd207c6d77be57ff7f07ba11f
RUNNER_TOKEN='__RUNNER_TOKEN__'

export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get -y upgrade
# The Tauri build (ci.yml/release.yml), llama.cpp's C++ and bindgen (clang, libclang, cmake), the packages (file,
# rpm), the start check (xvfb, dbus), the test stack and the distro installs (Docker), the release upload (gh, below)
apt-get install -y --no-install-recommends \
  build-essential pkg-config clang libclang-dev cmake git curl ca-certificates gnupg jq unzip zip file rpm \
  xvfb xauth dbus-x11 libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev \
  libssl-dev docker.io docker-compose-v2 unattended-upgrades

# gh, from GitHub's own package archive
install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://cli.github.com/packages/githubcli-archive-keyring.gpg -o /etc/apt/keyrings/githubcli-archive-keyring.gpg
chmod 0644 /etc/apt/keyrings/githubcli-archive-keyring.gpg
echo "deb [arch=amd64 signed-by=/etc/apt/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main" \
  > /etc/apt/sources.list.d/github-cli.list
apt-get update && apt-get install -y gh

# The account the jobs run as: no sudo (the workflows skip their apt-get step on this machine); Docker, which the test
# stack and the distro installs need
id runner >/dev/null 2>&1 || useradd --create-home --shell /bin/bash runner
usermod -aG docker runner

# Rust (the jobs run `rustup toolchain install stable` themselves)
sudo -iu runner bash -c 'curl --proto =https --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable'

# The guard: GitHub runs it before every job. Only this repository's pushes to main, its release tags and runs
# started by hand (which need write access) get this machine; any other job (a pull request, a fork's above all) is
# refused before a single step runs. It is on the machine, not in the repository, so a pull request can't change it.
install -d -m 0755 /opt/brevduva-ci
cat > /opt/brevduva-ci/guard.sh <<'GUARD'
#!/bin/bash
refuse() { echo "::error::brevduva-ci runner: refused ($1): only pushes to main, v* tags and manual runs of $want run here"; exit 1; }
want=martindahlswe/brevduva
[ "${GITHUB_REPOSITORY:-}" = "$want" ] || refuse "repository ${GITHUB_REPOSITORY:-none}"
case "${GITHUB_EVENT_NAME:-}" in
  push) case "${GITHUB_REF:-}" in refs/heads/main|refs/tags/v*) ;; *) refuse "push to ${GITHUB_REF:-none}" ;; esac ;;
  workflow_dispatch) ;;
  *) refuse "event ${GITHUB_EVENT_NAME:-none}" ;;
esac
echo "brevduva-ci runner: ${GITHUB_EVENT_NAME} on ${GITHUB_REF} by ${GITHUB_ACTOR:-?}: allowed"
GUARD
chmod 0755 /opt/brevduva-ci/guard.sh

# The runner itself, checked against the hash its release notes give
cd /home/runner
curl -fsSL -o runner.tar.gz "https://github.com/actions/runner/releases/download/v${RUNNER_VERSION}/actions-runner-linux-x64-${RUNNER_VERSION}.tar.gz"
echo "${RUNNER_SHA256}  runner.tar.gz" | sha256sum -c -
sudo -u runner mkdir -p actions-runner
sudo -u runner tar xzf runner.tar.gz -C actions-runner
rm runner.tar.gz
cd actions-runner
./bin/installdependencies.sh
sudo -u runner ./config.sh --unattended --replace --url "https://github.com/${REPO}" --token "${RUNNER_TOKEN}" \
  --name "${RUNNER_NAME}" --labels "${RUNNER_LABELS}" --work _work
RUNNER_TOKEN=
# the guard, and the tools' paths, for every job
cat >> .env <<'ENV'
ACTIONS_RUNNER_HOOK_JOB_STARTED=/opt/brevduva-ci/guard.sh
ENV
echo "PATH=/home/runner/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" >> .env
chown runner:runner .env
./svc.sh install runner
./svc.sh start

# Docker's leftovers (the test stack's images, the distro containers) and old builds, once a week
cat > /etc/cron.weekly/brevduva-ci-clean <<'CLEAN'
#!/bin/sh
docker system prune -af --filter "until=168h" >/dev/null 2>&1 || true
CLEAN
chmod 0755 /etc/cron.weekly/brevduva-ci-clean

# the user-data (with the used token in it) is no longer needed on disk
rm -f /var/lib/cloud/instance/user-data.txt /var/lib/cloud/instance/scripts/part-* 2>/dev/null || true
echo "brevduva-ci-linux: setup done"
