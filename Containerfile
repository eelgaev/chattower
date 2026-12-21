# ChatTower in a container: a static musl build on an empty image.
#   podman build -t chattower .
#   docker build -f Containerfile -t chattower .
# See docs/container.md.

FROM docker.io/library/rust:1-alpine AS build
# A C compiler for SQLite and ring, and Node for the web page that is built into the program.
RUN apk add --no-cache build-base nodejs npm
WORKDIR /src
# The web page's packages first, so changing the code doesn't download them again.
COPY web/package.json web/package-lock.json web/
RUN cd web && npm ci --no-audit --no-fund
COPY . .
# No cache mounts: Docker's legacy builder, without BuildKit, doesn't know them.
RUN cargo build --release --locked --features embed && cp target/release/chattower /chattower
# The data folder and /tmp, owned by the user that runs the program.
RUN mkdir -p /out/data /out/tmp && chown 10001:10001 /out/data && chmod 1777 /out/tmp

FROM scratch
COPY --from=build /chattower /chattower
COPY --from=build /out/ /
USER 10001:10001
VOLUME /data
EXPOSE 8181
ENTRYPOINT ["/chattower", "--listen", "0.0.0.0:8181", "--data", "/data"]
