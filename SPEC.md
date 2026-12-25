# Modeam: Minecraft Java launcher for Linux handhelds, spec v0.6

The name is "mod" + "Steam". Check it is free to use before any public release.

**Goal:** open it from Steam's Big Picture / Game Mode, pick a pack, play. Never need a
mouse, desktop mode or a config file.

## Target devices

| | Steam Deck | Legion Go S |
|---|---|---|
| Screen | 1280x800 | 1920x1200 |
| OS | SteamOS | SteamOS or Bazzite |
| Role | smallest screen, so layouts are designed here first | main test device |

- Also works docked to a TV, and as a normal window on desktop Linux.
- Windows and macOS are out of scope for v1.

### What Linux handhelds require
- **No root.** SteamOS has a read-only system, so everything lives in the home folder and
  nothing is installed with a package manager.
- **Works on SteamOS's libraries.** Release builds are made in a Steam Runtime container,
  not directly on a newer desktop distro.
- **Gamescope.** One fullscreen window. No popups, second windows or system file pickers.
- **Suspend at any time.** Downloads resume after sleep or lost Wi-Fi, and files are
  checksummed before use.
- **microSD.** Packs can live on internal storage or the card. A missing card shows a clear
  message and never deletes a pack from the list.
- **Shared RAM.** The GPU and CPU share memory, so default game RAM is conservative and the
  launcher goes idle while Minecraft runs.

## Rules
- Every screen works fully by controller; touch works too.
- A select, B back, X quick action, Y search, LB/RB tabs. Hints always visible.
- Back buttons and trackpads are never required, because devices differ.
- Text entry uses the Steam keyboard. Avoid typing wherever a list or default will do.
- Errors are plain English with a fix button. Raw logs are one press deeper.

## Look
- Must not look like any other launcher: no sidebar plus grid of cover cards.
- Blocky and cool: chunky voxel shapes and hard edges.
- Motion is quick but smooth, at the display's full refresh rate. Never stepped, and pressing
  again mid-animation carries on from where things are.
- Backgrounds are one solid colour per pack.
- Islands and the Cube are ray-traced: sun shadows, soft corners, glowing blocks, see-through
  leaves. Islands are drawn once and then only moved. The Cube has a sharp, straight-edged
  shadow.
- Our own style, not copied Minecraft menus, fonts or logos.
- **Real block textures**, read from the player's own installed game. Modeam never ships or
  uploads Minecraft files.
- **Home is Islands:** each pack is a floating world; left/right flies between them.
- **Opening a pack is the Cube:** one giant block with Play, Mods and Worlds on its sides,
  casting a sharp shadow.
- **Each pack has a block** the player picks. It covers the island and becomes the cube.
- **Texture packs** can be used for one pack's block or everywhere. Blocks a texture pack
  doesn't include use the normal textures. These choices only affect Modeam, not the game.
- Built around controller focus: it is always obvious what is selected.

## Build your own island
- Any pack's island can be replaced with one the player builds **in Minecraft itself**.
- "Build island" on a pack opens a hidden pack called Modeam Islands, straight into an empty
  world with a marked plot and creative mode. It never shows up on Home.
- When the game closes, Modeam reads the plot from the world save and draws it with the same
  shader as the built-in islands. Nothing to export or name.
- Blocks that aren't full cubes (stairs, flowers, torches) need the renderer to draw their real
  shapes. Until then they're left out, and Modeam says so.
- Needs the full game through Prism: the demo can only open its own world.

## Screens
1. **Home:** pack islands, last played focused. Launch, press A, playing.
2. **Pack cube:** Play, Mods, Worlds, plus a menu for resource packs, shaders, screenshots,
   settings and changing the block.
3. **Discover:** search and filter modpacks and mods, install in one press.
4. **Create pack:** name, Minecraft version, loader, optional starter bundles
   (performance, controller, shaders).
5. **Downloads:** queue that keeps running while browsing.
6. **Settings:** account, storage, default RAM, theme.

