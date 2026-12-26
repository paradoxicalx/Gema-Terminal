# App smoke test with screenshots

Status: approved by the owner on 2026-12-26.
Stage 3 of the multi-OS work, after the foundation and security stage.

## Why

The owner has no Windows or macOS machine, and nobody had ever opened the app
there. Before testers get an installer, one run must show that the app starts,
draws its screens and opens a local terminal on both systems.

## Goals

- Start the real app in a real window on Windows, macOS and Linux.
- Save a picture of every main screen and of a local terminal with output.
- Fail when the app crashes, no window appears, a picture is empty, or the
  terminal does not show the test text.

**Non-goals:** real mouse and keyboard input, comparing pictures automatically,
connections to servers, installers, Intel Macs.

**This has failed if** test code reaches a release build, a real vault is opened,
or a green run is read as "it looks right". Fonts and layout are judged by eye.

## Approaches

| Option | Proves | Does not prove |
| --- | --- | --- |
| **A. Real app in a real window (chosen)** | Start, window, drawing, local terminal | Real clicks and typing, a physical GPU |
| B. Iced's headless renderer | Layout and fonts | That a window ever appears |
| C. Clicks sent from outside | Closest to a user | Breaks easily; macOS may ask for permissions |

A throwaway run (51943670028) showed that `windows-2025` draws `wgpu` windows
through DirectX 12 with the software adapter "Microsoft Basic Render Driver". If
`macos-15` cannot show a window, macOS alone uses option B, with that limit noted.

## Design

- **Smoke mode** lives in `crates/gema-app/src/smoke.rs` behind the Cargo feature
  `smoke-test`, which is off by default. It wraps the app, sends the same messages
  the buttons send, and saves what the window renderer draws as PNG files.
- It refuses to start unless `GEMA_DATA_DIR` and `GEMA_SMOKE_DIR` are set, so it
  never opens the real vault by accident.
- The terminal check looks for text that the shell has to compute, so the echoed
  command alone does not pass.
- **Workflow** `app-smoke.yml` is separate from `ci.yml` and not a required check.
  It runs by hand, when app code changes on `main`, and in pull requests that
  change the smoke test itself. `ICED_BACKEND=wgpu` stops Iced from quietly using
  its software renderer. A picture of the whole desktop shows that the window
  really is on screen. Pictures are kept for 14 days and are public.
- GitHub cancels a macOS job when no machine is free for 15 minutes. That says
  nothing about the app; run it again.
