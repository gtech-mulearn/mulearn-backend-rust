# Pictures (`media.rs`)

`MediaStore` builds picture paths and URLs the way Django does.

| Kind | File | URL |
|---|---|---|
| Profile | `MEDIA_ROOT/user/profile/<user_id>.png` | `{BE_DOMAIN_NAME}/muback-media/user/profile/<user_id>.png` |
| Cover | `MEDIA_ROOT/user/cover/<user_id>.png` | `{BE_DOMAIN_NAME}/muback-media/user/cover/<user_id>.png` |

A URL is returned only when the file exists, as in Django. Otherwise the field is `null`.

- `MULEARN_RS_MEDIA_ROOT` sets the root (Django's `MEDIA_ROOT`).
- `path()` refuses ids that are not safe file names, so a crafted id can never name another path.
- Single lookups (`urls`) run in one blocking task per request.
- Ranked boards call `list_ids` once per snapshot rebuild, so serving a board page touches no files.

## Who uses it

| Caller | Use |
|---|---|
| Leaderboard snapshot | `profile_pic` on student boards |
| Profile routes | `profile_pic` and `cover_pic` on profiles |
| Cover routes | read, upload and delete the cover file |

## Planned change

Covers move to the R2 media worker that dev already uses for other media ([ADR 0015](../../adr/0015-covers-move-to-r2-media-worker.md)). `MediaStore` will get a second backend for covers; the response fields stay URLs. Profile pictures stay as they are until their own routes move.
