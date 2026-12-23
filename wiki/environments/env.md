# Environment

Every setting is read in `src/config.rs`, from the environment or from a `.env` file in the
working directory. There is deliberately no
`.env.example` file in this repository; this document is the single source of
truth for configuration.

## The PROD switch

One variable decides how the server behaves.

| `PROD` | Database | Secrets | Built in AI key |
|---|---|---|---|
| `true` | PostgreSQL, required settings | Must be supplied, no defaults | Refused |
| `false` | SQLite | Built in development defaults | Available |
| unset | SQLite (same as `false`) | Built in development defaults | Available |

With `PROD=true` the server refuses to boot if a required secret is missing, is
shorter than 32 characters, or still contains the development placeholder
marker. That is intentional: a deployment should fail loudly rather than run on
a publicly known key.

## Running with no configuration

No variables are required for development or for the test suite. The server
boots on SQLite with built in development secrets and an offline AI provider:

```bash
cargo run
cargo test
```

## Development

```bash
# Nothing here is required; each line shows the default that applies when unset.

PROD=false

# Network
PORT=4000
HOST=0.0.0.0
CLIENT_URL=http://localhost:5173
CORS_ORIGINS=http://localhost:5173,http://localhost:3000
TRUST_PROXY=false
LOG_LEVEL=info

# Database. Ignored unless PROD is false.
SQLITE_STORAGE=./data/lxtranslator.sqlite

# Security. Development defaults are used when these are unset.
JWT_SECRET=your_jwt_secret
JWT_ISSUER=lxtranslator
JWT_AUDIENCE=lxtranslator_client
ACCESS_TOKEN_TTL_SECONDS=3600
ENCRYPTION_PASSPHRASE=your_encryption_passphrase
BCRYPT_ROUNDS=12
MAX_FAILED_LOGINS=5
LOCKOUT_MINUTES=15

# Rate limiting
RATE_LIMIT_ENABLED=true
RATE_LIMIT_WINDOW_MS=60000
RATE_LIMIT_GLOBAL_MAX=300
RATE_LIMIT_AUTH_MAX=10
RATE_LIMIT_AVAILABILITY_MAX=20
RATE_LIMIT_UPLOAD_MAX=20
RATE_LIMIT_CHAT_MAX=30

# API usage record
API_USAGE_LOG=true

# Uploads
UPLOAD_STORAGE_DIR=./storage/uploads
UPLOAD_MAX_BYTES=2097152
UPLOAD_MAX_JSON_DEPTH=20
UPLOAD_MAX_KEYS=5000

# AI providers
AI_DEFAULT_PROVIDER=mock
AI_DEFAULT_MODEL=mock-small
AI_DEFAULT_API_KEY=your_default_ai_key
AI_REQUEST_TIMEOUT_MS=30000
AI_MAX_ATTEMPTS_PER_KEY=2
AI_BATCH_SIZE=25

# The assistant
AGENTS_CHAT_REPEAT=5
AGENTS_CHAT_HISTORY_TURNS=10
AGENTS_CHAT_MAX_PROMPT=8000
AGENTS_CHAT_LOG_BUFFER=500
AGENTS_CHAT_LOG_RETRY_MS=5000
AGENTS_CHAT_EMBED_BATCH=50

# Translations
WORKER_POOL_SIZE=2
WORKER_TASK_TIMEOUT_MS=300000

# The second factor. The name is what an authenticator app shows above the code.
AUTHENTICATION_NAME=LXTranslator

# Provider sign in. Both halves of a pair are needed, or the provider is simply
# absent and the interface offers no button for it. Register the application at
# github.com/settings/developers or gitlab.com/-/user_settings/applications with
# the callback URL {CLIENT_URL}/oauth-callback.
GITHUB_OAUTH_CLIENT_ID=your_github_oauth_client_id
GITHUB_OAUTH_CLIENT_SECRET=your_github_oauth_client_secret
GITLAB_OAUTH_CLIENT_ID=your_gitlab_oauth_client_id
GITLAB_OAUTH_CLIENT_SECRET=your_gitlab_oauth_client_secret

# Mail. The console transport logs the message instead of sending it.
MAIL_TRANSPORT=console
MAIL_FROM=LXTranslator <no_reply@lxtranslator.local>
```

## Production

With `PROD=true` the variables below are mandatory. The server exits at boot if
any is missing.

