---
name: Sign In
description: The three ways to prove an identity and the single gate every sign in path passes through.
tags: [agents/domain, area/auth]
updated: 2026-12-23
source-paths: [src/modules/auth/]
---

# Sign In

Three ways to prove an identity, and one gate they all pass through.

* **Password**, as before: bcrypt, a generic 401 with a timing decoy on a miss, five
  failures then a fifteen minute lock.
* **A TOTP second factor**, optional per account, with ten single use recovery codes.
  A confirmed factor turns login into two steps: correct credentials yield a challenge
  and never a session.
* **github.com and gitlab.com**, link only. An identity nobody has linked is refused; no
  account is created and none is matched by email.

`completeSignIn` in `src/modules/auth/auth.service.ts` is the single gate. Both the
password path and the provider callback go through it, which is what makes the second
factor apply to a provider sign in. A new sign in path that calls `issueAccessToken`
directly would bypass the factor silently — that is the mistake to watch for.

Five tables carry it: `account_mfa`, `account_recovery_codes`, `mfa_challenges`,
`oauth_states`, `account_identities`.
