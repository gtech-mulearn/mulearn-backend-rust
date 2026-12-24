# Organisations (`crates/orgs`)

The organisations module owns organisations (colleges, companies, communities and schools), their departments and affiliations, and the requests for an organisation the signup lists lack. Django serves them under `api/dashboard/organisation/` (`organisation_views.py`) and `api/dashboard/affiliation/` (`AffiliationCRUDAPI`). Affiliations come on two route sets with one table; Rust serves both with one implementation, and only the answers' texts and shapes differ.

| Part | Routes (under `dashboard/organisation/` unless named) | Access | Status |
|---|---|---|---|
| Public lists | `institutes/{org_type}/`, `institutes/{org_type}/{district_id}/` (GET) | anyone, 600 a minute per client | served |
| CSV | `institutes/{org_type}/csv/` (GET) | Admins (`organisation.manage`) | served |
| One organisation | `institutes/info/{org_code}/`, `institutes/prefill/{org_code}/` (GET) | Admins (`organisation.manage`) | served |
| Create, edit | `institutes/create/` (POST), `institutes/edit/{org_code}/` (PUT) | Admins (`organisation.manage`) | served |
| Delete | `institutes/delete/{org_code}/` (DELETE) | Admins (`organisation.manage`) | served |
| Departments | `departments/` (GET), `departments/create/` (POST), `departments/edit/{department_id}/` (PUT), `departments/delete/{department_id}/` (DELETE) | Admins (`organisation.manage`) | served |
| Requests | `verify/list/` (GET), `verify/{uorg_id}/` (POST) | Admins (`organisation.manage`) | served |
| Affiliation admin list, create | `dashboard/affiliation/` (GET, POST) | Admins (`organisation.manage`) | served |
| Affiliation edit, delete | `dashboard/affiliation/{affiliation_id}/` (PUT, DELETE) | Admins (`organisation.manage`) | served |
| Affiliation options, create | `institutes/org/affiliation/show/`, `create/` (GET, POST) | Admins (`organisation.manage`) | served |
| Affiliation edit, delete | `institutes/org/affiliation/edit/{id}/`, `delete/{id}/` (PUT, DELETE) | Admins (`organisation.manage`) | served |
| Affiliation names | `affiliation/list/` (GET) | Admins (`organisation.manage`) | served |

## Stays on Django

Merges (`merge_organizations/{organisation_id}/`), `transfer/`, `import/` and `base-template/`, the organisation karma routes (`karma-type/create/`, `karma-log/create/`) and the partner institution routes in `api/protected/`. So do the methods Django serves on the second path of a pair that no client calls (`DELETE institutes/edit/{code}/`, `PUT institutes/delete/{code}/`, `POST departments/`, `GET departments/create/`, `DELETE departments/edit/{id}/`, `PUT departments/delete/{id}/`): Rust answers them 404, so the proxy can keep them on Django.

## Behaviour

- **The public lists** are paged and filtered by the path's type, compared in SQL as the collation compares (`college` finds College), by the district in the path and by `zone_id`, `state_id`, `country_id` and `affiliation_id` (an empty value filters nothing). The search matches title, code and the affiliation, district, zone, state and country names. `sortBy` takes `title`, `code`, `affiliation`, `district`, `zone`, `state`, `country`, `karma` and `user_count`, then id; without it the order is karma, highest first, then id. Rows are `id`, `title`, `code`, `affiliation`, `district`, `zone`, `state`, `country`, `user_count`, `total_karma` (the cached columns). An organisation without a district is listed with empty place fields. The count reads the joins only when a place filter or the search needs them.
- **The CSV** has the list's columns, every organisation of the type in id order, streamed and gzip-encoded as `<Type> data.csv`. The type must be one of the four ("Invalid organization type").
- **`info/`** answers a list of at most one row (ids as `*_uuid`, names, `karma`, `user_count`); an unknown code is `[]`. **`prefill/`** answers the object with ids as `*_id`; an unknown code is "Invalid organization code". Codes compare folded.
- **A create** takes `title` (1 to 100), `code` (1 to 12, unique, folded), `org_type` (one of the four, stored canonically), `affiliation` (an affiliation id; a College needs one, "Invalid organization affiliation" on `org_type`; other types store none) and `district` (a district id, "Invalid district"). Errors are `general: [{field: [message]}]` in that field order. It answers "Organisation added successfully".
- **An edit** finds the organisation by code ("Invalid organization code"), then reads the same full body against the other organisations' codes. Errors are spread into `message`. It answers "Organization edited successfully".
- **The `college` row**: after every create and edit a College has its row (level 0 when new) and no other type has one.
- **A delete** of an unknown code is "Org with code '<code>', does not exist". It is refused while anything uses the organisation, naming the uses ("This organisation is in use (members: 3, learning circles: 1) and cannot be deleted.", [ADR 0023](../../adr/0023-location-delete-refused-while-in-use.md)): memberships, organisation requests, learning circles, tasks, karma logs, hackathons, IG chapters, social links, showcases, Discord links, channels and tasks, enabler notes, events (by scope and by organiser), opportunities, mentors, mentor applications, problem statements, launchpad links, companies and collaboration invites. Its `college` row goes with it. It answers "Organization deleted successfully".
- **Discord** hears, after the commit, of a created, renamed or removed community (`community<|=|>create|edit|delete<|=|>titles`), one message per write.
- **Departments**: the list is paged `{id, title}`, searched and sorted by title, in id order by default. A create or edit takes `title` (1 to 100); errors are in `response`. They answer "<title> created successfully", "<new title> updated successfully" and "<title> deleted successfully". An unknown id is "Invalid department id". A delete is refused while a membership or an organisation request names the department.
- **The request list** shows the undecided requests (`verified` null) of active accounts, filtered by `org_type` (folded) and searched on the title, the requester's name and the department. `sortBy` takes `title`, `created_by`, `department` and `created_at`; without it: newest first, then id. Rows are `id`, `title`, `org_type`, `graduation_year`, `department` (title), `created_by` (full name), `created_by_muid`, `created_by_email`, `created_at`.
- **A decision** takes `verified` (required; a form that leaves it out sends `false`) and `org_id` (an organisation id, needed to approve: "Select the organization to map this request to."). Errors are `general: [{field: [message]}]`. An unknown request, or one whose requester is suspended, is "Organization does not exist"; an approved one is "Organization already verified" (a rejected one can still be approved). Approving onto an organisation of another type is "The selected organization is not a <Type>."; onto one the requester already belongs to, "Unable to assign organization to user". A College approval replaces the requester's newest College membership, removes older ones and grants the Student role, as `POST organization/` does; any other type adds a verified membership with the request's department and year. The membership is the Admin's (`created_by`). It answers "Organization verified successfully".
- **Writes** lock their row (an organisation by code, a department, the requester and then the request), and write a `system_action_log` row in the same transaction (an edit that changes nothing writes none). After an organisation or department write, the signup form's cached lists (`accounts::lists`) are read again.
- **Affiliations**: the admin list is paged and searched on the title, `sortBy=title` (ties by id), id order by default, rows `id`, `title`, `organization_count`, `created_by`, `updated_by`, `updated_at`, `created_at`. The options lists (`show/`, `create/`) are `{value, label}` rows searched on id and title, in id order; the names list is every `{id, title}` by title, then id. A create takes `title`, trimmed, 1 to 75 characters, unique (folded) ("Affiliation already exist"); the dashboard set answers "{title} Affiliation created successfully" with `{"title": title}`, the organisation set "{title} added successfully". An edit finds the row first ("Invalid affiliation id" or "Invalid affiliation"), keeps its own title, spreads errors into `message` and answers "{title} Edited Successfully". A delete is refused while an organisation uses the affiliation and answers "{title} Deleted Successfully".
- Any other method on these paths answers 405 in the envelope.

