---
version: alpha
name: Kynes
description: The operator's web interface of Kynes, a Work surface for managing tokens, vouchers and templates.
colors:
  light:
    primary: "#3a47b8"
    on-primary: "#ffffff"
    background: "#f4f5f9"
    surface: "#ffffff"
    surface-muted: "#f8f9fc"
    on-surface: "#161a26"
    on-surface-muted: "#535a6e"
    secondary: "#e7e9f1"
    accent: "#eceef6"
    border: "#dcdfe9"
    input-border: "#80869a"
    error: "#b42318"
    error-muted: "#fdeceb"
    warning: "#8a4500"
    warning-muted: "#fff4e8"
    success: "#1d6b3a"
    success-muted: "#e4f4e9"
    info: "#1f4fa3"
    info-muted: "#e7eefb"
    seal: "#a86a00"
  dark:
    primary: "#a3adf7"
    on-primary: "#14161d"
    background: "#14161d"
    surface: "#1c1f28"
    surface-muted: "#191c24"
    on-surface: "#e4e6ee"
    on-surface-muted: "#a0a6b8"
    secondary: "#2a2e3b"
    accent: "#272b37"
    border: "#323746"
    input-border: "#6b7186"
    error: "#f8857b"
    error-muted: "#3d1d1d"
    warning: "#f5b56b"
    warning-muted: "#3a2816"
    success: "#7ddc9c"
    success-muted: "#15301f"
    info: "#93b6f5"
    info-muted: "#1a2742"
    seal: "#e9b949"
typography:
  page-title:
    fontFamily: system-ui
    fontSize: 24px
    fontWeight: 600
    lineHeight: 1.25
    letterSpacing: -0.01em
  section-title:
    fontFamily: system-ui
    fontSize: 18px
    fontWeight: 600
    lineHeight: 1.4
  body:
    fontFamily: system-ui
    fontSize: 16px
    fontWeight: 400
    lineHeight: 1.5
  secondary:
    fontFamily: system-ui
    fontSize: 14px
    fontWeight: 400
    lineHeight: 1.45
  label:
    fontFamily: system-ui
    fontSize: 14px
    fontWeight: 500
    lineHeight: 1
  code:
    fontFamily: ui-monospace
    fontSize: 14px
    fontWeight: 400
    lineHeight: 1.6
rounded:
  sm: 4px
  md: 6px
  lg: 8px
  full: 9999px
spacing:
  xs: 4px
  sm: 8px
  md: 16px
  lg: 24px
  xl: 32px
motion:
  press:
    duration: 150ms
    timingFunction: ease-out
  overlay:
    duration: 200ms
    timingFunction: ease-out
