# 0032: Short live status, and chat bubbles that appear once

Date: 18 Dec 2026. Status: accepted.

## Context
On a long planner run the live line showed the model's own sentence ("Brand add ho gaya. Ab
Acme ke…"). That line stayed up for minutes while later tools ran, because each tool event
kept the old narration as `activity` and the apps preferred `activity` over the current tool.
The owner read the sentence as "done" and waited for a final message that had not been sent.

A second glitch: a long acknowledgement or reply was streamed into a draft bubble, cleared when
a tool call started (`ResetDraft`), then posted again as the saved message. The bubble appeared,
vanished, and came back. On the phone app the saved row also faded in from opacity 0 because its
key changed from `draft` to the message id.

## Decision
- The live line is a 2–4 word action label for the step running now (`Adding Acme`,
  `Checking Instagram`, `Updating planner`). Model prose never goes on that line.
- Every tool event updates both `status` and `activity` to that label, so the line stays in
  sync with the tool that is actually running.
- Work-round text is not painted into the chat while the model is still writing. The
  acknowledgement and the final reply are posted once, as saved messages.
- Clients ignore sentence-like activity, keep a leftover draft until the saved message
  replaces it, reuse the draft row for that message, and do not run two message fetches for
  the same chat at once.

## Consequences
The owner always sees what is running, and a delivered message stays on screen. The final
reply no longer types itself out in the bubble; it arrives whole when the round finishes.
