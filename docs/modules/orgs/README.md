# Organisations (`crates/orgs`)

The organisations module will own organisations, their departments and affiliations. Wave 3 starts with affiliations, the university or board a college belongs to. Django serves them on two route sets with one table: `api/dashboard/affiliation/` (`AffiliationCRUDAPI`) and the organisation module's affiliation routes (`AffiliationGetPostUpdateDeleteAPI`, `AffiliationListAPI`). Rust serves both with one implementation; only the answers' texts and shapes differ.

| Part | Routes | Access | Status |
|---|---|---|---|
| Admin list | `dashboard/affiliation/` (GET) | Admins (`organisation.manage`) | served |
| Create | `dashboard/affiliation/` (POST) | Admins (`organisation.manage`) | served |
| Edit, delete | `dashboard/affiliation/{affiliation_id}/` (PUT, DELETE) | Admins (`organisation.manage`) | served |
| Options | `dashboard/organisation/institutes/org/affiliation/show/`, `create/` (GET) | Admins (`organisation.manage`) | served |
| Create | `dashboard/organisation/institutes/org/affiliation/show/`, `create/` (POST) | Admins (`organisation.manage`) | served |
| Edit, delete | `dashboard/organisation/institutes/org/affiliation/edit/{id}/`, `delete/{id}/` (PUT, DELETE) | Admins (`organisation.manage`) | served |
| Names | `dashboard/organisation/affiliation/list/` (GET) | Admins (`organisation.manage`) | served |

## Stays on Django

Every other organisation route (organisations, departments, merges, memberships) until the next pieces of wave 3.

## Behaviour

- **The admin list** is paged and searched on the title; `sortBy` takes `title` (ties by id); without it the list is in id order. Rows are `id`, `title`, `organization_count`, `created_by`, `updated_by` (full names), `updated_at`, `created_at`. All counts of a page are read in one query.
- **The options lists** (`show/`, `create/`) are `{value, label}` rows, paged and searched on id and title, in id order.
- **The names list** is every affiliation's `{id, title}`, by title, then id, not paged.
- **A create** takes `title`, trimmed, 1 to 75 characters. A title another affiliation holds, compared through the column's collation (case and accents folded), is refused with the field error "Affiliation already exist". Errors are `general: [{field: [message]}]`. The dashboard set answers "{title} Affiliation created successfully" with `{"title": title}`, the organisation set "{title} added successfully" with `{}`.
- **An edit** first finds the row ("Invalid affiliation id" on the dashboard set, "Invalid affiliation" on the organisation set), then reads the body, checked as a create's but against the other affiliations only, so an unchanged title saves. Errors are merged into `message`. It answers "{title} Edited Successfully". `edit/{id}/` and `delete/{id}/` both take PUT and DELETE, as Django's.
- **A delete** of an unknown id is "Invalid affiliation id". It is refused while an organisation uses the affiliation ("This affiliation is in use (organisations: 2) and cannot be deleted.", [ADR 0023](../../adr/0023-location-delete-refused-while-in-use.md)), and otherwise answers "{title} Deleted Successfully".
- **Writes** lock the affiliation rows (every row for a create or edit, so two creates of one title cannot both pass) and write a `system_action_log` row with the old and new title in the same transaction: on a create, on an edit that changes the title, and on a delete.
- Any other method on these paths answers 405 in the envelope.

## Data

Reads `org_affiliation`, `organization` (counts, the in-use check) and `user` (names); writes `org_affiliation` and `system_action_log`.

## Differences from Django

| Number | Change |
|---|---|
| W3-ROL-1, W3-ORG-1 | Method and path pairs Django routed to handlers that always failed (500) answer 405. |
| W3-ROL-3, W3-ORG-8 | A delete is refused while organisations use the affiliation. Django deleted every organisation under it, with their members' data. |
| W3-ROL-16 | The dashboard list is for Admins only. Django's was open to every logged-in user. |
| W3-ROL-17 | Titles are trimmed, 1 to 75 characters and unique (folded) on both sets; messages name the saved title. |
| W3-ORG-14 | An edit that keeps its own title saves. Django's organisation set refused it as taken. |
| W3-ORG-17 | The names list is ordered by title, then id. Django's had no order. |
| W3-ROL-23, W3-ORG-26 | Sensitive: see the confidential list. |
| Choice | The options lists keep id order and ignore `sortBy` (Django's were unordered); a duplicate on the dashboard set gets the organisation set's field error. |

## Tests

`crates/server/tests/api/orgs/affiliation.rs`; hand mutants in `mutants/w3_affiliation.py`.
