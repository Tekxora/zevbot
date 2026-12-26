# 0051. A push wakes the phone app

Date: 2026-12-24. Changes ADR 0048.

## Decision

The Android app registers with Play services for standard Web Push, signed with the server's own
VAPID key, the same way a browser does. There is no Firebase project. Google carries only an
encrypted "something is new"; the app then reads the message from the ZevBot server.

The app's own connection stays: it is faster while the app is alive and is all there is on a
phone without Play services. A message is shown once, whichever way arrives first.

## Reason

Some phones freeze a closed app completely: its foreground service, connection and alarms all
stop, even with the battery exemption. The server log showed an hour without one request. Only a
high priority push gets past that. The app also opens the maker's autostart list where there is
one, because a phone may block even a push for an app that is not on it.
