"""Wave 5a donate (`dn:`) rules. Each explains a whole request; codes are the ids of
`docs/modules/donate/README.md` (W5-DON-*), sensitive ones named by number and the rule Rust enforces.

- W5-DON-6 `column_width`: a refused body with a name or currency past the donor column: Rust's errors are Django's
  plus that field's "no more than {width} characters" (name 100, currency 10); no row changed.
- W5-DON-8 `recurring_type`: a subscription naming `one-time` beside another refused field: Rust's errors are
  Django's plus `donation_type` "\"one-time\" is not a valid choice."; no row changed.
- W5-DON-13 `verify_failure`: `verify/` with a signature that is not ASCII: Django's 500, Rust's 400 "Payment
  Verification Failed"; no row changed.
- W5-DON-6 `new_donor`: a valid bank transfer from a new email: Django's 400 "Error processing bank transfer." with
  nothing stored (its donor insert leaves the table's legacy `NOT NULL` columns out); Rust's answer as Django words
  a stored pledge, one donor (the legacy columns filled, `created_by` the system admin) and one donation
  ('PENDING_VERIFICATION', unpaid, `bank_transfer`, the reference and proof sent), from the counts Django's copy
  holds.
- W5-DON-2 `known_donor`: a valid bank transfer from the setup's donor, under the rule that a field of an existing
  donor is written only while it is empty: the same answer, donation and counts (the copies alike but for the
  seed's marked rows); the donor rows differ in name and company only, Rust's holding the stored ones; both hold
  the sent phone and PAN (empty before).
- W5-DON-3 `per_address`: the sixth bank transfer from one address within the minute, under Rust's per-address
  limit: Rust's 429; no row changed.
"""

from __future__ import annotations

from ..core import sql
from ..wave4.rules_answers import body, delta, django_failed, rows_of, says
from .c_common import SYSTEM_ADMIN
from .c_donate import email

BANK_SMALL = "Bank transfer is only available for amounts >= ₹5,00,000"
WIDTH = {"dn:order long name": ("name", 100), "dn:subscription long currency": ("currency", 10),
         "dn:bank long name": ("name", 100)}
PENDING = "PENDING_VERIFICATION"
SUBMITTED = "Bank transfer donation submitted for verification."
DONOR = {"email": 1, "name": 2, "company": 3, "phone_number": 4, "pan_number": 5}  # columns of a `donor` row


def message(res: dict) -> dict:
    j = res["json"]
    m = j.get("message") if isinstance(j, dict) else None
    return m if isinstance(m, dict) else {}


def no_rows(diffs: list[dict]) -> bool:
    return not any(d["path"].startswith("<rows:") for d in diffs)


def refusals(dj: dict, rs: dict, diffs: list[dict]) -> tuple[dict, dict] | None:
    """Both messages of two 400s that changed no row."""
    if dj["status"] != 400 or rs["status"] != 400 or not no_rows(diffs):
        return None
    return message(dj), message(rs)


def column_width(req, dj, rs, diffs, ctx):
    got, both = WIDTH.get(req["name"]), refusals(dj, rs, diffs)
    if not got or not both:
        return None
    (field, width), (mdj, mrs) = got, both
    sent = str(req["body"].get(field, ""))
    if len(sent) <= width or field in mdj or mrs.get(field) != [f"Ensure this field has no more than {width} characters."]:
        return None
    if {k: v for k, v in mrs.items() if k != field} != mdj:
        return None
    return f"`{field}` of {len(sent)} characters: Rust holds it to the donor column ({width})"


def recurring_type(req, dj, rs, diffs, ctx):
    both = refusals(dj, rs, diffs)
    if req["name"] != "dn:subscription one-time" or not both or req["body"].get("donation_type") != "one-time":
        return None
    mdj, mrs = both
    if "donation_type" in mdj or mrs != {**mdj, "donation_type": ['"one-time" is not a valid choice.']}:
        return None
    return "a subscription is monthly or yearly: Rust also refuses `one-time`"


def verify_failure(req, dj, rs, diffs, ctx):
    sig = str((req.get("body") or {}).get("razorpay_signature", ""))
    if req["name"] != "dn:verify non-ascii signature" or sig.isascii() or not no_rows(diffs):
        return None
    if not django_failed(dj) or not says(rs, 400, "Payment Verification Failed"):
        return None
    return "a signature that is not ASCII: Django's 500, Rust's fixed 400 text"


def stored_answer(req: dict, res: dict) -> bool:
    sent = req["body"]
    return res["status"] == 200 and body(res) == {"reference_code": sent["reference_code"],
                                                 "amount": float(sent["amount"]), "status": PENDING,
                                                 "message": SUBMITTED}


def donation_ok(row: list, sent: dict) -> bool:
    """A `donation` row of the pledge `sent`: no order or payment id, unpaid, pending, the reference and proof."""
    return (row[1] == sent["email"] and row[2:5] == ["NULL", "NULL", "bank_transfer"]
            and abs(float(row[5]) - float(sent["amount"])) < 0.005 and row[6] == "INR"
            and row[7] == sent.get("donation_type", "one-time") and row[8] == "0"
            and row[10:13] == [PENDING, sent["reference_code"], sent.get("proof_url", "NULL")])


