---
name: Repository Rules — server-expressjs
description: Rules specific to the LXTranslator server — layer boundaries, the non negotiables, coding style and the test approach.
tags: [agents/domain, area/conventions]
updated: 2026-12-23
---

# Repository Rules — server-expressjs

Rules that hold for this repository only.

## Project shape

Express backend for a translation management application. Node.js 20 or newer,
strict TypeScript compiled to CommonJS,
Sequelize over PostgreSQL in production and SQLite otherwise.

```
src/config/          settings, driven by the single PROD switch
src/core/            framework free utilities
src/infrastructure/  database, crypto, mail, AI providers
src/middleware/      cross cutting request concerns
src/modules/         feature modules: routes, controller, service, schemas
src/routes/          API composition
src/workers/         worker threads running the translation pipeline
tests/               jest and supertest
```

**A layer may call the one below it and never the reverse.** `core` and `infrastructure`
must stay free of Express.

## Non negotiable rules

1. **Run with no configuration.** `npm install && npm start` and `npm test` must keep
   working on a clean clone. Never introduce a setting that is required in development.
2. **`PROD=true` means production.** PostgreSQL, no built in secrets, and a hard failure
   at boot if a required secret is missing or still a placeholder. Do not weaken those
   guards. See [[secrets-management]].
3. **English is always the master.** See
   [[domain]] before touching the pipeline.
4. **Never return a decrypted API key**, in any endpoint, at any role. See
   [[sensitive-information-disclosure]].
5. **Resolve access through `namespace.service.ts`.** Never query by a request identifier
   and return the result. See [[bola]].
6. **Every request schema is `.strict()`.** Undeclared fields must fail validation, not be
   ignored. See [[bopla]].
7. **Pipeline work stays on worker threads.** Do not move parsing, hashing or provider
   calls onto the main thread.
8. **Provider endpoints are constants.** Never make a base URL configurable. See
   [[ssrf]].
9. **Errors reaching a client are generic** unless the application raised them
   deliberately. See
   [[exceptional-conditions]].

## Style

* Strict TypeScript in ES module syntax, compiled to CommonJS.
* JSDoc on every exported function: purpose, `@param`, `@returns`, `@throws`.
* Comments explain **why**, not what. Do not narrate the next line.
* Two space indent, single quotes, semicolons, trailing commas in multiline literals.
* camelCase in TypeScript, snake_case in database columns and JSON payloads.
* Avoid dashes outside file names, directory names and branch names.

## Testing

```bash
npm test                # type check, then the full suite, no configuration required
npm run test:coverage   # with coverage
npm run audit:security  # fails at high severity
```

Every change to auth, access control, uploads or credentials needs a test. Use
`tests/helpers/testApp.ts`, which builds the real application against an in memory
database. Only the AI provider is substituted, by the offline mock, so tests exercise the
production code path.

One caveat: Sequelize cannot reopen a closed connection, so a test file must call
`setupTestApp` and `teardownTestApp` once at the top level rather than once per
`describe`.

## License

Proprietary, reserved for the LXTranslator organization. Do not add code under a license
that conflicts with it, and keep the `LICENSE` file intact. Dependency policy is in
[[supply-chain]].
