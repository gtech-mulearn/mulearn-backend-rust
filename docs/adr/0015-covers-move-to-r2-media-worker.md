# 0015. Cover pictures move to the R2 media worker

- Status: Accepted (product owner, 2026-12-17: "in muback media i guess, but it should be migrated to the new CDN R2 setup which is used in dev")
- Date: 2026-12-17
- Deciders: product owner

## Context

**Today, dev and production store covers the same way:**
- On local disk at `media/user/cover/<user_id>.png`, served under `/muback-media/` (`api/dashboard/profile/profile_view.py:136-223`).
- No database column records a cover. `User.cover_pic` (`db/user.py:50-55`) checks whether the file exists and builds the URL.
- The URL never changes between uploads, so both the dashboard and the app bust their image caches by hand.
- Production's two stacks mount **different** media directories: `/var/www/mulearnbackend/media` and `/var/www/mulearn-pod1/media`. Some covers may exist on only one of them.

**Dev already has an R2 media system:**
- the `mulearn-media-worker` Cloudflare Worker;
- the `media_asset` and `media_attachment` tables (alter-1.96);
- `utils/media_grants.py` (ES256 upload grants, AES-GCM storage keys) and `utils/media_service.py` (PENDING → READY → ATTACHED → DELETING);
- a cleanup beat job.

The browser uploads straight to the worker with a signed grant. The worker checks the real type (JPEG, PNG or WebP only), converts to WebP, strips metadata and writes to R2. Images are served at `<MEDIA_PUBLIC_BASE_URL>/v1/media/<media_id>`, cached for a year and immutable. Only interest-group covers and icons use it, and no client uses the grant flow yet. Production has none of this.

Rust wave 0 ported the cover routes onto disk (`crates/platform/src/media.rs`, `crates/profile/src/cover.rs`). That port adds a magic-byte check and an atomic write.

## Decision

Covers move to the R2 media system. The client contract does not change:
- multipart field `cover`;
- response `{"cover_pic": "<full URL>" | null}`;
- the same failure texts.

**First, in Django:**
- Add a `user_cover` purpose to `utils/media_purposes.py`: folder `user/cover`, target `user`, role `cover`, 5 MiB, one per user, only the owner may upload.
- Make `User.cover_pic` read R2 first, then disk, the same way `InterestGroup._image_url` does. During the mixed period Django and Rust then return the same URL.

**Then in Rust:**
1. **`platform::media_grants`** ports `utils/media_grants.py` byte for byte, and is tested against the shared test vector in `utils/tests/media_grant_vector.py`. It covers the id formats, the storage key, the ES256 grant and the AES-GCM storage key with the upload id as additional data. The service needs the same five `MEDIA_*` settings as Django and refuses to start without them.
2. **`POST cover-pic/`:**
   - Check the size (at most 5 MB) and the magic bytes (JPEG, PNG or WebP; GIF is dropped).
   - In one transaction, lock the user row, create a PENDING asset and sign a grant.
   - Send the bytes to the worker over https, without following redirects.
   - Attach the READY asset and move the old cover to DELETING.
   - After commit, remove the legacy disk file.
   - The bytes pass through the API in this phase; at 5 MB that is acceptable.
3. **`DELETE cover-pic/`** detaches only the `user_cover` slot, and removes any legacy file.
4. **`GET cover-pic/` and every profile response** use the R2 URL, then the disk URL, then `null`.
5. **Later, optional:** clients upload straight to the worker with `POST /api/v1/media/uploads/ {"purpose":"user_cover"}` and send `cover_media_id`. The multipart path then retires.

**Migrating the existing files** is a one-off, idempotent and resumable job:
1. **Inventory both production media directories.** For each file record the user id, size, mtime, sha256, the type found from its bytes, and the image size. Keep the newer file when both directories have one, and drop orphans.
2. **Rehearse** a sample against the dev worker.
3. **Deploy the new write path,** so that new uploads go to R2.
4. **Upload** at about 5–10 per second. Skip users who already have an R2 cover. Write each media id back into the manifest.
5. **Run a catch-up pass,** then **verify:**
   - the attached count matches the manifest;
   - a sample of `HEAD` requests answers 200 `image/webp`;
   - the dashboard and the app show the covers.
6. **Delete the disk files only after a grace period.** Until then rollback means reading disk first again.

## Consequences

- **Until all the prerequisites are in place, the cover routes stay on Django.** These are:
  - alter-1.96 on the production database;
  - the media endpoints that the worker calls back;
  - a production worker with its own keys;
  - the `MEDIA_*` settings;
  - the cleanup job, with dry-run turned off after verification;
  - the `user_cover` purpose.

  The wave 0 Rust cover code (disk) is kept for parity, but nginx does not send `cover-pic/` to Rust until it speaks R2.
- **The dashboard must add the media host to `images.remotePatterns` in `next.config.ts`.** Otherwise `next/image` refuses the new URLs and every cover falls back to the default. The app needs no change.
- Each upload gets a new URL, so the clients' manual cache-busting becomes harmless and can go later.
- GIF covers are refused from now on. Existing GIFs are converted during the migration.
- The same plan can later move profile pictures. The `user/qr/` files, which nothing reads, can be deleted.

## Alternatives considered

- **Keep covers on disk.** Disk does not work with more than one stateless node. Production's two directories already disagree.
- **Rust writes to R2 directly with S3 credentials.** This bypasses the worker's type check, conversion and metadata stripping, and puts R2 keys in the API. Dev moved away from exactly this design in 914b4039.
- **Change the clients to the grant flow first.** This is the end state, but it blocks the migration on dashboard and app releases. The relay keeps today's contract.
