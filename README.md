# save-bridge

On Windows, double-click save-bridge.exe to open the migration window. Browse for both save folders, enter profile IDs if needed, then click Preview. Review the file list before clicking Apply. Editing a field requires another preview. Use Scan to search a game folder using the registry. Verify accepts a save folder or family ID. For Restore, browse to the timestamp folder under ./backups or enter a family/timestamp ID. Preview the replacements and removals before clicking Restore.

Build with `cargo build --release --locked`. Run the resulting binary from a trusted working directory. Close games and cloud sync first. Keep the working directory and backups in place.

```sh
save-bridge scan --dir ./game
save-bridge verify --family moutai --dir ./game
save-bridge migrate --from ./old --to ./new --profile 7952987A --target-profile B
save-bridge migrate --from ./old --to ./new --profile 7952987A --target-profile B --apply
save-bridge restore --backup custom/20270101-120000
save-bridge restore --backup custom/20270101-120000 --apply
```

Use existing, separate save roots. Either endpoint accepts a family ID or a path. Explicit paths recognize `<account_id>/saves/` folders and otherwise treat the entire tree as one direct save folder. An explicit target ID creates that profile layout. Select one source profile if several exist. Check every mapping before applying.

## Registry

Edit ./families.toml or use the embedded defaults. Each [[family]] has a unique id, display_name, discovery_paths, profile_pattern with one <account_id> segment, slot_globs relative to that profile, notes and a known_incompatibilities list. Discovery expands %APPDATA% and %LOCALAPPDATA% and resolves relative paths against --dir. Verify expects a match for each glob and flags empty files. Use literal filenames to detect individual missing slots.

All seven entries share an unconfirmed portable template. A candidate cannot identify an installation by itself. Configure distinct verified paths before migrating by family ID. The default **/* includes every regular file. Copies preserve bytes and folder structure. Game formats, account bindings and compatibility remain unchecked.

## Recovery

Migration and restore preview by default. Only --apply writes. Migration reads the source and rejects overlapping roots and links inside trees. Before changing a destination, the tool snapshots its entire contents under ./backups/<family>/<UTC timestamp>/ and prints a recovery command. Explicit paths use custom. Each file is staged and checked with SHA-256 before and after replacement. A failure can leave earlier files applied. Use the printed restore command to recover.

Restore checks snapshot contents, backs up the current destination and replaces the whole folder, including removal of later additions. Keep the destination root present. Use only trusted local snapshots. Hashes detect corruption but cannot authenticate a modified manifest. Filesystem permissions, timestamps and alternate streams are outside the snapshot. Avoid concurrent changes.
