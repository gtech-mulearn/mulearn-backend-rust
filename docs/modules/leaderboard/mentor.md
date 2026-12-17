# Mentor boards (`mentor.rs`)

The mentors of one interest group, campus or company, ranked by completed mentorship sessions in that scope, then by karma. Each board takes two SQL queries (the scope lookup and the board) and is cached for 60 s.

## Routes

| Method | Path | Who may call |
|---|---|---|
| GET | `leaderboard/ig-mentor/{id}/` | public |
| GET | `leaderboard/campus-mentor/{id}/` | public |
| GET | `leaderboard/company-mentor/{id}/` | public |

`{id}` is an `interest_group.id`, an `organization.id` (a College) or a `company.id`. The whole board is returned; there is no paging, and the query string is ignored.

## Behaviour

1. Look up the cache by (scope, id). On a hit, return the stored bytes, or the stored "not found" answer (`lib.rs:168`).
2. On a miss, one request builds the entry; other requests for the same key wait for it (moka `try_get_with`).
3. Resolve the scope (`mentor.rs:96`). The scope's entity id is used for grants and sessions:

   | Route | Lookup | Entity id | Name field |
   |---|---|---|---|
   | `ig-mentor` | `interest_group` with this `id` | `interest_group.id` | `ig_name` = `interest_group.name` |
   | `campus-mentor` | `organization` with this `id` and `org_type = 'College'` | `organization.id` | `campus_name` = `organization.title` |
   | `company-mentor` | `company` with this `id` and `status = 'verified'`, with a non-empty `org_id` | `company.org_id` | `company_name` = `company.name` |

   No match gives 400 with Django's text: `Interest Group not found`, `Campus not found` or `Company not found`.
4. Select the mentors (`mentor.rs:135`). A user is on the board when all of these hold:
   - an active mentor profile: `user_mentor.is_active = 1`;
   - not suspended: `user.suspended_at` and `user.suspended_by` are both NULL;
   - an active scope grant for this entity: `mentor_scope_grant.is_active = 1`, `scope_type` = `IG_MENTOR`, `CAMPUS_MENTOR` or `COMPANY_MENTOR`, `scope_id` = the entity id;
   - that grant's `mentor_application` has `status = 'APPROVED'` and belongs to the user;
   - IG board only: an active `user_ig_link` to this interest group with `assignment_type = 'MENTOR'`.
5. For each mentor:
   - `total_karma` is the wallet karma, or 0 without a wallet;
   - `completed_sessions` counts the user's `mentorship_session_user_link` rows with `participant_role = 'MENTOR'` on sessions of this scope: `session_type` = `IG_SESSION`, `CAMPUS_SESSION` or `COMPANY_SESSION`, `entity_id` = the entity id, `status = 'COMPLETED'`.
6. Order by `completed_sessions` desc, then `total_karma` desc, then the user id asc. `rank` is the 1-based position.
7. Check each mentor's profile picture file, all in one blocking task (`MediaStore::urls`).
8. Serialize the envelope once and store the bytes for 60 s.

## Response shape

The `response` value of the envelope. The fourth key is `ig_name`, `campus_name` or `company_name`.

```json
[
  {"mentor_id": "8a41…", "mentor_name": "Mentor A",
   "profile_pic": "https://api.example/muback-media/user/profile/8a41….png",
   "ig_name": "Web Development", "total_karma": 4200, "completed_sessions": 6, "rank": 1},
  {"mentor_id": "c907…", "mentor_name": "Mentor B", "profile_pic": null,
   "ig_name": "Web Development", "total_karma": 5100, "completed_sessions": 2, "rank": 2}
]
```

A scope with no mentors gives `[]`. An unknown scope gives:

```json
{"hasError": true, "statusCode": 400, "message": {"general": ["Interest Group not found"]}, "response": {}}
```

## Roles

- **Caller:** roles play no part. The routes are public and read no token.
- **Subject:** the `role` table and `user_role_link` are not read. Holding the `Mentor` role link neither puts a person on a mentor board nor keeps them off it. What counts is the mentor programme data: an active `user_mentor` row, an active `mentor_scope_grant` of the matching `scope_type` on an `APPROVED` `mentor_application`, and, for an interest group, an active `user_ig_link` with `assignment_type = 'MENTOR'`.
- A person with grants in several scopes appears on each of those boards, with the sessions of that scope only.

The role catalogue is in [roles/](../../roles/README.md).

## Data

Read only.

| Table | Columns |
|---|---|
| `interest_group` | `id`, `name` |
| `organization` | `id`, `title`, `org_type` |
| `company` | `id`, `org_id`, `name`, `status` |
| `user_mentor` | `user_id`, `is_active` |
| `user` | `id`, `full_name`, `suspended_at`, `suspended_by` |
| `wallet` | `user_id`, `karma` |
| `mentor_scope_grant` | `application_id`, `scope_type`, `scope_id`, `is_active` |
| `mentor_application` | `id`, `user_id`, `status` |
| `user_ig_link` | `user_id`, `ig_id`, `assignment_type`, `is_active` (IG board only) |
| `mentorship_session_user_link` | `session_id`, `user_id`, `participant_role` |
| `mentorship_session` | `id`, `session_type`, `entity_id`, `status` |

Files: one existence check per mentor in `MEDIA_ROOT/user/profile/`, when the entry is built.

## Caching and freshness

- A moka cache in `LeaderboardState` (`lib.rs:79`): key (scope, id), time to live 60 s, at most 4,096 entries, per process.
- Concurrent misses for one key run one build (single flight).
- A "not found" answer is cached like a board. A scope created during that minute answers "not found" until the entry expires.
- A failed query is not cached. That request gets a 500 and the next one tries again.
- Karma, sessions and pictures can be up to 60 s old. The product owner accepted this ([ADR 0016](../../adr/0016-sixty-second-freshness.md)).

## Changes from Django

| # | Django on `dev` | Rust |
|---|---|---|
| B6 | `api/leaderboard/leaderboard_view.py:392`, `:456`, `:520`: ordered by sessions and karma only, so tied mentors could swap places between requests. The querysets at `:375`, `:443` and `:507` start from `UserMentor.objects` with no suspension filter. | Ordering made deterministic: ties end on the user id. Suspended mentors are left out. |

Django had no cache for these boards. Each request ran the query and checked one picture file per mentor (`api/leaderboard/serializers.py:118`, `:138`, `:158`). Rust builds each board at most once a minute per process.

Unchanged: the lookups and their "not found" texts, the grant, application and IG link conditions, the session count, the karma fallback of 0, field names and key order.

## Tests

- `crates/server/tests/api/leaderboard.rs::mentor_boards_rank_by_sessions_then_karma`: picks the IG and the campus with the most active grants, and a verified company with a grant, on the test database; checks key order (including `ig_name`, `campus_name`, `company_name`), the order by sessions then karma, ranks 1, 2, 3, …, that a second call returns the same bytes, the three "not found" answers, and that a cached "not found" answers the same.
- Parity (`tools/parity.py`): each seed requests the boards of the sampled active scopes and one unknown id per route. Rule `r_b6` classes a difference as INTENDED only when removing Django's suspended mentors, and renumbering, gives the Rust board. In the recorded run (`bench/results/parity.json`) every mentor request matched Django except one campus board, classed B6.
