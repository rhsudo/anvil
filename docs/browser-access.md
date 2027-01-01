# Browser access

Use Anvil from a browser: on this Mac, or on your iPhone and other computers through Tailscale. It is off until you turn it on. The Anvil app itself never asks for a password.

## Turn it on

**In the Anvil app:** open Settings › Browser access.

1. Click **Generate** (or type a password), then **Set password**. Save it in your password manager: Anvil keeps only a hash.
2. Click **Turn on**. A browser on this Mac can now sign in at the address shown.
3. For your other devices, click **Set up** under "Your other devices, through Tailscale". Anvil shows the two addresses it will add. Click **Add to Tailscale**.

The first connection can take 2 minutes, while Tailscale gets a certificate. Browsers then use the new `https://` address only, and sign in again.

Tailscale needs:

- to be installed and connected on this Mac, and on each device you use;
- HTTPS certificates on, in its admin console under DNS. As with any Tailscale HTTPS address, this Mac's name is then listed in the public certificate log. That is how Tailscale works, not something Anvil adds, and it lets nobody in;
- a release build of Anvil (`just app`, or `cargo run --release -p anvil-server`). A debug build, as `just run` makes, never uses the installed Tailscale.

Anvil adds two entries to Tailscale, one for itself and one for VS Code's previews. It changes no other, and removes them when you turn browser access off.

## On an iPhone

1. Connect Tailscale on the phone.
2. Open the address in Safari and sign in.
3. Tap Share, then **Add to Home Screen**.
4. Open the new icon. It may ask for the password once more, since iOS can keep its sign-in apart from Safari's.

An icon added before 2026-12-27 leaves an empty strip below the tabs. iOS reads the status bar's setting only when an icon is added: remove the icon and add it again.

A browser stays signed in until you sign it out, change the password, or don't use it for 30 days.

## On a Mac with no screen

Anvil must be running there: `just ui-build`, then `cargo run --release -p anvil-server`. In a second terminal on that Mac, in the same folder:

```sh
sudo target/release/anvil access password   # asks for a new password, twice
sudo target/release/anvil access on         # for that Mac only
```

Then set Tailscale up from your own computer:

1. Run `ssh -L 7878:127.0.0.1:7878 <that Mac>` and leave it open. Your own Anvil must not be running: it uses the same port.
2. Open `http://127.0.0.1:7878` and sign in.
3. Go to Settings › Browser access and click **Set up**, as above. From then on, use the `https://` address.

`sudo target/release/anvil access status` says what is on. With a database of your own (`ANVIL_DB`), add `--db <file>` to each command.

## If you forget the password

Set a new one in the Anvil app, in Settings › Browser access, or with `sudo anvil access password`. Neither asks for the old one, and every browser is signed out. The app holds the same command: `sudo <path to Anvil.app>/Contents/MacOS/anvil-app access password`.

## Turn it off

- **Everything:** click **Turn off** in Settings, or run `sudo anvil access off`. Every browser is cut off at once, and Anvil's entries leave Tailscale. From a browser this cuts you off too: only the app or `sudo anvil access on` turns it on again.
- **A lost device:** click **Sign out everywhere**. If the password was saved on it, change the password instead.

Terminals go on running in both cases. Closing the desktop app's window turns nothing off either: Anvil keeps running, and answering browsers, until you choose Quit.

## Threat model

Anvil is for one person, on that person's machine. It listens on this machine only (`127.0.0.1`), and refuses any other `ANVIL_ADDR`. Tailscale is the only way in from elsewhere.

**Trusted:**

- **You**, and whoever has the password. There is one password and one level of access: all of it.
- **Programs that run as you on this Mac.** They can read your files, Anvil's database included, so Anvil can't keep them out. Agents' shell commands run in a sandbox that denies them those files, but a shell you open yourself has no such limit.
- **Whoever has root on this Mac.** `sudo anvil access` needs no password of Anvil's.
- **Tailscale**, to let only your network's devices reach Anvil, and to name them honestly.
- **Your browser's push service** (Apple's for an iPhone, Google's for Chrome), only while a browser has notifications on, and only to pass them on. See "What a notification sends out" below.

**Not trusted:**

- **A browser that hasn't signed in**, on this Mac or on your Tailscale network. It gets the password page and nothing else. A tab whose sign-in ended keeps what was half typed in it (a reply, a comment) in its own `sessionStorage` until the next sign-in there, never a password.
- **Any other website you have open.** A request must come from Anvil's own page, by its address, or it is refused.
- **Other users of this Mac.** They can reach the address, and need the password.
- **Another page or script in the Anvil app's window.** The window runs only the scripts Anvil was built with, and Tauri answers only the app's own page, not a page framed in it (`docs/decisions.md`, "The app's window has a content policy").

