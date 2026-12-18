# Cover picture (`cover.rs`)

The caller's cover picture: read its URL, upload a new one, remove it. Wave 0 stores covers on local disk, the way Django does.

**Routing status:** the three routes are ported and tested, but nginx keeps sending `cover-pic/` to Django. Covers move to the R2 media worker first ([ADR 0015](../../adr/0015-covers-move-to-r2-media-worker.md)). Until Rust speaks R2, this disk code is kept for parity only.

## Routes

| Method | Path | Who may call | Handler |
|---|---|---|---|
| GET | `dashboard/profile/cover-pic/` | owner | `cover::get_cover` (`cover.rs:48`) |
| POST | `dashboard/profile/cover-pic/` | owner | `cover::upload` (`cover.rs:55`) |
| DELETE | `dashboard/profile/cover-pic/` | owner | `cover::remove` (`cover.rs:95`) |

## Behaviour

The file is `MEDIA_ROOT/user/cover/<user id>.png` (`MULEARN_RS_MEDIA_ROOT`). Its URL is `{BE_DOMAIN_NAME}/muback-media/user/cover/<user id>.png` ([media.md](../platform/media.md)). The name always ends in `.png`, whatever the image type, as in Django.

Every route first checks that the caller's row exists and is not suspended. Otherwise 400 `User not found`.

### GET `cover-pic/`

Answer `{"cover_pic": "<url>"}` when the file exists, else `{"cover_pic": null}`.

### POST `cover-pic/`

1. Read the multipart body. The cover is the part named `cover` that has a file name. If several such parts are sent, the last one wins.
2. No such part, or a body that is not multipart or cannot be read: 400 `No cover image provided`. This includes a body over the route's 8 MiB limit.
3. The part's content type must start with `image/`, **and** its first bytes must be a PNG, JPEG, GIF (`GIF87a`, `GIF89a`) or WebP signature (`is_image`, `cover.rs:30`). Otherwise 400 `Expected an image file`.
4. More than 5 MiB (5,242,880 bytes): 400 `Cover image must be under 5 MB`.
5. Write the file atomically:
   1. Create `user/cover/` if needed.
   2. Write the bytes to a temporary file next to the target (`<user id>.png.<random>.tmp`).
   3. Rename it over `<user id>.png`. Readers see either the old file or the new one, never no file.
   4. On any I/O error, remove the temporary file and answer 500.
6. Answer `{"cover_pic": "<url>"}`. The URL is the same after every upload.

### DELETE `cover-pic/`

1. Remove the file.
2. No file: 400 `No cover image found`.
3. Answer `message.general: ["Cover image removed successfully"]`.

A user id that is not a safe file name never maps to a path. Upload then answers `User not found` and delete answers `No cover image found`.

## Roles

Roles play no part. Any active, logged-in user manages their own cover only.

## Data

| Source | Use |
|---|---|
| `user` | existence and suspension of the caller |
| `MEDIA_ROOT/user/cover/<user id>.png` | the cover file |

No database row records a cover. Its existence is the file's existence, as in Django (`User.cover_pic`, `db/user.py:50-55`).

## Side effects

| Route | Files |
|---|---|
| POST | creates `user/cover/` if missing; writes a temporary file and renames it over the cover |
| DELETE | deletes the cover file |

No webhook messages are sent.

## Caching and freshness

None. Each request checks the disk. The profile routes check the same file on every view, so a new or removed cover shows at once in `cover_pic` there ([profile.md](profile.md)). Clients bust their own image caches, because the URL does not change between uploads.

## Changes from Django

- **B18** (`api/dashboard/profile/profile_view.py:176`, `:189-192`): fixed. See steps 3 and 5 of `POST` above.

Messages and the response shape match `UserProfileCoverView` (`profile_view.py:136-223`).

### Planned change

[ADR 0015](../../adr/0015-covers-move-to-r2-media-worker.md) moves covers to the R2 media worker that dev already uses. The client contract stays: the multipart field `cover`, the `{"cover_pic": url | null}` answer and the same failure texts. What changes:

- Uploads go through the worker, which checks the type, converts to WebP and strips metadata. GIF covers are refused.
- The upload locks the user row and creates a pending asset in one transaction, sends the bytes to the worker, then attaches the ready asset.
- Each upload gets a new URL.
- Existing disk covers are migrated by a one-off job.

## Tests

| Test | File | Pins |
|---|---|---|
| `cover_pictures_are_validated_and_replaced` | `profile_write/socials_and_covers.rs` | no file part, a wrong part name, a non-image type, image type with non-image bytes, the stored bytes and URL, a second upload replacing the file, `GET` after upload, delete twice, `GET` after delete |
| `oversized_covers_are_refused` | `profile_write/socials_and_covers.rs` | the 5 MiB limit; JPEG, GIF and WebP signatures accepted |
| `logs_levels_socials_and_badges` | `profile_read.rs` | `cover_pic: null` without a file |
| doc-test on `is_image` | `cover.rs` | PNG and WebP signatures accepted, other bytes refused |
