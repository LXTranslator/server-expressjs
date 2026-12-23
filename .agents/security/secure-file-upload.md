---
name: Secure File Upload
description: Layered validation of uploaded translation files in the LXTranslator server.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Secure File Upload

## The layers

Cheapest check first, so a hostile upload is rejected as early as possible. The first four are
in `src/modules/files/upload.rs`.

| Layer | Enforced by | Rejects |
|---|---|---|
| 1. Size | `read_part` with `UPLOAD_MAX_BYTES` | 413, cut off during streaming |
| 2. Count | `read_form` | 400, more than one file |
| 3. Extension | `check_part` | 400, anything but `.json` |
| 4. Media type | `check_part` | 415, disallowed content type |
| 5. Filename | `sanitize_upload` | 400, traversal, control characters, reserved names |
| 6. Content | `parse` in `src/modules/files/service.rs` | 400, bytes that are not a JSON object |
| 7. Shape | `flatten` in `src/core/json_tree.rs` | 400, excessive depth or key count |

## Rules

1. **Memory storage until verified.** Nothing touches the filesystem until every
   check has passed.
2. **The client's content type is a hint, not proof.** It is checked because it
   is cheap, but only layer 6 actually proves what the file is.
3. **The client's filename never becomes a path.** Files are written under a
   generated UUID. The sanitised name is display metadata only.
4. **Size limits are enforced during streaming, not after buffering.** An
   oversized body must never be fully read into memory first.
5. **Depth and key ceilings are mandatory.** A deeply nested or enormous
   document is a denial of service vector against the parser and the translation job.
6. **Archiving is best effort.** A failure to write the archive copy is logged
   and the upload still succeeds, because the parsed content is already stored.

## When changing the upload path

- Adding a new accepted type? Update `has_json_extension` and
  `MEDIA_TYPES` together, and add a content verification step for it.
  Extension and media type alone are never sufficient.
- Never reorder the layers so that content parsing happens before the size
  limit.
- Add a rejection test for every new rule; `tests/translation.rs` has the
  existing set.
