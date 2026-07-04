FROM node:20-bookworm

ENV DEBIAN_FRONTEND=noninteractive \
    CARGO_HOME=/root/.cargo \
    RUSTUP_HOME=/root/.rustup

ENV PATH=/root/.cargo/bin:${PATH}

RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential \
      ca-certificates \
      curl \
      dpkg-dev \
      fakeroot \
      file \
      git \
      libappindicator3-dev \
      libfuse2 \
      libssl-dev \
      libwebkit2gtk-4.1-dev \
      patchelf \
      pkg-config \
      python3 \
      rpm \
      librsvg2-dev \
      unzip \
      xdg-utils \
      xz-utils \
      zip \
    && rm -rf /var/lib/apt/lists/*

RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal

WORKDIR /workspace
