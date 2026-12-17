"""Prints ALTER TABLE ... ADD COLUMN statements for model fields the database lacks.

Run inside the legacy backend's environment (tools/run_django.sh sets the same variables):

    DJANGO_SETTINGS_MODULE=mulearnbackend.settings python tools/schema_drift.py

Used to bring the local benchmark databases up to what the dev branch's models expect: the
local clone of the remote dev database predates some columns the code reads. Local only.
"""

import django

django.setup()

from django.apps import apps  # noqa: E402
from django.db import connection  # noqa: E402

with connection.cursor() as cursor:
    tables = set(connection.introspection.table_names(cursor))
    statements = []
    for model in apps.get_models():
        table = model._meta.db_table
        if table not in tables:
            continue
        columns = {c.name for c in connection.introspection.get_table_description(cursor, table)}
        for field in model._meta.local_fields:
            column = field.column
            if column is None or column in columns:
                continue
            with connection.schema_editor(collect_sql=True) as editor:
                definition, _ = editor.column_sql(model, field, include_default=True)
            if definition is None:
                continue
            # A NOT NULL column without a default would refuse existing rows: add it nullable.
            if "NOT NULL" in definition and "DEFAULT" not in definition:
                definition = definition.replace("NOT NULL", "NULL")
            statements.append(f"ALTER TABLE `{table}` ADD COLUMN `{column}` {definition};")
print("\n".join(statements))
