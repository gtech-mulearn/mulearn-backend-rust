# Pictures and images (`media/`, `ig_media.rs`)

`MediaStore` builds picture paths and URLs the way Django does.

| Kind | File | URL |
|---|---|---|
| Profile | `MEDIA_ROOT/user/profile/<user_id>.png` | `{BE_DOMAIN_NAME}/muback-media/user/profile/<user_id>.png` |
| Cover | `MEDIA_ROOT/user/cover/<user_id>.png` | `{BE_DOMAIN_NAME}/muback-media/user/cover/<user_id>.png` |
| IG cover or icon from before media assets | `MEDIA_ROOT/interest_group/{cover,icon}/<ig_id>.png` | `{BE_DOMAIN_NAME}/muback-media/interest_group/...` |
| Impact project image | `MEDIA_ROOT/impact_project/image/<project_id>.png` | `{BE_DOMAIN_NAME}/muback-media/impact_project/image/<project_id>.png` |

A URL is returned only when the file exists, as in Django. Otherwise the field is `null`.

Two more URL kinds need no file check:

| Kind | Stored as | URL |
|---|---|---|
| Media asset (IG cover and icon today) | `media_attachment` row | `{MEDIA_PUBLIC_BASE_URL}/v1/media/<media_id>`, served by the media worker (`asset_url`) |
| Event cover and banner | a path or a full URL in the event row | a full `http(s)` URL is kept; a path becomes `{BE_DOMAIN_NAME}/muback-media/<path>`; blank is `null` (`stored_url`) |

