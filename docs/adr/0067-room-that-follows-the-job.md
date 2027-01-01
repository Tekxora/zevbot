# ADR 0067: Room that follows the job

## Context

ADR 0066 folded older steps once a session had read 150,000 tokens. A video edit needed more than
that at once: its script, its scene code and its brief. On one evening it was folded 19 times in
22 minutes. Every fold dropped the files, the bot read them again, filled up and was folded again.
2.5 million new tokens went by and no scene was written, until the usage limit ended it. After the
limit came back the bot started from the chat alone and read everything once more.

Three faults made it worse. The summary was told that the task was the line about what teammates
are doing. An earlier summary was cut to 1,200 characters inside the next one. And the code took
Claude's window to be 200,000 tokens, while sessions had already read 424,000.

## Decision

- **No limit ends or stalls a job.** The size at which steps are folded belongs to the run
  (`room.rs`). It starts at 300,000 read tokens, or 78 % of a smaller window. A fold must buy at
  least 25 rounds of work; when it did not, the size grows by half, up to what the model holds.
- The window comes from the program itself once a session reported it.
- A request refused as too long is folded and sent again. It does not end the run.
- **A fold keeps the open files**: the newest reading of each file that has not changed since, up
  to two fifths of the room. The earlier summary goes into the next one whole.
- The summary gets the real task, and the bot is told to go on with the next step.
- **After a usage limit a run goes on with its own steps**, kept in the bot's folder (mode 600)
  until then. Stop deletes them.
- Reading something new is never refused. Only the same read, repeated many times with no change in
  between, is.
- Twenty failed actions in a row, not eight, pause a run.
- The owner hears of a limit once per pause.
- Long videos made with code: read the kit once, reuse it, save scene by scene, check the finished
  file once. Bots hand each other whole jobs, without extra approval rounds.

## Consequences

A replay of that evening's files, sizes and commands runs 600 rounds with at most 24 folds and
keeps every file through each of them. One round of a very large job reads more cached tokens than
before; a fold costs more than that saves when it comes too often.

## Waiting for a job (added 1 January 2027)

The first video made this way was written in 35 minutes. Then the bot asked about its GPU render
every two seconds, was told by the stall check that "no file has changed", stopped three healthy
jobs and wrote to the owner that the GPU had hung for six hours. It had run for eight minutes.

- A status call says how long the job and its present step have run, and that nothing is wrong.
- A second status call soon after the first waits up to four minutes by itself.
- Ending a GPU job that works normally needs `sure`.
- Waiting for a running job is no stall, and no blocker to send to the owner.
- A GPU command past its time goes on while it still writes files or output.
- At most four 3D renders run at once on the GPU. Eight overloaded it and froze three of
  every eight seconds; `video_inspect` now names a picture that stops again and again.
- Pictures, video and sound are packed without compression.