```bash
PROD=true

# Required. No defaults exist for any of these.
JWT_SECRET=your_jwt_secret
ENCRYPTION_PASSPHRASE=your_encryption_passphrase
PG_HOST=your_postgres_host
PG_PORT=5432
PG_DATABASE=your_database_name
PG_USER=your_database_user
PG_PASSWORD=your_database_password

# Recommended
PG_SSL=true
PG_POOL_MAX=10
PG_POOL_MIN=0
PG_POOL_IDLE=10000
TRUST_PROXY=true
CLIENT_URL=https://your_client_host
CORS_ORIGINS=https://your_client_host
LOG_LEVEL=info

# Real mail delivery
MAIL_TRANSPORT=smtp
MAIL_FROM=LXTranslator <no_reply@your_domain>
SMTP_HOST=your_smtp_host
SMTP_PORT=587
SMTP_SECURE=false
SMTP_USER=your_smtp_user
SMTP_PASSWORD=your_smtp_password

# A real provider, since the mock performs no translation
AI_DEFAULT_PROVIDER=openai
AI_DEFAULT_MODEL=gpt-4o-mini
```

Generate the two secrets with a cryptographic source, never by hand:

```bash
openssl rand -base64 48
```

Provider sign in needs no endpoint configuration: github.com and gitlab.com are
compiled in as constants, because a configurable base URL would turn a sign in
into an arbitrary outbound request. That is also why a self hosted GitLab or a
GitHub Enterprise Server is not supported. The callback URL is derived from
`CLIENT_URL` as `{CLIENT_URL}/oauth-callback`, so it is the one value that must
match what you registered with the provider.

`JWT_SECRET` signs every session and action token. `ENCRYPTION_PASSPHRASE`
derives the AES key that wraps stored provider credentials. **Changing
`ENCRYPTION_PASSPHRASE` makes every stored API key unreadable**, so rotate it
only alongside a re-encryption of the `account_api_keys` table.

Provider API keys are **not** environment variables. They are entered per
account through the interface and stored encrypted, which is what allows several
keys per account, across several platforms, and the priority ordered fallback
between them. A project names a platform and a model only; it borrows the key
from the account that owns it.

## Variable reference

`Required` answers whether the server refuses to boot without the variable. A
`no` means a default applies, not that the value is unimportant. The handful of
`yes` rows are conditional on the mode they belong to, since nothing at all is
required for a development or test run.

