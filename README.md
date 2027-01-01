# save-bridge

On Windows, double-click save-bridge.exe to open the migration window. Browse for both save folders, enter profile IDs if needed, then click Preview. Review the file list before clicking Apply. Editing a field requires another preview. Use Scan to search a game folder using the registry. Verify accepts a save folder or family ID. For Restore, browse to the timestamp folder under ./backups or enter a family/timestamp ID. Preview the replacements and removals before clicking Restore.

Build with `cargo build --release --locked`. Run the resulting binary from a trusted working directory. Close games and cloud sync first. Keep the working directory and backups in place.

```sh
save-bridge scan --dir ./game
save-bridge verify --family moutai --dir ./game
save-bridge verify --dir ./old
save-bridge scan --dir ./game --show-paths
save-bridge migrate --from ./old --to ./new --profile 7952987A --target-profile B
save-bridge migrate --from ./old --to ./new --profile 7952987A --target-profile B --apply
save-bridge restore --backup custom/20270101-120000
save-bridge restore --backup custom/20270101-120000 --apply
```

Use existing, separate save roots. Either endpoint accepts a family ID or a path. Explicit paths recognize `<account_id>/saves/` folders and otherwise treat the entire tree as one direct save folder. An explicit target ID creates that profile layout. Select one source profile if several exist. Check every mapping before applying.

## Registry

Edit ./families.toml or use the embedded defaults. Each [[family]] has a unique id, display_name, discovery_paths, profile_pattern with one <account_id> segment, slot_globs relative to that profile, notes and a known_incompatibilities list. Discovery expands %APPDATA% and %LOCALAPPDATA% and resolves relative paths against --dir. Verify expects a match for each glob and flags empty files. Use literal filenames to detect individual missing slots.

Each entry uses a default save folder taken from that project's own code, found on disk or reported by a user. Comments in families.toml say which. Moutai, Snap and CognacEngine are portable, so scan them with --dir pointing at the game folder. Other portable ports also use ./data, so a match does not prove which game it is. The game loads the highest vN folder in each slot. When the destination already has the same or a higher version, Migrate raises the copied version numbers above it, keeps their order and leaves the existing versions in place. Migrating by family ID needs exactly one existing folder for that family; otherwise pass the path. The default **/* includes every regular file. Copies preserve bytes and folder structure, apart from raised version numbers. Game formats, account bindings and compatibility remain unchecked.

## Recovery

Migration and restore preview by default. Only --apply writes. Migration reads the source and rejects overlapping roots and links inside trees. Before changing a destination, the tool snapshots its entire contents under ./backups/<family>/<UTC timestamp>/ and prints a recovery command. Explicit paths use custom. Each file is staged and checked with SHA-256 before and after replacement. A failure can leave earlier files applied. Use the printed restore command to recover.

Restore checks snapshot contents, backs up the current destination and replaces the whole folder, including removal of later additions. Keep the destination root present. Use only trusted local snapshots. Hashes detect corruption but cannot authenticate a modified manifest. Filesystem permissions, timestamps and alternate streams are outside the snapshot. Avoid concurrent changes.

## Local safety limits

Scan only searches configured discovery roots. The optional --dir anchors relative templates. Verify uses a registered --family or an explicit --dir pointing directly to a save root. Both commands are read-only. Profile folders are searched at most three levels below each root. Inside a save folder, discovery stops five levels down, where the games keep slot files (user/container/slot/vN/file). It skips links and Windows reparse points and excludes files over 64 MiB. Oversized files and deeper folders are reported, fail verification and block source migration. Select a narrower save folder for deeper layouts.

Paths use ./, %APPDATA%, %LOCALAPPDATA%, $HOME or an opaque label by default. Use --show-paths to include absolute paths in CLI output. No telemetry or network services are used.

Parent traversal is rejected, including in old snapshot destinations containing parent segments. Use trusted local folders and keep backup manifests private. A destination outside the working directory is recorded by its canonical absolute path in the local manifest. Full snapshots include deeper entries and large unrelated files and refuse links. Copies are verified in temporary files before atomic per-file replacement. Restore stages the tree and uses two directory renames with rollback. The whole operation is not crash-atomic.

## License

AGPL-3.0-only. See [LICENSE](LICENSE).
