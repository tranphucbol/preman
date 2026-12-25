# 142: The Response Stands Below or Beside the Request

Status: Accepted

## Decision

A request tab has two views: the response below the request, which stays the default, and beside
it. One button in the status bar switches, and so do View > Toggle Response Beside Request, `⌘J`
and the command palette. The menu owns the shortcut; the page only acts on the menu's event.

The choice is one for the app and is stored in `Layout` as `beside`. Each view keeps its own share,
`request` for the height and `requestWidth` for the width.

In the beside view the breadcrumb, the notices and the request bar span both panes. Each pane is at
least 360 px wide. With less room the response shows below, the choice is kept, and the status bar
says so.

Switching changes classes only. No element is remounted and nothing animates. The request editor
keeps two parts for this, its head and its sections, and beside they are cells of one grid.

A response pane under 740 px wears a compact header, and Kafka's records drop a column under 640 px.
Both read the pane's width and not the view, so a narrow pane below the request has them too.

## Rationale

A wide window leaves a long body and its response each half a screen high with empty space to the
right. The choice follows the screen and the reader, so storing it per request would make the
layout jump between tabs.

The request bar spans both panes because gRPC's does not fit in half a window, and because the
section tabs of both panes then stand on one line.

`beside` is a bool because one field that cannot be read drops the whole layout to its defaults, and
an older preman must be able to read the file.

The page measures the width once, on the island that holds the exchange, which is always mounted. A
width measured in the request tab would start at zero with every tab and paint one frame below.

The compact forms are not a CSS container query: menus are `position: fixed` inside the pane, and a
container can become the box they are placed against.

## Consequences

- An older preman reads the file but drops both new keys at its next layout save.
- At 1200 px with the sidebar and the command open there is no room, and a person who chose beside
  sees the response below.
- Some windows look different without anyone choosing the new view, because the compact header
  applies in both.
- Anything added to the request editor belongs in its head or its sections, or it lands in the wrong
  cell of the grid.
- The runner and the history draw the same response and are never compact.
