# Changelog

All notable changes to Advanced Show Control will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [v4] - 2026-12-27

### Added

- Use **Vocals** to assign a lead mic per song and set lead and backing levels across several scenes. Mics use LV1 input names. **Push** updates stored levels in your ASC session without moving live faders.

### Changed

- Search by name or number when linking a missing scene. Once LV1 confirms its scene list, ASC clears empty unlinked entries and keeps scenes with fade settings, stored values, scope selections, cues or vocal leads.
- **Check for Updates** now shows progress, release notes and restart options in one window. A small orange dot on the menu opens it directly. You choose when to download and restart.

### Fixed

- ASC waits for LV1 to confirm registration and send its scene list before showing **Connected**. The **Connect** window now reflects the live session and skips the extra TCP test for the connected console.
- Fixed a missed fade on the first recall after opening a session. ASC still ignores unsolicited startup notifications.

## [v3] - 2026-12-06

### Added

- Added in-app update checks and downloads for packaged macOS and Windows installs, with a separate opt-in Nightly channel.
- Added an explicit **Update and restart** step. ASC prompts about unsaved work and disconnects from LV1 before restarting; downloading an update does not install it.

### Changed

- Rebuilt the desktop interface as a native app using GPUI Kit.
- Connection, scene and fade indicators catch up to the latest state rather than replaying stale changes.
- New, Open and Open from Template share one save/discard prompt. ASC blocks show edits, GO and SAFE changes while the prompt is open.

### Notes

- If you installed v2 or earlier, install v3 from GitHub once to enable in-app updates. Already packaged nightly builds can switch to Stable when v3 is published.
- Supported platforms are macOS 15 or later and Windows 10 version 1703 or later (x64).

## [v2] - 2026-07-04

### Fixed

- Fixed release-note extraction for tag-driven GitHub Releases.

## [v1] - 2026-07-04

### Added

- Added unsigned Windows x64 and universal macOS release packaging.
- Added tag-driven GitHub Release publishing.

### Notes

- Release artifacts are unsigned.
- macOS artifacts are not notarized and may require explicit user approval to open.

