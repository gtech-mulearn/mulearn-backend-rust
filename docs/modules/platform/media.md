# Pictures and images (`media.rs`, `ig_media.rs`)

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

## Who uses it

| Caller | Use |
|---|---|
| Leaderboard snapshot | `profile_pic` on student boards |
| Profile routes | `profile_pic` and `cover_pic` on profiles |
| Cover routes | read, upload and delete the cover file |
| Public events | event cover and banner URLs; organiser, scope, collaborator and task IG images |
| Site profile picture | `public/profile-pic/{muid}/` |

## Planned change

Covers move to the R2 media worker that dev already uses for other media ([ADR 0015](../../adr/0015-covers-move-to-r2-media-worker.md)). `MediaStore` will get a second backend for covers; the response fields stay URLs. Profile pictures stay as they are until their own routes move.
