# syntax=docker/dockerfile:1

# LXTranslator server image.
#
# Two stages, so the runtime layer carries no compiler and no sources. The image runs as an
# unprivileged user and ships no secrets: every production value arrives from the environment at
# run time. See wiki/environments/env.md.

# Both stages are Debian bookworm, so the program runs on the glibc it was linked against.
FROM rust:1.97-slim-bookworm AS build

WORKDIR /app

# Compiled on its own with an empty program, so the dependency layer is reused whenever only
# source files change. `--locked` builds exactly what Cargo.lock pins.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
  && cargo build --release --locked \
  && rm -r src

COPY src ./src
RUN touch src/main.rs src/lib.rs && cargo build --release --locked


FROM debian:bookworm-slim AS runtime

ENV PORT=4000 \
    HOST=0.0.0.0

WORKDIR /app

# `ca-certificates` lets the server verify the AI providers, PostgreSQL and the mail server.
# `dumb-init` forwards signals, so SIGTERM reaches the process and the graceful shutdown runs.
# The two folders hold the SQLite file and the uploads. In production, mount volumes there.
RUN apt-get update \
  && apt-get install --no-install-recommends -y ca-certificates dumb-init \
  && rm -rf /var/lib/apt/lists/* \
  && useradd --uid 1000 --user-group --no-create-home --shell /usr/sbin/nologin lxtranslator \
  && mkdir data storage \
  && chown lxtranslator:lxtranslator data storage

COPY --from=build /app/target/release/lxtranslator_server /usr/local/bin/

USER lxtranslator

EXPOSE 4000

# Reports unhealthy if the process stops answering, so an orchestrator can replace the container
# instead of leaving it in the rotation. Bash opens the connection, so no HTTP client is installed.
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
  CMD ["bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/$PORT && printf 'GET /api/v1/health HTTP/1.0\\r\\n\\r\\n' >&3 && head -n 1 <&3 | grep -q ' 200 '"]

ENTRYPOINT ["dumb-init", "--"]
CMD ["lxtranslator_server"]
