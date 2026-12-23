# Minibee Viewer

![Minibee logo](/src-tauri/icons/128x128.png)

A tiny Second Life client: a TypeScript / HTML / CSS interface running in a WebView, with a native **Rust** core (Tauri) doing the heavy lifting underneath. It does chat, IM (1:1, group, and conference), events, search, radar, map, land, the Destination Guide, and teleport.

What it does **not** do is render the 3D world. Minibee is the friend who comes to the party to talk to people and check the map, not to admire the furniture.

## Table of Contents

- [Read this first (the "use at your own risk" bit)](#read-this-first-the-use-at-your-own-risk-bit)
- [Download](#download)
- [Third-party viewer](#third-party-viewer)
- [Pricing](#pricing)
- [How Minibee connects](#how-minibee-connects)
- [Bee](#bee)
- [Getting around](#getting-around)
- [Chat and Events](#chat-and-events)
- [Instant messages](#instant-messages)
- [Profiles](#profiles)
- [Search](#search)
- [Map and teleport](#map-and-teleport)
- [People (friends and the block list)](#people-friends-and-the-block-list)
- [Radar](#radar)
- [Interact (nearby objects, avatar actions)](#interact-nearby-objects-avatar-actions)
- [Land](#land)
- [Destination Guide](#destination-guide)
- [Scripts](#scripts)
- [Notecards](#notecards)
- [Voice (experimental)](#voice-experimental)
- [News](#news)
- [When the connection drops](#when-the-connection-drops)
- [Limitations (a.k.a. things it honestly can't do)](#limitations-aka-things-it-honestly-cant-do)
- [For developers](#for-developers)

## Read this first (the "use at your own risk" bit)

Minibee is **experimental software** - a lightweight work-in-progress, not a finished or official Second Life client. Linden Lab hasn't blessed it, and neither has the Firestorm team.

**Whatever you do in-world with it is on you** - logging in, spending L$, accepting script permissions, opening links, all of it. The code is written carefully and in good faith, with real attention to protocol correctness and sensible safety defaults (script dialogs and permission requests always wait for an explicit tap before anything goes back to the simulator - Minibee never answers on your behalf). But experimental code has rough edges, and it won't always behave like a full viewer.

Short version: great for exploring and testing, not the thing to bet your account on.

## Download

Just want to run it? Grab a prebuilt installer from the **[Releases](https://github.com/PanteraPolnocy/Minibee-Viewer/releases/latest)** page (runners build Windows, Linux, Mac and Android versions). On Android, Minibee is also on **[Google Play](https://play.google.com/store/apps/details?id=com.pantera.minibee_viewer)** and the **[Amazon Appstore](https://www.amazon.com/PanteraPolnocy-MiniBee-Viewer/dp/B0HLXW1L8K)** - both carry the Play edition, which differs from the sideload APK only in having no in-app L$ purchase (see [For developers](#for-developers)). Want to build it yourself? Jump to [For developers](#for-developers). Images to look at sit in the [Screenshots](/screenshots) directory.

New to Minibee? The **[plain-language user guide (HELP.md)](HELP.md)** explains what everything does and where to find it - no technical jargon. It's also built into the app under **Bee -> Help**.

## Third-party viewer

Minibee Viewer is a **third-party client** for [Second Life](https://secondlife.com). It follows Linden Lab's [Third Party Viewer Policy](https://secondlife.com/corporate/third-party-viewers).

**Not from Linden Lab.** This software is not provided, endorsed, or supported by Linden Lab. It is developed independently by Pantera Północy. Use it at your own risk.

**What it is:** a text-and-map client - chat, IM, search, radar, map, land, profiles, the Destination Guide, and related features through the Second Life protocol. The sections below walk through the details.

**What it is not:** a 3D viewer. You will not see avatars, objects, or region geometry. Some official-viewer features may be missing or behave differently.

**How we play fair:** Minibee identifies itself honestly at login and does not impersonate the official viewer or another third-party client. Script dialogs, permission requests, and payment prompts always need your tap - nothing is auto-accepted. Untrusted web links from chat ask before opening. Desktop updates only install when you confirm.

**Privacy:** [PRIVACY.md](PRIVACY.md) (also **Bee -> Privacy**).

**Accessibility:** [ACCESSIBILITY.md](ACCESSIBILITY.md). What the project is aiming at, what is already known to be hard, and how to report a barrier.

**Support:** community help through [GitHub Issues](https://github.com/PanteraPolnocy/Minibee-Viewer/issues) and [Discussions](https://github.com/PanteraPolnocy/Minibee-Viewer/discussions). No paid or guaranteed response-time support. Linden Lab does not support third-party viewers.

**Terms:** Linden Lab's Terms of Service (and any login-time prompts for updated terms or critical messages) are presented when you log in. You must accept them to connect.

**Updates (desktop):** after startup, Minibee checks [GitHub Releases](https://github.com/PanteraPolnocy/Minibee-Viewer/releases) for a newer version. Downloads and installs happen only if you confirm. Details in [PRIVACY.md](PRIVACY.md).

**Source:** LGPL 2.1 - https://github.com/PanteraPolnocy/Minibee-Viewer

## Pricing

Minibee is, and will remain, **completely free to use**. There are no payments, subscriptions, premium tiers, or other costs associated with the viewer - and none are planned. You also won't need to create an account with Minibee or any additional service - only the accounts and authentication required by the Lab's own systems, as you'd expect. The goal is simply to provide a useful, native, multi-platform, accessible viewer / simple text client without putting a price tag on it.

## How Minibee connects

Minibee speaks Linden Lab's documented viewer protocol to Second Life (the main grid, Agni, and the beta grid, Aditi). It does not impersonate the official viewer or another third-party client.

**At login**, the grid sees a channel of `Minibee-Viewer Release` (installers from Releases) or `Minibee-Viewer Test` (local debug builds only), plus a four-part version number from `Cargo.toml` - build `0` when you compile yourself, a CI build id on automated releases. The login screen and **Bee -> About** show the same channel and version.

**Your machine, honestly:** platform fields are the real OS, not hardcoded. Device identifiers the protocol asks for (`mac`, `id0`, and the rest) use the same rules as other viewers in the family - not masked or faked.

**Credentials:** passwords are never saved to disk. Auto-reconnect keeps them in obfuscated memory only until you log out.

Any future departure from standard protocol behaviour will be documented here before release.

## Bee

Open **Bee** in the nav (bee icon) for preferences and bundled docs:

- **Settings** (sub-tab) - sorted into five categories (**General**, **Chat**, **People**, **World**, **Voice and music**), with a search box that finds a setting in any of them by its name, its section or one of its choices. UI language (one file per language in `src/lang/<code>.json`; a switch applies without a restart. Arabic and Hebrew lay the shell out right to left), theme, radar range/alerts and the alert sound, buddies filter, content ratings for search and the Destination Guide (General and Moderate by default; the first login asks once), destination feed, how far Interact looks for objects, parcel music, auto-reconnect, data saver, the alarm for a region about to restart (on by default), IM sounds, the optional nearby-people strip beside nearby chat, optional sit-on-ground after login. Changes apply everywhere immediately.
- **About Minibee** - version, author, support links, **Check for updates** (desktop), **Copy all** for bug reports.
- **Help** - the full user guide ([HELP.md](HELP.md)).
- **README** / **License** / **Privacy** - bundled project docs.

There is **no Debug tab** and no in-app viewer for the diagnostic log (the chat log reader in **Bee -> About** is for conversations). For a bug paper trail, start with `--enablelogfiles` (or `MINIBEE_ENABLE_LOGFILES=1`). Log file: `%TEMP%/minibee-viewer/minibee-viewer-<pid>.log` on Windows (your OS temp dir elsewhere; the pid keeps two running viewers apart). **Off by default** - fresh per launch, stale ones swept after a few days.

## Getting around

- **Side navigation** - Chat, IM, Interact, Events, People, Search, Radar, Map, Land, Guide, News, Bee down the left edge (bottom bar on a phone-width screen).
- **Top bar** - connection dot, your name (tap for your profile), **active group title** underneath, parcel + region, parcel-music control when the parcel streams, L$ balance (tap for the balance menu:<!-- play:skip --> buy L$ with amount, estimated cost and new balance, confirmed before anything is charged;<!-- /play:skip --> refresh from the server; copy), SLT clock, sim FPS, theme toggle, logout.
- **TV remote** - on a television (Fire TV, Android TV) the five-way pad is enough: arrows move a heavy focus highlight to the nearest control that way, **Select** activates it, **Menu** opens its context menu, **Back** closes things, returns to the tabs, and at the top asks whether to log out and close (a TV has nowhere to show that a backgrounded viewer is still logged in). Lists and transcripts scroll with the highlight; text fields raise the on-screen keyboard on Select only, sliders are taken up and put down with Select; Play/Pause toggles parcel music and Rewind / Fast-forward switch tabs. It turns itself on only where Android reports a television.
- **Unread badges** - numbers on Chat, IM, and Events; dots on Radar (someone new in range) and Land (parcel updated). The IM icon carries two counts: a gold one for people and a quieter, outlined one for group chats and conferences. A new IM bumps its badge but doesn't yank you to the tab - you read when you're ready.
- **Short notices** - something copied, a block removed, a request refused: each shows for a few seconds near the bottom of the screen and goes by itself. A tap or a click takes one away sooner, which helps on a phone, where a notice lies over the tabs while it is up.

Tabs load their data when you open them, so login stays quick. Chat and IM keep flowing in the background once you're connected.

## Chat and Events

**Chat** is for nearby conversation and system lines (including the login message of the day). The chat box reads `/me waves` as an action, `/42 open` as "open" said on channel 42 (where only scripts listen) and `//close` as "close" on the channel named last; a number no channel can have is refused rather than said aloud. When a resident takes another display name, a line in nearby chat says so ("Old Name is now known as New Name.") - never for someone you have blocked.

**Events** is the inbox for things that want a deliberate answer:

- Script dialogs and text boxes
- Script permission requests
- LoadURL, map, and friendship prompts
- Payment / economy notices (if the sim resends the same payment, Minibee refreshes the existing card instead of stacking duplicates)

Nothing in Events answers by itself. Unresolved items keep the Events badge lit until you look.

**Links in chat/IM are clickable.** Place links open the map; profile links open the right floater; web and email links are recognised. Trusted Linden/Firestorm domains open straight away; **an untrusted external link asks first** (little `^` marker) before it takes you out of Second Life.

## Instant messages

The **IM** tab keeps 1:1, group, and conference conversations in one list:

- **1:1 IM** - with a "typing..." indicator while the other person composes. Closing a 1:1 hides it but keeps the history; it reopens when either of you writes again.
- **Notifications** - a private IM raises the gold count on the IM icon, a group or conference line the quieter one beside it (the same two styles mark the **People** and **Groups** tabs and the rows themselves); Minibee won't switch tabs on you.
- **Group chat** - open from the Land tab's parcel group or a group profile. It also opens by itself when someone posts in a group - unless you closed or muted that group's chat (see below).
- **Conference chat** - start from the IM tab or a buddy's menu; **Invite** adds more people to an open conference.
- **Roster** - member sidebar with online state; click someone for a 1:1.
- **Moderation** - in **group** sessions, moderators can mute/unmute a participant's text chat or voice, each on its own. Ad-hoc conferences don't get moderation controls (that's deliberate - it's a group thing). When the grid refuses something in a chat - your message while a moderator has your text chat turned off, a moderation step you lack the ability for - a notice in that conversation says so, once rather than for every attempt.
- **Messages sent while you were away** - fetched at login, once the block list is in (so nothing from a blocked resident shows), and dated by when they were sent. **Bee -> Settings -> Messages** has the switch; it is on by default.
- **Earlier messages** - with chat logs of people on, a private conversation you open shows the latest messages Second Life keeps of it (up to a hundred, other devices' included) above the live ones. They are only shown: nothing fetched that way is written to the log files, a message already on screen is not repeated, and with logs off nothing is asked for.
- **Mute and Leave** - both are ways of turning a group's chat away, and both are remembered per account. **Mute** keeps the open chat but makes it quiet: no count, no sound, nothing on the IM icon - and once its tab is gone (after the next login, say) that chat no longer opens by itself. **Leave** (the X on a group chat) exits the chat on the server and keeps it closed: new messages neither reopen it nor count. Either way the chat comes back when you open it from the group (**Open group chat** on its profile); a muted one stays muted until you unmute it there. A conference you leave stays away for the rest of the login.

You can pay another resident from the IM pay dialog.

## Profiles

Open a resident or group profile from **Search**, **People**, **Radar**, **IM**, **Chat**, **Land**, or the **top bar** (your own name).

**Avatar profiles** show display name, username, photo, about text, picks, classifieds, groups, and private **Notes** (including on yourself). Actions: IM, Pay, offer/request teleport, add/remove friend (with confirm), block, and **Report abuse** - a category picker plus summary and details, filed with the grid's moderation team over the same channel full viewers use.

**Group profiles** show charter, insignia, member count, founder. Members can open group chat, **Activate** the group, pick and save an **active title**, or **Join** / **Leave**. Non-members can join when enrollment is open.

List-row photos resolve for **buddies** only (to keep traffic down); elsewhere you get initials until a full profile or cache fills in.

## Search

Pick **People**, **Places**, or **Groups**, type at least three characters, and go.

| Category | What you get |
|----------|--------------|
| **People** | Open profile; start IM |
| **Places** | Show on map; description and traffic |
| **Groups** | Open group profile |

Your current radar is searched locally too for quick matches.

## Map and teleport

- **Map** - pan, centre on yourself (`@`), click a tile, or type a region name / SLURL and hit **Show on map**, then **Teleport Here** or **Teleport Home**. A clicked spot can be gone to at once, before the map has put a name to its region: the teleport is asked by the spot's place on the grid. On phones the map takes the full width and the controls slide out over it.
- **Landmarks** - your Landmarks folder (subfolders included) and Favorites, listed alphabetically under the map controls with a filter. Tapping one shows the place, region and SLURL it points to, then teleports on confirmation.
- **Bad region name?** The map stays put and you get a toast instead of sailing off to nowhere. Names are looked up on the grid's own map, through the region you are in; the web lookup services are only the fallback (and the only source before login). The three outcomes read differently on purpose: a region that does not exist is **not found**, one the map lists as down **appears to be offline**, and a lookup nobody answered says **could not look up** - never "not found".
- **SLURLs** in chat/IM open the Map tab with the location pre-filled.
- **Mid-teleport**, a progress dialog shows stage and percentage, with **Cancel** on it for as long as the grid lets the trip be called off.

| Teleport type | What happens |
|---------------|--------------|
| **Manual** (map, SLURL, Guide) | You asked; Minibee waits for the sim to finish moving you. |
| **Home** | Uses your set home location. |
| **Lure offer** (IM/Events) | You accept or decline. Never auto-teleports. A summons from the grid's staff is asked about the same way. |
| **Force / sim-initiated** | Home, death, god-redirect, etc. - the sim started it; Minibee follows. |

## People (friends and the block list)

Two sub-tabs. **Friends** is the buddy list (search by name or private note, online-only toggle, right-click or tap for profile / IM / teleport / remove). **Blocked** is everything you've muted on the grid: residents, objects, groups, and names blocked as names alone, each row marked with its kind.

**Block / Unblock** on a profile or in IM (and on each row in Blocked). Blocking writes to the sim's list, so it applies in every viewer - which is why Minibee asks you to confirm first. While someone is blocked their chat, IMs, offers, and script prompts are hidden, and an item or a folder they hand you goes to your Trash unseen, with nobody told. Entries for objects, groups and bare names - made wherever the account was used - silence those too, and each can be unblocked from its row.

## Radar

Who's near you and roughly how far. Filter by name, set the range slider (avatars past it are dimmed), and optionally turn on **Alerts**: someone new wandering into range is reported as a timestamped line in nearby chat ("Ruth entered radar range (12 m)."), the name a link to their profile, and leaving gets its own line ("Ruth left radar range (104 m).", or without the distance when they vanished from the region altogether). **Sound**, beside **Alerts**, adds a short sound to those reports - two notes rising for an arrival, falling for a departure, one sound for a group that crosses together - and is off by default; it belongs to the alerts, so with those off there is nothing to hear. Range, alerts and the sound also live in **Bee -> Settings**. On a wide screen the same list can sit beside the nearby chat (the people button by the chat box, or **Bee -> Settings**).

## Interact (nearby objects, avatar actions)

The **Interact** tab is area-search-lite plus what a bodiless avatar can still be told to do.

A strip along the top reports what you're doing and offers **Sit on ground / Stand up / Fly / Stop flying** - only what makes sense right now.

Below that, nearby objects. Press **Load** when you want the list (it does not auto-refresh):

- **Distance** - 16 to 384 metres, default 32, remembered (also in **Bee -> Settings**).
- **Filter** - narrows by object **name** or **owner** (display name, username, or pasted key).
- **Sort** - Distance, Name, or Owner; tap again to reverse.

Names fill in over a few seconds in busy regions. Tap a row for **Show details**, owner/creator profiles, **Touch** (only when the object actually handles touch - most scenery doesn't), **Sit on**, or **Pay** (with confirm).

**3D view**, beside **List**, draws the same objects where they are - still no rendering of the world, just one plain canvas: you in the middle of rings on the ground you stand on (north marked), every object a dot with a line straight down or up to that ground, so height reads as easily as distance. Choose a dot to see what it is, choose it again for the same menu a row gives. Drag to turn the view, scroll or pinch to zoom; buttons do the same for a keyboard or a remote, and step from one object to the next.

## Land

Shows the parcel under your feet. Open the tab or tap refresh for an update.

Prim counts come from the sim when available; otherwise capacity may be estimated from parcel area.

Editable fields work on parcels **you own or hold through the owning group** (with the right land powers). Others' parcels are view-only. On **group-owned** land the Owner field opens the **group** profile.

Objects that message you (script dialogs, LoadURL) show a clickable title that opens the **owner's** profile - the group's when group-owned.

## Destination Guide

The **Guide** tab pulls curated destinations from Linden Lab's public feeds: Mobile, Popular, New, Editor, Events. Each entry has a name, blurb, maturity rating, and thumbnail. **Map**, **Teleport**, or follow its SLURL.

## Scripts

The **Scripts** tab is a small LSL editor over your inventory's Scripts folder (subfolders included). Pick a script to download its source - or create a new one with **+** - and edit with line numbers, syntax highlighting and autocomplete built from the grid's own LSL language data (the LSLSyntax capability, cached on disk for a week) plus the script's own variables, functions and states. Caret-driven signature help shows the enclosing call's arguments (touch-friendly - no hover needed), **Find** (Ctrl+F) searches the source with `:123` jumping to a line, **Ctrl+Z / Ctrl+Y** undo and redo every edit (Tab indents, completions and formatting included), and a one-tap **Format** re-indents the whole script by brace depth without ever touching strings or comments. Scripts can be renamed in place, and the item menu opens the creator's or last owner's profile, or copies the item / creator / last-owner UUIDs. **Save** uploads and the sim compiles: compiler errors come back as a clickable list that jumps to the offending line. The **Mono** checkbox chooses the runtime target (off = LSL2). Lua scripts are recognised by the language marked on the inventory item: they (and LSL scripts already running on the Luau machine) are always saved for Luau - the header shows **Luau** in place of the Mono switch - and their compiler errors, which name a line but no column, jump to it the same way; the formatter stays LSL-only. On phones, the list and the editor act as separate screens.

## Notecards

The **Notes** tab is the same layout over your Notecards folder: pick a notecard to download its text - or create one with **+** - edit it in a plain wrapped editor, and **Save** it back to the grid. Renaming and the creator/UUID menu work as in Scripts. Notecards that carry embedded inventory items are detected and warned about before saving, since a save from Minibee keeps the text but not the embedded items.

## Voice (experimental)

Spatial (nearby) voice over Second Life's WebRTC voice system. The WebView's own WebRTC stack carries the audio - microphone in, one stereo stream out - while the Rust core does the authenticated signalling: the SDP offer/answer through the `ProvisionVoiceAccountRequest` capability, ICE trickling through `VoiceSignalingRequest`, and the position reports the voice server uses to spatialise the mix (SL mixes server-side; no 3D renderer needed to hear people where they stand). Login joins **listen-only** - the offer carries a trackless audio transceiver, so no microphone permission is asked until the first unmute. The top-bar mic button goes live/muted with a tap, right-click leaves for the session, and **Bee -> Settings -> Voice** turns the whole thing off. Teleports and region crossings reconnect automatically, a dropped or restarted voice server is retried with growing pauses (seconds at first, then every half minute, then once a minute) for as long as voice is wanted, a muted microphone is released after a moment and reopened on unmute (**Release the microphone while muted**, on by default), voice follows parcel/estate channel rules, and near a border a second connection to the neighbouring region's voice server keeps people across the line audible (the neighbour's endpoints come from EnableSimulator + EstablishAgentCommunication - no extra circuit). Radar shows who is in voice and who is speaking, with per-person mute/volume in the row menu; microphone and output devices are selectable in settings. **Voice calls** work from any IM thread: group and conference sessions call through `ChatSessionRequest` ("call") onto ad-hoc `multiagent` channels, a private call first opens the P2P session sim-side with "start p2p voice" on the existing IM session id (no conference is created), waits for its `ChatterBoxSessionStartReply`, then issues the same "call" on it - which is what hands back the channel and rings the other side - and incoming call invitations - the `ChatterBoxInvitation` event's voice block - always ask before joining. P2P calls ring with a no-answer timeout and hang up when the other side leaves. One channel at a time: nearby voice pauses during a call and resumes after. The avatar's body rotation now rides the position reports, so spatial pan follows facing as well as distance. Desktop-tested; other WebViews may behave differently.

## News

Four sub-tabs: **Linden News**, **SL Calendar**, **Grid Status**, **Bloggers**.

The three list tabs show cards - tap to expand, **Read on the web** for the full article. The calendar is embedded (links inside it are awkward in a frame, so use **Open in browser** when needed). Nothing loads until you open the News tab.

## When the connection drops

If the sim drops you, you get a **Connection lost** overlay. Dismiss it to **browse offline** - read chat/IM history and flip tabs while grid actions stay disabled. The status dot and logout button pulse gently. **Return to Login** when you're ready.

**Auto-reconnect** (**Bee -> Settings**, on by default) skips the overlay and quietly logs back in with a short back-off.

A phone that switches networks (wifi to mobile data, or back) strands the sim connection: Second Life ties it to the address you logged in from, and no viewer survives that. On Android the viewer hears about the switch, probes the connection and reports it lost within seconds instead of waiting out the silence watchdog, so with auto-reconnect on you are back in about as fast as a relogin takes.

**A region that is slow to answer** does not cost you the session. If a region you arrive in will not hand out its capabilities, the yellow banner says so and Minibee keeps asking by itself - after 2, 4, 8 and 16 seconds, then every half minute, for about a quarter of an hour - and the banner goes as soon as the region answers. The region's event channel, which carries teleports, group chats and other live updates, is waited out the same way: growing pauses between failed attempts, the banner only after some five and a half minutes of them, and the asking goes on after that, because nothing else brings a teleport's answer. The session is reported lost only when the sim connection itself has gone silent as well.

**Data saver** (**Bee -> Settings**, off by default) asks the sim to describe only what lies within 48 m instead of 128 m and caps the object stream. In a busy region the per-frame updates of every moving avatar and attachment in range are most of the traffic, so this cuts mobile data hard; the cost is that objects further off are not listed and cannot be touched or sat on. **Bee** (the menu behind the top-bar bee) shows the traffic since launch, split between the sim connection and HTTP - voice and parcel music stream separately and are not counted.

Your password is never written to disk - only held obfuscated in memory until logout. If every attempt fails, you get the manual overlay anyway.

Closing the window while connected asks **log out and quit** - and that quit path only works from that dialog, so a stray in-world link can't close the viewer on you.

## Limitations (a.k.a. things it honestly can't do)

- No world rendering, inventory, attachments, or walking around (teleport only)
- **No RLV / RLVa** - no Restrained Love restrictions
- Names may show as codes for a moment until they resolve
- Avatar "About" may be truncated if the region can't serve the full profile
- **Parcel music:** some exotic stream formats won't decode; the top bar says why. On Android, plain `http://` audio is allowed on purpose. A stream address that points at this device or a private network is not played (the parcel picks it, not you)
- Buddy-list photos only in the buddies list; radar/search/chat show initials unless cached
- Radar positions are the sim's coarse ~1 m grid
- If nothing updates and packet counts sit at zero: close other SL viewers and check Windows Firewall for Minibee's UDP

## For developers

Version lives in `src-tauri/Cargo.toml`; `npm run version:sync` carries it into the npm and iOS files, and every build runs it too. When the sync has a new version to carry over, it also lets `cargo clippy --fix` tidy the core, tests included - on a developer's machine only, never in CI and never under `npm run version:check`. `npm run version:sync -- --clippy` asks for the tidy without a new version. Clippy changes source files and commits nothing, and it does not re-indent what it rewrites - two `if`s it has joined into one keep their old depth, and the core is not kept in `rustfmt`'s form, so those lines are put straight by hand: read `git diff` before you commit.

**Quick start:**

```bat
cd Minibee-Viewer
npm install
npm run tauri dev
```

**The frontend is TypeScript**, but deliberately plain: every file under `src/js`
is a *script* holding one `const BeeThing = (function () { ... })()`, loaded by
ordered `<script>` tags. No imports, no bundler - esbuild transforms each file
on its own, so `src/js/x.ts` becomes `dist/js/x.js` in place. That means the
build never type-checks: `tsc` is a separate gate.

| Task | Command |
|------|---------|
| Check types | `npm run typecheck` |
| Regenerate the core's event types | `npm run types:sync` |
| Check the language files against the sources | `npm run lang:check` |

Event payload types are **generated from the Rust structs** in
`src-tauri/src/bridge/events.rs`, so the interface checks against what the core
actually sends rather than against an assumption about it. See
[CONTRIBUTING.md](CONTRIBUTING.md) for how to add one. Every file under
`src/js` is type-checked - there are no opt-outs.

**UI text lives in `src/lang/`**, one JSON file per language, never in the
code: the frontend, the markup and the core name a line by key
(`t('radar.range')`, `data-i18n="radar.range"`, `ui_err("err.noNotice", ...)`)
and `en.json` is the English every other language falls back to. See
[CONTRIBUTING.md](CONTRIBUTING.md) for the conventions and for adding a language.

**Release build** (`npm run tauri build`) produces installers under `src-tauri/target/release/`:

**Local builds** (no updater signing key needed): `npm run build:local` or `npm run build:local:debug`.

| Artifact | Notes |
|----------|-------|
| Standalone exe | Windowed; needs WebView2 on Windows |
| NSIS setup | **Recommended** - bootstraps WebView2, Start-menu shortcut, uninstaller, LGPL during setup |
| MSI | For group-policy / enterprise deploys |

CI also publishes builds on [GitHub Releases](https://github.com/PanteraPolnocy/Minibee-Viewer/releases) for Windows, Linux, macOS, and Android - an APK for sideloading plus an `.aab` App Bundle ready for the Google Play Console. The two are deliberately different binaries: the Play edition is compiled with `MINIBEE_PLAY_BUILD=1` and ships **without the in-app L$ purchase** (Google Play policy requires virtual-currency sales to use its own billing, and a monetized listing publishes the developer's legal address), while the sideload APK keeps the full app. Locally, `npm run build:android` makes the APK and `npm run build:android:play` the Play bundle. With the `GOOGLE_PLAY_SERVICE_ACCOUNT_JSON` repository secret configured, every stable release is also uploaded to the Play **production track** automatically, with the release notes as its "What's new"; prereleases never reach Play, and the release page's download table says which Android install is the recommended one for that release ([Google Play](https://play.google.com/store/apps/details?id=com.pantera.minibee_viewer) for stable releases, the APK otherwise).

- **WebView2:** on Windows 11 and current Windows 10 already. The bare exe needs it; the NSIS installer fetches it if missing.
- **Unsigned:** Windows releases are not code-signed, and that is not planned. SmartScreen will show the usual "unknown publisher" warning - use *More info -> Run anyway*.
- **Debug builds** (`npm run build:local:debug`) show a console; release installers are quiet and windowed.
- **CI releases:** `npm run tauri build` also signs updater artifacts (needs `TAURI_SIGNING_PRIVATE_KEY` in the environment).

Installed copies bundle `LICENSE`, `README.md`, `HELP.md`, and `PRIVACY.md` next to the app.

Tests: `npm test` (the frontend's, in `test/`) and `npm run test:rust` (the core's, in `src-tauri/src/tests/`, one file per module); types: `npm run typecheck`; language files: `npm run lang:check` (also part of `npm test`).

Want to contribute? See **[CONTRIBUTING.md](CONTRIBUTING.md)**.

**License:** LGPL 2.1 · **Security:** [SECURITY.md](SECURITY.md)
