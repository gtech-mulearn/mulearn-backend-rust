"""The jobs compared, in the order both copies run them: Django's task, the Rust job, and the tables
each writes (the diff reads only these; a checksum of every table catches a job writing elsewhere).

`pair` names, per table, the columns that pair rows a job added on the two copies (generated ids
differ); a table without one pairs on every column but the masked ones. `mask` lists columns whose
values are generated on each copy and never compared.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from datetime import date, timedelta

NOTE = ("notification",)
PAIR = {
    "notification": ("user_id", "title", "entity_id"),
    "intern_history": ("entity_id", "action"),
    "system_action_log": ("subject_user_id", "action_type"),
    "user_achievements_log": ("user_id", "achievement_id"),
    "achievement_audit_log": ("user_id", "achievement_id", "action"),
    "achievement_eligibility_grant": ("user_id", "achievement_id"),
    "push_delivery_log": ("user_id", "dedupe_key", "status"),
}
MASK = {"notification": ("batch_id",)}


@dataclass(frozen=True)
class Job:
    key: str
    task: str
    tables: tuple[str, ...]
    serve: bool = False          # Rust side: a broker message to a serving worker, not `run`
    kwargs: dict = field(default_factory=dict)

    @property
    def module(self) -> str:
        return self.task.rsplit(".", 1)[0]


def bulk_kwargs(today: date) -> dict:
    """bulk_check_and_issue_achievements over the last 7 days (today included), by the system user."""
    return {"date_from_str": (today - timedelta(days=6)).isoformat(), "date_to_str": today.isoformat(),
            "performed_by_id": "00000000-0000-4000-8000-000000000001"}


def jobs(today: date) -> list[Job]:
    return [
        Job("push_logs", "mu_celery.push_tasks.purge_push_logs", ("push_delivery_log",)),
        Job("alumni", "mu_celery.alumni_cron.update_alumni_status_cron", ("user_organization_link",)),
        Job("org_aggregates", "mu_celery.org_aggregates_cron.refresh_org_aggregates", ("organization",)),
        Job("circle_aggregates", "mu_celery.learning_circle_aggregates_cron.refresh_learning_circle_aggregates",
            ("learning_circle",)),
        Job("daily_status", "mu_celery.intern_cron.intern_daily_status_cron", ("user_intern_team_link",)),
        Job("tenure_end", "mu_celery.intern_cron.intern_tenure_end_cron",
            ("user_intern_team_link", "intern_history", *NOTE)),
        Job("task_deadlines", "mu_celery.intern_cron.intern_task_deadline_cron", ("intern_task",)),
        Job("review_window", "mu_celery.intern_cron.intern_monthly_review_window_cron", NOTE),
        Job("sessions", "mu_celery.mentor_tasks.transition_mentorship_session_statuses",
            ("mentorship_session", "mentorship_session_user_link")),
        Job("applications", "mu_celery.mentor_tasks.expire_stale_applications", ("mentor_application", *NOTE)),
        Job("grants", "mu_celery.mentor_tasks.expire_stale_grants",
            ("mentor_scope_grant", "mentor_application", "user_role_link", "user_ig_link", "user_settings",
             "system_action_log", *NOTE)),
        Job("stale_jobs", "mu_celery.company_tasks.expire_stale_jobs", ("company_jobs", *NOTE)),
        Job("events", "mu_celery.event_cron.transition_event_statuses_task", ("events",)),
        Job("media_cleanup", "mu_celery.media_cleanup.media_cleanup", ("media_asset",)),
        Job("bulk_achievements", "mu_celery.achievement_tasks.bulk_check_and_issue_achievements",
            ("user_achievements_log", "achievement_audit_log", "achievement_eligibility_grant", *NOTE),
            serve=True, kwargs=bulk_kwargs(today)),
    ]


# Not compared: they call the authserver (another service), so neither side can run them here.
SKIPPED = {
    "mu_celery.auth_token_cleanup_cron.clear_expired_auth_tokens": "calls the authserver",
    "mu_celery.auth_session_tasks.retry_pending_session_revocations": "calls the authserver",
}
