# Accounts (`crates/accounts`)

The accounts module owns the routes under `register/`: the signup form's reference lists and its place search. Signup, email verification, the onboarding writes and the account's own deletion follow in this wave.

| Part | Routes (`register/…`) | Access | Status |
|---|---|---|---|
| Reference lists | `role/list/`, `colleges/`, `department/list/`, `company/list/`, `country/list/`, `community/list/`, `area-of-interest/list/` (GET); `state/list/`, `district/list/`, `schools/list/`, `college/list/` (POST) | anyone | served |
| Place search | `location/` (GET) | anyone | served |

These routes are public: a token is not needed, and a bad or expired one is ignored.

## Behaviour

- **The GET lists** answer every row as `{id, title}` (roles, colleges, departments, companies, communities) or `{id, name}` (countries, active interest groups as `aois`). `department/list/` ignores its query string, as Django did; the dashboard sends `?search=&perPage=20` and filters on its side.
- **The POST lists** take their parent from the body (JSON or form): `country` for states, `state` for districts (the districts of the state's zones), `district` for schools. A missing or null parent matches the rows without one, as Django's `filter(x=None)` did; for states and districts that is none.
- **`college/list/`** lists colleges of `district` (when it is set) whose title contains `search` (case and accents folded), by title, with every department. A search, or a browse without a district, shows at most 20 colleges; a district browse at most 500.
- **`location/`** splits `q` at commas. A district matches when its name, its state's or its country's contains any term. The answer is a bare list of at most seven `{id, location: "district, state, country"}`, by district name. Empty terms are dropped and the first five count; with no term left the answer is 400 "Query parameter 'q' is required". A client gets 60 searches a minute.

## Data

Reads `role`, `organization`, `department`, `country`, `state`, `zone`, `district` and `interest_group`. Writes nothing.

## Caching and freshness

The seven GET lists are kept in memory for 60 seconds ([ADR 0016](../../adr/0016-sixty-second-freshness.md)). Django kept them, and the states, districts and schools per parent, in Redis for 10 minutes. The POST lists and the place search read the database on every call.

## Changes from Django

| Number | Change |
|---|---|
| W2-REG-13 | Every list ends its order with the id. Django's lists had no order, or a title alone. |
| W2-REG-14 | The place search drops empty terms (Django's `"a,,b"` matched every district), counts the first five, orders by district name and allows 60 searches a minute per client. |
| W2-REG-15 | A `search` that is not text answers 400 "Not a valid string.", not 500. |
| W2-REG-16 | A POST body that is not an object answers DRF's 400, not 500. |

## Tests

`crates/server/tests/api/accounts/lists.rs`; unit and doc tests in `crates/accounts/src/`.