## Mods and packs
- Loaders: vanilla and Fabric first, then NeoForge, Forge, Quilt.
- Only compatible versions are offered. Required dependencies install automatically;
  declared conflicts are flagged before launch.
- Toggle, remove, update one, update all.
- Snapshot before every mod change, with one-press rollback. Worlds are not part of a
  rollback, so undoing a mod update never rewinds a save.
- Import/export Modrinth `.mrpack` first, CurseForge packs later.
- Crash helper: reads the log, names the likely mod, offers to disable it or roll back.

## Playing
- New packs get a controller mod (such as Controlify) where one supports that version and
  loader. Otherwise use a Steam Input layout.
- The right Java version downloads automatically into the launcher's own folder.
- Presets: Battery, Balanced, Quality (RAM, render distance, FPS cap), tuned per device.
- Minecraft runs as a child of the launcher in the same Steam session. The Steam overlay
  should work, and quitting returns to the launcher.
- The launcher ignores controller input while the game is open.
- A pack can be added to Steam as its own tile.
- Installed packs can be played offline after signing in once.

## Sign-in and playing
- **Prism Launcher signs the player in and starts the game.** Modeam handles everything else.
  This avoids needing a Microsoft app ID of our own.
- Each pack appears in Prism as `modeam-<pack>`, linked to Modeam's folder, so mods and worlds
  are the same in both. Changes made to it in Prism are kept.
- Modeam never reads Prism's accounts. "Account" opens Prism to add one; with none, pressing
  Play leads to Prism's own sign-in.
- If Prism is missing, Modeam offers to install it from Flathub for this user, no password.
  Until then Play starts Minecraft's demo.
- **Optional, switched off:** Modeam's own sign-in (browser, or QR code and phone). It turns on
  when an approved app ID is put in `CLIENT_ID` (see APP_ID.md). Playing then requires signing
  in, as Minecraft's rules ask.

## Tech
- **UI:** Slint. Rust-native, compiled into one small binary, idles at near-zero CPU/GPU.
  Controller focus and navigation are ours to build. (Godot and Flutter were rejected as
  too heavy.)
- **Core:** Rust library with no UI dependency: downloads, sign-in, mods, launching.
- **CLI:** same core, so it can be tested without the UI.
- **Install:** one script unpacks to the home folder and adds the launcher to Steam.

### Status (2026-12-25)
Working on desktop Linux: islands, Cube, block picker, creating and removing packs, downloading
Modrinth modpacks (Fabric), Mods / Resource packs / Shaders / Worlds tabs, Modrinth search and
install with dependencies, on/off, remove, Play through Prism. Tested
with Prism 11.1.1 installed normally, using its demo; not yet with a real account, the Flatpak
version or Modeam's install button. Not started: mod updates, snapshots,
`.mrpack` export, crash helper, NeoForge / Forge / Quilt, Steam install script, island building.
Never run on a handheld or with a real controller.

## External dependencies
- **Prism Launcher:** needed for the full game.
- **CurseForge:** needs an API key, and some authors block third-party downloads.

## Build order
1. **Core:** CLI installs and launches vanilla and Fabric.
   Done when both start on desktop Linux.
2. **Playable:** Home, sign-in, Play.
   Done when it goes from Game Mode to in-world and back using only a controller.
3. **Mods:** Discover, install, dependencies, updates.
   Done when a mod can be found, added and updated without desktop mode.
4. **Pack maker:** create, snapshots, `.mrpack` import/export.
   Done when a pack built on the handheld exports and re-imports cleanly.
5. **Polish:** crash helper, presets, remaining loaders, CurseForge, Steam tiles.

## Check early on real hardware
- Overlay, focus and controller hand-off between launcher and game in Game Mode.
- Steam keyboard opening reliably from a text field.
- Readability at 1280x800.

## Not in v1
Windows, macOS, Bedrock, server hosting, skin editor, friends list.
