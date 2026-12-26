# Cover picture (`cover.rs`)

The caller's cover picture: read its URL, upload a new one, remove it. With the media worker set (the five `MEDIA_*` settings), new covers go to R2 ([ADR 0015](../../adr/0015-covers-move-to-r2-media-worker.md), wave 5); without it, covers stay on local disk, the way Django stores them.

**Routing status:** the three routes are ported and tested. nginx keeps sending `cover-pic/` to Django until the owner switches it; Django's side of ADR 0015 (`user_cover` in `utils/media_purposes.py`, `User.cover_pic` reading R2 first) is the backend's own change.

## Routes

| Method | Path | Who may call | Handler |
|---|---|---|---|
| GET | `dashboard/profile/cover-pic/` | owner | `cover::get_cover` |
| POST | `dashboard/profile/cover-pic/` | owner | `cover::upload` (`upload_r2` with the worker) |
| DELETE | `dashboard/profile/cover-pic/` | owner | `cover::remove` |

## Behaviour (covers on disk)

The file is `MEDIA_ROOT/user/cover/<user id>.png` (`MULEARN_RS_MEDIA_ROOT`). Its URL is `{BE_DOMAIN_NAME}/muback-media/user/cover/<user id>.png` ([media.md](../platform/media.md)). The name always ends in `.png`, whatever the image type, as in Django.

Every route first checks that the caller's row exists and is not suspended. Otherwise 400 `User not found`.

### GET `cover-pic/`

Answer `{"cover_pic": "<url>"}` when the file exists, else `{"cover_pic": null}`.

### POST `cover-pic/`

1. Read the multipart body. The cover is the part named `cover` that has a file name. If several such parts are sent, the last one wins.
2. No such part, or a body that is not multipart or cannot be read: 400 `No cover image provided`. This includes a body over the route's 8 MiB limit.
3. The part's content type must start with `image/`, **and** its first bytes must be a PNG, JPEG, GIF (`GIF87a`, `GIF89a`) or WebP signature (`platform::media::is_image`). Otherwise 400 `Expected an image file`.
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
| `MEDIA_ROOT/user/cover/<user id>.png` | the cover file on disk |
| `media_asset`, `media_attachment` | with the media worker: the R2 cover (`user_cover` purpose, target `user`, role `cover`) |

On disk, no database row records a cover: its existence is the file's existence, as in Django (`User.cover_pic`, `db/user.py:50-55`).

## Side effects

| Route | Files |
|---|---|
| POST | creates `user/cover/` if missing; writes a temporary file and renames it over the cover |
| DELETE | deletes the cover file |
| POST, with the media worker | a `PENDING` `media_asset` row, the worker's PUT, then the attachment; the previous cover's asset moves to `DELETING`; the disk file is deleted |
| DELETE, with the media worker | the attachment is deleted and its asset moves to `DELETING` |

No webhook messages are sent.

## Caching and freshness

None. Each request checks the disk. The profile routes check the same file on every view, so a new or removed cover shows at once in `cover_pic` there ([profile.md](profile.md)). Clients bust their own image caches, because the URL does not change between uploads.

## Changes from Django

- **B18** (`api/dashboard/profile/profile_view.py:176`, `:189-192`): fixed. See steps 3 and 5 of `POST` above.
- With the media worker, covers are stored in R2 (ADR 0015, owner decision), a GIF cover is refused (the worker takes JPEG, PNG and WebP only) and a cover upload counts against the 20-upload quota (W5-MDA-5).

Messages and the response shape match `UserProfileCoverView` (`profile_view.py:136-223`).

## Covers on R2 (with the media worker)

The client contract stays: the multipart field `cover`, `{"cover_pic": url | null}` and the same failure texts.

**Reading.** Every `cover_pic` (this route and the profile responses) is the user's R2 cover (`{MEDIA_PUBLIC_BASE_URL}/v1/media/<media_id>`, the first image of the `user_cover` slot), else the disk file, else `null`. `cover::urls` reads many users with one query and one file pass.

**POST.**
1. The checks of steps 1-4 above, except that the bytes must be JPEG, PNG or WebP: the worker takes no GIF, so a GIF is `Expected an image file`.
2. Transaction 1: lock the user row, apply the upload quota (20 open uploads, the refusal `Too many unfinished uploads. Please wait a few minutes and try again`), write a `PENDING` `user_cover` asset and sign its grant; commit.
3. Send the bytes to `<MEDIA_WORKER_URL>/v1/uploads/<upload_id>` with the grant (no redirects, 25 s). The worker stores the image and reports it through `media/internal/uploads/<id>/complete/` before it answers. A worker 413 is `Cover image must be under 5 MB`; 400, 415 or 422 is `Expected an image file`; anything else, or no answer, is 500. The `PENDING` asset is left to expire.
4. Transaction 2: lock the user row, attach the `READY` asset to the `user_cover` slot; the previous cover's asset moves to `DELETING` (the cleanup job removes it); commit.
5. Remove any cover file on disk; answer `{"cover_pic": "<R2 url>"}`. Each upload gets a new URL.

**DELETE.** Detaches the `user_cover` slot (its asset moves to `DELETING`) and removes any disk file. Neither present: `No cover image found`.

Erasing an account (users crate) hides the disk file after the commit and, in its own transaction, turns the R2 cover private (`media_attach::hide_slot`): `resolve/` stops naming it, and it stays attached so support can bring it back during the grace period ([ADR 0012](../../adr/0012-account-deletion-is-soft-delete.md)).

## Tests

| Test | File | Pins |
|---|---|---|
| `cover_pictures_are_validated_and_replaced` | `profile_write/socials_and_covers.rs` | no file part, a wrong part name, a non-image type, image type with non-image bytes, the stored bytes and URL, a second upload replacing the file, `GET` after upload, delete twice, `GET` after delete |
| `oversized_covers_are_refused` | `profile_write/socials_and_covers.rs` | the 5 MiB limit; JPEG, GIF and WebP signatures accepted |
| `logs_levels_socials_and_badges` | `profile_read.rs` | `cover_pic: null` without a file |
| doc-test on `is_image` | `platform/src/media/mod.rs` | PNG and WebP signatures accepted, other bytes refused |
| `covers_go_to_r2_and_replace_the_disk_file` | `media/covers.rs` | the disk URL before R2, the grant the fake worker received, `ATTACHED` asset and slot, the disk file removed, `GET` and the profile reading R2, a second upload releasing the first, delete twice |
| `worker_refusals_keep_the_routes_texts` | `media/covers.rs` | GIF and non-image bytes refused before any send; worker 413, 422 and 502 answered as the route's texts or 500; refused uploads left `PENDING` |
| `an_unreachable_worker_is_a_server_error_and_disk_covers_still_delete` | `media/covers.rs` | a dead worker is 500; a disk cover is still removed |
| `the_first_image_of_each_target_is_read_in_one_query` | `media/covers.rs` | `media_attach::first_images` keeps the lowest sort order, then the oldest row, per target, and leaves out targets without one |
