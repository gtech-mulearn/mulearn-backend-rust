#!/usr/bin/env bash
# A/B parity for the scheduled jobs (wave 5c): builds mulearn-worker, then for each seed clones mu_parity
# into mu_jobs_dj and mu_jobs_rs, plants the seed layer, runs every job on both (Django's task through
# manage.py's settings in the baseline checkout, then `mulearn-worker run <job>`) and compares what each
# changed. See tools/jobparity/__init__.py.
#
#   scripts/job_parity.sh [seed ...]          seeds default to 1 2
#   JOBPARITY_SELF_TEST=1 scripts/job_parity.sh 1     corrupt the Rust copy: stale_jobs must be REGRESSION
#   JOBPARITY_ONLY=events,alumni scripts/job_parity.sh 1
#
# Holds the shared quiet lock for the build and the runs. Needs the mulearn-mysql and mulearn-bench-redis
# containers, the Django venv (~/.cache/mulearn-rs/django-dev-venv) and _worktrees/be-wave4-baseline.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
seeds=("$@")
[[ ${#seeds[@]} -gt 0 ]] || seeds=(1 2)

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/mnt/storage/mulearn-rs/target-w}"
export JOBPARITY_WORKER="$CARGO_TARGET_DIR/debug/mulearn-worker"
extra=()
[[ "${JOBPARITY_SELF_TEST:-}" == 1 ]] && extra+=(--self-test)
[[ -n "${JOBPARITY_ONLY:-}" ]] && extra+=(--only "$JOBPARITY_ONLY")

exec 9>/mnt/storage/mulearn-rs/quiet.lock
flock -s 9
(cd "$ws" && CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" CARGO_INCREMENTAL=0 cargo build -q -p worker --bin mulearn-worker)

status=0
for seed in "${seeds[@]}"; do
    (cd "$ws" && python3 -m tools.jobparity.run --seed "$seed" "${extra[@]}") || status=1
done
exit "$status"