components:
  button-primary-light:
    backgroundColor: "{colors.light.primary}"
    textColor: "{colors.light.on-primary}"
    rounded: "{rounded.md}"
    typography: "{typography.label}"
  button-primary-dark:
    backgroundColor: "{colors.dark.primary}"
    textColor: "{colors.dark.on-primary}"
    rounded: "{rounded.md}"
    typography: "{typography.label}"
  page-light:
    backgroundColor: "{colors.light.background}"
    textColor: "{colors.light.on-surface}"
  page-dark:
    backgroundColor: "{colors.dark.background}"
    textColor: "{colors.dark.on-surface}"
  card-light:
    backgroundColor: "{colors.light.surface}"
    textColor: "{colors.light.on-surface-muted}"
    rounded: "{rounded.lg}"
  card-dark:
    backgroundColor: "{colors.dark.surface}"
    textColor: "{colors.dark.on-surface-muted}"
    rounded: "{rounded.lg}"
  input-light:
    backgroundColor: "{colors.light.surface}"
    textColor: "{colors.light.on-surface}"
    rounded: "{rounded.md}"
  grant-row-light:
    backgroundColor: "{colors.light.surface-muted}"
    textColor: "{colors.light.on-surface}"
  nav-current-light:
    backgroundColor: "{colors.light.accent}"
    textColor: "{colors.light.on-surface}"
  state-expired-light:
    backgroundColor: "{colors.light.secondary}"
    textColor: "{colors.light.on-surface}"
    rounded: "{rounded.full}"
  input-dark:
    backgroundColor: "{colors.dark.surface}"
    textColor: "{colors.dark.on-surface}"
    rounded: "{rounded.md}"
  grant-row-dark:
    backgroundColor: "{colors.dark.surface-muted}"
    textColor: "{colors.dark.on-surface}"
  nav-current-dark:
    backgroundColor: "{colors.dark.accent}"
    textColor: "{colors.dark.on-surface}"
  state-expired-dark:
    backgroundColor: "{colors.dark.secondary}"
    textColor: "{colors.dark.on-surface}"
    rounded: "{rounded.full}"
  error-light:
    backgroundColor: "{colors.light.error-muted}"
    textColor: "{colors.light.error}"
  error-dark:
    backgroundColor: "{colors.dark.error-muted}"
    textColor: "{colors.dark.error}"
  warning-light:
    backgroundColor: "{colors.light.warning-muted}"
    textColor: "{colors.light.warning}"
  warning-dark:
    backgroundColor: "{colors.dark.warning-muted}"
    textColor: "{colors.dark.warning}"
  success-light:
    backgroundColor: "{colors.light.success-muted}"
    textColor: "{colors.light.success}"
  success-dark:
    backgroundColor: "{colors.dark.success-muted}"
    textColor: "{colors.dark.success}"
  info-light:
    backgroundColor: "{colors.light.info-muted}"
    textColor: "{colors.light.info}"
  info-dark:
    backgroundColor: "{colors.dark.info-muted}"
    textColor: "{colors.dark.info}"
---

# Kynes

## Overview

Kynes's web interface is a Work surface. An operator opens it a few times a day, at a desktop or on a phone, to sign a token for an agent thread, to see the authority they have handed out, and to take it back. It should feel like a careful, quiet instrument: familiar controls, dense where the operator scans, and nothing that competes with what they are about to sign. Trust comes from showing exactly what a token holds, including characters that would otherwise be invisible.

A voucher lets the operator approve token terms and limits in advance. Its preview names what the operator approves, the creation view puts copying first, and its detail shows the uses and the subjects and states of stored tokens.

Identity is in the details: one indigo accent for action and selection, neutrals that lean to it, and monospace for everything a machine reads back (grant names and values, subject ids, the preview and the token).

The mark is the nested seal: two diamonds, each inside the other, around a solid seal-gold diamond. Each seal is smaller than the one that holds it, as a delegation holds less than its parent, and the gold centre is the authority they carry. The light mark (`docs/user/assets/logo.svg`) is primary indigo with light seal gold, and the dark mark (`logo-dark.svg`) uses the dark values. The favicon (`favicon.svg`, copied to `ui/src/assets/favicon.svg`) drops the middle diamond so the mark still reads at 16px: a white diamond and a dark-seal-gold centre on a primary-indigo tile. The link preview (`social-image.png`) is rendered from `docs/brand/social-image.html`.

## Colors

Each role has a light and a dark value, and the system's colour scheme chooses between them. `ui/src/index.css` holds the same values as CSS custom properties written with `light-dark()`; change both together. The one exception is seal, which only the mark's own files use, so `index.css` does not carry it.

- **Primary (Signal indigo):** action, selection, focus and the caret. One primary action per section.
- **Background and surface:** the page is a cool off-white (or a deep blue-black in dark), and sections sit on a plain surface separated by a border, never by a shadow as well.
- **On-surface and on-surface-muted:** text, and secondary text such as hints and times.
- **Input border:** the outline of every control, at 3:1 or more against the surface.
- **Seal (gold):** only the centre of the mark. It is never used for action, selection or status, so it is not mistaken for the amber warning.
- **Statuses:** error, warning, success and information, each with one meaning. Warning (amber) also marks a hidden character or space in untrusted text, because that is a warning about what the text holds.

