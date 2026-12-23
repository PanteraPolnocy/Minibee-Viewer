# Minibee Viewer - Help

Your plain guide to the viewer. Also built into the app: **Bee -> Help**.

Minibee is a **text-and-map** client for Second Life - chat, IM, friends, land, map, teleport. No 3D world, no avatar mesh, no inventory. (For the project's own introduction and disclaimers, see [README.md](README.md).)

---

## Logging in

1. **Username** - `firstname.lastname`, or just `firstname` on very old accounts.
2. **Password** - never saved to disk.
3. **Grid** - **Agni** is main Second Life; **Aditi** is the beta grid.
4. **Remember me** - saves username and grid only.
5. **2FA** - enter the code when asked; **remember this device** skips it next time on this machine.

**Forget saved login** wipes username, grid, and remembered 2FA.

Linden Lab's Terms of Service (and MFA when enabled) are shown when you connect - you must accept to continue.

---

## The layout

**Navigation** - down the left on desktop, along the bottom on a phone:

| Tab | For |
|-----|-----|
| Chat | Nearby talk |
| IM | Private, group, and conference messages |
| Interact | Nearby objects and avatar actions |
| Events | Things waiting for your answer |
| People | Friends and block list |
| Search | People, places, groups |
| Radar | Who is near you |
| Map | World map and teleport |
| Land | Parcel under your feet |
| Guide | Destination Guide |
| Scripts | LSL script editor |
| Notes | Notecard editor |
| News | Blog, calendar, grid status, bloggers |
| Bee | Preferences and bundled docs |

**Numbers** on Chat, IM, Events = new stuff. **Dots** on Radar or Land = something changed.

**Short notices** (something copied, a block removed, a request refused) show for a few seconds near the bottom of the screen and go by themselves. A tap or a click takes one away sooner - handy on a phone, where a notice lies over the tabs while it is up.

**Top bar** - your name (profile), active group title, parcel and region, L$ balance (tap it for the balance menu:<!-- play:skip --> buy L$,<!-- /play:skip --> refresh from the server, copy), Second Life time, connection, theme, logout. Speaker icon when the parcel streams music.

**On a television** (Fire TV, Android TV) the remote drives everything - no mouse or keyboard needed. The **arrows** move a heavy highlight from control to control; **Select** opens what is highlighted; **Menu** shows its other actions (what a long-press does on a phone); **Back** closes whatever is open, then returns the highlight to the tabs, and from there asks whether to **log out and close** - on a TV the viewer never slips into the background still logged in. A list or a transcript scrolls as the highlight moves through it, and a page of plain text scrolls under the arrows. On a text field **Select** brings up the on-screen keyboard (the keyboard's own Done sends or logs in); on a slider **Select** takes it up so the arrows change its value, and **Select** or **Back** puts it down. On remotes that have them, **Play/Pause** starts and stops the parcel's music, and **Rewind** / **Fast-forward** step to the tab before / after. The Home button still just leaves the app running - use Back to leave properly.

<!-- play:skip -->
**Buying L$** - tap the balance (on a narrow screen it lives in the bee session menu) and pick **Buy L$...**. Type an amount to see the estimated real-money cost and your new balance, then **Buy now** - every purchase asks for a confirmation first. While the purchase is processing, a "Buying L$" screen blocks the viewer (tapping the balance again shows the same screen, never a second purchase form) until the billing service answers or times out. Accounts without a payment method on file are pointed at the billing page instead, and any refusal from the billing system is shown word for word.

<!-- /play:skip -->
In the **Google Play edition** there is no L$ purchase: Google Play requires virtual-currency purchases to go through its own billing, which the L$ exchange does not support, so the balance menu there has no Buy entry. Spending your balance works normally.<!-- play:skip --> Buy L$ on the Second Life website or in the desktop Minibee version; the sideload APK from GitHub Releases is not affected.<!-- /play:skip -->

---

## Chat, IM, and Events

**Chat** - local conversation and system lines. A line that starts with `/me` is said as an action (`/me waves`). `/42 open` says "open" on channel 42, where only scripts listen, and `//close` says "close" on the channel you named last. When a resident takes another display name, a line says who is now known as what.

**IM** - one-to-one (with typing indicator), group chat, and conferences. The conversation list has two tabs - **People** and **Groups** (group chats and conferences) - and each carries its own unread count, so a busy group never buries a private message: people count in the gold pill, groups in a quieter outlined one, and the IM icon in the menu shows both side by side. A group you don't care for can be turned away for good: **mute** it (the bell in its chat, or right-click its row) and its chat stays quiet - no count, no sound - and stops opening by itself; **close** it (the X) and it stays closed, whatever is said there. Both are remembered per account, and either chat comes back when you open it from the group's profile (**Open group chat**) - a muted one still muted, until you unmute it. A conference you leave stays away until you log out. Start a conference from IM or invite more people into an open one. Group moderators can take a participant's text chat or voice away, each on its own, in **group** chats (the two buttons beside a name in the member list); conferences don't get that. When the grid refuses something in a chat - a message of yours while a moderator has your text chat turned off, or a moderation step you have no right to - a notice in that conversation says so. A resident mentioned in chat or IM (a profile link) shows up by name once it resolves; click the name for the profile. On a phone (or in a window too narrow for them) the buttons above a conversation sit behind one **More** button - the three dots beside its name - and a group chat's member list stays closed until you pick **Show members** there; a tap on the messages, or the Back button, puts it away again.

**Messages sent while you were away** - what residents wrote to you while you were logged out is fetched at login and lands in its conversations like any other IM, dated by when it was sent (the day is shown with the hour when it was not today). Nothing from a blocked resident is shown. **Fetch messages sent while you were offline** in **Bee -> Settings -> Messages** turns the fetch off; turned back on in the middle of a session, it fetches at once.

**Voice (experimental)** - on by default: logging in joins nearby (spatial) voice **listening only**, so you hear people around you and the microphone stays untouched. The top-bar mic button shows the state - tap to go live (this is when the microphone permission is asked), tap again to mute, right-click (long-press) to leave voice for the session. A volume slider sits next to the button while connected (on a phone, use **Bee -> Settings -> Voice -> Volume**, like parcel music); **Microphone volume** in the same settings section adjusts how loud you are to others (up to 200%), and the **Microphone** / **Output device** pickers choose your hardware (device names appear after the first unmute). A muted microphone is released a moment after you mute - the system's recording indicator goes out and a Bluetooth headset leaves its call mode - and opened again when you unmute; **Release the microphone while muted** in the same section turns that off. If the voice server drops or restarts, voice keeps trying to come back by itself, a few seconds apart at first and then less often, until it is up again or you leave voice. Near a region border, voice reaches across it - people standing within earshot on the next region are heard too. On the **Radar**, people in voice carry a small mic that lights up while they speak; the row's menu can mute someone just for you or set their personal volume.

**Voice calls** - the phone button in an IM thread starts a call: group chats and conferences call the whole session, a private IM rings just the other person ("Ringing..." until they pick up; an unanswered call gives up on its own). Nearby voice pauses for the call and comes back when it ends (the phone button again, or right-click the top-bar mic -> Hang up). Incoming calls ask first - **Join call** or **Decline** - and never connect by themselves. Sound in calls is plain (not positional), like a phone; nearby voice is positional - the grid's voice server mixes by where people stand. Turn voice off entirely in **Bee -> Settings -> Voice** (the mic and call buttons disappear). Voice has been exercised on desktop - treat other platforms as untested.

**Chat logs** - optional and **off by default**; the first login asks once. When on, IMs are kept as plain text files on this device, split per account - one file per person, named by their **username** (`alice.wonder.txt`, never a display name), under `<account-id>/logs/avatars/`, one per group or conference under `<account-id>/logs/groups/`, in the app's data folder (never the OS cache). People, groups and **nearby chat** (`<account-id>/logs/local/`) have **separate switches** in **Bee -> Settings**. Files from before the per-account split stay where they were (a shared `logs/` folder) and show up in the reader as **Older shared logs**. **Bee -> About** shows how much space the logs take and the folder they live in - the figure is a link into the **log reader**: the log files on the left, by account and kind, with a filter by name; the chosen one on the right, read-only and a page at a time, opening on its newest page. **Search** looks through the whole file and lists the lines it finds - pick one and the log opens at that line, in its place. Single conversations or whole categories can be deleted there (with a confirmation; deletion is permanent). When a conversation that has a log file opens - by hand or because a message came in - the last ten logged lines appear dimmed at the top as history, above a "from your chat log" divider, so a new message lands with its context. With **Keep IM logs (people)** on, a private conversation you open also shows the earlier messages Second Life itself keeps of it - up to the latest hundred, the ones written on another device among them - above an "earlier messages kept by Second Life" divider. They take the place of the log lines that say the same, older log lines stay above them, a message already on screen is not repeated, and none of them is ever written to your log files: a log holds each message once, as this device saw it. With that switch off, nothing is asked for.

**Settings on disk** - preferences, the remembered username/grid, and MFA "remember device" tokens live in `settings.json` in the same data folder, so they survive a webview data wipe and are shared by every viewer window. The MFA token is stored **encrypted with your account password** - it is unlocked with the password you type at login and opens to nothing under any other, so the file on its own is no use to anyone, and changing your password simply means entering an authenticator code once more. Running **more than one viewer at once** (say, two accounts) works; they share that settings file, and each account's chat logs land in its own folder.

**On Android** - a permanent notification keeps the connection alive for the whole run (Android would otherwise freeze the app in the background and the sim would drop the session). It is more than a tile: it shows the unread-IM count with the newest message when expanded, and carries buttons to play/stop parcel music and mute/unmute the microphone in voice - all without opening the app. It disappears when the viewer is really closed. Android puts no time limit on it (the service is declared for exactly this purpose), though a phone's battery-optimisation settings can still stop the app; opening the viewer starts the connection service again.

**Events** - script menus, permission requests, payments, teleport offers, LoadURL prompts. **Nothing answers by itself.**

Links in chat and IM open the map, profiles, or your browser. Unfamiliar websites ask first.

**Right-click** in text: Cut, Copy, Paste, Select all. On Android a long-press in a text field opens the system's own menu instead (Paste, Select all, Autofill). On links: Copy link, Open in browser. Nearly everything else answers a right-click (long-press on touch) with actions that fit it: a speaker's name in chat offers their profile, conversation rows open/mute/close, the voice pill mutes or leaves voice, the music pill copies the stream URL, the L$ balance buys or refreshes, landmark and destination rows teleport or copy, land owner rows open profiles, and every name or UUID in sight can be copied.

---

## People and profiles

**Friends** - tap for profile, IM, teleport, remove. Filter online-only; search by name or private note.

**Blocked** - grid-wide mute list. Block or unblock from a profile, IM, or here. Blocked residents' chat, IMs, offers, and script prompts are hidden while blocked, and so are the group invitations and group notices they send (a notice you open from a group's Notices tab is still shown). An item or a folder a blocked resident hands you goes to your Trash unseen, and nobody is told. The list shows everything the account has blocked, each entry with its kind - a resident, an object, a group, or a name blocked as a name alone - and **Unblock** on a row takes that entry off, whatever its kind.

**Profiles** - About, picks, groups, private Notes (even on yourself). Pay, teleport offer/request, add/remove friend, block, report abuse.

**Report abuse** - from a profile: pick a category, write a short summary and details, send. The report goes to the grid's moderation team; the person reported is not notified.

**Content and conduct** - everything you see in Minibee (chat, profiles, groups, places, pictures) is made by other residents and governed by Linden Lab's [Terms of Service](https://www.lindenlab.com/legal/second-life-terms-and-conditions) and [Community Standards](https://www.lindenlab.com/legal/community-standards); Minibee hosts none of it and cannot remove it. To report something, open the person's profile and use **Report abuse**; to stop seeing someone, **Block** them.

**Groups** - charter, insignia, join/leave, activate, set active title, open group chat. The **Notices** tab lists the group's past notices (members only); pick one to read it, and keep or discard its attachment right there.

---

## Search, radar, map

**Search** - three characters minimum; People, Places, or Groups. Places and groups are shown up to the rating chosen in **Bee -> Settings -> Search** - General and Moderate by default, Adult only if you pick it there (the first login asks once). The Destination Guide follows the same choice, and a line under the results says when something was left out; what your account may see at all is still decided by the grid.

**Radar** - who's nearby; range and alerts in **Bee -> Settings** or on the Radar tab. With alerts on, someone new within range is reported in nearby chat with the time they arrived ("Ruth entered radar range (12 m).", name clickable), and again when they go ("Ruth left radar range (104 m).", or without the distance when they vanished from the region). **Sound**, beside **Alerts**, gives those reports a short sound as well: two notes going up for an arrival, coming down for a departure, and one sound for several people at once. It is off by default and is heard only while alerts are on. On a wide screen the people button by the chat box puts the same list beside the nearby chat.

**Map** - pan, click, or type a region / SLURL -> **Show on map** -> **Teleport Here** or **Teleport Home**. A spot you click can be gone to at once, even before the map has put a name to its region. Bad names get a toast, not a wild teleport. Progress dialog while moving, with **Cancel** on it for as long as the grid lets the trip be called off. On a phone the map fills the screen; the controls slide out from the icon in the top-right corner.

**Landmarks** - under the map controls, alphabetical, with a filter box. Tap one to see where it points (place, region and SLURL) and confirm the teleport. Lists your Landmarks folder (subfolders too) and the Favorites bar.

**Guide** - featured destinations; teleport from a card.

**Scripts** - your inventory's Scripts folder as a small LSL editor: pick a script (or **+** for a new one), read or edit it with line numbers, syntax highlighting and autocomplete - both the grid's built-ins and this script's own variables and functions - then **Save**: the sim compiles it and any compiler errors are listed, click one to jump to that line. While the caret sits inside a call, the function's signature shows under the editor. **Find** (the magnifier or Ctrl+F) searches the source; type `:123` there to jump to a line. **Ctrl+Z / Ctrl+Y** undo and redo, including Tab indents, completions and formatting. The lines button re-indents the whole script; the pencil renames; the copy button opens a small menu with the creator's and last owner's profiles and the item / creator / last-owner UUIDs; the paper-plane button (or **Send to a resident...** in a script's right-click menu) offers the script to someone picked from your friends, the radar, or a people search - they get the usual accept/decline offer; the Mono checkbox picks the runtime target. A **Lua** script, or an LSL one that already runs on the newer Luau machine, has no such choice: the header says **Luau** instead and Save compiles it for that - Minibee never recompiles a Lua script as LSL. Lua errors jump to their line like LSL ones; the re-indent button is for LSL only. On a phone, the list and the editor are separate screens.

**Notes** - the same idea for your Notecards folder: pick a notecard (or **+** for a new one), read or edit the text, **Save** (Ctrl+S works). A notecard that carries embedded inventory items warns before saving, because a save from Minibee keeps only the text. The pencil renames, the copy button has the same creator/UUID menu as scripts, and the paper-plane button sends the notecard to another resident.

---

## Land

Parcel you're standing on. **Refresh** if stale.

Edit when you **own** it or have the right **group land powers**; otherwise view-only. Group owner opens the group profile.

Tabs: General, Objects, Options, Media, Audio, Access, Covenant, Environment, Experiences. On a parcel you can edit, **Access** takes additions to and removals from the allowed and banned lists (a ban can be given a number of hours) and **Objects** can return an owner's objects; the experience lists are shown only.

---

## Interact

**Sit / Stand / Fly / Stop flying** strip at the top.

**Load** fetches nearby objects (not automatic). Pick radius, filter by name or owner, sort columns.

Row menu: details, profiles, Touch (if the object supports it), Sit on, Pay (with confirm).

**3D view** (beside **List**) shows where those objects are: you in the middle, rings on the ground you stand on with north marked, and every object a dot with a line straight down or up to that ground. Choose a dot to see what it is; choose it again for what you can do with it. Drag to turn the view, scroll or pinch to zoom, or use the buttons. It is a plain drawing of positions - no shapes, no textures.

---

## News and music

**News** - four feeds; cards expand; **Read on the web** for full articles. Loads when you open the tab.

**Parcel music** - top-bar speaker; auto-play and volume under **Bee -> Settings** (off by default). A stream is played from a public address only: one that points at this device or a private network is shown, and can be copied, but is not fetched - the parcel picks that address, not you.

---

## Bee

Open **Bee** in the nav. Sub-tabs:

| Sub-tab | What |
|---------|------|
| Settings | Sorted into five categories - General, Chat, People, World, Voice and music - with a search box that finds a setting in any of them. Language (applied at once; Arabic lays the shell out right to left), theme, auto-reconnect, data saver, the region restart alarm, IM sounds, messages sent while you were offline, nearby-people strip beside chat, sit after login, radar and its alert sound, buddies, search content ratings, how far Interact looks for objects, voice, chat logs, guide feed, parcel music |
| About | Version and edition (the Google Play build says so under the name), updates, chat-log disk usage, **Copy all** for bug reports (includes the package list) |
| Packages | Everything this build was compiled from: Linden Lab's message template, every Rust crate, the build tools |
| Help | This guide |
| README | Project overview |
| License | LGPL 2.1 |
| Privacy | Privacy policy |

Closing the window while logged in asks you to confirm.

---

## Connection trouble

**Connection lost** - read history offline; grid actions pause. **Auto-reconnect** (**Bee -> Settings**, on by default) retries quietly.

**Switched from wifi to mobile data?** The sim connection cannot follow (Second Life ties it to the address you logged in from), so the viewer reports it lost within seconds and, with auto-reconnect on, logs back in by itself.

**Mobile data** - **Data saver** (**Bee -> Settings**) asks the sim for objects within 48 m only and slows the object stream; busy regions cost far less. The **Bee** menu shows the traffic since launch (voice and parcel music are not counted).

**IM sounds** - a short ding for a new IM unless that conversation is on screen (**Bee -> Settings -> Notifications**; group chats have their own switch). On Android a hidden viewer alerts through a notification instead.

**Region restart** - when the region you are in is about to restart, a warning with a countdown opens and an alarm sounds with it: about five seconds, loud on purpose, and again with every reminder the region sends. **Understood**, **Open map** or leaving the region quiets it. Its switch is **Sound for region restart warnings** (**Bee -> Settings**, under **Connection**), on by default.

Yellow banner about region features? Give it a little time first: the viewer keeps asking the region by itself, and the banner goes when the region answers. Still there after a quarter of an hour? Relog.

---

## Something not working?

- Names as codes for a few seconds - normal.
- No music - check **Bee -> Settings**; tap play once.
- Stuck - log out and in; **Bee -> About -> Copy all** for bug reports.
- Deep logging (optional): `--enablelogfiles` - no in-app log viewer; off by default.

**Support:** [Issues](https://github.com/PanteraPolnocy/Minibee-Viewer/issues) · [Discussions](https://github.com/PanteraPolnocy/Minibee-Viewer/discussions)

**Hard to use?** A keyboard, a screen reader, or the way you see or hear: [ACCESSIBILITY.md](ACCESSIBILITY.md).
