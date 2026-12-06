# Chrome Web Store: awak for Teams

Everything the Chrome Web Store developer dashboard asks for, ready to paste.
The images are in this folder.

## Package

Upload `awak-teams-extension.zip` from the latest awak release
(https://awak.ployin.dev/awak-teams-extension.zip, or the GitHub release). It is
the `crates/awak/extension` folder, zipped by the release workflow.

## Store listing

**Name:** awak for Teams

**Summary** (from the manifest, 121 of 132 characters):
Lets the awak app on this computer read and answer in Teams, in a pinned tab of its own. Talks only to awak on 127.0.0.1.

**Category:** Productivity → Communication

**Language:** English

**Description:**

awak for Teams connects Microsoft Teams to awak, a desktop app that runs a crew of Claude Code agents on your own computer.

With it, awak can:
• check Teams every few minutes for messages that mention you;
• answer a direct message, or keep a draft waiting in awak's Replies for your OK, your own words, or Ignore;
• turn a request for work into a job for one of your awak crew;
• read a code review thread and answer in it.

How it works: the extension keeps a pinned Teams tab of its own in this Chrome, signed in as you. awak tells it what to read or post, and it does that in the tab. Every post awak makes says Claude wrote it.

Private by design:
• It talks only to awak on this computer (127.0.0.1). Nothing goes to the makers of awak or anyone else.
• No analytics, tracking or ads. No code loaded from the internet.
• awak and this extension are open source: https://github.com/havban/awak

Setup: in awak, open Settings → Slack and Teams, copy the token, paste it in this extension's options, and Save.

Requires the awak desktop app (macOS or Linux): https://awak.ployin.dev

awak for Teams is not made by, endorsed by or affiliated with Microsoft. Microsoft Teams is a trademark of Microsoft.

**Images:**
- Store icon (128×128): `store-icon-128.png`
- Screenshots (1280×800): `screenshot-1-settings.png`, `screenshot-2-connect.png`, `screenshot-3-replies.png`
- Small promo tile (440×280): `promo-tile-440x280.png`

**Official URL / homepage:** https://awak.ployin.dev
**Support URL:** https://github.com/havban/awak/issues

## Privacy practices

**Single purpose:**
Let the awak desktop app on the user's own computer read and post Microsoft Teams messages for the user, in a dedicated Teams tab.

**Permission justifications:**
- **tabs:** opens and keeps the extension's own pinned Teams tab, finds it again, and reloads it when Teams gets stuck loading.
- **scripting:** reads the text of that Teams tab and calls Teams' own message service from inside it, to read and post the messages awak asks for.
- **debugger:** clicks and types in its own Teams tab the way a person does, and takes a screenshot of it when awak asks. Teams ignores scripted clicks and key presses, so real input events are needed. It attaches only to its own Teams tab and detaches after 90 seconds without work; Chrome shows its notice while attached.
- **storage:** remembers the awak access token the user pastes, the port awak listens on, and the connection status.
- **alarms:** wakes the extension regularly to check in with awak, since Manifest V3 service workers stop when idle.
- **Host permissions:** `teams.microsoft.com`, `teams.cloud.microsoft` and `teams.live.com`, to open and work in Teams; `http://127.0.0.1/*`, to talk to the awak app on the same computer.

**Remote code:** No, I am not using remote code. Everything the extension runs ships in its package.

**Data usage** (what to tick): Personal communications (Teams messages it reads and posts), Authentication information (the Teams sign-in token, used only inside the Teams tab; the awak token), Website content (the Teams pages it reads).

Certify all three:
- I do not sell or transfer user data to third parties, outside of the approved use cases.
- I do not use or transfer user data for purposes that are unrelated to my item's single purpose.
- I do not use or transfer user data to determine creditworthiness or for lending purposes.

Data goes only to the awak app on the same computer (127.0.0.1), on the user's request.

**Privacy policy URL:** https://awak.ployin.dev/privacy.html

## Distribution

Visibility: **Unlisted** to start (only people with the link can install; it is still reviewed), then Public once it has passed review. Regions: all.

## Before submitting

- A Chrome Web Store developer account (one-time $5 fee) with a verified email, and the trader / non-trader declaration.
- Expect a longer review: the `debugger` permission and the broad Teams access are checked in depth.
- The extension's name uses "Teams" to say what it works with; the description says it is not made by Microsoft.
