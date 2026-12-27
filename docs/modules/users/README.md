# Users (`crates/users`)

The users module owns the routes under `dashboard/user/`: the caller's own account data, the user directory, admin user management, and the verification of role and organisation links. The password-reset trio of the same prefix lives in `identity` and is described here too.

| Part | Routes (`dashboard/user/…`) | Access | Status |
|---|---|---|---|
| Account | `info/` (GET) | login | served |
| Work preferences | `preferences/` (GET, PATCH) | login | served |
| Organisation | `organization/`, `organization/list/` (GET, POST) | login | served |
| Profile picture | `profile/update/` (POST, PATCH) | login | served |
| Directory | `search/` (GET) | anyone | served |
| Admin user management | `""` and `csv/` (GET), `{user_id}/` (GET, PATCH, DELETE) | `user.view` (list, detail), `user.export` (`csv/`), `user.edit` (PATCH), `user.delete` (DELETE) | served |
| Role verification | `verification/` and `verification/csv/` (GET), `verification/{link_id}/` (PATCH, DELETE) | `role.verify` | served |
| Organisation verification | `unverified-org-links/` (GET), `unverified-org-links/{link_id}/` (PATCH) | `org_link.verify` | served |
| Password reset (`identity`) | `forgot-password/`, `reset-password/verify-token/{token}/`, `reset-password/{token}/` (POST) | anyone | served |

The `user` actions (bundle `user.manage`) and `role.verify` are verified Admins. `org_link.verify` is verified Admins and Campus Leads; a holder of `org_link.verify_any` (Admins) acts on every college, anyone else on their own only. Django routed five more method and path pairs that always failed (500): `GET verification/{link_id}/`, `PATCH` and `DELETE verification/`, `GET unverified-org-links/{link_id}/` and `PATCH unverified-org-links/`. Rust answers them 405 (W2-USR-1).

## Behaviour

