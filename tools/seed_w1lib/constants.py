"""Fixed values of the wave 1 layer: test handles, vocabularies, and the tables it writes.

seed_w1.py re-exports every name here, so `from seed_w1 import COUPONS` keeps working.
"""

COUPONS = [("W1-FREE-100", "ticket"), ("W1-STUDENT", "ticket")]  # user_coupon_link.coupon is varchar(15)
DUP_COLLEGE_CODE = "CE0003"
GRANT_ONLY_REASON = "w1: grant without the Mentor role"
NEW_IG = ("Hardware Hacking", "HW", "maker")  # the one IG with leads, thinktank and a sponsor
# Never "BC IGLead": role titles are unique case-insensitively, and a test creates "bc IGLead".
LEAD_ROLES = [("Associate", 3), ("IG Lead", 3), ("AI IGLead", 3), ("WEB IGLead", 2), ("CLOUD IGLead", 2),
              ("AI CampusIGLead", 2), ("WEB CampusIGLead", 2)]
APP_SETTINGS = [("app_android_min_version", "1.2.0"), ("app_android_latest_version", "1.3.3"),
                ("app_android_store_url", "https://play.google.com/store/apps/details?id=org.mulearn.app"),
                ("app_ios_min_version", ""), ("app_ios_latest_version", "1.3.3")]  # no app_ios_store_url row
STATUSES = ["draft", "pending_campus_approval", "pending_approval", "pending_mentor_approval", "published",
            "ongoing", "completed", "cancelled", "rejected"]
EVENT_TYPES = ["hackathon", "workshop", "webinar", "seminar", "bootcamp", "meetup", "conference", "competition",
               "ideathon", "cultural_event", "sports_event", "community_event", "expo", "networking_event",
               "tech_talk", "others"]
TOPICS = ["Open Source Sprint", "Builder's Night", "Café Code", "GenAI Jam", "Rust for Beginners", "Design Crit",
          "Cloud Clinic", "Résumé Review", "CTF Warm-up", "IoT Garage", "Product Teardown", "Data Storytelling"]
TAGS = ["ai", "open-source", "git", "web", "mobile", "iot", "design", "career", "cloud", "security", "data",
        "community"]
CITIES = ["Kochi", "Thiruvananthapuram", "Kozhikode", "Thrissur", "Bengaluru", "Chennai"]
JOB_STATUSES = ["Active", "Draft", "Closed", "Expired", "Pending Approval", "Needs Revision", "Rejected"]
SESSION_STATUSES = ["REQUESTED", "PENDING_APPROVAL", "SCHEDULED", "COMPLETED", "CANCELLED", "REJECTED"]
SESSION_TYPE = {"IG_MENTOR": "ig_session", "CAMPUS_MENTOR": "campus_session", "COMPANY_MENTOR": "company_session"}

TOP100_PROPOSAL = "#thc-realworld-problem-proposal"  # the hashtag top100/leaderboard requires
SHOWCASE = ["w1-upcoming-featured", "w1-ongoing", "w1-published-ongoing", "w1-published-past", "w1-completed",
            "w1-campus", "w1-ig", "w1-campus-ig", "w1-company", "w1-draft", "w1-pending-campus-approval",
            "w1-pending-approval", "w1-pending-mentor-approval", "w1-cancelled", "w1-rejected", "w1-deleted",
            "w1-min-karma-zero", "w1-maker-cluster", "w1-partner"]

# Emptied, then rewritten (or left empty: their dev rows point at rows seed.py removed).
TABLES = ["events_connection", "events_interest", "events_log", "event_tag_link", "company_collaboration",
          "categories", "media_attachment", "media_asset", "user_job_application", "company_job_applications",
          "company_job_rules", "company_jobs", "hiring", "college", "user_circle_link", "circle_meeting_log",
          "learning_circle", "ig_community_partner_link", "community_partner", "campus_social_link",
          "campus_ig_chapter", "impact_project_link", "impact_project_user_link", "impact_project",
          "ig_media_content_link", "media_content", "user_coupon_link"]
# seed.py's tables this adds rows to (never deletes or updates).
ADDED = ["role", "user_role_link", "interest_group", "user_ig_link", "user_organization_link", "user_mentor",
         "mentor_application", "mentor_scope_grant", "mentorship_session", "mentorship_session_user_link",
         "events", "task_list", "karma_activity_log"]

# task_list columns, shared by the event tasks and the TOP100 board (which adds "event").
TASK_COLS = ["id", "hashtag", "discord_link", "title", "description", "karma", "channel_id", "type_id",
             "level_id", "ig_id", "active", "variable_karma", "usage_count", "updated_by", "updated_at",
             "created_by", "created_at", "is_deleted", "event_id", "status", "approval_status"]
