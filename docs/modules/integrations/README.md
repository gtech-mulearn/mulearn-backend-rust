# Partner integrations (`crates/integrations`)

The integrations crate ports Django's `api/integrations/`: KKEM's account links and partner reads (`kkem/`) and QSeverse's verifiable credentials (`qseverse/`). Wadhwani is retired ([ADR 0020](../../adr/0020-wadhwani-is-retired.md)): `integrations/wadhwani/…` answers the JSON 404.

## Routes

Every path is under `/api/v1/integrations/`. 11 operations. Every other method on these paths answers 405 in the envelope.

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| POST | `kkem/login/` | anyone; the login limit, per client | `KKEMIntegrationLogin` | `{accessToken, refreshToken}`, "You have been logged in successfully"; with `param`, also `{data: {verified, link_id, email, full_name, muid}}`, "Successfully connected your KKEM & μLearn accounts!" |
| POST | `kkem/authorization/` | login, own account only; 5 an hour per user | `KKEMAuthorizationAPI.post` | `{}`, "We've set up your authorization! Please check your email for further instructions." |
| GET | `kkem/user/status/{enc}/` | anyone; 30 a minute per client (shared with the next row) | `KKEMUserStatusAPI` | `{muid}` (the link's `mu_id`, or `null`) |
| GET | `kkem/user/{enc}/` | anyone; 30 a minute per client | `KKEMdetailsFetchAPI` | KKEM's jobseeker `data` |
| GET | `kkem/users/` | the partner key (`Authorization: Bearer <key>`) | `KKEMBulkKarmaAPI` | `[{mu_id, email, jsid, total_karma, interest_groups: [{name, karma}]}]` |
| GET | `kkem/users/{muid}/` | the partner key | `KKEMIndividualKarmaAPI` | one item of the list |
| GET | `kkem/hackathon-stats/` | the partner key | `HackathonStatsAPI` | Django's static three rows |
| POST | `qseverse/issue-vc/` | login | `IssueVerifiableCredentialView` | QSeverse's answer as it is |
| GET | `qseverse/connected-users/` | `achievement.manage` | `GetAllConnectedUsersView` | QSeverse's list as it is |
| GET | `qseverse/connected-users/search` (no slash) | login, own μID only | `GetConnectedUserView` | `{dids}` |
| GET | `qseverse/qs-credentials/` | `achievement.manage` | `GetQSCredentialsView` | QSeverse's templates, kept 5 minutes |

Not served (405): every method on `kkem/authorization/{token}/` and PATCH on `kkem/authorization/` (W5-KKM-8, W5-KKM-9).

### C-Q1 override: `kkem/authorization/`

Owner rule: every route that works on Django is ported, so POST `authorization/` is (discovery C-Q1 had suggested retiring it). It is served under these rules (W5-KKM-1, W5-KKM-2):

- the caller must be logged in, and `emailOrMuid` must name the caller's own account (403 "You can only connect your own μLearn account.");
- 5 requests an hour per user;
- the link row is written unverified, as Django wrote it (a second request updates the same row);
- the "KKEM integration request!" mail is queued after commit. Its `token` is a `platform::signed` token bound to the purpose `kkem-link-confirm` and the link id, valid one hour; it is never a session or login token.

The confirm route, PATCH `authorization/{token}/`, always fails on Django (W5-KKM-9) and stays unregistered, as do the two pairs that always answer 500 (W5-KKM-8).

## Behaviour

- **Links.** `param` (and `{enc}`) is KKEM's link: URL-safe base64 of a 16-byte salt and AES-256-ECB (PKCS#7) under a PBKDF2-HMAC-SHA256 key (10,000 rounds) from the DWMS row's `auth_token`. The text is a query string with `jsid` (required, all digits, at most 18), `dwms_id` and `mu_id`; a repeated or unknown key, bad padding or text that is not UTF-8 is "The given token seems to be invalid do re-check and try again!". The derivation runs in `spawn_blocking`.
- **Login.** Both `emailOrMuid` and `password` must be given, else the no-match text without a call. The password goes to the authserver (`identity::authserver::token_for_password`); a refusal is "Oops! The username or password didn't match our records…", an authserver fault "The login service is not responding right now. Please try again.". Only then, with `param`, the account is found (active, by μID or email) and linked in one transaction that locks the user: a jsid that another user holds, or that is stored for another integration, is "This KKEM account is already connected to another user"; the caller's own verified link to another jsid is "Your μLearn account is already connected to a KKEM account"; a verified link to the same jsid answers success without a new call. KKEM's `update/muLearnId` is called before commit with the body `{"mu_id", "jsid", "email_id"}`; a refusal or a fault rolls the link back. "Integration Successfully Completed!" is queued after commit.
- **Link reads.** `user/status/{enc}/` decrypts only. `user/{enc}/` posts `{"job_seeker_id": <jsid>}` (serde) to KKEM's `jobseeker-details` with μLearn's key, and answers KKEM's `data` (`{}` for `null`); KKEM's refusal is its message in `message.general`, a missing field or a fault "Could not get a valid response from KKEM.", a timeout "KKEM did not respond in time. Please try again.".
- **Partner reads.** The bearer key is compared with the DWMS row's `token` byte for byte in constant time; an empty or wrong key is "Invalid Authorization header". The list holds every verified DWMS link of an active user, ordered by user id then link id, in pages of 500 read by key set (no `IN` list of every user); the first page is read before the answer starts, the rest stream. `jsid` is the number when the stored value parses, else `null`. `total_karma` is the wallet's; each group's karma counts approved logs only, in both reads. `from_datetime` (`YYYY-MM-DDTHH:MM:SS`, the last value counts, blank means no filter) keeps users with a karma log updated at or after it; another format is 400 "Invalid datetime format".
- **QSeverse.** Every call sends `Authorization: ApiKey <QSEVERSE_API_KEY>` to `QSEVERSE_BASE_URL` joined with exactly one `/`. A missing setting, a non-2xx answer, a body that is not JSON or a network fault is 400 `{"error": "Partner service error. Please try again."}` in `response` (logged).
  - `issue-vc/` keeps Django's body (`subject_info {type, did, full_name, email, phone}`, `credential_info {name, description}`, `template_id`) and its validation errors in `response`. The caller must hold a `has_vc` achievement whose `template_id` is the one asked for (else `{"template_id": ["You do not hold an achievement that issues this credential."]}`); with several, the one named `credential_info.name` wins, else the first earned. `did` must be one of the caller's DIDs from one search call (else `{"subject_info": {"did": ["This DID is not connected to your account."]}}`). The payload sent is `{api_key, subject_info: {type, did, full_name, email}, credential_info: {name, description}, template_id, send_email: true}`, with the name and description from the achievement and the name and email from the account; client values for those and `phone` are not used.
  - `connected-users/search` needs `key` and `value` (else 400 `{"error": "Missing 'key' or 'value'"}`); anything but `key=muid` with the caller's own μID is 403 "You can only look up your own connections.". The answer drops empty DIDs.
  - `qs-credentials/` is kept 5 minutes (moka); a failure is not kept.

## Roles

- `achievement.manage` (Admins and the Achievement Management capability) for `connected-users/` and `qs-credentials/`; anyone else gets 403. See [the permission matrix](../../roles/permission-matrix.md).
- The partner reads take KKEM's key, not a user token.

## Data

- Reads `integration` (the DWMS row: `token`, `auth_token`, `base_url`, held as `Secret` and never logged), `user`, `wallet`, `user_ig_link`, `interest_group`, `karma_activity_log`, `task_list`, `achievement`, `user_achievements_log`.
- Writes `integration_authorization` (insert, or update of the caller's unverified row).
- Queues `mu_celery.task.send_email` (hidden) twice: "Integration Successfully Completed!" (`KKEM/integration_successful.html`) and "KKEM integration request!" (`KKEM/verify_integration.html`), with Django's arguments.
- Settings: `QSEVERSE_BASE_URL`, `QSEVERSE_API_KEY`.

## Differences from Django

| Bug | Change |
|---|---|
| W5-KKM-1 | `authorization/` needs a login, the caller's own account and a per-user limit (C-Q1 override above) |
| W5-KKM-2 | The request mail carries a signed token bound to the purpose and the link |
| W5-KKM-3 | A link needs an all-digit `jsid` and no repeated or unknown keys |
| W5-KKM-4 | `user/{enc}/` has a per-client limit; KKEM's body is built with serde |
| W5-KKM-5 | `kkem/login/` shares the per-client limit of `auth/user-authentication/` |
| W5-KKM-6 | The partner key is compared byte for byte in constant time; an empty key is refused |
| W5-KKM-7 | The key derivation runs off the async workers, behind the per-client limits |
| W5-KKM-8 | The two pairs that always answered 500 answer 405 |
| W5-KKM-9 | The confirm route, which always failed, answers 405 |
| W5-KKM-10 | Linking on login works |
| W5-KKM-11 | The link and KKEM's call share one transaction; the mail is queued after commit |
| W5-KKM-12 | A re-link updates `dwms_id` (`additional_field`) |
| W5-KKM-13 | A jsid another user holds is a 400, never a 500 |
| W5-KKM-14 | A bad `from_datetime` is 400 "Invalid datetime format" |
| W5-KKM-15 | Per-group karma counts approved logs only, in both reads |
| W5-KKM-16 | A non-numeric jsid is `null`; it no longer breaks the list |
| W5-KKM-17 | No confirm route, so no token to decode |
| W5-KKM-18 | Form and array bodies get the envelope's 400s, not a 500 |
| W5-KKM-19 | An empty login body is refused before any call |
| W5-KKM-20 | KKEM's answers and the link fields are checked before use |
| W5-KKM-21 | Mail is queued (`platform::celery`), never sent inside the request |
| W5-KKM-22 | The list is ordered by user id and streamed in pages |
| W5-QSV-1 | `issue-vc/` needs a login; the credential is built on the server |
| W5-QSV-2 | `connected-users/` needs `achievement.manage` (Q6) |
| W5-QSV-3 | `connected-users/search` needs a login and the caller's own μID (Q6) |
| W5-QSV-4 | `qs-credentials/` needs `achievement.manage` (Q6) |
| W5-QSV-5 | An achievement without a description issues with `""` |
| W5-QSV-6 | The base URL is joined with exactly one `/` |

Also: a missing or doubled DWMS row is a 500 (logged), never a guess.

## Tests

- `crates/integrations` unit tests, proptests and doctests: the link format against a vector built with pycryptodome (see `kkem/link_tests.rs`), refused links, KKEM's answer shapes, the mail payloads and tokens, the datetime filter, the list item, URL joining, the `issue-vc/` body checks and the DID list.
- `crates/server/tests/api/integrations/`, against a fake KKEM and a fake QSeverse on 127.0.0.1, with test values in the DWMS row: login with and without `param` (KKEM's exact body, rollback on KKEM's refusal, taken jsids, re-links), `authorization/` (own account, unknown fields, form bodies, the token, the per-user limit), the 405 pairs, the link reads and the shared limits, the partner key, both partner reads (approved karma, order, non-numeric jsids, `from_datetime`), `issue-vc/` (the payload sent, every refusal, a partner fault), the search, the two `achievement.manage` reads and the cache, and the Wadhwani 404.
