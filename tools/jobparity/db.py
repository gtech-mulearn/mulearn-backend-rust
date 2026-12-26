"""The local MySQL (podman container `mulearn-mysql`) and the bench Redis (`mulearn-bench-redis`,
host port 6390) for the job parity harness.

Writes go only to the harness's own copies (`mu_jobs_*`); the clean source `mu_parity` is only read
(dumped or SELECTed). The root password stays inside the container: every command expands
`$MYSQL_ROOT_PASSWORD` there and nothing echoes it.
"""

from __future__ import annotations

import subprocess

SOURCE = "mu_parity"
PREFIX = "mu_jobs_"
MYSQL_CONTAINER = "mulearn-mysql"
REDIS_CONTAINER = "mulearn-bench-redis"
WARNING = "Using a password on the command line"


def _guard(db: str, write: bool) -> None:
    if db.startswith(PREFIX) and db.replace("_", "").isalnum():
        return
    if not write and db == SOURCE:
        return
    raise SystemExit(f"refusing {db}: the job parity harness writes only {PREFIX}* copies")


def _mysql(db: str, script: str, extra: str = "") -> str:
    """Runs `script` on `db` inside the container and returns stdout (batch mode, tab separated)."""
    cmd = ["podman", "exec", "-i", MYSQL_CONTAINER, "sh", "-c",
           f'mysql -uroot -p"$MYSQL_ROOT_PASSWORD" -B --default-character-set=utf8mb4 {extra} "$1"', "sh", db]
    out = subprocess.run(cmd, input=script, capture_output=True, text=True)
    errors = [line for line in out.stderr.splitlines() if WARNING not in line]
    if out.returncode != 0 or errors:
        raise RuntimeError(f"mysql on {db} failed: {' | '.join(errors)[:2000]}")
    return out.stdout


def execute(db: str, script: str) -> None:
    """Runs statements on a harness copy."""
    _guard(db, write=True)
    _mysql(db, script)


def rows(db: str, query: str) -> list[list[str]]:
    """The rows of one SELECT (no header); `mu_parity` may be read."""
    _guard(db, write=False)
    if db == SOURCE and not query.lstrip().upper().startswith("SELECT"):
        raise SystemExit("mu_parity is read with SELECT only")
    out = _mysql(db, query, "-N")
    return [line.split("\t") for line in out.splitlines()]


def table(db: str, name: str) -> tuple[list[str], list[list[str]]]:
    """Every row of `name`: (columns, rows), values as the mysql client prints them (NULL as NULL)."""
    _guard(db, write=True)
    out = _mysql(db, f"SELECT * FROM `{name}`")
    lines = out.splitlines()
    if not lines:
        cols = [r[0] for r in rows(db, f"SELECT column_name FROM information_schema.columns WHERE table_schema = "
                                       f"'{db}' AND table_name = '{name}' ORDER BY ordinal_position")]
        return cols, []
    return lines[0].split("\t"), [line.split("\t") for line in lines[1:]]


def primary_key(db: str, name: str) -> list[str]:
    """The primary key columns of `name`."""
    return [r[0] for r in rows(db, "SELECT column_name FROM information_schema.key_column_usage WHERE "
                                   f"table_schema = '{db}' AND table_name = '{name}' AND constraint_name = 'PRIMARY' "
                                   "ORDER BY ordinal_position")]


def checksums(db: str) -> dict[str, str]:
    """CHECKSUM TABLE of every base table (about two seconds on a parity copy)."""
    _guard(db, write=True)
    script = ("SET SESSION group_concat_max_len = 1000000;\n"
              "SELECT CONCAT('CHECKSUM TABLE ', GROUP_CONCAT(CONCAT('`', table_name, '`')), ';') "
              f"FROM information_schema.tables WHERE table_schema = '{db}' AND table_type = 'BASE TABLE' INTO @q;\n"
              "PREPARE s FROM @q; EXECUTE s;")
    out = _mysql(db, script, "-N")
    return {line.split("\t")[0].split(".", 1)[1]: line.split("\t")[1] for line in out.splitlines() if "\t" in line}


def clone(target: str) -> None:
    """A fresh copy of `mu_parity` as `target`, then ANALYZE TABLE on each table (as scripts/local_db.sh)."""
    _guard(target, write=True)
    _mysql("mysql", f"DROP DATABASE IF EXISTS `{target}`; "
                    f"CREATE DATABASE `{target}` CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci;")
    cmd = ["podman", "exec", MYSQL_CONTAINER, "sh", "-c",
           'mysqldump -uroot -p"$MYSQL_ROOT_PASSWORD" --single-transaction --routines --triggers '
           '--set-gtid-purged=OFF "$1" 2>/dev/null | mysql -uroot -p"$MYSQL_ROOT_PASSWORD" "$2" 2>&1 '
           f'| grep -v "{WARNING}" || true', "sh", SOURCE, target]
    out = subprocess.run(cmd, capture_output=True, text=True)
    if out.returncode != 0 or out.stdout.strip():
        raise RuntimeError(f"clone into {target} failed: {out.stdout.strip()[:2000]}")
    analyze(target)


def analyze(db: str) -> None:
    names = [r[0] for r in rows(db, "SELECT table_name FROM information_schema.tables WHERE "
                                    f"table_schema = '{db}' AND table_type = 'BASE TABLE'")]
    _mysql(db, "".join(f"ANALYZE TABLE `{n}`;\n" for n in names), "-N")


def drop(db: str) -> None:
    _guard(db, write=True)
    _mysql("mysql", f"DROP DATABASE IF EXISTS `{db}`;")


def redis(db: int, *args: str) -> str:
    """One redis-cli command on the bench Redis, database `db`."""
    if db not in REDIS_DBS:
        raise SystemExit(f"refusing Redis db {db}: the harness owns only {sorted(REDIS_DBS)}")
    cmd = ["podman", "exec", "-i", REDIS_CONTAINER, "redis-cli", "-n", str(db), *args]
    return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout


# The Redis databases the harness owns on 6390 (empty when it starts; flushed when it finishes):
# Django's cache and broker, then the Rust worker's broker and its view of Django's cache.
DJ_CACHE, DJ_BROKER, RS_BROKER, RS_CACHE = 15, 6, 9, 10
REDIS_DBS = {DJ_CACHE, DJ_BROKER, RS_BROKER, RS_CACHE}


def redis_lists(db: int) -> dict[str, list[str]]:
    """Every list in Redis database `db` with its items (the broker queues)."""
    out = {}
    for key in redis(db, "--scan").split():
        if redis(db, "TYPE", key).strip() == "list":
            out[key] = redis(db, "LRANGE", key, "0", "-1").splitlines()
    return out


def redis_sizes() -> dict[int, int]:
    return {n: int(redis(n, "DBSIZE").strip() or 0) for n in sorted(REDIS_DBS)}


def redis_flush() -> None:
    for n in sorted(REDIS_DBS):
        redis(n, "FLUSHDB")
