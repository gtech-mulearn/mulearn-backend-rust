# Organisations (`crates/orgs`)

The organisations module owns organisations (colleges, companies, communities and schools), their departments and affiliations, the requests for an organisation the signup lists lack, merges and transfers, the spreadsheet import and the partner institution lists. Django serves them under `api/dashboard/organisation/` (`organisation_views.py`), `api/dashboard/affiliation/` (`AffiliationCRUDAPI`) and `api/protected/organisation/`. Nothing of them stays on Django. Affiliations come on two route sets with one table; Rust serves both with one implementation, and only the answers' texts and shapes differ.

| Part | Routes (under `dashboard/organisation/` unless named) | Access | Status |
|---|---|---|---|
| Public lists | `institutes/{org_type}/`, `institutes/{org_type}/{district_id}/` (GET) | anyone, 600 a minute per client | served |
| CSV | `institutes/{org_type}/csv/` (GET) | Admins (`organisation.manage`) | served |
| One organisation | `institutes/info/{org_code}/`, `institutes/prefill/{org_code}/` (GET) | Admins (`organisation.manage`) | served |
| Create, edit | `institutes/create/` (POST), `institutes/edit/{org_code}/` (PUT) | Admins (`organisation.manage`) | served |
| Delete | `institutes/delete/{org_code}/` (DELETE) | Admins (`organisation.manage`) | served |
| Edit and delete aliases | `institutes/edit/{org_code}/` (DELETE), `institutes/delete/{org_code}/` (PUT) | Admins (`organisation.manage`) | served, as their twins |
| Departments | `departments/` (GET), `departments/create/` (POST), `departments/edit/{department_id}/` (PUT), `departments/delete/{department_id}/` (DELETE) | Admins (`organisation.manage`) | served |
| Department aliases | `departments/` (POST), `departments/create/` (GET), `departments/edit/{id}/` (DELETE), `departments/delete/{id}/` (PUT) | Admins (`organisation.manage`) | served, as their twins |
| Merge | `merge_organizations/{organisation_id}/` (GET preview, PATCH) | Admins (`organisation.manage`) | served |
| Transfer | `transfer/` (POST) | Admins, holders of the Manage Organization capability | served |
| Import | `import/` (POST, multipart `organisation_list`) | Admins (`organisation.manage`) | served |
| Import template | `base-template/` (GET) | Admins (`organisation.manage`) | served |
| Partner list | `protected/organisation/institutes/{organisation_type}/{district_name}/` (GET) | the `protectionKey` header, `ORG_PARTNER_API_KEY` | served |
| Public district list | `protected/organisation/get-institutes/{district_name}/` (GET) | anyone, 600 a minute per client | served |
| Karma | `karma-type/create/`, `karma-log/create/` | | 405: Django always failed on them (W3-ORG-2) |
| Requests | `verify/list/` (GET), `verify/{uorg_id}/` (POST) | Admins (`organisation.manage`) | served |
| Affiliation admin list, create | `dashboard/affiliation/` (GET, POST) | Admins (`organisation.manage`) | served |
| Affiliation edit, delete | `dashboard/affiliation/{affiliation_id}/` (PUT, DELETE) | Admins (`organisation.manage`) | served |
| Affiliation options, create | `institutes/org/affiliation/show/`, `create/` (GET, POST) | Admins (`organisation.manage`) | served |
| Affiliation edit, delete | `institutes/org/affiliation/edit/{id}/`, `delete/{id}/` (PUT, DELETE) | Admins (`organisation.manage`) | served |
| Affiliation names | `affiliation/list/` (GET) | Admins (`organisation.manage`) | served |

## Not served

The organisation karma routes (`karma-type/create/`, `karma-log/create/`) answer 405 for every method: Django wrote a row and then always answered 500 (W3-ORG-2), and no client calls them. So does every other method and path pair Django always failed on (W3-ORG-1).

## Behaviour

