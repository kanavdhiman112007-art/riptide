# Product

## Register

product

## Users

Public players on Windows PCs who own their own dump of an Xbox Series title and want to play it on PC through the VIctory runtime. Most are gamers, not engineers: they download a release, point the launcher at their game files once, and press Play. They open the launcher in the evening at their gaming desk, usually on a large monitor in a dim room, often with the game about to take the whole screen. A smaller group (the maintainer and testers) tunes performance settings and compares runs.

The job: get from "downloaded" to "playing" with the right settings for their PC, then understand what the game is doing while it starts (shader compiling can take minutes on first launch) and change a setting when something looks or runs wrong.

## Product Purpose

Riptide is the launcher and settings front end for the VIctory runtime (the "riptide" repo). It finds the game, configures the runtime for the player's hardware (auto-configure), exposes the settings that matter (console profile, DLSS, frame generation, performance and video memory), starts the game with exactly the tested environment, and shows launch progress (compiling, loading, menus, playing, frame rate). Success: a non-technical player reaches the game on the first try, sees that it is working during the long first compile, and never needs a batch file.

## Brand Personality

Bold, confident, gamer. Built on a native Windows 11 feel: flat, calm surfaces, real Windows-like controls, generous spacing, nothing decorative. The boldness comes from conviction (one strong action, big clear type, a decisive accent used sparingly), not from effects. It should feel like it belongs on the same desktop as the Xbox app and Windows Settings, with more swagger in its typography and its single Play action.

## Anti-references

- Anything that reads as AI-generated: gradient fills, glows, neon halos, gradient buttons, glassmorphism, wave decorations, "hero banner" art.
- The previous Riptide redesign (ocean gradients, coral-to-amber pill, glowing Play button).
- RGB gamer clichés: neon green/magenta, angled cyber panels, scanlines.
- Generic SaaS dashboards: identical card grids, metric tiles with icons, tiny uppercase eyebrows above every section.

## Design Principles

1. One action owns the screen. Play is the only loud thing; everything else steps back.
2. Native before novel. Behave and look like a Windows 11 app (navigation, toggles, selects, focus) so players trust it instantly.
3. Show the machine working. Launch progress, compile counts and frame rate are first-class, because waiting without feedback is what makes players quit.
4. Plain words. Settings say what they change in player terms; technical names live in Advanced.
5. Simple front, full control behind it. Public players see game, Play and a few big choices; tuning is one click away and never in the way.

## Accessibility & Inclusion

WCAG 2.2 AA: body text at least 4.5:1, large text 3:1, visible keyboard focus on every control. Colour is never the only signal (status pairs colour with text). Motion is minimal (state changes only) and nothing pulses or loops.
