# Whole-card backups

A completed backup consists of `NAME.img.xz` and `NAME.img.xz.manifest.json`.
The JSON format remains `nibos-card-backup-v1`, with these fields:

| Field | Meaning |
|---|---|
| `archive` | Archive filename |
| `archive_sha256` | SHA-256 of the compressed archive bytes |
| `raw_sha256` | SHA-256 of the expanded whole-card bytes |
| `raw_bytes` | Whole-card capacity in bytes |

Both files are fully staged and flushed before publication. Publication never overwrites an
existing archive or manifest. If manifest publication fails, the operation rolls back its own
published archive and leaves the conflicting manifest name untouched, whether it is a file,
symlink or directory. Staged files are owned by the operation and cleaned up automatically.

If removing the archive also fails, the error states that a verified archive remains without
its manifest. Do not treat that as a completed backup or trust an unrelated manifest at the
same name. Resolve the destination error and retry with a new unused filename. Preserve any
files belonging to another operation.

The two final filenames are not an atomic filesystem transaction: a crash between publication
steps can leave an archive without its manifest. An interrupted or failed operation is not a
successful backup. Physical power-loss durability and full-card restore remain separate
qualification requirements; successful file-fixture tests do not establish them.

Before restoring, verify both recorded digests and the expanded length. Restoration erases
the selected destination. The installer does not provide a qualified restore workflow yet;
see the [current recovery guidance](../README.md).