| Variable | Required | Default | Purpose |
|---|---|---|---|
| `PROD` | no | `false` | Selects production mode, PostgreSQL and strict secrets. |
| `PORT` | no | `4000` | Listening port. |
| `HOST` | no | `0.0.0.0` | Listening interface. |
| `CLIENT_URL` | no | `http://localhost:5173` | Base URL used to build password reset links. |
| `CORS_ORIGINS` | no | localhost origins | Comma separated origin allowlist. |
| `TRUST_PROXY` | no | `PROD` | Trust the forwarded client address header. |
| `LOG_LEVEL` | no | `info` | One of `silent`, `error`, `warn`, `info`, `debug`. |
| `SQLITE_STORAGE` | no | `./data/lxtranslator.sqlite` | SQLite file path when `PROD` is false. |
| `PG_HOST` | yes when `PROD=true` | none | PostgreSQL host. |
| `PG_PORT` | no | `5432` | PostgreSQL port. |
| `PG_DATABASE` | yes when `PROD=true` | none | PostgreSQL database name. |
| `PG_USER` | yes when `PROD=true` | none | PostgreSQL user. |
| `PG_PASSWORD` | yes when `PROD=true` | none | PostgreSQL password. |
| `PG_SSL` | no | `true` | Require TLS to PostgreSQL, with a certificate the operating system trusts. |
| `PG_POOL_MAX` | no | `10` | Maximum pooled connections. |
| `PG_POOL_MIN` | no | `0` | Minimum pooled connections. |
| `PG_POOL_IDLE` | no | `10000` | Idle connection timeout in milliseconds. |
| `JWT_SECRET` | yes when `PROD=true` | development default | Token signing secret, minimum 32 characters in production. |
| `JWT_ISSUER` | no | `lxtranslator` | Expected token issuer. |
| `JWT_AUDIENCE` | no | `lxtranslator_client` | Expected token audience. |
| `ACCESS_TOKEN_TTL_SECONDS` | no | `3600` | Session token lifetime. |
| `ENCRYPTION_PASSPHRASE` | yes when `PROD=true` | development default | Derives the credential encryption key. |
| `BCRYPT_ROUNDS` | no | `12` | Password hashing cost. |
| `MAX_FAILED_LOGINS` | no | `5` | Failures before an account is locked. |
| `LOCKOUT_MINUTES` | no | `15` | Lockout duration. |
| `RATE_LIMIT_ENABLED` | no | `true` | Master switch for rate limiting. |
| `RATE_LIMIT_WINDOW_MS` | no | `60000` | Rate limit window. |
| `RATE_LIMIT_GLOBAL_MAX` | no | `300` | Requests per window per address. |
| `RATE_LIMIT_AUTH_MAX` | no | `10` | Credential endpoint requests per window. |
| `RATE_LIMIT_AVAILABILITY_MAX` | no | `20` | Availability probe requests per window. |
| `RATE_LIMIT_UPLOAD_MAX` | no | `20` | Uploads per window. |
| `RATE_LIMIT_CHAT_MAX` | no | `30` | Assistant turns per window. One turn may be several provider calls. |
| `API_USAGE_LOG` | no | `true` | Record every authenticated request. Turning it off answers nothing about the past. |
| `UPLOAD_STORAGE_DIR` | no | `./storage/uploads` | Root for archived uploads. |
| `UPLOAD_MAX_BYTES` | no | `2097152` | Maximum upload size in bytes. |
| `UPLOAD_MAX_JSON_DEPTH` | no | `20` | Maximum nesting depth accepted. |
| `UPLOAD_MAX_KEYS` | no | `5000` | Maximum translatable keys per file. |
| `AI_DEFAULT_PROVIDER` | no | `mock` | Last resort platform for a new project, used only when the owning account holds no credential at all. An account with a key gets that key's platform instead. `mock` translates nothing: it returns the source text with a locale marker in front of it. |
| `AI_DEFAULT_MODEL` | no | `mock-small` | Model chosen for new projects. |
| `AI_DEFAULT_API_KEY` | no | development default | Built in key, refused in production. |
| `AI_REQUEST_TIMEOUT_MS` | no | `30000` | Per provider request timeout. |
| `AI_MAX_ATTEMPTS_PER_KEY` | no | `2` | Retries per credential before moving on. |
| `AI_BATCH_SIZE` | no | `25` | Strings per provider request. |
| `AGENTS_CHAT_REPEAT` | no | `5` | Tool calls the assistant may make in one turn before it must answer. Every pass is a paid model call. |
| `AGENTS_CHAT_HISTORY_TURNS` | no | `10` | Past exchanges replayed as context. This is what stops a long conversation from costing more with every message. |
| `AGENTS_CHAT_MAX_PROMPT` | no | `8000` | Longest message accepted, in characters. |
| `AGENTS_CHAT_LOG_BUFFER` | no | `500` | Chat logs held in memory while the database is unavailable. At the ceiling the oldest is dropped and logged. |
| `AGENTS_CHAT_LOG_RETRY_MS` | no | `5000` | Delay before retrying a failed chat log write. |
| `AGENTS_CHAT_EMBED_BATCH` | no | `50` | Rows one embedding backfill request may process. |
| `GITHUB_OAUTH_CLIENT_ID` | no | unset | GitHub OAuth application identifier. A provider is offered only when both halves are set; with neither, the application behaves exactly as it did before. |
| `GITHUB_OAUTH_CLIENT_SECRET` | no | unset | GitHub OAuth application secret. Setting one half without the other is refused at boot when `PROD=true`. |
| `GITLAB_OAUTH_CLIENT_ID` | no | unset | GitLab OAuth application identifier, for gitlab.com. |
| `GITLAB_OAUTH_CLIENT_SECRET` | no | unset | GitLab OAuth application secret. |
| `AUTHENTICATION_NAME` | no | `LXTranslator` | Issuer label an authenticator app shows above the code, so somebody with several accounts in the app can tell which one this is. Refused at boot if it contains a colon, which separates the two halves of the `otpauth://` label, or a control character, or runs past 40 characters. |
| `WORKER_POOL_SIZE` | no | `2` | Files translated at the same time, 1 to 16. |
| `WORKER_TASK_TIMEOUT_MS` | no | `300000` | Maximum duration of one translation, the wait for its turn included. |
| `MAIL_TRANSPORT` | no | `console` outside production | `console` or `smtp`. |
| `MAIL_FROM` | no | local address | Sender address. |
| `SMTP_HOST` | yes when `MAIL_TRANSPORT=smtp` | unset | SMTP host. |
| `SMTP_PORT` | no | `587` | SMTP port. |
| `SMTP_SECURE` | no | `false` | Use implicit TLS, usually on port 465. When `false`, mail is encrypted only if the mail server offers it. |
| `SMTP_USER` | no | unset | SMTP username. |
| `SMTP_PASSWORD` | no | unset | SMTP password. |

## Encryption in transit

Outgoing HTTPS, PostgreSQL and mail connections offer a post-quantum key exchange,
X25519MLKEM768, first. It is used when the other side supports it.

