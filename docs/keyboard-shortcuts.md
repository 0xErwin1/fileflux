# Keyboard shortcuts

Every key the explorer and the image viewer bind. Shortcuts also appear in toolbar tooltips and context menus.

## Explorer

| Key | Action | Notes |
|---|---|---|
| Ctrl+T | New tab | On the current folder, to the right of the active tab; tab shortcuts act on the focused pane |
| Ctrl+W | Close tab | The last tab is never closed |
| Ctrl+Tab / Ctrl+PageDown | Next tab | Wraps around |
| Ctrl+Shift+Tab / Ctrl+PageUp | Previous tab | Wraps around |
| Ctrl+Shift+PageUp / Ctrl+Shift+PageDown | Move the active tab left / right | The tab stays active; it stops at the ends (no wrap) |
| Alt+1 … Alt+9 | Jump to tab 1–9 | Nothing happens when there is no such tab |
| F3 | Split into two panes / back to one | Also the toolbar's Split view row; each pane's **×** closes that pane instead (see [Dual pane](user-guide.md#dual-pane)) |
| Ctrl+B | Hide / show the sidebar | Same as the hamburger at the top of the sidebar (hides it) and the one at the start of the leftmost pane's toolbar (shows it). On a narrow window it opens or closes the sidebar overlay |
| Ctrl+, | Open / close Settings | The docked Settings panel (Appearance: text size), same as the gear next to the sidebar's hamburger; Escape or its Close button closes it and keeps the changes. Inside a slider: ← ↓ / → ↑ one step, PageDown / PageUp a larger step, Home / End the ends. See [Settings screen](user-guide.md#settings-screen) |
| F6 | Switch to the other pane | Only while split |
| F5 | Copy the selection to the other pane's folder | Conflict dialog, progress and Undo as for paste; refused into Trash, Recent and search results |
| Shift+F5 | Move the selection to the other pane's folder | Same |
| Ctrl+L | Edit the path | Enter navigates; Escape restores |
| Ctrl+F | Search file names | Current folder only; Escape clears |
| Ctrl+Shift+F | Search in subfolders | Turns on *Search in subfolders* and focuses the search field; see [Search in subfolders](user-guide.md#search-in-subfolders) |
| Alt+← / Alt+→ | Back / Forward | The mouse's back and forward buttons do the same over a pane |
| Alt+↑ | Up one folder | |
| Ctrl+R | Refresh (also in the toolbar `⋯` menu) | |
| Ctrl+Shift+R | Open as Administrator | Opens a separate root window on the shown folder through polkit; ignored inside a root window and refused in the Trash, Recent, search results and FUSE mounts |
| Ctrl+I | Toggle the details panel | Same as Properties and the panel's × button, also in the toolbar `⋯` menu |
| Ctrl+= / Ctrl++ | Zoom in | One icon size larger in the view that is shown (grid: small, medium, large, larger; list and compact: small, medium, large); `Ctrl+Shift+=` is the same chord on layouts where `+` is typed with Shift. Stops at the largest; see [Icon size](user-guide.md#icon-size) |
| Ctrl+- | Zoom out | One size smaller; stops at the smallest |
| Ctrl+0 | Reset zoom | Back to medium, the size Fileflux had before the zoom existed |
| Ctrl+H | Show or hide hidden files | Dotfiles and the names in a folder's `.hidden` file. Hidden by default; showing them adds a "Hidden shown" chip |
| ↑ ↓ ← → | Move the selection | In the order the list is sorted |
| Home / End | First / last entry | |
| Shift+↑ ↓ ← → | Extend the selection | From the anchor |
| Shift+Home / Shift+End | Extend to the first / last entry | |
| Ctrl+A | Select all visible entries | Respects the filter |
| Ctrl+Shift+I | Invert the selection | Over the visible entries only: selected become unselected and the reverse; entries the filter hides keep their state. The cursor goes to the first selected entry |
| Ctrl+S | Select items matching… | Opens a dialog for a name pattern; see [Selection](user-guide.md#selection) |
| Type a name | Jump to the first visible entry starting with it | Case-insensitive, in the displayed order; the file view must have the keyboard (not a text field). The typed prefix resets after about a second, on Escape, on navigation, or when the selection changes by mouse or arrow keys. Repeating one letter (`a`, `a`, …) cycles through the entries starting with it |
| Enter | Open | Folders navigate; images open the viewer; other files open with the default application |
| F2 | Rename | One entry, in place |
| Del | Move to Trash | Offers Undo |
| Shift+Del | Delete permanently | Asks first; Cancel is the default |
| Ctrl+Shift+N | New folder | Starts an inline rename |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / Cut / Paste | Copy and Cut put the files on the system clipboard for other file managers too (Nautilus, Thunar, Dolphin) and for chat applications and browsers, which attach them; copying one image also puts it there as a picture. Paste takes files they copied or cut (a cut moves), or `file://` URIs and absolute paths as text; see the user guide's Clipboard section |
| Ctrl+Z | Undo the last operation | |
| Ctrl+Shift+C | Copy path | |
| Menu / Shift+F10 | Open the context menu | |
| Escape | Cancel or clear | See below |

**Escape** does the nearest useful thing: it closes the Settings panel when it is open (keeping its changes); it restores the path field or clears the search and returns the keyboard to the entries (in a subfolder search it first stops the search that is still running and keeps what it found; pressed again it leaves the search); it cancels an inline rename, an open menu, a dialog or a drag; elsewhere it clears the selection.

In a **disk usage** view the arrows move the selection through the chart instead (see [Disk usage](user-guide.md#disk-usage)): in the treemap ← → its siblings, ↑ the folder holding it, ↓ its first child; in the rings ← → the previous and next slice of the ring, ↑ the slice inside (the parent ring), ↓ the first slice outside it. Enter drills into the selected folder, Backspace or Escape goes up one folder (Escape does so only inside a drilled folder), and in the rings Ctrl+`=` / Ctrl+`-` or the wheel show more or fewer rings while over the treemap the wheel zooms toward the pointer, enters the folder that fills the map and, at the bottom of the zoom, goes up one level.

Inside a context menu, ↑ ↓ move (wrapping at the ends), Enter confirms, → opens a submenu (Enter does too), ← closes the open submenu, and Escape closes the open submenu first and the menu next. Enter on a sort or filter choice applies it and keeps the menu open. Inside a dialog, ↑ ↓ move the focus and Escape cancels.

While a text field has the keyboard, the file operations (Ctrl+A, F2, Del, Ctrl+C/X/V/Z and the rest) are left to the field; the tab shortcuts, F3 and F6 still work (F5 and Shift+F5 are left to the field). Behind a dialog or an open menu, none of these shortcuts act.

## Image viewer

| Key | Action |
|---|---|
| ← / PageUp | Previous image |
| → / PageDown | Next image |
| Home / End | First / last image |
| `+`, `=`, Ctrl+`=` | Zoom in |
| `-`, Ctrl+`-` | Zoom out |
| `0` / Ctrl+`0` | Fit to window |
| `1` / Ctrl+`1` | Show at 100% |
| `R` | Rotate 90° clockwise |
| Shift+`R` | Rotate 90° counter-clockwise |
| `H` | Flip horizontally |
| `V` | Flip vertically |
| `I` | Toggle the info panel |
| `F` / F11 | Toggle fullscreen |
| Esc / `Q` | Close the window |

The toolbar floats over the bottom of the image: previous/next, zoom out, the zoom percent, zoom in, fit, 100%, rotate, flip, fullscreen, info and open folder. While the window holds the pointer, its tooltips name the keys above; while the image is loading or animated, rotate and flip are dimmed.

Mouse: the wheel and the back/forward buttons navigate, Ctrl+wheel zooms around the pointer, double-click toggles fit and 100%, and dragging pans. When the folder holds more than one image, a strip along the bottom shows the thumbnails of the images around the current one, outlined on it; click one to open it. The strip follows navigation instead of scrolling.

## Mouse and drag modifiers

| Gesture | Action |
|---|---|
| Click / Ctrl+click / Shift+click | Select / toggle / select a range |
| Middle-click a folder, sidebar row or breadcrumb | Open in a background tab |
| Middle-click a tab | Close it |
| Shift+right-click | Open any context menu in *new tab mode* (only a right mouse press with Shift does it: a menu opened from the keyboard, even with a Shift chord, or by left-clicking a toolbar or device button never does): its title ends with "· in new tab", and every command that navigates (Open, Analyze Disk Usage, Open containing folder, Properties on a sidebar or device row, Mount and Unlock on a device row, Connect on a network bookmark, a partition of a device's `⋯` menu) opens its destination in a new background tab instead of the shown one. Commands that do not navigate (Copy, Rename, Delete, Copy path, …) behave as usual. Connect on a network bookmark's menu and Unlock and mount on a device's menu also open the server's or volume's folder in a new background tab once they finish |
| Context menu → Rename… / Move up / Move down | On a row of the sidebar's Favorites section (right-click): Rename… asks for the name the sidebar shows (empty restores the folder's name), Move up and Move down reorder the favorite and are dimmed at the ends of the list. Dragging a favorite onto the top or bottom edge of another favorite row reorders it too; Enter in the Rename dialog confirms, Esc cancels |
| Context menu → Open in split | Next to *Open in new tab* (one selected folder, sidebar Places, Favorites and Devices rows, a device's `⋯` menu): shows the folder in the other pane. A view that is not split splits with it (refused below the window width F3 needs); a split view opens it in a new tab of the pane that does not have the focus |
| Drag a tab along the strip | Reorder it (a tint bar marks the gap) |
| Drag a tab onto the other pane's strip | Move it there (split view) |
| Ctrl+wheel over the entries | Zoom | Wheel up zooms in, wheel down zooms out, one level per wheel notch; the list does not scroll while Ctrl is held |
| Drop with Ctrl | Copy |
| Drop with Shift | Move |
| Drop with Ctrl+Shift | Link: creates symbolic links to the dropped entries in the target folder (see [Links](user-guide.md#links)) |
