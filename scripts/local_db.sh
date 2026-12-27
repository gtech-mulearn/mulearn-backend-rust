#!/usr/bin/env bash
# Throwaway databases for tests and parity, built from the local dev clone.
#
#   scripts/local_db.sh seeded TARGET SEED USERS   copy mu_dev into TARGET, then load tools/seed.py and
#                                                  tools/seed_w1.py data
#   scripts/local_db.sh copy TARGET                copy mu_dev into TARGET only
#   scripts/local_db.sh clone TARGET SOURCE        copy SOURCE (mu_bench or a mu_test*/mu_parity* db) into TARGET
#   scripts/local_db.sh bench-w1 TARGET            clone mu_bench into TARGET, then load tools/seed_w1.py data
#                                                  made with mu_bench's own recipe (BENCH_RECIPE below)
#   scripts/local_db.sh e2e TARGET [SEED] [USERS]  copy mu_dev into TARGET and keep every dev row; the seeded
#                                                  world (seed 1, 3000 users by default) is built in
#                                                  TARGET_stage and merged on top by tools/merge_seed.py
#
# Everything runs inside the local mulearn-mysql container (127.0.0.1:3306) through
# _worktrees/.tools/devclone.sh sql; nothing here can reach the remote dev server. mu_dev is the
# pristine clone of remote dev (refresh it with `devclone.sh refresh`) and is only read. TARGET must
# be named mu_test* or mu_parity*, so a typo cannot drop mu_dev or mu_bench.
#
# seed.py owns 32 tables (users, wallets, orgs, IGs, karma, mentors, ...): it empties them and writes
# a deterministic dataset, so the copy keeps the dev schema and dev's rows in every other table.
# seed_w1.py then adds the wave 1 data (events, jobs, hiring, colleges, circles, partners, sessions,
# role holders, ...): it adds rows to seed.py's tables and rewrites the 27 tables in its TABLES.
# Both get the same --today, computed once, so a run across midnight UTC cannot split them.
# seed_w1.py rebuilds seed.py's base in process to learn its ids, so its layer fits a database only
# when given the --seed, --users and --today that database was seeded with.
# e2e is for the end-to-end run: the dev clone's real rows plus enough seeded ones for every operation.
# seeded, clone, bench-w1 and e2e then apply the db-scripts alters the port needs (RUST_ALTERS below).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
sql() { bash "$root/_worktrees/.tools/devclone.sh" sql "$@"; }

# mu_bench was built by seed.py with these arguments (seed, users, today); bench-w1 layers on them.
BENCH_RECIPE=(42 50000 2026-12-17)

target="${2:-}"
[[ "$target" =~ ^mu_(test|parity)[a-z0-9_]*$ ]] || { echo "target must match mu_test* or mu_parity*: '$target'" >&2; exit 2; }

copy() {
    local source="${1:-mu_dev}"
    sql -e "DROP DATABASE IF EXISTS \`$target\`; CREATE DATABASE \`$target\` CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci"
    podman exec mulearn-mysql sh -c \
        'mysqldump -uroot -p"$MYSQL_ROOT_PASSWORD" --single-transaction --routines --triggers --set-gtid-purged=OFF "$1" | mysql -uroot -p"$MYSQL_ROOT_PASSWORD" "$2"' \
        sh "$source" "$target" 2> >(grep -v "Using a password" >&2)
    analyze
    echo "copied $source -> $target ($(sql -N -e "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema='$target'") tables)"
}

# Fresh statistics: right after a restore or a bulk load InnoDB may still hold near-empty ones, and a
# join can then get a cross-product plan that runs into the 10 s statement limit (seen once in parity).
analyze() {
    sql -N -e "SELECT CONCAT('ANALYZE TABLE \`', table_name, '\`;') FROM information_schema.tables
               WHERE table_schema = '$target' AND table_type = 'BASE TABLE'" | sql "$target" >/dev/null
}

# The db-scripts alters the Rust port needs that are not on db-scripts main yet: they live on the local
# branch rust-migration (worktree _worktrees/db-scripts-rust-migration). Each one is idempotent.
RUST_ALTERS=(1.97 1.98 1.99 2.00 2.01 2.02 2.03 2.04 2.05 2.06 2.07 2.08 2.09)