The server itself speaks plain HTTP, so put a proxy in front of it that terminates TLS. nginx
built with OpenSSL 3.5 or newer offers X25519MLKEM768 by default, unless `ssl_ecdh_curve`
leaves it out. Set `TRUST_PROXY=true` behind that proxy.

Certificates are checked against the store of the operating system. To trust a private
authority as well, add it to that store, or set `SSL_CERT_FILE` to a bundle that holds every
authority you need.

## Docker

```bash
docker build -t lxtranslator_server .

# Development: no configuration, SQLite, offline provider.
docker run --rm -p 4000:4000 lxtranslator_server

# Production: secrets supplied from the host environment.
docker run --rm -p 4000:4000 \
  -e PROD=true \
  -e JWT_SECRET="$JWT_SECRET" \
  -e ENCRYPTION_PASSPHRASE="$ENCRYPTION_PASSPHRASE" \
  -e PG_HOST=your_postgres_host \
  -e PG_DATABASE=your_database_name \
  -e PG_USER=your_database_user \
  -e PG_PASSWORD="$PG_PASSWORD" \
  lxtranslator_server
```

## Docker Compose

```yaml
services:
  database:
    image: postgres:17-alpine
    environment:
      POSTGRES_DB: lxtranslator
      POSTGRES_USER: lxtranslator
      POSTGRES_PASSWORD: ${PG_PASSWORD:?set PG_PASSWORD in the shell environment}
    volumes:
      - database_data:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U lxtranslator"]
      interval: 10s
      timeout: 5s
      retries: 5
    restart: unless-stopped

  server:
    build: .
    depends_on:
      database:
        condition: service_healthy
    environment:
      PROD: "true"
      PG_HOST: database
      PG_PORT: "5432"
      PG_DATABASE: lxtranslator
      PG_USER: lxtranslator
      PG_PASSWORD: ${PG_PASSWORD:?set PG_PASSWORD in the shell environment}
      PG_SSL: "false"
      JWT_SECRET: ${JWT_SECRET:?set JWT_SECRET in the shell environment}
      ENCRYPTION_PASSPHRASE: ${ENCRYPTION_PASSPHRASE:?set ENCRYPTION_PASSPHRASE in the shell environment}
      CLIENT_URL: https://your_client_host
      CORS_ORIGINS: https://your_client_host
      TRUST_PROXY: "true"
    ports:
      - "4000:4000"
    volumes:
      - upload_storage:/app/storage
    restart: unless-stopped

volumes:
  database_data:
  upload_storage:
```

Secrets are interpolated from the shell rather than written into the file, and
the `:?` form makes Compose refuse to start when one is missing.

## Kubernetes

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: lxtranslator-server-secrets
type: Opaque
stringData:
  JWT_SECRET: your_jwt_secret
  ENCRYPTION_PASSPHRASE: your_encryption_passphrase
  PG_PASSWORD: your_database_password
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: lxtranslator-server-config
data:
  PROD: "true"
  PG_HOST: your_postgres_host
  PG_PORT: "5432"
  PG_DATABASE: your_database_name
  PG_USER: your_database_user
  PG_SSL: "true"
  CLIENT_URL: https://your_client_host
  CORS_ORIGINS: https://your_client_host
  TRUST_PROXY: "true"
  LOG_LEVEL: info
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: lxtranslator-server
spec:
  replicas: 2
  selector:
    matchLabels:
      app: lxtranslator-server
  template:
    metadata:
      labels:
        app: lxtranslator-server
    spec:
      securityContext:
        runAsNonRoot: true
        runAsUser: 1000
        fsGroup: 1000
      containers:
        - name: server
          image: your_registry/lxtranslator_server:your_tag
          ports:
            - containerPort: 4000
          envFrom:
            - configMapRef:
                name: lxtranslator-server-config
            - secretRef:
                name: lxtranslator-server-secrets
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities:
              drop: ["ALL"]
          resources:
            requests:
              cpu: 200m
              memory: 256Mi
            limits:
              cpu: "1"
              memory: 512Mi
          livenessProbe:
            httpGet:
              path: /api/v1/health
              port: 4000
            initialDelaySeconds: 15
            periodSeconds: 30
          readinessProbe:
            httpGet:
              path: /api/v1/health
              port: 4000
            initialDelaySeconds: 5
            periodSeconds: 10
          volumeMounts:
            - name: upload-storage
              mountPath: /app/storage
      volumes:
        - name: upload-storage
          emptyDir: {}
---
apiVersion: v1
kind: Service
metadata:
  name: lxtranslator-server
spec:
  selector:
    app: lxtranslator-server
  ports:
    - port: 80
      targetPort: 4000
```

`readOnlyRootFilesystem` is safe because the only writable path the server needs
is the mounted upload volume.
