# 0048. Phone notifications without a push service

Date: 2026-12-24

## Decision

The Android app keeps its own connection to the ZevBot server in a foreground service and writes the
notifications itself. No Firebase or other push service is used.

- After every reconnect it asks `GET /api/notifications?after=<last id>`, so a message sent while
  the phone was offline still arrives. The last id is kept on disk.
- A 15 minute alarm that also fires in Doze starts the service again if Android stopped it.
- A message shows in full with its picture, and has Reply and Mark as read.
- The app asks once to be left out of battery saving; without that some phones stop the service.
