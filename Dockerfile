FROM rust:1.100-alpine AS build
RUN apk add --no-cache musl-dev gcc cmake make perl
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked && mkdir /empty

FROM scratch
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
COPY --from=build /src/target/release/drop-miner /drop-miner
COPY --from=build --chown=99:100 /empty /data
ENV DATA_DIR=/data
USER 99:100
VOLUME /data
ENTRYPOINT ["/drop-miner"]
