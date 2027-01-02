# Next version (after v0.5.0)

Plan for the next release. Start here in a new session.

What goes into which release, when, and how: [RELEASES.md](RELEASES.md). GitHub issues are left out.

## Done on `main` since v0.3.0

QR pairing with the relay (ADR-071), clipboard modes, formatted text, large pictures and copied files (ADR-072), the second monitor on Windows (ADR-073, ADR-075), Dark as the default (ADR-074), pairing requests in the window and tray, Arabic review, the website, the AUR files, and Rust tests on every push and pull request. Links that open on the computer, computers by name in the share menu, the browser button (ADR-077) and Take a photo (ADR-078).

## To try on real hardware

- QR pairing, twice or more: once of 40 runs of two Knits on one computer, the computer was paired and the other side not, and the link was gone (2027-01-02, cause not found). If it happens, scan a new code and keep the logs of both.

**New since v0.3.0**
- Links: from Chrome, Firefox and an app that adds a title (YouTube, a news app), to a computer that is on and one that was off; the computer's name in the share menu; the same on Windows.
- The browser button in Chrome and Firefox, also on Windows.
- Take a photo: with the phone locked and unlocked, the first time (camera permission), cancelling, and pasting in a document.
- QR pairing: same Wi-Fi, a network that blocks discovery, a VPN, and a relay; an expired code; removing the relay.
- Clipboard, with a phone and Linux, and with a phone and Windows: Auto and Manual, each direction, formatted text, a picture over 256 KB, copied files, the Quick Settings tile. Also against a Knit 0.3.0.
- The second monitor on Windows (ADR-075): turning it on, with Windows' two questions; the screen coming and going; the delay; dragging and scrolling; a restart of Knit in the middle; a real second monitor without the driver; turning it off and uninstalling. Make a restore point first, as it is a display driver.

**Windows PC**
- Calls, Bluetooth, ViGEmBus, SSHFS-Win, the **Update** button (ADR-070), and Both with the phone's own sound (ADR-056).
- Clipboard, files, folder sync and volume with a phone; so far only between two copies on the PC.
- Unlock from phone (ADR-060) passes on Windows Server 2022 and 2025 lock screens in CI, with a local account. On Windows 10 or 11: the lock screen picture that covers the sign-in page, a Microsoft account, the PIN still being offered, and the whole way from the phone with a fingerprint. Make a restore point or keep a second administrator first.

**Phone** (so far on the emulator only)
- The camera and mirror over Wi-Fi, the "Knit Camera" webcam, the second monitor's delay.
- Photos and wallpaper (ADR-066) and the computer's files (ADR-067): the speed of a long list, a video, a live wallpaper, a picture of the user's own, a changed wallpaper, and that **Review** asks for *Photos and videos*.
- Updating inside the app (ADR-070), and what Play Protect says to the new permission.

**Linux:** the second monitor on GNOME, `install.sh` on Debian and Arch, and the Nix flake; all three bring GStreamer.

## At the release

1. Raise the version in `phone/build.gradle.kts` (code and name) and in `desktop/*/Cargo.toml`.
2. Take the **(next release)** marks out of `docs/FEATURES.md`, and move "Finished, in the next release" in the README into the features.
3. Update the website: version numbers, `changelog.html`, and the pages that still call QR pairing and the Windows second monitor planned.
4. Write the release notes, then tag, only when the user says so.
5. **Browser button:** publish it on the Chrome Web Store (a one-time fee) and addons.mozilla.org, from the maintainer's accounts. The Chrome store gives it a new id, which goes into `CHROME_ID` in `browser.rs`.
6. **AUR:** set the version and checksum in `packaging/aur/`, check that it builds (`makepkg` in an Arch container), and publish it from the maintainer's AUR account.

## F-Droid

**On hold until 2027-06-19** (decided 2026-12-24), when Knit has been public for F-Droid's 6 months. The recipe is `packaging/fdroid/io.github.l41n_pr0t0.klink.yml`; the store text and pictures are in `fastlane/`.