alters() {
    local dir="$root/_worktrees/db-scripts-rust-migration/alter" v out
    for v in "${RUST_ALTERS[@]}"; do
        out="$(sql "$target" < "$dir/alter-$v.sql")"
        grep -E '^\[(ok|WARN)\]' <<<"$out" || true
    done
}

# load SCRIPT SEED USERS TODAY: pipe one seeder's SQL into TARGET.
load() {
    python3 "$here/../tools/$1" --seed "$2" --users "$3" --today "$4" | sql --default-character-set=utf8mb4 "$target"
}

clone_from() {
    local source="$1"
    # mu_bench (the seed-42, 50k-user benchmark db) may be a source: it is only read.
    [[ "$source" =~ ^mu_(bench|(test|parity)[a-z0-9_]*)$ && "$source" != "$target" ]] || { echo "source must be mu_bench or another mu_test*/mu_parity* db: '$source'" >&2; exit 2; }
    copy "$source"
    # Seeds made before 2026-12-17 (mu_bench among them) left the role Django makes with each
    # interest group without its description, which ig-edit now checks (B23). Idempotent.
    sql "$target" -e "UPDATE role r JOIN interest_group ig ON ig.name = r.title
                      SET r.description = CONCAT(r.title, ' Interest Group Member')
                      WHERE r.description IS NULL AND r.is_execom_role = 0"
}

summary() {
    echo "$1 $target: $(sql -N -e "SELECT COUNT(*) FROM \`$target\`.user") users, $(sql -N -e "SELECT COUNT(*) FROM \`$target\`.events") events"
}

case "${1:-}" in
copy)
    copy
    ;;
clone)
    clone_from "${3:-}"
    alters
    ;;
bench-w1)
    clone_from mu_bench
    load seed_w1.py "${BENCH_RECIPE[@]}"
    alters
    analyze
    summary "layered wave 1 data (seed ${BENCH_RECIPE[0]}, today ${BENCH_RECIPE[2]}) on"
    ;;
seeded)
    seed="${3:?seed}" users="${4:?users}"
    today="$(date -u +%F)"
    copy
    load seed.py "$seed" "$users" "$today"
    load seed_w1.py "$seed" "$users" "$today"
    alters
    analyze
    summary "seeded (seed $seed, today $today)"
    ;;
e2e)
    seed="${3:-1}" users="${4:-3000}"
    today="$(date -u +%F)"
    final="$target" stage="${target}_stage"
    copy
    alters
    # The tools pin the seeded system user's id (tools/seed.py SYSTEM_ID: SYSTEM_ADMIN_ID in both launchers, the
    # parity rules, job parity). The dev clone's own system user holds the same muid, so the merge would fold the
    # seeded one into it under the clone's id and Django would not boot. The copy's row gives the muid up first.
    sql "$target" -e "UPDATE \`user\` SET muid = 'system-dev@mulearn'
                      WHERE muid = 'system@mulearn' AND id <> '00000000-0000-4000-8000-000000000001'"
    target="$stage"
    copy "$final"
    load seed.py "$seed" "$users" "$today"
    load seed_w1.py "$seed" "$users" "$today"
    # Per-group roles are named after the group's code ("WEB IGLead"). A seeded group whose name a dev group has
    # under another code (seed "Web Development" WEB, dev "Web Development" WEBDEV) would merge into the dev row
    # and leave the seeded leads' roles pointing at a code no group has. It stays its own group instead: it and
    # its member role (titled after the group) are renamed "<name> (seeded)". Groups with the same code merge.
    sql "$stage" -e "UPDATE role r JOIN interest_group s ON r.title = s.name
                       JOIN \`$final\`.interest_group t ON t.name = s.name AND t.code <> s.code
                     SET r.title = CONCAT(s.name, ' (seeded)'), r.description = CONCAT(s.name, ' (seeded) Interest Group Member');
                     UPDATE interest_group s JOIN \`$final\`.interest_group t ON t.name = s.name AND t.code <> s.code
                     SET s.name = CONCAT(s.name, ' (seeded)')"
    target="$final"
    python3 "$here/../tools/merge_seed.py" --stage "$stage" --target "$target"
    sql -e "DROP DATABASE \`$stage\`"
    alters
    analyze
    summary "dev rows kept, seeded world merged (seed $seed, $users users, today $today) in"
    ;;
*)
    sed -n '2,26p' "$0"
    exit 2
    ;;
esac
