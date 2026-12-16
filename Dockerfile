# syntax=docker/dockerfile:1
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 hondana && install -d -o hondana /data
COPY --from=build /src/target/release/hondana /usr/local/bin/hondana
COPY LICENSE NOTICE /usr/share/doc/hondana/
USER hondana
ENV HONDANA_DATA=/data HONDANA_LISTEN=0.0.0.0:4600
VOLUME /data
EXPOSE 4600
ENTRYPOINT ["hondana"]
CMD ["serve"]
