# Terms

His rule (`owner-preferences`, product.md, 2026-12-06): every label, setting, message and help term uses the name
the apps that do the same job use, or the industry standard where they differ. No coined words. This table checks the
words the window shows (`app/src`, the same egui window on the Mac, Linux and Windows) against the terminals people
use most on each system. The app is English only.

"Keep" means the word already matches, or no source has a better one. "Change" is in the app. The Commander decided
the one open call (Connect via SSH) in dunkelherzmann's name on 2026-12-06.

His own names stay: MultiExec, Keep on Top, Main Menu, Administrator Password, Manage Logins and Saved Logins,
Connect via SSH, Zoom ▸ Default, Appearance, Color scheme and Color preset, the screenshot items (Take Screenshot,
Screenshot of Visible Screen, Screenshot of Whole Session), and every "(dunkelherzmann, comparison)" pick in
`enhancements.md`, each named there "as in" the app it follows.

## Sources (all read 2026-12-06)

| Key | Source | What was read |
|---|---|---|
| TA | Terminal.app | its own menu titles, from `Base.lproj/MainMenu.nib` in the app bundle (read as UTF-16); Apple's Terminal User Guide |
| IT | iTerm2 | iterm2.com documentation: the menu items, Profiles ▸ Terminal and Session pages |
| GH | Ghostty | ghostty.org config reference and keybind reference |
| WT | Windows Terminal | learn.microsoft.com, the customize-settings pages (profile appearance, advanced, actions) |
| GT | GNOME Terminal | help.gnome.org, GNOME Terminal's help pages |
| PX | Ptyxis | its English strings (`en_GB.po`, read on sources.debian.org) |
| MX | MobaXterm | mobaxterm.mobatek.net, its features and documentation pages |
| TM | Termius | docs.termius.com |

The words behind each change were checked again at their sources in a second, separate run. For the Terminal.app
titles the nib is the primary source.

## Export and pictures

| Our word | Where | What the sources say | Verdict |
|---|---|---|---|
| Export Session… | Shell menu, ⌘S | TA "Export Text As…" | **change** to Export Text As…; the toolbar button reads Export Text. The command's inner name and the toolbar id stay, so saved shortcuts keep working |
| Export Selected Text… | Shell menu, ⇧⌘S | TA "Export Selected Text As…"; his pick named Terminal.app for ⇧⌘S | **change** to Export Selected Text As… |
| Take Screenshot, Screenshot of Visible Screen, Screenshot of Whole Session | toolbar, Shell menu | his own request (2026-12-04) | keep (his) |
| Print… | Shell menu | TA, IT Print | keep |

## Shell and connections

| Our word | Where | What the sources say | Verdict |
|---|---|---|---|
| New Remote Connection… | Shell menu, ⇧⌘K | TA "New Remote Connection…" (Shell menu); MX and TM name the session type SSH | **change** (decided) to Connect via SSH…, his own word for the same command elsewhere in the app: one command, one name. TA's title was considered, not taken |
| Disconnect | Shell menu | TM, MX Disconnect | keep |
| Reset, Hard Reset | Shell menu | TA "Reset", "Hard Reset" | keep |
| MultiExec | toolbar, Shell menu | MX "MultiExec"; IT and TA "Broadcast Input" | keep (his): his pick named MobaXterm; Broadcast Input considered, not taken |
| Run Command on Hosts…, Explorer, Administrator mode | Shell menu, toolbar | only MX and TM have these features, with no common word | keep |
| Read-Only | tab and pane menu | GH, WT, GT and PX "Read-Only" | keep |
| Toggle Full Screen | Window menu | IT's View menu "Toggle Full Screen" | keep |

## The inspector

| Our word | Where | What the sources say | Verdict |
|---|---|---|---|
| Mouse reports | Modes row | TA "Allow Mouse Reporting"; IT "Enable mouse reporting" | **change** to Mouse reporting |
| Focus reports | Modes row | IT "Focus Reporting" | **change** to Focus reporting |
| Terminal type | Terminal row | IT "Report terminal type" | keep |

## Settings and profiles

| Our word | Where | What the sources say | Verdict |
|---|---|---|---|
| Background opacity | profile | GH `background-opacity`; WT "Background opacity"; PX "Opacity" | keep |
| Bell choices | profile | the bell settings of TA, IT and GT | keep |
| Block, Underline, Bar | cursor shape | GH, WT, GT the same three | keep |
| Find in Terminal… | Edit menu | TA "Find…"; the platforms' Find | keep |
| Start in | profile, Windows | Windows shortcut properties "Start in" | keep |
| New tabs open in | Settings | TA "New tabs open with" | keep |
| Appearance, Color scheme, Color preset | Settings, profile | his own words | keep (his) |

## Considered and not taken

- **New Remote Connection…** (Terminal.app): the same command is Connect via SSH in his words; one name wins.
- **Broadcast Input** (iTerm2, Terminal.app) for MultiExec: his pick named MobaXterm.
- **Save Contents…** for Export Text As…: Terminal.app's current menus don't have it; they say Export Text As….
