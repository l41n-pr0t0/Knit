# Release plan: 0.4.0 to 1.0.0

Decided 2027-01-02: about one release every two weeks, each with one main thing. Linux and Android; Windows follows once it is tested.

| Version | Date | Main thing | Also in it | To test first | State |
|---|---|---|---|---|---|
| **0.4.0** | 2027-01-02 | Links open on the computer, and the new clipboard | Dark by default, pairing requests in the window and the tray, steadier sound with Both, a muted computer rings (Linux), Arabic review | Links, clipboard both ways (also with a 0.3.0), updating from 0.3.0 inside the app | **Released.** Links tried on a phone; the clipboard not yet |
| **0.5.0** | 2027-01-02 | Pairing with a QR code | The relay in the code | Same Wi-Fi, a VPN, a relay, an expired code | **Released.** Paired on a phone over Wi-Fi; a VPN and a relay not tried on one |
| **0.6.0** | 2027-01-02 | Sending: one notification per transfer with progress and Cancel, and interrupted files continue | The presentation remote: slide number, notes, next slide, spotlight and magnifier | Sending both ways, many files, a large file with the Wi-Fi turned off halfway; slides in LibreOffice, PowerPoint, Google Slides or Canva, and the three pointers | Built; sending tried on a phone over Wi-Fi, presenting on the emulator; waiting for the maintainer |
| **0.7.0** | 2027-02-13 | The drawing board: kept drawings, highlighter, picking and moving, PDFs, a board without edges | Take a photo | Every drawing tool over the screen and on a board, with a real pen; the photo locked and unlocked, first time, cancelling, pasting | Built, on the branch `slides`; tried on the emulator |
| **0.8.0** | no date | The phone as a wireless microphone (Linux) | | Discord, OBS or Zoom, also with the phone locked | Built, on the branch `slides`; tried on the emulator |
| **0.9.0** | after 0.8.0 | Windows: everything above but the microphone, the second monitor, ringing when muted, PowerPoint's slide number and notes. And Find with location, with a fingerprint or PIN before it, on all three | | All of it, on a real Windows PC; Find on the phone and Linux too. Published by hand when the maintainer says so | Windows built in part, not tried; Find planned |
| **1.0.0** | after 0.9.0 | No new features | Fixes | Everything under "To try on real hardware" in [NEXT.md](NEXT.md) | |

- **Everything built by 2027-01-02 is out by 1.0.0** (decided that day).
- **The browser button** is built, and stays an extra to install by hand: the Share menu of every phone browser sends links without it.
- **Not built, without a date:** the rest of Knit Canvas (notebooks and folders, drawing on the computer, layers, handwriting to text), slide numbers for Google Slides and Canva, and the microphone on Windows.
- **After 1.0.0:** Knit goes on [AlternativeTo](https://alternativeto.net).
- **A date is the earliest day.** What is not tested by then waits, and the later ones move.
- **Fixes do not wait:** they go out as 0.4.1 and so on.
- **The open issues stay open** for contributors and are in no release here. One that someone finishes goes into the next.
- **Windows stays at 0.3.0 until 0.9.0.** Each release carries 0.3.0's Windows files unchanged, as `install.ps1` takes them from the newest one. The notes say so. Until then the Update button on Windows offers the new version and installs 0.3.0 again.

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
