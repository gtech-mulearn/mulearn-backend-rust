# Tasks (`crates/tasks`)

The tasks module owns the task catalogue: task types, the reference lists of the task form, staff task administration, the review queue, IG-lead submissions and the public task list. Wave 2 ports it in parts; this page lists what is served today.

| Part | Routes | Access | Status |
|---|---|---|---|
| Task types | `dashboard/task/list-task-type/` (GET, POST), `task-type/{id}/` (PUT, DELETE) | list: login; writes: `task.admin` | served |
| Reference lists | `dashboard/task/channel/`, `ig/`, `organization/`, `level/`, `task-types/`; `events/` | login; `events/`: `task.admin` | served |
| Spreadsheets | `dashboard/task/csv/`, `import/`, `base-template/` | | stay on Django |

## Behaviour

- **Task types.** The list is paged (`pageIndex`, `perPage`, `search` on the title, `sortBy` on title, the two users and the two dates). Without `sortBy` it is in id order. Each row gives the users' names. A create or edit takes `title` (required, at most 75 characters, trimmed). Titles are not unique, as in Django.
- **Error shapes.** They stay Django's: a create puts the field errors in `message.general`, an edit puts them in `response`, with an empty `general`.
- **Deleting a task type** is refused with 400 while a task (deleted ones included) or a company task template uses it: "This task type is in use (tasks: N) and cannot be deleted." The task type row is locked first, so a task cannot be created with it while the delete runs.
- **Reference lists** come in a fixed order: name or title, then id; levels by `level_order`, then id. `events/` is the constant list `["LearningFest", "Top100"]`.

## Changes from Django

| Number | Change |
|---|---|
| W2-TSK-1 | The four method and path pairs that Django routed but answered with 500 now answer 405. |
| W2-TSK-2 | A task type in use cannot be deleted. Django deleted every task of that type, with its karma history, and left wallets unchanged. |
| W2-TSK-20 | The reference lists have a fixed order. |
| Q10 | The task-type list and the five reference lists are open to any logged-in user. Django allowed staff, Company, Mentor and IG or cluster leads. The rule table never grants access on a data role, and these lists are public reference data. |

## Tests

- Unit tests: `crates/tasks/src/access.rs` (role matching) and `types.rs` (title rules, the "in use" text).
- API tests: `crates/server/tests/api/tasks_admin/`.
