# UI foundation
`src/design` owns approved tokens, themes, typography and grid. `src/ui/primitives`
owns foundational elements; `src/ui/components` composes primitives. `src/modules`
coordinates behavior with core, while `src/layouts` composes modules. `src/dev` owns
the gallery and diagnostics. Core must not depend on these visual layers.

The grid is 4 CSS pixels with an 8 pixel primary rhythm. Tokens are separated into
primitive values, semantic names and component aliases. Color, font roles, elevation
and component aliases require design approval before values are added. Candidate fonts
are Geologica, Unbounded and Roboto Slab; none is selected. Use responsive composition,
safe-area insets, compact and comfortable density, and keyboard and touch access.

## Registry
`src/ui/registry.json` is the canonical machine-readable registry. Each component
entry must declare `id`, `source`, `owner`, `properties`, `events`, `variants`,
`sizes`, `states`, `dependencies`, `examples` and `status`. Status is `draft`,
`approved` or `deprecated`. Examples must render the actual component and cover each
supported variant and state. Maintainers explicitly approve production use.

## Production titlebar preparation
The first module needs an approved interactive control primitive, accessible labels,
a draggable region, and a composition for window controls. Native actions are
minimize, toggle maximize, query maximized state and close, through `windowControls`
in `src/core/ipc.ts`. The maximize control must reflect external window resizing;
double-clicking a drag region must exclude controls. Platform-specific window frame,
safe areas, control ordering and maximize behavior need platform review before design
approval. The development titlebar remains independent.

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
review decisions; an approved status is never assigned by an agent.
