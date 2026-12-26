"""Wave 5a donations (`dn:`): `/api/v1/donate/` on both servers, only requests answered before any Razorpay call.

Django's Razorpay client has a fixed origin, so every request here is one Django answers without it, as its views
read: an order or subscription body its serializer refuses (`refused` checks each one before it is sent), a
verify whose signature is not the HMAC of its ids under the test secret (`c_common.unsigned`), and bank transfers
(no Razorpay call on either server). Valid order and subscription bodies and valid signatures are never sent.

Every request comes from its own client address (`c_common.client`): Rust limits each route per address. The setup
adds one donor (fixed id, marked email, legacy columns filled, two fields empty) in both copies for the bank
transfer of a known donor. Rows (`dn`): the marked donors and their donations, and both tables' counts. The last
request removes the seed's donations and donors from both copies.
"""

from __future__ import annotations

import re

from ..core import sql
from .c_common import SYSTEM_ADMIN, WHEN, adder, burst, chain, client, fixed, forget, insert, mark, unsigned

BASE = "/api/v1/donate/"
FIELDS = {"amount", "currency", "name", "donation_name", "email", "phone_number", "pan_number", "address",
          "company", "donation_type", "is_organisation"}
TYPES = ("one-time", "monthly", "yearly")
EMAIL = re.compile(r"[a-z0-9._+-]+@[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]{2,}")
AMOUNT = re.compile(r"-?[0-9]{1,10}(\.[0-9]{1,2})?")
BOOLEAN = {True, False, "true", "false", "True", "False", "1", "0", 1, 0, "yes", "no", "on", "off"}


def email(seed: int, who: str) -> str:
    return f"w5c{seed}-{who}@donate.parity.example"


def refused(body: dict, recurring: bool) -> bool:
    """True only when Django's `OrderSerializer`/`SubscriptionSerializer` (with the project's strict-field patch)
    surely refuses `body`, so Django answers before its Razorpay client is reached. Errs on the side of False."""
    if set(body) - FIELDS:
        return True
    if any(not str(body.get(k, "")).strip() for k in ("amount", "name", "email")):
        return True
    if recurring and "donation_type" not in body:
        return True
    if not EMAIL.fullmatch(str(body["email"])) or len(str(body["name"])) > 255 or len(str(body["email"])) > 254:
        return True
    if not AMOUNT.fullmatch(str(body["amount"])) or body.get("donation_type", "one-time") not in TYPES:
        return True
    return "is_organisation" in body and body["is_organisation"] not in BOOLEAN


def dn_fixtures(db: str, seed: int) -> dict:
    return {"donor": fixed(seed, "dn", "donor-old"), "old": email(seed, "old")}


def dn_setup(args, fx: dict, seed: int) -> None:
    m = mark(seed)
    fx["servers"] = (args.django, args.rust)
    insert(args, "donor", {"id": fx["donor"], "payment_id": f"w5c{seed}-legacy", "payment_method": "razorpay",
                           "amount": 1.0, "currency": "INR", "name": f"{m} Old Donor", "email": fx["old"],
                           "company": f"{m} Old Co", "phone_number": "", "pan_number": None,
                           "address": f"{m} old address", "is_organisation": 0, "created_by": SYSTEM_ADMIN,
                           "created_at": WHEN})


def dn_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    like = email(meta["seed"], "%")
    return sql(db, """SELECT 'donor', email, name, company, phone_number, pan_number, address, is_organisation,
                             created_by, payment_id, payment_method, amount, currency
                      FROM donor WHERE email LIKE %s""", like) + \
        sql(db, """SELECT 'donation', d.email, x.order_id, x.payment_id, x.payment_method, x.amount, x.currency,
                          x.donation_type, x.is_paid, x.donation_name, x.payment_status, x.reference_code, x.proof_url
                   FROM donation x JOIN donor d ON d.id = x.donor_id WHERE d.email LIKE %s""", like) + \
        sql(db, "SELECT 'count', (SELECT COUNT(*) FROM donor), (SELECT COUNT(*) FROM donation)")


