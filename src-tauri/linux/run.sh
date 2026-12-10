#!/bin/bash
# The webview spike on Linux in Docker (see Dockerfile). From the repository:
#   src-tauri/linux/run.sh build              the image, then the spike inside it
#   src-tauri/linux/run.sh seed
#   src-tauri/linux/run.sh run heavy-screens.js
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
docker=${DOCKER:-docker}
image=brevduva-spike-linux
if [ "${1:-}" = build ]; then "$docker" build -q -t $image "$here" >/dev/null; fi
"$docker" volume create brevduva-spike-work >/dev/null
"$docker" run --rm -e TIMEOUT --shm-size=1g -v "$repo:/repo:ro" -v brevduva-spike-work:/work $image \
  bash -c 'chown spike:spike /work && exec su spike -c "PATH=/opt/cargo/bin:/usr/local/bin:/usr/bin:/bin RUSTUP_HOME=/opt/rustup CARGO_HOME=/work/.cargo TIMEOUT=\$TIMEOUT bash /repo/src-tauri/linux/inside.sh $*"' -- "$@"
