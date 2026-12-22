# 018: An incremental shadcn/ui design system

Date: 2026-12-15 · After the chat-first desktop workflow

## Why

The app now has a chat-first workspace as well as dialogs, menus, forms and
other controls across its features. A shared component system can make those
controls more consistent and make accessible interaction patterns easier to
reuse as the app grows.

## Decision

Adopt [shadcn/ui](https://ui.shadcn.com/) incrementally. Its components are
source code maintained in this repository, so we can adapt their appearance to
the desktop app and update them deliberately. This supersedes decision 010's
choice to avoid shadcn, Radix and Tailwind; its goals of a responsive app and
small startup bundle still apply.

- Keep the existing visual identity, theme choices and dark/light behaviour.
  Bridge shared component tokens to the app's existing theme while features
  migrate, rather than requiring a whole-app rewrite.
- Add primitives for actual product needs and migrate feature controls in
  manageable slices. Keep existing behaviour, keyboard access and labels when
  replacing a control. Review focus management when replacing dialogs or menus.
- Use [shadcn AI Elements](https://ui.shadcn.com/docs/ai-elements) for conversation and
  composer patterns where their APIs fit our existing Codex event model. They
  are presentation components, not a reason to replace the daemon protocol or
  assume that every agent uses the AI SDK message format.
- Measure the startup bundle and load heavier features on demand. New
  dependencies and copied components are maintained along with the app.
- Exercise both themes, small windows and keyboard interaction, alongside the
  existing tests and visual fixture, as controls are migrated.

## Desktop conventions

The shared tokens in `app/src/styles.css` use a neutral palette in both themes.
Keep content surfaces quiet and opaque for legibility; reserve elevation and
rounded, grouped controls for actions in the toolbar, composer and preview.
The project list uses understated rows, a clear selected state and actions
available on hover, keyboard focus and touch. Dividers align with the pane
boundaries through the toolbar and status bar.

The macOS window uses the native material configured by Tauri for its title
bar. Web controls use ordinary CSS surfaces and are not native Liquid Glass;
the browser and other desktop platforms retain a readable opaque fallback.
Reuse the shadcn primitives in `app/src/components/ui` for new interface work,
and preserve explicit labels, focus indicators and existing keyboard shortcuts.

## Shape and spacing

Use the shared radius and spacing variables in `app/src/styles.css` instead of
introducing a separate value for each feature. The radius scale moves from
small controls (4–6px), 8px controls and rows, the 12px workspace surface and
16px dialogs to the 20px composer; circular and pill controls are intentional
exceptions. Use the 4px spacing steps for related controls and their containers.

For nested shapes, account for the space between their edges: the parent radius
should generally equal the child radius plus the inset. For example, the 8px
toolbar control radius and 4px clearance fit the 12px workspace corner. The
native window's shape belongs to the operating system; verify its actual
appearance rather than assuming its radius matches a CSS token.

## Trade-off

The shared primitives bring dependencies, configuration and ongoing update
work. In return they provide a common foundation for consistent controls and
accessible interaction patterns. Migration is deliberately gradual: feature
CSS and existing controls remain valid until each replacement is verified.
