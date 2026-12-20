FROM rust:1-bookworm AS build
WORKDIR /src
ARG CLYDE_COMMIT=""
ENV CLYDE_COMMIT=${CLYDE_COMMIT}
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY assets ./assets
COPY lexicons ./lexicons
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN useradd --system --create-home --home-dir /data --shell /usr/sbin/nologin clyde
COPY --from=build /src/target/release/clyde /usr/local/bin/clyde
USER clyde
WORKDIR /data
VOLUME /data
ENTRYPOINT ["clyde"]