- **`info/`** is the caller's account as the dashboard and the app read it at start-up. `roles` lists every role link, pending ones too, so the clients can show a pending request. `dynamic_type` and `company` come from verified links only.
- **`preferences/`** reads and sets `interested_in_work` and `interested_in_gig_work`. PATCH takes only JSON booleans and ignores anything else, as Django did, and writes only the changed columns of the locked row.
- **`organization/`** (and its alias `organization/list/`) GET shows the caller's newest college membership. POST keeps Django's rules (owner ruling Q2): the membership is verified at once; a college replaces the newest college membership and removes older ones; a college, or `is_student`, adds a verified Student role. The caller's row is locked first, and a non-college organisation the caller already belongs to is rewritten, not added again.
- **`profile/update/`** POST stores the multipart file `profile` as the caller's picture. The user comes from the token; a body `user_id` is ignored. Only PNG, JPEG, GIF or WebP images up to 5 MB are taken, and the new file replaces the old one by a rename, under the account's row lock: an erasure running at the same time is never undone. PATCH asks the Discord bot to sync the avatar, as Django did.
- **`search/`** is the directory behind every person picker. It stays public (owner ruling Q4). Filters `role` (a verified link of that title, not taken back or expired in the access editor: ACC-6), `ig_id` and `org_id` list a user once however many links match. The order is karma, highest first, then the id. Anonymous callers get 60 searches a minute per client.
- **The user list** (`""`) shows active accounts with their karma and level. It filters by `minKarma` (an integer, else 400 "Invalid minKarma. It must be an integer."), `level` (the level's name), `skillIds`, `interestGroupIds` and `achievementIds` (repeated or comma-separated), searches μID, name, email, mobile and level, and sorts by name, karma, level or creation, then the id. **`csv/`** sends every active account in the same columns, gzip-compressed, read page by page.
- **`{user_id}/` GET** shows one active account: identity fields, role, organisation and interest-group ids, and each organisation's details. Ids come by link id, the order Django read them on today's schema (W2-USR-32).
- **`{user_id}/` PATCH** checks every field in Django's order and answers all errors together. `roles`, `organizations`, `interest_groups`, `department` and `district` must name existing rows; `roles` and `organizations` name at most 100 each ("Ensure this field has no more than 100 elements.", checked before any lookup), `interest_groups` the user's group limit. Email, mobile and Discord id must be free across every account. `graduation_year` has at most 10 characters. `department` may be null. One transaction holds the user row locked and writes the links as a diff: a link that stays keeps its row, so a pending request stays pending. The diff is two set lookups, and the new role, organisation and group links are each written in one statement. Department and graduation year go on College and School links only. An Admin cannot change their own roles or their own email here (403); their email changes only with a code sent to the new address ([email_verification/](../email_verification/README.md)). A change of email, mobile, Discord id or roles writes a `USER_UPDATE` audit row with the old and new values. A move to another inbox clears the address's proof (`email_verified_at`, `email_verified_via`) and deletes the user's reset links and login OTPs in the same transaction ([email_verification/](../email_verification/README.md#behaviour)); the same address in other letters keeps it. After the commit the user's cached roles are dropped, the interest-group lists are refreshed when memberships changed, and the Discord bot is told; after a move the codes still waiting go and a proven old inbox gets a notice.
- **`{user_id}/` DELETE** erases the account as [ADR 0012](../../adr/0012-account-deletion-is-soft-delete.md) describes; it never deletes the row. The account is suspended and marked deleted, its profile turns private, its Discord id is freed, its cover on R2 turns private, and its push devices, reset links and login OTPs are removed. A `USER_DELETE` audit row names the acting Admin. After the commit this process refuses the account's tokens at once, the cached roles are dropped, codes still waiting go, and the profile and cover pictures are moved out of public reach. The account's owner erases it with `DELETE dashboard/profile/` ([accounts/delete.md](../accounts/delete.md)), which shares these steps. No one erases their own account here, and the system account (`SYSTEM_ADMIN_ID`) is never erased (403 for both).
- **`verification/`** lists pending role links, newest first, with the user's organisations, interest groups and a profile for Mentor, Company and Enabler requests. It filters by `role`, searches and sorts as Django did. **`verification/csv/`** exports the same rows without a company's registration number, tax id and verification document.
- **`verification/{link_id}/` PATCH** verifies a link or takes the verification away; **DELETE** removes the link. No one acts on their own links. Mentor, Company, Intern and Intern Lead links are refused here: their own flows check what this page cannot. Each change writes an audit row (`ROLE_LINK_VERIFY`, `ROLE_LINK_DELETE`) in one transaction that holds the user row; a link of an account suspended or erased meanwhile is not found. Afterwards the role cache is cleared and the Discord bot is told, on removal too. The "Role request" mail goes only when a link becomes verified, after the commit. Removing an Intern or Intern Lead link changes the team membership as Django did, and only when the user no longer holds that role through another link.
- **`unverified-org-links/`** lists pending organisation links. Admins see every one; a Campus Lead sees those of their own verified college (the newest verified College membership, so a pending move never widens their reach). **PATCH** sets `verified` (a JSON boolean). A Campus Lead only verifies pending links of their college; only an Admin takes a verification away. The write locks the user's row before the link, as every other write of a user's links does, and a link of a suspended or erased account is not found. Each change writes an `ORG_LINK_VERIFY` audit row.
- **Exports.** Both CSV files are streamed page by page. Each download first writes a `USER_EXPORT` audit row with the exporter, the route, the filter and the number of rows.
- **Password reset.** `forgot-password/` answers the same text whatever happened. It sends at most three reset mails an hour to one account (Django's own counter) and takes 10 requests a minute from one client. The mail is queued on Celery after the commit. `verify-token/` shows the token's μID and deletes an expired token. `reset-password/{token}/` requires a password of at least 8 characters that is not only whitespace ([ADR 0014](../../adr/0014-passwords-are-not-trimmed.md)). In one transaction it locks the user row and then the token (the order an email change takes them); a link of an account erased since it was mailed is invalid. It writes only the password column, deletes every reset token of the user and records an unproven address as proven by `password_reset`: the link reached the current inbox, since an email change revokes the links mailed before it.
- **Queues hide closed accounts.** The verification and organisation-verification queues leave out links of suspended or deleted accounts. Both read the pending links first and then their users; the organisation queue's count reads the organisation only for a search. The user list's count joins only what its filters read: the wallet for `minKarma`, the level for `level` or a search, neither otherwise (Django's `count()` also leaves out the `select_related` joins).

## Changes from Django

| Number | Change |
|---|---|
| W2-USR-1 | The five method and path pairs that always failed answer 405, not 500. |
| W2-USR-2 | An unknown user or link answers 400 "… not found" (or Django's "User Not Available"), not 500. |
| W2-USR-3 | `admin` in an edit body is ignored; the actor comes from the token. Form and multipart edits no longer fail. |
| W2-USR-4 | `id` is not writable in an edit or a verification. |
| W2-USR-5 | Edit lists, department and district must name existing rows; `graduation_year` has at most 10 characters (400, not 500). |
| W2-USR-6 | An edit writes the difference only, so pending requests are not verified as a side effect. |
| W2-USR-7 | Department and graduation year go on College and School links only. |
| W2-USR-8 | The verification mail goes only when a link becomes verified, and after the commit. |
| W2-USR-9 | Removing a role link tells the Discord bot. |
| W2-USR-10 | Mentor, Company, Intern and Intern Lead links are not verified from this page. |
| W2-USR-11 | Sensitive: see the confidential list (owner ruling Q3). |
| W2-USR-12 | Writes change only their own columns of a locked row; no stale full-row saves. |
| W2-USR-13 | Organisation posts lock the caller and do not duplicate a membership. |
| W2-USR-14 | A reset needs a real password ([ADR 0014](../../adr/0014-passwords-are-not-trimmed.md)). |
| W2-USR-15 | The verification queue reads each part in one query per page; the export is streamed. |
| W2-USR-16 | `info/` derives capabilities and the company from verified links only. Django PR #3538 makes the same fix for the dynamic types in `dash_user_serializer`. |
| W2-USR-17 | Search orders by karma, then the id. |
| W2-USR-18 | A new picture replaces the old one by a rename, with a size cap and a short list of image formats. |
| W2-USR-20 | Organisation verification is audited, and a Campus Lead cannot take a verification away. |
| W2-USR-21 to -27 | Sensitive: see the confidential list (owner rulings Q1, Q2 and Q4 for -21 and -23). |
| W2-USR-28 | The verification queues leave out links of suspended or deleted accounts. |
| W2-USR-29 | An edit accepts a null `department`: the dashboard sends one for a user without a department, and Django refused the whole edit. |
| W2-USR-30 | Removing an intern role link changes the team membership only when the user no longer holds the role through another link. |
| W2-USR-31 | Verifying, un-verifying and removing a role link each write an audit row (`ROLE_LINK_VERIFY`, `ROLE_LINK_DELETE`) in the same transaction. Django recorded none. |
| W2-USR-32 | Interest groups come by link id in every user answer. Django gave no order: MySQL read them by link id on today's schema, and by group id in the search and the verification queue once alter 1.99's unique key exists. |
| W2-USR-33 | Sensitive: see the confidential list. |
| W2-USR-34 | An Admin changes their own email from their profile, with a code sent to the new address; the admin edit refuses it (403). |
| W2-USR-35 | A write that finds its account suspended or erased once it holds the user's row is refused: role and organisation verification, password reset, and the profile, achievement and group-join writes. |
| W2-USR-36 | A picture is stored under the account's row lock, so an erasure is never undone by an upload. |
| W2-USR-37 | A user with pending Mentor and Company requests sees each row's own profile (a Rust fix: one shared map showed the company's on both). |
| W2-USR-38 | The admin edit takes at most 100 roles and 100 organisations, diffs links by set lookups, and writes each kind of new link in one statement; a college move removes the older college links in one statement. Django had no cap and wrote one row at a time. |
| W2-REG-22 | Sensitive: see the confidential list (owner ruling Q1). |

## Open items

- `user.gender` is `varchar(10)` on the dev clone, so "Prefer not to say" fails there. db-scripts alter-1.80 widens it to 20; dev never ran it.
- `user.mobile` has no unique index in the database. Rust checks it in the write, as Django did.
- Erasure leaves the anonymising purge job (ADR 0012's 30-day grace period) and revoking the user's authserver sessions to a later wave.
- PATCH `profile/update/` asks the bot to sync the avatar, but the bot's follow-up upload is refused since Django's H10 fix (W2-USR-19). No live caller uses it.
- The audit action types `USER_UPDATE`, `USER_DELETE`, `USER_EXPORT`, `ROLE_LINK_VERIFY`, `ROLE_LINK_DELETE` and `ORG_LINK_VERIFY` need db-scripts alter 2.00 before deploy.
