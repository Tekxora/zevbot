# 0027: ZevBot first, and a ledger for work one Bot hands to another

Date: 16 Dec 2026. Status: proposed.

## Decision
- Every `ask` from one Bot to a teammate is recorded in a `delegations` table: who asked, who
  has it, the task, its status (`queued`, `running`, `done`, `failed`, `stopped`), the first
  line of the answer and when it moved. `GET /api/delegations?from=` lists the newest 40, and
  each change sends a `delegation` event.
- The asker's chat gets one card (message role `task`) when the work is handed over. The same
  card changes in place as the teammate starts, finishes, fails or is stopped, so the owner sees
  the result the moment the teammate is done, without waiting for the asker's next model run.
  Only the finished card sends a phone notification.
- The teammate's reply still reaches the asker, now at the front of its queue, with a note that
  the owner already saw the card. The asker adds only what matters beyond it, or stays quiet.
- The asker's system prompt lists its own hand-offs from the last 24 hours with their status,
  so it never reports a finished task as still running.
- On restart, open hand-offs whose teammate message is gone or done are closed as `stopped`.
  Pressing Stop on a teammate closes the hand-offs it drops. Work the owner gives a teammate in
  its own chat is not a hand-off and never reports back to the primary Bot.
- Web: the primary Bot leads the list as a larger card with "N tasks with the team"; every other
  Bot sits in a Team fold that remembers whether it is open, shows how many are working, and
  opens while searching. On wide screens a work panel beside the primary Bot's chat lists what
  it handed out and what the owner gave teammates directly. Phones stay list-first.
- App: the same lead card, Team fold and hand-off card.

## Why
The owner talks to the primary Bot most of the time and lets it run the team. Before this, a
teammate's answer waited at the back of the primary Bot's queue and needed a whole model run
before the owner heard about it, so finished work was reported late or not at all.
