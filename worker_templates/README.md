# Worker templates

Mail templates that Rust's routes ask the Python Celery worker to render. Until the workers move to Rust ([ADR 0001](../docs/adr/0001-rust-beside-django-route-by-route.md)), Rust queues `mu_celery.task.send_email` and the worker renders `mails/<address>` from mulearnbackend's `api/templates/`, inside `mails/base_mail.html`.

Copy `mails/` into the worker's `api/templates/` (the same relative paths) before the routes that use them serve users. Without a template the worker fails to render and nothing is sent.

| Template | Sent by | Context (`user.…`) |
|---|---|---|
| `mails/email_verification/code.html` | email verification, signup, self-erasure ([email_verification](../docs/modules/email_verification/README.md), [accounts/delete.md](../docs/modules/accounts/delete.md)) | `email`, `code`, `purpose` (`signup`, `account`, `change` or `delete`), `minutes` |
| `mails/email_verification/email_changed.html` | an email change, to a proven old inbox | `email`, `new_email_masked`, `changed_at` |

Both follow the design's backend branch (eaa14295); `code.html` adds the wording for a `delete` code. Checked by rendering every `purpose` with Django 4.2's template engine.
