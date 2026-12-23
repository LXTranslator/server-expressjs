---
name: Software Supply Chain
description: How dependencies are chosen, pinned and audited, and what is written here instead of installed.
tags: [agents/domain, area/security]
updated: 2026-12-23
source-paths: [Cargo.toml, Cargo.lock, Dockerfile]
---

# Software Supply Chain

## Rules

1. **`Cargo.lock` is committed and the image build uses `--locked`.** A build must
   never resolve a different tree than the one that was tested.
2. **Audit before merging a dependency change.** `cargo audit` reports no vulnerability on
   2026-12-23. What it warns about is in [[known-issues]].
3. **Prefer fewer dependencies.** Every addition is a trust decision, and a build script or a
   macro runs code on the machine that compiles.
4. **Justify each direct dependency.** `Cargo.toml` is the list, and it is deliberately small.
   Turn default features off and name the ones in use.
5. **One cryptography provider, `aws-lc-rs`.** Give a new crate the features that use it, so that
   `ring` or OpenSSL does not come in beside it. See [[cryptographic-failures]].
6. **Pin the base images by release tag, and prefer a digest** for production
   builds so a rebuild cannot silently pull different bytes.

## Written here rather than installed

`src/core/zip.rs` builds the archive download. The hard part, DEFLATE, comes from `flate2`. The
archive this application produces is the simple case of the format: a few small text entries,
written in one pass, held in memory.

It refuses rather than guesses on everything it does not implement, including
ZIP64 sizes, entry counts above 65535, duplicate names and any entry name that
is absolute, traverses upward or carries a null byte. Its tests read the bytes back.

`src/core/totp.rs` is the second factor code of RFC 6238, a few lines over the HMAC of `aws-lc-rs`.

## When adding a dependency

- Check its download volume, release recency and open advisory count.
- Prefer the standard library, or a crate that is already in the tree.
- Run `cargo audit`.
