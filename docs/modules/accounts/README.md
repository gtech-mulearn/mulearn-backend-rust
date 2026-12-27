# Accounts (`crates/accounts`)

The accounts module owns the routes under `register/`: signup itself ([signup.md](signup.md)), the signup form's reference lists and its place search, and the onboarding steps after signup (chosen domains and end goals, a request for a missing organisation, the Discord link). The signup codes are in [email_verification/](../email_verification/README.md). It also serves the account's own erasure, beside the profile routes ([delete.md](delete.md)), and the referral routes under `dashboard/referral/`.

| Part | Routes (`register/…`) | Access | Status |
|---|---|---|---|
| Signup | `register/` (POST) | anyone | served; cutover waits for the dashboard ([signup.md](signup.md#cutover)) |
| Reference lists | `role/list/`, `colleges/`, `department/list/`, `company/list/`, `country/list/`, `community/list/`, `area-of-interest/list/` (GET); `state/list/`, `district/list/`, `schools/list/`, `college/list/` (POST) | anyone | served |
| Place search | `location/` (GET) | anyone | served |
| Place names | `user-country/`, `user-state/`, `user-zone/` (GET) | anyone | served (wave 4d) |
| Lookups | `lc/user-validation/` (POST, login), `email-verification/` (POST, anyone) | as listed | served (wave 4d) |
| Onboarding choices | `select-domains/`, `select-endgoals/` (POST) | login | served |
| Organisation request | `organization/create/` (POST) | login | served |
| Discord link | `connect-discord/start/` (GET, new), `connect-discord/` (GET) | login | served; cutover waits for the dashboard (below) |
| Own erasure | `dashboard/profile/` (DELETE), `dashboard/profile/delete-code/` (POST, new) | login | served; no client calls it yet ([delete.md](delete.md#cutover)) |
| Referrals | `dashboard/referral/` (GET), `dashboard/referral/send-referral/` (POST) | login | served; no client calls them (`referral_view.py`) |

The lists and the place search are public: a token is not needed, and a bad or expired one is ignored. The other routes answer 403 with `statusCode` 1000 without a valid login, as Django's.

## Behaviour

- **The GET lists** answer every row as `{id, title}` (roles, colleges, departments, companies, communities) or `{id, name}` (countries, active interest groups as `aois`). `department/list/` ignores its query string, as Django did; the dashboard sends `?search=&perPage=20` and filters on its side.
- **The POST lists** take their parent from the body (JSON or form): `country` for states, `state` for districts (the districts of the state's zones), `district` for schools. A missing or null parent matches the rows without one, as Django's `filter(x=None)` did; for states and districts that is none.
- **`college/list/`** lists colleges of `district` (when it is set) whose title contains `search` (case and accents folded), by title, with every department. A search, or a browse without a district, shows at most 20 colleges; a district browse at most 500.
- **`location/`** splits `q` at commas. A district matches when its name, its state's or its country's contains any term. The answer is a bare list of at most seven `{id, location: "district, state, country"}`, by district name. Empty terms are dropped and the first five count; with no term left the answer is 400 "Query parameter 'q' is required". A client gets 60 searches a minute.

- **`user-country/`** lists every country as `[{country_name}]`, by name, kept 60 seconds. **`user-state/?country=`** lists the states of the named country as `[{state_name}]`, and **`user-zone/?state=`** the zones of the named state as `[{zone_name}]`. The answer is always a list; when nothing matches it is empty and carries Django's message.
- **`lc/user-validation/`** reads the `muid` header and answers `{id, muid, name, email, phone}` of that active user. A caller sees only themselves unless they hold `account.lookup` (verified Admins, and holders of the LC Reports capability); any other muid answers "Invalid muid", as on Django.
- **`email-verification/`** answers `{value: true}` "This email already exists" when any account has the email, else `{value: false}` "User email not exist". A client may ask 30 times an hour.

- **`select-domains/` and `select-endgoals/`** replace the caller's whole list with the body's `domains` / `endgoals`, which must be a non-empty JSON array ("Domains is required." / "Endgoals is required.", as Django). Each item is read as DRF reads a `CharField` (text or a number, trimmed); blank items and repeats (case and accents folded) are dropped; an item may have 100 characters and a list ten items. The old rows go and the new ones come in one transaction, with time-ordered ids, so `dashboard/user/info/` lists them in the order chosen.
- **`organization/create/`** stores a request in `unverified_organization` (`created_by` the caller) for an admin to verify. Fields are Django's serializer's: `title` (100 characters) and `org_type` (College, Company, Community or School, else "Invalid organization type") required; `graduation_year` (an integer that fits the column) and `department` (an id) optional and nullable. Refusals are DRF's field map inside `message.general`, fields in the serializer's order. A user may send ten requests an hour.
- **`connect-discord/start/`** answers `{url}`: Discord's authorize page for this app (`identify guilds.join`), with a `state` signed for the caller and valid ten minutes, and `{FR_DOMAIN_NAME}/dashboard/connect-discord` as the way back.
- **`connect-discord/?code=…&state=…`** needs the code ("Invalid or no token given") and the caller's own unexpired state. It exchanges the code at Discord as Django did ("Discord is temporarily unavailable. Please try again." when Discord does not answer, "Failed to get access token" for a refusal) and queues Django's `mu_celery.task.onboard_user(access_token, user_id)`, which joins the user to the guild and saves their Discord id; "You will be added to the discord server soon". A user may try ten codes an hour. When the Discord app is not configured, or the queue cannot take the task, the answer is 503 with the unavailable text.

- **`dashboard/referral/`** lists the accounts that signed up with the caller's referral (the `user_referral_link` rows signup writes), oldest first, then by id: `[{id, full_name, muid, karma, level}]`, `karma` 0 without a wallet and `level` null without a level. Suspended and deleted accounts are listed too, as Django listed them. It is not paged, as Django's.
- **`send-referral/`** takes `{email, invite_type}` (JSON or a form). An address that is not a valid email is 400 with Django's sentence; `invite_type` must be `Karma` or `Mucoin`, else 400 "invite_type must be Karma or Mucoin." (W4-CAT-7). The answer is "Invited successfully" whether or not an account has the address; only an address no account has is mailed. The mail is Django's `mu_celery.task.send_email` with Django's subject and template, queued after any write commits. A user may send five an hour; the sixth gets 429.
- **A μCoin invite** needs the `mucoin` task (else 400 "Mucoin invites are not available." before anything is written) and a coin (else 400 "You Don't have enough mucoins"). In one transaction it takes one coin with `UPDATE wallet SET coin = coin - 1 WHERE user_id = ? AND coin >= 1` (the rest of the wallet row is not rewritten), writes the invite (`mucoin_invite_log`, the code signup's `invite_code` looks up) and the debit (`mucoin_activity_log`); the mail carries the code. An invite to a registered address takes the coin too, and sends no mail.

## Cutover: the Discord link

The dashboard opens a fixed `NEXT_PUBLIC_DISCORD_AUTH_URL` and sends back only `code`. Before `connect-discord/` moves to Rust, the dashboard must take the URL from `connect-discord/start/` and pass `state` with `code`. Rust reads `DISCORD_CLIENT_ID`, `DISCORD_CLIENT_SECRET` and `FR_DOMAIN_NAME` from the same `.env` as Django; `MULEARN_RS_DISCORD_API` points the exchange elsewhere (tests and parity use a local fake).

## Data

Reads `role`, `organization`, `department`, `country`, `state`, `zone`, `district` and `interest_group`. Writes `user_domains`, `user_endgoals` and `unverified_organization`; the referral routes read `user_referral_link`, `user`, `wallet`, `user_lvl_link` and `level`, and a μCoin invite writes `wallet.coin`, `mucoin_invite_log` and `mucoin_activity_log`; the Discord id is written by the Celery task. Signup writes the account's rows ([signup.md](signup.md#steps)); the erasure updates them ([delete.md](delete.md#steps)).

## Caching and freshness

The seven GET lists are kept in memory for 60 seconds ([ADR 0016](../../adr/0016-sixty-second-freshness.md)). Django kept them, and the states, districts and schools per parent, in Redis for 10 minutes. The POST lists and the place search read the database on every call.

## Changes from Django

| Number | Change |
|---|---|
| W2-REG-13 | Every list ends its order with the id. Django's lists had no order, or a title alone. |
| W2-REG-14 | The place search drops empty terms (Django's `"a,,b"` matched every district), counts the first five, orders by district name and allows 60 searches a minute per client. |
| W2-REG-15 | A `search` that is not text answers 400 "Not a valid string.", not 500. |
| W2-REG-16 | A POST body that is not an object answers DRF's 400, not 500. |
| W2-REG-10 | Domains and end goals are checked, deduplicated and capped, and replaced in one transaction. Django checked nothing; an item over 100 characters failed after the delete had committed, which left the user with no list. |
| W2-REG-44 | The replacement holds the user's row first, as every write of a user does ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)), and refuses an account erased meanwhile ("User not found"). |
| W2-REG-26 | The Discord link needs a signed `state` bound to the caller. Django took any code, so a logged-in user could be sent a link that tied someone else's Discord account to theirs. |
| W2-REG-27 | In part: the queued task's `argsrepr` hides the Discord token from Celery's logs. The token is still a task argument until the task does the exchange itself. |
| W2-REG-34 | A graduation year outside the column's range is a field error (Django: 500), and a user may send ten organisation requests an hour (Django: no limit). |
| W2-REG-35 | A user may try ten Discord codes an hour (each is a call to Discord), and a queue that cannot take the task answers 503 (Django: 500). |
| W4-CAT-7 | An `invite_type` other than `Karma` or `Mucoin` is 400; Django answered "Invited successfully" and sent nothing. A missing `mucoin` task is 400 before any write. |
| W4-CAT-10 | Fixed (details in the confidential notes). |
| W4-CAT-11 | Fixed (details in the confidential notes). |
| W2-REG-17 | `user-country/`, `user-state/` and `user-zone/` always answer a list (empty when nothing matches). Django answered `{}` for an unknown or empty parent and a list otherwise. |
| W2-REG-28 | Fixed (details in the confidential notes). |

## Tests

`crates/server/tests/api/accounts/` (`lists.rs`, `lookups.rs`, `onboarding.rs`, `discord.rs`, `delete.rs`, `referral.rs`, and `register/` for signup); unit and doc tests in `crates/accounts/src/` and, for the signed state, `crates/platform/src/signed.rs`.
