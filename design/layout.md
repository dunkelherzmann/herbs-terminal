# Layouts

Windows and panels with no mockup picture, drawn from the places the app gives its controls (the kittest
pictures' `.controls.json`, in points). `cargo test` writes the pictures to `target/pictures/`.

## Explorer: the Sign in bar

On Windows, when neither your SSH key nor the agent is let in, the explorer shows this in place of the files, centred in the
file area (826 by 487 point window, Mac; `app/tests/sign_in.rs` draws it on every system, light and dark, resting,
checking, with an error and with the pointer over each control).

```
              ┌──────────────────────────────────────────────┐
              │           Sign in to user@host               │  heading, 17.5 pt row
              │   Windows' ssh can't share the terminal's    │  why it asks, two lines,
              │   login, so the explorer logs in on its own. │  centred
              │      That password wasn't accepted. Try …    │  only after a refused password
              │  ┌──────────────────────────┐ ┌──────────┐   │
              │  │ Password                 │ │ Sign In  │   │  field 236 pt, button 76 pt,
              │  └──────────────────────────┘ └──────────┘   │  8 pt apart, one row height
              │                    ◌                         │  spinner, 16 pt, only while
              │               Signing in…                    │  checking
              └──────────────────────────────────────────────┘
```

- The field and **Sign In** share their top and bottom; the row's height comes from the font, so Windows' taller
  font fits in every state.
- While it checks, the field and **Sign In** are disabled: drawn at 80% opacity, the field filled with a disabled
  button's grey or the window's colour, whichever differs more from the field at rest (on GNOME, light and dark, that is the window's colour), with no outline where the field has no edge at rest (GNOME), its hint the same grey as at rest, every label at least 4.5:1. A spinner and **Signing in…** show
  below.
- A refused password puts the error line above the field.
- Text fields keep their size and their text's place when hovered or focused; only the edge turns the accent colour.
