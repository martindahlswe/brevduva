# The webview spike on Linux (WebKitGTK), in a container with a virtual display (docs/webview-spike.md). Software
# rendering without a GPU: right for "does it work, and how does it compare with Electron under the same conditions",
# not for absolute frame times. Build and run with linux/run.sh.
FROM debian:trixie

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential curl ca-certificates pkg-config git rsync xz-utils \
      libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev \
      xvfb xauth dbus-x11 at-spi2-core fonts-dejavu fonts-noto-core fonts-noto-color-emoji \
      x11-utils imagemagick \
      gnome-keyring libsecret-tools file dunst xdg-utils xdotool hunspell-en-us libnss3-tools \
      libnss3 libasound2t64 libgbm1 libxss1 libxtst6 \
    && rm -rf /var/lib/apt/lists/*

# Node 24 (the spike's backend and NCMail's service), from nodejs.org
RUN arch=$(dpkg --print-architecture | sed 's/amd64/x64/') \
    && curl -fsSL https://nodejs.org/dist/v24.11.1/node-v24.11.1-linux-$arch.tar.xz | tar -xJ -C /opt \
    && ln -s /opt/node-v24.11.1-linux-$arch/bin/* /usr/local/bin/

# Rust
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable

# PostgreSQL for this architecture, the same build the desktop app bundles
RUN mkdir -p /opt/pg && cd /opt/pg && npm init -y >/dev/null \
    && npm install --no-audit --no-fund "@embedded-postgres/linux-$(dpkg --print-architecture | sed 's/amd64/x64/')@17.12.0-beta.19"

# Electron, the version Brevduva uses, to compare under the same conditions
RUN mkdir -p /opt/electron && cd /opt/electron && npm init -y >/dev/null && npm install --no-audit --no-fund electron@45.5.0 && node node_modules/electron/install.js && test -x node_modules/electron/dist/electron

RUN useradd -m spike
WORKDIR /work
