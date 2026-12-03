# Parcel — notes for agents

Parcel is a native Rust app built on GPUI (`gpui-pre`) and `gpui-component`.

## Design philosophy

- **Smooth as butter.** Every transition follows the finger or eases in a few frames; nothing stalls, jumps, stops half-way or flashes empty. Work that can take time (git, file walks, project scans) runs off the main thread and the UI shows what it already has.
- **Obvious to anyone.** A first-time user finds every action without reading anything; the common path is one click or one key.
- **Shown when needed.** Controls, details and warnings appear when they are relevant (hover, selection, a limit coming, an agent waiting) and stay out of the way otherwise.
- **The user's place is never lost.** Switching workspaces, projects or views keeps the tab, scroll and selection the user had there.

## UI rules

- **Segmented controls slide.** Any set of mutually exclusive options shown side by side (tabs, segmented pickers, filters such as All / Unpushed / Pushed, view toggles) uses the sliding highlight of the right panel's tabs (Files · Changes · History): one pill measured from the buttons' real bounds that moves to the chosen one with a short ease-out-back stretch, instead of each button switching its own background. Use `metrics::segmented` (`src/ui/metrics.rs`) rather than writing a new one.
- **Hover-only actions overlay.** Buttons that appear on hover sit over the end of the row (absolute, with a fade into the row background). They never reserve width, so names stay as long as possible.
- **Icon buttons come from the shared helpers** (`icon_button`, `bar_button`, `bar_button_tip`, `small_icon_button`, `tip_button` in `src/ui/view.rs`): 24 px box with a 14 px icon in bars and headers, 22 px / 13 px inside rows and lists, 20 px / 12 px for hover actions on rows. Hover and press follow Apple's toolbar controls: the fill is the label colour at 10 % on hover (`control_hover`) and 16 % while pressed (`control_press`), 6 px radius, no shadow; the boxes stay compact, no extra padding. Don't size buttons by hand; if a new size seems needed, change the helper.
- **Hand cursor** on everything clickable. Disabled controls are clearly fainter and get no hover state.
- **Tooltips** are small, aligned to the control they describe, and never cover it.
- **Side panels** (forms, confirmations) open on the side the action came from, with a short slide; a close button in the header, no extra Cancel.
- **Swipes** (workspaces in the sidebar, tabs in the right panel) move the content with the finger and lock to one axis after the first few pixels.
- **Dragging reorders live, and a drop says where it lands.** Tabs (the content tabs and the bottom panel's terminals), projects, workspaces and folders reorder through `src/ui/reorder.rs`: the others glide aside as the pointer passes, and the order is kept when it lets go. Tabs differ in width, so a tab takes a place when the pointer passes a neighbour's middle (`tab_slot`), not by asking who is under the pointer. A target that takes a drop (a folder of the Files tree, the server's list, a terminal) shows what it would receive: a closed folder opens after a moment's rest, a list scrolls at its edges, ⌥ copies instead of moving, and nothing is ever overwritten. gpui never "hovers" anything for a drag from another app, so those are taken with `on_drag_move` and a window-level mouse-up (see the server list and the Files list).
- **Spinners come from `icons::spinner`,** which keeps frames coming for all spinners of a window at once (about 30 a second, 15 after it has turned a while, none while the window is behind or motion is reduced). Don't drive a spinner with a frame loop of your own.
- **Lists of sessions and projects put the one used last first.** Everywhere except the sidebar's project list (which keeps the user's own order) and the tab bar (positions): the deck and its grid (where projects waiting for you come first, the one exception), the activity list, the ⌘K palette, the phone's agents and projects. "Used" means brought to the front (a tab, a project); an agent's state (working, waiting, idle) shows as colour and badges and never moves a row. ⌥⌘↑↓ cycles in the sidebar's order so it visits every project; ⌥⌘↩ jumps to the next session waiting for you. Opening a session scrolls the sidebar to its project's row, or its worktree's.

## Code

- Build and test in batches, not after every edit: `cargo build --release`, `cargo test --release`. Package with `scripts/bundle-macos.sh`.
- Write for macOS, Windows and Linux even when only macOS is tested.
- Never force passwords to be saved; imports stay under the user's control.
- Commit only when asked; no co-author or tool attribution lines in commits.
- Commit subjects follow the update manifest's release-note kinds (`docs/RELEASING.md`): `new:`, `fixed:`, `faster:` or `improved:`, then one plain line a user would understand (`fixed: deleting a worktree warns about commits only its branch has`). A short paragraph may follow. They describe what changed in the app, nothing else.
