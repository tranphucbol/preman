# 140: Following the system's mode is a choice, between a light and a dark theme

Status: Accepted; amends 020 (following the OS)

## Decision

preman can follow the system's light or dark mode. **Settings → Appearance → Theme** holds the
switch, and it is off by default.

- While it is on, a person has one light and one dark theme, and preman paints the one for the
  system's mode. Each is chosen from its own list and never changes the other.
- The single theme, `themeId`, is kept as it was. It is painted again when following is turned off.
- Every theme has a partner in the other variant: the other half of its family, whose id differs in
  `-dark` and `-light` only. Turning following on puts the theme in use on its own side and its
  partner on the other. preman Light, written by hand beside preman Dark, is the default's partner.
- A system that states no preference gets the light theme. When the mode cannot be read, preman
  stays on the side of `themeId`, and Settings says so. A mode that was read once is kept when a
  later read fails.
- `Preferences::painted(mode)` is the one place that decides which theme is painted. The page, the
  window's background and the GTK title bar all take its answer.
- The shell reads the mode and tells the page; the page never asks `prefers-color-scheme`. On macOS
  and Windows the window knows it. On Linux the shell asks the desktop portal itself
  (`org.freedesktop.appearance color-scheme`), over the GIO that GTK already brings, and asks again
  when the window gets the focus, for a change the portal did not announce. macOS and Windows get
  no such second look: tao keeps the mode it last sent and answers with that.

## Rationale

020 ruled following out because a request tool that repaints itself at sunset is a tool that changed
under the user's hands. That holds for a person who did not ask for it, so nothing follows until the
switch is turned on. A person who turns it on asked for exactly that change. The repaint is one
theme change with transitions held, as a pick from the list is, and it leaves runs, text, the caret
and an open list alone.

The other design was one list of pairs. It is one control fewer, but it cannot mix two families, and
a person with a favourite dark theme does not have to like its light half.

Linux needs its own read because the window library cannot tell the cases apart: it reports light
for a system that prefers light, for one that states nothing and for one that did not answer. The
first two should paint the light theme; the third should not turn a dark window light.

preman never sets the window's theme. A theme set there would hide the system's mode on macOS and
could answer its own change event. The shell also drops a mode it already has, so a repeated event
paints nothing.

## Consequences

- The painted theme is no longer always `themeId`. Code that wants the painted one asks
  `AppearanceStore::variant` in the page or `Known::painted` in the shell; `Preferences::theme()` is
  the single theme only.
- `followSystem`, `lightThemeId` and `darkThemeId` join the preferences. A file without them loads
  with following off, and an older preman ignores them, paints `themeId` and leaves them in the file.
- A theme has to ship with its partner; a test holds that.
- On Linux the window waits up to 200 ms for the portal before it is created. A slower answer
  repaints it.
- Two specs hold it. `follow-system.e2e.ts` names the mode itself, on every platform, for what a
  person sees. `follow-portal.e2e.ts` runs the app against a portal of its own, on Linux only, and
  reads the menu bar's colour off the display. No spec changes the mode of a real macOS or
  Windows.
- The page grew by about 23 KB for following and 1.5 KB for preman Light. The whole page is now
  6,550,554 bytes of the 6,553,600 allowed, so the next feature has to make room first.
