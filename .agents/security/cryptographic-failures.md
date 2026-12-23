---
name: Cryptographic Failures
description: Correct use of encryption and hashing for stored credentials, passwords and change tracking fingerprints.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Cryptographic Failures

## What is protected and how

| Data | Mechanism | Location |
|---|---|---|
| Account passwords | bcrypt, cost 12 in production | `src/modules/auth/auth.service.ts` |
| Provider API keys | AES 256 GCM, key derived with scrypt | `src/infrastructure/crypto/secretBox.ts` |
| Action tokens at rest | SHA-256 digest of the token | `src/modules/auth/token.service.ts` |
| Source change tracking | SHA-256 truncated to a UUID shape | `src/core/textHash.ts` |

## Rules

1. **Passwords are hashed, never encrypted.** bcrypt with a per hash salt.
   Comparison goes through `bcrypt.compare`, never a string equality test.
2. **Stored credentials are encrypted with an authenticated cipher.** AES 256
   GCM, a fresh 96 bit initialisation vector per message, and a 128 bit tag.
   Tampering fails closed on decrypt rather than returning corrupted plaintext.
3. **Never reuse an initialisation vector.** `crypto.randomBytes` generates one
   per call. Identical secrets must never produce identical ciphertext.
4. **The wire format is versioned.** `v1:iv:tag:ciphertext`. A future algorithm
   change must add `v2` rather than reinterpret existing rows.
5. **The text hash is not a security primitive.** It exists to detect source
   changes. Never use it for authentication, signatures, integrity of anything
   security relevant, or password storage.
6. **Compare secrets in constant time.** Use `safeEquals`, which wraps
   `crypto.timingSafeEqual`, not `===`.
7. **Inbound transport encryption is the deployment's responsibility.** Terminate TLS
   1.3 in front of the server, and set `TRUST_PROXY=true` so the real client address is
   recorded.
8. **Nothing stored or sent may rest on RSA or an elliptic curve alone.** See the next
   section before adding any cryptography.

## Quantum computers

A quantum computer breaks RSA and elliptic curves. It does not break AES 256, SHA-256, HMAC,
scrypt or bcrypt: NIST keeps AES at every key length. So the risk is traffic that
is recorded now and decrypted later, and the answer is a hybrid key exchange.

| Where | Protection |
|---|---|
| Stored API keys and second factor secrets | AES 256 GCM. No public key is involved. |
| Access tokens | HMAC SHA-256. No public key is involved. |
| Outgoing HTTPS, PostgreSQL and mail | TLS 1.3 offering X25519MLKEM768 (ML-KEM-768, FIPS 203, joined to X25519) first. `tests/quantum_safe.rs` checks what each connection really sends. |
| Incoming HTTPS | Set in the proxy in front. nginx built with OpenSSL 3.5 or newer offers X25519MLKEM768 by default, unless `ssl_ecdh_curve` leaves it out. |

- The hybrid is used only when the other side supports it. Otherwise TLS falls back to X25519.
- Certificates still carry RSA or elliptic curve signatures. That matters only to somebody
  who has a quantum computer during the connection, so recorded traffic stays safe.
- Do not wrap stored secrets in ML-KEM. The server would hold both halves of the key pair
  beside the passphrase, so it adds failure modes and no protection.
- With `SMTP_SECURE=false`, mail is encrypted only if the mail server offers it. Use
  `SMTP_SECURE=true` when the mail server is not on a private network.

## Known trade off

`secretBox` derives its key with a fixed application salt rather than a per
record salt. A per record salt would be stronger, but the salt would have to be
stored beside the ciphertext, which adds little against a database compromise.
The real secret is `ENCRYPTION_PASSPHRASE`, which lives outside the database.
This is documented at the top of the module; do not change it silently.

## Rotation

Changing `ENCRYPTION_PASSPHRASE` makes every stored key undecryptable. Rotation
requires decrypting with the old passphrase and re-encrypting with the new one
in the same operation. `loadDecryptedKeys` logs and skips a key it cannot
decrypt rather than failing the whole project, so a botched rotation degrades
instead of taking the service down.