- `MULEARN_RS_MEDIA_ROOT` sets the root (Django's `MEDIA_ROOT`).
- `path()` refuses ids that are not safe file names, so a crafted id can never name another path.
- Single lookups (`urls`) run in one blocking task per request.
- Ranked boards call `list_ids` once per snapshot rebuild, so serving a board page touches no files.

## Interest-group images (`ig_media.rs`)

An IG's cover and icon are its first **attached** media asset for that role, by `sort_order`, `created_at`, `id` (Django `media_service.get_media`); a group without one falls back to the legacy file. `ig_media::load` answers for many groups with one query and one blocking task for the file checks, and `MinimalIg` is the `{id, name, cover_media_id, icon_media_id, cover_image, icon_image}` object event and IG pages embed. Stored ids and roles are matched exactly, as Django's dictionary lookups do.

## Uploaded files (`media/key.rs`, `files.rs`, `fetch.rs`)

Wave 4's uploads (event covers and banners, media-content posters, project logos and images, muComics pages) share one set of rules.

**Keys.** The server picks every name: `<prefix>/<uuid>.<ext>`, the purpose's folder, a lower-case hyphenated uuid and the extension of the format the bytes really are.

| Purpose | Folder | Takes | Largest |
|---|---|---|---|
| `EventCover`, `EventBanner` | `events/covers`, `events/banners` | PNG, JPEG, GIF, WebP | 5 MB |
| `MediaPoster` | `media_content/posters` | PNG, JPEG, GIF, WebP | 5 MB |
| `ProjectLogo`, `ProjectImage` | `projects/logos`, `projects/images` | PNG, JPEG, GIF, WebP | 5 MB |
| `ComicPage` | `comics/chapters` | PNG, JPEG, GIF, WebP; PDF | 5 MB; 20 MB |

**One parser.** `media::parse(purpose, text, urls)` reads every stored or submitted reference. It accepts a key only in exactly that shape under the purpose's folder (no `..`, no absolute path, no other folder), or an `http(s)` URL with a host and no user name or password where the caller passes `Urls::Allow`. Its refusals are 400 texts: "File key must not be blank.", "File must be an uploaded file, not a URL.", "File URL must be a valid http(s) URL.", "File key must be an uploaded file.". `MediaStore::read` also takes the store's own `{BE_DOMAIN_NAME}/muback-media/<key>` URL.

**Saving.** `MediaStore::save(purpose, bytes)` checks the size and the magic bytes (`media::check`), writes a temporary file and renames it into place, and answers a `Saved`. The producer stores the key in its row, then after the commit calls `keep()` and `MediaStore::replaced(purpose, old, new)`, which deletes the file the row named before; if the write failed it calls `discard()`.

**Deleting.** `MediaStore::delete(purpose, stored)` deletes only what the parser accepts for that purpose, and only when the real path stays inside the purpose's folder under `MEDIA_ROOT`. Anything else is left alone and answers `false`.

**Remote images.** `Fetch::public().image(url, purpose)` downloads an event image given as a URL (Django `fetch_event_image_from_url`): each hop resolves the host once, refuses it unless every address is public (`public_ip`), and connects to the address it vetted. Redirects are followed by hand (at most 5, each vetted again), a hop has 15 s, the body stops at 5 MB, and the bytes must be an image the purpose takes. The error texts are Django's ("URL is not allowed", "Downloaded file exceeds 5MB limit", ...). Tests use `Fetch::new(Resolver::Fixed(..), allowed)` and a local server.

Files are on disk under `MULEARN_RS_MEDIA_ROOT` and served under `/muback-media/`, as on dev. This addresses W4-EVT-22, W4-EVT-23, W4-MED-1, W4-MUC-3 and W4-PRJ-12 (numbers only; see the wave 4 discovery files).

Tests: `key_tests.rs` (unit and `proptest` cases for the parser), `files_tests.rs` (save, replace and delete on a temporary root), `fetch_tests.rs` (a local fake server: pinning, redirects, sizes, types, refused addresses).

## Who uses it

| Caller | Use |
|---|---|
| Leaderboard snapshot | `profile_pic` on student boards |
| Profile routes | `profile_pic` and `cover_pic` on profiles |
| Cover routes | read, upload and delete the cover: R2 first when the worker is set, else the file |
| Media routes (site crate) | `media/uploads/`, the worker's `complete/` and `resolve/`, `/muback-media/` |
| Public events | event cover and banner URLs; organiser, scope, collaborator and task IG images |
| Site profile picture | `public/profile-pic/{muid}/` |

## Uploads through the media worker (`media_grants.rs`, `media_worker.rs`, `media_attach.rs`)

The media worker stores images in R2 ([ADR 0015](../../adr/0015-covers-move-to-r2-media-worker.md)). The API never handles the bytes of a direct upload: it writes a `PENDING` `media_asset` row and signs a grant, the browser sends the bytes to the worker, the worker reports them stored (`READY`), and a record write attaches them (`ATTACHED`).

- **Settings** (`config_media.rs`): `MEDIA_GRANT_PRIVATE_KEY`, `MEDIA_GRANT_KEY_ID`, `MEDIA_WORKER_URL`, `MEDIA_PUBLIC_BASE_URL`, `MEDIA_SERVICE_SECRET`, Django's names. All five set turns the worker on (`Core::media_worker`); none leaves it off with one warning at startup; any other mix stops the server, naming the missing settings only. The key and the secret are `Secret`s. `MEDIA_WORKER_URL` must be https (a `127.0.0.1` URL is allowed for local fakes).
- **Grants** (`media_grants.rs`, Django `utils/media_grants.py`): ids are `med_`/`upl_` and 22 ASCII letters or digits; keys `<folder>/<uuid4>.webp`. A grant is an ES256 JWT (`iss` `mulearn-api`, `aud` `media-worker`, 300 s; claims `sub, jti, media_id, purpose, storage_key_enc, max_bytes, max_dim, iat, exp` in that order), header and claims written as Python's `json.dumps(..., separators=(",", ":"))`. `storage_key_enc` is AES-256-GCM under SHA-256(`media-grant-key-v1:` + secret), a random 12-byte nonce, the upload id as additional data. Crypto is `aws-lc-rs`. `verify` reads a grant as the worker's `verifyGrant` does (tests and fakes only). Tests run against the vector Django and the worker share: the sealed key matches byte for byte, the vector token verifies, and Rust-signed grants verify.
- **Purposes** (`media_attach.rs`, Django `utils/media_purposes.py`): `Purpose` holds the folder, `max_bytes`, `max_dimension`, `max_count` and the upload rule. `ig_cover` (2000 px) and `ig_icon` (512 px) are Django's; `user_cover` (`user/cover`, target `user`, role `cover`, 5 MiB, 2000 px, one, owner only) is ADR 0015's.
- **Worker link** (`media_worker.rs`): `check_files` (Django `_check_file` texts), `create_uploads` (locks the owner's row, applies the quota of 20 unexpired `PENDING` or `READY` uploads, W5-MDA-5, writes the rows and signs every grant in one transaction), `put` (sends bytes as a browser would: no redirects, 25 s), `service_key_ok` (constant time; an empty secret refuses everyone).
- **Slots**: `clear_slot` detaches one slot (the user cover); `first_images` reads the first image of a slot for many records in one query.

## Serving files (`media/serve.rs`, `media/mime.rs`)

`MediaStore::serve` answers `GET /muback-media/<path>` (Django `static.serve` behind `utils/media_serving.py`, W5-MDA-1):
- the type comes from the requested file name (`guess_type`, Python's `mimetypes` table for common extensions, `application/octet-stream` otherwise), with `Content-Length`, `Last-Modified` and Django's `Content-Disposition: inline; filename="..."`; a link inside the root is served under its own name and type, not its target's;
- every answer has `X-Content-Type-Options: nosniff`, and a sandboxing `Content-Security-Policy` unless it is a PDF; anything but an image or a PDF, and anything compressed, is `attachment`;
- `If-Modified-Since` (any of the three HTTP date forms) gets `304` when the file is not newer, its policy taken from the requested name;
- the path must name a file inside the root after links are resolved: no `..` part, absolute path, NUL or backslash, no directory. Each of these is the API's JSON `404`, the same as a missing file;
- the bytes are streamed in 64 KiB chunks.

Tests: `media_grants_tests.rs`, `media_worker_tests.rs` (a local fake worker), `media_attach_tests.rs`, `config_media.rs`, `media/serve_tests.rs` (header matrix, `304`, links in and out of the root, a 200 KB stream), `media/mime.rs`.

## Spreadsheets (`sheet.rs`)

- `first_sheet_cells(bytes, max_cells, take)` reads an `.xlsx` upload's first sheet one cell at a time, never as one range (a range spans every row and column from the first cell to the last). It hands `take` each cell's 0-based row, column and value, refuses past `max_cells` cells, and returns the number read. A file that is not a workbook, or has no sheet, is `Unreadable`.
- `cell` gives a cell as openpyxl reads it: whole numbers are integers, blank cells `null`, dates their text.
- `workbook(&[Sheet])` writes a small workbook in memory: inline strings, row 1 bold, stored (not compressed). `XLSX` is its content type.
- Users: the achievement bulk issue (`bulk.rs`), and the organisation import and its template (`orgs::import`).
