# Short links (`crates/links`)

The links crate ports Django's URL shortener (`api/url_shortener/`): staff create, list, edit and delete the links `mulearn.org/r/<short_url>` resolves, and read each link's click analytics. Nothing here follows a link or records a click; the redirect service outside this backend writes `url_shortener_tracker`.

## Routes

Every path is under `/api/v1/url-shortener/`. 9 operations. Every other method on these paths answers 405 in the envelope.

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `list/`, `create/` | `short_link.view` | `UrlShortenerAPI.get` | `{data: [{id, title, long_url, short_url, created_by, updated_by, created_at, updated_at}], pagination}` |
| POST | `create/`, `list/` | `short_link.create` | `UrlShortenerAPI.post` | "Url created successfully." |
| PUT | `edit/{url_id}/`, `delete/{url_id}/` | `short_link.edit` | `UrlShortenerAPI.put` | "Url Edited Successfully" |
| DELETE | `delete/{url_id}/`, `edit/{url_id}/` | `short_link.delete` | `UrlShortenerAPI.delete` | "Url deleted successfully.." |
| GET | `get-analytics/{url_id}/` | `short_link.view` | `UrlAnalyticsAPI.get` | `{total_clicks, created_on, browsers, platforms, devices, sources, ip_address, city, region, countries, time_based_data: {all_time: [[time, 1]]}, long_url, short_url, title, created_by, updated_by, updated_at}` |

Not served (405), because Django always failed on them: PUT and DELETE on `create/` and `list/`, GET and POST on `edit/{url_id}/` and `delete/{url_id}/`.

## Behaviour

- The list is every link, newest first, searched over the title, short URL and target, sorted by `title`, `created_at`, `short_url`, `created_by`, `updated_by` or `updated_at` (the id breaks ties), and paged. `created_by` and `updated_by` are full names; times are DRF datetimes. An empty table is a 400, "No URL related data available", whatever the search.
- A create or an edit reads `title`, `long_url` and `short_url`; every field's error is reported at once, in Django's words; unknown keys are refused.
  - `short_url` is required (also on an edit), at most 100 characters, and unique as the table's key compares it (case and accents folded): "url shortener with this short url already exists.". A new or changed one may hold only letters, digits, `_`, `.`, `/` and `-`, may not start with `/` and may not hold `..`; otherwise Django's text, "Your shortened URL should be less than 300 characters in length,only include letters, numbers and following special characters (/_)". A stored short URL that is sent back unchanged is not checked against the rule.
  - `title` (at most 100 characters) and `long_url` (at most 500) may be left out but not sent blank. A create stores a left-out one empty; an edit keeps it. `long_url` must be an absolute `http` or `https` URL ("Enter a valid URL.").
- An edit finds the link first ("Invalid Url ID"), then checks the body. A delete of an unknown link is "invalid URL id". The link's clicks go with it (the foreign key cascades).
- Each write locks the link row, and writes its audit row in the same transaction: `SHORT_LINK_CREATE`, `SHORT_LINK_UPDATE` or `SHORT_LINK_DELETE` (`entity_name` `url_shortener`, the old and new title, short URL and target).
- Analytics read the link's clicks in one query, oldest first, and count them per browser, platform, device, source, IP address, city, region and country in Rust, comparing values byte for byte (as Python's dict keys did); a missing value is the key `"null"`, and each map's keys come in the order of their first click, ties by value. (Eight `GROUP BY`s in MySQL took 8 times longer than reading the rows: nearly every click has its own IP address.) The series is one `[time, 1]` pair per click, oldest first. `created_on` and `updated_at` are the link's own dates. An unknown link is a 400 with `statusCode` 404, "Short URL not found". The link id is matched as the column compares it (case folded), as Django did.

## Roles

- Every `short_link.*` action (`view`, `create`, `edit`, `delete`; the editor's `short_link.manage` bundle): Admins, Fellow and Associate. Anyone else gets 403.
- See [the permission matrix](../../roles/permission-matrix.md).

## Data

- Reads and writes `url_shortener` and `system_action_log`. Reads `url_shortener_tracker` and `user`.
- `url_shortener.count` is neither read nor written, as in Django.

## Differences from Django

| Bug | Change |
|---|---|
| W5-URL-1 | `long_url` must be an absolute `http` or `https` URL of at most 500 characters |
| W5-URL-2 | Owner decision Q6: unchanged |
| W5-URL-3 | 8 method and path pairs answer 405 |
| W5-URL-4 | An edit writes `title` when it is sent |
| W5-URL-5 | A new or changed `short_url` follows the character rule its message states; stored ones are untouched |
| W5-URL-6 | `title`, `long_url` and `short_url` are checked against their column lengths; a write that loses a race for a short URL gets the uniqueness text, not a 500 |
| W5-URL-7 | A delete of an unknown link is a 400 |
| W5-URL-8 | `created_on` is the link's creation date; the series is in click order (time, then id) |
| W5-URL-9 | `short_url`, `created_by`, `updated_by` and `updated_at` are sort keys |
| W5-URL-10 | A create, an edit and a delete each write an audit row (`SHORT_LINK_CREATE`, `SHORT_LINK_UPDATE`, `SHORT_LINK_DELETE`) |
| W5-URL-11 | A missing value and the text "null" are counted under one "null" key (Django wrote the key twice; a JSON reader keeps only the last count) |

Writes also lock the link row and write an audit row (blueprint B-Q defaults).

## Tests

- `crates/links` unit tests and doctests: the body checks (lengths, field order, URL schemes, unknown keys, the short URL rule with a proptest), the sort keys, the row shape, a lost race for the key, the analytics maps, click times and the answer's key order.
- `crates/server/tests/api/links/`: create, edit and delete on every path with audit rows and cascaded clicks, every body refusal, legacy short URLs, unknown links, access for Admins, Fellow and Associate, the 405 pairs, the list (empty table, order, every sort key, search, pages, row shape) and the analytics (unknown link, no clicks, byte-wise counts, first-click key order, series order). The link tests take turns, since the list answers differently for an empty table.
