# Release plan: 0.4.0 to 1.0.0

Decided 2027-01-02: about one release every two weeks, each with one main thing. Linux and Android; Windows follows once it is tested.

| Version | Date | Main thing | Also in it | To test first | State |
|---|---|---|---|---|---|
| **0.4.0** | 2027-01-02 | Links open on the computer, and the new clipboard | Dark by default, pairing requests in the window and the tray, steadier sound with Both, a muted computer rings (Linux), Arabic review | Links, clipboard both ways (also with a 0.3.0), updating from 0.3.0 inside the app | **Released.** Links tried on a phone; the clipboard not yet |
| **0.5.0** | 2027-01-16 | Pairing with a QR code | The relay in the code | Same Wi-Fi, a VPN, a relay, an expired code | Draft uploaded 2027-01-02, without a date; not tried on a phone |
| **0.6.0** | 2027-01-30 | The browser button | | Chrome and Firefox | Built, tried in Chromium. Needs the two stores (the maintainer's accounts), whose review takes days |
| **0.7.0** | 2027-02-13 | Take a photo: press it on the computer, take it with the phone, paste it on the computer | | Locked and unlocked, first time, cancelling, pasting | Built, tried on the emulator |
| **0.8.0** | no date | Windows only: everything above, the second monitor, ringing when muted | | All of it, on a real Windows PC. Published by hand when the maintainer says so | Built, not tried; ringing when muted not built |
| **0.9.0** | after 0.8.0 | Find with location, and a fingerprint or PIN before it | | On the phone, Linux and Windows | Planned |
| **1.0.0** | after 0.9.0 | No new features | Fixes | Everything under "To try on real hardware" in [NEXT.md](NEXT.md) | |

- **A date is the earliest day.** What is not tested by then waits, and the later ones move.
- **Fixes do not wait:** they go out as 0.4.1 and so on.
- **The open issues stay open** for contributors and are in no release here. One that someone finishes goes into the next.
- **Windows stays at 0.3.0 until 0.8.0.** Each release carries 0.3.0's Windows files unchanged, as `install.ps1` takes them from the newest one. The notes say so. Until then the Update button on Windows offers the new version and installs 0.3.0 again.

## Making one

1. **Branch** `release/0.x` from `main`. Hide the buttons of what comes later, in the window, on the phone and in `docs/FEATURES.md`; the code stays.
2. **Version:** `phone/build.gradle.kts` (code and name), `desktop/*/Cargo.toml`.
3. **Linux files:** run the `release` workflow by hand on the branch, which builds on Ubuntu 22.04, and download them. Do not push a tag: that publishes at once.
4. **APK:** `phone/build.sh release` on the maintainer's PC, as the key is only there. Name it `Knit-0.x.0.apk`.
5. **Draft:** `gh release create v0.x.0 --draft --target release/0.x` with the notes, the APK, the Linux files and 0.3.0's Windows files.
6. **The maintainer tests** the draft's own files.
7. **Once they say it is ready** (never with a tag or the Publish button: those build and attach the files again, the untested Windows ones too), add the line `<!-- publish: yyyy-mm-dd -->` to the draft's notes. `.github/workflows/publish.yml` looks every morning at about 10:00 in India and publishes it on that date, makes the tag, and skips a draft without the line or with a file missing.
8. **Afterwards:** the website's version numbers and changelog, the **(next release)** marks, and the AUR.

To stop one: take the line out of the draft. GitHub turns scheduled workflows off after 60 days without activity in the repo.
