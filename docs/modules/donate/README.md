# Donations (`crates/donate`)

The marketing site's donation flow: a one-time Razorpay order, a monthly or yearly Razorpay subscription, their verifies (which store the donation and answer the receipt PDF), and bank transfer pledges of ₹5,00,000 or more. Donors do not log in. The crate ports `api/donate/` (wave 5).

## Routes

Every path is under `/api/v1/donate/`. Every route is public (no token is read) and limited per client address.

| Method | Path | Django view | Answer | Limit |
|---|---|---|---|---|
| POST | `order/` | `RazorPayOrderAPI` | the Razorpay order | 10 a minute |
| POST | `verify/` | `RazorPayVerification` | the receipt fields, `invoice_pdf` (base64), `invoice_number` | 30 a minute |
| POST | `subscription/create/` | `RazorPaySubscriptionAPI` | `{subscription_id, plan_id, status, short_url, amount, currency, donation_type}` | 10 a minute |
| POST | `subscription/verify/` | `RazorPaySubscriptionVerification` | as `verify/`, with `subscription_id`, `Donation_Type`, `Status` | 30 a minute |
| POST | `bank-transfer/` | `BankTransferAPI` | `{reference_code, amount, status, message}` | 5 a minute |

Limits are scaled by `MULEARN_RS_THROTTLE_FACTOR`; past one the answer is 429 (W5-DON-3). Other methods answer 405.

## Behaviour

### Forms

- Strict JSON or form bodies; unknown fields are refused first. Donor fields are held to the `donor` columns: `name`, `company` and `donation_name` 100, `email` 200 (and a valid address), `phone_number` 20, `pan_number` 10, `address` 16,383, `currency` 10 (default `INR`) (W5-DON-6).
- `amount` is DRF's `DecimalField(12, 2)` with its messages, turned into exact paise (₹1.15 is 115 paise, W5-DON-5). `order/` takes `donation_type` `one-time`, `monthly` or `yearly`; `subscription/create/` takes `monthly` or `yearly` only ("\"one-time\" is not a valid choice.", W5-DON-8). `bank-transfer/` needs ₹5,00,000 or more, a `reference_code` (50) and an `http(s)` `proof_url` (2,000).

### Razorpay

- Every call goes through `core.http` (timeouts) to `MULEARN_RS_RAZORPAY_BASE_URL` with the `RAZORPAY_ID` and `RAZORPAY_SECRET` keys; unset keys fail every call, logged (W5-DON-4). On `order/` and `subscription/create/` a refusal Razorpay explains (`BAD_REQUEST_ERROR`) answers its description, as Django did, and any other failure "Error creating order." or "Error creating subscription.". Every failure of `verify/` is "Payment Verification Failed"; `subscription/verify/` keeps Django's "Subscription Payment Verification Failed" (signature) and "Error verifying subscription." (the rest). Causes are logged, never answered (W5-DON-13).
- The order carries the donor fields, `donation_type`, `amount` and `donation_name` in its notes (W5-DON-7); the subscription's plan is "µLearn {Monthly|Yearly} Donation - ₹{rupees}", 12 monthly or 5 yearly charges.

### Verify

- `verify/` checks the HMAC-SHA256 signature of `order_id|payment_id` in constant time, fetches the payment (which must belong to that order) and the order; the order's notes must carry a valid `donation_type` (W5-DON-1). `subscription/verify/` checks `payment_id|subscription_id` (a signature that is not ASCII is "Error verifying subscription.", as in Django), fetches the subscription and the payment, and stores the payment's amount (W5-DON-9). Ids that are not 1 to 100 letters, digits or `_` are refused before any Razorpay call.
- The donor and the donation are written in one transaction before the receipt is drawn (W5-DON-6). One donation per payment id (`uq_donation_payment_id`): a replay, or the loser of two racing verifies, answers the stored donation's receipt (same invoice number, from its `created_at`) and writes and mails nothing (W5-DON-1).
- The donor is the oldest whose email equals the given one, case aside, locked `FOR UPDATE`; only its empty fields are filled (W5-DON-2). A new donor also gets the table's four legacy `NOT NULL` columns from its first payment, and `created_by` is `SYSTEM_ADMIN_ID` (unset: the route's failure text, logged).
- The receipt is Django's one-page PDF (discovery B §6) drawn by `platform::pdf`: invoice number `MUL<YYYYmmddHHMMSS>` and date in UTC (W5-DON-14), the donor and amount from the notes and the stored row, the amount in Indian-system words, Django's remarks. Its mail is a job for the wave 5 Rust worker, queued after the commit on the `mulearn-rs` list: `mulearn_rs.donate.send_receipt_mail`, arguments `[donation_id, kind, email, invoice_number, invoice_pdf_base64]`, `kind` `one-time` or `recurring`, arguments hidden from display copies. A replay queues nothing.

### Bank transfer

- One INSERT with `payment_status` 'PENDING_VERIFICATION', `is_paid` 0 and `payment_method` 'bank_transfer' (W5-DON-11); the donor rule is the verify's. No Razorpay call and no mail, as in Django; nothing lists or reviews pledges yet (W5-DON-12).

## Roles

None: every route is public. The per-address limits stand in for access control.

## Data

Writes `donor` and `donation`. Reads nothing else.

## Differences from Django

| Bug | Change |
|---|---|
| W5-DON-1 | Fixed: one donation per payment id; a replay answers the stored receipt and writes or mails nothing; the order's notes must carry `donation_type` |
| W5-DON-2 | Fixed: an existing donor's non-empty fields are never overwritten by these routes |
| W5-DON-3 | Fixed: per-address limits on all five routes |
| W5-DON-4 | Fixed: Razorpay through `core.http` with timeouts; the receipt mail after the commit, off the request |
| W5-DON-5 | Exact paise from the decimal amount |
| W5-DON-6 | Fields validated to the donor column widths; donor and donation in one transaction before the receipt; legacy donor columns filled |
| W5-DON-7 | `donation_name` carried in the notes and stored |
| W5-DON-8 | Subscriptions take `monthly` or `yearly` only |
| W5-DON-9 | The subscription donation stores the payment's amount |
| W5-DON-10 | Not built: later recurring charges still leave no row (owner decision) |
| W5-DON-11 | Bank transfers are one INSERT, 'PENDING_VERIFICATION' |
| W5-DON-12 | Not built: pledges are stored as before (owner decision) |
| W5-DON-13 | Razorpay outages and malformed signatures answer the fixed 400 texts, logged |
| W5-DON-14 | Kept: the invoice number format and its not being stored |

Other small changes: the receipt and answer take the donor from the payment's notes, never from a stored donor row; `proof_url` takes `http(s)` only; a company's address on the receipt is placed below the company name instead of over it; the ₹ sign is drawn as "Rs." (the standard fonts have no ₹); a recurring payment with no method shows "N/A".

## Tests

Unit tests, a property test of the amount parser and doctests in `crates/donate`; the PDF writer's structure tests in `crates/platform/src/pdf/tests.rs`; API tests in `crates/server/tests/api/donate/` against a local fake Razorpay (orders, verifies, replays, refusals, outages, donor filling, bank transfers, the five limits, worker jobs). Hand mutants: `/mnt/storage/mulearn-rs/mutants/w5_donate.py`.