1. **At the release:** raise `versionCode` and `versionName` in `phone/build.gradle.kts`, add `fastlane/metadata/android/en-US/changelogs/<versionCode>.txt` (500 characters at most), then tag. F-Droid reads the listing from the tagged commit, and v0.2.0 does not have it.
2. **In the recipe:** set the new version, code and full commit hash, in `Builds` and in `CurrentVersion`. After it is accepted, F-Droid picks up new `v*` tags by itself.
3. **Submit:** fork [fdroiddata](https://gitlab.com/fdroid/fdroiddata), put the recipe in `metadata/` on a branch named `io.github.l41n_pr0t0.klink`, and open a merge request "New App: io.github.l41n_pr0t0.klink". Needs the maintainer's GitLab account.

- **Updater (blocks submitting):** the in-app updater (ADR-070, `REQUEST_INSTALL_PACKAGES`) must be out of the F-Droid build. F-Droid updates the app itself, its policy limits apps that download their own updates, and GitHub's APK can't install over F-Droid's because the keys differ.
- **Age:** [the policy](https://f-droid.org/docs/Inclusion_Policy/) asks for 6 months of public development, unless the app is shown to have users. The repo is public since 2026-12-19, so 2027-06-19 without that.
- **License:** the recipe says GPL-3.0-only, because `russh` and other crates are Apache-2.0 only, which does not combine with GPL-2.0-only.
- **Signing:** F-Droid signs with its own key, so the GitHub app must be uninstalled before installing F-Droid's. One shared signature needs a reproducible build (`Binaries` in the recipe), and is best settled before the first submission.

## Privacy

`PRIVACY.md` describes what Knit does. Change it together with anything that stores or sends something new. It already describes the next release: the Linux service no longer logs events, and Android's backup takes settings only.

## A paid version on Google Play (idea)

The plan: paid features on Play, everything free on GitHub and F-Droid. Checked 2026-12-24; not legal advice.

- **GPL:** selling is allowed. The source of the paid features must be open too, and anyone may pass the app on. The KDE Connect ports belong to their authors, so Knit can't become closed source.
- **No Play Billing Library inside Knit:** its licence is proprietary, and only all the copyright holders, KDE's authors among them, could allow that link. A separate paid "Knit Pro" key app that Knit looks for needs no such library.
- **Before selling:** Navya TS has agreed to the logo's commercial use (2027-01-02); get it in writing. The name needs clearing first: another open-source app called Knit is on F-Droid (`app.getknit.knit`), and KNIT was filed as a US trademark for file backup and sync (serial 90723551).
- **Play build:** without the in-app updater, with a declaration for All files access, call log and contacts, and a link to the privacy policy in the app.
- **The maintainer:** Play shows a seller's legal name and full address. See a CA about GST on Google's fee first.

## Getting found

- **AlternativeTo:** the website it asks for is live (`l41n-pr0t0.github.io/Knit`). The field-by-field text is in `~/Pictures/Knit-alternativeto/alternativeto.txt` on the maintainer's PC, with the icon and screenshots; add Windows to its platforms first.
- **Awesome lists (to do, from the maintainer's account):** open a pull request adding Knit to:
  - [Awesome-Linux-Software](https://github.com/luong-komorebi/Awesome-Linux-Software) (phone and device tools),
  - [android-foss](https://github.com/offa/android-foss) (once the APK is on F-Droid, which that list prefers),
  - [awesome-rust](https://github.com/rust-unofficial/awesome-rust) (Applications).
  Read each list's CONTRIBUTING first: most want one line, alphabetical order and no marketing words.
- **Reddit and Hacker News posts:** drafts are ready; post after the next release.

## Later

- **Sharing the slides** (the maintainer is thinking about it, 2027-01-02): a QR code at the end of a talk, for people without Knit. They scan it with the phone's camera and download the PDF in the browser.
  - *A link of your own* (Google Drive, GitHub) shown as the code: works on any network, and is the smaller part. First.
  - *Straight from the computer*, without internet: only where devices can reach each other, which college and company Wi-Fi often block. Off until Share is tapped, stops with the presentation, gives out that one PDF without the notes, and has a random code in its address. Some browsers will warn that it is not secure.
- **Presentation, after 1.0.0** (the maintainer likes both, 2027-01-02):
  - *Open and present from the phone:* pick a presentation on the phone; it goes to the computer, opens and starts full screen.
  - *Curtain:* covers the slide, and a finger on the phone uncovers it line by line.
- **More for Presentation** (kept for the future, if Knit does well; decided 2027-01-02). Most useful first:
  - *No interruptions:* while presenting, the computer shows no notifications and does not go to sleep, and the phone is silent.
  - *A time limit:* the timer counts down and the phone vibrates at 5 minutes, 1 minute and the end.
  - *A black screen* with one tap, and back.
  - *All slides at a glance:* small pictures, tap one to go there.
  - *Larger notes,* also full screen.
  - *Videos in slides:* play, pause and volume from the phone.
  - *Drawing on the slide* with a finger, using the drawing board's pen.
  - *Two presenters:* two phones, and passing the control from one to the other.
  - *The pointer's look:* colour and size of the laser, size of the spotlight.
  - *A practice run* with the time spent on each slide.
  - *Questions from the audience:* they scan a code and type one, the presenter reads it on the phone. Has the same network limits as sharing the slides.
  - *Live captions* on the computer's screen from the phone's microphone, recognised on the device. Large, and errors show in front of everyone.
- **For every day** (kept for the future, if Knit does well; decided 2027-01-02). Most useful first:
  - *Scan to the computer:* a document photographed with the phone arrives straightened, as a PDF; or its text, ready to paste. Recognised on the phone with open-source software, so that nothing is uploaded and F-Droid stays possible. Builds on Take a photo.
  - *Battery alerts:* the phone low or full, told on the computer, and the other way round.
  - *Lock the computer when walking away:* by Bluetooth, as Wi-Fi reaches too far, with a countdown to cancel.
  - *Actions on connecting:* run a command when a phone connects or leaves.
  - *Turn on the computer from the phone* (Wake-on-LAN): best with a network cable; many laptops cannot over Wi-Fi.
- **Ideas from Phone Link** (the user's, not now): making and taking calls on the computer (the sound would have to go over Bluetooth hands-free, as Android gives apps no call sound); messages, which wait for Play Protect.
- macOS (free to build on GitHub's macOS runners) and Flathub.
- Open issues, such as **#15** received files on Android 8 and 9, and **#17** volume shows on the phone at once.
