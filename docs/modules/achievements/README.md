# Achievements (`crates/achievements`)

The achievements module owns the achievement catalog, the rules that make a learner eligible, claiming, the admin tools around issuing, and the public list of a user's achievements.

| Part | Routes (`dashboard/achievement/…`) | Access | Status |
|---|---|---|---|
| Catalog | `list/` (GET) | login | served |
| Catalog writes | `create/` (POST), `update/{id}/` (PUT), `delete/{id}/` (DELETE) | `achievement.create`, `.edit`, `.delete` | served |
| Standing | `eligible/`, `progress/` (GET) | login | served |
| Claim | `claim/{id}/` (POST) | login | served |
| Simulate, debug | `simulate/{muid}/`, `debug/{muid}/{id}/` (GET) | `achievement.view` | served |
| Rules | `rules/` (GET), `rules/create/` (POST), `rules/{id}/` (GET, PATCH), `rules/{id}/activate/`, `deactivate/` (POST) | `achievement.view` (GET), `.create`, `.edit` | served |
| Issuing by hand | `manual-issue/`, `revoke/` (POST) | `achievement.issue`, `achievement.revoke` | served |
| Logs | `audit/{muid}/`, `issued-log/` (GET) | `achievement.view` | served |
| Bulk issue | `bulk-issue/` (POST), `bulk-issue/template/` (GET) | `achievement.issue` | served |
| Public list | `list/user/{muid}/` (GET) | anyone | served |
| Credential link | `issue-vc/` (POST) | login: the holder | served |
| Bulk claim | `bulk-claim/` (POST) | the backend key (`Api-Key`) | served (wave 4d, `bulk_claim.rs`) |

Every `achievement.*` action (`view`, `create`, `edit`, `delete`, `issue`, `revoke`; the editor's `achievement.manage` bundle) is verified Admins and holders of the "Achievement Management" capability (a `dynamic_user` row, or a verified role with a `dynamic_role` row), as Django's `capability_required(ACHIEVEMENT_MANAGEMENT)`.

## Behaviour

- **Rules.** Each achievement has versioned rules; the newest active one decides. A rule type reads one fact: `milestone` the wallet's karma (`total_karma`) or the count of approved karma logs (`total_tasks`), `event` the approved logs of the tasks of one event, `task_completion` an approved log of one hashtag. The facts a set of rules needs are loaded once, in a fixed number of queries. Reasons, progress objects and percentages read as Django's did (`total_karma: 250/200`, `Event Attendance: 1/2`). A rule whose conditions cannot be read (not an object, a threshold that is not a number) is ineligible ("Invalid rule conditions") instead of failing everyone's list.
- **`eligible/`** lists the open achievements the caller meets; **`progress/`** lists every active rule with `claimed`, and "Already claimed" for held ones. Achievements an admin granted and no rule covers follow ("Manually granted").
- **Claiming** checks and issues in one transaction under the caller's row lock, so two claims at once never issue twice (dev's `user_achievements_log` has no unique key, though `latest.sql` puts one on user and achievement). A met rule issues with its version (source `user_claim`); with no active rule, a pending grant issues it (version 0, source `manual_grant_claim`) and marks the grant claimed. The answer echoes `has_vc` as `vc_pending`; no credential is queued (Django queued none either).
- **Rule writes** take `milestone`, `event` or `task_completion` (Q9) with conditions their type reads: `milestone_type` total_karma or total_tasks and `required_value` ≥ 0; `event_name` and `required_attendance` ≥ 1; `task_hashtag`. Create makes the achievement's next version and turns its other rules off; activate turns the others off too. Both lock the achievement's row first. An edit changes `rule_type` and `conditions` only, and an old rule of a retired type may still have its conditions edited.
- **Manual issue** issues a plain achievement (source `admin_manual`) and grants one with a VC, so its holder claims it (Q10). **Revoke** takes the holding, marking any grant revoked, or else a pending grant. Neither acts on the caller's own achievements (403, Q13). Both lock the target user's row.
- **Bulk issue** reads the first sheet of an `.xlsx` (`muid` and `achievement_id` headers in row 1, rows with both cells set), at most 2000 rows. The sheet is read one cell at a time, at most 200,000 cells, so the work a file makes stays bounded. Each row is issued or granted as manual issue does, and reported in Django's per-row shape (`{row, muid, reason}`). The users and achievements are read in set queries, the named users are locked in id order before they are read, and the holdings, audit rows and grants are written in a few multi-row statements, whatever the number of rows. The file is one transaction. The template is openpyxl's two-header workbook.
- **Catalog writes** take JSON, form or multipart bodies. Name 75, description 300, type 36, template 100 and icon 100 characters; `tags` is a list (a form sends it as JSON text); `has_vc` reads text as Django did. An icon is a PNG, JPEG, GIF or WebP file under 5 MB (stored as `achievements/icons/{id}.png` once every field passed), or an `http(s)` link; update keeps the icon when none is sent. Update refuses keys outside the editable fields ("Unknown field."), accepts and ignores `is_active` (Q12), and reports a taken name as DRF did. A delete is refused while anyone holds the achievement; its rules, grants and audit rows go with it.
- **`list/?user_id=`** marks the achievements a user holds when the caller may see them: their own, anyone's for `achievement.view` holders, and otherwise only an active public profile's, as the public list shows them. Other users read as unknown ones (nothing marked).
- **The public list** answers a private, suspended or unknown μID alike ("An unexpected error occurred.", as Django answered an unknown one), and leaves out `user_id`. A `vc_url` shows only when it is a link from the credential issuer.
- **`bulk-claim/`** needs the `Api-Key` header to equal `BACKEND_API_KEY` (compared in constant time; no key configured refuses every call). A refused call is DRF's: 401 "Authentication credentials were not provided." with `WWW-Authenticate: Bearer realm="api"` without a login, 403 "You do not have permission to perform this action." with one. `date_from` and `date_to` (JSON or form) default to yesterday (UTC) and are read as Python's `datetime.fromisoformat` ("Invalid date format. Use ISO format (YYYY-MM-DD).", "Invalid date range: date_from cannot be after date_to."). It queues Django's Celery `mu_celery.achievement_tasks.bulk_check_and_issue_achievements(date_from_str, date_to_str, performed_by_id=None)` and answers "Bulk sync job scheduled successfully."; a queue that cannot take it answers "An unexpected error occurred.". A body that is neither JSON nor a URL-encoded form, multipart included, answers 415 with DRF's text (`Unsupported media type "multipart/form-data" in request.`, W2-IGA-71).
- **`issue-vc/`** records the holder's credential link once, under the holder's row lock. The link must be `https://` on the host of `QSEVERSE_BASE_URL` and at most 100 characters; with no issuer configured, no link is accepted.

