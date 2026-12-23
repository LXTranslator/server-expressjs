---
name: Server Side Request Forgery
description: Restrict outbound requests to a fixed provider registry in the LXTranslator server.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Server Side Request Forgery

This server makes outbound HTTP requests to AI providers, and to github.com and gitlab.com for
provider sign in. That is the whole attack surface for this class. Its only other egress is the
database and the mail server, which the environment names.

## The defence

**Endpoints are compile time constants.** They are not read from the database,
not read from a request, and not read from the environment.

They are in `src/infrastructure/ai/anthropic.rs`, `src/infrastructure/ai/mod.rs` for the vendors
that speak OpenAI's format, and `src/infrastructure/oauth.rs`.

A project stores a provider **name**, which is resolved through `Provider::find`, a
fixed list in `src/infrastructure/ai/mod.rs`. A tampered database row can
select a different adapter but cannot introduce a new destination.

OpenRouter is a broker, so the vendor actually answering the call varies with
the model name. That does not widen the destination: the model is checked
against the adapter's fixed list before the call, and every request still leaves
for the one constant above. **A model name is never appended to a URL**, which
is what would turn the allowlist back into a path a caller controls.

## Rules

1. **Never add a configurable base URL.** Not through an environment variable
   and certainly not through the API. A settable base URL turns this server into
   a proxy for the internal network.
2. **Unknown provider names are rejected**, not defaulted, so a typo or a
   tampered row fails loudly.
3. **Every outbound request has a timeout**, `AI_REQUEST_TIMEOUT_MS`.
4. **No user supplied URL is ever fetched.** The application has no feature that
   accepts a URL and retrieves it. Do not add one without an allowlist and
   explicit blocking of loopback, link local and private ranges.

## If a new provider is added

- Hard code its endpoint as a constant.
- Add it to `Provider`, whose `match` arms the compiler then asks for.
- Confirm it appears in `GET /providers`.

## Deployment

Restrict egress at the network layer as well. The server needs outbound HTTPS to
the configured provider hosts, to github.com and gitlab.com when provider sign in is on, to
PostgreSQL and to SMTP; nothing else.
