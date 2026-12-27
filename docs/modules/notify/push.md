# Push notifications (`push/`)

The app registers its FCM token here and keeps each learner's push settings. The dashboard's Push tab uses the admin routes to change the push engine's settings, write campaigns, and read the delivery numbers.

Rust keeps the rows, starts campaigns and sends the test push (wave 4d). The push tasks (activity pushes, the engagement engine, campaign chunks, the start of scheduled campaigns) run on whichever worker they are routed to: Python's Celery workers, or `mulearn-worker` once `MULEARN_RS_WORKER_TASKS` lists them (wave 5c, [worker](../worker/README.md#push-family)):

- `POST push/admin/campaigns/{id}/send/` marks the campaign `sending` and queues Django's first chunk task, as Django does.
- `POST push/admin/test/` sends at once through FCM's HTTP v1 API (`platform::fcm`), as Django does.
- `configured` is true when `PUSH_ENABLED` is on (default) and `FIREBASE_CREDENTIALS` is not empty, as in Django. Rust reads the service account (the JSON itself or a file path) only when a test push is sent, and never logs it. `MULEARN_RS_FCM_BASE_URL` (default `https://fcm.googleapis.com`) points the sends elsewhere; the tests use a local fake.

## Routes

| Method | Path | Access | Django view | Module |
|---|---|---|---|---|
| POST, DELETE | `push/devices/` | login | `DeviceAPI` | `devices.rs` |
| POST | `push/opened/` | login | `OpenedAPI` | `devices.rs` |
| GET, PATCH | `push/preferences/` | login | `PreferenceAPI` | `prefs.rs` |
| GET | `push/admin/config/` | team | `AdminConfigAPI` | `config/` |
| PATCH | `push/admin/config/` | verified Admin | `AdminConfigAPI` | `config/` |
| GET, POST | `push/admin/campaigns/` | team | `AdminCampaignAPI` | `campaigns/` |
| GET | `push/admin/campaigns/{id}/` | team | `AdminCampaignDetailAPI` | `campaigns/` |
| POST | `push/admin/campaigns/{id}/cancel/`, `{id}/send/` | team | `AdminCampaignActionAPI` | `campaigns/` |
| POST | `push/admin/test/` | team | `AdminTestAPI` | `test_push.rs`, `sender.rs` |
| GET | `push/admin/stats/` | team | `AdminStatsAPI` | `stats.rs` |
| GET | `push/admin/audience-options/` | team | `AdminAudienceOptionsAPI` | `options.rs` |

