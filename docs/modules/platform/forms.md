# Request bodies and field validation (`form.rs`)

Write routes must fail with the same 400 bodies Django REST framework produced. `form.rs` reproduces DRF's parsing and field rules, with its messages.

## Parsing a body

`Body::parse(&headers, &bytes)`:

| Content type | Result |
|---|---|
| `application/json` | the JSON object. A body that is not an object gives DRF's shape error. Invalid JSON gives 400 `JSON parse error - …`. |
| `application/x-www-form-urlencoded` | the form fields. Repeated keys make lists, as DRF's `QueryDict` does. |
| none, or an empty body | no data, like DRF |
| anything else | 415 |

Multipart (cover upload) is parsed by axum in the cover handler.

## Field rules

| Function | DRF field | Notes |
|---|---|---|
| `char_field(v, &CharSpec)` | `CharField` | Strips like Python's `str.strip()` (including `\x1c`–`\x1f`) when `trim` is set. Applies `allow_null`, `allow_blank`, `max_length` in characters, and refuses NUL characters. Numbers are accepted as text, as DRF does. |
| `boolean_field(v, allow_null)` | `BooleanField` | DRF's true and false spellings (`"yes"`, `"on"`, `1`, …). |
| `date_field(v)` | `DateField` | ISO `YYYY-MM-DD`. |
| `uuid_field(v)` | `UUIDField` | Hex with or without dashes, any case. The error is `Must be a valid UUID.`, DRF 3.14's text. |
| `email_ok(s)` | `EmailValidator` | Django's email rules. |

`CharSpec::text(n)` is a required text column; `CharSpec::optional(n)` is a `null=True, blank=True` column.

`Errors` collects messages per field in insertion order. It renders either into `response` (`into_response_error`) or into `message` (`into_message_error`), matching where each Django view put `serializer.errors`.

## Password fields

DRF's `CharField` trims by default, so Django's change-password trims the current and the new password. The product owner decided that passwords must not be trimmed ([ADR 0014](../../adr/0014-passwords-are-not-trimmed.md)). Rust's change-password reads both fields with `trim: false`. It stores the new password as typed, after `account::new_password_problem` checks for at least 8 characters that are not all whitespace. It checks the current password as typed first, then trimmed, so passwords that Django stored trimmed still work. Clients need no change. Signup and reset follow the same rule in wave 2.

## Tests

`form_tests.rs` (unit), doc-tests on each function, and the write tests in `crates/server/tests/api/profile_write.rs`, which send DRF's edge cases: lists for strings, booleans for numbers, blanks, long values, form-encoded bodies.
