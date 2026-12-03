# Accessibility

Minibee is a text-and-map client for Second Life. It exists so you can chat, read instant messages, search, use the map, and teleport without a 3D world on screen.

If something in the app, or in these documents, stopped you, this page is for you. It says what the project is trying to make possible, what is already known to be awkward, and how to tell me. You do not have to name a disability, and you do not have to know a standard code.

This page is a commitment and a status note. It is not a certificate. Nobody has run a formal accessibility evaluation of Minibee, so nothing here is a claim that the app conforms to a standard.

## Priorities

The outcome that matters most: you can take part in Second Life without having to see or operate a 3D scene. Logging in, reading and sending nearby chat and instant messages, answering a script dialog, finding a person or a place, and teleporting are the tasks this project puts first.

The direction of travel is the [Web Content Accessibility Guidelines (WCAG) 2.2, Level AA](https://www.w3.org/TR/WCAG22/). That is a goal to steer by. It is not a result. There is no evaluation to cite: no scope, no date, no method, and no evaluator. Do not read this page as a conformance claim.

Work towards that goal looks like this today:

- **Keyboard and the television remote.** On a television (Fire TV, Android TV) the five-way remote is a designed path: arrows move a heavy highlight, Select activates, and Back gets you out. On a computer, buttons and fields are ordinary controls you can reach with Tab. A full keyboard-only pass of every screen has not been recorded.
- **Text you can follow.** Nearby chat, instant messages, and the events inbox are logs, and new lines are exposed as they arrive so a screen reader can follow them. Icon buttons carry a name. That is built into the interface. It has not been signed off with a screen reader.
- **Language.** You can switch language in **Bee -> Settings** without restarting. The page language changes with it, so a screen reader can pick a voice. Arabic and Hebrew lay the shell out from right to left. English is the source text. Every other language is a translation kept in step with the English keys by a file check, which is not the same as a person reviewing the wording.
- **Theme.** Dark, light, or follow the system, from the top bar or from Settings. A new status should not rely on colour alone. A few older spots still do. They are listed under known limitations.
- **Motion.** The decoration on the login screen stops animating when the system asks for reduced motion. Other motion has not been reviewed against that setting.

## Contributor expectations

There is no accessibility scanner in continuous integration. A pull request can be green and still ship a barrier. The checks that do run are the type check, the tests, and the language-file check, as [CONTRIBUTING.md](CONTRIBUTING.md) describes.

If your change is something a person sees or operates:

- Try the changed screen with the keyboard. Tab and Shift+Tab should reach the new control, Enter or Space should activate it, and Escape or Back should leave a dialog. You should be able to leave the way you came in.
- Leave a visible focus style in place. Do not remove an outline unless something equally visible replaces it. On a television the heavy ring (`html.remote-nav` in `src/app.css`) has to remain.
- Give the control a name in the language files, the same way any other user-visible string is added. A visible label or `data-i18n-aria-label` both count. An icon on its own does not.
- Prefer a real button, link, or field over a clickable `div`.
- Do not use colour as the only sign of a state.
- If you add motion, turn it off under `prefers-reduced-motion: reduce`.
- In the pull request, say what you tried and on which platform (Windows, Linux, macOS, an Android phone, or a television). A screen reader spot check is welcome. Name the tool if you used one. A screenshot or a recording is welcome and not required. You do not have to say anything about your own disability.

## Reporting accessibility issues

Tell me. A report is useful information.

Open a [bug report](https://github.com/PanteraPolnocy/Minibee-Viewer/issues/new?template=bug_report.md). There is no separate accessibility form. The bug form is enough if you add:

- The task you were trying to finish. For example: send an IM, accept a teleport, read nearby chat, change a setting.
- What happened, and what you expected.
- Where it was: which tab, and the version from **Bee -> About** (or **Copy all**).
- Your operating system, and how you installed (Windows installer, Mac, Linux, Android phone, television).
- The assistive technology, if you use one, and its version. A screen reader, a magnifier, a switch, or voice control. On a computer the page runs inside the app's web view, so a browser name usually does not apply. On Android, the web view version helps if you know it.
- A screenshot or a short recording, if you want to include one. You do not have to.

Do not include your password. You do not have to name a disability.

If you are not sure it is a bug, [Discussions](https://github.com/PanteraPolnocy/Minibee-Viewer/discussions) is fine. A security vulnerability still goes through [SECURITY.md](SECURITY.md), not a public issue. Being decent to each other, including about disability, is the [code of conduct](CODE_OF_CONDUCT.md).

### Severity

The issue form has no severity field, and the tracker has no severity labels. You do not pick one. When I triage a report I read it as one of these, based on the task:

- **Blocked.** You cannot finish a core task this way. Logging in, reading or sending chat or an IM, answering an event, teleporting, or changing a setting counts as core.
- **Hard.** You can finish the task another way, but the usual way is blocked or very difficult.
- **Awkward.** You can finish the task, and something about it is easy to miss, inconsistent, or tiring.

A blocked task is read first. These words are how I sort. They are not a promise of a calendar date.

### How we respond

Minibee is maintained by one person, in spare time, and it is experimental software. There is no paid support and no promised reply time. That is the same rule as the rest of the project.

What you can count on:

- I will read the report as a real barrier.
- When I reply, I will ask only for what I need in order to reproduce it.
- I will not ask you what disability you have.
- If I know another way to do the task, I will write it on the issue.
- I will not promise a fix date. If a change lands, the issue says so. You are welcome to try the fix and say whether it worked. You do not owe that.

If a report sits quiet, that is backlog, not a judgement that the barrier is unimportant.

## Ownership and maintenance

Accessibility for this project sits with the maintainer, [Pantera Północy](https://github.com/PanteraPolnocy).

That means reading these reports, deciding what is blocked, hard, or awkward, keeping this page truthful when the app changes, and asking contributors not to regress the things listed above.

I re-read this page when a report shows it is wrong, and when a user-facing change adds or removes something this page describes. There is no scheduled audit.

If the repository moves to another maintainer, that person updates this section in the same change. Until the name here changes, the person above is who answers.

## Supported environments

The app is built and published for these platforms. Published means an installer exists. It does not mean each one has been evaluated with assistive technology.

- **Windows** desktop, using WebView2. The NSIS installer, the MSI, or the standalone exe from [Releases](https://github.com/PanteraPolnocy/Minibee-Viewer/releases).
- **Linux** and **macOS** desktop builds from the same Releases page.
- **Android** phones and tablets: the sideload APK from Releases, and the [Google Play](https://play.google.com/store/apps/details?id=com.pantera.minibee_viewer) edition. The Play edition has no in-app L$ purchase. That is a store rule, not an accessibility cut.
- **Android TV and Fire TV**, with the five-way remote, only where Android reports the device as a television.

Input the interface is built to accept:

- Pointer and touch.
- Keyboard, for text fields and for normal buttons and links. This is not certified as a complete keyboard-only path.
- The television remote, on a device that reports itself as a TV.

Assistive technology is not listed as supported, because it has not been evaluated. The interface is web content inside the platform web view. Many controls have names, and chat, IM, events, search status, and toasts announce changes. Whether VoiceOver, NVDA, JAWS, TalkBack, a magnifier, or a keyboard-only setup can finish a task is something I learn from reports. Please do not assume a combination works because it is absent from the limitations list.

Voice is experimental. It has been tried on desktop. Other web views may behave differently.

## Known limitations

This is what is already known from building the app. It is not a finding from an audit, and it is not a claim that everything else is fine. Colour contrast has not been measured against any guideline.

- **Connection state is a coloured dot.** The top bar mark is green when connected, yellow while connecting, dull when offline, and a strong orange when the connection has dropped. Connecting and dropped both pulse. The words for that state are a tooltip on the dot, not text in the bar. A dropped connection also opens a dialog you can dismiss, and that dialog does use text.
- **Focus on a computer is often colour, not a ring.** Text fields show focus by turning the border the accent colour, and the outline is removed. The main tabs and the map pan buttons drop the outline too, and change colour instead. On a television, every focused control gets a thick ring in the text colour, drawn inside the control so a scrolling box cannot clip it.
- **The map is a picture.** You can type a region name, pick a landmark, or use the pan buttons. Dragging the map is pointer or touch. Each tile is a button named with its region, but the picture is still the main way the map is shown. Where you are, and who is near you, is drawn as dots on that picture. The Radar tab is the text list of who is nearby. Rings around you show how far chat carries, by colour only.
- **Voice and parcel music are sound only.** Nearby voice, voice calls, and the parcel stream have no captions and no transcript.
- **Script colours are extra.** The editor is a text box. Colour on top marks the syntax. Compiler errors are also a written list, and choosing one jumps to the line.
- **Reduced motion is only partly followed.** The decoration on the login screen stops when the system asks for reduced motion. The connection dot still pulses. The rest of the interface has not been checked.
- **There is no text-size setting.** Minibee uses its own font sizes. Whether the system's larger-text setting changes the app has not been tested.
- **There is no 3D world.** You cannot look around or walk by sight. Chat, IM, search, the map, and teleport are how you take part.
- **Some pictures come from elsewhere.** Profile photos, destination thumbnails, and the news calendar are supplied by Second Life or by pages Minibee embeds or links to. A row often shows initials until a profile has been opened. Those outside pages are not part of this app.
- **Translations vary.** The language-file check keeps keys and placeholders aligned with English. It does not judge whether a translation is clear.

If you hit something that is not on this list, that is still a report I want. The list is short because the testing has been short.

## Feedback and improvements

If this page is wrong, unclear, or missing a practice the project should adopt, open a [bug report](https://github.com/PanteraPolnocy/Minibee-Viewer/issues/new?template=bug_report.md) or a pull request and point it at this file.

A barrier you are hitting in the app right now belongs in [Reporting accessibility issues](#reporting-accessibility-issues) above, so it is not lost in a suggestion about the wording.

Last updated: 2 December 2026.
