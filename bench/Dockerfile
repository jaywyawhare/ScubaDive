FROM rust:1-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libasound2-dev libclang-dev \
    libdbus-1-dev libegl-dev libgbm-dev libfontconfig1-dev libgl-dev libpipewire-0.3-dev libwayland-dev \
    libx11-dev libxcb1-dev libxi-dev libxkbcommon-dev libxrandr-dev libxtst-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock README.md ./
COPY src src
COPY assets assets
RUN cargo build --release --locked -j 3

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends at-spi2-core ca-certificates dbus-x11 \
    firefox-esr fonts-dejavu fonts-noto-color-emoji galculator libasound2t64 libegl1 libgbm1 libgl1 \
    libgl1-mesa-dri libpipewire-0.3-0t64 libxkbcommon-x11-0 libxi6 libxrandr2 libxtst6 libwayland-client0 \
    mousepad openbox pcmanfm python3 socat tini xauth xdotool xvfb \
    && useradd --create-home user
COPY --from=build /src/target/release/scubadive /usr/local/bin/
COPY bench/run.py bench/pages.py /bench/
USER user
ENV HOME=/home/user LIBGL_ALWAYS_SOFTWARE=1 GTK_MODULES=gail:atk-bridge MOZ_DISABLE_CONTENT_SANDBOX=1
ENTRYPOINT ["tini", "--", "xvfb-run", "-s", "-screen 0 1280x800x24", "dbus-run-session", "--", "python3", "/bench/run.py"]
