# Browser installation and notifications

ZevBot uses a web manifest and a service worker for browser installation and standards-based Web Push. The server generates its own VAPID key and encrypts subscriptions using the existing broker Vault key. No third-party notification API key or notification SaaS account is needed. Browser vendor push infrastructure still transports encrypted notifications.

Only an authenticated owner can register or remove a device. Subscription endpoints are restricted to known browser push services, redirects are disabled, and expired subscriptions are removed. Notifications contain generic reply/request text, not chat content, credentials or site details. Logout removes the current device subscription; account security changes revoke all subscriptions. The service worker does not cache private pages or API responses.

Final replies and new owner-input requests notify once per message. Streaming tokens, progress updates and busy status replies do not notify. A focused application suppresses ordinary reply notifications. Notification clicks return to the relevant bot behind normal owner authentication.

Installation and notification permission require explicit user gestures. iOS requires an installed Home Screen web app on a supported OS. Browsers and operating systems control sound, notification delivery, permissions and Do Not Disturb; a website cannot guarantee an audible notification or bypass these controls.
