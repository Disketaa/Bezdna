# UI foundation
`src/design` owns approved tokens, themes, typography and grid. `src/ui/primitives`
owns foundational elements; `src/ui/components` composes primitives. `src/modules`
coordinates behavior with core. `src/main.ts` composes the application; `src/dev`
owns the gallery, guide editor and diagnostics. Core must not depend on visual layers.

The grid is 4 CSS pixels with an 8 pixel primary rhythm. Tokens are separated into
primitive values, semantic names and component aliases. Color, font roles, elevation
and component aliases require design approval before values are added. The font roles
are Geologica for UI and Golos Text for body text. Use keyboard and touch access.

## Color architecture
`src/design/colors.css` is the only authorized place for raw color literals. Colors are
layered as palette (`--palette-*`), shared alpha steps (`--alpha-*`), semantic roles
(`--color-surface-*`, `--color-text-*`, `--color-border-*`, `--color-focus`) and thin
component aliases. Transparent colors are composed with `color-mix()`; components must
consume semantic or component aliases, never palette or alpha tokens in color values.
Opacity itself may use an alpha token and must not use arbitrary numbers outside
animation keyframes. Original Bezdna colors are canonical; intermediate palette steps
are draft until a maintainer approves them. The semantic layer is the seam for future
light themes and adaptive accent colors, which are not implemented yet.

`src/design/palette-approvals.json` records palette tokens and values a maintainer has approved.
Any palette token absent from that list remains draft, and production styles cannot reach
draft values through semantic or component aliases. Changing an approved value requires a
corresponding approval update.

`scripts/check-ui.mjs` and `scripts/check-tokens.mjs` enforce these boundaries. Palette
changes and new component color aliases are review decisions, not autonomous edits. The
gallery Colors page lists every palette token with copyable HEX values, opacity matrices
per color and switchable preview backgrounds.

## Component ownership
A parent can set `--icon-interaction-color`, `--icon-interaction-scale` and
`--icon-interaction-glow` on its
own element to communicate transient icon presentation. Icons consume these inherited
values; the button's permitted interaction overrides are validated by the UI checker.

A component stylesheet may style only its own element. Selectors that target another
registered component are rejected, including selectors inside `src/modules`, so modules
place components and pass public properties instead of overriding internals. Buttons own
their color aliases and compact sizing; titlebar modules request that sizing through the
Button API. Cross-component rules are checked by selector ownership rather than by
stylesheet location alone.

## Registry
`src/ui/registry.json` is the canonical machine-readable registry. Each component
entry must declare `id`, `source`, `owner`, `properties`, `events`, `variants`,
`sizes`, `states`, `dependencies`, `examples` and `status`. Status is `draft`,
`approved` or `deprecated`. Examples must render the actual component and cover each
supported variant and state. Maintainers explicitly approve production use.

## Runtime and contracts
`src/main.ts` mounts `src/modules/application-visuals.ts` for artwork and dock, and
`src/modules/context-menu.ts` for contextual actions. `src/modules/window-titlebar.ts`
connects the registered titlebar to native window commands. Gallery, Guide Editor and
queue diagnostics are loaded only in development. Search, Settings and Modal retain
headless state in `src/core/` and do not yet have redesigned views.

The registry is the source of truth for public properties, methods, events, variants,
states and dependencies. Components register their own transitive custom elements.
New or changed designs are developed and reviewed in Gallery before promotion; the
maintainer authorizes approval. `scripts/check-ui.mjs` checks registry coverage and
production use, boundaries, token usage, raw controls and component stylesheet ownership.

Public methods and events with non-obvious payloads:

| Component | Contract |
| --- | --- |
| Button | `animatePress()` plays the transient pressed state; `click` is the native button event. |
| Seek bar | `animateHover()` shows transient feedback; `seek` bubbles with a numeric position in `detail`. |
| Tooltip | `setPreview(value, shortcuts, secondary?)` updates the visible preview. |
| Context menu | `menu-select` bubbles with the selected item ID in `detail`. |
| Queue strip | `queue-select` and `queue-remove` bubble with an entry ID; `queue-reorder` bubbles with `{ id, targetId }`. `queue-visible` carries entry IDs; geometry and scroll-target events signal that their corresponding read-only properties changed. |
| Titlebar | `titlebar-action` bubbles with `{ action }`, one of `identity`, `minimize`, `maximize` or `close`. |

The remaining queue strip methods control scrolling, drag completion and artwork updates;
their signatures and the `QueueStripItem` type are defined in `src/ui/components/queue-strip.ts`.
`contracts.test.mjs` verifies that the registry names match the public component members.

Actions and shortcut definitions live in `src/core/actions.ts` and
`src/core/shortcuts.ts`. Dock notifications use `src/core/notifications.ts`; buttons
and seek bars use the shared tooltip controller. Context menu actions reuse action labels,
icons and shortcuts.

The queue strip virtualizes cards around the viewport and tracks entries by queue ID.
`src/modules/dock-queue.ts` handles queue interactions and visible artwork leases;
`src/modules/image-resources.ts` shares requests and revokes object URLs when leases end
or the owner is disposed. Layout, scrolling, dragging and transitions have separate
controllers. Dynamic geometry is computed at runtime and must not be used for static
styling.

Startup mounts a shell before asynchronous visual modules and queue restoration finish.
Artwork, seek bar and queue use Skeleton or loading states while data is hydrated.
Playback and queue behavior remain owned by the core and backend, independent of these
visual states. Motion durations and easing are defined in `src/design/tokens.css`; effects
must honor reduced motion and be stopped when hidden or disposed.

## Validation scope and exceptions

Development tooling under `src/dev/` has independent styles and runtime geometry for
viewport previews and inspector transforms. Production CSS may use only values defined
in `src/design/tokens.css`; reset keywords, unitless zero, percentages and browser
geometry remain available. Production inline style assignments with literal values are
rejected. Dynamic geometry is reserved for runtime progress, artwork sizing and
accessibility and must be documented at the call site and covered by tests.

The gallery loads registered custom elements in a same-origin development iframe;
examples list their variant, state and typed initial properties. Each module must
register its element when imported. The Guide Editor's F1 shortcut remains available
and discovers the gallery through its dialog role. Registry changes are maintainer
review decisions; a maintainer may explicitly authorize promotion of validated designs.