def forget_dn(args, seed: int) -> None:
    like = email(seed, "%").replace("'", "")
    forget(args, f"DELETE x FROM donation x JOIN donor d ON d.id = x.donor_id WHERE d.email LIKE '{like}'",
           f"DELETE FROM donor WHERE email LIKE '{like}'")


def dn_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "dn:", BASE, fx, seed, check=("dn",))
    m, donor = mark(seed), {"name": f"{mark(seed)} Donor", "email": email(seed, "new")}

    def send(name, path, body, **kw):
        if path in ("order/", "subscription/create/") and not refused(body, path != "order/"):
            raise SystemExit(f"wave5c {name}: Django would pass this body to its Razorpay client")
        return add(name, "POST", path, None, body, client=client(seed, len(reqs) + 1), **kw)

    send("order empty", "order/", {})
    send("order bad amount and email", "order/", {"amount": "abc", "name": donor["name"], "email": "not-an-email"})
    send("order three decimals", "order/", {"amount": "10.125", **donor})
    send("order eleven whole digits", "order/", {"amount": "12345678901.50", **donor})
    send("order long name", "order/", {"amount": "100", "name": f"{m} " + "n" * 146})
    send("order unknown field", "order/", {"amount": "100", **donor, "coupon": "W5C"})
    send("order bad type and flag", "order/", {"amount": "100", **donor, "donation_type": "weekly",
                                               "is_organisation": "maybe"})
    send("order null and blank", "order/", {"amount": None, "name": "", "email": donor["email"], "currency": ""})
    send("subscription empty", "subscription/create/", {})
    send("subscription one-time", "subscription/create/", {"amount": "500", "name": donor["name"],
                                                           "donation_type": "one-time"})
    send("subscription long currency", "subscription/create/", {"amount": "500", "email": donor["email"],
                                                                "currency": "RUPEES-INR-X", "donation_type": "monthly"})
    send("subscription blank name", "subscription/create/", {"amount": "500", "name": " ", "email": "x@",
                                                             "donation_type": "yearly"})

    for path, ids in (("verify/", ("razorpay_order_id", "order")), ("subscription/verify/",
                                                                     ("razorpay_subscription_id", "sub"))):
        what = "verify" if path == "verify/" else "subscription verify"
        source, pay = f"{ids[1]}_W5C{seed}parity", f"pay_W5C{seed}parity"
        message = f"{source}|{pay}" if path == "verify/" else f"{pay}|{source}"
        triple = {ids[0]: source, "razorpay_payment_id": pay}
        send(f"{what} empty", path, {})
        send(f"{what} bad signature", path, {**triple, "razorpay_signature": unsigned(message)})
        send(f"{what} short signature", path, {**triple, "razorpay_signature": "0" * 10})
        send(f"{what} non-ascii signature", path, {**triple, "razorpay_signature": "é" * 64})

    bank = {"amount": "500000", "reference_code": f"W5C{seed}-REF-1", "donation_type": "one-time"}
    send("bank small amount", "bank-transfer/", {**bank, **donor, "amount": "499999.99"})
    send("bank missing reference", "bank-transfer/", {"amount": "600000", "name": donor["name"], "email": "x@y"})
    send("bank bad proof url", "bank-transfer/", {**bank, **donor, "proof_url": "not a url"})
    send("bank long name", "bank-transfer/", {**bank, "amount": "1000", "email": donor["email"],
                                              "name": f"{m} " + "n" * 146})
    send("bank unknown field", "bank-transfer/", {**bank, **donor, "currency": "INR"})
    send("bank new donor", "bank-transfer/", {**bank, **donor, "phone_number": "9000000001",
                                              "proof_url": "https://proof.parity.example/w5c.pdf"})
    send("bank known donor", "bank-transfer/", {**bank, "reference_code": f"W5C{seed}-REF-2", "amount": "750000.5",
                                                "name": f"{m} New Name", "email": fx["old"], "company": f"{m} New Co",
                                                "phone_number": "9000000002", "pan_number": "ABCDE1234F",
                                                "donation_name": f"{m} gift", "donation_type": "yearly"})
    sixth = send("bank sixth from one address", "bank-transfer/", {**bank, **donor, "amount": "10"})
    sixth["before"] = burst(fx, sixth, 5)
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_dn(args, seed))
    return reqs
