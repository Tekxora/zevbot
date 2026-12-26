# 0006: Conversation continuity across model changes

SQLite chat messages form the portable conversation for every bot. Changing a harness or model starts a fresh harness session and supplies its completed conversation, including choice cards and user replies, together with the current memory files. Pending prompts remain in the existing queue. Existing sessions created before this handoff support are restarted once.

Normal turns continue the harness session. Missing-session recovery uses the same handoff. A completed session from an older running configuration cannot overwrite a newer model selection.

Conversation text is sent without a fixed message-count cutoff. Large histories are saved as a complete JSON handoff file and the agent is instructed to read it before answering, avoiding CLI argument limits. Provider context limits and an agent's file-reading behavior still apply.
