"""A/B parity for the worker's jobs (wave 5c): each job runs on two fresh copies of the same data,
Django's task on `mu_jobs_dj` and the Rust worker on `mu_jobs_rs`, and what each changed is compared
table by table. `scripts/job_parity.sh` drives both sets: the scheduled jobs (`run.py`, `mulearn-worker
run <job>`) and the queue-served jobs (`run_y.py`, a worker per job sent Django's message on a private
queue, every outside service a local fake whose calls and mail are compared too).

| Module | Holds |
|---|---|
| `db` | the local MySQL and Redis access, the clone and the table snapshots |
| `seed` | the SQL layer that gives every scheduled job work, relative to now and varied by seed |
| `jobs` | each scheduled job: Django's task, the Rust job, the tables it writes and how rows pair up |
| `diff` | a job's change on one copy, and the comparison of the two changes |
| `rules` | the intended differences of the scheduled jobs, one per logged number |
| `sides` | the Django driver process and the Rust worker runs |
| `run` | the scheduled set's orchestration and report |
| `seed_y`, `jobs_y`, `rules_y` | the same for the queue-served jobs and the two Rust-only mails |
| `fakes` | the local SMTP sinks and the Discord, FCM and image fake on 127.0.0.1:8199 |
| `served` | the Rust side of a queue-served job: a worker started for it, run until idle |
| `run_y` | the queue-served set's orchestration and report |
"""
