# Catalog: reference data (`crates/catalog`)

The catalog module serves the reference lists the dashboard and the public site use to fill dropdowns: countries, states, zones, districts, colleges and departments. Wave 1 adds the location writes and community partners here too.

## Routes

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `dashboard/location/countries/list/` | public | `location_views.py::CountryListApi` | `[{id, name}]` |
| GET | `dashboard/location/states/list/` | public | `StateListApi` | `[{id, name}]` |
| GET | `dashboard/location/zones/list/` | public | `ZoneListApi` | `[{id, name}]` |
| GET | `public/list/country/` | public | `common_views.py::LcCountryAPI` | `{countries: [{id, name}]}` |
| GET | `public/list/state/?country_id=` | public | `LcStateAPI` | `{states: [{id, name}]}` |
| GET | `public/list/district/?state_id=` | public | `LcDistrictAPI` | `{districts: [{id, name}]}`: the districts of the state's zones |
| GET | `public/list/college/?district_id=` | public | `LcCollegeAPI` | `{colleges: [{id, title}], departments: [{id, title}]}` |

Other methods answer 405 `Method "X" not allowed.`, as Django.

## Behaviour

- Every list is ordered by its name (or title), then `id`.
- The public lists filter on the query parameter named in the path. A missing or empty value matches no row, as Django's `filter(field=None)` does; departments are listed whatever the district.
- A repeated parameter uses its last value, as Django's `QueryDict.get`.
- Colleges are organisations with `org_type = 'College'`. Departments are every row of `department`. The two queries run at the same time.

## Roles

None. The routes are public; a token, good or bad, is not looked at.

## Data

Reads `country`, `state`, `zone`, `district`, `organization` and `department`. Writes nothing.

## Caching and freshness

The three dropdowns are cached for 60 s as ready envelope bytes, one build at a time ([ADR 0016](../../adr/0016-sixty-second-freshness.md)). Django keeps its copy for 10 minutes and clears it on its own writes, so after a location write Rust's answer can be up to 60 s old. The public lists are read on every request.

## Changes from Django

| Bug | Change |
|---|---|
| W1-B16 | Lists end their order with `id`; Django's public lists had no order, and its dropdowns ordered by a name that is not unique |

## Tests

`crates/server/tests/api/catalog_lists.rs`: each list against SQL, key order, filters, missing and repeated parameters, 405.
