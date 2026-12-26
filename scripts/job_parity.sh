#!/usr/bin/env bash
# A/B parity for the worker's jobs (wave 5c): builds mulearn-worker, then for each seed clones mu_parity
# into mu_jobs_dj and mu_jobs_rs, plants the seed layer, runs every job on both (Django's task through
# manage.py's settings in the baseline checkout, then the Rust worker) and compares what each changed.
# Two sets, each its own run per seed: the scheduled jobs (tools.jobparity.run, `mulearn-worker run
# <job>`) and the queue-served jobs (tools.jobparity.run_y: a worker per job on a private queue, every
# outside service a local fake on 127.0.0.1:8197-8199). See tools/jobparity/__init__.py.
#
#   scripts/job_parity.sh [seed ...]          seeds default to 1 2
#   JOBPARITY_SET=queued scripts/job_parity.sh 1      scheduled, queued or all (the default)
#   JOBPARITY_SELF_TEST=1 scripts/job_parity.sh 1     corrupt the Rust copy: stale_jobs (scheduled) and
#                                                     activity (queued) must be REGRESSION
#   JOBPARITY_ONLY=events,alumni scripts/job_parity.sh 1
#
# Holds the shared quiet lock for the build and the runs, and the ports lock while the fakes are up.
# Needs the mulearn-mysql and mulearn-bench-redis containers, the Django venv
# (~/.cache/mulearn-rs/django-dev-venv) and _worktrees/be-wave4-baseline.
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

set_="${JOBPARITY_SET:-all}"
status=0
for seed in "${seeds[@]}"; do
    if [[ "$set_" == all || "$set_" == scheduled ]]; then
        (cd "$ws" && python3 -m tools.jobparity.run --seed "$seed" "${extra[@]}") || status=1
    fi
    if [[ "$set_" == all || "$set_" == queued ]]; then
        (cd "$ws" && flock /mnt/storage/mulearn-rs/ports.lock \
            python3 -m tools.jobparity.run_y --seed "$seed" "${extra[@]}") || status=1
    fi
done
exit "$status"