**What each secret protects:**

| Secret | Protects | Who gets it |
|---|---|---|
| Password | Every way in from a browser | You. Anvil keeps a hash |
| Sign-in cookie | One browser's access | That browser; its pages' scripts can't read it |
| Terminal token | The terminals' WebSocket (not the live updates' at `/stream/…`, which give only what `/api` does), on top of the sign-in | Anvil's own page. New at each start |
| Each agent session's MCP token | Anvil's tools, as that session | That agent only |
| The workbench chat's token | Reading this Mac's Anvil issues, goals and code with five tools. It can change nothing, and opens no session | The workbench's page, in memory, and the one program that page starts. New each time the workbench's server starts; never on disk, in a log or on a page |
| The workbench's model keys | Your accounts with the model servers you added | The workbench's page, in any signed-in browser, and its extensions through VS Code. Each is a file only you can read, in `workbench/user/secrets/` in Anvil's data folder; agents' sandboxes are denied it |
| Notification signing key | The right to send to your browsers' push addresses | Nobody. It stays in Anvil's database |
| A browser's push address and keys | Writing notifications to that browser | Anvil, from that browser; never shown or logged |

**What a notification sends out:**

- **With no browser's notifications on, nothing leaves this Mac.** They are off until you turn them on, in each browser.
- **The push service sees** which address a message is for, when it came, about how long it is, and a signature that is the same for all your browsers. It can't read it: only your browser has the key. The signature doesn't name you.
- **Your browser gets** the issue, goal or repository, one sentence on what waits, a link, and how many things wait. A thread's subject is shown; a message's text, a file's or code never is. Whoever sees the locked screen can read it.
- **Signing a browser out, a new password, or turning browser access off** stops them there: Anvil checks the sign-in again right before each one. One the push service already has may still arrive, for up to a day.
- **The address comes from the browser**, so Anvil sends only over HTTPS and never to this Mac or its network.

**Risks that stay:**

- **A password can be copied or guessed.** There is no second factor. After 3 wrong tries each next one waits, up to 5 minutes, but a short password is still a weak one: use **Generate**.
- **A script that did get into the app's window could do all that Anvil can**, terminals included: they ask for no token there. It could also send what it reads to another host, inside an image's address, since the window may show images from any web address (your forge's is a setting).
- **Whoever signs in has a full terminal as you.** They can read, change and delete whatever you can.
- **A signed-in browser can change a repository's saved commands**, which then run by themselves on each new commit of
  an open Local PR. They, and a Dockerfile's build, run only in containers, with none of your sign-ins, keys or
  environment, but they can reach the network. An agent has no tool to change them, and its token doesn't open the call.
- **Another server under the same address name could receive a browser's sign-in.** Browsers send cookies by host name, whatever the port. Anything else served at this Mac's Tailscale name, or at `127.0.0.1`, gets the cookie when you open it in the same browser. Serve only what you trust there.
- **A signed-in browser can read the workbench's model keys**, not only use them: the workbench runs in the page, so its secret store is read through the same calls as its settings. They are not encrypted on disk.
- **A signed-in browser can read which models your VS Code has**: the names, addresses and settings of its Custom Endpoint
  models, from that one file, never its keys or request headers. An address is given as it is, so a key written into one
  would be too.
- **The workbench's chat sends what it reads to the model you chose**: an issue's text or a goal's state, once a question
  makes it look. Its token isn't tied to one folder, so its holder can read any repository's issues, goals and code index.
  Extensions run as you, so one that looks through running programs can find it, as it can your files.
- **One token serves every terminal** (ANVIL-58). A signed-in page can open any of them, not only the one it shows.

## Your checklist, once

No test or agent uses the real Tailscale or a real phone, so these are for you to check:

1. In Settings › Browser access, set Tailscale up.
2. On the iPhone, about 5 minutes:
   1. Sign in in Safari. Then Share › Add to Home Screen: it shows Anvil's icon (an anvil, orange on dark) and this Anvil's name. A letter or a picture of the page instead means that the iPhone doesn't take an icon from inside the page: a file of its own would have to be served without a sign-in, which is yours to decide.
   2. Open it from the home screen and sign in there: the home-screen app has a sign-in of its own. No browser bars show.
   3. Nothing sits under the notch or the home bar: not the title, the tabs, nor a page's last button.
   4. Open a thread in the Inbox and type a reply: the message box stays above the keyboard.
   5. Turn the phone on its side: the page is still clear of the notch, and what you typed is still there.
   6. Approve something: a proposal in the Inbox.
3. From a second computer, open VS Code and a Markdown preview.
4. In the desktop app, check that VS Code still opens.
5. Close the app's window, then open it from the Dock and from the menu bar icon.
