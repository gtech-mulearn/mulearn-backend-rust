# Request bodies and field validation (`form/`, `py.rs`)

Write routes must fail with the same 400 bodies Django REST framework produced. `form/` reproduces DRF's parsing and field rules, with its messages: `mod.rs` holds the body and the error map, `fields.rs` the field rules.

## Parsing a body

`Body::parse(&headers, &bytes)`:

| Content type | Result |
|---|---|
| `application/json` | the JSON object. A body that is not an object gives DRF's shape error. Invalid JSON gives 400 `JSON parse error - …`. |
| `application/x-www-form-urlencoded` | the form fields. Repeated keys make lists, as DRF's `QueryDict` does. |
| none, or an empty body | no data, like DRF |
| anything else | 415 |

Multipart (cover upload) is parsed by axum in the cover handler. Routes that take files beside their fields (DRF's multipart, form and JSON parsers together) use `form::multipart`: `read_files` gives the body and every file of each named part, in the order sent (a route that wants one file per part takes the last).

## Field rules

| Function | DRF field | Notes |
|---|---|---|
| `char_field(v, &CharSpec)` | `CharField` | Strips like Python's `str.strip()` (including `\x1c`–`\x1f`) when `trim` is set. Applies `allow_null`, `allow_blank`, `max_length` in characters, and refuses NUL characters. Numbers are accepted as text, as DRF does. |
| `boolean_field(v, allow_null)` | `BooleanField` | DRF's true and false spellings (`"yes"`, `"on"`, `1`, …). |
| `date_field(v)` | `DateField` | ISO `YYYY-MM-DD`. |
| `datetime_field(v)` | `DateTimeField` | Text through Django's `parse_datetime` (a bare date is midnight); an offset is converted to naive UTC. Anything else is DRF's "Datetime has wrong format. Use one of these formats instead: …". Null is the caller's to refuse. |
| `integer_field(v, min, max)` | `IntegerField` | Python's `int()` after DRF strips a trailing `.0` (so `5.0` and `" 7 "` pass, `true` and `5.5` do not), text over 1,000 characters is "String value too large.", then the bounds with DRF's messages. |
| `uuid_field(v)` | `UUIDField` | Hex with or without dashes, any case. The error is `Must be a valid UUID.`, DRF 3.14's text. |
| `email_ok(s)` | `EmailValidator` | Django's email rules. |
| `Body::list(key)`, then `list_items(&items, child)` | `ListField(child=…)` | A form's repeated key is the list; in JSON anything else is `Expected a list of items but got type "str".` (the type as Python names it). Each item goes through `child`; failing items are keyed by their index as a string, `{"2": ["This field may not be null."]}`, as DRF. |
| `http_url_ok(s)` | none | Rust's own rule for links a page shows: `http://` or `https://` in any case, a host, no white space or control characters. Its error is `INVALID_URL`, Django's `URLValidator` text "Enter a valid URL.". |
| `primary_key_field(executor, table, v, allow_null)` | `PrimaryKeyRelatedField` | `null` and `""` are null (the null message unless `allow_null`); a boolean is `Incorrect type. Expected pk value, received bool.`; anything else is looked up as Python prints it (a list `[1]` as `"[1]"`, as Django 4.2 does) and answers the stored id or `Invalid pk "<value>" - object does not exist.`. The row is read `FOR SHARE`, so inside a transaction a delete of it waits for the commit. Checked against Django 4.2.7 and DRF 3.14 on 2026-12-19. |

## Python's value rules (`py.rs`)

Django's answers depend on a few Python rules, so they live in one place:

| Function | Python |
|---|---|
| `py::truthy(v)` | `bool(value)`: `0`, `""`, `[]`, `{}`, `null` and `false` are false. |
| `py::strip(s)`, `py::is_space(c)` | `str.strip()` and `str.isspace()`: Unicode white space plus `\x1c`–`\x1f`. Tokens and `CharField` use them. |
| `py::type_name(v)` | the type name DRF puts in messages (`bool`, `float`, `list`, …). |
| `py::to_str(v)`, `py::repr(v)`, `py::is_printable(c)` | `str()` and `repr()`: a string as itself, `True`/`False`/`None`, lists and dicts in `repr` form, for messages and CSV cells that quote a value. `repr` escapes what Python's `str.isprintable()` rejects (general categories Cc, Cf, Cs, Co, Cn, Zl, Zp and Zs but the space) as `\xNN`, `\uNNNN` or `\UNNNNNNNN`, as Python does: a URL ending in U+2060 is written `...\u2060'`. The category table is Unicode 16; a character assigned after the Unicode version of Django's Python is kept by Rust and escaped by Python. |

### Django's date parsers (`dateparse.rs`)

`dateparse::parse_datetime` and `parse_date` read text as Django 4.2's `django.utils.dateparse` does on Python 3.10, because some filters pass query text through them. `parse_datetime` tries Python 3.10's `datetime.fromisoformat` first (a `YYYY-MM-DD` date, any one-character separator, `HH[:MM[:SS[.fff[fff]]]]`, an offset of `+HH:MM`, `+HH:MM:SS` or `+HH:MM:SS.ffffff`), then Django's `datetime_re` (`T` or a space, 1–2 digit fields, up to 12 fraction digits of which 6 count, `Z` or `±HH[[:]MM]`, one trailing newline allowed). An aware value becomes naive UTC. Text Django would raise on (an impossible date, an offset of 24 hours or more, a result outside years 1–9999) gives `None`, so the caller drops the filter instead of answering 500. The unit tests hold 40 cases run on Django 4.2 and Python 3.10.

`CharSpec::text(n)` is a required text column; `CharSpec::optional(n)` is a `null=True, blank=True` column.

`Errors` collects messages per field in insertion order; `set` puts a nested error (a list's items) under a field. It renders into `response` (`into_response_error`), into `message` (`into_message_error`), or into `message` beside a general text (`into_message_error_with("Invalid data.")`, Django's `CustomResponse(general_message=…, message=serializer.errors)`), matching where each Django view put `serializer.errors`.

## Password fields

DRF's `CharField` trims by default, so Django's change-password trims the current and the new password. The product owner decided that passwords must not be trimmed ([ADR 0014](../../adr/0014-passwords-are-not-trimmed.md)). Rust's change-password reads both fields with `trim: false`. It stores the new password as typed, after `account::new_password_problem` checks for at least 8 characters that are not all whitespace. It checks the current password as typed first, then trimmed, so passwords that Django stored trimmed still work. Clients need no change. Signup and reset follow the same rule in wave 2.

## Tests

`form/tests.rs` and the tests in `py.rs` (unit), doc-tests on each function, and the write tests in `crates/server/tests/api/profile_write/` (`account.rs`, `interest_groups.rs`), `catalog_locations/` and `catalog_partners/`, which send DRF's edge cases: lists for strings and ids, booleans for numbers, blanks, long values, form-encoded bodies.
