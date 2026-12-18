# Paging and search (`pagination.rs`, `search.rs`)

## Query parameters

`PageQuery::parse(query_string)` reads the last value of each parameter, as Django's `QueryDict.get` does:

| Parameter | Default | Rule |
|---|---|---|
| `pageIndex` | 1 | Python `int()` rules. Values below 1 become 1. |
| `perPage` | 10 | Clamped to 1–1000. |
| `search` | none | An empty value means no search. |

`requested` is true when any of the three is present. Board routes use it to choose between the top-20 list and the paged form.

## The window

`page_window(count, &query)` returns the row range and the pagination object:

```json
{"count": 25, "totalPages": 3, "isNext": false, "isPrev": true, "nextPage": null}
```

- A page past the end returns the last page, like Django's paginator.
- There is always at least one page, even for zero rows.
- The function is pure and covered by property tests: every range lies inside `0..count`, and `isNext`/`isPrev`/`nextPage` agree with the page number.

**Fix (B20):** Django's paginator treats a `pageIndex` of 0 or below as an empty page, and `CommonUtils` then answers with the last page, so a client asking for page 0 got the end of the board with `isPrev: true` and no `nextPage`. Rust returns page 1. The parity harness found this.

## Sorting

`SortMap` is a route's `sort_fields`: public keys mapped to fixed SQL expressions. `SortMap::order_by(sort_by(raw), Some("t.id"))` returns the `ORDER BY` list, with Django's rules:

| `sortBy` | Result |
|---|---|
| missing or empty | `None`: the route's own order |
| `name` | `<expr> ASC, …, t.id ASC` |
| `-name` | `<expr> DESC, …, t.id ASC`; the key is looked up without the `-` |
| a key whose expression is written `-expr` | always `expr DESC` |
| a key that is not in the map (including `--name` and a different case) | `None`: the route's own order |

The primary key is appended ascending unless the map already lists it; grouped queries pass `None`, as Django skips it there. The request text never reaches the SQL: only the map's expressions and `ASC`/`DESC` do (a property test checks this).

Where Django left an unknown `sortBy` with no order at all, each Rust route still ends its own order with the primary key, so pages never overlap.

## Search folding

`search::fold(text)` is one matching rule for every search box. It approximates MySQL's `utf8mb4_0900_ai_ci` collation at primary strength:
1. NFKD decomposition;
2. drop combining marks (accents);
3. lowercase;
4. `ß` → `ss`.

So "jose" finds "José", and "MULLER" finds "Müller".

**Fix (B7):** Django matched in two ways. SQL `icontains` (accent-insensitive) on live boards, and Python `casefold` (accent-sensitive) on cached boards. The same search found different people on different boards.

Boards fold every row's searchable fields once per snapshot and scan them with SIMD (see [leaderboard/boards.md](../leaderboard/boards.md#search)).