## Data

Reads `organization`, `org_affiliation`, `district`, `zone`, `state`, `country`, `department`, `unverified_organization`, `user`, `role`, `user_role_link` and, for the in-use checks, every table in `institute::remove::USES` and `department::USES`. Writes `organization`, `college`, `org_affiliation`, `department`, `unverified_organization`, `user_organization_link`, `user_role_link` (Student) and `system_action_log`.

## Differences from Django

| Number | Change |
|---|---|
| W3-ROL-1, W3-ORG-1 | Method and path pairs Django routed to handlers that always failed (500) answer 405. |
| W3-ROL-3, W3-ORG-8 | Deletes of affiliations, organisations and departments are refused while anything uses them. Django deleted what used them (organisations, circles, tasks, karma logs, memberships), and answered 500 while a request named them. |
| W3-ORG-9 | Only the four types are taken, compared folded and stored canonically; the `college` row, the affiliation and the Discord messages follow that type. Django took any text and compared it with exact case. `POST organization/` and approvals compare the type folded too. |
| W3-ORG-12 | A department body's `id` is ignored and its title is 1 to 100 characters. Django took the id (blank too) and answered 500 for a long title. |
| W3-ORG-13 | An unknown department id is "Invalid department id". Django answered 500. |
| W3-ORG-15 | `prefill/` names the affiliation and refuses an unknown code. Django's `affiliation_name` was always null and an unknown code answered blank fields. |
| W3-ORG-16 | Approving a request locks it, applies the College rule and the Student role, and refuses another type. Django could make two links at once, a second College, no Student role, and map a College request onto a Company. |
| W3-ORG-17 | The lists break ties by id. Django's rows moved between pages. |
| W3-ORG-19 | One Discord message per edit. Django sent `edit` then `delete` for a renamed community that changed type. |
| W3-ORG-21 | The CSV is named after the canonical type and refuses other types. Django put the path text in the header. |
| W3-ORG-27 | Every public list and CSV row carries every key and column, `null` or empty when the organisation has no affiliation or place. Django left the key out (DRF skips a field read through a missing relation), and its CSV header followed its first row, so a column could vanish. |
| W3-ORG-28 | The request list shows and counts the requests of active accounts. Django listed suspended accounts' requests and counted requests whose account was gone, so its pages ran short of the count. |
| W3-ROL-16 | The affiliation admin list is for Admins only. Django's was open to every logged-in user. |
| W3-ROL-17 | Affiliation titles are trimmed, 1 to 75 characters and unique (folded) on both sets; messages name the saved title. |
| W3-ORG-14 | An affiliation edit that keeps its own title saves. Django's organisation set refused it as taken. |
| W3-ROL-23, W3-ORG-24, W3-ORG-26 | Sensitive: see the confidential list. |
| Choice | An organisation without a district is listed. Django counted it but never listed it. |
| Choice | A College edit without `affiliation` is refused like a create, and other types drop theirs. Django kept the old one. |
| Choice | A suspended requester's requests are not listed and cannot be decided (ADR 0012). |
| Choice | Department messages name the saved (trimmed) title. Django's create named the sent text. |
| Choice | The affiliation options lists keep id order and ignore `sortBy`; a duplicate on the dashboard set gets the organisation set's field error. |

## Tests

`crates/server/tests/api/orgs/` (`affiliation.rs`, `institutes.rs`, `institute_writes.rs`, `institute_deletes.rs`, `departments.rs`, `requests.rs`); hand mutants in `mutants/w3_affiliation.py` and `mutants/w3_orgs.py`.
