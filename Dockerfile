FROM rust:1.100-alpine AS build
RUN apk add --no-cache ca-certificates musl-dev gcc cmake make perl
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY web ./web
RUN cargo build --release --locked && mkdir /empty

FROM scratch
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
COPY --from=build /src/target/release/dropster /dropster
COPY --from=build --chown=99:100 /empty /data
COPY LICENSE THIRD_PARTY.md /
ENV DATA_DIR=/data
USER 99:100
VOLUME /data
EXPOSE 8080
HEALTHCHECK --interval=2m --timeout=10s CMD ["/dropster", "health"]
ENTRYPOINT ["/dropster"]