## Typography

The system's own sans-serif and monospace faces: no web font is loaded. Sizes come from a 16px base and a ratio of about 1.2: page titles 24px, section titles 18px, body 16px, and secondary text, labels and code 14px. Headings balance their lines. Grant names, values, subject ids, the preview and tokens are monospace.

## Layout

Content sits in one column of at most 72rem, with 16px gutters on a phone and 24px on a desktop. Spacing comes from a 4px scale. A view is a page title and a stack of sections 24px apart. The token list is a list, one row a token, whose columns (what it is for, what it grants, its state and expiry, its actions) collapse into one stack on a phone. The new-token form is one page in three sections (what it is for, what it grants, how long it lasts), followed by its preview. A template is edited in the same sections, with its name and scope before them when it is new and a voucher's limits after them. What differs between two revisions is listed part by part, each side under its word (Before and After, Removed and Added), in the error and success tints with a 2px edge.

## Elevation & Depth

Flat. Sections and rows are separated by a 1px border. Only what floats has a shadow: menus, the confirmation dialog and toasts.

## Shapes

Controls and chips have a 6px radius, sections 8px, and the state badge is a pill.

## Motion & Micro-interaction

Motion only confirms: a press or a hover changes colour in 150ms, and an overlay fades in over 200ms. Nothing moves for effect, and frequent actions such as copying respond at once. With reduced motion, overlays appear without zooming.

## Voice & Content Strategy

Plain, calm sentences in the operator's words, with the domain's terms used the same way everywhere: token, grant, directive, subject, delegable, operator choice, time to live, keypair, template, revision. Labels name their effect ("Create keypair", "Sign token", "Revoke token"). Errors say what happened and what to do next, beside the field they concern. No jokes about authority or revocation.

## Components

shadcn/ui components on Radix primitives, styled with these tokens. A toast reports transient news, one at a time; a confirmation dialog is used only for what cannot be undone (revoking a token, cancelling a voucher, denying a request, deleting a template), and its cancel has the focus. When someone else changed or deleted what the operator is editing, a warning beside the save button takes the focus, says so and offers what can be done, and the form keeps what they wrote. A form is locked while it is saved or signed, and dims when that takes more than a quarter of a second. A question that cannot be undone is asked with what is there at that moment, and is not confirmed before that has been read. What cannot be undone (revoking, cancelling, denying, deleting) sits apart from the everyday actions, behind a line, and on a phone under them (`SetApart`). A button whose label changes keeps its width (`SteadyLabel`). Going from a form to another and back leaves the first as it was, with its preview and its Undo.

The voucher confirmation shows the time of the usage reading and keeps **Back to voucher** in view while the details scroll. Cancelling takes effect even when another token is issued after that reading. The result or failure takes focus, and a reading that may predate a cancellation is marked while the page checks again.

Untrusted text (labels, grant values, directives and the preview) goes through `VisibleText`, which isolates its direction and shows each hidden character as a mark naming its code point. Selecting and copying gives the characters that a text holds, spaces included, and never the marks; whether a line break at the very end of a selection comes along is up to the browser. Where the exact text matters, a copy button gives it, as **Copy token** does. A screen reader reads the marks. A space is marked where it cannot be seen or counted: at either end of a line, and where there are several in a row. In a comparison, texts that can look the same also show every space, and every letter that is not a plain one, where they differ.

## Do's and Don'ts

- Do show the operator exactly what they sign, and the preview before the sign button.
- Do show the full token and public key, wrapped, so they can be read and copied.
- Don't use seal gold anywhere but the mark.
- Don't hide status in colour alone: every state and every "delegable" has its word.
- Don't render a label, grant value or directive without `VisibleText`.
- Don't show two texts as different without showing what differs.