## Changes from Django

| Number | Change |
|---|---|
| W2-IGA-8 | Claim, issue, grant and revoke each run in one transaction under the user's row lock. |
| W2-IGA-23 | `issued-log/` searches the user's `full_name`. Django searched `first_name`, which does not exist, so any search failed (500). |
| W2-IGA-24 | An edit that sends `is_active` is accepted (Q12). Django's strict serializer refused every dashboard edit. |
| W2-IGA-25 | A form's `tags` is read once. Django stored a multipart edit's tags as a list holding the JSON text. |
| W2-IGA-26 | Column limits are checked, the name is unique by its key, and an icon file is stored only for an accepted write. |
| W2-IGA-27 | `id`, `created_by`, `created_at` and the other audit columns are not writable. |
| W2-IGA-29, -30 | Rules are written only with a type the engine has data for and conditions it can read (Q9). |
| W2-IGA-31 | Activating a rule turns the achievement's other rules off. |
| W2-IGA-32 | `ig_karma`, `skill` and `streak` rules are refused on create and edit: nothing feeds their tables. Old ones are still read. |
| W2-IGA-34 | Revoking a held achievement also marks its grant revoked. |
| W2-IGA-35 | Manual issue grants a VC achievement, as bulk issue did (Q10). |
| W2-IGA-36 | An achievement someone holds is not deleted (Q9). Django's cascade erased earned achievements. |
| W2-IGA-37 | `list/` is by name, `rules/` by creation, the public list by issue time. |
| W2-IGA-38 | Bulk issue is capped at 2000 rows, reads in set queries and is one transaction. |
| W2-IGA-39, -45 | `issue-vc/` takes only issuer links of at most 100 characters; the public list hides other links (Q10). |
| W2-IGA-40 | `icon_url` is built from the configured media host, not the request's `Host`. |
| W2-IGA-46 | Icons are raster images checked by their bytes; icon links are `http(s)` (Q11). |
| W2-IGA-47 | Admins cannot issue, grant or revoke their own achievements (Q13). |
| W2-IGA-48 | A private profile's achievements read as an unknown user's; `user_id` is gone (Q14). |
| W2-IGA-65 | Bulk issue reads the sheet one cell at a time and refuses one of more than 200,000 cells ("A file may hold at most 200000 cells"). |
| W2-IGA-66 | Bulk issue locks the named users in id order and writes its rows in multi-row statements. |
| W2-IGA-67 | `list/?user_id=` marks another user's holdings only for `achievement.view` or on an active public profile. Django marked anyone's. |
| W2-IGA-68 | `issue-vc/` locks the holder's row first (ADR 0017); a suspended holder gets "User not found". |
| W2-IGA-69 | `bulk-claim/` queues each bound's date part. Django queued the text as sent, so a bound with a time passed the check and then failed in the job, which reads plain dates. |
| W2-IGA-71 | `bulk-claim/` reads JSON and URL-encoded forms only; any other body type, multipart included, answers 415 with DRF's "Unsupported media type" text. Django read multipart too, and answered "An unexpected error occurred." to other types. No caller sends either: the scheduler service sends its jobs' payloads as JSON, and the dashboard only names the path. |
| W5-CEL-3 | The job has a Rust handler (`mulearn-worker`, through `sync.rs`), served once the task's route moves to the Rust worker: at most 31 days a run, one run at a time, a fixed number of queries per 200 users. The route itself is unchanged. See [worker](../worker/README.md#scheduled-jobs). |
| — | Manual issue of an unknown achievement answers "Achievement not found"; Django answered "Achievement already issued or failed". |

## Open items

- Icons stay files on this server: the media worker has no achievement purpose yet (needs a Django change, Q11).
- Server-side credential issuance does not exist on either side (W2-IGA-33).