- **The public lists** are paged and filtered by the path's type, compared in SQL as the collation compares (`college` finds College), by the district in the path and by `zone_id`, `state_id`, `country_id` and `affiliation_id` (an empty value filters nothing). The search matches title, code and the affiliation, district, zone, state and country names. `sortBy` takes `title`, `code`, `affiliation`, `district`, `zone`, `state`, `country`, `karma` and `user_count`, then id; without it the order is karma, highest first, then id. Rows are `id`, `title`, `code`, `affiliation`, `district`, `zone`, `state`, `country`, `user_count`, `total_karma` (the cached columns). An organisation without a district is listed with empty place fields. The count reads the joins only when a place filter or the search needs them.
- **The CSV** has the list's columns, every organisation of the type in id order, streamed and gzip-encoded as `<Type> data.csv`. The type must be one of the four ("Invalid organization type").
- **`info/`** answers a list of at most one row (ids as `*_uuid`, names, `karma`, `user_count`); an unknown code is `[]`. **`prefill/`** answers the object with ids as `*_id`; an unknown code is "Invalid organization code". Codes compare folded.
- **A create** takes `title` (1 to 100), `code` (1 to 12, unique, folded), `org_type` (one of the four, stored canonically), `affiliation` (an affiliation id; a College needs one, "Invalid organization affiliation" on `org_type`; other types store none) and `district` (a district id, "Invalid district"). Errors are `general: [{field: [message]}]` in that field order. It answers "Organisation added successfully".
- **An edit** finds the organisation by code ("Invalid organization code"), then reads the same full body against the other organisations' codes. Errors are spread into `message`. It answers "Organization edited successfully".
- **The `college` row**: after every create and edit a College has its row (level 0 when new) and no other type has one.
- **A delete** of an unknown code is "Org with code '<code>', does not exist". It is refused while anything uses the organisation, naming the uses ("This organisation is in use (members: 3, learning circles: 1) and cannot be deleted.", [ADR 0023](../../adr/0023-location-delete-refused-while-in-use.md)): memberships, organisation requests, learning circles, tasks, karma logs, hackathons, IG chapters, social links, showcases, Discord links, channels and tasks, enabler notes, events (by scope and by organiser), opportunities, mentors, mentor applications, problem statements, launchpad links, companies and collaboration invites. Its `college` row goes with it. It answers "Organization deleted successfully".
- **Discord** hears, after the commit, of a created, renamed or removed community (`community<|=|>create|edit|delete<|=|>titles`), one message per write, and of each community a merge or transfer removes and each one an import creates. Creates queue their messages with `Webhooks::queue_all`, so an import of thousands of communities loses none ([webhooks](../platform/webhooks.md)).
- **The merge preview** (`GET merge_organizations/{id}/?source_org=<code>`) names the source by code in the query string. It lists, per relation, the source's rows the merge moves (`update`) and deletes (`delete`): `{update_summary: [{model, field_name, count, action, instance_ids}], source_org}`, with exact counts, at most 100 ids per line in id order, and only lines that have rows. Relations come in `merge::relations::RELATIONS` order.
- **A merge** (`PATCH`, body `source_org`) and **a transfer** (`POST transfer/`, `from_id` and `to_id` codes, the first merged into the second) run the same code in one transaction: both organisations are locked in id order, every column naming an organisation (`RELATIONS`, checked against the schema by a test) moves to the destination, and the source is deleted. The destination keeps its own one-of-a-kind rows (`college`, Discord link, showcase): the source's move only when the destination has none. A source's IG chapter or social link whose group or platform the destination already has is deleted. A user in both keeps one membership, verified if either was. Both must be of one type, compared folded (W4-ORG-8); the merge and the transfer check the locked rows. A destination that is a College keeps or gains one `college` row; any other type keeps none, so a stray `college` row of the source is deleted. An audit row (`ORG_MERGE`, `ORG_TRANSFER`) about the source records the destination and the counts moved and deleted.
- **Merge refusals**: an unknown destination is "An organization with the given id doesn't exist"; `source_org` errors are `general: [{"source_org": [message]}]`: "This field is required.", "This field may not be null.", "An organization with the given code doesn't exist", "You can't merge an organization into itself.". It answers "Organizations merged successfully into <destination title>.".
- **Transfer answers** are Django's, in `response`: `["From Organisations not present"]`, `["To Organisations not present"]` (400) and `["Organisations transferred successfully"]`; one organisation named twice is `["You can't merge an organization into itself."]`. A stranger is "You do not have permission to access this resource.".
- **The import** takes an `.xlsx` of at most 5 MiB that unpacks to at most 50 MiB, read from its first sheet, at most 200,000 cells and 5,000 rows with data. Row 1 must hold `title`, `code`, `org_type`, `affiliation` and `district` ("<header> does not exist in the file."); no file is "File not found.", a sheet with no cell "Empty csv file.". Each row is checked as a create checks it, in two steps with Django's messages: title, then code ("Missing title.", "Invalid title: <field error>", "Duplicate title in excel: <title>", "Duplicate title in database: <title>", and the same for `code`), compared folded; then affiliation, district and type ("Invalid affiliation: <name>", "Invalid district: <name>", "Invalid org_type: <type>", "Ambiguous affiliation/district: <name>" for a name two stored rows share, and "Invalid organization affiliation" for a College without one). Every valid row is created in one transaction by the create's code: canonical type, a College's `college` row, an `ORG_IMPORT` audit row each. It answers 200 `{Success: [{title, code, org_type, affiliation, district}], Failed: [row with "error"]}`; a step-one failure lists the whole row, a step-two failure the row without `affiliation` and `district`, step-one failures first. A code another write takes meanwhile refuses the whole file with the create's message.
- **The template** has sheet `Sheet1` with the five headers (bold) and sheet `Data Definitions` with `org_type`, `affiliation` and `district` over the four types, every affiliation title and every district name in id order, each from row 2. It downloads as `organisation_base_template.xlsx`.
- **The partner list** needs the `protectionKey` header to equal `ORG_PARTNER_API_KEY` (constant time; unset, absent or wrong: 403 "Invalid Key"). It lists the organisations of the path's type (folded) in the district named in the path: `{institutions: [{id, title, code, affiliation, district: {name, zone: {name, state: {name, country}}}}]}` in id order. **The public district list** has `[{id, title, district}]` of its Schools and Colleges in id order. Both take the first district of that name by id (as Django's `.first()`); an unknown name lists nothing.
- **Departments**: the list is paged `{id, title}`, searched and sorted by title, in id order by default. A create or edit takes `title` (1 to 100); errors are in `response`. They answer "<title> created successfully", "<new title> updated successfully" and "<title> deleted successfully". An unknown id is "Invalid department id". A delete is refused while a membership or an organisation request names the department.
- **The request list** shows the undecided requests (`verified` null) of active accounts, filtered by `org_type` (folded) and searched on the title, the requester's name and the department. `sortBy` takes `title`, `created_by`, `department` and `created_at`; without it: newest first, then id. Rows are `id`, `title`, `org_type`, `graduation_year`, `department` (title), `created_by` (full name), `created_by_muid`, `created_by_email`, `created_at`.
- **A decision** takes `verified` (required; a form that leaves it out sends `false`) and `org_id` (an organisation id, needed to approve: "Select the organization to map this request to."). Errors are `general: [{field: [message]}]`. An unknown request, or one whose requester is suspended, is "Organization does not exist"; an approved one is "Organization already verified" (a rejected one can still be approved). Approving onto an organisation of another type is "The selected organization is not a <Type>."; onto one the requester already belongs to, "Unable to assign organization to user". A College approval replaces the requester's newest College membership, removes older ones and grants the Student role, as `POST organization/` does; any other type adds a verified membership with the request's department and year. The membership is the Admin's (`created_by`). It answers "Organization verified successfully".
- **Writes** lock their row (an organisation by code, a department, the requester and then the request), and write a `system_action_log` row in the same transaction (an edit that changes nothing writes none). After an organisation or department write, the signup form's cached lists (`accounts::lists`) are read again.
- **Affiliations**: the admin list is paged and searched on the title, `sortBy=title` (ties by id), id order by default, rows `id`, `title`, `organization_count`, `created_by`, `updated_by`, `updated_at`, `created_at`. The options lists (`show/`, `create/`) are `{value, label}` rows searched on id and title, in id order; the names list is every `{id, title}` by title, then id. A create takes `title`, trimmed, 1 to 75 characters, unique (folded) ("Affiliation already exist"); the dashboard set answers "{title} Affiliation created successfully" with `{"title": title}`, the organisation set "{title} added successfully". An edit finds the row first ("Invalid affiliation id" or "Invalid affiliation"), keeps its own title, spreads errors into `message` and answers "{title} Edited Successfully". A delete is refused while an organisation uses the affiliation and answers "{title} Deleted Successfully".
- Any other method on these paths answers 405 in the envelope.

