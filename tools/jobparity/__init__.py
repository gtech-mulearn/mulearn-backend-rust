"""A/B parity for the scheduled jobs (wave 5c): each job runs on two fresh copies of the same data,
Django's task on `mu_jobs_dj` and `mulearn-worker run <job>` on `mu_jobs_rs`, and what each changed is
compared table by table. `scripts/job_parity.sh` drives it; `run.py` is the entry point.

| Module | Holds |
|---|---|
| `db` | the local MySQL and Redis access, the clone and the table snapshots |
| `seed` | the SQL layer that gives every job work, relative to now and varied by seed |
| `jobs` | each job: Django's task, the Rust job, the tables it writes and how rows pair up |
| `diff` | a job's change on one copy, and the comparison of the two changes |
| `rules` | the intended differences, one per logged number |
| `sides` | the Django driver process and the Rust worker runs |
| `run` | the orchestration and the report |
"""
