# Docker

The image is built in two stages so the runtime layer carries no build toolchain. It runs
as an unprivileged user and ships no secrets: every production value arrives from the
environment at run time.

## Building

```bash
docker build -t lxtranslator-server .
```

The build stage compiles exactly what `Cargo.lock` pins, SQLite included. Only the finished
program, `lxtranslator_server`, reaches the runtime layer.

Both stages use the same Debian release. Keep them the same when you change either one: a
program compiled on a newer release does not start on an older one, because the C library is
too old.

## Running

```bash
docker run -p 4000:4000 \
  -e PROD=true \
  -e PG_HOST=... -e PG_DATABASE=... -e PG_USER=... -e PG_PASSWORD=... \
  -e JWT_SECRET=... \
  -e ENCRYPTION_PASSPHRASE=... \
  -v lxtranslator-storage:/app/storage \
  lxtranslator-server
```

The container listens on **4000** and runs as the unprivileged `lxtranslator` user, uid 1000.

With `PROD=true` the server requires PostgreSQL and refuses to boot on a missing, short,
or placeholder secret. The full variable list is in [`env.md`](env.md).

## What the image sets up

| Concern | How |
|---|---|
| Signals | `dumb-init` is the entrypoint, so it reaps zombies and forwards SIGTERM — without it the graceful shutdown path never runs. |
| User | Runs as `lxtranslator`, uid 1000. |
| Defaults | `PORT=4000`, `HOST=0.0.0.0`. |
| Health | A healthcheck polls `/api/v1/health` every 30s, so an orchestrator can replace a container that has stopped answering instead of leaving it in rotation. |
| Writable paths | `/app/data` and `/app/storage` are created and owned by `lxtranslator`. |

## Volumes

`/app/data` holds the SQLite file and `/app/storage` holds uploaded artefacts. **In
production both should be mounted volumes rather than image layers** — anything written
into the container filesystem is lost when it is replaced. With `PROD=true` the database
lives in PostgreSQL and only `/app/storage` still needs to persist.

A mounted folder must be writable by uid 1000. The previous image also ran as uid 1000, so its
volumes keep working.