## Data

Reads `organization`, `org_affiliation`, `district`, `zone`, `state`, `country`, `department`, `unverified_organization`, `user`, `role`, `user_role_link` and, for the in-use checks, every table in `institute::remove::USES` and `department::USES`. Writes `organization`, `college`, `org_affiliation`, `department`, `unverified_organization`, `user_organization_link`, `user_role_link` (Student) and `system_action_log`; a merge or transfer also writes every table in `merge::relations::RELATIONS`.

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
| W3-ORG-29 | Every request list row carries `department`, `null` when the request names none. Django left the key out (DRF skips a field read through a missing relation). The dashboard's schema takes both. |
| W3-ROL-16 | The affiliation admin list is for Admins only. Django's was open to every logged-in user. |
| W3-ROL-17 | Affiliation titles are trimmed, 1 to 75 characters and unique (folded) on both sets; messages name the saved title. |
| W3-ORG-14 | An affiliation edit that keeps its own title saves. Django's organisation set refused it as taken. |
| W3-ORG-2 | The organisation karma routes answer 405. Django wrote a row and then answered 500. |
| W3-ORG-3 | The merge preview reads `source_org` from the query string and lists the source's rows. Django read it from the GET body, which no client sends, and summarised the destination. |
| W3-ORG-4 | A merge moves every column naming an organisation, events by organiser too, and the tables Django has no key in (`company`, `company_collaboration`, `orgbot_*`). Django moved one key per model and left the rest pointing at the deleted row or set to NULL. |
| W3-ORG-5 | The destination keeps its own one-of-a-kind rows; the source's move only when it has none. Django deleted the destination's. |
| W3-ORG-6 | A user in both organisations keeps one membership, verified if either was. Django left two. |
| W3-ORG-7 | A transfer is a merge: everything moves, in one transaction, with an audit row. Django moved the memberships and deleted the rest with the source, outside a transaction. |
| W3-ORG-10 | An import creates rows as a create does: canonical type, a College's `college` row, the Discord message of a community. |
| W3-ORG-11 | Import rows fail alone (a long title fails its row only), duplicates compare folded, and names two stored rows share are refused as ambiguous. Django failed every row on one serializer error and could answer 500 after saving some. |
| W3-ORG-18 | The template is for Admins and is built in memory. Django gave it to every signed-in user and left a temporary file behind. |
| W3-ORG-19 | Merges, transfers and imports tell Discord of the communities they remove or create. Django did not. |
| W3-ORG-20 | The partner lists take the first district of the name by id, and an unknown name lists nothing. Django listed the organisations with no district. |
| W3-ROL-23, W3-ORG-22, W3-ORG-23, W3-ORG-24, W3-ORG-25, W3-ORG-26 | Sensitive: see the confidential list. |
| W4-ORG-1 | The import reads the workbook's first sheet. Django read the active one (the tab open when it was saved). |
| W4-ORG-2 | The template's bytes differ from Django's: inline strings, bold headers, none of Django's widths or other styles. Its sheets, cells and order are Django's. |
| W4-ORG-3 | Import rows follow the create's affiliation rule: a College without an affiliation fails ("Invalid organization affiliation"), and other types store none. Django stored any row's affiliation and none was needed. |
| W4-ORG-4 | An import file that is not a readable workbook, too large, or past the cell or row limits is refused with its own message (400). Django answered 500 or read it whole. |
| W4-ORG-5 | The merge preview lists the rows deleted (`delete`) apart from those moved (`update`), with exact counts and at most 100 ids per line. Django's lines were all `update` (or `delete` for one-to-one rows) with every id. |
| W4-ORG-6 | A partner list refusal is 403. Django answered 400 with the same text. |
| W4-ORG-7 | The partner and public district lists are in id order. Django gave no order. |
| W4-ORG-8 | A merge preview, a merge and a transfer of two organisations of different types are refused ("You can't merge organizations of different types.", in the envelope of the self-merge refusal). Django merged them, so a Company's members could end up in a College. |
| Choice | An organisation without a district is listed. Django counted it but never listed it. |
| Choice | A College edit without `affiliation` is refused like a create, and other types drop theirs. Django kept the old one. |
| Choice | A suspended requester's requests are not listed and cannot be decided (ADR 0012). |
| Choice | Department messages name the saved (trimmed) title. Django's create named the sent text. |
| Choice | The affiliation options lists keep id order and ignore `sortBy`; a duplicate on the dashboard set gets the organisation set's field error. |

## Tests

`crates/server/tests/api/orgs/` (`affiliation.rs`, `institutes.rs`, `institute_writes.rs`, `institute_deletes.rs`, `departments.rs`, `requests.rs`, `aliases.rs`, `merges.rs`, `transfers.rs`, `imports.rs`, `partner.rs`); hand mutants in `mutants/w3_affiliation.py`, `mutants/w3_orgs.py` and `mutants/w4_orgs.py`.
