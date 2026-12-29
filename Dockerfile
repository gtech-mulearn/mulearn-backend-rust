# syntax=docker/dockerfile:1
# One image with both binaries: mulearn-api (the default command) and mulearn-worker.
#   docker build -t mulearn-backend .
#   docker build --build-arg PROFILE=release .      quicker to build, for trying things out

FROM docker.io/library/rust:1.100-bookworm AS build
ARG PROFILE=dist
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --locked --profile "$PROFILE" -p server -p worker --bin mulearn-api --bin mulearn-worker \
 && install -D -t /out "target/$PROFILE/mulearn-api" "target/$PROFILE/mulearn-worker"

FROM docker.io/library/debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --gid 10001 mulearn \
 && useradd --uid 10001 --gid 10001 --no-create-home --shell /usr/sbin/nologin mulearn \
 && install -d -o mulearn -g mulearn /srv/media
COPY --from=build /out/ /usr/local/bin/
USER 10001:10001
ENV MULEARN_RS_BIND=0.0.0.0:8200 \
    MULEARN_RS_WORKER_ADDR=0.0.0.0:9201 \
    MULEARN_RS_MEDIA_ROOT=/srv/media \
    MULEARN_RS_LOG_FORMAT=json
EXPOSE 8200 9201
CMD ["mulearn-api"]
