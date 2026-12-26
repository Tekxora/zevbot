# Direct Meta Ads reporting

ZevBot reads ad accounts, campaign statuses, ad status counts, and recent spend through the Meta Marketing API. The Ads screen and chat share this reader. It uses a configured system user token or an owner token explicitly granted `ads_read`. Credentials stay on the server. A configured ad account ID limits the report to that account. The reader makes no campaign changes and keeps live results separate from historical dashboard records.

The Ads page keeps the latest successful Meta report. A refresh replaces the report as one database write. The service refreshes the report every six hours while Meta reporting is configured.

The report includes recent billing activity from Meta's documented ad account activity endpoint. Billing events can differ from settled payment history in Billing Hub.

An authenticated owner can review a paused Meta campaign and activate it by API. ZevBot checks the account, campaign, currency and spending limits against Meta before the review and again before submission. Confirmation is limited to that owner session and expires after two minutes. The campaign must already have a lifetime budget or a daily budget with a campaign spend cap.
