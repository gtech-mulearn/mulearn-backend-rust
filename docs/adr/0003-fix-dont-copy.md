# 0003. Fix Django's bugs during the port, log each one, never copy them silently

- Status: Accepted
- Date: 2026-12-16
- Deciders: product owner ("dev has so many imperfections, the migration should fix them as well")

## Context

Reading Django's code route by route finds bugs that tests never caught. Wave 0 alone found 22 latent bugs:
- crashes (500s) for users without a wallet or settings row;
- wrong results, such as rejected karma on the monthly board and the wrong "top college";
- races, such as a social-link award that could be paid twice;
- whole-table scans on every profile view;
- several security flaws.

Copying them would make parity easy and the migration pointless.

## Decision

- Each bug found in a route being ported is fixed in Rust.
- Each fix is logged as a numbered latent bug (`B1`…, `W1-B1`…), with where it is on `dev`, its effect and the fix. The list is in the wave's slice document; security flaws are named only by number there, with details in the confidential blueprint.
- The parity harness knows every fix by name. A difference is classed INTENDED only when a rule for that fix checks the data behind it (for example, by recomputing the monthly totals in SQL). Any other difference is a REGRESSION.
- Fixes that change what users see need the product owner's sign-off (see ADRs 0011–0016).

## Consequences

- A route served by Rust is more correct than the same route on Django. During the cutover, users may see a different, correct answer when a route moves.
- Bugs that Django still has are recorded, so they can be fixed in Django too when it matters before the route moves. Security flaws should be.
- Parity rules take work: wave 0 has 15 rules.

## Alternatives considered

- **Port bug for bug, fix afterwards.** Parity would be trivial, but the fixes would need a second migration of each route, and security flaws would ship again.
- **Fix silently.** Reviewers could not tell a fix from a regression.
