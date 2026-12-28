FROM rust:1-bookworm AS build
WORKDIR /src
# Build the dependencies against empty stand-ins first, so that editing Clyde
# does not compile them again.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src/bin && touch src/lib.rs && echo 'fn main() {}' > src/bin/clyde.rs \
    && cargo build --release --locked && rm -rf src
COPY build.rs ./
COPY src ./src
COPY assets ./assets
COPY lexicons ./lexicons
# Declared here: a new commit must not invalidate the dependency layer.
ARG CLYDE_COMMIT=""
ENV CLYDE_COMMIT=${CLYDE_COMMIT}
# COPY keeps file times, which can be older than the stand-in build. Touch the
# crate roots so that Cargo never takes that build for a current one.
RUN touch src/lib.rs src/bin/clyde.rs && cargo build --release --locked

FROM debian:bookworm-slim
RUN useradd --system --create-home --home-dir /data --shell /usr/sbin/nologin clyde
COPY --from=build /src/target/release/clyde /usr/local/bin/clyde
USER clyde
WORKDIR /data
VOLUME /data
ENTRYPOINT ["clyde"]