"team" is `team_notify.manage`: a verified Admin, or a holder of the Push Notifications capability ([team](team.md#access)). Changing the settings needs `push_config.write`, which only a verified Admin has.

## Devices

`POST push/devices/` takes `token`, `platform` (`android`, `ios` or `web`, any case), `app_version` (cut to 20 characters) and `timezone`. A timezone that is not an IANA name is dropped, as in Django. The answer is `{"registered": true}`.

A token belongs to whoever registered it last, so a phone shared by two accounts only gets the pushes of the one signed in. Registering a stopped token starts it again with its failure count at 0. `last_seen_at` is written at most once an hour when nothing else changed.

`DELETE push/devices/` stops the caller's own token. The token comes from the body, else the query string. `POST push/opened/` marks the caller's delivery with that `dedupe_key` as opened.

## Settings

`GET push/preferences/` answers the learner's settings. Before the first save, those are the defaults of the push config: push and engagement on, nothing muted, and the default quiet hours and zone. The answer ends with `quiet_hours_enabled`, true when the stored hours differ: equal hours mean no quiet hours, which the senders already honour, so the switch has no column of its own. `PATCH` changes any of, checked in this order:

- `push_enabled`, `engagement_enabled`, `quiet_hours_enabled`: JSON booleans, all three checked first ("{name} must be true or false.").
- `quiet_hours_enabled` false stores `quiet_end` equal to `quiet_start`, keeping the start hour. True with equal hours stores the config's `default_quiet_start` and `default_quiet_end`; hours that already differ are kept.
- `muted_categories`: a list of names, sorted, each kept once, at most 20.
- `quiet_start`, `quiet_end`: whole hours from 0 to 23. Hours sent with the switch win over what it restores.
- `timezone`: an IANA name.
- Last, `quiet_hours_enabled` true that still leaves equal hours (both sent equal) is 400 "Quiet hours need different start and end hours." and nothing is saved.

It saves every field and answers "Notification settings saved." with them and `quiet_hours_enabled`. The switch follows Django PR #3538 (`fix/push-outreach-audit`), not yet merged when it was ported.

## Push config

`GET push/admin/config/` answers `{configured, global, rules, types, limits}`. These are the code defaults merged with the `push_config` rows. `types` lists the 43 notification types that can push, with each one's switch. `limits` gives each numeric global setting's `[lowest, highest]`, the ranges `PATCH` checks, so the editor bounds its inputs by the same rule. `PATCH` takes any of `global`, `rules` and `types`:

- Every value is checked before anything is written, with Django's messages.
- Hours a `global` change touches must stay usable, over the saved row and the defaults: the default quiet hours must differ ("Default quiet hours need different start and end hours.", since turning a learner's quiet hours back on restores them), and the reminder window must end after it starts ("The reminder window must end after it starts.", the window does not wrap midnight). A pair the change does not touch is not checked, so other settings still save over an old row with equal hours. These checks come before the `rules` and `types` checks, as in Django, and run again on the row read under the section's lock, so two admins each moving one end cannot store an unusable pair (W2-NTF-12). `limits` and these checks follow Django PR #3538.
- Each section that changes is saved under a row lock (made first when the section has none, W2-NTF-37) and logged as `PUSH_CONFIG_UPDATE`, with the sections before and after.
- A rule change that sets `variants` drops the rule's old single-copy fields, as in Django.
- After the commit, Rust deletes Django's cached copy (`:1:push:config:v1`), so the Python engine reads the new settings at once.

The defaults live in `config/defaults.rs` and in Django's `api/push/config.py`. The Rust worker's engine reads `config/defaults.rs` (and the rows, each chunk, without Django's five-minute cache). While Python still runs any push task, a change to one must be made in the other.

## Campaigns

`GET push/admin/campaigns/` lists the newest 100 campaigns. `GET push/admin/campaigns/{id}/` answers `{"campaign": …}`, one campaign in the list's form, for the Sent history's links to older campaigns; an unknown id answers 404 with statusCode 400 "Campaign not found." (Django PR #3538). `POST` saves one, with Django's checks and messages, in this order:

1. `title`: 1 to 100 characters.
2. `body`: 1 to 240 characters.
3. `route`: an app path of at most 255 characters, or none.
4. `audience`: `{type, ids}` (all, roles, igs, colleges, or up to 5,000 muids).
5. `scheduled_at`: an ISO time with a zone, at most a minute ago.
6. `respect_quiet_hours`: a JSON boolean, default true.

A campaign with a time is `scheduled`, one without is a `draft`. `target_count` is the number of people with an active device in the audience. The answer gives `scheduled_at` with the offset it was sent with; the list gives it in UTC. The campaign is logged as `PUSH_CAMPAIGN_CREATE`.

`POST push/admin/campaigns/{id}/cancel/` cancels a draft, scheduled or sending campaign and logs `PUSH_CAMPAIGN_CANCEL`. A finished campaign answers 400 "This campaign is already {status}.". An unknown campaign or action answers 404 with statusCode 400, as in Django.

`POST push/admin/campaigns/{id}/send/` starts a draft or scheduled campaign: it becomes `sending`, `PUSH_CAMPAIGN_SEND` is logged, and after the commit Django's `mu_celery.push_tasks.send_campaign_chunk(id, None)` is queued. Other states answer 400 "This campaign is already {status}."; a server without push answers 400 "Push is not configured on this server (FIREBASE_CREDENTIALS).". When the queue cannot take the task, the campaign goes back to the state it had and the answer is 500.

## Test push

`POST push/admin/test/` sends `title` (default "Test push", 100 characters), `body` (default "Push notifications work on this device.", 240 characters) and `route` (an app path) to the caller's own active devices, at once, as Django's `sender.deliver` does: the kill switch and having no device are the only checks; the tokens take their share of the per-minute budget in Django's cache (`push:rate:<minute>`, shared with the Python workers; over it nothing is sent and the wait is reported); a dead token is retired and any other failure counts towards retiring it at ten; one `push_delivery_log` row (source `test`, kind `TEST`) records the try. Every try is logged as `PUSH_TEST_SEND` with its outcome. Nothing delivered answers 400 with the outcome and a `reason`, the first that applies (Django PR #3538):

| `reason` | When | Message |
|---|---|---|
| `paused` | the kill switch skipped every device | "Pushes are paused for everyone. Turn them back on in Push settings, then send the test again." |
| `throttled` | the minute's budget was spent (`retry_after` seconds) | "This minute's sending limit is used up. Try again in {n} seconds." |
| `no_device` | the caller has no active device | "This account has no phone set up for pushes. Sign in to the app on a phone and allow notifications, then send the test again." |
| `failed` | Firebase refused every token | "Firebase refused the push to your phone. Try again, or sign in to the app again on the phone to refresh it." |
| `unknown` | anything else | "No push was sent. Try again in a minute." |

## Stats and the audience picker

`GET push/admin/stats/?days=N` covers the last N days (1 to 90, default 14). It answers:

- deliveries by source, kind and status, with how many were opened;
- sent and opened counts per copy variant;
- the number of active devices and of their users.

`GET push/admin/audience-options/?type=roles|igs|colleges|muids` lists the choices for a campaign's audience. It takes `search`, `pageIndex` and `perPage` (1 to 50, default 25). People are paged by muid: pass the previous page's `nextCursor` as `after`.

## Changes from Django

| Number | Django | Rust |
|---|---|---|
| W2-NTF-22 | Any text of up to 255 characters registered as a token, an account could hold any number of active devices, and registration had no limit | Only FCM-shaped tokens (32 to 255 characters of letters, digits, `_`, `-` and `:`) register: anything else is 400 "This is not a device token.". An account keeps 10 active devices; registering an 11th stops the one seen longest ago. An account registers at most 30 times an hour (429) |
| W2-NTF-23 | A token moved to whoever registered it | Kept for shared phones. Each move to another account is logged |
| W2-NTF-13 | A campaign's `target_count` counted suspended accounts, unverified or inactive role links and former IG members | Only active, unsuspended accounts with an active device, through verified active roles, active IG links and verified colleges. The picker does not offer suspended accounts. The Python sender follows in wave 5 |
| W2-NTF-10 | A value of the wrong JSON type gave 500: a token, key or version that is not text, a timezone that is not text, a `days` that is not a number | 400 with the field's message ("A device token is required.", "dedupe_key is required.", "app_version must be text.", "timezone must be an IANA name like Asia/Kolkata.", "days must be a whole number."); the test push's `title`, `body` and `route` answer "<field> must be text." |
| W2-NTF-11 | Python truthiness was taken as data: `true` saved as hour 1 or cap 1, and the text `"false"` as `respect_quiet_hours` true | Hours and caps must be numbers, switches JSON booleans: "quiet_start must be an hour from 0 to 23.", "respect_quiet_hours must be true or false." |
| W2-NTF-12 | Settings were read, merged and written without a lock, so two admins saving the same section lost one change. Any `types` key was stored | Each section is saved under a row lock. A `types` key that cannot push is 400 "{type} is not a notification type that can push." |
| W2-NTF-37 | (Rust, before release) A first save of a section had no row to lock, so two at once each started from the defaults and the later dropped the other's keys | Each section gets its row before it is locked; a section that had none and stays empty keeps none |
| W2-NTF-33 | (Rust, before release) Two registrations at once could both pass the device cap of W2-NTF-22, and an account suspended meanwhile still registered | A registration holds the account's row first; an account suspended or erased meanwhile gets 400 "User not found" |
| W2-NTF-34 | Two preference saves at once lost one change | A save holds the account's row first and reads the other's change |
| W2-NTF-36 | A campaign's role audience counted links that were revoked but still marked verified and active | A revoked link counts for nothing, as in the permission checks |
| W2-NTF-38 | Only a muid list had a cap (Rust also deduplicated in quadratic time before release) | Every list holds at most 5000 ids ("at most 5000 ids"; muids keep "at most 5000 muids"); repeats are dropped in one pass |
| W2-NTF-39 | A campaign whose first chunk could not be queued stayed `sending` for ever | It goes back to the state it had, and the send answers 500 |
| W2-NTF-16 | Each stats visit scanned up to 90 days of deliveries | One answer per `days` is kept for a minute |
| W2-NTF-17 | The people search matched any part of every user's muid and name | A muid matches from its start (the unique index), a name from 3 characters |
| W2-NTF-41 | (Django PR #3538) Turning a member's quiet hours on restored the global default hours with `int()`, which takes `"21"` or `21.0` and gives 500 for anything else | A stored default that is not a whole JSON number gives the code's default hour. The settings page only saves whole numbers, so only a row edited by hand differs |
| W2-NTF-42 | Dev's Django (before PR #3538 merges) answers neither `quiet_hours_enabled` on `push/preferences/` nor `limits` on `push/admin/config/` | Rust follows the PR and answers both. Parity against dev sees each as one added key; the rule accepts it only when it is the sole difference, no row differs, and its value is what the PR computes (the hours differ; whole `[lowest, highest]` ranges). Once the PR merges, the difference goes away |

The people picker still lists private profiles: it is a team tool (W2-NTF-27, kept as Django).

Parity checks W2-NTF-10, 11, 12, 22 and 42 with rules that also check the rows behind each difference (`tools/paritylib/wave2/rules_push.py`). The API tests in `crates/server/tests/api/notify_push/` cover the others ([parity](../../operations/parity.md)).
