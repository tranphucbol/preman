# 150: A person arranges the sidebar

Status: Accepted

## Decision

A person chooses which of the sidebar's six sections show and in what order. The default is what it was: all six,
in the same order.

- **One panel does it.** A button in the status bar, beside the one that hides the sidebar, opens a list of the six
  sections over the sidebar. Each row has a handle, a name and a checkbox. The palette opens the same panel. A
  change applies at once, and the panel stays open until the person leaves it.
- **Collections can move but not hide.** Search, the filter, Reveal in Sidebar and an agent's reveal all show their
  result there.
- **Only the person shows a hidden section.** The MCP chip opens Settings → MCP when Agents is hidden.
- **It belongs to the app, not to a workspace.** `Layout` has two new optional keys, `sidebarOrder` and
  `sidebarHidden`, both lists of names. A key is written only when it differs from the default.
- **What is stored can never cost the sidebar.** A name this version does not know is skipped. A section the stored
  order does not name shows after the one it follows by default. A value that is not a list of names reads as no
  value.
- **The sections are in the DOM in the order they show**, so Tab follows what the eye sees. No height depends on a
  section's place.

## Rationale

Folding a section leaves its header. In a common window the six headers and their rows left the request tree about
40% of the height, also for people who use neither agents nor mocks.

Rejected:

- **A context menu on the headers.** It adds no control to the window, but nothing shows that it is there. The person
  this was built for saw both and chose the panel.
- **A page in Settings.** The dialog covers the sidebar, so nobody sees what a change does.
- **An enum in the stored layout.** One name an older version does not know would make the whole layout unreadable,
  and the window would lose its sizes and folds as well (record 142 has the same concern).
- **CSS `order`.** It moves what is seen and leaves the Tab order as it was.
- **A choice per workspace.** Which sections somebody uses depends on how they work more than on the repository.

## Consequences

- An older preman ignores both keys and drops them at its next save. In the same way, this version drops the name of
  a section that only a later one has.
- With Mocks hidden, nothing in the window says that a mock runs, and a code mock that runs cannot be
  reached. With Flows hidden, no new flow can be made from the window, and a flow opens only from a tab that is
  already open. Both hold until the person shows the section again.
- The panel covers the lower part of the sidebar while it is open, so a section moved there is seen after it closes.
- Connections no longer keeps room for two rows when the sidebar is full. It, Agents and Mocks give way down to their
  headers before Flows and Environments lose a row. In a small window an open section can show only its header.
- The button is always in the status bar while the sidebar shows, for something most people do once.
- Moving an element in the DOM drops its scroll position and its focus, so the page puts both back after a move.
- `⌘F`, `⌘⇧F` and the palette's search now unfold Collections. They acted out of sight before when it was folded.
