# 0060: Updates, a star, and the maker's products

Status: accepted.

## Decision

- **Updates are GitHub releases.** botd asks GitHub twice a day which release is the newest; the question says nothing about the installation. The owner reads the notes and starts the update. Bots cannot.
- **Build beside, then replace.** The release is built in the data folder and must report its version. Then ZevBot waits for the bots, copies the database, moves the source forward (`--ff-only`) and swaps the programs. Changed sources are never overwritten.
- **One question about a star.** After three days, two bots of the owner's own and twenty answers. "Later" asks once more after two weeks; the other answers end it. Nothing depends on the answer and nobody is told.
- **The maker's products** are a short list in `web/about.js`, below the menu. The owner can hide them, or switch them off with `ZEV_SHOW_PRODUCTS=off`.

## Consequences

Who controls the repository controls what an update installs. Protect that account with two-factor login, and publish releases only from reviewed code.