def counted(c: dict, donors: int, donations: int) -> bool:
    added, removed = rows_of(c, "count")
    if not added and not removed:
        return donors == donations == 0
    return (len(added) == len(removed) == 1 and int(added[0][1]) - int(removed[0][1]) == donors
            and int(added[0][2]) - int(removed[0][2]) == donations)


def unmarked_alike(ctx: dict, seed: int) -> bool:
    """Both copies hold the same donors and donations but the seed's marked ones (which the rows compare)."""
    like = email(seed, "%")
    query = """SELECT (SELECT COUNT(*) FROM donor WHERE email NOT LIKE %s),
                      (SELECT COUNT(*) FROM donation x JOIN donor d ON d.id = x.donor_id WHERE d.email NOT LIKE %s)"""
    return sql(ctx["args"].dj_db, query, like, like) == sql(ctx["args"].rs_db, query, like, like)


def new_donor(req, dj, rs, diffs, ctx):
    got, sent = delta(diffs, "dn"), req.get("body") or {}
    if req["name"] != "dn:bank new donor" or not got:
        return None
    cdj, crs = got
    if not says(dj, 400, "Error processing bank transfer.") or cdj["added"] or cdj["removed"]:
        return None
    (donors, gone), (gifts, lost) = rows_of(crs, "donor"), rows_of(crs, "donation")
    if not stored_answer(req, rs) or gone or lost or len(donors) != 1 or len(gifts) != 1 or not counted(crs, 1, 1):
        return None
    now = sql(ctx["args"].dj_db, "SELECT (SELECT COUNT(*) FROM donor), (SELECT COUNT(*) FROM donation)")[0]
    if rows_of(crs, "count")[1][0][1:] != now:
        return None  # the copies held the same donors and donations before
    d = donors[0]
    if d[1:3] != [sent["email"], sent["name"]] or d[8] != SYSTEM_ADMIN or d[9:11] != ["", "bank_transfer"] \
            or d[12] != "INR" or abs(float(d[11]) - float(sent["amount"])) >= 0.005 or not donation_ok(gifts[0], sent):
        return None
    return "a new donor: Rust fills the table's legacy columns and stores the pledge; Django's insert failed"


def known_donor(req, dj, rs, diffs, ctx):
    got, sent = delta(diffs, "dn"), req.get("body") or {}
    if req["name"] != "dn:bank known donor" or not got or not no_rows([d for d in diffs if d["path"] != "<rows:dn>"]):
        return None
    cdj, crs = got
    if not stored_answer(req, dj) or not stored_answer(req, rs):
        return None
    if rows_of(cdj, "donation") != rows_of(crs, "donation") or len(rows_of(crs, "donation")[0]) != 1:
        return None
    if not donation_ok(rows_of(crs, "donation")[0][0], sent) or not counted(cdj, 0, 1) or not counted(crs, 0, 1) \
            or not unmarked_alike(ctx, req["meta"]["seed"]):
        return None
    (ndj, odj), (nrs, ors) = rows_of(cdj, "donor"), rows_of(crs, "donor")
    if len(ndj) != 1 or len(nrs) != 1 or odj != ors or len(odj) != 1:
        return None
    old, a, b = odj[0], ndj[0], nrs[0]
    sent_cols = {DONOR[k]: sent[k] for k in ("name", "company", "phone_number", "pan_number")}
    if any(a[i] != v for i, v in sent_cols.items()):
        return None  # Django's row: the values sent
    if b[DONOR["name"]] != old[DONOR["name"]] or b[DONOR["company"]] != old[DONOR["company"]]:
        return None  # Rust's row: the stored name and company
    if old[DONOR["phone_number"]] not in ("", "NULL") or old[DONOR["pan_number"]] not in ("", "NULL") \
            or b[DONOR["phone_number"]] != sent["phone_number"] or b[DONOR["pan_number"]] != sent["pan_number"]:
        return None  # both rows: the sent phone and PAN, empty before
    keep = [i for i in range(len(a)) if i not in (DONOR["name"], DONOR["company"])]
    if [a[i] for i in keep] != [b[i] for i in keep]:
        return None
    return "a known donor: Rust wrote only its empty fields (phone, PAN)"


def per_address(req, dj, rs, diffs, ctx):
    if req["name"] != "dn:bank sixth from one address" or not req.get("before") or not no_rows(diffs):
        return None
    if rs["status"] != 429 or dj["status"] != 400 or message(dj).get("amount") != [BANK_SMALL]:
        return None
    return "the sixth bank transfer from one address in a minute: Rust's per-address limit"


RULES = [
    ("W5-DON-6", column_width),
    ("W5-DON-8", recurring_type),
    ("W5-DON-13", verify_failure),
    ("W5-DON-6", new_donor),
    ("W5-DON-2", known_donor),
    ("W5-DON-3", per_address),
]
