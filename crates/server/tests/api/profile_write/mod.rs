//! The profile write routes. Each test writes to its own user (offsets 500+
//! of the public users), far from the users the read tests look at.

mod account;
mod interest_groups;
mod socials_and_covers;

const P: &str = "dashboard/profile";

fn mentions(res: &crate::common::Res, text: &str) -> bool {
    res.json.to_string().contains(text)
}
